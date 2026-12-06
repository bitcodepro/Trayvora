#[cfg(windows)]
mod native {
    use std::sync::{
        atomic::{AtomicBool, AtomicI32, Ordering},
        mpsc::{self, SyncSender, TrySendError},
        OnceLock,
    };
    use tauri::{AppHandle, Emitter, Manager};
    use windows_sys::Win32::{
        Foundation::{LPARAM, LRESULT, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::{Input::KeyboardAndMouse::GetAsyncKeyState, WindowsAndMessaging::*},
    };

    static ENABLED: AtomicBool = AtomicBool::new(false);
    static DELTA: AtomicI32 = AtomicI32::new(0);
    static SENDER: OnceLock<SyncSender<i32>> = OnceLock::new();

    pub fn set_enabled(value: bool) {
        ENABLED.store(value, Ordering::Relaxed);
    }

    pub fn start(app: AppHandle) {
        let (send, receive) = mpsc::sync_channel::<i32>(32);
        if SENDER.set(send).is_err() {
            return;
        }
        std::thread::spawn(move || unsafe {
            let hook = SetWindowsHookExW(
                WH_MOUSE_LL,
                Some(wheel),
                GetModuleHandleW(std::ptr::null()),
                0,
            );
            if hook.is_null() {
                return;
            }
            let mut message = MSG::default();
            while GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) > 0 {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
            UnhookWindowsHookEx(hook);
        });
        std::thread::spawn(move || {
            while let Ok(steps) = receive.recv() {
                let engine = app.state::<std::sync::Arc<crate::Engine>>();
                if let Ok(settings) = crate::audio_playback::adjust_volume(&engine.data_root, steps)
                {
                    let _ = app.emit("playback-settings-changed", settings);
                }
            }
        });
    }

    unsafe extern "system" fn wheel(code: i32, message: WPARAM, data: LPARAM) -> LRESULT {
        if code == HC_ACTION as i32 && message == WM_MOUSEWHEEL as usize {
            let event = &*(data as *const MSLLHOOKSTRUCT);
            let down = |key| GetAsyncKeyState(key) < 0;
            if ENABLED.load(Ordering::Relaxed)
                && event.flags & LLMHF_INJECTED == 0
                && down(0x12)
                && ![0x10, 0x11, 0x5b, 0x5c].into_iter().any(down)
            {
                let delta = DELTA.load(Ordering::Relaxed) + (event.mouseData >> 16) as i16 as i32;
                let steps = delta / 120;
                DELTA.store(delta % 120, Ordering::Relaxed);
                if steps == 0
                    || SENDER.get().is_some_and(|sender| {
                        !matches!(sender.try_send(steps), Err(TrySendError::Disconnected(_)))
                    })
                {
                    return 1;
                }
            } else {
                DELTA.store(0, Ordering::Relaxed);
            }
        }
        CallNextHookEx(std::ptr::null_mut(), code, message, data)
    }
}

#[cfg(windows)]
pub use native::{set_enabled, start};
#[cfg(not(windows))]
pub fn set_enabled(_: bool) {}
#[cfg(not(windows))]
pub fn start(_: tauri::AppHandle) {}
