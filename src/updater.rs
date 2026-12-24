use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use anyhow::Context as _;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use tokio::io::AsyncWriteExt as _;
use tokio::sync::mpsc;
use url::Url;

use crate::config::{UpdateConfig, normalize_skipped_version};

pub const APP_VERSION: &str = env!("TODO_TXT_APP_VERSION");
pub const UPDATE_MANIFEST_URL: &str =
    "https://github.com/thealternator89/todo-txt-rs/releases/latest/download/update-manifest.json";

const MANIFEST_SCHEMA_VERSION: u32 = 1;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(600);
const PROGRESS_EMIT_INTERVAL: Duration = Duration::from_millis(150);
const PROGRESS_EMIT_BYTES: u64 = 256 * 1024;
const BACKGROUND_INITIAL_DELAY: Duration = Duration::from_secs(8);
const BACKGROUND_POLL_INTERVAL: Duration = Duration::from_secs(4 * 60 * 60);
const ALLOWED_GITHUB_HOSTS: &[&str] = &[
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];
const INSTALLER_FILENAME_PREFIX: &str = "Todo-Txt-Setup-";

const ENV_DEV_MODE: &str = "TODO_TXT_UPDATER_DEV_MODE";
const ENV_DEV_MANIFEST_URL: &str = "TODO_TXT_UPDATER_MANIFEST_URL";

/// Returns the shared multi-thread Tokio runtime used by the updater.
pub fn tokio_runtime() -> &'static tokio::runtime::Runtime {
    static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("todo-txt-updater")
            .enable_all()
            .build()
            .expect("failed to initialize updater Tokio runtime")
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdaterMode {
    Disabled { reason: String },
    NotifyOnly,
    FullAutoUpdate,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateManifest {
    pub schema_version: u32,
    pub version: String,
    pub tag: String,
    #[serde(default)]
    pub published_at: Option<String>,
    pub release_url: String,
    #[serde(default)]
    pub platforms: HashMap<String, PlatformAsset>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlatformAsset {
    pub asset: String,
    pub url: String,
    pub sha256: String,
    #[serde(default)]
    pub size: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateReleaseInfo {
    pub version: String,
    pub tag: String,
    pub release_url: String,
    pub asset: Option<PlatformAsset>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateStatus {
    Disabled {
        reason: String,
    },
    Idle,
    Checking,
    UpToDate {
        checked_at: DateTime<Utc>,
    },
    Available {
        info: UpdateReleaseInfo,
        can_auto_install: bool,
    },
    Downloading {
        info: UpdateReleaseInfo,
        downloaded_bytes: u64,
        total_bytes: Option<u64>,
    },
    ReadyToInstall {
        info: UpdateReleaseInfo,
        installer_path: PathBuf,
    },
    Installing {
        info: UpdateReleaseInfo,
    },
    Error {
        message: String,
        info: Option<UpdateReleaseInfo>,
        checked_at: DateTime<Utc>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateSnapshot {
    pub status: UpdateStatus,
    pub last_check: Option<DateTime<Utc>>,
    pub can_auto_install: bool,
}

impl Default for UpdateSnapshot {
    fn default() -> Self {
        Self {
            status: UpdateStatus::Idle,
            last_check: None,
            can_auto_install: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DownloadProgress {
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckResult {
    UpToDate,
    UpdateAvailable(UpdateReleaseInfo),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigValidationSummary {
    pub version: String,
    pub manifest_url: String,
    pub updates_dir: PathBuf,
}

pub fn current_platform_key() -> Option<&'static str> {
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    {
        Some("windows-x86_64")
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        Some("macos-aarch64")
    }
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    {
        Some("macos-x86_64")
    }
    #[cfg(not(any(
        all(target_os = "windows", target_arch = "x86_64"),
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "macos", target_arch = "x86_64"),
    )))]
    {
        None
    }
}

pub fn parse_semver(raw: &str) -> anyhow::Result<semver::Version> {
    let trimmed = raw.trim();
    let stripped = trimmed.strip_prefix('v').unwrap_or(trimmed);
    semver::Version::parse(stripped).with_context(|| format!("invalid SemVer version '{raw}'"))
}

#[cfg(test)]
pub fn is_newer_version(current: &str, candidate: &str) -> anyhow::Result<bool> {
    let cur = parse_semver(current)?;
    let cand = parse_semver(candidate)?;
    Ok(cand > cur)
}

fn is_valid_sha256_hex(hex_str: &str) -> bool {
    hex_str.len() == 64 && hex_str.bytes().all(|b| b.is_ascii_hexdigit())
}

fn validate_url(raw: &str, allow_local_http: bool) -> anyhow::Result<Url> {
    let parsed = Url::parse(raw.trim()).with_context(|| format!("invalid URL '{raw}'"))?;
    let host = parsed
        .host_str()
        .map(str::to_ascii_lowercase)
        .ok_or_else(|| anyhow::anyhow!("URL '{raw}' is missing a host"))?;

    if allow_local_http
        && parsed.scheme() == "http"
        && matches!(host.as_str(), "localhost" | "127.0.0.1")
    {
        return Ok(parsed);
    }

    if parsed.scheme() != "https" {
        anyhow::bail!("URL '{raw}' must use HTTPS");
    }

    if !ALLOWED_GITHUB_HOSTS.contains(&host.as_str()) {
        anyhow::bail!("URL '{raw}' host '{host}' is not an allowed GitHub host");
    }

    Ok(parsed)
}

fn default_updates_dir() -> PathBuf {
    dirs::data_local_dir()
        .or_else(dirs::config_dir)
        .unwrap_or_else(std::env::temp_dir)
        .join("todo-txt-rs")
        .join("updates")
}

fn sanitize_version_for_filename(version: &str) -> String {
    version
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn installer_filename(version: &str, asset_name: &str) -> String {
    let safe_ver = sanitize_version_for_filename(version);
    let ext = Path::new(asset_name)
        .extension()
        .and_then(|e| e.to_str())
        .filter(|e| !e.is_empty() && e.bytes().all(|b| b.is_ascii_alphanumeric()))
        .unwrap_or("exe");
    format!("{INSTALLER_FILENAME_PREFIX}{safe_ver}.{ext}")
}

#[cfg(windows)]
fn has_windows_uninstaller_sibling() -> bool {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("uninstall.exe").is_file()))
        .unwrap_or(false)
}

fn read_non_empty_env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|val| !val.trim().is_empty())
}

fn resolve_mode_from_env() -> UpdaterMode {
    if let Some(raw) = read_non_empty_env(ENV_DEV_MODE) {
        match raw.trim().to_ascii_lowercase().as_str() {
            "notify" => return UpdaterMode::NotifyOnly,
            "full" => return UpdaterMode::FullAutoUpdate,
            "off" | "disabled" | "false" | "0" => {
                return UpdaterMode::Disabled {
                    reason: format!("Disabled via {ENV_DEV_MODE}"),
                };
            }
            other if !other.is_empty() => {
                eprintln!(
                    "[updater] Ignoring unknown {ENV_DEV_MODE}='{other}' (expected 'notify', 'full', or 'off')."
                );
            }
            _ => {}
        }
    }

    if cfg!(debug_assertions) {
        return UpdaterMode::Disabled {
            reason: "Disabled in development mode (debug build)".to_string(),
        };
    }

    if std::env::var_os("CARGO").is_some() {
        return UpdaterMode::Disabled {
            reason: "Disabled in development mode (cargo run)".to_string(),
        };
    }

    #[cfg(target_os = "windows")]
    {
        if !has_windows_uninstaller_sibling() {
            return UpdaterMode::Disabled {
                reason: "Disabled for unpackaged Windows executable (no uninstall.exe)".to_string(),
            };
        }
        #[cfg(target_arch = "x86_64")]
        {
            return UpdaterMode::FullAutoUpdate;
        }
        #[cfg(not(target_arch = "x86_64"))]
        {
            return UpdaterMode::NotifyOnly;
        }
    }

    #[cfg(not(target_os = "windows"))]
    {
        UpdaterMode::NotifyOnly
    }
}

pub struct UpdaterService {
    mode: UpdaterMode,
    manifest_url: String,
    allow_local_http: bool,
    updates_dir: PathBuf,
    http_client: reqwest::Client,
}

impl Default for UpdaterService {
    fn default() -> Self {
        Self::new()
    }
}

impl UpdaterService {
    pub fn new() -> Self {
        let mode = resolve_mode_from_env();
        let dev_override_active = read_non_empty_env(ENV_DEV_MODE)
            .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "notify" | "full"));

        let (manifest_url, allow_local_http) = if dev_override_active {
            match read_non_empty_env(ENV_DEV_MANIFEST_URL) {
                Some(custom) => (custom.trim().to_string(), true),
                None => (UPDATE_MANIFEST_URL.to_string(), false),
            }
        } else {
            (UPDATE_MANIFEST_URL.to_string(), false)
        };

        let http_client = reqwest::Client::builder()
            .user_agent(format!("TodoTxt/{APP_VERSION}"))
            .timeout(REQUEST_TIMEOUT)
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());

        Self {
            mode,
            manifest_url,
            allow_local_http,
            updates_dir: default_updates_dir(),
            http_client,
        }
    }

    #[cfg(test)]
    pub fn with_test_config(
        mode: UpdaterMode,
        manifest_url: String,
        allow_local_http: bool,
        updates_dir: PathBuf,
    ) -> Self {
        Self {
            mode,
            manifest_url,
            allow_local_http,
            updates_dir,
            http_client: reqwest::Client::new(),
        }
    }

    pub fn mode(&self) -> &UpdaterMode {
        &self.mode
    }

    pub fn is_disabled(&self) -> bool {
        matches!(self.mode, UpdaterMode::Disabled { .. })
    }

    pub fn can_auto_install(&self) -> bool {
        matches!(self.mode, UpdaterMode::FullAutoUpdate)
    }

    pub fn validate_config(
        &self,
        _config: &UpdateConfig,
    ) -> Result<ConfigValidationSummary, String> {
        let parsed_ver =
            parse_semver(APP_VERSION).map_err(|e| format!("invalid APP_VERSION: {e}"))?;
        let parsed_url = validate_url(&self.manifest_url, self.allow_local_http)
            .map_err(|e| format!("invalid manifest URL: {e}"))?;

        if self.updates_dir.as_os_str().is_empty() {
            return Err("updates cache directory path is empty".to_string());
        }

        Ok(ConfigValidationSummary {
            version: parsed_ver.to_string(),
            manifest_url: parsed_url.to_string(),
            updates_dir: self.updates_dir.clone(),
        })
    }

    pub fn log_dev_disabled_startup(&self, config: &UpdateConfig) {
        match self.validate_config(config) {
            Ok(summary) => {
                eprintln!(
                    "[updater] Config valid, updater disabled in development mode (version={}, manifest={}, auto_check={}, auto_download={}). Set {ENV_DEV_MODE}=notify|full to override.",
                    summary.version,
                    summary.manifest_url,
                    config.auto_check,
                    config.auto_download,
                );
            }
            Err(err) => {
                eprintln!(
                    "[updater] Updater disabled in development mode; config validation failed: {err}"
                );
            }
        }
    }

    pub async fn check_for_update(&self) -> anyhow::Result<CheckResult> {
        let url = validate_url(&self.manifest_url, self.allow_local_http)?;
        let resp = self
            .http_client
            .get(url)
            .send()
            .await
            .context("failed to fetch update manifest")?
            .error_for_status()
            .context("update manifest request returned error status")?;

        let manifest: UpdateManifest = resp
            .json()
            .await
            .context("failed to parse update-manifest.json")?;

        self.evaluate_manifest(manifest)
    }

    pub fn evaluate_manifest(&self, manifest: UpdateManifest) -> anyhow::Result<CheckResult> {
        if manifest.schema_version != MANIFEST_SCHEMA_VERSION {
            anyhow::bail!(
                "unsupported update manifest schemaVersion {}",
                manifest.schema_version
            );
        }

        let candidate_version = parse_semver(&manifest.version)?;
        let current_version = parse_semver(APP_VERSION)?;
        if candidate_version <= current_version {
            return Ok(CheckResult::UpToDate);
        }

        let release_url = validate_url(&manifest.release_url, self.allow_local_http)?.to_string();

        let asset = current_platform_key()
            .and_then(|key| manifest.platforms.get(key))
            .map(|asset| {
                validate_url(&asset.url, self.allow_local_http)?;
                if !is_valid_sha256_hex(&asset.sha256) {
                    anyhow::bail!("invalid sha256 checksum in manifest for {}", asset.asset);
                }
                Ok(PlatformAsset {
                    asset: asset.asset.clone(),
                    url: asset.url.clone(),
                    sha256: asset.sha256.to_ascii_lowercase(),
                    size: asset.size,
                })
            })
            .transpose()?;

        Ok(CheckResult::UpdateAvailable(UpdateReleaseInfo {
            version: candidate_version.to_string(),
            tag: manifest.tag,
            release_url,
            asset,
        }))
    }

    pub async fn download_and_verify(
        &self,
        info: &UpdateReleaseInfo,
        progress_tx: mpsc::UnboundedSender<DownloadProgress>,
    ) -> anyhow::Result<PathBuf> {
        let asset = info
            .asset
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("no installer asset available for this platform"))?;

        let asset_url = validate_url(&asset.url, self.allow_local_http)?;
        if !is_valid_sha256_hex(&asset.sha256) {
            anyhow::bail!("manifest sha256 is invalid");
        }

        tokio::fs::create_dir_all(&self.updates_dir)
            .await
            .with_context(|| {
                format!(
                    "failed to create updates directory {}",
                    self.updates_dir.display()
                )
            })?;

        let file_name = installer_filename(&info.version, &asset.asset);
        let final_path = self.updates_dir.join(&file_name);
        let part_path = self.updates_dir.join(format!("{file_name}.part"));

        let cached_valid = if final_path.is_file() {
            let check_path = final_path.clone();
            let expected = asset.sha256.clone();
            tokio::task::spawn_blocking(move || verify_file_sha256(&check_path, &expected))
                .await
                .ok()
                .and_then(Result::ok)
                .unwrap_or(false)
        } else {
            false
        };

        if cached_valid {
            let size = tokio::fs::metadata(&final_path).await.ok().map(|m| m.len());
            let _ = progress_tx.send(DownloadProgress {
                downloaded_bytes: size.or(asset.size).unwrap_or(0),
                total_bytes: size.or(asset.size),
            });
            return Ok(final_path);
        }

        let _ = tokio::fs::remove_file(&part_path).await;

        let mut response = self
            .http_client
            .get(asset_url)
            .timeout(DOWNLOAD_TIMEOUT)
            .send()
            .await
            .context("failed to start installer download")?
            .error_for_status()
            .context("installer download returned error status")?;

        let total_bytes = response.content_length().or(asset.size);
        let mut file = tokio::fs::File::create(&part_path).await.with_context(|| {
            format!("failed to create partial installer {}", part_path.display())
        })?;

        let mut hasher = Sha256::new();
        let mut downloaded_bytes: u64 = 0;
        let mut last_emit_at = Instant::now();
        let mut last_emit_bytes: u64 = 0;

        let stream_result: anyhow::Result<()> = async {
            while let Some(chunk) = response
                .chunk()
                .await
                .context("failed while downloading installer")?
            {
                file.write_all(&chunk)
                    .await
                    .context("failed to write installer chunk")?;
                hasher.update(&chunk);
                downloaded_bytes += chunk.len() as u64;

                if downloaded_bytes - last_emit_bytes >= PROGRESS_EMIT_BYTES
                    || last_emit_at.elapsed() >= PROGRESS_EMIT_INTERVAL
                {
                    let _ = progress_tx.send(DownloadProgress {
                        downloaded_bytes,
                        total_bytes,
                    });
                    last_emit_at = Instant::now();
                    last_emit_bytes = downloaded_bytes;
                }
            }
            file.flush()
                .await
                .context("failed to flush installer file")?;
            Ok(())
        }
        .await;

        if let Err(err) = stream_result {
            drop(file);
            let _ = tokio::fs::remove_file(&part_path).await;
            return Err(err);
        }
        drop(file);

        let _ = progress_tx.send(DownloadProgress {
            downloaded_bytes,
            total_bytes,
        });

        if let Some(expected_size) = asset.size
            && downloaded_bytes != expected_size
        {
            let _ = tokio::fs::remove_file(&part_path).await;
            anyhow::bail!(
                "downloaded size mismatch: expected {expected_size} bytes, got {downloaded_bytes} bytes"
            );
        }

        let actual_sha256 = hex_encode_lower(&hasher.finalize());
        if !actual_sha256.eq_ignore_ascii_case(&asset.sha256) {
            let _ = tokio::fs::remove_file(&part_path).await;
            anyhow::bail!(
                "installer SHA-256 mismatch: expected {}, got {actual_sha256}",
                asset.sha256
            );
        }

        if final_path.exists() {
            let _ = tokio::fs::remove_file(&final_path).await;
        }
        tokio::fs::rename(&part_path, &final_path)
            .await
            .with_context(|| {
                format!(
                    "failed to finalize downloaded installer {}",
                    final_path.display()
                )
            })?;

        Ok(final_path)
    }

    pub fn cleanup_stale_installers(&self) -> usize {
        cleanup_stale_installers_in(&self.updates_dir, APP_VERSION)
    }

    pub fn spawn_windows_installer(
        &self,
        installer_path: &Path,
        expected_sha256: &str,
    ) -> anyhow::Result<()> {
        if !installer_path.is_file() {
            anyhow::bail!(
                "downloaded installer not found at {}",
                installer_path.display()
            );
        }

        if !verify_file_sha256(installer_path, expected_sha256)? {
            anyhow::bail!("installer SHA-256 verification failed before launch");
        }

        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt as _;
            const DETACHED_PROCESS: u32 = 0x0000_0008;
            const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

            let exe_path = std::env::current_exe()
                .context("failed to determine current Todo.txt executable path")?;
            let install_dir = exe_path
                .parent()
                .ok_or_else(|| anyhow::anyhow!("executable has no parent directory"))?;
            let install_dir_str = install_dir.to_string_lossy();
            if install_dir_str.contains('"')
                || install_dir_str.contains('\r')
                || install_dir_str.contains('\n')
            {
                anyhow::bail!("install directory contains unsupported characters");
            }

            std::process::Command::new(installer_path)
                .arg("/S")
                // NSIS requires /D=<path> as the final unquoted argument.
                .raw_arg(format!("/D={install_dir_str}"))
                .creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP)
                .spawn()
                .with_context(|| {
                    format!("failed to launch installer {}", installer_path.display())
                })?;

            Ok(())
        }

        #[cfg(not(windows))]
        {
            let _ = (installer_path, expected_sha256);
            anyhow::bail!("silent NSIS installer execution is only supported on Windows")
        }
    }
}

pub fn verify_file_sha256(path: &Path, expected_hex: &str) -> anyhow::Result<bool> {
    use std::io::Read as _;

    let mut file = std::fs::File::open(path)
        .with_context(|| format!("failed to open {} for SHA-256 verification", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buf)
            .with_context(|| format!("failed reading {}", path.display()))?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
    }
    let actual = hex_encode_lower(&hasher.finalize());
    Ok(actual.eq_ignore_ascii_case(expected_hex.trim()))
}

fn hex_encode_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

pub fn cleanup_stale_installers_in(updates_dir: &Path, current_version: &str) -> usize {
    let Ok(entries) = std::fs::read_dir(updates_dir) else {
        return 0;
    };
    let current = parse_semver(current_version).ok();
    let mut removed = 0;

    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };

        if name.ends_with(".part") {
            if std::fs::remove_file(&path).is_ok() {
                removed += 1;
            }
            continue;
        }

        if let Some(rest) = name.strip_prefix(INSTALLER_FILENAME_PREFIX)
            && let Some(ver_str) = rest
                .strip_suffix(".exe")
                .or_else(|| rest.strip_suffix(".dmg"))
        {
            let should_remove = match (current.as_ref(), parse_semver(ver_str)) {
                (Some(cur), Ok(file_ver)) => file_ver <= *cur,
                _ => false,
            };
            if should_remove && std::fs::remove_file(&path).is_ok() {
                removed += 1;
            }
        }
    }

    removed
}

pub struct UpdateManager {
    service: Arc<UpdaterService>,
    state: Arc<tokio::sync::RwLock<UpdateSnapshot>>,
    config: Arc<tokio::sync::RwLock<UpdateConfig>>,
    check_lock: Arc<tokio::sync::Mutex<()>>,
    updates_tx: async_channel::Sender<UpdateSnapshot>,
}

impl UpdateManager {
    pub fn new(initial_config: UpdateConfig) -> (Arc<Self>, async_channel::Receiver<UpdateSnapshot>) {
        Self::with_service(Arc::new(UpdaterService::new()), initial_config)
    }

    pub fn with_service(
        service: Arc<UpdaterService>,
        initial_config: UpdateConfig,
    ) -> (Arc<Self>, async_channel::Receiver<UpdateSnapshot>) {
        let (updates_tx, updates_rx) = async_channel::unbounded();
        let initial_status = match service.mode() {
            UpdaterMode::Disabled { reason } => UpdateStatus::Disabled {
                reason: reason.clone(),
            },
            _ => UpdateStatus::Idle,
        };
        let state = Arc::new(tokio::sync::RwLock::new(UpdateSnapshot {
            status: initial_status,
            last_check: None,
            can_auto_install: service.can_auto_install(),
        }));
        let manager = Arc::new(Self {
            service,
            state,
            config: Arc::new(tokio::sync::RwLock::new(initial_config)),
            check_lock: Arc::new(tokio::sync::Mutex::new(())),
            updates_tx,
        });
        (manager, updates_rx)
    }

    pub fn initial_snapshot(&self) -> UpdateSnapshot {
        self.state.blocking_read().clone()
    }

    fn emit(&self, snapshot: UpdateSnapshot) {
        let _ = self.updates_tx.try_send(snapshot);
    }

    pub fn start_background_loop(self: &Arc<Self>) {
        let this = Arc::clone(self);
        tokio_runtime().spawn(async move {
            if this.service.is_disabled() {
                let config = this.config.read().await.clone();
                this.service.log_dev_disabled_startup(&config);
                return;
            }

            let service_for_cleanup = Arc::clone(&this.service);
            let _ =
                tokio::task::spawn_blocking(move || service_for_cleanup.cleanup_stale_installers())
                    .await;

            tokio::time::sleep(BACKGROUND_INITIAL_DELAY).await;
            loop {
                let auto_check = this.config.read().await.auto_check;
                if auto_check && let Err(err) = this.check_for_updates(false).await {
                    eprintln!("[updater] Background update check failed: {err}");
                }
                tokio::time::sleep(BACKGROUND_POLL_INTERVAL).await;
            }
        });
    }

    pub async fn update_config(&self, config: UpdateConfig) {
        *self.config.write().await = config;
    }

    pub async fn check_for_updates(self: &Arc<Self>, is_manual: bool) -> anyhow::Result<()> {
        if self.service.is_disabled() {
            return Ok(());
        }
        let Ok(_check_guard) = self.check_lock.try_lock() else {
            return Ok(());
        };

        {
            let mut guard = self.state.write().await;
            let busy = matches!(
                guard.status,
                UpdateStatus::Checking
                    | UpdateStatus::Downloading { .. }
                    | UpdateStatus::Installing { .. }
            ) || (!is_manual && matches!(guard.status, UpdateStatus::ReadyToInstall { .. }));
            if busy {
                return Ok(());
            }
            if is_manual {
                guard.status = UpdateStatus::Checking;
                let snap = guard.clone();
                drop(guard);
                self.emit(snap);
            }
        }

        let (auto_download, skipped_version) = {
            let cfg = self.config.read().await;
            (cfg.auto_download, cfg.skipped_version.clone())
        };

        let result = self.service.check_for_update().await;
        let checked_at = Utc::now();
        let mut auto_download_target: Option<UpdateReleaseInfo> = None;

        {
            let mut guard = self.state.write().await;
            guard.last_check = Some(checked_at);
            match result {
                Ok(CheckResult::UpToDate) => {
                    guard.status = UpdateStatus::UpToDate { checked_at };
                }
                Ok(CheckResult::UpdateAvailable(info)) => {
                    let is_skipped = !is_manual
                        && skipped_version.as_deref() == Some(info.version.as_str());
                    if is_skipped {
                        guard.status = UpdateStatus::UpToDate { checked_at };
                    } else {
                        let can_auto_install =
                            self.service.can_auto_install() && info.asset.is_some();
                        if can_auto_install && auto_download {
                            auto_download_target = Some(info);
                        } else {
                            guard.status = UpdateStatus::Available {
                                info,
                                can_auto_install,
                            };
                        }
                    }
                }
                Err(err) => {
                    if is_manual {
                        guard.status = UpdateStatus::Error {
                            message: err.to_string(),
                            info: None,
                            checked_at,
                        };
                    } else {
                        eprintln!("[updater] Background update check failed: {err}");
                        if matches!(guard.status, UpdateStatus::Checking) {
                            guard.status = UpdateStatus::Idle;
                        }
                    }
                }
            }
            let snap = guard.clone();
            drop(guard);
            self.emit(snap);
        }

        drop(_check_guard);
        if let Some(info) = auto_download_target {
            self.download_update(info).await?;
        }
        Ok(())
    }

    pub async fn download_update(self: &Arc<Self>, info: UpdateReleaseInfo) -> anyhow::Result<()> {
        {
            let mut guard = self.state.write().await;
            if matches!(
                guard.status,
                UpdateStatus::Downloading { .. } | UpdateStatus::Installing { .. }
            ) {
                return Ok(());
            }
            guard.status = UpdateStatus::Downloading {
                info: info.clone(),
                downloaded_bytes: 0,
                total_bytes: info.asset.as_ref().and_then(|a| a.size),
            };
            let snap = guard.clone();
            drop(guard);
            self.emit(snap);
        }

        let (progress_tx, mut progress_rx) = mpsc::unbounded_channel::<DownloadProgress>();
        let state_for_progress = Arc::clone(&self.state);
        let tx_for_progress = self.updates_tx.clone();
        let info_for_progress = info.clone();
        tokio_runtime().spawn(async move {
            while let Some(progress) = progress_rx.recv().await {
                let mut guard = state_for_progress.write().await;
                if matches!(guard.status, UpdateStatus::Downloading { .. }) {
                    guard.status = UpdateStatus::Downloading {
                        info: info_for_progress.clone(),
                        downloaded_bytes: progress.downloaded_bytes,
                        total_bytes: progress.total_bytes,
                    };
                    let snap = guard.clone();
                    drop(guard);
                    let _ = tx_for_progress.try_send(snap);
                }
            }
        });

        let service = Arc::clone(&self.service);
        let state_for_dl = Arc::clone(&self.state);
        let tx_for_dl = self.updates_tx.clone();
        tokio_runtime().spawn(async move {
            let res = service.download_and_verify(&info, progress_tx).await;
            let mut guard = state_for_dl.write().await;
            match res {
                Ok(installer_path) => {
                    guard.status = UpdateStatus::ReadyToInstall {
                        info,
                        installer_path,
                    };
                }
                Err(err) => {
                    guard.status = UpdateStatus::Error {
                        message: err.to_string(),
                        info: Some(info),
                        checked_at: Utc::now(),
                    };
                }
            }
            let snap = guard.clone();
            drop(guard);
            let _ = tx_for_dl.try_send(snap);
        });

        Ok(())
    }

    pub async fn install_ready_update(&self) -> anyhow::Result<()> {
        let (info, installer_path) = {
            let mut guard = self.state.write().await;
            let UpdateStatus::ReadyToInstall {
                info,
                installer_path,
            } = &guard.status
            else {
                anyhow::bail!("No downloaded update is ready to install.");
            };
            let info = info.clone();
            let installer_path = installer_path.clone();
            guard.status = UpdateStatus::Installing { info: info.clone() };
            let snap = guard.clone();
            drop(guard);
            self.emit(snap);
            (info, installer_path)
        };

        let Some(expected_sha256) = info.asset.as_ref().map(|a| a.sha256.clone()) else {
            let err_msg = "Missing installer checksum metadata.".to_string();
            let mut guard = self.state.write().await;
            guard.status = UpdateStatus::Error {
                message: err_msg.clone(),
                info: Some(info),
                checked_at: Utc::now(),
            };
            let snap = guard.clone();
            drop(guard);
            self.emit(snap);
            anyhow::bail!(err_msg);
        };

        let service = Arc::clone(&self.service);
        let spawn_res = tokio::task::spawn_blocking(move || {
            service.spawn_windows_installer(&installer_path, &expected_sha256)
        })
        .await
        .map_err(|e| anyhow::anyhow!("update install task failed: {e}"))
        .and_then(|r| r);

        if let Err(err) = spawn_res {
            let err_msg = err.to_string();
            let mut guard = self.state.write().await;
            guard.status = UpdateStatus::Error {
                message: err_msg.clone(),
                info: Some(info),
                checked_at: Utc::now(),
            };
            let snap = guard.clone();
            drop(guard);
            self.emit(snap);
            anyhow::bail!(err_msg);
        }

        Ok(())
    }

    pub async fn skip_version(&self, version: String) {
        self.config.write().await.skipped_version = normalize_skipped_version(Some(version));
        if !self.service.is_disabled() {
            let mut guard = self.state.write().await;
            guard.status = UpdateStatus::Idle;
            let snap = guard.clone();
            drop(guard);
            self.emit(snap);
        }
    }

    pub async fn clear_skipped_version(&self) {
        self.config.write().await.skipped_version = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn parse_semver_accepts_calver_without_leading_zeros_and_rejects_leading_zeros() {
        assert_eq!(
            parse_semver("2026.12.24").unwrap(),
            semver::Version::new(2026, 12, 24)
        );
        assert_eq!(
            parse_semver("v2027.1.5").unwrap(),
            semver::Version::new(2027, 1, 5)
        );
        assert!(parse_semver("2027.01.05").is_err());

        assert!(is_newer_version("2026.12.24", "2027.1.5").unwrap());
        assert!(!is_newer_version("2027.1.5", "2027.1.5").unwrap());
        assert!(is_newer_version("2027.1.5-beta.1", "2027.1.5").unwrap());
        assert!(!is_newer_version("2027.1.5", "2027.1.5-beta.1").unwrap());
    }

    #[test]
    fn validate_url_enforces_https_and_github_hosts() {
        assert!(
            validate_url(
                "https://github.com/thealternator89/todo-txt-rs/releases/latest/download/update-manifest.json",
                false
            )
            .is_ok()
        );
        assert!(
            validate_url(
                "https://objects.githubusercontent.com/github-production-release-asset/foo",
                false
            )
            .is_ok()
        );
        assert!(validate_url("http://github.com/thealternator89/todo-txt-rs", false).is_err());
        assert!(validate_url("https://evil.example.com/Todo-Txt-Setup.exe", false).is_err());
        assert!(validate_url("http://127.0.0.1:8080/update-manifest.json", false).is_err());
        assert!(validate_url("http://127.0.0.1:8080/update-manifest.json", true).is_ok());
        assert!(validate_url("http://localhost:8080/update-manifest.json", true).is_ok());
    }

    #[test]
    fn evaluate_manifest_checks_schema_version_sha256_and_asset_host() {
        let dir = TempDir::new().unwrap();
        let service = UpdaterService::with_test_config(
            UpdaterMode::FullAutoUpdate,
            UPDATE_MANIFEST_URL.to_string(),
            false,
            dir.path().to_path_buf(),
        );

        let mut platforms = HashMap::new();
        if let Some(key) = current_platform_key() {
            platforms.insert(
                key.to_string(),
                PlatformAsset {
                    asset: "Todo-Txt-Setup.exe".to_string(),
                    url: "https://github.com/thealternator89/todo-txt-rs/releases/download/9999.1.1/Todo-Txt-Setup.exe".to_string(),
                    sha256: "a".repeat(64),
                    size: Some(1024),
                },
            );
        }

        let manifest = UpdateManifest {
            schema_version: 1,
            version: "9999.1.1".to_string(),
            tag: "9999.1.1".to_string(),
            published_at: None,
            release_url: "https://github.com/thealternator89/todo-txt-rs/releases/tag/9999.1.1"
                .to_string(),
            platforms: platforms.clone(),
        };

        match service.evaluate_manifest(manifest).expect("valid manifest") {
            CheckResult::UpdateAvailable(info) => {
                assert_eq!(info.version, "9999.1.1");
                if current_platform_key().is_some() {
                    assert!(info.asset.is_some());
                }
            }
            CheckResult::UpToDate => panic!("expected update available"),
        }

        let up_to_date = UpdateManifest {
            schema_version: 1,
            version: APP_VERSION.to_string(),
            tag: APP_VERSION.to_string(),
            published_at: None,
            release_url: "https://github.com/thealternator89/todo-txt-rs/releases/tag/0.1.0"
                .to_string(),
            platforms: HashMap::new(),
        };
        assert_eq!(
            service.evaluate_manifest(up_to_date).unwrap(),
            CheckResult::UpToDate
        );

        let bad_schema = UpdateManifest {
            schema_version: 99,
            version: "9999.1.1".to_string(),
            tag: "9999.1.1".to_string(),
            published_at: None,
            release_url: "https://github.com/thealternator89/todo-txt-rs/releases/tag/9999.1.1"
                .to_string(),
            platforms,
        };
        assert!(service.evaluate_manifest(bad_schema).is_err());

        if let Some(key) = current_platform_key() {
            let mut bad_platforms = HashMap::new();
            bad_platforms.insert(
                key.to_string(),
                PlatformAsset {
                    asset: "Todo-Txt-Setup.exe".to_string(),
                    url: "https://github.com/thealternator89/todo-txt-rs/releases/download/9999.1.1/Todo-Txt-Setup.exe".to_string(),
                    sha256: "not-a-valid-sha256".to_string(),
                    size: Some(1024),
                },
            );
            let bad_sha = UpdateManifest {
                schema_version: 1,
                version: "9999.1.1".to_string(),
                tag: "9999.1.1".to_string(),
                published_at: None,
                release_url: "https://github.com/thealternator89/todo-txt-rs/releases/tag/9999.1.1"
                    .to_string(),
                platforms: bad_platforms,
            };
            assert!(service.evaluate_manifest(bad_sha).is_err());

            let mut bad_host_platforms = HashMap::new();
            bad_host_platforms.insert(
                key.to_string(),
                PlatformAsset {
                    asset: "Todo-Txt-Setup.exe".to_string(),
                    url: "https://evil.example.com/Todo-Txt-Setup.exe".to_string(),
                    sha256: "a".repeat(64),
                    size: Some(1024),
                },
            );
            let bad_host = UpdateManifest {
                schema_version: 1,
                version: "9999.1.1".to_string(),
                tag: "9999.1.1".to_string(),
                published_at: None,
                release_url: "https://github.com/thealternator89/todo-txt-rs/releases/tag/9999.1.1"
                    .to_string(),
                platforms: bad_host_platforms,
            };
            assert!(service.evaluate_manifest(bad_host).is_err());
        }
    }

    #[test]
    fn installer_filename_uses_asset_extension() {
        assert_eq!(
            installer_filename("2026.12.24", "Todo-Txt-Setup.exe"),
            "Todo-Txt-Setup-2026.12.24.exe"
        );
        assert_eq!(
            installer_filename("2026.12.24", "Todo-Txt-macos-arm64.dmg"),
            "Todo-Txt-Setup-2026.12.24.dmg"
        );
        assert_eq!(
            installer_filename("2026.12.24+build.1", "noext"),
            "Todo-Txt-Setup-2026.12.24_build.1.exe"
        );
    }

    #[test]
    fn verify_file_sha256_and_cleanup_stale_installers_work() {
        let dir = TempDir::new().unwrap();

        let old_exe = dir.path().join("Todo-Txt-Setup-0.1.0.exe");
        let old_dmg = dir.path().join("Todo-Txt-Setup-0.1.0.dmg");
        let newer_exe = dir.path().join("Todo-Txt-Setup-2027.1.5.exe");
        let part_file = dir.path().join("Todo-Txt-Setup-2027.1.5.exe.part");

        std::fs::write(&old_exe, b"old-exe").expect("write old exe");
        std::fs::write(&old_dmg, b"old-dmg").expect("write old dmg");
        std::fs::write(&newer_exe, b"new-installer").expect("write new");
        std::fs::write(&part_file, b"partial").expect("write part");

        let expected_sha = {
            let mut h = Sha256::new();
            h.update(b"new-installer");
            hex_encode_lower(&h.finalize())
        };
        assert!(verify_file_sha256(&newer_exe, &expected_sha).unwrap());
        assert!(!verify_file_sha256(&newer_exe, &"0".repeat(64)).unwrap());

        let removed = cleanup_stale_installers_in(dir.path(), "0.1.0");
        assert_eq!(removed, 3);
        assert!(!old_exe.exists());
        assert!(!old_dmg.exists());
        assert!(!part_file.exists());
        assert!(newer_exe.exists());
    }

    #[test]
    fn validate_config_succeeds_for_default_service() {
        let service = UpdaterService::new();
        let summary = service
            .validate_config(&UpdateConfig::default())
            .expect("default updater config should be valid");
        assert!(!summary.version.is_empty());
        assert!(summary.manifest_url.starts_with("https://"));
    }

    #[test]
    fn manager_disabled_mode_and_skip_version_state() {
        let dir = TempDir::new().unwrap();
        let disabled_service = Arc::new(UpdaterService::with_test_config(
            UpdaterMode::Disabled {
                reason: "test disabled".to_string(),
            },
            UPDATE_MANIFEST_URL.to_string(),
            false,
            dir.path().to_path_buf(),
        ));
        let (disabled_mgr, disabled_rx) =
            UpdateManager::with_service(disabled_service, UpdateConfig::default());
        assert_eq!(
            disabled_mgr.initial_snapshot().status,
            UpdateStatus::Disabled {
                reason: "test disabled".to_string()
            }
        );
        tokio_runtime().block_on(async {
            disabled_mgr.check_for_updates(true).await.unwrap();
            disabled_mgr.skip_version("  v2027.1.5 ".to_string()).await;
            assert_eq!(
                disabled_mgr.config.read().await.skipped_version.as_deref(),
                Some("2027.1.5")
            );
            disabled_mgr.clear_skipped_version().await;
            assert_eq!(disabled_mgr.config.read().await.skipped_version, None);
        });
        assert!(disabled_rx.try_recv().is_err());

        let notify_service = Arc::new(UpdaterService::with_test_config(
            UpdaterMode::NotifyOnly,
            UPDATE_MANIFEST_URL.to_string(),
            false,
            dir.path().to_path_buf(),
        ));
        let (notify_mgr, notify_rx) =
            UpdateManager::with_service(notify_service, UpdateConfig::default());
        assert_eq!(notify_mgr.initial_snapshot().status, UpdateStatus::Idle);
        tokio_runtime().block_on(async {
            notify_mgr.skip_version("v2027.2.0".to_string()).await;
            assert_eq!(
                notify_mgr.config.read().await.skipped_version.as_deref(),
                Some("2027.2.0")
            );
        });
        let emitted = notify_rx.try_recv().expect("skip should emit Idle snapshot");
        assert_eq!(emitted.status, UpdateStatus::Idle);
    }
}
