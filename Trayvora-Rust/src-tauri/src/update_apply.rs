//! Private portable updater worker. Only an explicit native Update action may call start_worker.
use crate::portable_update::{self, Policy, VerifiedUpdate};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};
const LIMIT: u64 = 512 * 1024 * 1024;
const PLAN_LIMIT: u64 = 64 * 1024;
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Plan {
    target: PathBuf,
    parent_pid: u32,
    parent_created: u64,
    nonce: String,
    old_sha256: String,
    old_version: String,
    new_version: String,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Ready {
    nonce: String,
    pid: u32,
    parent_pid: u32,
}
fn reparse(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}
fn safe(path: &Path) -> Result<(), String> {
    if !path.is_absolute() {
        return Err("Update paths must be absolute.".into());
    }
    for part in path.ancestors() {
        match fs::symlink_metadata(part) {
            Ok(m) if reparse(&m) => {
                return Err("Update paths cannot contain links or reparse points.".into())
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err("Could not inspect update paths.".into()),
        }
    }
    Ok(())
}
fn allowed_target(path: &Path) -> bool {
    path.file_name().and_then(|v| v.to_str()).is_some_and(|v| {
        v.eq_ignore_ascii_case("Trayvora.exe") || v.eq_ignore_ascii_case("Trayvora-Rust.exe")
    })
}
fn same_path(a: &Path, b: &Path) -> bool {
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => {
            #[cfg(windows)]
            {
                a.to_string_lossy()
                    .eq_ignore_ascii_case(&b.to_string_lossy())
            }
            #[cfg(not(windows))]
            {
                a == b
            }
        }
        _ => false,
    }
}
fn write_new(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(path)
        .map_err(|_| "Could not create private updater file.")?;
    file.write_all(bytes)
        .map_err(|_| "Could not write private updater file.")?;
    file.sync_all()
        .map_err(|_| "Could not flush private updater file.".into())
}
fn read_small(path: &Path) -> Result<Vec<u8>, String> {
    safe(path)?;
    let m = fs::symlink_metadata(path).map_err(|_| "Updater file unavailable.")?;
    if !m.is_file() || m.len() > PLAN_LIMIT {
        return Err("Invalid private updater file.".into());
    }
    let mut b = vec![];
    fs::File::open(path)
        .map_err(|_| "Updater file unavailable.")?
        .take(PLAN_LIMIT + 1)
        .read_to_end(&mut b)
        .map_err(|_| "Could not read private updater file.")?;
    if b.len() as u64 > PLAN_LIMIT {
        return Err("Private updater file too large.".into());
    }
    Ok(b)
}
fn digest(path: &Path) -> Result<String, String> {
    safe(path)?;
    let m = fs::metadata(path).map_err(|_| "Updater binary unavailable.")?;
    if !m.is_file() || m.len() > LIMIT {
        return Err("Invalid updater binary size.".into());
    }
    let mut file = fs::File::open(path).map_err(|_| "Could not read updater binary.")?;
    let mut hash = Sha256::new();
    let mut b = [0; 65536];
    let mut size = 0;
    loop {
        let n = file
            .read(&mut b)
            .map_err(|_| "Could not hash updater binary.")?;
        if n == 0 {
            break;
        }
        size += n as u64;
        if size > LIMIT {
            return Err("Updater binary grew past limit.".into());
        }
        hash.update(&b[..n]);
    }
    Ok(format!("{:x}", hash.finalize()))
}
fn copy_new(source: &Path, target: &Path) -> Result<(), String> {
    safe(source)?;
    safe(target)?;
    let mut source = fs::File::open(source).map_err(|_| "Could not open update source.")?;
    let mut target = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(target)
        .map_err(|_| "Could not reserve updater destination.")?;
    let written = std::io::copy(&mut Read::take(&mut source, LIMIT + 1), &mut target)
        .map_err(|_| "Could not stage update binary.")?;
    if written > LIMIT {
        return Err("Update binary exceeds limit.".into());
    }
    target
        .sync_all()
        .map_err(|_| "Could not flush staged binary.".into())
}
fn stage_for(worker: &Path, target: &Path) -> Result<PathBuf, String> {
    safe(worker)?;
    safe(target)?;
    if !allowed_target(target) || worker.file_name().and_then(|s| s.to_str()) != Some("worker.exe")
    {
        return Err("Invalid updater worker identity.".into());
    }
    let stage = worker.parent().ok_or("Missing updater stage")?;
    let root = stage.parent().ok_or("Missing updater root")?;
    if uuid::Uuid::parse_str(stage.file_name().and_then(|s| s.to_str()).unwrap_or("")).is_err()
        || root.file_name().and_then(|s| s.to_str()) != Some(".trayvora-update")
        || root.parent() != target.parent()
    {
        return Err("Updater stage is not beside its target application.".into());
    }
    Ok(stage.into())
}
#[cfg(windows)]
struct Parent(usize);
#[cfg(windows)]
impl Drop for Parent {
    fn drop(&mut self) {
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(self.0 as _);
        }
    }
}
#[cfg(windows)]
fn parent(pid: u32, target: &Path, expected: Option<u64>) -> Result<(Parent, u64), String> {
    use windows_sys::Win32::{
        Foundation::FILETIME,
        System::Threading::{
            GetProcessTimes, OpenProcess, QueryFullProcessImageNameW, WaitForSingleObject,
            PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
        },
    };
    let handle = unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            0,
            pid,
        )
    };
    if handle.is_null() {
        return Err("Original application process is unavailable.".into());
    }
    let guard = Parent(handle as usize);
    let mut image = vec![0u16; 32768];
    let mut len = image.len() as u32;
    if unsafe { QueryFullProcessImageNameW(handle, 0, image.as_mut_ptr(), &mut len) } == 0 {
        return Err("Could not verify original application identity.".into());
    }
    let actual = PathBuf::from(
        String::from_utf16(&image[..len as usize]).map_err(|_| "Invalid original process path")?,
    );
    if !same_path(&actual, target) {
        return Err("Original application process has the wrong executable.".into());
    }
    let mut created: FILETIME = unsafe { std::mem::zeroed() };
    let mut exited = created;
    let mut kernel = created;
    let mut user = created;
    if unsafe { GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user) } == 0 {
        return Err("Could not verify original process start time.".into());
    }
    let stamp = ((created.dwHighDateTime as u64) << 32) | created.dwLowDateTime as u64;
    if expected.is_some_and(|v| v != stamp) || unsafe { WaitForSingleObject(handle, 0) } != 258 {
        return Err("Original application is no longer the expected live process.".into());
    }
    Ok((guard, stamp))
}
/// Returns only after the worker verified the live parent and wrote an exact nonce handshake.
/// Caller may then exit the application; startup must route --apply-portable-update early.
pub async fn start_worker(
    target: &Path,
    update: &VerifiedUpdate,
    policy: &Policy,
    candidate: &Path,
) -> Result<(), String> {
    #[cfg(not(windows))]
    {
        let _ = (target, update, policy, candidate);
        return Err("Portable updates are available on Windows.".into());
    }
    #[cfg(windows)]
    {
        let target = target.to_owned();
        let candidate = candidate.to_owned();
        let policy = policy.clone();
        let envelope = update.envelope_bytes()?;
        tokio::task::spawn_blocking(move||{
  let current=std::env::current_exe().map_err(|_|"Could not find current application")?;if !allowed_target(&target)||!same_path(&current,&target){return Err("Updater target must be this running Trayvora Rust application.".into());}safe(&target)?;
  let verified=portable_update::validate_manifest(&envelope,&policy)?;portable_update::verify_staged(&verified,&policy,&candidate)?;
  let (_,created)=parent(std::process::id(),&target,None)?;
  let root=target.parent().ok_or("Missing app folder")?.join(".trayvora-update");safe(&root)?;fs::create_dir_all(&root).map_err(|_|"Could not create updater staging folder")?;
  let nonce=uuid::Uuid::new_v4().to_string();let stage=root.join(&nonce);fs::create_dir(&stage).map_err(|_|"Could not reserve updater staging folder")?;
  let worker=stage.join("worker.exe");copy_new(&current,&worker)?;copy_new(&candidate,&stage.join("candidate.exe"))?;
  // Revalidate the staged COPY, not just its original download path.
  portable_update::verify_staged(&verified,&policy,&stage.join("candidate.exe"))?;
  let plan=Plan{target:target.clone(),parent_pid:std::process::id(),parent_created:created,nonce:nonce.clone(),old_sha256:digest(&current)?,old_version:crate::package_check::VERSION.into(),new_version:verified.manifest().version.clone()};
  write_new(&stage.join("manifest.json"),&envelope)?;write_new(&stage.join("plan.json"),&serde_json::to_vec(&plan).map_err(|_|"Could not serialize update plan")?)?;
  use std::os::windows::process::CommandExt;let mut child=Command::new(&worker).arg("--apply-portable-update").arg(stage.join("plan.json")).current_dir(&stage).creation_flags(0x08000000).spawn().map_err(|_|"Could not start updater worker")?;
  let deadline=Instant::now()+Duration::from_secs(120);
  while Instant::now()<deadline {
   if child.try_wait().map_err(|_|"Could not inspect updater worker")?.is_some(){return Err("Updater worker could not prepare installation; the running app is unchanged.".into());}
   if let Ok(bytes)=read_small(&stage.join("ready.json")){if let Ok(ready)=serde_json::from_slice::<Ready>(&bytes){if ready.nonce==nonce&&ready.pid==child.id()&&ready.parent_pid==std::process::id(){return Ok(());}}}
   std::thread::sleep(Duration::from_millis(50));
  }
  let _=child.kill();let _=child.wait();Err("Updater worker did not confirm readiness; the running app is unchanged.".into())
 }).await.map_err(|_|"Updater preparation worker failed")?
    }
}
/// Early CLI worker entry. No paths/policy are accepted from frontend commands.
pub fn run_worker(plan_path: &Path) -> Result<(), String> {
    #[cfg(not(windows))]
    {
        let _ = plan_path;
        return Err("Portable updates are available on Windows.".into());
    }
    #[cfg(windows)]
    {
        let current = std::env::current_exe().map_err(|_| "Could not identify updater worker")?;
        let plan: Plan = serde_json::from_slice(&read_small(plan_path)?)
            .map_err(|_| "Invalid private update plan")?;
        let stage = stage_for(&current, &plan.target)?;
        if plan_path != stage.join("plan.json")
            || stage.file_name().and_then(|s| s.to_str()) != Some(plan.nonce.as_str())
            || plan.parent_pid == std::process::id()
        {
            return Err("Updater plan scope mismatch.".into());
        }
        let policy = portable_update::load_policy(
            plan.target.parent().ok_or("Missing app folder")?,
            crate::package_check::VERSION,
        )?
        .ok_or("Rust update channel is not configured.")?;
        let update = portable_update::validate_manifest(
            &read_small(&stage.join("manifest.json"))?,
            &policy,
        )?;
        if update.manifest().version != plan.new_version
            || plan.old_version != crate::package_check::VERSION
        {
            return Err("Updater plan version scope mismatch.".into());
        }
        let candidate = stage.join("candidate.exe");
        // Deny write/delete while verifying and copying candidate; no post-hash replacement race.
        use std::os::windows::fs::OpenOptionsExt;
        let _candidate_guard = fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&candidate)
            .map_err(|_| "Could not lock staged update")?;
        portable_update::verify_staged(&update, &policy, &candidate)?;
        if digest(&current)? != plan.old_sha256 || digest(&plan.target)? != plan.old_sha256 {
            return Err("Updater worker is not a copy of the original application.".into());
        }
        let (parent, _) = parent(plan.parent_pid, &plan.target, Some(plan.parent_created))?;
        write_new(
            &stage.join("ready.json"),
            &serde_json::to_vec(&Ready {
                nonce: plan.nonce.clone(),
                pid: std::process::id(),
                parent_pid: plan.parent_pid,
            })
            .map_err(|_| "Could not serialize readiness")?,
        )?;
        let waited = unsafe {
            windows_sys::Win32::System::Threading::WaitForSingleObject(parent.0 as _, 60_000)
        };
        if waited != windows_sys::Win32::Foundation::WAIT_OBJECT_0 {
            return Err("Original app did not exit; update was not applied.".into());
        }
        if digest(&plan.target)? != plan.old_sha256 {
            return Err("Original app changed before replacement; update cancelled.".into());
        }
        let result = apply_files(&stage, &plan.target, || {
            let mut child = Command::new(&plan.target)
                .arg("--portable-update-health")
                .arg(stage.join("plan.json"))
                .current_dir(plan.target.parent().unwrap())
                .spawn()
                .map_err(|_| "Could not launch the updated app.".to_string())?;
            let result =
                wait_for_boot(&stage, &plan, child.id(), &update.manifest().sha256, || {
                    child
                        .try_wait()
                        .map(|s| s.is_some())
                        .map_err(|_| "Could not inspect updated application.".into())
                });
            if result.is_err() {
                let _ = child.kill();
                let _ = child.wait();
            }
            result
        });
        if result.is_err() && digest(&plan.target).is_ok_and(|hash| hash == plan.old_sha256) {
            // Parent has already exited. If replacement failed or rollback restored the exact
            // old binary, bring the known original back without passing any update arguments.
            let _ = Command::new(&plan.target)
                .current_dir(plan.target.parent().unwrap())
                .spawn();
        }
        let status = if result.is_ok() {
            b"{\"status\":\"installed\"}".as_slice()
        } else {
            b"{\"status\":\"failed\"}".as_slice()
        };
        let _ = write_new(&stage.join("update-result.json"), status);
        result
    }
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Boot {
    nonce: String,
    pid: u32,
    worker_pid: u32,
    version: String,
    sha256: String,
}
fn valid_boot(boot: &Boot, plan: &Plan, pid: u32, worker_pid: u32, sha256: &str) -> bool {
    boot.nonce == plan.nonce
        && boot.pid == pid
        && boot.worker_pid == worker_pid
        && boot.version == plan.new_version
        && boot.sha256 == sha256
}
fn wait_for_boot(
    stage: &Path,
    plan: &Plan,
    pid: u32,
    hash: &str,
    mut exited: impl FnMut() -> Result<bool, String>,
) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        if exited()? {
            return Err("Updated application exited before confirming startup.".into());
        }
        if let Ok(bytes) = read_small(&stage.join("boot.json")) {
            if let Ok(boot) = serde_json::from_slice::<Boot>(&bytes) {
                if valid_boot(&boot, plan, pid, std::process::id(), hash) {
                    return Ok(());
                }
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Err("Updated application did not confirm healthy startup within 30 seconds.".into())
}
/// Called only after main React UI has mounted. The plan comes from the early CLI argument,
/// never a path supplied by the webview. Validates exact live worker and signed executable scope.
pub fn acknowledge_startup(plan_path: &Path) -> Result<(), String> {
    #[cfg(not(windows))]
    {
        let _ = plan_path;
        return Err("Portable updates are available on Windows.".into());
    }
    #[cfg(windows)]
    {
        let current = std::env::current_exe().map_err(|_| "Could not identify updated app")?;
        let plan: Plan = serde_json::from_slice(&read_small(plan_path)?)
            .map_err(|_| "Invalid update startup plan")?;
        if !same_path(&current, &plan.target) || !allowed_target(&current) {
            return Err("Update startup target mismatch.".into());
        }
        let stage = plan_path.parent().ok_or("Missing startup plan stage")?;
        if plan_path != stage.join("plan.json")
            || stage.file_name().and_then(|s| s.to_str()) != Some(plan.nonce.as_str())
        {
            return Err("Update startup plan scope mismatch.".into());
        }
        stage_for(&stage.join("worker.exe"), &current)?;
        let ready: Ready = serde_json::from_slice(&read_small(&stage.join("ready.json"))?)
            .map_err(|_| "Updater readiness is unavailable")?;
        if ready.nonce != plan.nonce
            || ready.parent_pid != plan.parent_pid
            || ready.pid == std::process::id()
        {
            return Err("Updater readiness scope mismatch.".into());
        }
        let (_worker, _) = parent(ready.pid, &stage.join("worker.exe"), None)?;
        let policy = portable_update::load_policy(
            current.parent().ok_or("Missing app directory")?,
            &plan.old_version,
        )?
        .ok_or("Rust update channel is not configured.")?;
        let update = portable_update::validate_manifest(
            &read_small(&stage.join("manifest.json"))?,
            &policy,
        )?;
        if update.manifest().version != plan.new_version
            || plan.new_version != crate::package_check::VERSION
        {
            return Err("Updated binary does not match the signed release version.".into());
        }
        portable_update::verify_staged(&update, &policy, &current)?;
        let boot = Boot {
            nonce: plan.nonce,
            pid: std::process::id(),
            worker_pid: ready.pid,
            version: plan.new_version,
            sha256: update.manifest().sha256.clone(),
        };
        write_new(
            &stage.join("boot.json"),
            &serde_json::to_vec(&boot).map_err(|_| "Could not encode startup acknowledgement")?,
        )
    }
}

fn apply_files(
    stage: &Path,
    target: &Path,
    launch: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    safe(stage)?;
    safe(target)?;
    let backup = stage.join("backup.exe");
    let replacement = stage.join("replacement.exe");
    copy_new(target, &backup)?;
    copy_new(&stage.join("candidate.exe"), &replacement)?;
    fs::rename(&replacement, target)
        .map_err(|_| "Could not replace the application; original and backup are preserved.")?;
    if let Err(error) = launch() {
        if fs::rename(&backup, target).is_err() {
            return Err("Updated app could not launch and rollback failed; backup is preserved in updater staging.".into());
        }
        return Err(format!("{error} Original application restored."));
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stage_scope_cannot_target_neighbor_or_data() {
        let root = tempfile::tempdir().unwrap();
        let stage = root
            .path()
            .join(".trayvora-update")
            .join(uuid::Uuid::new_v4().to_string());
        fs::create_dir_all(&stage).unwrap();
        let worker = stage.join("worker.exe");
        fs::write(&worker, b"old").unwrap();
        assert!(stage_for(&worker, &root.path().join("Trayvora-Rust.exe")).is_ok());
        assert!(stage_for(&worker, &root.path().join("trayvora-data/settings.json")).is_err());
        assert!(stage_for(&worker, &root.path().join("other/Trayvora-Rust.exe")).is_err());
    }
    #[test]
    fn failed_launch_restores_original_and_preserves_data() {
        let root = tempfile::tempdir().unwrap();
        let stage = root.path().join("stage");
        fs::create_dir(&stage).unwrap();
        let target = root.path().join("app.exe");
        fs::write(&target, b"old").unwrap();
        fs::write(stage.join("candidate.exe"), b"new").unwrap();
        let data = root.path().join("trayvora-data");
        fs::create_dir(&data).unwrap();
        fs::write(data.join("settings.json"), b"mine").unwrap();
        assert!(apply_files(&stage, &target, || Err("synthetic failure".into())).is_err());
        assert_eq!(fs::read(target).unwrap(), b"old");
        assert_eq!(fs::read(data.join("settings.json")).unwrap(), b"mine");
    }
    #[test]
    fn successful_replacement_touches_only_binary_and_keeps_backup() {
        let root = tempfile::tempdir().unwrap();
        let stage = root.path().join("stage");
        fs::create_dir(&stage).unwrap();
        let target = root.path().join("app.exe");
        fs::write(&target, b"old").unwrap();
        fs::write(stage.join("candidate.exe"), b"new").unwrap();
        apply_files(&stage, &target, || Ok(())).unwrap();
        assert_eq!(fs::read(target).unwrap(), b"new");
        assert_eq!(fs::read(stage.join("backup.exe")).unwrap(), b"old");
    }
    #[test]
    fn copy_never_clobbers_existing_file() {
        let root = tempfile::tempdir().unwrap();
        let a = root.path().join("a");
        let b = root.path().join("b");
        fs::write(&a, b"new").unwrap();
        fs::write(&b, b"mine").unwrap();
        assert!(copy_new(&a, &b).is_err());
        assert_eq!(fs::read(b).unwrap(), b"mine");
    }
}

#[cfg(test)]
mod boot_tests {
    use super::*;
    fn plan(target: PathBuf) -> Plan {
        Plan {
            target,
            parent_pid: 7,
            parent_created: 9,
            nonce: uuid::Uuid::new_v4().to_string(),
            old_sha256: "old".into(),
            old_version: "0.1.0".into(),
            new_version: "0.2.0".into(),
        }
    }
    #[test]
    fn boot_ack_requires_exact_pid_nonce_worker_version_and_digest() {
        let p = plan(PathBuf::from("unused"));
        let mut b = Boot {
            nonce: p.nonce.clone(),
            pid: 11,
            worker_pid: 13,
            version: "0.2.0".into(),
            sha256: "new".into(),
        };
        assert!(valid_boot(&b, &p, 11, 13, "new"));
        b.pid = 12;
        assert!(!valid_boot(&b, &p, 11, 13, "new"));
        b.pid = 11;
        b.nonce = "wrong".into();
        assert!(!valid_boot(&b, &p, 11, 13, "new"));
        b.nonce = p.nonce.clone();
        b.version = "0.1.0".into();
        assert!(!valid_boot(&b, &p, 11, 13, "new"));
        b.version = "0.2.0".into();
        assert!(!valid_boot(&b, &p, 11, 14, "new"));
        assert!(!valid_boot(&b, &p, 11, 13, "wrong"));
    }
    #[test]
    fn early_exit_health_failure_rolls_back_without_running_a_process() {
        let root = tempfile::tempdir().unwrap();
        let stage = root.path().join("stage");
        fs::create_dir(&stage).unwrap();
        let target = root.path().join("app.exe");
        fs::write(&target, b"old").unwrap();
        fs::write(stage.join("candidate.exe"), b"new").unwrap();
        let p = plan(target.clone());
        let result = apply_files(&stage, &target, || {
            wait_for_boot(&stage, &p, 11, "new", || Ok(true))
        });
        assert!(result
            .unwrap_err()
            .contains("Original application restored"));
        assert_eq!(fs::read(target).unwrap(), b"old");
    }
    #[test]
    fn acknowledged_health_keeps_new_binary_and_backup_without_running_a_process() {
        let root = tempfile::tempdir().unwrap();
        let stage = root.path().join("stage");
        fs::create_dir(&stage).unwrap();
        let target = root.path().join("app.exe");
        fs::write(&target, b"old").unwrap();
        fs::write(stage.join("candidate.exe"), b"new").unwrap();
        let p = plan(target.clone());
        let b = Boot {
            nonce: p.nonce.clone(),
            pid: 11,
            worker_pid: std::process::id(),
            version: p.new_version.clone(),
            sha256: "new".into(),
        };
        write_new(&stage.join("boot.json"), &serde_json::to_vec(&b).unwrap()).unwrap();
        apply_files(&stage, &target, || {
            wait_for_boot(&stage, &p, 11, "new", || Ok(false))
        })
        .unwrap();
        assert_eq!(fs::read(target).unwrap(), b"new");
        assert_eq!(fs::read(stage.join("backup.exe")).unwrap(), b"old");
    }
}
