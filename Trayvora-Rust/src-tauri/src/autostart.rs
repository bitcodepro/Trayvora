#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    enabled: bool,
    other_installation: bool,
}

#[cfg(windows)]
mod native {
    use super::Status;
    use std::{ffi::OsStr, os::windows::ffi::OsStrExt, ptr::null_mut};
    use windows_sys::Win32::{
        Foundation::ERROR_FILE_NOT_FOUND,
        System::Registry::{
            RegCloseKey, RegDeleteValueW, RegGetValueW, RegOpenKeyExW, RegSetValueExW, HKEY,
            HKEY_CURRENT_USER, KEY_SET_VALUE, REG_SZ, RRF_RT_REG_SZ,
        },
    };

    const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const VALUE: &str = "TrayvoraRust";

    fn utf16(value: &OsStr) -> Vec<u16> {
        value.encode_wide().chain([0]).collect()
    }

    fn command() -> Result<String, String> {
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

    fn saved() -> Result<Option<String>, String> {
        let key = utf16(OsStr::new(KEY));
        let name = utf16(OsStr::new(VALUE));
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

    pub fn status() -> Result<Status, String> {
        let current = command()?;
        let existing = saved()?;
        let enabled = existing
            .as_ref()
            .is_some_and(|entry| entry.eq_ignore_ascii_case(&current));
        Ok(Status {
            enabled,
            other_installation: existing.is_some() && !enabled,
        })
    }

    pub fn set(enabled: bool) -> Result<Status, String> {
        let before = status()?;
        if !enabled && before.other_installation {
            return Err("Another Trayvora installation owns the startup entry.".into());
        }
        if enabled == before.enabled {
            return Ok(before);
        }
        let key_name = utf16(OsStr::new(KEY));
        let name = utf16(OsStr::new(VALUE));
        let mut key: HKEY = null_mut();
        let opened = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                key_name.as_ptr(),
                0,
                KEY_SET_VALUE,
                &mut key,
            )
        };
        if opened != 0 {
            return Err(format!(
                "Could not open Windows startup settings ({opened})."
            ));
        }
        let error = if enabled {
            let value = command().map(|text| utf16(OsStr::new(&text)));
            match value {
                Ok(value) => unsafe {
                    RegSetValueExW(
                        key,
                        name.as_ptr(),
                        0,
                        REG_SZ,
                        value.as_ptr().cast(),
                        (value.len() * 2) as u32,
                    )
                },
                Err(error) => {
                    unsafe {
                        RegCloseKey(key);
                    }
                    return Err(error);
                }
            }
        } else {
            unsafe { RegDeleteValueW(key, name.as_ptr()) }
        };
        unsafe {
            RegCloseKey(key);
        }
        if error != 0 && (enabled || error != ERROR_FILE_NOT_FOUND) {
            return Err(format!(
                "Could not update Windows startup settings ({error})."
            ));
        }
        status()
    }
}

#[tauri::command]
pub fn get_startup(window: tauri::WebviewWindow) -> Result<Status, String> {
    if window.label() != "main" {
        return Err("Open startup settings in the main window.".into());
    }
    #[cfg(windows)]
    return native::status();
    #[cfg(not(windows))]
    Err("Startup settings are available on Windows.".into())
}

#[tauri::command]
pub fn set_startup(window: tauri::WebviewWindow, enabled: bool) -> Result<Status, String> {
    if window.label() != "main" {
        return Err("Open startup settings in the main window.".into());
    }
    #[cfg(windows)]
    return native::set(enabled);
    #[cfg(not(windows))]
    {
        let _ = enabled;
        Err("Startup settings are available on Windows.".into())
    }
}
