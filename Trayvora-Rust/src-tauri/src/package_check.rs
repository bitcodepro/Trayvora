//! `--verify-package <report.json>`: an explicit release-only probe of the built executable,
//! its portable data location, bundled Whisper files and native dependencies.
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};

/// The release version: `TRAYVORA_VERSION` stamped by `scripts/release.ps1` from a
/// `trayvora-rust-vX.Y.Z` tag, otherwise the crate version.
pub(crate) const VERSION: &str = match option_env!("TRAYVORA_VERSION") {
    Some(version) => version,
    None => env!("CARGO_PKG_VERSION"),
};

pub(crate) const ARGUMENT: &str = "--verify-package";

/// The version in a release tag `trayvora-rust-vX.Y.Z` (the rule `scripts/release.ps1` applies).
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn version_from_tag(tag: &str) -> Option<&str> {
    let version = tag.strip_prefix("trayvora-rust-v")?;
    let parts: Vec<&str> = version.split('.').collect();
    (parts.len() == 3
        && parts.iter().all(|part| {
            !part.is_empty()
                && part.len() <= 9
                && part.bytes().all(|byte| byte.is_ascii_digit())
                && (part.len() == 1 || !part.starts_with('0'))
        }))
    .then_some(version)
}

const BUNDLED: [&str; 2] = ["whisper/whisper-cli.exe", "models/ggml-base.bin"];

fn checks(executable: &Path, report: &mut Map<String, Value>) -> Result<(), String> {
    let folder = executable
        .parent()
        .ok_or("Cannot locate the executable folder.")?;
    report.insert("executable".into(), json!(executable));
    report.insert("version".into(), json!(VERSION));
    if !VERSION.split('.').all(|part| part.parse::<u32>().is_ok()) {
        return Err("The executable has no valid version stamp.".into());
    }
    let data = crate::data_directory()?;
    report.insert("dataDirectory".into(), json!(data));
    if std::env::var_os("TRAYVORA_RUST_DATA_DIR").is_none() && data != folder.join("trayvora-data")
    {
        return Err("Portable data does not resolve beside the executable.".into());
    }
    let mut bundled = Map::new();
    for relative in BUNDLED {
        let size = std::fs::metadata(folder.join(relative))
            .ok()
            .filter(|meta| meta.is_file())
            .map(|meta| meta.len())
            .ok_or_else(|| format!("Bundled file is missing: {relative}"))?;
        if size == 0 {
            return Err(format!("Bundled file is empty: {relative}"));
        }
        bundled.insert(relative.into(), json!(size));
    }
    report.insert("bundled".into(), Value::Object(bundled));

    // Image decoding and session storage run the real code paths in a disposable folder.
    let scratch = tempfile::tempdir().map_err(|error| error.to_string())?;
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(2, 2, image::Rgba([255, 0, 0, 255]))
        .write_to(&mut png, image::ImageFormat::Png)
        .map_err(|error| error.to_string())?;
    let decoded = image::load_from_memory(png.get_ref()).map_err(|error| error.to_string())?;
    if decoded.to_rgba8().get_pixel(1, 1).0 != [255, 0, 0, 255] {
        return Err("PNG round trip failed.".into());
    }
    report.insert("image".into(), json!("PNG round trip verified"));
    let store = crate::storage::Store::new(scratch.path().join("data"))?;
    let session = store.create_session("Package check".into(), None)?;
    if store.get_session(&session.id)?.title != "Package check" {
        return Err("Session storage round trip failed.".into());
    }
    report.insert("storage".into(), json!("session round trip verified"));
    report.insert(
        "webView2".into(),
        json!(tauri::webview_version().unwrap_or_else(|_| "runtime unavailable".into())),
    );
    Ok(())
}

fn report_path() -> Result<PathBuf, String> {
    let mut args = std::env::args_os()
        .skip_while(|arg| arg != ARGUMENT)
        .skip(1);
    let path = args
        .next()
        .map(PathBuf::from)
        .ok_or("Pass an absolute, new report file path.")?;
    if !path.is_absolute() || path.exists() {
        return Err("Use an absolute, new report file path.".into());
    }
    Ok(path)
}

/// Runs the probe and writes the report. Returns the process exit code.
pub(crate) fn run() -> i32 {
    let path = match report_path() {
        Ok(path) => path,
        Err(error) => {
            eprintln!("Trayvora: {error}");
            return 1;
        }
    };
    let mut report = Map::new();
    let result = std::env::current_exe()
        .map_err(|error| error.to_string())
        .and_then(|exe| checks(&exe, &mut report));
    if let Err(error) = &result {
        report.insert("error".into(), json!(error));
    }
    report.insert("success".into(), json!(result.is_ok()));
    // Never overwrite an existing file.
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .and_then(|mut file| {
            std::io::Write::write_all(
                &mut file,
                &serde_json::to_vec_pretty(&Value::Object(report)).unwrap_or_default(),
            )
        });
    if written.is_err() || result.is_err() {
        1
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_tags_give_the_version() {
        assert_eq!(version_from_tag("trayvora-rust-v1.2.30"), Some("1.2.30"));
        for tag in [
            "trayvora-rust-v1.2",
            "trayvora-rust-v1.2.3-beta",
            "trayvora-rust-v01.2.3",
            "v1.2.3",
            "trayvora-rust-v1..3",
        ] {
            assert_eq!(version_from_tag(tag), None, "{tag}");
        }
        assert!(VERSION.split('.').all(|part| part.parse::<u32>().is_ok()));
    }

    #[test]
    fn checks_report_missing_bundled_files() {
        let folder = tempfile::tempdir().unwrap();
        let exe = folder.path().join("Trayvora-Rust.exe");
        let mut report = Map::new();
        let error = checks(&exe, &mut report).unwrap_err();
        // The test binary's data folder is not beside this synthetic executable, or Whisper is missing.
        assert!(
            error.contains("beside the executable") || error.contains("Bundled file is missing"),
            "{error}"
        );
        assert_eq!(report["version"], json!(VERSION));
    }
}
