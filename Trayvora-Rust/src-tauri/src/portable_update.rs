//! Signed, Rust-only portable updates. This module never applies or launches an update.
//! Publisher signs signing_bytes(payload) with the pinned Ed25519 key. No JSON key-order dependency.
use base64::{engine::general_purpose::STANDARD, Engine};
use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::sync::watch;

const MANIFEST_LIMIT: usize = 32 * 1024;
const ASSET_LIMIT: u64 = 512 * 1024 * 1024;
const DOMAIN: &[u8] = b"TRAYVORA-RUST-PORTABLE-UPDATE\0v1\0";
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Manifest {
    pub schema: u32,
    pub product: String,
    pub channel: String,
    pub artifact: String,
    pub arch: String,
    pub version: String,
    pub size: u64,
    pub sha256: String,
    pub asset_url: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Envelope {
    payload: Manifest,
    signature: String,
}
/// Consumed only in native Rust. Never accept trust key/origin from the manifest itself.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Policy {
    pub github_repository: Option<String>,
    pub manifest_url: String,
    pub approved_origin: String,
    pub public_key: String,
    pub current_version: String,
}
#[derive(Debug, Clone)]
pub struct VerifiedUpdate {
    envelope: Envelope,
}
impl VerifiedUpdate {
    /// Recheck this signed envelope in the native apply worker; never pass trusted flags.
    pub fn envelope_bytes(&self) -> Result<Vec<u8>, String> {
        serde_json::to_vec(&self.envelope)
            .map_err(|_| "Could not serialize the signed update manifest.".into())
    }
    pub fn manifest(&self) -> &Manifest {
        &self.envelope.payload
    }
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub received: u64,
    pub total: u64,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Staged {
    pub path: PathBuf,
    pub version: String,
    pub sha256: String,
}

/// Domain + schema LE32 + length-prefixed UTF-8 fields in fixed order + size LE64.
/// Every string prefix is its byte length as LE32; no normalization is performed.
pub fn signing_bytes(payload: &Manifest) -> Vec<u8> {
    let mut result = DOMAIN.to_vec();
    result.extend_from_slice(&payload.schema.to_le_bytes());
    for field in [
        &payload.product,
        &payload.channel,
        &payload.artifact,
        &payload.arch,
        &payload.version,
    ] {
        append(&mut result, field);
    }
    result.extend_from_slice(&payload.size.to_le_bytes());
    append(&mut result, &payload.sha256);
    append(&mut result, &payload.asset_url);
    result
}
fn append(target: &mut Vec<u8>, text: &str) {
    target.extend_from_slice(&(text.len() as u32).to_le_bytes());
    target.extend_from_slice(text.as_bytes());
}
fn version(text: &str) -> Result<[u64; 3], String> {
    let parts = text.split('.').collect::<Vec<_>>();
    if text.len() > 64 || parts.len() != 3 {
        return Err("Use a stable three-component update version.".into());
    }
    let mut result = [0; 3];
    for (index, part) in parts.iter().enumerate() {
        if part.is_empty()
            || !part.bytes().all(|b| b.is_ascii_digit())
            || (part.len() > 1 && part.starts_with('0'))
        {
            return Err("Invalid update version.".into());
        }
        result[index] = part.parse().map_err(|_| "Invalid update version.")?;
    }
    Ok(result)
}
fn architecture() -> &'static str {
    if cfg!(target_arch = "aarch64") {
        "windows-aarch64"
    } else {
        "windows-x86_64"
    }
}
fn origin_url(text: &str) -> Result<reqwest::Url, String> {
    if text.len() > 2048 {
        return Err("Update URL is too long.".into());
    }
    let url = reqwest::Url::parse(text).map_err(|_| "Invalid update URL.")?;
    if url.scheme() != "https"
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || url.query().is_some()
    {
        return Err(
            "Update URLs require direct HTTPS without credentials, queries or fragments.".into(),
        );
    }
    Ok(url)
}
fn approved(text: &str, policy: &Policy) -> Result<reqwest::Url, String> {
    let url = origin_url(text)?;
    let origin = origin_url(&policy.approved_origin)?;
    if origin.path() != "/" || url.origin() != origin.origin() {
        return Err("Update URL is outside the approved origin.".into());
    }
    Ok(url)
}
fn github_base(repository: &str) -> Result<String, String> {
    let (owner, repo) = repository
        .split_once('/')
        .ok_or("Invalid GitHub repository.")?;
    if !(1..=39).contains(&owner.len())
        || owner.starts_with('-')
        || owner.ends_with('-')
        || !owner
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        || !(1..=100).contains(&repo.len())
        || matches!(repo, "." | "..")
        || !repo
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_'))
    {
        return Err("Invalid GitHub repository.".into());
    }
    Ok(format!("https://github.com/{repository}/releases/download"))
}

fn key(policy: &Policy) -> Result<VerifyingKey, String> {
    approved(&policy.manifest_url, policy)?;
    if let Some(repo) = &policy.github_repository {
        let base = github_base(repo)?;
        if policy.approved_origin != "https://github.com"
            || policy.manifest_url != format!("{base}/trayvora-rust-channel/manifest.json")
        {
            return Err("Expected the pinned GitHub Releases manifest.".into());
        }
    }
    version(&policy.current_version)?;
    let bytes: [u8; 32] = STANDARD
        .decode(&policy.public_key)
        .map_err(|_| "Invalid update verification key.")?
        .try_into()
        .map_err(|_| "Invalid update verification key.")?;
    let key = VerifyingKey::from_bytes(&bytes).map_err(|_| "Invalid update verification key.")?;
    if key.is_weak() {
        return Err("Weak update verification key rejected.".into());
    }
    Ok(key)
}
fn verify(envelope: &Envelope, policy: &Policy) -> Result<(), String> {
    let key = key(policy)?;
    let payload = &envelope.payload;
    if payload.schema != 1
        || payload.product != "trayvora-rust"
        || payload.channel != "rust-portable"
        || payload.artifact != "portable-exe"
        || payload.arch != architecture()
    {
        return Err(
            "This update is not a compatible native Trayvora Rust portable release.".into(),
        );
    }
    let release_version = version(&payload.version)?;
    if !(256..=ASSET_LIMIT).contains(&payload.size) {
        return Err("Update size exceeds the portable update limits.".into());
    }
    if payload.sha256.len() != 64
        || !payload
            .sha256
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err("Invalid update SHA-256.".into());
    }
    let asset = approved(&payload.asset_url, policy)?;
    if let Some(repo) = &policy.github_repository {
        let base = github_base(repo)?;
        if payload.asset_url
            != format!(
                "{base}/trayvora-rust-v{}/Trayvora-Rust.exe",
                payload.version
            )
        {
            return Err(
                "Expected the versioned executable from the pinned GitHub repository.".into(),
            );
        }
    }
    if !asset.path().to_ascii_lowercase().ends_with(".exe") {
        return Err("Only a native portable EXE update is accepted.".into());
    }
    let bytes = STANDARD
        .decode(&envelope.signature)
        .map_err(|_| "Invalid update signature.")?;
    let signature = Signature::from_slice(&bytes).map_err(|_| "Invalid update signature.")?;
    key.verify_strict(&signing_bytes(payload), &signature)
        .map_err(|_| "Update signature verification failed.".to_string())?;
    if release_version <= version(&policy.current_version)? {
        return Err("No newer Rust portable update is available.".into());
    }
    Ok(())
}
/// Load an explicit local Rust release channel beside the application. Absence means disabled.
/// The local file contains only trust configuration; application version comes from native code.
pub fn load_policy(folder: &Path, current_version: &str) -> Result<Option<Policy>, String> {
    version(current_version)?;
    if !folder.is_absolute() {
        return Err("Update configuration requires an absolute application folder.".into());
    }
    for component in folder.ancestors() {
        reject_reparse(
            &std::fs::symlink_metadata(component)
                .map_err(|_| "Update configuration folder is unavailable.")?,
        )?;
    }
    let path = folder.join("update-channel.json");
    let metadata = match std::fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("Could not read update channel configuration.".into()),
    };
    reject_reparse(&metadata)?;
    if !metadata.is_file() || metadata.len() > 8192 {
        return Err("Invalid update channel configuration file.".into());
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(1).custom_flags(0x0020_0000);
    }
    let mut file = options
        .open(path)
        .map_err(|_| "Could not open update channel configuration.")?;
    let opened = file
        .metadata()
        .map_err(|_| "Could not inspect update channel configuration.")?;
    reject_reparse(&opened)?;
    if !opened.is_file() || opened.len() > 8192 {
        return Err("Invalid update channel configuration file.".into());
    }
    let mut bytes = Vec::new();
    Read::by_ref(&mut file)
        .take(8193)
        .read_to_end(&mut bytes)
        .map_err(|_| "Could not read update channel configuration.")?;
    if bytes.len() > 8192 {
        return Err("Update channel configuration is too large.".into());
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Config {
        github_repository: Option<String>,
        manifest_url: String,
        approved_origin: String,
        public_key: String,
    }
    let config: Config =
        serde_json::from_slice(&bytes).map_err(|_| "Invalid update channel configuration.")?;
    let policy = Policy {
        github_repository: config.github_repository,
        manifest_url: config.manifest_url,
        approved_origin: config.approved_origin,
        public_key: config.public_key,
        current_version: current_version.into(),
    };
    key(&policy)?;
    Ok(Some(policy))
}
pub fn validate_manifest(raw: &[u8], policy: &Policy) -> Result<VerifiedUpdate, String> {
    if raw.len() > MANIFEST_LIMIT {
        return Err("Update manifest is too large.".into());
    }
    let envelope: Envelope =
        serde_json::from_slice(raw).map_err(|_| "Invalid signed update manifest.")?;
    verify(&envelope, policy)?;
    Ok(VerifiedUpdate { envelope })
}
fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .https_only(true)
        .user_agent("Trayvora-Rust-Updater")
        .referer(false)
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(300))
        .build()
        .map_err(|_| "Could not initialize the update connection.".into())
}
async fn cancelled(cancel: &mut watch::Receiver<bool>) {
    loop {
        if *cancel.borrow() {
            return;
        }
        if cancel.changed().await.is_err() {
            return;
        }
    }
}
fn ensure_live(cancel: &watch::Receiver<bool>) -> Result<(), String> {
    if *cancel.borrow() || cancel.has_changed().is_err() {
        Err("Update cancelled.".into())
    } else {
        Ok(())
    }
}
// The publisher signs only stable URLs. GitHub's expiring CDN URL never enters the
// manifest, logs, error messages or persisted state. Only one extra GET is allowed.
fn github_redirect(policy: &Policy, location: &str) -> Result<reqwest::Url, String> {
    const PREFIX: &str =
        "https://release-assets.githubusercontent.com/github-production-release-asset/";
    const REJECT: &str = "Unexpected update redirect.";
    if policy.github_repository.is_none() || location.len() > 8192 || !location.starts_with(PREFIX)
    {
        return Err(REJECT.into());
    }
    let url = reqwest::Url::parse(location).map_err(|_| REJECT)?;
    let (repo_id, asset_id) = url
        .path()
        .strip_prefix("/github-production-release-asset/")
        .and_then(|value| value.split_once('/'))
        .ok_or(REJECT)?;
    if url.as_str() != location
        || url.fragment().is_some()
        || repo_id.is_empty()
        || !repo_id.bytes().all(|b| b.is_ascii_digit())
        || asset_id.is_empty()
        || !asset_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return Err(REJECT.into());
    }
    Ok(url)
}

// Callers have already verified the policy and the exact release path (including
// the signature for the EXE). Use a fresh GET without forwarding any headers.
async fn download(
    policy: &Policy,
    url: reqwest::Url,
    cancel: &mut watch::Receiver<bool>,
) -> Result<reqwest::Response, String> {
    let client = client()?;
    let get = |url| client.get(url).send();
    let mut response = tokio::select! {
        _ = cancelled(cancel) => return Err("Update cancelled.".into()),
        result = get(url) => result.map_err(|_| "Could not reach the update server.")?,
    };
    if response.status() == reqwest::StatusCode::FOUND {
        let location = response
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|value| value.to_str().ok())
            .ok_or("Invalid update redirect.")?;
        let target = github_redirect(policy, location)?;
        ensure_live(cancel)?;
        response = tokio::select! {
            _ = cancelled(cancel) => return Err("Update cancelled.".into()),
            result = get(target) => result.map_err(|_| "Could not download the GitHub release asset.")?,
        };
    }
    if response.status() != reqwest::StatusCode::OK {
        return Err(format!(
            "Update download failed (HTTP {}).",
            response.status().as_u16()
        ));
    }
    Ok(response)
}
pub async fn check(
    policy: &Policy,
    mut cancel: watch::Receiver<bool>,
) -> Result<VerifiedUpdate, String> {
    key(policy)?;
    ensure_live(&cancel)?;
    let url = approved(&policy.manifest_url, policy)?;
    let mut response = download(policy, url, &mut cancel).await?;
    if response
        .content_length()
        .is_some_and(|length| length > MANIFEST_LIMIT as u64)
    {
        return Err("Update manifest is too large.".into());
    }
    let mut raw = Vec::new();
    loop {
        let chunk = tokio::select! {_ = cancelled(&mut cancel)=>return Err("Update cancelled.".into()),chunk=response.chunk()=>chunk.map_err(|_|"Update manifest download interrupted.")?};
        let Some(chunk) = chunk else { break };
        if chunk.len() > MANIFEST_LIMIT.saturating_sub(raw.len()) {
            return Err("Update manifest is too large.".into());
        }
        raw.extend_from_slice(&chunk);
    }
    ensure_live(&cancel)?;
    validate_manifest(&raw, policy)
}
struct AssetState {
    received: u64,
    hash: Sha256,
}
impl AssetState {
    fn new() -> Self {
        Self {
            received: 0,
            hash: Sha256::new(),
        }
    }
    fn push(&mut self, bytes: &[u8], expected: u64) -> Result<(), String> {
        if bytes.len() as u64 > expected.saturating_sub(self.received) {
            return Err("Update download exceeds its signed size.".into());
        }
        self.received += bytes.len() as u64;
        self.hash.update(bytes);
        Ok(())
    }
    fn finish(self, payload: &Manifest) -> Result<(), String> {
        if self.received != payload.size {
            return Err("Update download ended before its signed size.".into());
        }
        let digest = format!("{:x}", self.hash.finalize());
        if digest != payload.sha256 {
            return Err("Update SHA-256 verification failed.".into());
        }
        Ok(())
    }
}
/// Download to an application-owned staging directory. Dropping/cancelling removes partial files.
/// Caller must retain the returned EXE without executing it until explicit update approval.
pub async fn stage(
    update: &VerifiedUpdate,
    policy: &Policy,
    directory: &Path,
    mut cancel: watch::Receiver<bool>,
    mut progress: impl FnMut(Progress),
) -> Result<Staged, String> {
    verify(&update.envelope, policy)?;
    ensure_live(&cancel)?;
    if !directory.is_absolute() {
        return Err("Update staging requires an absolute native directory.".into());
    }
    let directory = directory
        .canonicalize()
        .map_err(|_| "Update staging directory is unavailable.")?;
    if !directory.is_dir() {
        return Err("Update staging directory is unavailable.".into());
    }
    let payload = &update.envelope.payload;
    let url = approved(&payload.asset_url, policy)?;
    let mut response = download(policy, url, &mut cancel).await?;
    if response
        .content_length()
        .is_some_and(|length| length != payload.size)
    {
        return Err("Update HTTP size differs from its signed manifest.".into());
    }
    let mut temporary = tempfile::Builder::new()
        .prefix("trayvora-rust-")
        .suffix(".part")
        .tempfile_in(&directory)
        .map_err(|_| "Could not create the update staging file.")?;
    let mut state = AssetState::new();
    progress(Progress {
        received: 0,
        total: payload.size,
    });
    loop {
        let chunk = tokio::select! {_ = cancelled(&mut cancel)=>return Err("Update cancelled.".into()),chunk=response.chunk()=>chunk.map_err(|_|"Update asset download interrupted.")?};
        let Some(chunk) = chunk else { break };
        state.push(&chunk, payload.size)?;
        temporary
            .write_all(&chunk)
            .map_err(|_| "Could not write the update staging file.")?;
        progress(Progress {
            received: state.received,
            total: payload.size,
        });
    }
    state.finish(payload)?;
    ensure_live(&cancel)?;
    temporary
        .as_file()
        .sync_all()
        .map_err(|_| "Could not flush the verified update.")?;
    let mut file = temporary
        .reopen()
        .map_err(|_| "Could not inspect the verified update.")?;
    let mut header = Vec::new();
    Read::by_ref(&mut file)
        .take(65_536)
        .read_to_end(&mut header)
        .map_err(|_| "Could not inspect the verified update.")?;
    native_exe(&header)?;
    ensure_live(&cancel)?;
    let path = directory.join(format!(
        "trayvora-rust-{}-{}.exe",
        payload.version,
        uuid::Uuid::new_v4()
    ));
    temporary
        .persist_noclobber(&path)
        .map_err(|_| "Could not finalize the verified update.")?;
    Ok(Staged {
        path,
        version: payload.version.clone(),
        sha256: payload.sha256.clone(),
    })
}
/// Revalidate an already staged candidate immediately before the native worker uses it.
/// No path component may be a symbolic link or Windows reparse point. The Windows read
/// handle denies concurrent writes/deletes for the duration of verification. Callers must
/// protect their staging directory after return (or retain their own restrictive handle).
pub fn verify_staged(update: &VerifiedUpdate, policy: &Policy, path: &Path) -> Result<(), String> {
    verify(&update.envelope, policy)?;
    if !path.is_absolute() {
        return Err("The staged update path must be absolute.".into());
    }
    for component in path.ancestors() {
        let metadata = std::fs::symlink_metadata(component)
            .map_err(|_| "The staged update path is unavailable.")?;
        reject_reparse(&metadata)?;
    }
    let before =
        std::fs::symlink_metadata(path).map_err(|_| "The staged update is unavailable.")?;
    if !before.is_file() {
        return Err("The staged update must be a regular file.".into());
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(1).custom_flags(0x0020_0000); // FILE_SHARE_READ / FILE_FLAG_OPEN_REPARSE_POINT
    }
    let mut file = options
        .open(path)
        .map_err(|_| "Could not exclusively verify the staged update.")?;
    let metadata = file
        .metadata()
        .map_err(|_| "Could not inspect the staged update.")?;
    reject_reparse(&metadata)?;
    if !metadata.is_file() || metadata.len() != update.manifest().size {
        return Err("The staged update differs from its signed size.".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if before.dev() != metadata.dev() || before.ino() != metadata.ino() {
            return Err("The staged update changed while opening it.".into());
        }
    }
    let mut state = AssetState::new();
    let mut header = Vec::with_capacity(65_536);
    let mut buffer = [0u8; 65_536];
    loop {
        let count = file
            .read(&mut buffer)
            .map_err(|_| "Could not read the staged update.")?;
        if count == 0 {
            break;
        }
        state.push(&buffer[..count], update.manifest().size)?;
        let available = 65_536usize.saturating_sub(header.len()).min(count);
        header.extend_from_slice(&buffer[..available]);
    }
    state.finish(update.manifest())?;
    native_exe(&header)
}
fn reject_reparse(metadata: &std::fs::Metadata) -> Result<(), String> {
    if metadata.file_type().is_symlink() {
        return Err("Update paths cannot contain symbolic links or reparse points.".into());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return Err("Update paths cannot contain symbolic links or reparse points.".into());
        }
    }
    Ok(())
}
fn native_exe(bytes: &[u8]) -> Result<(), String> {
    fn u16_at(bytes: &[u8], offset: usize) -> Option<u16> {
        Some(u16::from_le_bytes(
            bytes.get(offset..offset.checked_add(2)?)?.try_into().ok()?,
        ))
    }
    fn u32_at(bytes: &[u8], offset: usize) -> Option<u32> {
        Some(u32::from_le_bytes(
            bytes.get(offset..offset.checked_add(4)?)?.try_into().ok()?,
        ))
    }
    let reject = || "Update asset is not a compatible native Rust portable EXE.".to_string();
    if bytes.get(..2) != Some(b"MZ") {
        return Err(reject());
    }
    let offset = u32_at(bytes, 0x3c).ok_or_else(reject)? as usize;
    if offset > 60_000 || bytes.get(offset..offset + 4) != Some(b"PE\0\0") {
        return Err(reject());
    }
    let expected = if cfg!(target_arch = "aarch64") {
        0xaa64
    } else {
        0x8664
    };
    let flags = u16_at(bytes, offset + 22).ok_or_else(reject)?;
    let optional = offset + 24;
    let size = u16_at(bytes, offset + 20).ok_or_else(reject)? as usize;
    if u16_at(bytes, offset + 4) != Some(expected)
        || flags & 2 == 0
        || flags & 0x2000 != 0
        || size < 240
        || bytes.get(optional..optional + size).is_none()
        || u16_at(bytes, optional) != Some(0x20b)
    {
        return Err(reject());
    }
    let directories = u32_at(bytes, optional + 108).ok_or_else(reject)?;
    if directories < 15
        || u32_at(bytes, optional + 112 + 14 * 8) != Some(0)
        || u32_at(bytes, optional + 116 + 14 * 8) != Some(0)
    {
        return Err(
            "Managed/.NET update assets are not accepted by the Rust update channel.".into(),
        );
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};
    fn fixture() -> (Policy, Envelope, SigningKey) {
        let signer = SigningKey::from_bytes(&[7; 32]);
        let policy = Policy {
            github_repository: None,
            manifest_url: "https://updates.example.test/rust/manifest.json".into(),
            approved_origin: "https://updates.example.test".into(),
            public_key: STANDARD.encode(signer.verifying_key().as_bytes()),
            current_version: "0.1.0".into(),
        };
        let payload = Manifest {
            schema: 1,
            product: "trayvora-rust".into(),
            channel: "rust-portable".into(),
            artifact: "portable-exe".into(),
            arch: architecture().into(),
            version: "0.2.0".into(),
            size: 256,
            sha256: format!("{:x}", Sha256::digest([0; 256])),
            asset_url: "https://updates.example.test/rust/trayvora.exe".into(),
        };
        let signature = STANDARD.encode(signer.sign(&signing_bytes(&payload)).to_bytes());
        (policy, Envelope { payload, signature }, signer)
    }
    #[test]
    fn valid_signature_ignores_json_order_but_binds_every_field() {
        let (policy, envelope, _) = fixture();
        let raw = serde_json::to_vec(&envelope).unwrap();
        assert!(validate_manifest(&raw, &policy).is_ok());
        for field in [
            "product", "channel", "artifact", "arch", "version", "size", "sha256", "assetUrl",
        ] {
            let mut value = serde_json::to_value(&envelope).unwrap();
            value["payload"][field] = if field == "size" {
                serde_json::json!(257)
            } else {
                serde_json::json!("changed")
            };
            assert!(
                validate_manifest(&serde_json::to_vec(&value).unwrap(), &policy).is_err(),
                "{field}"
            );
        }
        let mut changed = envelope.clone();
        changed.payload.version = "0.3.0".into();
        assert!(verify(&changed, &policy).is_err());
    }
    #[test]
    fn pinned_origin_key_and_native_channel_are_mandatory() {
        let (policy, mut envelope, signer) = fixture();
        for url in [
            "http://updates.example.test/a.exe",
            "https://other.example.test/a.exe",
            "https://user:pass@updates.example.test/a.exe",
            "https://updates.example.test/a.zip",
            "https://updates.example.test/a.exe?token=x",
        ] {
            envelope.payload.asset_url = url.into();
            envelope.signature =
                STANDARD.encode(signer.sign(&signing_bytes(&envelope.payload)).to_bytes());
            assert!(verify(&envelope, &policy).is_err());
        }
        assert!(version("01.2.3").is_err());
        assert!(version("1.2.3-beta").is_err());
        let (mut policy, envelope, _) = fixture();
        policy.current_version = "0.2.0".into();
        assert!(verify(&envelope, &policy).is_err());
    }
    #[test]
    fn asset_byte_count_and_hash_are_bounded() {
        let (_, envelope, _) = fixture();
        let mut state = AssetState::new();
        assert!(state.push(&[0; 257], 256).is_err());
        let mut state = AssetState::new();
        state.push(&[0; 255], 256).unwrap();
        assert!(state.finish(&envelope.payload).is_err());
        let mut state = AssetState::new();
        state.push(&[1; 256], 256).unwrap();
        assert!(state.finish(&envelope.payload).is_err());
        let mut state = AssetState::new();
        state.push(&[0; 256], 256).unwrap();
        assert!(state.finish(&envelope.payload).is_ok());
    }
    #[test]
    fn rejects_managed_and_wrong_machine_executables() {
        let mut bytes = vec![0u8; 512];
        bytes[..2].copy_from_slice(b"MZ");
        bytes[0x3c..0x40].copy_from_slice(&64u32.to_le_bytes());
        bytes[64..68].copy_from_slice(b"PE\0\0");
        let machine: u16 = if cfg!(target_arch = "aarch64") {
            0xaa64
        } else {
            0x8664
        };
        bytes[68..70].copy_from_slice(&machine.to_le_bytes());
        bytes[84..86].copy_from_slice(&240u16.to_le_bytes());
        bytes[86..88].copy_from_slice(&2u16.to_le_bytes());
        bytes[88..90].copy_from_slice(&0x20bu16.to_le_bytes());
        bytes[196..200].copy_from_slice(&16u32.to_le_bytes());
        assert!(native_exe(&bytes).is_ok());
        bytes[312..316].copy_from_slice(&1u32.to_le_bytes());
        assert!(native_exe(&bytes).is_err());
        bytes[312..316].fill(0);
        bytes[68..70].fill(0);
        assert!(native_exe(&bytes).is_err());
    }
    #[tokio::test]
    async fn already_cancelled_or_closed_request_never_downloads() {
        let (policy, _, _) = fixture();
        let (sender, receiver) = watch::channel(true);
        assert!(check(&policy, receiver)
            .await
            .unwrap_err()
            .contains("cancelled"));
        drop(sender);
        let (sender, receiver) = watch::channel(false);
        drop(sender);
        assert!(check(&policy, receiver)
            .await
            .unwrap_err()
            .contains("cancelled"));
    }
    #[test]
    fn stale_unsigned_manifest_is_never_reported_as_trusted_current() {
        let (policy, mut envelope, _) = fixture();
        envelope.payload.version = policy.current_version.clone();
        assert!(verify(&envelope, &policy)
            .unwrap_err()
            .contains("signature"));
    }
    #[test]
    fn envelope_round_trip_and_staged_recheck_reject_tampering() {
        let (policy, mut envelope, signer) = fixture();
        let mut bytes = vec![0u8; 512];
        bytes[..2].copy_from_slice(b"MZ");
        bytes[0x3c..0x40].copy_from_slice(&64u32.to_le_bytes());
        bytes[64..68].copy_from_slice(b"PE\0\0");
        let machine: u16 = if cfg!(target_arch = "aarch64") {
            0xaa64
        } else {
            0x8664
        };
        bytes[68..70].copy_from_slice(&machine.to_le_bytes());
        bytes[84..86].copy_from_slice(&240u16.to_le_bytes());
        bytes[86..88].copy_from_slice(&2u16.to_le_bytes());
        bytes[88..90].copy_from_slice(&0x20bu16.to_le_bytes());
        bytes[196..200].copy_from_slice(&16u32.to_le_bytes());
        envelope.payload.size = bytes.len() as u64;
        envelope.payload.sha256 = format!("{:x}", Sha256::digest(&bytes));
        envelope.signature =
            STANDARD.encode(signer.sign(&signing_bytes(&envelope.payload)).to_bytes());
        let verified = validate_manifest(&serde_json::to_vec(&envelope).unwrap(), &policy).unwrap();
        let copy = validate_manifest(&verified.envelope_bytes().unwrap(), &policy).unwrap();
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("candidate.exe");
        std::fs::write(&path, &bytes).unwrap();
        verify_staged(&copy, &policy, &path).unwrap();
        bytes[500] = 1;
        std::fs::write(&path, &bytes).unwrap();
        assert!(verify_staged(&copy, &policy, &path).is_err());
        std::fs::write(&path, [0; 2]).unwrap();
        assert!(verify_staged(&copy, &policy, &path).is_err());
        assert!(verify_staged(&copy, &policy, Path::new("relative.exe")).is_err());
    }
    #[test]
    fn github_release_requires_exact_repository_tag_and_signature() {
        let (mut policy, mut envelope, signer) = fixture();
        let base = "https://github.com/example/Trayvora/releases/download";
        policy.approved_origin = "https://github.com".into();
        policy.github_repository = Some("example/Trayvora".into());
        policy.manifest_url = format!("{base}/trayvora-rust-channel/manifest.json");
        let dir = tempfile::tempdir().unwrap();
        let config = serde_json::json!({"manifestUrl":policy.manifest_url,"approvedOrigin":policy.approved_origin,"publicKey":policy.public_key,"githubRepository":"example/Trayvora"});
        std::fs::write(
            dir.path().join("update-channel.json"),
            serde_json::to_vec(&config).unwrap(),
        )
        .unwrap();
        assert_eq!(load_policy(dir.path(), "0.1.0").unwrap().unwrap(), policy);
        let asset = format!("{base}/trayvora-rust-v0.2.0/Trayvora-Rust.exe");
        envelope.payload.asset_url = asset.clone();
        assert!(verify(&envelope, &policy).is_err());
        envelope.signature =
            STANDARD.encode(signer.sign(&signing_bytes(&envelope.payload)).to_bytes());
        verify(&envelope, &policy).unwrap();
        for bad in [
            asset.replace("example/", "other/"),
            asset.replace("v0.2.0", "v0.1.0"),
            asset.replace("Trayvora-Rust.exe", "setup.exe"),
            asset.replace("Trayvora-Rust.exe", "other/../Trayvora-Rust.exe"),
            format!("{asset}?token=foo"),
        ] {
            envelope.payload.asset_url = bad;
            envelope.signature =
                STANDARD.encode(signer.sign(&signing_bytes(&envelope.payload)).to_bytes());
            assert!(verify(&envelope, &policy).is_err());
        }
        policy.manifest_url = policy.manifest_url.replace("example/", "other/");
        assert!(key(&policy).is_err());
        for invalid in [
            "example/..",
            "example/./app",
            "bad/path/repo",
            "bad/repo%2fapp",
            "bad//repo",
        ] {
            assert!(github_base(invalid).is_err());
        }
    }
    #[test]
    fn only_github_policies_allow_a_release_asset_redirect() {
        let (mut policy, _, _) = fixture();
        let target = "https://release-assets.githubusercontent.com/github-production-release-asset/123/ab-cd?sig=example";
        assert!(github_redirect(&policy, target).is_err());
        policy.github_repository = Some("example/app".into());
        policy.approved_origin = "https://github.com".into();
        policy.manifest_url =
            "https://github.com/example/app/releases/download/trayvora-rust-channel/manifest.json"
                .into();
        assert_eq!(github_redirect(&policy, target).unwrap().as_str(), target);
        for bad in [
            target.replace("https:", "http:"),
            target.replace("https://", "https://user@"),
            target.replace(".com/", ".com.evil.example/"),
            target.replace(".com/", ".com:443/"),
            target.replace(".com/", ".com@evil.example/"),
            target.replace("/123/", "/../"),
            target.replace("/123/", "/123/x/"),
            target.replace("/123/", "/%2f/"),
            format!("{target}#fragment"),
            format!("{target}{}", "x".repeat(8192)),
            policy.manifest_url.clone(),
        ] {
            assert!(github_redirect(&policy, &bad).is_err());
        }
    }
    #[test]
    fn local_policy_is_bounded_strict_and_optional() {
        let (policy, _, _) = fixture();
        let folder = tempfile::tempdir().unwrap();
        assert!(load_policy(folder.path(), "0.1.0").unwrap().is_none());
        let path = folder.path().join("update-channel.json");
        let config = serde_json::json!({"manifestUrl":policy.manifest_url,"approvedOrigin":policy.approved_origin,"publicKey":policy.public_key});
        std::fs::write(&path, serde_json::to_vec(&config).unwrap()).unwrap();
        assert_eq!(
            load_policy(folder.path(), "0.1.1")
                .unwrap()
                .unwrap()
                .current_version,
            "0.1.1"
        );
        let mut config = config;
        config["currentVersion"] = serde_json::json!("99.0.0");
        std::fs::write(&path, serde_json::to_vec(&config).unwrap()).unwrap();
        assert!(load_policy(folder.path(), "0.1.0").is_err());
        std::fs::write(&path, vec![b' '; 8193]).unwrap();
        assert!(load_policy(folder.path(), "0.1.0").is_err());
    }
}
