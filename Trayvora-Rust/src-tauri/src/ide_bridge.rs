use serde::Deserialize;
use std::{io::Write, path::Path};
use uuid::Uuid;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Agent {
    #[serde(alias = "Codex")]
    Codex,
    #[serde(alias = "Claude")]
    Claude,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub agent: Agent,
    pub id: Uuid,
}

fn decode(data: &[u8]) -> Result<Target, String> {
    if data.len() > 256 {
        return Err("The IDE session response exceeds its limit.".into());
    }
    let target: Target = serde_json::from_slice(data)
        .map_err(|_| "Pin an agent chat in the focused VS Code tab before dictating.")?;
    if target.id.is_nil() {
        return Err("The IDE returned an invalid chat ID.".into());
    }
    Ok(target)
}

#[cfg(windows)]
pub async fn active_target() -> Result<Option<Target>, String> {
    use std::{os::windows::io::AsRawHandle, path::PathBuf, time::Duration};
    use tokio::{io::AsyncReadExt, net::windows::named_pipe::ClientOptions};
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        System::{
            Pipes::GetNamedPipeServerProcessId,
            Threading::{
                OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
            },
        },
        UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId},
    };

    fn image(pid: u32) -> Option<PathBuf> {
        unsafe {
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if process.is_null() {
                return None;
            }
            let mut text = vec![0u16; 32768];
            let mut len = text.len() as u32;
            let ok = QueryFullProcessImageNameW(process, 0, text.as_mut_ptr(), &mut len);
            CloseHandle(process);
            if ok == 0 {
                return None;
            }
            Some(PathBuf::from(
                String::from_utf16(&text[..len as usize]).ok()?,
            ))
        }
    }
    let mut foreground_pid = 0;
    let window = unsafe { GetForegroundWindow() } as usize;
    unsafe {
        GetWindowThreadProcessId(window as _, &mut foreground_pid);
    }
    let Some(foreground) = image(foreground_pid).filter(|path| {
        path.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| {
                ["Code.exe", "Code - Insiders.exe", "VSCodium.exe"]
                    .iter()
                    .any(|entry| name.eq_ignore_ascii_case(entry))
            })
    }) else {
        return Ok(None);
    };
    let pipe = ClientOptions::new()
        .write(false)
        .open(r"\\.\pipe\trayvora-active-agent-v1")
        .map_err(|_| "Open or reload the Trayvora VS Code extension, then pin the active chat.")?;
    let mut server_pid = 0;
    let got_server =
        unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle() as _, &mut server_pid) } != 0;
    if !got_server
        || !image(server_pid).is_some_and(|server| {
            server
                .as_os_str()
                .to_string_lossy()
                .eq_ignore_ascii_case(&foreground.as_os_str().to_string_lossy())
        })
    {
        return Err(
            "The VS Code bridge did not originate from the focused editor installation.".into(),
        );
    }
    let mut data = Vec::new();
    tokio::time::timeout(
        Duration::from_secs(1),
        pipe.take(257).read_to_end(&mut data),
    )
    .await
    .map_err(|_| "The VS Code session bridge timed out.")?
    .map_err(|_| "The VS Code session bridge could not be read.")?;
    if unsafe { GetForegroundWindow() } as usize != window {
        return Err("The focused VS Code window changed during the session lookup.".into());
    }
    decode(&data).map(Some)
}

#[cfg(not(windows))]
pub async fn active_target() -> Result<Option<Target>, String> {
    Ok(None)
}

const PACKAGE: &[u8] = include_bytes!("../../integrations/vscode/package.json");
const EXTENSION: &[u8] = include_bytes!("../../integrations/vscode/extension.js");
const MANIFEST: &str = r#"<PackageManifest Version="2.0.0" xmlns="http://schemas.microsoft.com/developer/vsx-schema/2011"><Metadata><Identity Language="en-US" Id="trayvora-session" Version="0.1.1" Publisher="bitcodepro"/><DisplayName>Trayvora Active Session</DisplayName><Description>Local agent session bridge</Description><Properties><Property Id="Microsoft.VisualStudio.Code.Engine" Value="^1.90.0"/></Properties></Metadata><Installation><InstallationTarget Id="Microsoft.VisualStudio.Code"/></Installation><Dependencies/><Assets><Asset Type="Microsoft.VisualStudio.Code.Manifest" Path="extension/package.json" Addressable="true"/></Assets></PackageManifest>"#;
const CONTENT_TYPES: &str = r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="json" ContentType="application/json"/><Default Extension="js" ContentType="application/javascript"/><Default Extension="vsixmanifest" ContentType="text/xml"/></Types>"#;

fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for byte in data {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ if crc & 1 != 0 { 0xedb8_8320 } else { 0 };
        }
    }
    !crc
}

fn archive() -> Vec<u8> {
    let entries = [
        ("extension/package.json", PACKAGE),
        ("extension/extension.js", EXTENSION),
        ("extension.vsixmanifest", MANIFEST.as_bytes()),
        ("[Content_Types].xml", CONTENT_TYPES.as_bytes()),
    ];
    let mut output = Vec::new();
    let mut directory = Vec::new();
    for (name, data) in entries {
        let offset = output.len() as u32;
        let checksum = crc32(data);
        let length = data.len() as u32;
        output.extend_from_slice(&0x04034b50u32.to_le_bytes());
        output.extend_from_slice(&[20, 0, 0, 0, 0, 0, 0, 0, 33, 0]);
        for field in [checksum, length, length] {
            output.extend_from_slice(&field.to_le_bytes());
        }
        output.extend_from_slice(&(name.len() as u16).to_le_bytes());
        output.extend_from_slice(&0u16.to_le_bytes());
        output.extend_from_slice(name.as_bytes());
        output.extend_from_slice(data);

        directory.extend_from_slice(&0x02014b50u32.to_le_bytes());
        directory.extend_from_slice(&[20, 0, 20, 0, 0, 0, 0, 0, 0, 0, 33, 0]);
        for field in [checksum, length, length] {
            directory.extend_from_slice(&field.to_le_bytes());
        }
        directory.extend_from_slice(&(name.len() as u16).to_le_bytes());
        directory.extend_from_slice(&[0; 12]);
        directory.extend_from_slice(&offset.to_le_bytes());
        directory.extend_from_slice(name.as_bytes());
    }
    let offset = output.len() as u32;
    output.extend_from_slice(&directory);
    output.extend_from_slice(&0x06054b50u32.to_le_bytes());
    output.extend_from_slice(&[0, 0, 0, 0, 4, 0, 4, 0]);
    output.extend_from_slice(&(directory.len() as u32).to_le_bytes());
    output.extend_from_slice(&offset.to_le_bytes());
    output.extend_from_slice(&0u16.to_le_bytes());
    output
}

pub fn export(path: &Path) -> Result<(), String> {
    if !path.is_absolute()
        || !path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("vsix"))
    {
        return Err("Choose an absolute .vsix output path.".into());
    }
    let parent = path.parent().ok_or("No extension output directory.")?;
    let mut temp = tempfile::NamedTempFile::new_in(parent).map_err(|error| error.to_string())?;
    temp.write_all(&archive())
        .map_err(|error| error.to_string())?;
    temp.persist(path)
        .map(|_| ())
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    #[test]
    fn bridge_only_accepts_bounded_single_agent_ids() {
        assert!(super::decode(
            br#"{"agent":"Claude","id":"00000000-0000-0000-0000-000000000001"}"#
        )
        .is_ok());
        assert!(
            super::decode(br#"{"agent":"Codex","id":"00000000-0000-0000-0000-000000000000"}"#)
                .is_err()
        );
        assert!(super::decode(
            br#"{"agent":"Codex","id":"00000000-0000-0000-0000-000000000001","text":"text"}"#
        )
        .is_err());
        assert_eq!(super::crc32(b"123456789"), 0xcbf43926);
    }
}
