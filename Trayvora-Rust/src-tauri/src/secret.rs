use std::{fs, path::Path};
use zeroize::{Zeroize, Zeroizing};

const FILE: &str = "openai-key.dpapi";
const LIMIT: u64 = 32 * 1024;

fn valid(key: &str) -> bool {
    (16..=4096).contains(&key.len()) && key.bytes().all(|value| value.is_ascii_graphic())
}

pub fn configured(root: &Path) -> bool {
    get(root).is_ok()
}

pub fn put(root: &Path, key: Option<String>) -> Result<(), String> {
    fs::create_dir_all(root).map_err(|error| error.to_string())?;
    let target = root.join(FILE);
    let Some(key) = key else {
        return match fs::remove_file(target) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.to_string()),
        };
    };
    let key = Zeroizing::new(key);
    if !valid(&key) {
        return Err("Enter an API key of 16 to 4096 visible ASCII characters.".into());
    }
    let mut bytes = Zeroizing::new(key.as_bytes().to_vec());
    let encrypted = transform(&mut bytes, true)?;
    let temp = root.join(format!(".{}.tmp", uuid::Uuid::new_v4()));
    let result = (|| {
        use std::io::Write;
        let mut file = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temp)
            .map_err(|error| error.to_string())?;
        file.write_all(&encrypted)
            .map_err(|error| error.to_string())?;
        file.sync_all().map_err(|error| error.to_string())?;
        drop(file);
        fs::rename(&temp, &target).map_err(|error| error.to_string())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

pub fn get(root: &Path) -> Result<Zeroizing<String>, String> {
    let path = root.join(FILE);
    let size = fs::metadata(&path)
        .map_err(|_| "Add an OpenAI API key in Settings.".to_string())?
        .len();
    if size == 0 || size > LIMIT {
        return Err("Stored API key is invalid.".into());
    }
    let mut blob = fs::read(path).map_err(|error| error.to_string())?;
    let mut bytes = Zeroizing::new(transform(&mut blob, false)?);
    let text = std::str::from_utf8(&bytes).map_err(|_| "Stored API key is invalid.")?;
    if !valid(text) {
        return Err("Stored API key is invalid.".into());
    }
    let result = Zeroizing::new(text.to_owned());
    bytes.zeroize();
    Ok(result)
}

#[cfg(windows)]
pub(crate) fn transform(input: &mut [u8], protect: bool) -> Result<Vec<u8>, String> {
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::Cryptography::{
            CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
        },
    };
    let source = CRYPT_INTEGER_BLOB {
        cbData: input.len() as u32,
        pbData: input.as_mut_ptr(),
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    // DPAPI binds the blob to the signed-in Windows user. UI prompts are disabled.
    let success = unsafe {
        if protect {
            CryptProtectData(
                &source,
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &source,
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        }
    };
    if success == 0 {
        return Err(format!(
            "Windows could not {} the API key.",
            if protect { "protect" } else { "unlock" }
        ));
    }
    if output.pbData.is_null() || output.cbData == 0 {
        if !output.pbData.is_null() {
            unsafe {
                LocalFree(output.pbData.cast());
            }
        }
        return Err("Windows returned an empty API key blob.".into());
    }
    let result = unsafe {
        let buffer = std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
        let result = buffer.to_vec();
        buffer.zeroize();
        LocalFree(output.pbData.cast());
        result
    };
    Ok(result)
}

#[cfg(not(windows))]
pub(crate) fn transform(_input: &mut [u8], _protect: bool) -> Result<Vec<u8>, String> {
    Err("API key storage requires Windows DPAPI.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_without_assuming_a_provider_prefix() {
        assert!(valid("synthetic-key-value-123"));
        assert!(!valid("short"));
        assert!(!valid("synthetic\nkey-value-123"));
    }

    #[cfg(windows)]
    #[test]
    fn encrypted_roundtrip_replacement_and_removal() {
        let root = tempfile::tempdir().unwrap();
        let key = "synthetic-key-value-123";
        put(root.path(), Some(key.into())).unwrap();
        assert!(configured(root.path()));
        assert_eq!(&**get(root.path()).unwrap(), key);
        let stored = fs::read(root.path().join(FILE)).unwrap();
        assert!(!stored
            .windows(key.len())
            .any(|window| window == key.as_bytes()));
        put(root.path(), Some("synthetic-second-value-456".into())).unwrap();
        assert_eq!(&**get(root.path()).unwrap(), "synthetic-second-value-456");
        put(root.path(), None).unwrap();
        assert!(!configured(root.path()));
    }
}
