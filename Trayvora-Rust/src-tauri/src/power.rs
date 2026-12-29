use std::sync::atomic::{AtomicBool, Ordering};

/// Whether audio is blocked, and the last power state Windows reported.
struct PowerState {
    suspended: AtomicBool,
    notified: AtomicBool,
}

static STATE: PowerState = PowerState {
    suspended: AtomicBool::new(false),
    notified: AtomicBool::new(false),
};

pub fn require_awake() -> Result<(), String> {
    STATE.require_awake()
}

impl PowerState {
    fn require_awake(&self) -> Result<(), String> {
        if self.suspended.load(Ordering::Acquire) {
            return Err("Audio is paused while Windows is suspended.".into());
        }
        Ok(())
    }

    /// Windows reported a power change; true when it must be handled. Sleeping blocks audio at
    /// once. Waking keeps it blocked until [`Self::finish_change`] has cancelled what began
    /// before the sleep, so a recording or voice command started after waking is never cancelled.
    fn begin_change(&self, suspended: bool) -> bool {
        if self.notified.swap(suspended, Ordering::AcqRel) == suspended {
            return false;
        }
        if suspended {
            self.suspended.store(true, Ordering::Release);
        }
        true
    }

    /// The change was handled. Audio is allowed again only if Windows is still awake.
    fn finish_change(&self, suspended: bool) {
        if suspended {
            self.suspended.store(true, Ordering::Release);
        } else if !self.notified.load(Ordering::Acquire) {
            self.suspended.store(false, Ordering::Release);
        }
    }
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
        if STATE.begin_change(suspended) {
            let sent = EVENTS
                .get()
                .is_some_and(|sender| sender.try_send(suspended).is_ok());
            if !sent {
                STATE.finish_change(suspended);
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
                STATE.finish_change(suspended);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> PowerState {
        PowerState {
            suspended: AtomicBool::new(false),
            notified: AtomicBool::new(false),
        }
    }

    #[test]
    fn audio_stays_blocked_after_waking_until_old_work_is_cancelled() {
        let power = state();
        assert!(power.require_awake().is_ok());
        assert!(power.begin_change(true));
        assert!(!power.begin_change(true), "a repeated report is ignored");
        assert!(power.require_awake().is_err());
        power.finish_change(true);
        // Woken, but the cancellation of pre-sleep work has not run yet: nothing new may start,
        // so that cancellation cannot stop work begun after waking.
        assert!(power.begin_change(false));
        assert!(power.require_awake().is_err());
        power.finish_change(false);
        assert!(power.require_awake().is_ok());
    }

    #[test]
    fn a_new_sleep_during_the_wake_handling_keeps_audio_blocked() {
        let power = state();
        assert!(power.begin_change(true));
        power.finish_change(true);
        assert!(power.begin_change(false));
        assert!(power.begin_change(true));
        // The wake is handled after Windows went to sleep again.
        power.finish_change(false);
        assert!(power.require_awake().is_err());
        power.finish_change(true);
        assert!(power.require_awake().is_err());
    }
}
