//! Production install transaction for the signed complete release package.
//! It installs into the existing deploy layout (Wbot.app + ~/.wechat-rpa/bin),
//! keeps the previous app/bin as backups, and is recoverable after interruption.
use super::journal::{
    CurrentReleaseCommitRecord, StartupDualCheckDecision, acquire_update_lock,
    atomic_commit_release_record, check_startup_guard_readonly_with_root,
    load_current_release_record, read_limited_private_file, sync_dir,
};
use super::prepare::{PreparedCandidate, prepare_candidate};
use crate::core::config::BotConfig;
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const JOURNAL: &str = "install-journal.json";
const PROGRESS: &str = "update-progress.json";
const DEPLOY_LAYOUT: &str = "current_deploy_layout.json";
const APP_DIR: &str = "Applications/Wbot.app";
const BIN_DIR: &str = ".wechat-rpa/bin";
const VERSION_FILE: &str = ".wechat-rpa/VERSION";
const CORE_ENABLED: &str = ".wechat-rpa/core.enabled";
const BACKUP_DIR: &str = ".wechat-rpa/backups";
const LAUNCH_LABEL: &str = "local.wechat-mcp.host";

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct UpdateProgress {
    pub phase: String,
    #[serde(default)]
    pub percent: Option<u8>,
    #[serde(default)]
    pub release_id: Option<String>,
    #[serde(default)]
    pub updated_at: u64,
}

pub fn read_progress(state_dir: &Path) -> Option<UpdateProgress> {
    let bytes = fs::read(state_dir.join(PROGRESS)).ok()?;
    if bytes.len() > 4096 {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub fn write_progress(
    state_dir: &Path,
    phase: &str,
    percent: Option<u8>,
    release_id: Option<&str>,
) {
    let progress = UpdateProgress {
        phase: phase.into(),
        percent: percent.map(|p| p.min(100)),
        release_id: release_id.map(str::to_owned),
        updated_at: now_secs(),
    };
    let _ = fs::create_dir_all(state_dir);
    let tmp = state_dir.join(format!(".update-progress.{}", uuid::Uuid::new_v4()));
    let Ok(bytes) = serde_json::to_vec(&progress) else {
        return;
    };
    let Ok(mut file) = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)
    else {
        return;
    };
    if file.write_all(&bytes).is_err() {
        let _ = fs::remove_file(&tmp);
        return;
    }
    let _ = file.sync_all();
    drop(file);
    let _ = fs::rename(&tmp, state_dir.join(PROGRESS));
    let _ = sync_dir(state_dir);
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Step {
    Prepared,
    SwappingApp,
    AppSwapped,
    SwappingBin,
    BinSwapped,
    Verified,
    Committing,
    Committed,
    RollingBack,
    RolledBack,
    RecoveryRequired,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct InstallJournal {
    schema: u32,
    tx_id: String,
    step: Step,
    candidate_id: String,
    release_id: String,
    sequence: u64,
    channel: String,
    manifest_digest: String,
    components: Vec<LayoutComponent>,
    installed_at: u64,
    old_app_version: String,
    old_mcp_sha: String,
    new_host_sha: String,
    new_mcp_sha: String,
    was_core_enabled: bool,
    backup_app: Option<String>,
    backup_bin: Option<String>,
    cleanup_complete: bool,
    #[serde(default)]
    error: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct LayoutComponent {
    target: String,
    path: String,
    sha256: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct DeployLayout {
    schema: u32,
    tx_id: String,
    release_id: String,
    sequence: u64,
    manifest_digest: String,
    installed_at: u64,
    components: Vec<LayoutComponent>,
}

struct DeployPaths {
    app: PathBuf,
    app_stage: PathBuf,
    bin: PathBuf,
    bin_stage: PathBuf,
    version: PathBuf,
    core_enabled: PathBuf,
    backups: PathBuf,
}

impl DeployPaths {
    fn for_tx(home: &Path, tx: &str) -> Result<Self> {
        uuid::Uuid::parse_str(tx)?;
        let app_parent = home.join("Applications");
        let bin_parent = home.join(".wechat-rpa");
        Ok(Self {
            app: home.join(APP_DIR),
            app_stage: app_parent.join(format!(".Wbot.app.new-{tx}")),
            bin: home.join(BIN_DIR),
            bin_stage: bin_parent.join(format!(".bin.new-{tx}")),
            version: home.join(VERSION_FILE),
            core_enabled: home.join(CORE_ENABLED),
            backups: home.join(BACKUP_DIR),
        })
    }
}

fn journal_path(state: &Path) -> PathBuf {
    state.join(JOURNAL)
}

fn load_journal(state: &Path) -> Result<Option<InstallJournal>> {
    let path = journal_path(state);
    if !path.try_exists()? {
        return Ok(None);
    }
    let bytes = read_limited_private_file(&path, 64 * 1024)?.context("install_journal_missing")?;
    let journal: InstallJournal = serde_json::from_slice(&bytes)?;
    ensure!(journal.schema == 1, "unsupported_install_journal_schema");
    Ok(Some(journal))
}

fn write_json_atomic(state: &Path, name: &str, value: &impl Serialize) -> Result<()> {
    if !state.exists() {
        fs::create_dir_all(state)?;
        fs::set_permissions(state, fs::Permissions::from_mode(0o700))?;
    }
    let tmp = state.join(format!(".{name}.{}", uuid::Uuid::new_v4()));
    let bytes = serde_json::to_vec_pretty(value)?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&tmp, state.join(name))?;
    sync_dir(state)
}

fn save_journal(state: &Path, journal: &InstallJournal) -> Result<()> {
    write_json_atomic(state, JOURNAL, journal)
}

fn sha256_file(path: &Path) -> Result<String> {
    let mut file = File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

fn app_version(app: &Path) -> Result<String> {
    let output = Command::new("/usr/bin/plutil")
        .args(["-extract", "CFBundleShortVersionString", "raw", "-o", "-"])
        .arg(app.join("Contents/Info.plist"))
        .output()?;
    ensure!(output.status.success(), "无法读取应用版本信息。");
    let value = String::from_utf8(output.stdout)?.trim().to_string();
    ensure!(
        !value.is_empty() && value.len() <= 128,
        "应用版本信息无效。"
    );
    Ok(value)
}

fn verify_app_codesign(app: &Path) -> Result<()> {
    let status = Command::new("/usr/bin/codesign")
        .args(["--verify", "--deep", "--strict"])
        .arg(app)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    ensure!(status.success(), "新版本应用签名校验失败，当前版本已保留。");
    Ok(())
}

fn copy_app(source: &Path, destination: &Path) -> Result<()> {
    ensure!(!destination.exists(), "install_staging_exists");
    let parent = destination.parent().context("invalid_app_parent")?;
    fs::create_dir_all(parent)?;
    let status = Command::new("/usr/bin/ditto")
        .arg(source)
        .arg(destination)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    ensure!(status.success(), "copy_staged_app_failed");
    sync_tree(destination)?;
    sync_dir(parent)
}

fn sync_tree(path: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() {
        return Ok(());
    }
    if meta.is_dir() {
        for entry in fs::read_dir(path)? {
            sync_tree(&entry?.path())?;
        }
        sync_dir(path)
    } else if meta.is_file() {
        File::open(path)?.sync_all()?;
        Ok(())
    } else {
        bail!("invalid_staged_file")
    }
}

fn copy_bin(source: &Path, destination: &Path, prepared: &PreparedCandidate) -> Result<()> {
    ensure!(!destination.exists(), "install_staging_exists");
    fs::create_dir_all(destination)?;
    fs::set_permissions(destination, fs::Permissions::from_mode(0o755))?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let name = entry.file_name();
        let from = entry.path();
        let meta = fs::symlink_metadata(&from)?;
        ensure!(meta.is_file(), "invalid_staged_bin_file");
        let to = destination.join(&name);
        fs::copy(&from, &to)?;
        fs::set_permissions(&to, fs::Permissions::from_mode(0o755))?;
        File::open(&to)?.sync_all()?;
        let expected = prepared
            .local_components
            .iter()
            .find(|c| c.path == format!("bin/{}", name.to_string_lossy()))
            .context("staged_bin_not_in_manifest")?;
        ensure!(
            sha256_file(&to)? == expected.sha256,
            "staged_bin_hash_mismatch"
        );
    }
    sync_dir(destination)
}

fn exchange(a: &Path, b: &Path) -> Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let a = CString::new(a.as_os_str().as_bytes())?;
    let b = CString::new(b.as_os_str().as_bytes())?;
    #[cfg(target_os = "macos")]
    let rc = unsafe {
        libc::renameatx_np(
            libc::AT_FDCWD,
            a.as_ptr(),
            libc::AT_FDCWD,
            b.as_ptr(),
            libc::RENAME_SWAP,
        )
    };
    #[cfg(not(target_os = "macos"))]
    let rc = -1;
    ensure!(rc == 0, "应用替换失败，当前版本已保留。");
    Ok(())
}

fn publish_marker(state: &Path, tx: &str) -> Result<()> {
    let marker = state.join("core.maintenance");
    ensure!(!marker.try_exists()?, "maintenance_already_active");
    let temp = state.join(format!(".install-maintenance-{tx}"));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temp)?;
    file.write_all(tx.as_bytes())?;
    file.sync_all()?;
    drop(file);
    fs::hard_link(&temp, &marker)?;
    fs::remove_file(temp)?;
    sync_dir(state)
}

fn remove_marker(state: &Path, tx: &str) -> Result<()> {
    let marker = state.join("core.maintenance");
    if marker.try_exists()? {
        ensure!(
            fs::read_to_string(&marker)?.trim() == tx,
            "maintenance_owner_changed"
        );
        fs::remove_file(&marker)?;
        sync_dir(state)?;
    }
    Ok(())
}

fn stop_core_for_install(state: &Path, paths: &DeployPaths) -> Result<File> {
    if paths.core_enabled.try_exists()? {
        fs::remove_file(&paths.core_enabled)?;
        sync_dir(paths.core_enabled.parent().unwrap())?;
    }
    // The host supervisor polls core.enabled asynchronously. Ask the running
    // core to stop gracefully now so an install cannot time out waiting for a
    // UI status timer. SIGTERM follows serve-core's normal shutdown path.
    if let Ok(output) = Command::new("/bin/ps")
        .args(["-axo", "pid=,uid=,command="])
        .output()
    {
        let uid = unsafe { libc::geteuid() };
        for line in String::from_utf8_lossy(&output.stdout).lines() {
            let mut fields = line.split_whitespace();
            let (Some(pid), Some(owner)) = (fields.next(), fields.next()) else {
                continue;
            };
            let command = fields.collect::<Vec<_>>().join(" ");
            if owner.parse::<u32>().ok() == Some(uid)
                && command.contains("wechat-mcp")
                && command.contains("serve-core")
                && let Ok(pid) = pid.parse::<i32>()
            {
                let _ = unsafe { libc::kill(pid, libc::SIGTERM) };
            }
        }
    }
    let deadline = Instant::now() + Duration::from_secs(60);
    while crate::core::serve::core_is_running(state) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
    }
    if crate::core::serve::core_is_running(state) {
        bail!("core_stop_timeout");
    }
    crate::core::serve::acquire_core_lock_for_maintenance(state)
}

fn restore_core_runtime(state: &Path, paths: &DeployPaths, journal: &InstallJournal) {
    if journal.was_core_enabled && !paths.core_enabled.exists() {
        let _ = fs::write(&paths.core_enabled, b"");
        let _ = sync_dir(paths.core_enabled.parent().unwrap());
    }
    let _ = remove_marker(state, &journal.tx_id);
}

fn components_for_install(prepared: &PreparedCandidate) -> Result<Vec<LayoutComponent>> {
    let mut out = Vec::new();
    for c in &prepared.local_components {
        if let Some(rel) = c.path.strip_prefix("bin/") {
            out.push(LayoutComponent {
                target: "bin".into(),
                path: rel.into(),
                sha256: c.sha256.clone(),
            });
        } else if let Some(rel) = c.path.strip_prefix("Apps/Wbot.app/") {
            out.push(LayoutComponent {
                target: "app".into(),
                path: rel.into(),
                sha256: c.sha256.clone(),
            });
        }
    }
    ensure!(!out.is_empty(), "empty_install_components");
    Ok(out)
}

fn layout_path(paths: &DeployPaths, c: &LayoutComponent) -> PathBuf {
    match c.target.as_str() {
        "app" => paths.app.join(&c.path),
        "bin" => paths.bin.join(&c.path),
        _ => PathBuf::new(),
    }
}

fn verify_installed(paths: &DeployPaths, components: &[LayoutComponent]) -> Result<()> {
    for c in components {
        let path = layout_path(paths, c);
        ensure!(path.is_file(), "installed_file_missing");
        ensure!(
            sha256_file(&path)? == c.sha256,
            "installed_file_hash_mismatch"
        );
    }
    verify_app_codesign(&paths.app)?;
    Ok(())
}

fn write_deploy_layout(state: &Path, layout: &DeployLayout) -> Result<()> {
    write_json_atomic(state, DEPLOY_LAYOUT, layout)
}

fn read_deploy_layout(state: &Path) -> Result<Option<DeployLayout>> {
    let path = state.join(DEPLOY_LAYOUT);
    if !path.try_exists()? {
        return Ok(None);
    }
    let bytes = read_limited_private_file(&path, 256 * 1024)?.context("deploy_layout_missing")?;
    let layout: DeployLayout = serde_json::from_slice(&bytes)?;
    ensure!(layout.schema == 1, "unsupported_deploy_layout_schema");
    Ok(Some(layout))
}

fn write_version_file(paths: &DeployPaths, release_id: &str) -> Result<()> {
    let parent = paths.version.parent().context("invalid_version_path")?;
    fs::create_dir_all(parent)?;
    let tmp = parent.join(format!(".VERSION.{}", uuid::Uuid::new_v4()));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o644)
        .open(&tmp)?;
    file.write_all(format!("{release_id}\n").as_bytes())?;
    file.sync_all()?;
    drop(file);
    fs::rename(&tmp, &paths.version)?;
    sync_dir(parent)
}

fn backup_path(paths: &DeployPaths, prefix: &str, installed_at: u64) -> PathBuf {
    paths
        .backups
        .join(format!("{prefix}.before-{installed_at}.bak"))
}

fn restart_host(allow_restart: bool) -> (bool, bool) {
    if !allow_restart {
        return (false, false);
    }
    let uid = unsafe { libc::geteuid() };
    let target = format!("gui/{uid}/{LAUNCH_LABEL}");
    let ok = Command::new("/bin/launchctl")
        .args(["kickstart", "-k", &target])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    (true, ok)
}

fn old_app_restore_location(paths: &DeployPaths, journal: &InstallJournal) -> Option<PathBuf> {
    for candidate in [
        journal.backup_app.as_ref().map(PathBuf::from),
        Some(paths.app_stage.clone()),
    ]
    .into_iter()
    .flatten()
    {
        if candidate.is_dir()
            && app_version(&candidate).ok().as_deref() == Some(journal.old_app_version.as_str())
        {
            return Some(candidate);
        }
    }
    None
}

fn old_bin_restore_location(paths: &DeployPaths, journal: &InstallJournal) -> Option<PathBuf> {
    for candidate in [
        journal.backup_bin.as_ref().map(PathBuf::from),
        Some(paths.bin_stage.clone()),
    ]
    .into_iter()
    .flatten()
    {
        let marker = candidate.join("wechat-mcp");
        if marker.is_file()
            && sha256_file(&marker).ok().as_deref() == Some(journal.old_mcp_sha.as_str())
        {
            return Some(candidate);
        }
    }
    None
}

fn restore_previous(paths: &DeployPaths, journal: &InstallJournal) -> Result<()> {
    let live_app_new = app_version(&paths.app).ok().as_deref() == Some(journal.release_id.as_str());
    if live_app_new {
        let old = old_app_restore_location(paths, journal).context("old_app_backup_missing")?;
        exchange(&paths.app, &old)?;
        sync_dir(paths.app.parent().unwrap())?;
        let _ = fs::remove_dir_all(&old);
    }
    let live_bin_new = sha256_file(&paths.bin.join("wechat-mcp")).ok().as_deref()
        == Some(journal.new_mcp_sha.as_str());
    if live_bin_new {
        let old = old_bin_restore_location(paths, journal).context("old_bin_backup_missing")?;
        exchange(&paths.bin, &old)?;
        sync_dir(paths.bin.parent().unwrap())?;
        let _ = fs::remove_dir_all(&old);
    }
    if paths.app_stage.exists() {
        let _ = fs::remove_dir_all(&paths.app_stage);
    }
    if paths.bin_stage.exists() {
        let _ = fs::remove_dir_all(&paths.bin_stage);
    }
    Ok(())
}

fn is_committed(config: &BotConfig, paths: &DeployPaths, journal: &InstallJournal) -> bool {
    let record_ok = load_current_release_record(&config.state_dir)
        .ok()
        .flatten()
        .is_some_and(|r| {
            r.release_id == journal.release_id
                && r.sequence == journal.sequence
                && r.manifest_digest == journal.manifest_digest
                && r.tx_id == journal.tx_id
        });
    if !record_ok {
        return false;
    }
    if app_version(&paths.app).ok().as_deref() != Some(journal.release_id.as_str()) {
        return false;
    }
    sha256_file(&paths.bin.join("wechat-mcp")).ok().as_deref() == Some(journal.new_mcp_sha.as_str())
        && verify_app_codesign(&paths.app).is_ok()
}

fn finalize_commit(
    config: &BotConfig,
    paths: &DeployPaths,
    journal: &mut InstallJournal,
) -> Result<()> {
    let layout = DeployLayout {
        schema: 1,
        tx_id: journal.tx_id.clone(),
        release_id: journal.release_id.clone(),
        sequence: journal.sequence,
        manifest_digest: journal.manifest_digest.clone(),
        installed_at: journal.installed_at,
        components: journal.components.clone(),
    };
    write_deploy_layout(&config.state_dir, &layout)?;
    write_version_file(paths, &journal.release_id)?;
    restore_core_runtime(&config.state_dir, paths, journal);
    journal.step = Step::Committed;
    journal.cleanup_complete = true;
    save_journal(&config.state_dir, journal)?;
    fs::remove_file(journal_path(&config.state_dir))?;
    sync_dir(&config.state_dir)?;
    Ok(())
}

async fn run_install_prepared(
    config: &BotConfig,
    prepared: &PreparedCandidate,
    allow_restart: bool,
) -> Result<serde_json::Value> {
    let home = PathBuf::from(std::env::var_os("HOME").context("home_unavailable")?);
    let state = &config.state_dir;
    ensure!(!journal_path(state).exists(), "update_recovery_required");
    ensure!(
        !state.join("core.maintenance").exists() && !state.join("core.maintenance.json").exists(),
        "maintenance_already_active"
    );
    let old_app_version = app_version(&home.join(APP_DIR)).unwrap_or_default();
    ensure!(!old_app_version.is_empty(), "installed_app_missing");
    let old_mcp_sha = sha256_file(&home.join(BIN_DIR).join("wechat-mcp"))?;
    let components = components_for_install(prepared)?;
    let new_host_sha = components
        .iter()
        .find(|c| c.target == "app" && c.path == "Contents/MacOS/wechat-cs-host")
        .context("new_host_missing")?
        .sha256
        .clone();
    let new_mcp_sha = components
        .iter()
        .find(|c| c.target == "bin" && c.path == "wechat-mcp")
        .context("new_mcp_missing")?
        .sha256
        .clone();
    let tx = uuid::Uuid::new_v4().to_string();
    let paths = DeployPaths::for_tx(&home, &tx)?;
    let installed_at = now_secs();
    let was_core_enabled = paths.core_enabled.try_exists()?;
    let mut journal = InstallJournal {
        schema: 1,
        tx_id: tx.clone(),
        step: Step::Prepared,
        candidate_id: prepared.candidate_id.clone(),
        release_id: prepared.release_id.clone(),
        sequence: prepared.sequence,
        channel: prepared.channel.clone(),
        manifest_digest: prepared.manifest_sha256.clone(),
        components: components.clone(),
        installed_at,
        old_app_version: old_app_version.clone(),
        old_mcp_sha: old_mcp_sha.clone(),
        new_host_sha,
        new_mcp_sha,
        was_core_enabled,
        backup_app: None,
        backup_bin: None,
        cleanup_complete: false,
        error: None,
    };
    save_journal(state, &journal)?;

    let payload = config
        .install_root
        .as_ref()
        .context("install_root_unconfigured")?
        .join("staging")
        .join(&prepared.preparation_id)
        .join("payload");
    let result: Result<serde_json::Value> = async {
        write_progress(state, "preparing", Some(72), Some(&journal.release_id));
        let staged_app_source = payload.join("Apps/Wbot.app");
        ensure!(staged_app_source.is_dir(), "staged_app_missing");
        ensure!(
            app_version(&staged_app_source)? == journal.release_id,
            "staged_app_version_mismatch"
        );
        copy_app(&staged_app_source, &paths.app_stage)?;
        copy_bin(&payload.join("bin"), &paths.bin_stage, prepared)?;
        write_progress(state, "installing", Some(80), Some(&journal.release_id));

        publish_marker(state, &tx)?;
        let _core_guard = stop_core_for_install(state, &paths)?;

        // Move the old app/bin to their backup locations only after the live
        // copies are swapped out; recovery checks old_version/old_sha.
        journal.step = Step::SwappingApp;
        save_journal(state, &journal)?;
        write_progress(state, "installing", Some(84), Some(&journal.release_id));
        exchange(&paths.app, &paths.app_stage)?;
        sync_dir(paths.app.parent().unwrap())?;
        ensure!(
            app_version(&paths.app)? == journal.release_id,
            "installed_app_version_mismatch"
        );
        journal.step = Step::AppSwapped;
        save_journal(state, &journal)?;

        journal.step = Step::SwappingBin;
        save_journal(state, &journal)?;
        exchange(&paths.bin, &paths.bin_stage)?;
        sync_dir(paths.bin.parent().unwrap())?;
        journal.step = Step::BinSwapped;
        save_journal(state, &journal)?;

        write_progress(state, "verifying", Some(92), Some(&journal.release_id));
        verify_installed(&paths, &components)?;
        journal.step = Step::Verified;
        save_journal(state, &journal)?;

        journal.step = Step::Committing;
        let _ = fs::create_dir_all(&paths.backups);
        let backup_app = backup_path(&paths, "Wbot.app", installed_at);
        let backup_bin = backup_path(&paths, "bin", installed_at);
        ensure!(
            !backup_app.exists() && !backup_bin.exists(),
            "backup_path_exists"
        );
        journal.backup_app = Some(backup_app.to_string_lossy().into_owned());
        journal.backup_bin = Some(backup_bin.to_string_lossy().into_owned());
        save_journal(state, &journal)?;
        fs::rename(&paths.app_stage, &backup_app)?;
        fs::rename(&paths.bin_stage, &backup_bin)?;
        sync_dir(&paths.backups)?;

        write_progress(state, "committing", Some(97), Some(&journal.release_id));
        let record = CurrentReleaseCommitRecord {
            record_schema: 2,
            tx_id: tx.clone(),
            release_id: journal.release_id.clone(),
            sequence: journal.sequence,
            highest_accepted_sequence: Some(journal.sequence),
            channel: journal.channel.clone(),
            manifest_digest: journal.manifest_digest.clone(),
            installed_at,
        };
        atomic_commit_release_record(state, &record)?;
        journal.step = Step::Committed;
        journal.cleanup_complete = true;
        let layout = DeployLayout {
            schema: 1,
            tx_id: tx.clone(),
            release_id: journal.release_id.clone(),
            sequence: journal.sequence,
            manifest_digest: journal.manifest_digest.clone(),
            installed_at,
            components: journal.components.clone(),
        };
        let _ = write_version_file(&paths, &journal.release_id);
        let _ = write_deploy_layout(state, &layout);
        let _ = save_journal(state, &journal);
        restore_core_runtime(state, &paths, &journal);
        let _ = fs::remove_file(journal_path(state));
        let _ = sync_dir(state);
        drop(_core_guard);

        write_progress(state, "restarting", Some(99), Some(&journal.release_id));
        let (restart_requested, restarted) = restart_host(allow_restart);
        if restarted {
            write_progress(state, "completed", Some(100), Some(&journal.release_id));
        } else if !restart_requested {
            write_progress(state, "completed", Some(100), Some(&journal.release_id));
        }
        let _ = fs::remove_dir_all(
            config
                .install_root
                .as_ref()
                .unwrap()
                .join("staging")
                .join(&prepared.preparation_id),
        );
        Ok(serde_json::json!({
            "status": "committed",
            "release_id": journal.release_id,
            "sequence": journal.sequence,
            "installed_at": installed_at,
            "transaction_id": tx,
            "restart_requested": restart_requested,
            "restarted": restarted,
        }))
    }
    .await;

    match result {
        Ok(receipt) => Ok(receipt),
        Err(error) => {
            journal.step = Step::RollingBack;
            journal.error = Some(error.to_string());
            let _ = save_journal(state, &journal);
            write_progress(state, "rolling_back", Some(0), Some(&journal.release_id));
            let restore = restore_previous(&paths, &journal);
            restore_core_runtime(state, &paths, &journal);
            match restore {
                Ok(()) => {
                    journal.step = Step::RolledBack;
                    journal.cleanup_complete = true;
                    let _ = save_journal(state, &journal);
                    let _ = fs::remove_file(journal_path(state));
                    write_progress(state, "failed", None, Some(&journal.release_id));
                    Err(error)
                }
                Err(restore_error) => {
                    journal.step = Step::RecoveryRequired;
                    journal.cleanup_complete = false;
                    journal.error = Some(format!("{error}; restore: {restore_error}"));
                    let _ = save_journal(state, &journal);
                    write_progress(state, "recovery_required", None, Some(&journal.release_id));
                    Err(anyhow::anyhow!("update_recovery_required: {restore_error}"))
                }
            }
        }
    }
}

pub async fn install_candidate(
    config: &BotConfig,
    candidate_id: &str,
    allow_restart: bool,
) -> Result<serde_json::Value> {
    let _update_lock = acquire_update_lock(&config.state_dir)?;
    ensure!(
        !journal_path(&config.state_dir).exists(),
        "update_recovery_required"
    );
    let release = read_progress(&config.state_dir).and_then(|p| p.release_id);
    write_progress(&config.state_dir, "preparing", Some(60), release.as_deref());
    let host_os = Command::new("sw_vers").arg("-productVersion").output()?;
    ensure!(host_os.status.success(), "host_os_version_unavailable");
    let host_os = String::from_utf8(host_os.stdout)?.trim().to_string();
    let prepared = prepare_candidate(config, candidate_id, &host_os).await?;
    let result = run_install_prepared(config, &prepared, allow_restart).await;
    if result.is_err() {
        // A failure before staging leaves the old installation untouched; keep
        // a clear failure phase for the UI instead of a stale "preparing".
        let progress = read_progress(&config.state_dir);
        if progress.as_ref().is_some_and(|p| p.phase == "preparing") {
            write_progress(
                &config.state_dir,
                "failed",
                None,
                Some(&prepared.release_id),
            );
        }
    }
    result
}

pub fn recover_install(config: &BotConfig, allow_restart: bool) -> Result<serde_json::Value> {
    let _update_lock = acquire_update_lock(&config.state_dir)?;
    let Some(mut journal) = load_journal(&config.state_dir)? else {
        return Ok(serde_json::json!({"status": "nothing_to_recover"}));
    };
    let home = PathBuf::from(std::env::var_os("HOME").context("home_unavailable")?);
    let paths = DeployPaths::for_tx(&home, &journal.tx_id)?;
    if is_committed(config, &paths, &journal) || journal.step == Step::Committed {
        ensure!(
            is_committed(config, &paths, &journal),
            "committed_install_invalid"
        );
        finalize_commit(config, &paths, &mut journal)?;
        write_progress(
            &config.state_dir,
            "completed",
            Some(100),
            Some(&journal.release_id),
        );
        let (restart_requested, restarted) = restart_host(allow_restart);
        return Ok(serde_json::json!({
            "status": "committed",
            "release_id": journal.release_id,
            "sequence": journal.sequence,
            "installed_at": journal.installed_at,
            "restart_requested": restart_requested,
            "restarted": restarted,
        }));
    }
    let restore = restore_previous(&paths, &journal);
    restore_core_runtime(&config.state_dir, &paths, &journal);
    match restore {
        Ok(()) => {
            journal.step = Step::RolledBack;
            journal.cleanup_complete = true;
            save_journal(&config.state_dir, &journal)?;
            fs::remove_file(journal_path(&config.state_dir))?;
            sync_dir(&config.state_dir)?;
            write_progress(
                &config.state_dir,
                "rolled_back",
                None,
                Some(&journal.release_id),
            );
            Ok(serde_json::json!({
                "status": "rolled_back",
                "release_id": journal.release_id,
                "restart_required": false,
            }))
        }
        Err(error) => {
            journal.step = Step::RecoveryRequired;
            journal.cleanup_complete = false;
            journal.error = Some(error.to_string());
            save_journal(&config.state_dir, &journal)?;
            bail!("update_recovery_required")
        }
    }
}

/// Read-only startup validation for the deploy layout. Returns None when no
/// deploy-install state exists, preserving the legacy updater guard path.
pub fn startup_decision(state_dir: &Path) -> Option<StartupDualCheckDecision> {
    let journal = match load_journal(state_dir) {
        Ok(j) => j,
        Err(e) => {
            return Some(StartupDualCheckDecision::RecoveryRequired {
                reason: format!("install_journal_invalid: {e}"),
            });
        }
    };
    if let Some(journal) = journal {
        match journal.step {
            Step::Committed => {
                let layout = match read_deploy_layout(state_dir) {
                    Ok(Some(l)) => l,
                    Ok(None) => {
                        return Some(StartupDualCheckDecision::RecoveryRequired {
                            reason: "committed_install_missing_layout".into(),
                        });
                    }
                    Err(e) => {
                        return Some(StartupDualCheckDecision::RecoveryRequired {
                            reason: format!("deploy_layout_invalid: {e}"),
                        });
                    }
                };
                return Some(if verify_layout_record(state_dir, &layout).is_ok() {
                    StartupDualCheckDecision::AllowStartup
                } else {
                    StartupDualCheckDecision::RecoveryRequired {
                        reason: "committed_install_files_mismatch".into(),
                    }
                });
            }
            Step::RolledBack if journal.cleanup_complete => {
                return Some(StartupDualCheckDecision::AllowStartup);
            }
            Step::RolledBack => {
                return Some(StartupDualCheckDecision::RecoveryRequired {
                    reason: "rolled_back_install_pending_cleanup".into(),
                });
            }
            _ => {
                return Some(StartupDualCheckDecision::RecoveryRequired {
                    reason: format!("install_transaction_incomplete: {:?}", journal.step),
                });
            }
        }
    }
    let layout = match read_deploy_layout(state_dir) {
        Ok(Some(l)) => l,
        Ok(None) => return None,
        Err(e) => {
            return Some(StartupDualCheckDecision::RecoveryRequired {
                reason: format!("deploy_layout_invalid: {e}"),
            });
        }
    };
    Some(if verify_layout_record(state_dir, &layout).is_ok() {
        StartupDualCheckDecision::AllowStartup
    } else {
        StartupDualCheckDecision::RecoveryRequired {
            reason: "deploy_layout_record_or_files_mismatch".into(),
        }
    })
}

fn verify_layout_record(state_dir: &Path, layout: &DeployLayout) -> Result<()> {
    let record = load_current_release_record(state_dir)?.context("current_record_missing")?;
    ensure!(
        record.release_id == layout.release_id
            && record.sequence == layout.sequence
            && record.manifest_digest == layout.manifest_digest
            && record.tx_id == layout.tx_id,
        "deploy_layout_record_mismatch"
    );
    let home = PathBuf::from(std::env::var_os("HOME").context("home_unavailable")?);
    let paths = DeployPaths::for_tx(&home, &layout.tx_id)?;
    ensure!(
        app_version(&paths.app)? == layout.release_id,
        "installed_app_version_mismatch"
    );
    verify_installed(&paths, &layout.components)?;
    Ok(())
}

/// Whether the signed complete release is the currently committed deploy-layout install.
pub fn deployed_release_matches(
    state_dir: &Path,
    release_id: &str,
    sequence: u64,
    manifest_digest: &str,
) -> Result<bool> {
    let Some(layout) = read_deploy_layout(state_dir)? else {
        return Ok(false);
    };
    if layout.release_id != release_id
        || layout.sequence != sequence
        || layout.manifest_digest != manifest_digest
    {
        return Ok(false);
    }
    verify_layout_record(state_dir, &layout)?;
    Ok(true)
}

pub fn install_status(state_dir: &Path) -> serde_json::Value {
    let journal = load_journal(state_dir);
    let deploy = read_deploy_layout(state_dir).ok().flatten();
    serde_json::json!({
        "journal": match journal {
            Ok(Some(j)) => serde_json::json!({
                "step": j.step,
                "release_id": j.release_id,
                "sequence": j.sequence,
                "error": j.error,
            }),
            Ok(None) => serde_json::Value::Null,
            Err(e) => serde_json::json!({"step": "invalid", "error": e.to_string()}),
        },
        "deploy_layout": deploy.map(|l| serde_json::json!({
            "release_id": l.release_id,
            "sequence": l.sequence,
            "installed_at": l.installed_at,
        })),
        "progress": read_progress(state_dir),
    })
}

pub fn install_pending(state_dir: &Path) -> bool {
    journal_path(state_dir).exists()
}

pub fn install_supported() -> bool {
    std::env::var_os("HOME").is_some_and(|home| {
        let home = PathBuf::from(home);
        home.join(APP_DIR).is_dir() && home.join(BIN_DIR).is_dir()
    })
}

/// Re-exported helper used by the legacy startup guard to avoid a second
/// dependency on the deploy module from journal.rs tests.
pub fn guard_for_state(state_dir: &Path, install_root: Option<&Path>) -> StartupDualCheckDecision {
    if let Some(decision) = startup_decision(state_dir) {
        return decision;
    }
    check_startup_guard_readonly_with_root(
        state_dir,
        install_root.map(|p| p.join("releases")).as_deref(),
        install_root.map(|p| p.join("current")).as_deref(),
        install_root,
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_is_atomic_bounded_and_readable() {
        let root = std::env::temp_dir().join(format!("deploy-progress-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        write_progress(&root, "downloading", Some(42), Some("0.2.0"));
        let progress = read_progress(&root).unwrap();
        assert_eq!(progress.phase, "downloading");
        assert_eq!(progress.percent, Some(42));
        assert_eq!(progress.release_id.as_deref(), Some("0.2.0"));
        write_progress(&root, "completed", Some(250), Some("0.2.0"));
        assert_eq!(read_progress(&root).unwrap().percent, Some(100));
        fs::write(root.join(PROGRESS), vec![b'x'; 5000]).unwrap();
        assert!(read_progress(&root).is_none());
        let _ = fs::remove_dir_all(root);
    }
}
