use super::seed::seed_welcome_vault;
use super::{unwatch_vault, watch_vault, VaultEventSink, VaultWatcher};
use crate::SyncHooks;

/// Filesystem locations owned by the host (Tauri app data dir or the
/// daemon's `--data-dir`). Replaces the old `AppHandle::path()` lookups so
/// config loading works headless.
#[derive(Debug, Clone)]
pub struct AppPaths {
    pub data_dir: PathBuf,
}

impl AppPaths {
    pub fn new(data_dir: PathBuf) -> Self {
        Self { data_dir }
    }

    pub fn config_path(&self) -> Result<PathBuf, String> {
        fs::create_dir_all(&self.data_dir).map_err(|e| e.to_string())?;
        Ok(self.data_dir.join("riddlenote-config.json"))
    }
}
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};
use std::sync::Arc;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultSummary {
    pub name: String,
    pub path: String,
    pub last_opened: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncDevice {
    pub id: String,
    pub name: String,
    pub node_id: String,
    pub added_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncConfig {
    pub enabled: bool,
    pub onboarding_completed: bool,
    pub device_name: String,
    #[serde(default)]
    pub avatar_id: String,
    pub local_node_id: String,
    pub paired_devices: Vec<SyncDevice>,
    pub pending_invite: Option<String>,
}

impl Default for SyncConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            onboarding_completed: false,
            device_name: "My Device".to_string(),
            avatar_id: String::new(),
            local_node_id: String::new(),
            paired_devices: Vec::new(),
            pending_invite: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DeveloperConfig {
    /// Start the embedded daemon API server (HTTP API + MCP + dashboard)
    /// inside the Tauri app. Off by default.
    pub api_enabled: bool,
    pub api_bind: String,
    /// Background sync schedule mode: "always" (legacy continuous loop),
    /// "scheduled" (daily window), or "periodic" (interval + window).
    pub bg_mode: String,
    /// Daily window start in UTC minutes-of-day (frontend converts from
    /// the device's local time). Default 22:00 UTC.
    pub bg_window_start_utc_mins: u32,
    pub bg_window_duration_mins: u32,
    pub bg_periodic_interval_mins: u32,
    pub bg_periodic_window_mins: u32,
    /// Anchor epoch (seconds) for periodic mode; set on first enable.
    pub bg_anchor_unix: u64,
    /// Android: keep the persistent-notification foreground service on.
    pub bg_service_enabled: bool,
}

impl Default for DeveloperConfig {
    fn default() -> Self {
        Self {
            api_enabled: false,
            api_bind: "0.0.0.0:7432".to_string(),
            bg_mode: "always".to_string(),
            bg_window_start_utc_mins: 22 * 60,
            bg_window_duration_mins: 6,
            bg_periodic_interval_mins: 60,
            bg_periodic_window_mins: 1,
            bg_anchor_unix: 0,
            bg_service_enabled: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AppConfig {
    pub active_vault_path: Option<String>,
    pub recent_vaults: Vec<VaultSummary>,
    pub sync: SyncConfig,
    #[serde(default)]
    pub developer: DeveloperConfig,
}

pub(super) fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn load_config(paths: &AppPaths) -> Result<AppConfig, String> {
    let path = paths.config_path()?;
    let mut cfg = if !path.exists() {
        let cfg = AppConfig::default();
        save_config(paths, &cfg)?;
        cfg
    } else {
        let raw = fs::read_to_string(&path).map_err(|e| e.to_string())?;
        serde_json::from_str(&raw).map_err(|e| e.to_string())?
    };
    if let Ok(real_id) = crate::collab::local_endpoint_id(&paths.data_dir) {
        if cfg.sync.local_node_id != real_id {
            cfg.sync.local_node_id = real_id;
            let _ = save_config(paths, &cfg);
        }
    }
    // If the active vault folder no longer exists (moved/deleted) but its
    // parent is still reachable, clear it so startup falls back to the
    // vault picker/onboarding instead of a Workspace whose every command
    // fails with "Invalid vault path". When the parent is unreachable too
    // (e.g. Android storage permission not granted yet), keep the path.
    if let Some(active) = cfg.active_vault_path.clone() {
        let active_path = PathBuf::from(&active);
        let parent_reachable = active_path
            .parent()
            .map(|parent| parent.is_dir())
            .unwrap_or(false);
        if parent_reachable && !active_path.is_dir() {
            cfg.active_vault_path = None;
            let _ = save_config(paths, &cfg);
        }
    }
    Ok(cfg)
}

pub fn save_config(paths: &AppPaths, cfg: &AppConfig) -> Result<(), String> {
    let path = paths.config_path()?;
    let json = serde_json::to_string_pretty(cfg).map_err(|e| e.to_string())?;
    fs::write(path, json).map_err(|e| e.to_string())
}

fn upsert_recent_vault(cfg: &mut AppConfig, name: String, path: String) {
    cfg.recent_vaults.retain(|v| v.path != path);
    cfg.recent_vaults.insert(
        0,
        VaultSummary {
            name,
            path: path.clone(),
            last_opened: now_secs(),
        },
    );
    cfg.recent_vaults.truncate(12);
    cfg.active_vault_path = Some(path);
}

pub fn get_app_config(
    paths: &AppPaths,
    watcher: &VaultWatcher,
    sink: &Arc<dyn VaultEventSink>,
) -> Result<AppConfig, String> {
    let cfg = load_config(paths)?;
    match cfg.active_vault_path.clone() {
        Some(path) => {
            let _ = watch_vault(watcher, &path, sink.clone());
        }
        None => unwatch_vault(watcher),
    }
    Ok(cfg)
}

pub fn get_default_vault_parent(paths: &AppPaths) -> Result<String, String> {
    let dir = paths.data_dir.join("vaults");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir.to_string_lossy().to_string())
}

pub fn create_vault(
    paths: &AppPaths,
    watcher: &VaultWatcher,
    sink: &Arc<dyn VaultEventSink>,
    name: String,
    parent_dir: Option<String>,
    seed_defaults: Option<bool>,
) -> Result<AppConfig, String> {
    let clean_name = name.trim();
    if clean_name.is_empty() {
        return Err("Vault name cannot be empty".to_string());
    }

    let base_dir = match parent_dir {
        Some(p) if !p.trim().is_empty() => PathBuf::from(p),
        _ => PathBuf::from(get_default_vault_parent(paths)?),
    };

    let vault_dir = base_dir.join(clean_name);
    fs::create_dir_all(&vault_dir).map_err(|e| e.to_string())?;
    if seed_defaults.unwrap_or(true) {
        seed_welcome_vault(&vault_dir, clean_name)?;
    } else {
        fs::create_dir_all(vault_dir.join(".riddlenote")).map_err(|e| e.to_string())?;
    }

    let canon = vault_dir
        .canonicalize()
        .map_err(|e| e.to_string())?
        .to_string_lossy()
        .to_string();

    let mut cfg = load_config(paths)?;
    upsert_recent_vault(&mut cfg, clean_name.to_string(), canon);
    save_config(paths, &cfg)?;
    if let Some(path) = cfg.active_vault_path.clone() {
        let _ = watch_vault(watcher, &path, sink.clone());
    }
    Ok(cfg)
}

pub fn open_vault(
    paths: &AppPaths,
    watcher: &VaultWatcher,
    sink: &Arc<dyn VaultEventSink>,
    path: String,
) -> Result<AppConfig, String> {
    let p = PathBuf::from(path.trim());
    if !p.exists() || !p.is_dir() {
        return Err("Selected vault path is not a directory".to_string());
    }
    let canon = p.canonicalize().map_err(|e| e.to_string())?;
    let name = canon
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "Vault".to_string());

    let mut cfg = load_config(paths)?;
    upsert_recent_vault(&mut cfg, name, canon.to_string_lossy().to_string());
    save_config(paths, &cfg)?;
    if let Some(path) = cfg.active_vault_path.clone() {
        let _ = watch_vault(watcher, &path, sink.clone());
    }
    Ok(cfg)
}

pub fn forget_vault(
    paths: &AppPaths,
    watcher: &VaultWatcher,
    path: String,
    delete_files: Option<bool>,
) -> Result<AppConfig, String> {
    if delete_files.unwrap_or(false) {
        let parent = get_default_vault_parent(paths)?;
        let target = PathBuf::from(&path);
        let parent_path = PathBuf::from(&parent);
        if target.starts_with(&parent_path) && target != parent_path && target.exists() {
            fs::remove_dir_all(&target).map_err(|e| format!("Failed to delete vault: {e}"))?;
        }
    }
    let mut cfg = load_config(paths)?;
    cfg.recent_vaults.retain(|vault| vault.path != path);
    if cfg.active_vault_path.as_deref() == Some(path.as_str()) {
        cfg.active_vault_path = None;
        unwatch_vault(watcher);
    }
    save_config(paths, &cfg)?;
    Ok(cfg)
}

pub fn close_vault(paths: &AppPaths, watcher: &VaultWatcher) -> Result<AppConfig, String> {
    let mut cfg = load_config(paths)?;
    cfg.active_vault_path = None;
    save_config(paths, &cfg)?;
    unwatch_vault(watcher);
    Ok(cfg)
}

pub fn configure_sync_onboarding(
    paths: &AppPaths,
    enabled: bool,
    device_name: Option<String>,
    avatar_id: Option<String>,
    invite_ticket: Option<String>,
) -> Result<AppConfig, String> {
    let mut cfg = load_config(paths)?;
    cfg.sync.enabled = enabled;
    cfg.sync.onboarding_completed = true;
    if let Some(name) = device_name {
        let trimmed = name.trim();
        if !trimmed.is_empty() {
            cfg.sync.device_name = trimmed.to_string();
        }
    }
    if let Some(avatar) = avatar_id {
        let trimmed = avatar.trim();
        if !trimmed.is_empty() {
            cfg.sync.avatar_id = trimmed.to_string();
        }
    }
    if let Some(ticket) = invite_ticket {
        let trimmed = ticket.trim();
        if !trimmed.is_empty() {
            cfg.sync.pending_invite = Some(trimmed.to_string());
            cfg.sync.paired_devices.push(SyncDevice {
                id: format!("dev-{}", now_secs()),
                name: "Paired Peer (Pending Iroh Handshake)".to_string(),
                node_id: trimmed.chars().take(32).collect(),
                added_at: now_secs(),
            });
        }
    }
    save_config(paths, &cfg)?;
    Ok(cfg)
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct LayoutPreset {
    pub name: String,
    /// JSON-encoded dock layout, kept opaque to the backend.
    pub layout: String,
    pub saved_at: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct VaultSettings {
    pub color_scheme: String,
    pub accent_color: String,
    pub active_theme: String,
    pub enabled_snippets: Vec<String>,
    pub font_size: u16,
    pub ui_font_size: u16,
    pub font_family: String,
    pub ui_font_family: String,
    pub text_font_family: String,
    pub mono_font_family: String,
    pub default_view_mode: String,
    pub tab_size: u8,
    pub vim_mode: bool,
    pub hotkeys: std::collections::BTreeMap<String, String>,
    pub show_properties: bool,
    pub confirm_delete: bool,
    #[serde(default = "default_update_links_on_rename")]
    pub update_links_on_rename: String,
    pub attachments_folder: String,
    pub image_paste_location: String,
    pub custom_css: String,
    pub layout_presets: Vec<LayoutPreset>,
    pub allow_inline_js: bool,
    #[serde(default)]
    pub show_dev_tools_in_quick_menu: bool,
}

fn default_update_links_on_rename() -> String {
    "ask".to_string()
}

impl Default for VaultSettings {
    fn default() -> Self {
        Self {
            color_scheme: "system".to_string(),
            accent_color: String::new(),
            active_theme: String::new(),
            enabled_snippets: Vec::new(),
            font_size: 15,
            ui_font_size: 16,
            font_family: String::new(),
            ui_font_family: String::new(),
            text_font_family: String::new(),
            mono_font_family: String::new(),
            default_view_mode: "edit".to_string(),
            tab_size: 2,
            vim_mode: false,
            hotkeys: std::collections::BTreeMap::new(),
            show_properties: true,
            confirm_delete: true,
            update_links_on_rename: default_update_links_on_rename(),
            attachments_folder: "attachments".to_string(),
            image_paste_location: "same-folder".to_string(),
            custom_css: String::new(),
            layout_presets: Vec::new(),
            allow_inline_js: false,
            show_dev_tools_in_quick_menu: false,
        }
    }
}

fn vault_settings_path(vault_path: &str) -> Result<PathBuf, String> {
    let root = PathBuf::from(vault_path)
        .canonicalize()
        .map_err(|e| format!("Invalid vault path: {e}"))?;
    let meta_dir = root.join(".riddlenote");
    fs::create_dir_all(&meta_dir).map_err(|e| e.to_string())?;
    Ok(meta_dir.join("settings.json"))
}

pub fn read_vault_settings(vault_path: String) -> Result<VaultSettings, String> {
    let path = vault_settings_path(&vault_path)?;
    if !path.exists() {
        let defaults = VaultSettings::default();
        let json = serde_json::to_string_pretty(&defaults).map_err(|e| e.to_string())?;
        fs::write(&path, json).map_err(|e| e.to_string())?;
        return Ok(defaults);
    }
    let raw = fs::read_to_string(&path).map_err(|e| e.to_string())?;
    serde_json::from_str(&raw).map_err(|e| e.to_string())
}

pub fn write_vault_settings(
    hooks: Option<&SyncHooks>,
    vault_path: String,
    settings: VaultSettings,
) -> Result<(), String> {
    let path = vault_settings_path(&vault_path)?;
    let json = serde_json::to_string_pretty(&settings).map_err(|e| e.to_string())?;
    fs::write(path, json).map_err(|e| e.to_string())?;
    if let Some(hooks) = hooks {
        crate::collab::notify_fs_change(&hooks.engine, &hooks.host, &vault_path);
    }
    Ok(())
}
