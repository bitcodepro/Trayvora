use std::sync::atomic::{AtomicBool, Ordering};

static SUSPENDED: AtomicBool = AtomicBool::new(false);

pub fn require_awake() -> Result<(), String> {
    if SUSPENDED.load(Ordering::Acquire) {
        return Err("Audio is paused while Windows is suspended.".into());
    }
    Ok(())
}

#[cfg(windows)]
mod windows {
    use super::*;
    use std::{
        ffi::c_void,
        ptr::null_mut,
        sync::{
            mpsc::{self, SyncSender},
            OnceLock,
        },
    };
    use tauri::{AppHandle, Emitter, Manager};
    use windows_sys::Win32::{
        System::Power::{
            PowerRegisterSuspendResumeNotification, PowerUnregisterSuspendResumeNotification,
            DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS,
        },
        UI::WindowsAndMessaging::{
            DEVICE_NOTIFY_CALLBACK, PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND, PBT_APMSUSPEND,
        },
    };

    static EVENTS: OnceLock<SyncSender<bool>> = OnceLock::new();

    unsafe extern "system" fn event(_: *const c_void, kind: u32, _: *const c_void) -> u32 {
        let suspended = match kind {
            PBT_APMSUSPEND => true,
            PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND => false,
            _ => return 0,
        };
        if SUSPENDED.swap(suspended, Ordering::AcqRel) != suspended {
            if let Some(sender) = EVENTS.get() {
                let _ = sender.try_send(suspended);
            }
        }
        0
    }

    pub fn subscribe(app: AppHandle) -> Result<usize, String> {
        let (send, receive) = mpsc::sync_channel(16);
        EVENTS
            .set(send)
            .map_err(|_| "Power notifications are already initialized.")?;
        let mut context = DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS {
            Callback: Some(event),
            Context: null_mut(),
        };
        let mut registration = null_mut();
        let result = unsafe {
            PowerRegisterSuspendResumeNotification(
                DEVICE_NOTIFY_CALLBACK,
                (&mut context as *mut DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS).cast(),
                &mut registration,
            )
        };
        if result != 0 || registration.is_null() {
            return Err(format!("Could not watch Windows power changes ({result})."));
        }
        std::thread::spawn(move || {
            for suspended in receive {
                let engine = app.state::<std::sync::Arc<crate::Engine>>();
                let event = if suspended {
                    crate::diagnostics::Event::WindowsSuspended
                } else {
                    crate::diagnostics::Event::WindowsResumed
                };
                crate::diagnostics::record(&engine.data_root, event);
                let _ = crate::stop_question(engine.clone());
                let _ = crate::voice_runtime::cancel_for_power(&app, &engine);
                let _ = app.emit_to("main", "power-audio-state", suspended);
            }
        });
        Ok(registration as usize)
    }

    pub fn unsubscribe(registration: usize) {
        if registration != 0 {
            unsafe {
                PowerUnregisterSuspendResumeNotification(registration as _);
            }
        }
    }
}

#[cfg(windows)]
pub use windows::{subscribe, unsubscribe};
#[cfg(not(windows))]
pub fn subscribe(_: tauri::AppHandle) -> Result<usize, String> {
    Ok(0)
}
#[cfg(not(windows))]
pub fn unsubscribe(_: usize) {}
