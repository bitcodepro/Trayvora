#[cfg(windows)]
mod native {
    use std::{
        sync::{
            atomic::{AtomicBool, AtomicI32, Ordering},
            mpsc::{self, SyncSender, TrySendError},
            OnceLock,
        },
        thread::JoinHandle,
        time::Duration,
    };
    use tauri::{AppHandle, Emitter, Manager};
    use windows_sys::Win32::{
        Foundation::{LPARAM, LRESULT, WPARAM},
        System::{LibraryLoader::GetModuleHandleW, Threading::GetCurrentThreadId},
        UI::{Input::KeyboardAndMouse::GetAsyncKeyState, WindowsAndMessaging::*},
    };

    static ENABLED: AtomicBool = AtomicBool::new(true);
    static AVAILABLE: AtomicBool = AtomicBool::new(false);
    static DELTA: AtomicI32 = AtomicI32::new(0);
    static SENDER: OnceLock<SyncSender<i32>> = OnceLock::new();
    static HOOK: OnceLock<Hook> = OnceLock::new();

    pub fn set_enabled(value: bool) {
        ENABLED.store(value, Ordering::Relaxed);
    }

    /// Whether the system-wide Alt+wheel hook is installed.
    pub fn available() -> bool {
        AVAILABLE.load(Ordering::Relaxed)
    }

    /// A low-level mouse hook on its own thread with its own message loop, so mouse input elsewhere
    /// in Windows never waits for Trayvora (C# WindowsVolumeWheel).
    pub(crate) struct Hook {
        thread_id: u32,
        registered: bool,
        worker: std::sync::Mutex<Option<JoinHandle<()>>>,
    }

    impl Hook {
        pub(crate) fn spawn() -> Self {
            let (ready, wait) = mpsc::sync_channel(1);
            let worker = std::thread::spawn(move || unsafe {
                let hook = SetWindowsHookExW(
                    WH_MOUSE_LL,
                    Some(wheel),
                    GetModuleHandleW(std::ptr::null()),
                    0,
                );
                let mut message = MSG::default();
                // Create the thread's message queue before announcing the thread ID.
                PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, PM_NOREMOVE);
                let _ = ready.send((GetCurrentThreadId(), !hook.is_null()));
                if hook.is_null() {
                    return;
                }
                while GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) > 0 {
                    TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
                UnhookWindowsHookEx(hook);
            });
            let (thread_id, registered) = wait
                .recv_timeout(Duration::from_secs(5))
                .unwrap_or((0, false));
            Self {
                thread_id,
                registered,
                worker: std::sync::Mutex::new(Some(worker)),
            }
        }

        pub(crate) fn registered(&self) -> bool {
            self.registered
        }

        /// Stops the hook thread. Safe to call more than once.
        pub(crate) fn stop(&self) {
            let worker = self.worker.lock().ok().and_then(|mut worker| worker.take());
            if let Some(worker) = worker {
                if self.thread_id != 0 {
                    unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, 0, 0) };
                }
                let _ = worker.join();
            }
        }
    }

    pub fn start(app: AppHandle) {
        let (send, receive) = mpsc::sync_channel::<i32>(32);
        if SENDER.set(send).is_err() {
            return;
        }
        let hook = HOOK.get_or_init(Hook::spawn);
        AVAILABLE.store(hook.registered(), Ordering::Relaxed);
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
pub use native::{available, set_enabled, start};
#[cfg(not(windows))]
pub fn set_enabled(_: bool) {}
#[cfg(not(windows))]
pub fn start(_: tauri::AppHandle) {}
#[cfg(not(windows))]
pub fn available() -> bool {
    false
}

/// Lets Settings show a notice when Alt+wheel volume cannot work.
#[tauri::command]
pub(crate) fn volume_wheel_available() -> bool {
    available()
}

#[cfg(all(test, windows))]
mod tests {
    #[test]
    fn hook_runs_on_its_own_thread_and_stops_cleanly() {
        let hook = super::native::Hook::spawn();
        assert!(hook.registered());
        let started = std::time::Instant::now();
        hook.stop();
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        hook.stop();
    }
}
