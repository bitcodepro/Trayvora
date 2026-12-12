#[derive(Debug, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    enabled: bool,
    other_installation: bool,
    /// Trayvora Classic (the C# app) also starts with Windows.
    legacy_entry: bool,
}

impl Status {
    pub fn enabled(&self) -> bool {
        self.enabled
    }
    pub fn other_installation(&self) -> bool {
        self.other_installation
    }
}

/// This port's value in the current user's Run key.
pub const VALUE: &str = "TrayvoraRust";
/// The value Trayvora Classic writes (StartupRegistration.ValueName).
pub const LEGACY_VALUE: &str = "Trayvora.VoiceAgent";

/// The Run key, abstracted so the logic can be tested without the real registry.
pub trait RunKey {
    fn get(&self, value: &str) -> Result<Option<String>, String>;
    fn set(&self, value: &str, data: &str) -> Result<(), String>;
    fn delete(&self, value: &str) -> Result<(), String>;
}

pub fn status_with(key: &impl RunKey, command: &str) -> Result<Status, String> {
    let existing = key.get(VALUE)?;
    let enabled = existing
        .as_ref()
        .is_some_and(|entry| entry.eq_ignore_ascii_case(command));
    Ok(Status {
        enabled,
        other_installation: existing.is_some() && !enabled,
        legacy_entry: key.get(LEGACY_VALUE)?.is_some(),
    })
}

pub fn set_with(key: &impl RunKey, command: &str, enabled: bool) -> Result<Status, String> {
    let before = status_with(key, command)?;
    if !enabled && before.other_installation {
        return Err("Another Trayvora installation owns the startup entry.".into());
    }
    if enabled != before.enabled {
        if enabled {
            key.set(VALUE, command)?;
        } else {
            key.delete(VALUE)?;
        }
    }
    status_with(key, command)
}

/// Removes only the Classic entry, as an explicit user action. This port's entry is untouched.
pub fn remove_legacy_with(key: &impl RunKey, command: &str) -> Result<Status, String> {
    key.delete(LEGACY_VALUE)?;
    status_with(key, command)
}

fn main_window(window: &tauri::WebviewWindow) -> Result<(), String> {
    if window.label() != "main" {
        return Err("Open startup settings in the main window.".into());
    }
    Ok(())
}

#[cfg(windows)]
mod native {
    use super::RunKey;
    use std::{ffi::OsStr, os::windows::ffi::OsStrExt, ptr::null_mut};
    use windows_sys::Win32::{
        Foundation::ERROR_FILE_NOT_FOUND,
        System::Registry::{
            RegCloseKey, RegDeleteValueW, RegGetValueW, RegOpenKeyExW, RegSetValueExW, HKEY,
            HKEY_CURRENT_USER, KEY_SET_VALUE, REG_SZ, RRF_RT_REG_SZ,
        },
    };

    const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

    fn utf16(value: &OsStr) -> Vec<u16> {
        value.encode_wide().chain([0]).collect()
    }

    pub fn command() -> Result<String, String> {
        let exe =
            std::env::current_exe().map_err(|_| "Could not locate this Trayvora executable.")?;
        let exe = exe
            .to_str()
            .ok_or("The Trayvora path has unsupported characters.")?;
        if !std::path::Path::new(exe).is_absolute() || exe.contains(['"', '\0', '\r', '\n']) {
            return Err("The Trayvora executable path is invalid.".into());
        }
        Ok(format!("\"{exe}\" --start-hidden"))
    }

    fn saved(value: &str) -> Result<Option<String>, String> {
        let key = utf16(OsStr::new(KEY));
        let name = utf16(OsStr::new(value));
        let mut buffer = [0u16; 32768];
        let mut bytes = std::mem::size_of_val(&buffer) as u32;
        let error = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_SZ,
                null_mut(),
                buffer.as_mut_ptr().cast(),
                &mut bytes,
            )
        };
        if error == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        if error != 0 {
            return Err(format!(
                "Could not read the Windows startup entry ({error})."
            ));
        }
        let size = (bytes as usize / 2).saturating_sub(1);
        String::from_utf16(&buffer[..size])
            .map(Some)
            .map_err(|_| "Invalid Windows startup entry.".into())
    }

    fn open(access: u32) -> Result<HKEY, String> {
        let key_name = utf16(OsStr::new(KEY));
        let mut key: HKEY = null_mut();
        let opened =
            unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, key_name.as_ptr(), 0, access, &mut key) };
        if opened != 0 {
            return Err(format!(
                "Could not open Windows startup settings ({opened})."
            ));
        }
        Ok(key)
    }

    /// The current user's Run key.
    pub struct Registry;

    impl RunKey for Registry {
        fn get(&self, value: &str) -> Result<Option<String>, String> {
            saved(value)
        }

        fn set(&self, value: &str, data: &str) -> Result<(), String> {
            let name = utf16(OsStr::new(value));
            let data = utf16(OsStr::new(data));
            let key = open(KEY_SET_VALUE)?;
            let error = unsafe {
                RegSetValueExW(
                    key,
                    name.as_ptr(),
                    0,
                    REG_SZ,
                    data.as_ptr().cast(),
                    (data.len() * 2) as u32,
                )
            };
            unsafe {
                RegCloseKey(key);
            }
            if error != 0 {
                return Err(format!(
                    "Could not update Windows startup settings ({error})."
                ));
            }
            Ok(())
        }

        fn delete(&self, value: &str) -> Result<(), String> {
            let name = utf16(OsStr::new(value));
            let key = open(KEY_SET_VALUE)?;
            let error = unsafe { RegDeleteValueW(key, name.as_ptr()) };
            unsafe {
                RegCloseKey(key);
            }
            if error != 0 && error != ERROR_FILE_NOT_FOUND {
                return Err(format!(
                    "Could not update Windows startup settings ({error})."
                ));
            }
            Ok(())
        }
    }
}

pub fn current() -> Result<Status, String> {
    #[cfg(windows)]
    return status_with(&native::Registry, &native::command()?);
    #[cfg(not(windows))]
    Err("Startup settings are available on Windows.".into())
}

pub fn set(enabled: bool) -> Result<Status, String> {
    #[cfg(windows)]
    return set_with(&native::Registry, &native::command()?, enabled);
    #[cfg(not(windows))]
    {
        let _ = enabled;
        Err("Startup settings are available on Windows.".into())
    }
}

#[tauri::command]
pub fn get_startup(window: tauri::WebviewWindow) -> Result<Status, String> {
    main_window(&window)?;
    current()
}

#[tauri::command]
pub fn set_startup(window: tauri::WebviewWindow, enabled: bool) -> Result<Status, String> {
    main_window(&window)?;
    set(enabled)
}

#[tauri::command]
pub fn remove_legacy_startup(window: tauri::WebviewWindow) -> Result<Status, String> {
    main_window(&window)?;
    #[cfg(windows)]
    return remove_legacy_with(&native::Registry, &native::command()?);
    #[cfg(not(windows))]
    Err("Startup settings are available on Windows.".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, collections::HashMap};

    #[derive(Default)]
    struct Memory(RefCell<HashMap<String, String>>);

    impl RunKey for Memory {
        fn get(&self, value: &str) -> Result<Option<String>, String> {
            Ok(self.0.borrow().get(value).cloned())
        }
        fn set(&self, value: &str, data: &str) -> Result<(), String> {
            self.0.borrow_mut().insert(value.into(), data.into());
            Ok(())
        }
        fn delete(&self, value: &str) -> Result<(), String> {
            self.0.borrow_mut().remove(value);
            Ok(())
        }
    }

    const COMMAND: &str = r#""C:\Apps\Trayvora Rust\Trayvora.exe" --start-hidden"#;

    #[test]
    fn enabling_reports_the_classic_entry_and_removes_it_only_on_request() {
        let key = Memory::default();
        key.set(LEGACY_VALUE, r#""D:\Trayvora\Trayvora.exe""#).unwrap();
        let status = set_with(&key, COMMAND, true).unwrap();
        assert!(status.enabled && status.legacy_entry && !status.other_installation);
        // Enabling never removes the Classic entry by itself.
        assert!(key.get(LEGACY_VALUE).unwrap().is_some());
        let status = remove_legacy_with(&key, COMMAND).unwrap();
        assert!(status.enabled && !status.legacy_entry);
        assert_eq!(key.get(VALUE).unwrap().as_deref(), Some(COMMAND));
    }

    #[test]
    fn another_installation_keeps_its_entry() {
        let key = Memory::default();
        key.set(VALUE, r#""E:\Other\Trayvora.exe" --start-hidden"#).unwrap();
        let status = status_with(&key, COMMAND).unwrap();
        assert!(status.other_installation && !status.enabled && !status.legacy_entry);
        assert!(set_with(&key, COMMAND, false).is_err());
        assert!(set_with(&key, COMMAND, true).unwrap().enabled);
        assert!(!set_with(&key, COMMAND, false).unwrap().enabled);
        assert_eq!(key.get(VALUE).unwrap(), None);
    }
}
