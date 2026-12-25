pub mod config;
pub mod seed;

pub use config::*;

use seed::ensure_default_fonts;
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use std::sync::Arc;

use crate::collab::host::CollabHost;
use crate::SyncHooks;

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
/// Host sink for watcher notifications. The Tauri shell emits into the
/// webview and forwards external changes to the sync engine; the daemon
/// broadcasts to WebSocket clients and does the same forwarding.
pub trait VaultEventSink: Send + Sync {
    fn emit(&self, event: &str, payload: serde_json::Value);
    fn on_external_change(&self, vault_path: &str, paths: &[String]);
}

pub fn watch_vault(
    watcher: &VaultWatcher,
    vault_path: &str,
    sink: Arc<dyn VaultEventSink>,
) -> Result<(), String> {
    let mut guard = watcher.inner.lock().map_err(|e| e.to_string())?;

    if guard.as_ref().map(|(path, _)| path.as_str()) == Some(vault_path) {
        return Ok(());
    }
    // Leak the replaced watcher instead of dropping it: notify's
    // inotify thread is not joined on drop and can still be delivering
    // events (locking its internal mutexes) after the watcher state is
    // freed — on Android that surfaces as FORTIFY "pthread_mutex_lock
    // called on a destroyed mutex" aborts. Watchers are only replaced
    // on vault switch, so the leak is bounded by switches.
    if let Some((_, old_watcher)) = guard.take() {
        std::mem::forget(old_watcher);
    }

    let watched_vp = vault_path.to_string();
    let mut notify_watcher = notify::recommended_watcher(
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
                sink.emit("vault-assets-changed", serde_json::json!(paths));
            }
            if !paths.is_empty() && paths.iter().all(|p| is_metadata_path(p)) {
                return;
            }
            sink.emit("vault-fs-changed", serde_json::json!(paths));
            let external_change = paths.iter().any(|p| {
                !is_metadata_path(p)
                    && !is_recently_written_locally(Path::new(p), std::time::Duration::from_secs(3))
            });
            if external_change {
                sink.on_external_change(&watched_vp, &paths);
            }
        },
    )
    .map_err(|e| e.to_string())?;

    notify_watcher
        .watch(Path::new(vault_path), RecursiveMode::Recursive)
        .map_err(|e| e.to_string())?;

    *guard = Some((vault_path.to_string(), notify_watcher));
    Ok(())
}

pub fn unwatch_vault(watcher: &VaultWatcher) {
    if let Ok(mut guard) = watcher.inner.lock() {
        // See watch_vault: leak rather than drop (notify thread race).
        if let Some((_, old_watcher)) = guard.take() {
            std::mem::forget(old_watcher);
        }
    }
}


pub fn resolve_scoped_path(vault_root: &str, rel_path: &str) -> Result<PathBuf, String> {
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

pub fn list_vault_tree(vault_path: String) -> Result<Vec<VaultEntry>, String> {
    let root = PathBuf::from(&vault_path)
        .canonicalize()
        .map_err(|e| format!("Invalid vault path: {e}"))?;
    let mut entries = Vec::new();
    collect_entries(&root, &root, &mut entries)?;
    Ok(entries)
}

pub fn read_vault_file(vault_path: String, rel_path: String) -> Result<String, String> {
    let target = resolve_scoped_path(&vault_path, &rel_path)?;
    fs::read_to_string(target).map_err(|e| e.to_string())
}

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

pub fn list_vault_themes(vault_path: String) -> Result<Vec<VaultCssEntry>, String> {
    list_vault_css_dir(&vault_path, "themes")
}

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

pub fn create_vault_entry(
    hooks: Option<&SyncHooks>,
    vault_path: String,
    rel_path: String,
    is_dir: bool,
) -> Result<(), String> {
    let target = resolve_scoped_path(&vault_path, &rel_path)?;
    if target.exists() {
        return Err("Entry already exists".to_string());
    }
    if is_dir {
        fs::create_dir_all(&target).map_err(|e| e.to_string())?;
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
        mark_recent_local_write(&target);
        fs::write(&target, initial).map_err(|e| e.to_string())?;
    }
    if let Some(hooks) = hooks {
        crate::collab::notify_local_create(&hooks.engine, &hooks.host, &vault_path, &rel_path, is_dir);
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

pub async fn delete_vault_entry(
    hooks: Option<&SyncHooks>,
    vault_path: String,
    rel_path: String,
) -> Result<(), String> {
    let target = resolve_scoped_path(&vault_path, &rel_path)?;
    if !target.exists() {
        return Ok(());
    }
    let is_dir = target.is_dir();
    if is_dir {
        fs::remove_dir_all(&target).map_err(|e| e.to_string())?;
    } else {
        if rel_path.to_lowercase().ends_with(".rdb") {
            if let Some(pool) = hooks.and_then(|h| h.host.database_pool()) {
                pool.evict(&target.to_string_lossy().replace('\\', "/"));
            }
        }
        fs::remove_file(&target).map_err(|e| e.to_string())?;
    }
    if let Some(hooks) = hooks {
        crate::collab::notify_local_deletes(&hooks.engine, &hooks.host, &vault_path, &[(rel_path, is_dir)]).await;
    }
    Ok(())
}

pub async fn delete_vault_entries(
    hooks: Option<&SyncHooks>,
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
            fs::remove_dir_all(&target).map_err(|e| e.to_string())?;
        } else {
            if rel.to_lowercase().ends_with(".rdb") {
                if let Some(pool) = hooks.and_then(|h| h.host.database_pool()) {
                    pool.evict(&target.to_string_lossy().replace('\\', "/"));
                }
            }
            fs::remove_file(&target).map_err(|e| e.to_string())?;
        }
        deleted.push((rel, is_dir));
    }
    if !deleted.is_empty() {
        if let Some(hooks) = hooks {
            crate::collab::notify_local_deletes(&hooks.engine, &hooks.host, &vault_path, &deleted).await;
        }
    }
    Ok(())
}

pub fn rename_vault_entry(
    hooks: Option<&SyncHooks>,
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
    if let Some(hooks) = hooks {
        crate::collab::notify_local_rename(&hooks.engine, &hooks.host, &vault_path, &old_rel, &new_rel, is_dir);
    }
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

pub fn move_vault_entries(
    hooks: Option<&SyncHooks>,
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
        if let Some(hooks) = hooks {
        crate::collab::notify_local_rename(&hooks.engine, &hooks.host, &vault_path, &old_rel, &new_rel, is_dir);
    }
        moved.push(MovedEntry { old_rel, new_rel });
    }

    Ok(moved)
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_scoped_path_rejects_traversal() {
        let dir = std::env::temp_dir().join(format!("rn-vault-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let root = dir.to_string_lossy().to_string();
        assert!(resolve_scoped_path(&root, "../escape.md").is_err());
        assert!(resolve_scoped_path(&root, "/abs/path.md").is_err());
        assert!(resolve_scoped_path(&root, "notes/sub.md").is_ok());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn dedupe_top_level_paths_drops_nested_children() {
        let out = dedupe_top_level_paths(&[
            "a/b/c.md".to_string(),
            "a".to_string(),
            "a/".to_string(),
            "other.md".to_string(),
        ]);
        assert_eq!(out, vec!["a".to_string(), "other.md".to_string()]);
    }
}
