#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Target {
    window: usize,
    focus: usize,
    process: u32,
    thread: u32,
    caret: bool,
}

pub enum Delivered {
    Typed,
    Clipboard,
    Draft(String),
}

fn single_line(text: &str) -> String {
    text.trim()
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect()
}

#[cfg(windows)]
mod native {
    use super::Target;
    use std::{mem::size_of, ptr::null_mut};
    use windows_sys::Win32::{
        Foundation::{CloseHandle, GlobalFree},
        Storage::Packaging::Appx::GetPackageFamilyName,
        System::{
            DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData},
            Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE},
            Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
        },
        UI::{
            Input::KeyboardAndMouse::{
                GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT,
                KEYEVENTF_KEYUP, KEYEVENTF_UNICODE,
            },
            WindowsAndMessaging::{
                CreateWindowExW, DestroyWindow, GetForegroundWindow, GetGUIThreadInfo,
                GetWindowThreadProcessId, GUITHREADINFO, HWND_MESSAGE,
            },
        },
    };

    pub fn capture(codex_only: bool) -> Option<Target> {
        unsafe {
            let window = GetForegroundWindow();
            let mut process = 0;
            let thread = GetWindowThreadProcessId(window, &mut process);
            let mut info = GUITHREADINFO {
                cbSize: size_of::<GUITHREADINFO>() as u32,
                ..Default::default()
            };
            if thread == 0 || GetGUIThreadInfo(thread, &mut info) == 0 || info.hwndFocus.is_null() {
                return None;
            }
            if codex_only {
                let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process);
                if handle.is_null() {
                    return None;
                }
                let mut family = [0u16; 256];
                let mut len = family.len() as u32;
                let result = GetPackageFamilyName(handle, &mut len, family.as_mut_ptr());
                CloseHandle(handle);
                if result != 0
                    || len == 0
                    || len as usize > family.len()
                    || !String::from_utf16_lossy(&family[..len as usize - 1])
                        .eq_ignore_ascii_case("OpenAI.Codex_2p2nqsd0c76g0")
                {
                    return None;
                }
            }
            Some(Target {
                window: window as usize,
                focus: info.hwndFocus as usize,
                process,
                thread,
                caret: !info.hwndCaret.is_null(),
            })
        }
    }

    pub fn modifiers_pressed() -> bool {
        [0x10, 0x11, 0x12, 0x5b, 0x5c]
            .into_iter()
            .any(|key| unsafe { GetAsyncKeyState(key) < 0 })
    }

    pub fn type_text(text: &str, check_target: impl FnOnce() -> bool) -> bool {
        let keys: Vec<_> = text
            .encode_utf16()
            .flat_map(|scan| {
                [KEYEVENTF_UNICODE, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP].map(|flags| INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wScan: scan,
                            dwFlags: flags,
                            ..Default::default()
                        },
                    },
                })
            })
            .collect();
        !keys.is_empty()
            && check_target()
            && unsafe {
                SendInput(keys.len() as u32, keys.as_ptr(), size_of::<INPUT>() as i32)
                    == keys.len() as u32
            }
    }

    pub fn copy_text(text: &str) -> bool {
        const STATIC_CLASS: [u16; 7] = [83, 84, 65, 84, 73, 67, 0];
        let data: Vec<u16> = text.encode_utf16().chain([0]).collect();
        unsafe {
            let owner = CreateWindowExW(
                0,
                STATIC_CLASS.as_ptr(),
                null_mut(),
                0,
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                null_mut(),
                null_mut(),
                null_mut(),
            );
            if owner.is_null() {
                return false;
            }
            let copied = (|| {
                for _ in 0..10 {
                    if OpenClipboard(owner) == 0 {
                        std::thread::sleep(std::time::Duration::from_millis(30));
                        continue;
                    }
                    let memory = GlobalAlloc(GMEM_MOVEABLE, data.len() * size_of::<u16>());
                    let mut transferred = false;
                    if !memory.is_null() {
                        let ptr = GlobalLock(memory).cast::<u16>();
                        if !ptr.is_null() {
                            std::ptr::copy_nonoverlapping(data.as_ptr(), ptr, data.len());
                            GlobalUnlock(memory);
                            transferred =
                                EmptyClipboard() != 0 && !SetClipboardData(13, memory).is_null();
                        }
                        if !transferred {
                            GlobalFree(memory);
                        }
                    }
                    CloseClipboard();
                    return transferred;
                }
                false
            })();
            DestroyWindow(owner);
            copied
        }
    }
}

pub fn capture(codex_only: bool) -> Option<Target> {
    #[cfg(windows)]
    return native::capture(codex_only);
    #[cfg(not(windows))]
    {
        let _ = codex_only;
        None
    }
}

pub fn deliver(target: Option<Target>, codex_only: bool, text: String) -> Delivered {
    #[cfg(windows)]
    {
        let line = single_line(&text);
        for _ in 0..30 {
            if !native::modifiers_pressed() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        let same_target = |target: Target| {
            capture(codex_only).is_some_and(|actual| {
                actual.window == target.window
                    && actual.focus == target.focus
                    && actual.process == target.process
                    && actual.thread == target.thread
                    && (codex_only || actual.caret)
            })
        };
        if let Some(target) = target {
            if native::type_text(&line, || {
                !native::modifiers_pressed() && same_target(target)
            }) {
                return Delivered::Typed;
            }
        }
        if !codex_only && native::copy_text(&text) {
            return Delivered::Clipboard;
        }
    }
    #[cfg(not(windows))]
    let _ = (target, codex_only);
    Delivered::Draft(text)
}

#[cfg(test)]
mod tests {
    #[test]
    fn dictation_never_types_control_keys() {
        assert_eq!(
            super::single_line(" Привіт\r\nCodex\t🎙 "),
            "Привіт  Codex 🎙"
        );
    }
}
