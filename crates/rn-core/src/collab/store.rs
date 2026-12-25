use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use super::paths::{clean_rel, effective_vault_scope_path, local_root_for_share, share_base_dir};
use super::types::*;


pub fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn next_op_id(prefix: &str) -> String {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let seq = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("{prefix}-{}-{seq}", now_unix_secs())
}

pub fn is_text_rel_path(rel_path: &str) -> bool {
    if rel_path == ".riddlenote/settings.json" || rel_path == ".riddlenote/pinned-tags.json" {
        return true;
    }
    let ext = Path::new(rel_path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase();
    matches!(ext.as_str(), "md" | "markdown" | "typ" | "json" | "excalidraw")
}

pub fn is_excluded_plugin_local_or_cache(rel: &str) -> bool {
    let lower = rel.to_lowercase();
    if lower.ends_with(".local.db")
        || lower.ends_with(".local.db-wal")
        || lower.ends_with(".local.db-shm")
    {
        return true;
    }
    if let Some(rest) = lower.strip_prefix(".riddlenote/plugins/") {
        if let Some((_, sub)) = rest.split_once('/') {
            if sub == "local"
                || sub.starts_with("local/")
                || sub == "cache"
                || sub.starts_with("cache/")
            {
                return true;
            }
        }
    }
    false
}

pub fn is_allowed_riddlenote_rel(rel: &str) -> bool {
    if is_excluded_plugin_local_or_cache(rel) {
        return false;
    }
    rel == ".riddlenote/settings.json"
        || rel == ".riddlenote/pinned-tags.json"
        || rel.starts_with(".riddlenote/plugins/")
        || rel.starts_with(".riddlenote/themes/")
        || rel.starts_with(".riddlenote/snippets/")
        || rel.starts_with(".riddlenote/scripts/")
        || rel.starts_with(".riddlenote/databases/")
}

pub fn conflict_duplicate_rel_path(rel_path: &str, base: &Path) -> String {
    let p = Path::new(rel_path);
    let parent = p.parent().unwrap_or(Path::new(""));
    let file_name = p.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    for i in 1..=999 {
        let candidate = parent.join(format!("conflict-{i}.{file_name}"));
        if !base.join(&candidate).exists() {
            return candidate.to_string_lossy().replace('\\', "/");
        }
    }
    parent
        .join(format!("conflict-1.{file_name}"))
        .to_string_lossy()
        .replace('\\', "/")
}

pub fn deterministic_topic_hex(seed: &str) -> String {
    let hash = blake3::hash(seed.as_bytes());
    hex::encode(hash.as_bytes())
}

pub fn pairing_code(share_id: &str, owner: &str, requester: &str) -> String {
    let hash = blake3::hash(format!("{share_id}|{owner}|{requester}").as_bytes());
    hash.as_bytes()
        .iter()
        .take(6)
        .map(|b| PAIRING_ALPHABET[(*b as usize) % PAIRING_ALPHABET.len()] as char)
        .collect()
}

pub fn is_authorized_for_path(
    share: &ShareEntry,
    node_id: &str,
    rel_path: &str,
    require_write: bool,
) -> bool {
    if node_id.is_empty() {
        return false;
    }
    if node_id == share.owner_node_id {
        return true;
    }
    let Some(peer) = share.peers.iter().find(|p| p.node_id == node_id) else {
        return false;
    };
    if require_write && peer.role == "viewer" {
        return false;
    }
    if peer.allowed_paths.is_empty() {
        return true;
    }
    let clean = clean_rel(rel_path);
    peer.allowed_paths.iter().any(|rule| {
        let r = clean_rel(rule);
        !r.is_empty() && (clean == r || clean.starts_with(&format!("{r}/")))
    })
}

pub fn excluded_nested_prefixes(
    vault_path: &str,
    share: &ShareEntry,
    local_node_id: &str,
) -> Vec<String> {
    let Ok(state) = load_collab_file(vault_path) else {
        return Vec::new();
    };
    let my_root = local_root_for_share(share, local_node_id);
    let mut excluded = Vec::new();
    for other in &state.shares {
        if other.id == share.id {
            continue;
        }
        let other_scope_path = effective_vault_scope_path(other, local_node_id);
        if other_scope_path.is_empty() || other_scope_path == my_root {
            continue;
        }
        let rel = if my_root.is_empty() {
            other_scope_path
        } else if let Some(rest) = other_scope_path.strip_prefix(&format!("{my_root}/")) {
            clean_rel(rest)
        } else {
            continue;
        };
        if !rel.is_empty() && !excluded.contains(&rel) {
            excluded.push(rel);
        }
    }
    excluded
}

pub(crate) fn is_excluded_nested(rel: &str, excluded: &[String]) -> bool {
    let clean = clean_rel(rel);
    excluded
        .iter()
        .any(|ex| clean == *ex || clean.starts_with(&format!("{ex}/")))
}

pub fn extract_linked_paths(markdown: &str) -> Vec<String> {
    let mut results = Vec::new();
    let mut rest = markdown;
    while let Some(start) = rest.find("[[") {
        let after = &rest[start + 2..];
        if let Some(end) = after.find("]]") {
            let inner = &after[..end];
            let path = inner.split('|').next().unwrap_or("").trim();
            if !path.is_empty() && !path.starts_with('#') {
                results.push(path.trim_start_matches('/').to_string());
            }
            rest = &after[end + 2..];
        } else {
            break;
        }
    }
    results
}

pub fn collect_share_dirs(
    vault_path: &str,
    share: &ShareEntry,
    local_node_id: &str,
) -> Result<Vec<String>, String> {
    if share.scope == ShareScope::File {
        return Ok(Vec::new());
    }
    let base = share_base_dir(vault_path, share, local_node_id)?;
    let mut out = Vec::new();
    fn walk_dirs(dir: &Path, base: &Path, out: &mut Vec<String>) -> Result<(), String> {
        let entries = fs::read_dir(dir).map_err(|e| e.to_string())?;
        for entry in entries {
            let entry = entry.map_err(|e| e.to_string())?;
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            if path.is_dir() {
                if let Ok(rel) = path.strip_prefix(base) {
                    out.push(rel.to_string_lossy().replace('\\', "/"));
                }
                walk_dirs(&path, base, out)?;
            }
        }
        Ok(())
    }
    if base.exists() {
        walk_dirs(&base, &base, &mut out)?;
    }
    let excluded = excluded_nested_prefixes(vault_path, share, local_node_id);
    if !excluded.is_empty() {
        out.retain(|rel| !is_excluded_nested(rel, &excluded));
    }
    Ok(out)
}

pub fn collect_share_files(
    vault_path: &str,
    share: &ShareEntry,
    local_node_id: &str,
    peer_allowed: Option<&[String]>,
) -> Result<Vec<String>, String> {
    let base = share_base_dir(vault_path, share, local_node_id)?;
    let local_root = local_root_for_share(share, local_node_id);

    let mut out = Vec::new();
    fn walk(dir: &Path, base: &Path, out: &mut Vec<String>) -> Result<(), String> {
        let entries = fs::read_dir(dir).map_err(|e| e.to_string())?;
        for entry in entries {
            let entry = entry.map_err(|e| e.to_string())?;
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            if path.is_dir() {
                walk(&path, base, out)?;
            } else if path.is_file() {
                if let Ok(rel) = path.strip_prefix(base) {
                    out.push(rel.to_string_lossy().replace('\\', "/"));
                }
            }
        }
        Ok(())
    }

    match share.scope {
        ShareScope::Vault => {
            if base.exists() {
                walk(&base, &base, &mut out)?;
                let rn_dir = base.join(".riddlenote");
                let settings_file = rn_dir.join("settings.json");
                if settings_file.is_file() {
                    out.push(".riddlenote/settings.json".to_string());
                }
                for sub in ["plugins", "themes", "snippets", "scripts", "databases"] {
                    let sub_dir = rn_dir.join(sub);
                    if sub_dir.is_dir() {
                        walk(&sub_dir, &base, &mut out)?;
                    }
                }
            }
        }
        ShareScope::Folder => {
            if base.exists() && base.is_dir() {
                walk(&base, &base, &mut out)?;
            }
        }
        ShareScope::File => {
            let target = clean_rel(&share.target_path);
            if !target.is_empty() && base.join(&target).is_file() {
                out.push(target.clone());
                if share.share_media {
                    if let Ok(text) = fs::read_to_string(base.join(&target)) {
                        for cap in extract_linked_paths(&text) {
                            let candidate = base.join(&cap);
                            if candidate.is_file() {
                                out.push(clean_rel(&cap));
                            } else {
                                let parent = Path::new(&target).parent().unwrap_or(Path::new(""));
                                let rel_cand = parent.join(&cap);
                                if base.join(&rel_cand).is_file() {
                                    out.push(clean_rel(&rel_cand.to_string_lossy()));
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    if let Some(allowed) = peer_allowed {
        if !allowed.is_empty() {
            let allowed_rel: Vec<String> = allowed
                .iter()
                .map(|rule| {
                    let rule = clean_rel(rule);
                    if !local_root.is_empty() && rule.starts_with(&format!("{local_root}/")) {
                        rule[local_root.len() + 1..].to_string()
                    } else {
                        rule
                    }
                })
                .collect();
            out.retain(|p| {
                allowed_rel.iter().any(|rule| {
                    let clean = clean_rel(rule);
                    p == &clean || p.starts_with(&format!("{clean}/"))
                })
            });
        }
    }

    let excluded = excluded_nested_prefixes(vault_path, share, local_node_id);
    if !excluded.is_empty() {
        out.retain(|p| {
            !excluded
                .iter()
                .any(|ex| p == ex || p.starts_with(&format!("{ex}/")))
        });
    }

    out.retain(|p| !is_excluded_plugin_local_or_cache(p));
    out.sort();
    out.dedup();
    Ok(out)
}

pub fn count_share_files_and_folders(
    vault_path: &str,
    share: &ShareEntry,
    local_node_id: &str,
) -> (usize, usize) {
    let Ok(base) = share_base_dir(vault_path, share, local_node_id) else {
        return (0, 0);
    };
    fn walk_counts(dir: &Path, files: &mut usize, folders: &mut usize) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            if path.is_dir() {
                *folders += 1;
                walk_counts(&path, files, folders);
            } else if path.is_file() {
                *files += 1;
            }
        }
    }
    let mut files = 0usize;
    let mut folders = 0usize;
    match share.scope {
        ShareScope::Vault => {
            if base.exists() {
                walk_counts(&base, &mut files, &mut folders);
                for sub in ["plugins", "themes", "snippets", "scripts", "databases"] {
                    let sub_dir = base.join(".riddlenote").join(sub);
                    if sub_dir.is_dir() {
                        folders += 1;
                        walk_counts(&sub_dir, &mut files, &mut folders);
                    }
                }
            }
        }
        ShareScope::Folder => {
            if base.is_dir() {
                walk_counts(&base, &mut files, &mut folders);
            }
        }
        ShareScope::File => {
            let target = clean_rel(&share.target_path);
            if !target.is_empty() && base.join(&target).is_file() {
                files = 1;
            }
        }
    }
    (files, folders)
}

pub fn collab_file_path(vault_path: &str) -> Result<PathBuf, String> {
    let root = PathBuf::from(vault_path)
        .canonicalize()
        .map_err(|e| format!("Invalid vault path \"{vault_path}\": {e}"))?;
    let meta = root.join(".riddlenote");
    fs::create_dir_all(&meta).map_err(|e| e.to_string())?;
    Ok(meta.join("collab.json"))
}

pub fn load_collab_file(vault_path: &str) -> Result<CollabFileState, String> {
    let path = collab_file_path(vault_path)?;
    if !path.exists() {
        return Ok(CollabFileState::default());
    }
    let raw = fs::read_to_string(&path).map_err(|e| e.to_string())?;
    serde_json::from_str(&raw).map_err(|e| e.to_string())
}

fn collab_file_mutex(path: &std::path::Path) -> std::sync::Arc<std::sync::Mutex<()>> {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex, OnceLock};
    static LOCKS: OnceLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();
    let map = LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = map.lock().unwrap_or_else(|e| e.into_inner());
    guard
        .entry(path.to_path_buf())
        .or_insert_with(|| Arc::new(Mutex::new(())))
        .clone()
}

fn write_collab_file_atomic(path: &std::path::Path, state: &CollabFileState) -> Result<(), String> {
    use std::io::Write as _;
    use std::sync::atomic::{AtomicU64, Ordering};
    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);
    let json = serde_json::to_string_pretty(state).map_err(|e| e.to_string())?;
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("json.{}.{}.tmp", std::process::id(), seq));
    {
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&tmp)
            .map_err(|e| e.to_string())?;
        f.write_all(json.as_bytes()).map_err(|e| e.to_string())?;
        f.sync_all().map_err(|e| e.to_string())?;
    }
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        e.to_string()
    })
}

pub fn save_collab_file(vault_path: &str, state: &CollabFileState) -> Result<(), String> {
    let path = collab_file_path(vault_path)?;
    let lock = collab_file_mutex(&path);
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    write_collab_file_atomic(&path, state)
}

pub fn docs_sync_state_path(vault_path: &str) -> Result<PathBuf, String> {
    let root = PathBuf::from(vault_path)
        .canonicalize()
        .map_err(|e| format!("Invalid vault path \"{vault_path}\": {e}"))?;
    let meta = root.join(".riddlenote");
    fs::create_dir_all(&meta).map_err(|e| e.to_string())?;
    Ok(meta.join("collab-docs-state.json"))
}

pub fn load_docs_sync_state(vault_path: &str) -> DocsSyncLocalState {
    let Ok(path) = docs_sync_state_path(vault_path) else {
        return DocsSyncLocalState::default();
    };
    if !path.exists() {
        return DocsSyncLocalState::default();
    }
    let raw = match fs::read_to_string(&path) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("[collab] failed to read collab-docs-state.json: {e}");
            return DocsSyncLocalState::default();
        }
    };
    match serde_json::from_str(&raw) {
        Ok(state) => state,
        Err(e) => {
            eprintln!("[collab] failed to parse collab-docs-state.json: {e}");
            DocsSyncLocalState::default()
        }
    }
}

pub fn append_sync_log(vault_path: &str, line: &str) {
    let Ok(root) = PathBuf::from(vault_path).canonicalize() else {
        return;
    };
    let meta = root.join(".riddlenote");
    if fs::create_dir_all(&meta).is_err() {
        return;
    }
    let path = meta.join("collab-sync.log");
    const MAX_LOG_BYTES: u64 = 512 * 1024;
    if let Ok(m) = fs::metadata(&path) {
        if m.len() > MAX_LOG_BYTES {
            if let Ok(existing) = fs::read_to_string(&path) {
                let keep_from = existing.len() / 2;
                let tail = existing[keep_from..]
                    .find('\n')
                    .map(|idx| &existing[keep_from + idx + 1..])
                    .unwrap_or(&existing[keep_from..]);
                let _ = fs::write(&path, tail);
            }
        }
    }
    let ts = now_unix_ms();
    let entry = format!("[{ts}] {line}\n");
    use std::io::Write;
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = f.write_all(entry.as_bytes());
    }
}

pub fn save_docs_sync_state(vault_path: &str, state: &DocsSyncLocalState) {
    if let Ok(path) = docs_sync_state_path(vault_path) {
        if let Ok(json) = serde_json::to_string_pretty(state) {
            let tmp = path.with_extension("json.tmp");
            if fs::write(&tmp, &json).is_ok() {
                if fs::rename(&tmp, &path).is_err() {
                    let _ = fs::remove_file(&tmp);
                    let _ = fs::write(&path, &json);
                }
            }
        }
    }
}

/// Load `collab.json`, apply `f`, and persist only when `f` returns `Ok(true)`.
pub fn mutate_collab_state<F>(vault_path: &str, f: F) -> Result<CollabFileState, String>
where
    F: FnOnce(&mut CollabFileState) -> Result<bool, String>,
{
    let path = collab_file_path(vault_path)?;
    let lock = collab_file_mutex(&path);
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    let mut state = if !path.exists() {
        CollabFileState::default()
    } else {
        let raw = fs::read_to_string(&path).map_err(|e| e.to_string())?;
        serde_json::from_str(&raw).map_err(|e| e.to_string())?
    };
    if f(&mut state)? {
        write_collab_file_atomic(&path, &state)?;
    }
    Ok(state)
}

pub fn share_peer_set(share: &ShareEntry, local_node_id: &str) -> Vec<String> {
    let mut ids = Vec::new();
    if share.owner_node_id != local_node_id && !share.owner_node_id.is_empty() {
        ids.push(share.owner_node_id.clone());
    }
    for p in &share.peers {
        if p.node_id != local_node_id && !p.node_id.is_empty() && !ids.contains(&p.node_id) {
            ids.push(p.node_id.clone());
        }
    }
    ids
}

pub fn merge_json_settings(local: &str, remote: &str) -> Option<String> {
    let mut local_map = serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(local).ok()?;
    let remote_map = serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(remote).ok()?;
    for (k, r_val) in remote_map {
        local_map.insert(k, r_val);
    }
    serde_json::to_string_pretty(&serde_json::Value::Object(local_map)).ok()
}

pub fn merge_pinned_tags_json(local: &str, remote: &str) -> Option<String> {
    let local_val = serde_json::from_str::<serde_json::Value>(local).ok()?;
    let remote_val = serde_json::from_str::<serde_json::Value>(remote).ok()?;
    let mut merged = serde_json::Map::new();
    for src in [local_val, remote_val] {
        if let Some(tags) = src.get("tags").and_then(|v| v.as_object()) {
            for (tag, entry) in tags {
                let ts = entry.get("updatedAt").and_then(|v| v.as_u64()).unwrap_or(0);
                let replace = match merged.get(tag) {
                    None => true,
                    Some(prev) => ts >= prev.get("updatedAt").and_then(|v| v.as_u64()).unwrap_or(0),
                };
                if replace {
                    merged.insert(tag.clone(), entry.clone());
                }
            }
        }
    }
    serde_json::to_string_pretty(&serde_json::json!({ "tags": merged })).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mutate_collab_state_persists_only_when_dirty() {
        let dir = std::env::temp_dir().join(format!("rn-store-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let vp = dir.to_string_lossy().to_string();

        let s = mutate_collab_state(&vp, |st| {
            st.removed_trusted_devices.push("peer-a".to_string());
            Ok(true)
        })
        .unwrap();
        assert_eq!(s.removed_trusted_devices, vec!["peer-a".to_string()]);
        assert_eq!(load_collab_file(&vp).unwrap().removed_trusted_devices, vec!["peer-a".to_string()]);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn merge_json_settings_overwrites_remote_keys_preserving_local() {
        let local = r#"{"theme":"dark","fontSize":15}"#;
        let remote = r#"{"fontSize":18,"tabSize":4}"#;
        let merged = merge_json_settings(local, remote).unwrap();
        let val: serde_json::Value = serde_json::from_str(&merged).unwrap();
        assert_eq!(val["theme"], "dark");
        assert_eq!(val["fontSize"], 18);
        assert_eq!(val["tabSize"], 4);
    }

    #[test]
    fn excludes_plugin_local_db_and_cache_from_sync() {
        assert!(is_excluded_plugin_local_or_cache(".riddlenote/plugins/excalidraw/local/data.local.db"));
        assert!(is_excluded_plugin_local_or_cache(".riddlenote/plugins/excalidraw/local/data.local.db-wal"));
        assert!(is_excluded_plugin_local_or_cache(".riddlenote/plugins/excalidraw/cache/abc.svg"));
        assert!(!is_allowed_riddlenote_rel(".riddlenote/plugins/excalidraw/local/data.local.db"));
        assert!(!is_allowed_riddlenote_rel(".riddlenote/plugins/excalidraw/cache/abc.svg"));
        assert!(is_allowed_riddlenote_rel(".riddlenote/plugins/excalidraw/settings.json"));
    }

    #[test]
    fn extract_linked_paths_parses_wikilinks() {
        let md = "See [[Note A#Heading|Alias]] and ![[img/pic.png|200]] and [[#Local]].";
        let links = extract_linked_paths(md);
        assert_eq!(links, vec!["Note A#Heading".to_string(), "img/pic.png".to_string()]);
    }
}


#[cfg(test)]
mod collab_store_safety_tests {
    use super::*;
    use crate::collab::types::TrustedDevice;

    #[test]
    fn collab_json_concurrent_mutations_never_corrupt() {
        let dir = std::env::temp_dir().join(format!(
            "rn_collab_atomic_{}_{}",
            std::process::id(),
            now_unix_ms()
        ));
        fs::create_dir_all(&dir).expect("mkdir");
        let vault_str = dir.to_string_lossy().to_string();

        let mut handles = Vec::new();
        for i in 0..16u64 {
            let v = vault_str.clone();
            handles.push(std::thread::spawn(move || {
                mutate_collab_state(&v, |st| {
                    st.trusted_devices.push(TrustedDevice {
                        node_id: format!("node-{i}"),
                        name: format!("Device {i}"),
                        avatar_id: "orbit-01".to_string(),
                        trusted_at: i,
                    });
                    Ok(true)
                })
                .expect("mutate");
            }));
        }
        for h in handles {
            h.join().expect("join");
        }
        let final_state = load_collab_file(&vault_str).expect("load");
        assert_eq!(final_state.trusted_devices.len(), 16);
        let _ = fs::remove_dir_all(&dir);
    }
}
