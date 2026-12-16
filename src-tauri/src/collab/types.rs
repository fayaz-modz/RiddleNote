use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tauri::AppHandle;

pub const SYNC_ALPN: &[u8] = b"riddlenote/sync/1";
const PAIRING_ALPHABET: &[u8] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ShareScope {
    Vault,
    Folder,
    File,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SharePeerPermission {
    pub node_id: String,
    pub name: String,
    pub role: String,
    #[serde(default)]
    pub allowed_paths: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShareEntry {
    pub id: String,
    pub name: String,
    pub scope: ShareScope,
    #[serde(default)]
    pub target_path: String,
    pub topic_id: String,
    pub owner_node_id: String,
    #[serde(default)]
    pub owner_name: String,
    #[serde(default)]
    pub share_media: bool,
    #[serde(default)]
    pub peers: Vec<SharePeerPermission>,
    /// Local folder this share is mounted into on the receiving device.
    #[serde(default)]
    pub local_root: String,
    pub created_at: u64,
    #[serde(default)]
    pub namespace_id: String,
    #[serde(default)]
    pub doc_ticket: String,
    #[serde(default)]
    pub owner_author_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairingRequest {
    pub id: String,
    pub share_id: String,
    pub share_name: String,
    pub requester_node_id: String,
    pub requester_name: String,
    pub pairing_code: String,
    #[serde(default)]
    pub status: String,
    pub created_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutgoingJoin {
    pub share_id: String,
    pub share_name: String,
    pub scope: ShareScope,
    pub target_path: String,
    pub topic_id: String,
    pub owner_node_id: String,
    pub owner_name: String,
    pub pairing_code: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub local_path: String,
    #[serde(default)]
    pub last_error: String,
    pub created_at: u64,
    #[serde(default)]
    pub namespace_id: String,
    #[serde(default)]
    pub doc_ticket: String,
    #[serde(default)]
    pub owner_author_id: String,
    #[serde(default)]
    pub peers: Vec<SharePeerPermission>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrustedDevice {
    pub node_id: String,
    pub name: String,
    #[serde(default)]
    pub avatar_id: String,
    pub trusted_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectShareOffer {
    pub id: String,
    pub share_id: String,
    pub share_name: String,
    pub scope: ShareScope,
    pub target_path: String,
    pub topic_id: String,
    pub owner_node_id: String,
    pub owner_name: String,
    #[serde(default)]
    pub owner_avatar_id: String,
    pub share_media: bool,
    #[serde(default)]
    pub status: String,
    pub created_at: u64,
    #[serde(default)]
    pub namespace_id: String,
    #[serde(default)]
    pub doc_ticket: String,
    #[serde(default)]
    pub owner_author_id: String,
    #[serde(default)]
    pub peers: Vec<SharePeerPermission>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PeerStatus {
    pub node_id: String,
    pub name: String,
    #[serde(default)]
    pub avatar_id: String,
    pub online: bool,
    pub last_seen: u64,
    #[serde(default)]
    pub open_files: HashMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IncomingDeleteNotice {
    pub id: String,
    pub share_id: String,
    pub share_name: String,
    pub rel_path: String,
    pub is_dir: bool,
    pub sender_node_id: String,
    pub sender_name: String,
    #[serde(default)]
    pub sender_avatar_id: String,
    #[serde(default)]
    pub status: String,
    pub created_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct CollabFileState {
    #[serde(default)]
    pub shares: Vec<ShareEntry>,
    #[serde(default)]
    pub pending_requests: Vec<PairingRequest>,
    #[serde(default)]
    pub outgoing_joins: Vec<OutgoingJoin>,
    #[serde(default)]
    pub trusted_devices: Vec<TrustedDevice>,
    /// Node IDs explicitly untrusted by the user. Automatic paths
    /// (author-claim resolution, share offers, pings) must not resurrect
    /// these; only explicit re-approval/re-add clears the tombstone.
    #[serde(default)]
    pub removed_trusted_devices: Vec<String>,
    #[serde(default)]
    pub incoming_offers: Vec<DirectShareOffer>,
    #[serde(default)]
    pub incoming_deletes: Vec<IncomingDeleteNotice>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SyncStatusPayload {
    pub state: String,
    pub bytes_per_sec: u64,
    pub completed_files: usize,
    pub total_files: usize,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CollabStateResponse {
    pub local_node_id: String,
    pub shares: Vec<ShareEntry>,
    pub pending_requests: Vec<PairingRequest>,
    pub outgoing_joins: Vec<OutgoingJoin>,
    pub trusted_devices: Vec<TrustedDevice>,
    pub incoming_offers: Vec<DirectShareOffer>,
    pub incoming_deletes: Vec<IncomingDeleteNotice>,
    pub peer_statuses: Vec<PeerStatus>,
    #[serde(default)]
    pub sync_status: SyncStatusPayload,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CollabDocInit {
    pub state_vector_b64: String,
    pub update_b64: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CollabSyncResult {
    pub updated_files: Vec<String>,
    pub merged_files: Vec<String>,
    pub pushed_files: Vec<String>,
    pub conflict_files: Vec<String>,
    pub peers_contacted: usize,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum GossipMessage {
    DocUpdate {
        share_id: String,
        rel_path: String,
        sender_id: String,
        update_b64: String,
    },
    Awareness {
        share_id: String,
        rel_path: String,
        sender_id: String,
        update_b64: String,
    },
    Presence {
        share_id: String,
        rel_path: String,
        sender_id: String,
        sender_name: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct InvitePayload {
    pub id: String,
    pub name: String,
    pub scope: ShareScope,
    pub target_path: String,
    pub topic_id: String,
    pub owner_node_id: String,
    #[serde(default)]
    pub owner_name: String,
    pub share_media: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ShareTicketSync {
    pub namespace_id: String,
    pub doc_ticket: String,
    pub owner_author_id: String,
    #[serde(default)]
    pub owner_name: String,
    #[serde(default)]
    pub peers: Vec<SharePeerPermission>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub(crate) enum SyncWireRequest {
    CollabDocSync {
        share_id: String,
        rel_path: String,
        state_vector_b64: String,
    },
    LiveMsg {
        msg: GossipMessage,
    },
    JoinRequest {
        share_id: String,
        requester_node_id: String,
        requester_name: String,
    },
    JoinStatus {
        share_id: String,
        requester_node_id: String,
    },
    JoinNotify {
        share_id: String,
        share_name: String,
        scope: ShareScope,
        target_path: String,
        topic_id: String,
        owner_node_id: String,
        owner_name: String,
        #[serde(default)]
        namespace_id: String,
        #[serde(default)]
        doc_ticket: String,
        #[serde(default)]
        owner_author_id: String,
        #[serde(default)]
        peers: Vec<SharePeerPermission>,
    },
    ShareOffer {
        offer: DirectShareOffer,
    },
    ShareRevoked {
        share_id: String,
        owner_node_id: String,
    },
    Ping {
        requester_node_id: String,
        requester_name: String,
        #[serde(default)]
        requester_avatar_id: String,
        scoped_open_files: HashMap<String, String>,
        #[serde(default)]
        share_tickets: HashMap<String, ShareTicketSync>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub(crate) enum SyncWireResponse {
    CollabDocState {
        has_doc: bool,
        update_b64: String,
        state_vector_b64: String,
    },
    LiveAck,
    JoinPending {
        pairing_code: String,
    },
    JoinAccepted {
        share_id: String,
        share_name: String,
        scope: ShareScope,
        target_path: String,
        topic_id: String,
        owner_node_id: String,
        owner_name: String,
        #[serde(default)]
        namespace_id: String,
        #[serde(default)]
        doc_ticket: String,
        #[serde(default)]
        owner_author_id: String,
        #[serde(default)]
        peers: Vec<SharePeerPermission>,
    },
    JoinRejected,
    Pong {
        node_name: String,
        #[serde(default)]
        node_avatar_id: String,
        scoped_open_files: HashMap<String, String>,
        #[serde(default)]
        share_tickets: HashMap<String, ShareTicketSync>,
    },
    Error {
        message: String,
    },
}

/// Authoritative share membership manifest published into `iroh-docs` by the owner.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DocMembersManifest {
    pub owner_node_id: String,
    pub owner_author_id: String,
    #[serde(default)]
    pub owner_name: String,
    pub share_media: bool,
    #[serde(default)]
    pub peers: Vec<SharePeerPermission>,
    pub updated_at: u64,
}

/// Cryptographically signed binding between an EndpointId (`node_id`) and an `iroh-docs` `AuthorId`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SignedAuthorClaim {
    pub node_id: String,
    pub author_id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub avatar_id: String,
    pub sig_b64: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DocDeleteOp {
    pub id: String,
    pub rel_path: String,
    pub is_dir: bool,
    pub sender_node_id: String,
    pub sender_name: String,
    #[serde(default)]
    pub sender_avatar_id: String,
    pub created_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DocRenameOp {
    pub id: String,
    pub old_path: String,
    pub new_path: String,
    pub is_dir: bool,
    pub sender_node_id: String,
    pub created_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DocsSyncLocalState {
    #[serde(default)]
    pub seen_delete_ids: Vec<String>,
    #[serde(default)]
    pub seen_rename_ids: Vec<String>,
    /// Keyed by `"{share_id}|{author_id}|{rel_path}"` -> applied blob hash hex
    #[serde(default)]
    pub applied_crdt_hashes: HashMap<String, String>,
    /// Keyed by `"{share_id}|{rel_path}"` -> applied local blob hash hex
    #[serde(default)]
    pub applied_blob_hashes: HashMap<String, String>,
    /// Keyed by `"{share_id}|{rel_path}"` -> last published `yrs` state blake3 hex
    #[serde(default)]
    pub published_crdt_hashes: HashMap<String, String>,
    /// Keyed by `"{share_id}|{rel_path}"` -> last published asset blake3 hex
    #[serde(default)]
    pub published_blob_hashes: HashMap<String, String>,
}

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

pub fn clean_rel(path: &str) -> String {
    path.trim_matches('/').replace('\\', "/")
}

pub fn is_text_rel_path(rel_path: &str) -> bool {
    if rel_path == ".riddlenote/settings.json" {
        return true;
    }
    let ext = Path::new(rel_path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase();
    matches!(ext.as_str(), "md" | "markdown")
}

pub fn is_allowed_riddlenote_rel(rel: &str) -> bool {
    rel == ".riddlenote/settings.json"
        || rel.starts_with(".riddlenote/plugins/")
        || rel.starts_with(".riddlenote/themes/")
        || rel.starts_with(".riddlenote/snippets/")
        || rel.starts_with(".riddlenote/scripts/")
}

pub fn conflict_duplicate_rel_path(rel_path: &str, base: &Path) -> String {
    let p = Path::new(rel_path);
    let parent = p.parent().unwrap_or(Path::new(""));
    let file_name = p.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let candidate = parent.join(format!(".conflict.{file_name}"));
    let cand_str = candidate.to_string_lossy().replace('\\', "/");
    if !base.join(&candidate).exists() {
        return cand_str;
    }
    let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("file");
    let ext = p
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| format!(".{e}"))
        .unwrap_or_default();
    for i in 2..=999 {
        let numbered = parent.join(format!(".conflict.{stem}.{i}{ext}"));
        if !base.join(&numbered).exists() {
            return numbered.to_string_lossy().replace('\\', "/");
        }
    }
    cand_str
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

pub fn local_root_for_share(share: &ShareEntry, local_node_id: &str) -> String {
    if share.owner_node_id == local_node_id {
        match share.scope {
            ShareScope::Folder => clean_rel(&share.target_path),
            ShareScope::Vault | ShareScope::File => String::new(),
        }
    } else {
        clean_rel(&share.local_root)
    }
}

pub fn effective_vault_scope_path(share: &ShareEntry, local_node_id: &str) -> String {
    let root = local_root_for_share(share, local_node_id);
    if share.scope == ShareScope::File {
        let target = clean_rel(&share.target_path);
        if root.is_empty() {
            target
        } else if target.is_empty() {
            root
        } else {
            format!("{root}/{target}")
        }
    } else {
        root
    }
}

pub fn share_base_dir(vault_path: &str, share: &ShareEntry, local_node_id: &str) -> Result<PathBuf, String> {
    let root = PathBuf::from(vault_path)
        .canonicalize()
        .map_err(|e| format!("Invalid vault path \"{vault_path}\": {e}"))?;
    let local_root = local_root_for_share(share, local_node_id);
    Ok(if local_root.is_empty() {
        root
    } else {
        root.join(&local_root)
    })
}

pub fn vault_rel_to_share_rel(
    share: &ShareEntry,
    local_node_id: &str,
    vault_rel: &str,
) -> Option<String> {
    let clean = clean_rel(vault_rel);
    if clean.is_empty() {
        return None;
    }
    let root = local_root_for_share(share, local_node_id);
    let rel_in_root = if root.is_empty() {
        clean
    } else if clean == root {
        return None;
    } else if let Some(rest) = clean.strip_prefix(&format!("{root}/")) {
        rest.to_string()
    } else {
        return None;
    };
    if share.scope == ShareScope::File {
        let target = clean_rel(&share.target_path);
        if rel_in_root != target {
            return None;
        }
    }
    Some(rel_in_root)
}

pub fn share_rel_to_vault_rel(
    share: &ShareEntry,
    local_node_id: &str,
    share_rel: &str,
) -> String {
    let local_root = local_root_for_share(share, local_node_id);
    let clean = clean_rel(share_rel);
    if local_root.is_empty() {
        clean
    } else if clean.is_empty() {
        local_root
    } else {
        format!("{local_root}/{clean}")
    }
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
                for sub in ["plugins", "themes", "snippets", "scripts"] {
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

    out.sort();
    out.dedup();
    Ok(out)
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

pub fn save_collab_file(vault_path: &str, state: &CollabFileState) -> Result<(), String> {
    let path = collab_file_path(vault_path)?;
    let json = serde_json::to_string_pretty(state).map_err(|e| e.to_string())?;
    fs::write(&path, json).map_err(|e| e.to_string())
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
    fs::read_to_string(&path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

pub fn save_docs_sync_state(vault_path: &str, state: &DocsSyncLocalState) {
    if let Ok(path) = docs_sync_state_path(vault_path) {
        if let Ok(json) = serde_json::to_string_pretty(state) {
            let _ = fs::write(path, json);
        }
    }
}

pub fn load_local_sync_profile(app: &AppHandle) -> (String, String) {
    if let Ok(cfg) = crate::vault::load_config(app) {
        return (cfg.sync.device_name, cfg.sync.avatar_id);
    }
    ("Device".to_string(), String::new())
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
