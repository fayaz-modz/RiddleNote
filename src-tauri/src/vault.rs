use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Manager};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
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

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AppConfig {
    pub active_vault_path: Option<String>,
    pub recent_vaults: Vec<VaultSummary>,
    pub sync: SyncConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultEntry {
    pub name: String,
    pub rel_path: String,
    pub is_dir: bool,
    pub ext: String,
    pub size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultFontEntry {
    pub name: String,
    pub rel_path: String,
    pub ext: String,
    pub size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultCssEntry {
    pub name: String,
    pub rel_path: String,
    pub size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MovedEntry {
    pub old_rel: String,
    pub new_rel: String,
}

#[derive(Default)]
pub struct VaultWatcher {
    inner: Mutex<Option<(String, RecommendedWatcher)>>,
}

fn is_metadata_path(path: &str) -> bool {
    let norm = path.replace('\\', "/");
    norm.contains("/.riddlenote/") || norm.ends_with("/.riddlenote")
}

fn is_asset_style_path(path: &str) -> bool {
    let norm = path.replace('\\', "/");
    norm.contains("/.riddlenote/themes/")
        || norm.ends_with("/.riddlenote/themes")
        || norm.contains("/.riddlenote/snippets/")
        || norm.ends_with("/.riddlenote/snippets")
        || norm.contains("/.riddlenote/fonts/")
        || norm.ends_with("/.riddlenote/fonts")
}

/// Keep a recursive filesystem watcher pointed at the active vault and emit
/// `vault-fs-changed` so the UI can refresh when files change outside the app.
pub fn watch_vault(app: &AppHandle, vault_path: &str) -> Result<(), String> {
    let state = app.state::<VaultWatcher>();
    let mut guard = state.inner.lock().map_err(|e| e.to_string())?;

    if guard.as_ref().map(|(path, _)| path.as_str()) == Some(vault_path) {
        return Ok(());
    }
    *guard = None;

    let app_handle = app.clone();
    let mut watcher = notify::recommended_watcher(
        move |res: Result<notify::Event, notify::Error>| {
            let Ok(event) = res else { return };
            if !matches!(
                event.kind,
                notify::EventKind::Create(_)
                    | notify::EventKind::Modify(_)
                    | notify::EventKind::Remove(_)
            ) {
                return;
            }
            let paths: Vec<String> = event
                .paths
                .iter()
                .map(|p| p.to_string_lossy().to_string())
                .collect();
            if paths.iter().any(|p| is_asset_style_path(p)) {
                let _ = app_handle.emit("vault-assets-changed", &paths);
            }
            if !paths.is_empty() && paths.iter().all(|p| is_metadata_path(p)) {
                return;
            }
            let _ = app_handle.emit("vault-fs-changed", paths);
        },
    )
    .map_err(|e| e.to_string())?;

    watcher
        .watch(Path::new(vault_path), RecursiveMode::Recursive)
        .map_err(|e| e.to_string())?;

    *guard = Some((vault_path.to_string(), watcher));
    Ok(())
}

fn unwatch_vault(app: &AppHandle) {
    if let Ok(mut guard) = app.state::<VaultWatcher>().inner.lock() {
        *guard = None;
    }
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn config_path(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app.path().app_data_dir().map_err(|e| e.to_string())?;
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir.join("riddlenote-config.json"))
}

pub(crate) fn load_config(app: &AppHandle) -> Result<AppConfig, String> {
    let path = config_path(app)?;
    let mut cfg = if !path.exists() {
        let cfg = AppConfig::default();
        save_config(app, &cfg)?;
        cfg
    } else {
        let raw = fs::read_to_string(&path).map_err(|e| e.to_string())?;
        serde_json::from_str(&raw).map_err(|e| e.to_string())?
    };
    if let Ok(real_id) = crate::collab::local_endpoint_id(app) {
        if cfg.sync.local_node_id != real_id {
            cfg.sync.local_node_id = real_id;
            let _ = save_config(app, &cfg);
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
            let _ = save_config(app, &cfg);
        }
    }
    Ok(cfg)
}

fn save_config(app: &AppHandle, cfg: &AppConfig) -> Result<(), String> {
    let path = config_path(app)?;
    let json = serde_json::to_string_pretty(cfg).map_err(|e| e.to_string())?;
    fs::write(path, json).map_err(|e| e.to_string())
}

pub(crate) fn resolve_scoped_path(vault_root: &str, rel_path: &str) -> Result<PathBuf, String> {
    let root = PathBuf::from(vault_root)
        .canonicalize()
        .map_err(|e| format!("Invalid vault root: {e}"))?;

    let rel = Path::new(rel_path);
    for comp in rel.components() {
        match comp {
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err("Path escapes vault scope".to_string());
            }
            _ => {}
        }
    }

    let joined = root.join(rel);
    if joined.exists() {
        let canon = joined.canonicalize().map_err(|e| e.to_string())?;
        if !canon.starts_with(&root) {
            return Err("Path escapes vault scope".to_string());
        }
        return Ok(canon);
    }

    if let Some(parent) = joined.parent() {
        if parent.exists() {
            let canon_parent = parent.canonicalize().map_err(|e| e.to_string())?;
            if !canon_parent.starts_with(&root) {
                return Err("Path escapes vault scope".to_string());
            }
        }
    }

    Ok(joined)
}

fn seed_welcome_vault(vault_dir: &Path, vault_name: &str) -> Result<(), String> {
    let meta_dir = vault_dir.join(".riddlenote");
    let attachments_dir = vault_dir.join("attachments");
    fs::create_dir_all(&meta_dir).map_err(|e| e.to_string())?;
    fs::create_dir_all(&attachments_dir).map_err(|e| e.to_string())?;

    let meta = serde_json::json!({
        "name": vault_name,
        "createdAt": now_secs(),
        "schemaVersion": 1
    });
    fs::write(
        meta_dir.join("vault.json"),
        serde_json::to_string_pretty(&meta).unwrap(),
    )
    .map_err(|e| e.to_string())?;

    let welcome_md = format!(
        r#"---
title: Welcome to {vault_name}
tags: [riddlenote, getting-started]
---

# Welcome to {vault_name}

RiddleNote is a local-first, cross-platform workspace with live **HTML/JS**, **SVG**, **Math**, **Media**, and **Custom Element** embeddings.

> [!tip] Quick Navigation
> Click any wikilink like [[Architecture Notes]] to open or create it, or switch between **Edit**, **Split**, and **Preview** in the toolbar.

## Inline Math & Equations

Euler's identity $e^{{i\pi}} + 1 = 0$ renders inline, and block equations work too:

$$
\mathcal{{L}}(\theta) = -\sum_{{i=1}}^{{N}} y_i \log(\hat{{y}}_i)
$$

## Embedded HTML with JS

![[attachments/demo-chart.html]]

## Embedded SVG

![[attachments/diagram.svg]]

## Custom Plugin Element

```rn-component:callout-card
title: Custom Element Syntax
badge: Plugin API
body: Plugins can register custom elements rendered directly inside Markdown notes with persistent theme variables.
```
"#
    );

    let arch_md = r#"# Architecture Notes

- Local-first storage scoped to the active vault
- Stable `.rn-*` DOM & CSS cascade layers (`base < plugin < theme < user`)
- Upcoming: SQLite FTS5 indexing, `sql:` / `js:` blocks, and `iroh` P2P sync
"#;

    let demo_html = r#"<!doctype html>
<html>
<head>
<meta charset="utf-8" />
<style>
  body {
    margin: 0;
    padding: 14px;
    font-family: ui-sans-serif, system-ui, sans-serif;
    background: #faf8f5;
    color: #1c1917;
  }
  .row { display: flex; align-items: center; justify-content: space-between; margin-bottom: 10px; }
  .bars { display: flex; gap: 8px; align-items: flex-end; height: 90px; }
  .bar { flex: 1; background: #1c1917; border-radius: 3px 3px 0 0; transition: height 200ms ease; }
  button {
    border: 1px solid #d6d3d1;
    background: #fff;
    padding: 4px 10px;
    border-radius: 4px;
    cursor: pointer;
    font-size: 12px;
  }
</style>
</head>
<body>
  <div class="row">
    <strong>Interactive HTML + JS Embed</strong>
    <button id="shuffle">Randomize</button>
  </div>
  <div class="bars" id="bars"></div>
  <script>
    const bars = document.getElementById("bars");
    function render() {
      bars.innerHTML = "";
      for (let i = 0; i < 8; i++) {
        const d = document.createElement("div");
        d.className = "bar";
        d.style.height = (20 + Math.floor(Math.random() * 70)) + "px";
        bars.appendChild(d);
      }
    }
    document.getElementById("shuffle").addEventListener("click", render);
    render();
  </script>
</body>
</html>
"#;

    let demo_svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 420 110" width="100%" height="110">
  <rect x="1" y="1" width="418" height="108" rx="6" fill="#faf8f5" stroke="#d6d3d1" />
  <rect x="24" y="30" width="104" height="48" rx="4" fill="#ffffff" stroke="#1c1917" />
  <text x="76" y="59" text-anchor="middle" font-family="monospace" font-size="12" fill="#1c1917">Markdown</text>
  <line x1="128" y1="54" x2="158" y2="54" stroke="#1c1917" stroke-width="1.5" />
  <rect x="158" y="30" width="104" height="48" rx="4" fill="#ffffff" stroke="#1c1917" />
  <text x="210" y="59" text-anchor="middle" font-family="monospace" font-size="12" fill="#1c1917">SQLite Index</text>
  <line x1="262" y1="54" x2="292" y2="54" stroke="#1c1917" stroke-width="1.5" />
  <rect x="292" y="30" width="104" height="48" rx="4" fill="#1c1917" />
  <text x="344" y="59" text-anchor="middle" font-family="monospace" font-size="12" fill="#faf8f5">Iroh P2P</text>
</svg>
"##;

    let demo_md = r#"---
title: RiddleNote Interactive Demo
tags: [demo, markdown, sandbox]
author: RiddleNote
---

# RiddleNote Editing Demo

Edit anywhere in live preview mode — press Ctrl+E to toggle Edit / Preview, or Ctrl+, to open Settings.

## Text, Links & Code

Write **bold**, *italic*, and `inline code` alongside [[Welcome]] wikilinks.

```ts
function greet(name: string): string {
  return `Hello from ${name}!`;
}
```

## Lists, Checklists & Sub-Items

- Bullet item aligned cleanly
- [ ] Unchecked checklist item
- [x] Completed checklist item
- [*] Highlighted star task
1. Ordered parent item
    1. Nested ordered item
    - Nested bullet inside ordered list
    - [*] Nested star task

## Callouts (Arrow Navigation & Enter Exit)

Move down with ArrowDown from this line into the callout below, and press Enter on an empty > line inside to exit cleanly:

> [!note] Keyboard Navigation
> Cursor ArrowDown and ArrowUp step inside rendered blocks instead of skipping over them.
> Press Enter on an empty > line to exit out of the callout.

> [!tip] Callout Variants
> Try changing [!tip] to [!warning] or [!info] while editing inside.

---

## Math Equations

Inline math like $x$, $E = mc^2$, and $\alpha + \beta = \gamma$ renders right inside sentences, while $$ m_i = \frac{x_i}{\sum_j x_j} $$ renders as display block math.

- List item with inline math $a^2 + b^2 = c^2$
- List item with block math $$ \sum_{k=1}^{n} k = \frac{n(n+1)}{2} $$

Single-line block equation:

$$ \mathcal{L}(\theta) = -\sum_{i=1}^{N} y_i \log(\hat{y}_i) $$

Multi-line matrix equation:

$$
\nabla f(x) = \begin{bmatrix} \frac{\partial f}{\partial x_1} \\ \frac{\partial f}{\partial x_2} \end{bmatrix}
$$

## Custom Plugin Element

```rn-component:callout-card
title: Plugin Component Syntax
badge: Live Widget
body: Custom elements render inline while collapsed and reveal editable source on cursor entry.
```

## Embedded HTML/JS & SVG

![[attachments/demo-chart.html]]

![[attachments/diagram.svg]]
"#;

    if !vault_dir.join("Welcome.md").exists() {
        fs::write(vault_dir.join("Welcome.md"), welcome_md).map_err(|e| e.to_string())?;
    }
    if !vault_dir.join("Demo.md").exists() {
        fs::write(vault_dir.join("Demo.md"), demo_md).map_err(|e| e.to_string())?;
    }
    if !vault_dir.join("Architecture Notes.md").exists() {
        fs::write(vault_dir.join("Architecture Notes.md"), arch_md).map_err(|e| e.to_string())?;
    }
    if !attachments_dir.join("demo-chart.html").exists() {
        fs::write(attachments_dir.join("demo-chart.html"), demo_html)
            .map_err(|e| e.to_string())?;
    }
    if !attachments_dir.join("diagram.svg").exists() {
        fs::write(attachments_dir.join("diagram.svg"), demo_svg).map_err(|e| e.to_string())?;
    }

    ensure_default_fonts(&meta_dir.join("fonts"))?;

    Ok(())
}

const BUNDLED_FONT_FILES: &[(&str, &[u8])] = &[
    (
        "JetBrainsMono-Regular.ttf",
        include_bytes!("../../static/fonts/JetBrainsMono-Regular.ttf"),
    ),
    (
        "JetBrainsMono-Italic.ttf",
        include_bytes!("../../static/fonts/JetBrainsMono-Italic.ttf"),
    ),
    (
        "JetBrainsMono-Medium.ttf",
        include_bytes!("../../static/fonts/JetBrainsMono-Medium.ttf"),
    ),
    (
        "JetBrainsMono-SemiBold.ttf",
        include_bytes!("../../static/fonts/JetBrainsMono-SemiBold.ttf"),
    ),
    (
        "JetBrainsMono-Bold.ttf",
        include_bytes!("../../static/fonts/JetBrainsMono-Bold.ttf"),
    ),
    (
        "JetBrainsMono-BoldItalic.ttf",
        include_bytes!("../../static/fonts/JetBrainsMono-BoldItalic.ttf"),
    ),
];

const BUNDLED_FONTS_CSS: &str = r#"@font-face {
  font-family: "JetBrains Mono";
  src: url("JetBrainsMono-Regular.ttf") format("truetype");
  font-weight: 400;
  font-style: normal;
  font-display: swap;
}

@font-face {
  font-family: "JetBrains Mono";
  src: url("JetBrainsMono-Italic.ttf") format("truetype");
  font-weight: 400;
  font-style: italic;
  font-display: swap;
}

@font-face {
  font-family: "JetBrains Mono";
  src: url("JetBrainsMono-Medium.ttf") format("truetype");
  font-weight: 500;
  font-style: normal;
  font-display: swap;
}

@font-face {
  font-family: "JetBrains Mono";
  src: url("JetBrainsMono-SemiBold.ttf") format("truetype");
  font-weight: 600;
  font-style: normal;
  font-display: swap;
}

@font-face {
  font-family: "JetBrains Mono";
  src: url("JetBrainsMono-Bold.ttf") format("truetype");
  font-weight: 700;
  font-style: normal;
  font-display: swap;
}

@font-face {
  font-family: "JetBrains Mono";
  src: url("JetBrainsMono-BoldItalic.ttf") format("truetype");
  font-weight: 700;
  font-style: italic;
  font-display: swap;
}
"#;

fn ensure_default_fonts(fonts_dir: &Path) -> Result<(), String> {
    if fonts_dir.exists() {
        return Ok(());
    }
    fs::create_dir_all(fonts_dir).map_err(|e| e.to_string())?;
    for (name, bytes) in BUNDLED_FONT_FILES {
        fs::write(fonts_dir.join(name), bytes).map_err(|e| e.to_string())?;
    }
    fs::write(fonts_dir.join("jetbrains-mono.css"), BUNDLED_FONTS_CSS).map_err(|e| e.to_string())?;
    Ok(())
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

#[tauri::command]
pub fn get_app_config(app: AppHandle) -> Result<AppConfig, String> {
    let cfg = load_config(&app)?;
    match cfg.active_vault_path.clone() {
        Some(path) => {
            let _ = watch_vault(&app, &path);
        }
        None => unwatch_vault(&app),
    }
    Ok(cfg)
}

#[tauri::command]
pub fn get_default_vault_parent(app: AppHandle) -> Result<String, String> {
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|e| e.to_string())?
        .join("vaults");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir.to_string_lossy().to_string())
}

#[tauri::command]
pub fn create_vault(
    app: AppHandle,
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
        _ => PathBuf::from(get_default_vault_parent(app.clone())?),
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

    let mut cfg = load_config(&app)?;
    upsert_recent_vault(&mut cfg, clean_name.to_string(), canon);
    save_config(&app, &cfg)?;
    if let Some(path) = cfg.active_vault_path.clone() {
        let _ = watch_vault(&app, &path);
    }
    Ok(cfg)
}

#[tauri::command]
pub fn open_vault(app: AppHandle, path: String) -> Result<AppConfig, String> {
    let p = PathBuf::from(path.trim());
    if !p.exists() || !p.is_dir() {
        return Err("Selected vault path is not a directory".to_string());
    }
    let canon = p.canonicalize().map_err(|e| e.to_string())?;
    let name = canon
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "Vault".to_string());

    let mut cfg = load_config(&app)?;
    upsert_recent_vault(&mut cfg, name, canon.to_string_lossy().to_string());
    save_config(&app, &cfg)?;
    if let Some(path) = cfg.active_vault_path.clone() {
        let _ = watch_vault(&app, &path);
    }
    Ok(cfg)
}

#[tauri::command]
pub fn forget_vault(
    app: AppHandle,
    path: String,
    delete_files: Option<bool>,
) -> Result<AppConfig, String> {
    if delete_files.unwrap_or(false) {
        let parent = get_default_vault_parent(app.clone())?;
        let target = PathBuf::from(&path);
        let parent_path = PathBuf::from(&parent);
        if target.starts_with(&parent_path) && target != parent_path && target.exists() {
            fs::remove_dir_all(&target).map_err(|e| format!("Failed to delete vault: {e}"))?;
        }
    }
    let mut cfg = load_config(&app)?;
    cfg.recent_vaults.retain(|vault| vault.path != path);
    if cfg.active_vault_path.as_deref() == Some(path.as_str()) {
        cfg.active_vault_path = None;
        unwatch_vault(&app);
    }
    save_config(&app, &cfg)?;
    Ok(cfg)
}

#[tauri::command]
pub fn close_vault(app: AppHandle) -> Result<AppConfig, String> {
    let mut cfg = load_config(&app)?;
    cfg.active_vault_path = None;
    save_config(&app, &cfg)?;
    unwatch_vault(&app);
    Ok(cfg)
}

#[tauri::command]
pub fn configure_sync_onboarding(
    app: AppHandle,
    enabled: bool,
    device_name: Option<String>,
    avatar_id: Option<String>,
    invite_ticket: Option<String>,
) -> Result<AppConfig, String> {
    let mut cfg = load_config(&app)?;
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
    save_config(&app, &cfg)?;
    Ok(cfg)
}

fn collect_entries(root: &Path, dir: &Path, out: &mut Vec<VaultEntry>) -> Result<(), String> {
    let mut items: Vec<_> = fs::read_dir(dir)
        .map_err(|e| e.to_string())?
        .filter_map(|e| e.ok())
        .collect();

    items.sort_by(|a, b| {
        let a_dir = a.file_type().map(|t| t.is_dir()).unwrap_or(false);
        let b_dir = b.file_type().map(|t| t.is_dir()).unwrap_or(false);
        b_dir.cmp(&a_dir).then_with(|| {
            a.file_name()
                .to_string_lossy()
                .to_lowercase()
                .cmp(&b.file_name().to_string_lossy().to_lowercase())
        })
    });

    for entry in items {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') && !name.starts_with(".conflict.") {
            continue;
        }
        let path = entry.path();
        let meta = entry.metadata().map_err(|e| e.to_string())?;
        let is_dir = meta.is_dir();
        let rel = path
            .strip_prefix(root)
            .map_err(|e| e.to_string())?
            .to_string_lossy()
            .replace('\\', "/");
        let ext = if is_dir {
            String::new()
        } else {
            path.extension()
                .map(|e| e.to_string_lossy().to_lowercase())
                .unwrap_or_default()
        };

        out.push(VaultEntry {
            name,
            rel_path: rel,
            is_dir,
            ext,
            size: meta.len(),
        });

        if is_dir {
            collect_entries(root, &path, out)?;
        }
    }
    Ok(())
}

#[tauri::command]
pub fn list_vault_tree(vault_path: String) -> Result<Vec<VaultEntry>, String> {
    let root = PathBuf::from(&vault_path)
        .canonicalize()
        .map_err(|e| format!("Invalid vault path: {e}"))?;
    let mut entries = Vec::new();
    collect_entries(&root, &root, &mut entries)?;
    Ok(entries)
}

#[tauri::command]
pub fn read_vault_file(vault_path: String, rel_path: String) -> Result<String, String> {
    let target = resolve_scoped_path(&vault_path, &rel_path)?;
    fs::read_to_string(target).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn read_vault_binary_data_url(vault_path: String, rel_path: String) -> Result<String, String> {
    let target = resolve_scoped_path(&vault_path, &rel_path)?;
    let bytes = fs::read(&target).map_err(|e| e.to_string())?;
    let ext = target
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let mime = match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "ogg" => "audio/ogg",
        "pdf" => "application/pdf",
        "html" | "htm" => "text/html",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "css" => "text/css",
        _ => "application/octet-stream",
    };
    Ok(format!("data:{mime};base64,{}", BASE64.encode(bytes)))
}

#[tauri::command]
pub fn list_vault_fonts(vault_path: String) -> Result<Vec<VaultFontEntry>, String> {
    let root = PathBuf::from(&vault_path)
        .canonicalize()
        .map_err(|e| format!("Invalid vault path: {e}"))?;
    let fonts_dir = root.join(".riddlenote").join("fonts");
    ensure_default_fonts(&fonts_dir)?;

    let mut out = Vec::new();
    let entries = fs::read_dir(&fonts_dir).map_err(|e| e.to_string())?;
    for item in entries {
        let entry = item.map_err(|e| e.to_string())?;
        let path = entry.path();
        let meta = entry.metadata().map_err(|e| e.to_string())?;
        if !meta.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if !matches!(ext.as_str(), "ttf" | "otf" | "woff" | "woff2" | "css") {
            continue;
        }
        out.push(VaultFontEntry {
            rel_path: format!(".riddlenote/fonts/{name}"),
            name,
            ext,
            size: meta.len(),
        });
    }
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    Ok(out)
}

fn list_vault_css_dir(vault_path: &str, subdir: &str) -> Result<Vec<VaultCssEntry>, String> {
    let root = PathBuf::from(vault_path)
        .canonicalize()
        .map_err(|e| format!("Invalid vault path: {e}"))?;
    let dir = root.join(".riddlenote").join(subdir);
    if !dir.exists() {
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    }

    let mut out = Vec::new();
    let entries = fs::read_dir(&dir).map_err(|e| e.to_string())?;
    for item in entries {
        let entry = item.map_err(|e| e.to_string())?;
        let path = entry.path();
        let meta = entry.metadata().map_err(|e| e.to_string())?;
        if !meta.is_file() {
            continue;
        }
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if ext != "css" {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        out.push(VaultCssEntry {
            rel_path: format!(".riddlenote/{subdir}/{name}"),
            name,
            size: meta.len(),
        });
    }
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    Ok(out)
}

#[tauri::command]
pub fn list_vault_themes(vault_path: String) -> Result<Vec<VaultCssEntry>, String> {
    list_vault_css_dir(&vault_path, "themes")
}

#[tauri::command]
pub fn list_vault_snippets(vault_path: String) -> Result<Vec<VaultCssEntry>, String> {
    list_vault_css_dir(&vault_path, "snippets")
}

static RECENT_LOCAL_WRITES: OnceLock<Mutex<HashMap<PathBuf, Instant>>> = OnceLock::new();

fn canonical_or_raw(path: &Path) -> PathBuf {
    if let Ok(canon) = path.canonicalize() {
        return canon;
    }
    if let (Some(parent), Some(name)) = (path.parent(), path.file_name()) {
        if let Ok(p) = parent.canonicalize() {
            return p.join(name);
        }
    }
    path.to_path_buf()
}

pub(crate) fn mark_recent_local_write(path: &Path) {
    let key = canonical_or_raw(path);
    let map = RECENT_LOCAL_WRITES.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(mut guard) = map.lock() {
        let now = Instant::now();
        guard.retain(|_, ts| now.duration_since(*ts) < Duration::from_secs(60));
        guard.insert(key, now);
    }
}

pub(crate) fn is_recently_written_locally(path: &Path, within: Duration) -> bool {
    let key = canonical_or_raw(path);
    let Some(map) = RECENT_LOCAL_WRITES.get() else {
        return false;
    };
    let Ok(guard) = map.lock() else {
        return false;
    };
    guard
        .get(&key)
        .map(|ts| ts.elapsed() < within)
        .unwrap_or(false)
}

#[tauri::command]
pub fn write_vault_file(
    vault_path: String,
    rel_path: String,
    content: String,
) -> Result<(), String> {
    let target = resolve_scoped_path(&vault_path, &rel_path)?;
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    mark_recent_local_write(&target);
    let res = fs::write(&target, content).map_err(|e| e.to_string());
    mark_recent_local_write(&target);
    res
}

#[tauri::command]
pub fn write_vault_binary_file(
    vault_path: String,
    rel_path: String,
    data: Vec<u8>,
) -> Result<(), String> {
    let target = resolve_scoped_path(&vault_path, &rel_path)?;
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    mark_recent_local_write(&target);
    let res = fs::write(&target, data).map_err(|e| e.to_string());
    mark_recent_local_write(&target);
    res
}

#[tauri::command]
pub fn create_vault_entry(
    vault_path: String,
    rel_path: String,
    is_dir: bool,
) -> Result<(), String> {
    let target = resolve_scoped_path(&vault_path, &rel_path)?;
    if target.exists() {
        return Err("Entry already exists".to_string());
    }
    if is_dir {
        fs::create_dir_all(target).map_err(|e| e.to_string())?;
    } else {
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let stem = target
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "Untitled".to_string());
        let initial = if target.extension().and_then(|e| e.to_str()) == Some("md") {
            format!("# {stem}\n\n")
        } else {
            String::new()
        };
        fs::write(target, initial).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn dedupe_top_level_paths(paths: &[String]) -> Vec<String> {
    let mut normalized: Vec<String> = paths
        .iter()
        .map(|p| p.trim_matches('/').replace('\\', "/"))
        .filter(|p| !p.is_empty())
        .collect();
    normalized.sort_by_key(|p| p.len());
    normalized.dedup();
    let mut top = Vec::new();
    for p in normalized {
        if !top.iter().any(|anc: &String| p.starts_with(&format!("{anc}/"))) {
            top.push(p);
        }
    }
    top
}

#[tauri::command]
pub fn delete_vault_entry(
    app: AppHandle,
    vault_path: String,
    rel_path: String,
) -> Result<(), String> {
    let target = resolve_scoped_path(&vault_path, &rel_path)?;
    if !target.exists() {
        return Ok(());
    }
    let is_dir = target.is_dir();
    if is_dir {
        fs::remove_dir_all(target).map_err(|e| e.to_string())?;
    } else {
        fs::remove_file(target).map_err(|e| e.to_string())?;
    }
    crate::collab::notify_local_deletes(&app, &vault_path, &[(rel_path, is_dir)]);
    Ok(())
}

#[tauri::command]
pub fn delete_vault_entries(
    app: AppHandle,
    vault_path: String,
    rel_paths: Vec<String>,
) -> Result<(), String> {
    let mut deleted = Vec::new();
    for rel in dedupe_top_level_paths(&rel_paths) {
        let target = resolve_scoped_path(&vault_path, &rel)?;
        if !target.exists() {
            continue;
        }
        let is_dir = target.is_dir();
        if is_dir {
            fs::remove_dir_all(target).map_err(|e| e.to_string())?;
        } else {
            fs::remove_file(target).map_err(|e| e.to_string())?;
        }
        deleted.push((rel, is_dir));
    }
    if !deleted.is_empty() {
        crate::collab::notify_local_deletes(&app, &vault_path, &deleted);
    }
    Ok(())
}

#[tauri::command]
pub fn rename_vault_entry(
    app: AppHandle,
    vault_path: String,
    old_rel: String,
    new_rel: String,
) -> Result<(), String> {
    if new_rel == old_rel || new_rel.starts_with(&format!("{old_rel}/")) {
        return Err("Invalid target path".to_string());
    }
    let src = resolve_scoped_path(&vault_path, &old_rel)?;
    let dst = resolve_scoped_path(&vault_path, &new_rel)?;
    if dst.exists() && !old_rel.eq_ignore_ascii_case(&new_rel) {
        return Err(format!("Destination already exists: {new_rel}"));
    }
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let is_dir = src.is_dir();
    fs::rename(src, dst).map_err(|e| e.to_string())?;
    crate::collab::notify_local_rename(&app, &vault_path, &old_rel, &new_rel, is_dir);
    Ok(())
}

fn unique_dest_path(dest_dir: &Path, file_name: &str) -> PathBuf {
    let candidate = dest_dir.join(file_name);
    if !candidate.exists() {
        return candidate;
    }
    let path = Path::new(file_name);
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or(file_name);
    let ext = path.extension().and_then(|s| s.to_str());
    for i in 1..10000 {
        let name = match ext {
            Some(e) => format!("{stem} ({i}).{e}"),
            None => format!("{stem} ({i})"),
        };
        let candidate = dest_dir.join(name);
        if !candidate.exists() {
            return candidate;
        }
    }
    dest_dir.join(format!("{stem} (copy)"))
}

fn copy_item_recursive(src: &Path, dest: &Path) -> Result<(), String> {
    if src.is_dir() {
        fs::create_dir_all(dest).map_err(|e| e.to_string())?;
        for entry in fs::read_dir(src).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            copy_item_recursive(&entry.path(), &dest.join(entry.file_name()))?;
        }
        Ok(())
    } else {
        fs::copy(src, dest).map_err(|e| e.to_string())?;
        Ok(())
    }
}

/// Copy externally dropped files/folders into a vault folder (used by the
/// file explorer's native drag-drop handling). Name collisions get a
/// " (1)" suffix; dropping a file that's already in the target folder is
/// a no-op. Returns the new vault-relative paths.
#[tauri::command]
pub fn copy_external_files(
    vault_path: String,
    sources: Vec<String>,
    dest_dir: String,
) -> Result<Vec<String>, String> {
    let root = PathBuf::from(&vault_path)
        .canonicalize()
        .map_err(|e| format!("Invalid vault path: {e}"))?;
    let clean_dest = dest_dir.trim_matches('/').replace('\\', "/");
    let dest_path = if clean_dest.is_empty() {
        root.clone()
    } else {
        resolve_scoped_path(&vault_path, &clean_dest)?
    };
    if !dest_path.is_dir() {
        return Err("Drop target is not a folder".to_string());
    }

    let mut copied = Vec::new();
    for source in &sources {
        let src = PathBuf::from(source);
        if !src.exists() {
            return Err(format!("Source does not exist: {source}"));
        }
        let file_name = src
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(|| format!("Invalid file name: {source}"))?
            .to_string();
        let natural = dest_path.join(&file_name);
        if natural.exists()
            && src.canonicalize().ok() == natural.canonicalize().ok()
        {
            if let Ok(rel) = natural.strip_prefix(&root) {
                copied.push(rel.to_string_lossy().replace('\\', "/"));
            }
            continue;
        }
        let dest = unique_dest_path(&dest_path, &file_name);
        copy_item_recursive(&src, &dest)?;
        if let Ok(rel) = dest.strip_prefix(&root) {
            copied.push(rel.to_string_lossy().replace('\\', "/"));
        }
    }
    Ok(copied)
}

/// Write one picked file (raw bytes from a WebView file input, e.g. on
/// mobile where there are no filesystem paths) into a vault folder.
/// Returns the new vault-relative path.
#[tauri::command]
pub fn import_file_bytes(
    vault_path: String,
    dest_dir: String,
    name: String,
    bytes: Vec<u8>,
) -> Result<String, String> {
    let root = PathBuf::from(&vault_path)
        .canonicalize()
        .map_err(|e| format!("Invalid vault path: {e}"))?;
    let clean_dest = dest_dir.trim_matches('/').replace('\\', "/");
    let dest_path = if clean_dest.is_empty() {
        root.clone()
    } else {
        resolve_scoped_path(&vault_path, &clean_dest)?
    };
    if !dest_path.is_dir() {
        return Err("Import target is not a folder".to_string());
    }
    let file_name = Path::new(&name)
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty() && *s != "." && *s != "..")
        .ok_or_else(|| format!("Invalid file name: {name}"))?
        .to_string();
    let dest = unique_dest_path(&dest_path, &file_name);
    std::fs::write(&dest, &bytes).map_err(|e| format!("Failed to write {file_name}: {e}"))?;
    dest.strip_prefix(&root)
        .map(|rel| rel.to_string_lossy().replace('\\', "/"))
        .map_err(|_| "Imported file ended up outside the vault".to_string())
}

#[tauri::command]
pub fn move_vault_entries(
    app: AppHandle,
    vault_path: String,
    sources: Vec<String>,
    dest_dir: String,
) -> Result<Vec<MovedEntry>, String> {
    let clean_dest = dest_dir.trim_matches('/').replace('\\', "/");
    if !clean_dest.is_empty() {
        let dest_path = resolve_scoped_path(&vault_path, &clean_dest)?;
        if !dest_path.is_dir() {
            return Err("Drop target is not a folder".to_string());
        }
    }

    let top_sources = dedupe_top_level_paths(&sources);
    let mut moved = Vec::new();

    for old_rel in top_sources {
        if !clean_dest.is_empty()
            && (clean_dest == old_rel || clean_dest.starts_with(&format!("{old_rel}/")))
        {
            return Err(format!("Cannot move '{old_rel}' into itself"));
        }

        let name = old_rel
            .rsplit('/')
            .next()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| format!("Invalid source path: {old_rel}"))?;
        let new_rel = if clean_dest.is_empty() {
            name.to_string()
        } else {
            format!("{clean_dest}/{name}")
        };

        if new_rel == old_rel {
            continue;
        }

        let src = resolve_scoped_path(&vault_path, &old_rel)?;
        let dst = resolve_scoped_path(&vault_path, &new_rel)?;
        if !src.exists() {
            continue;
        }
        if dst.exists() {
            return Err(format!("Destination already exists: {new_rel}"));
        }
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let is_dir = src.is_dir();
        fs::rename(src, dst).map_err(|e| e.to_string())?;
        crate::collab::notify_local_rename(&app, &vault_path, &old_rel, &new_rel, is_dir);
        moved.push(MovedEntry { old_rel, new_rel });
    }

    Ok(moved)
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
    pub show_properties: bool,
    pub confirm_delete: bool,
    pub attachments_folder: String,
    pub image_paste_location: String,
    pub custom_css: String,
    pub layout_presets: Vec<LayoutPreset>,
    pub allow_inline_js: bool,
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
            show_properties: true,
            confirm_delete: true,
            attachments_folder: "attachments".to_string(),
            image_paste_location: "same-folder".to_string(),
            custom_css: String::new(),
            layout_presets: Vec::new(),
            allow_inline_js: false,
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

#[tauri::command]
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

#[tauri::command]
pub fn write_vault_settings(vault_path: String, settings: VaultSettings) -> Result<(), String> {
    let path = vault_settings_path(&vault_path)?;
    let json = serde_json::to_string_pretty(&settings).map_err(|e| e.to_string())?;
    fs::write(path, json).map_err(|e| e.to_string())
}
