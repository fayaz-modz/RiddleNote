use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::{
    engine::general_purpose::STANDARD as BASE64,
    engine::general_purpose::URL_SAFE_NO_PAD,
    Engine as _,
};
use iroh::endpoint::{presets, Connection};
use iroh::protocol::{AcceptError, ProtocolHandler, Router};
use iroh::{Endpoint, EndpointId, SecretKey};
use iroh_gossip::api::{Event as GossipEvent, GossipSender};
use iroh_gossip::net::Gossip;
use iroh_gossip::TopicId;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::{Mutex, RwLock};
use yrs::updates::decoder::Decode;
use yrs::updates::encoder::Encode;
use yrs::{Doc, GetString, ReadTxn, StateVector, Text, Transact, Update};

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
    /// pending | accepted | rejected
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
    /// waiting | accepted | rejected | mounted
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub local_path: String,
    #[serde(default)]
    pub last_error: String,
    pub created_at: u64,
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
    /// pending | accepted | dismissed
    #[serde(default)]
    pub status: String,
    pub created_at: u64,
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
    /// Scoped open files: share_id -> share-relative file path.
    #[serde(default)]
    pub open_files: HashMap<String, String>,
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
    #[serde(default)]
    pub incoming_offers: Vec<DirectShareOffer>,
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
    pub peer_statuses: Vec<PeerStatus>,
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
enum GossipMessage {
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
    FileChanged {
        share_id: String,
        rel_path: String,
        sender_id: String,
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
struct InvitePayload {
    id: String,
    name: String,
    scope: ShareScope,
    target_path: String,
    topic_id: String,
    owner_node_id: String,
    #[serde(default)]
    owner_name: String,
    share_media: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
enum SyncWireRequest {
    Manifest {
        share_id: String,
    },
    PullFiles {
        share_id: String,
        paths: Vec<String>,
    },
    PushFiles {
        share_id: String,
        files: Vec<SyncFileData>,
    },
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
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SyncFileMeta {
    rel_path: String,
    modified_ms: u64,
    size: u64,
    blake3_hex: String,
    #[serde(default)]
    synced_hash: String,
    is_text: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SyncFileData {
    rel_path: String,
    content_b64: String,
    #[serde(default)]
    base_hash: String,
    is_text: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct FileIndexEntry {
    blake3_hex: String,
    modified_ms: u64,
    size: u64,
    #[serde(default)]
    synced_hash: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
enum SyncWireResponse {
    Manifest {
        files: Vec<SyncFileMeta>,
    },
    Files {
        files: Vec<SyncFileData>,
    },
    PushAck {
        updated: Vec<String>,
        merged: Vec<String>,
        conflicts: Vec<String>,
    },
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
    },
    JoinRejected,
    Pong {
        node_name: String,
        #[serde(default)]
        node_avatar_id: String,
        scoped_open_files: HashMap<String, String>,
    },
    Error {
        message: String,
    },
}

struct IrohNode {
    endpoint: Endpoint,
    gossip: Gossip,
    _router: Router,
    node_id_str: String,
}

#[derive(Clone, Default)]
pub struct CollabEngine {
    inner: Arc<CollabEngineInner>,
}

impl std::fmt::Debug for CollabEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CollabEngine").finish()
    }
}

#[derive(Default)]
struct CollabEngineInner {
    node: Mutex<Option<Arc<IrohNode>>>,
    topics: Mutex<HashMap<String, Arc<Mutex<GossipSender>>>>,
    joined_topic_peers: Mutex<HashMap<String, HashSet<EndpointId>>>,
    gossip_neighbors: Mutex<HashMap<String, HashSet<EndpointId>>>,
    docs: Mutex<HashMap<(String, String, String), Doc>>,
    peer_statuses: Mutex<HashMap<String, PeerStatus>>,
    active_vault: RwLock<Option<String>>,
    local_device_name: RwLock<String>,
    local_avatar_id: RwLock<String>,
    presence: Mutex<HashMap<String, String>>,
    loop_started: AtomicBool,
}

#[derive(Clone, Debug)]
struct SyncProtocolHandler {
    engine: CollabEngine,
    app: AppHandle,
}

impl ProtocolHandler for SyncProtocolHandler {
    async fn accept(&self, connection: Connection) -> Result<(), AcceptError> {
        let remote_id = connection.remote_id().to_string();
        let Ok((mut send, mut recv)) = connection.accept_bi().await else {
            return Ok(());
        };
        let Ok(req_bytes) = recv.read_to_end(32 * 1024 * 1024).await else {
            return Ok(());
        };
        let Ok(req) = serde_json::from_slice::<SyncWireRequest>(&req_bytes) else {
            let _ = send
                .write_all(
                    &serde_json::to_vec(&SyncWireResponse::Error {
                        message: "Invalid sync request".to_string(),
                    })
                    .unwrap_or_default(),
                )
                .await;
            let _ = send.finish();
            return Ok(());
        };

        let vault_path = self.engine.inner.active_vault.read().await.clone();
        let resp = match vault_path {
            Some(vp) => self.engine.handle_sync_request(&self.app, &vp, &remote_id, req).await,
            None => SyncWireResponse::Error {
                message: "No active vault".to_string(),
            },
        };
        if let Ok(bytes) = serde_json::to_vec(&resp) {
            let _ = send.write_all(&bytes).await;
        }
        let _ = send.finish();
        let _ = tokio::time::timeout(Duration::from_secs(15), send.stopped()).await;
        Ok(())
    }
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn is_text_rel_path(rel_path: &str) -> bool {
    let ext = Path::new(rel_path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase();
    matches!(
        ext.as_str(),
        "md" | "txt"
            | "json"
            | "css"
            | "js"
            | "ts"
            | "html"
            | "htm"
            | "svg"
            | "yaml"
            | "yml"
            | "toml"
            | "csv"
    )
}

fn pairing_code(share_id: &str, owner: &str, requester: &str) -> String {
    let hash = blake3::hash(format!("{share_id}|{owner}|{requester}").as_bytes());
    hash.as_bytes()
        .iter()
        .take(6)
        .map(|b| PAIRING_ALPHABET[(*b as usize) % PAIRING_ALPHABET.len()] as char)
        .collect()
}

fn collab_file_path(vault_path: &str) -> Result<PathBuf, String> {
    let root = PathBuf::from(vault_path)
        .canonicalize()
        .map_err(|e| format!("Invalid vault path: {e}"))?;
    let meta = root.join(".riddlenote");
    fs::create_dir_all(&meta).map_err(|e| e.to_string())?;
    Ok(meta.join("collab.json"))
}

fn load_collab_file(vault_path: &str) -> Result<CollabFileState, String> {
    let path = collab_file_path(vault_path)?;
    if !path.exists() {
        return Ok(CollabFileState::default());
    }
    let raw = fs::read_to_string(&path).map_err(|e| e.to_string())?;
    serde_json::from_str(&raw).map_err(|e| e.to_string())
}

fn save_collab_file(vault_path: &str, state: &CollabFileState) -> Result<(), String> {
    let path = collab_file_path(vault_path)?;
    let json = serde_json::to_string_pretty(state).map_err(|e| e.to_string())?;
    fs::write(&path, json).map_err(|e| e.to_string())
}

fn load_or_create_secret_key(app: &AppHandle) -> Result<SecretKey, String> {
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("Missing app data dir: {e}"))?;
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let key_path = dir.join("iroh_secret.key");
    if key_path.exists() {
        let bytes = fs::read(&key_path).map_err(|e| e.to_string())?;
        if bytes.len() == 32 {
            let mut arr = [0u8; 32];
            arr.copy_from_slice(&bytes);
            return Ok(SecretKey::from_bytes(&arr));
        }
    }
    let mut seed = [0u8; 32];
    let mut rng_hash = blake3::Hasher::new();
    rng_hash.update(&now_unix_secs().to_le_bytes());
    rng_hash.update(&std::process::id().to_le_bytes());
    if let Ok(d) = SystemTime::now().duration_since(UNIX_EPOCH) {
        rng_hash.update(&d.subsec_nanos().to_le_bytes());
    }
    seed.copy_from_slice(rng_hash.finalize().as_bytes());
    let key = SecretKey::from_bytes(&seed);
    fs::write(&key_path, key.to_bytes()).map_err(|e| e.to_string())?;
    Ok(key)
}

fn parse_topic_id(hex_str: &str) -> Result<TopicId, String> {
    let bytes = hex::decode(hex_str.trim()).map_err(|e| format!("Invalid topic id: {e}"))?;
    if bytes.len() != 32 {
        return Err("Topic id must be 32 bytes".to_string());
    }
    let mut arr = [0u8; 32];
    arr.copy_from_slice(&bytes);
    Ok(TopicId::from_bytes(arr))
}

fn deterministic_topic_hex(seed: &str) -> String {
    let hash = blake3::hash(seed.as_bytes());
    hex::encode(hash.as_bytes())
}

fn clean_rel(path: &str) -> String {
    path.trim_matches('/').replace('\\', "/")
}

fn local_root_for_share(share: &ShareEntry, local_node_id: &str) -> String {
    if share.owner_node_id == local_node_id {
        match share.scope {
            ShareScope::Folder => clean_rel(&share.target_path),
            ShareScope::Vault | ShareScope::File => String::new(),
        }
    } else {
        clean_rel(&share.local_root)
    }
}

fn effective_vault_scope_path(share: &ShareEntry, local_node_id: &str) -> String {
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

fn share_peer_set(share: &ShareEntry, local_node_id: &str) -> Vec<String> {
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

fn excluded_nested_prefixes(
    vault_path: &str,
    share: &ShareEntry,
    local_node_id: &str,
) -> Vec<String> {
    if share.scope == ShareScope::File {
        return Vec::new();
    }
    let Ok(state) = load_collab_file(vault_path) else {
        return Vec::new();
    };
    let my_root = local_root_for_share(share, local_node_id);
    let my_peers = share_peer_set(share, local_node_id);
    let mut excluded = Vec::new();
    for other in &state.shares {
        if other.id == share.id {
            continue;
        }
        let other_peers = share_peer_set(other, local_node_id);
        if !my_peers.iter().any(|p| other_peers.contains(p)) {
            continue;
        }
        let other_path = effective_vault_scope_path(other, local_node_id);
        if other_path.is_empty() {
            continue;
        }
        if my_root.is_empty() {
            excluded.push(other_path);
        } else if let Some(rel) = other_path.strip_prefix(&format!("{my_root}/")) {
            if !rel.is_empty() {
                excluded.push(rel.to_string());
            }
        }
    }
    excluded
}

fn collect_share_files(
    vault_path: &str,
    share: &ShareEntry,
    local_node_id: &str,
    peer_allowed: Option<&[String]>,
) -> Result<Vec<String>, String> {
    let root = PathBuf::from(vault_path)
        .canonicalize()
        .map_err(|e| format!("Invalid vault path: {e}"))?;
    let local_root = local_root_for_share(share, local_node_id);
    let base = if local_root.is_empty() {
        root.clone()
    } else {
        root.join(&local_root)
    };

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

fn extract_linked_paths(markdown: &str) -> Vec<String> {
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

// ---------------------------------------------------------------------------
// Syncthing-like index & 3-way intelligent text merge
// ---------------------------------------------------------------------------

fn sync_index_path(vault_path: &str, share_id: &str) -> PathBuf {
    PathBuf::from(vault_path)
        .join(".riddlenote")
        .join("sync-index")
        .join(format!("{share_id}.json"))
}

fn load_sync_index(vault_path: &str, share_id: &str) -> HashMap<String, FileIndexEntry> {
    let path = sync_index_path(vault_path, share_id);
    fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_sync_index(
    vault_path: &str,
    share_id: &str,
    index: &HashMap<String, FileIndexEntry>,
) {
    let path = sync_index_path(vault_path, share_id);
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(index) {
        let _ = fs::write(path, json);
    }
}

fn build_share_manifest(
    vault_path: &str,
    share: &ShareEntry,
    local_node_id: &str,
    peer_allowed: Option<&[String]>,
) -> Vec<SyncFileMeta> {
    let local_root = local_root_for_share(share, local_node_id);
    let base = PathBuf::from(vault_path).join(&local_root);
    let mut index = load_sync_index(vault_path, &share.id);
    let mut index_dirty = false;

    let rel_paths = collect_share_files(vault_path, share, local_node_id, peer_allowed)
        .unwrap_or_default();
    let mut out = Vec::with_capacity(rel_paths.len());

    for rel in rel_paths {
        let abs = base.join(&rel);
        let Ok(meta) = fs::metadata(&abs) else {
            continue;
        };
        let modified_ms = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let size = meta.len();

        let existing = index.get(&rel).cloned();
        let blake3_hex = match &existing {
            Some(e) if e.modified_ms == modified_ms && e.size == size && !e.blake3_hex.is_empty() => {
                e.blake3_hex.clone()
            }
            _ => {
                let Ok(bytes) = fs::read(&abs) else {
                    continue;
                };
                let hex = blake3::hash(&bytes).to_hex().to_string();
                let synced_hash = existing
                    .as_ref()
                    .map(|e| e.synced_hash.clone())
                    .unwrap_or_default();
                index.insert(
                    rel.clone(),
                    FileIndexEntry {
                        blake3_hex: hex.clone(),
                        modified_ms,
                        size,
                        synced_hash,
                    },
                );
                index_dirty = true;
                hex
            }
        };

        let synced_hash = index
            .get(&rel)
            .map(|e| e.synced_hash.clone())
            .unwrap_or_default();

        out.push(SyncFileMeta {
            is_text: is_text_rel_path(&rel),
            blake3_hex,
            modified_ms,
            size,
            synced_hash,
            rel_path: rel,
        });
    }

    if index_dirty {
        save_sync_index(vault_path, &share.id, &index);
    }

    out
}

#[derive(Debug, Clone)]
struct Hunk {
    start: usize,
    end: usize,
    lines: Vec<String>,
}

fn lcs_matches(a: &[&str], b: &[&str]) -> Vec<(usize, usize)> {
    let n = a.len();
    let m = b.len();
    if n == 0 || m == 0 || n.saturating_mul(m) > 4_000_000 {
        return Vec::new();
    }
    let mut table = vec![0u32; (n + 1) * (m + 1)];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            let idx = i * (m + 1) + j;
            table[idx] = if a[i] == b[j] {
                table[(i + 1) * (m + 1) + j + 1] + 1
            } else {
                table[(i + 1) * (m + 1) + j].max(table[i * (m + 1) + j + 1])
            };
        }
    }
    let mut matches = Vec::new();
    let (mut i, mut j) = (0usize, 0usize);
    while i < n && j < m {
        if a[i] == b[j] {
            matches.push((i, j));
            i += 1;
            j += 1;
        } else if table[(i + 1) * (m + 1) + j] >= table[i * (m + 1) + j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    matches
}

fn diff_hunks(base: &[&str], other: &[&str]) -> Vec<Hunk> {
    let matches = lcs_matches(base, other);
    let mut hunks = Vec::new();
    let (mut i0, mut j0) = (0usize, 0usize);
    for (i, j) in matches
        .into_iter()
        .chain(std::iter::once((base.len(), other.len())))
    {
        if i > i0 || j > j0 {
            hunks.push(Hunk {
                start: i0,
                end: i,
                lines: other[j0..j].iter().map(|s| s.to_string()).collect(),
            });
        }
        if i < base.len() {
            i0 = i + 1;
            j0 = j + 1;
        }
    }
    hunks
}

fn apply_hunks(base: &[&str], hunks: &[Hunk], start: usize, end: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut cursor = start;
    for h in hunks {
        if h.start > cursor && cursor < base.len() {
            out.extend(base[cursor..h.start.min(base.len())].iter().map(|s| s.to_string()));
        }
        out.extend(h.lines.clone());
        cursor = cursor.max(h.end);
    }
    if cursor < end && cursor < base.len() {
        out.extend(base[cursor..end.min(base.len())].iter().map(|s| s.to_string()));
    }
    out
}

fn merge3(base_s: &str, local_s: &str, remote_s: &str) -> String {
    if local_s == remote_s {
        return local_s.to_string();
    }
    if local_s == base_s {
        return remote_s.to_string();
    }
    if remote_s == base_s {
        return local_s.to_string();
    }
    let base: Vec<&str> = base_s.lines().collect();
    let local: Vec<&str> = local_s.lines().collect();
    let remote: Vec<&str> = remote_s.lines().collect();
    if local == base || remote == base {
        return if local == base {
            remote_s.to_string()
        } else {
            local_s.to_string()
        };
    }

    let mut lh = diff_hunks(&base, &local);
    let mut rh = diff_hunks(&base, &remote);
    lh.sort_by_key(|h| (h.start, h.end));
    rh.sort_by_key(|h| (h.start, h.end));

    let mut out: Vec<String> = Vec::new();
    let (mut li, mut ri, mut pos) = (0usize, 0usize, 0usize);
    while pos < base.len() || li < lh.len() || ri < rh.len() {
        let lstart = lh.get(li).map(|h| h.start).unwrap_or(usize::MAX);
        let rstart = rh.get(ri).map(|h| h.start).unwrap_or(usize::MAX);
        let start = lstart.min(rstart);
        if start == usize::MAX {
            out.extend(base[pos..].iter().map(|s| s.to_string()));
            break;
        }
        if start > pos {
            out.extend(base[pos..start].iter().map(|s| s.to_string()));
            pos = start;
        }

        let mut end = pos;
        let mut lcluster: Vec<Hunk> = Vec::new();
        let mut rcluster: Vec<Hunk> = Vec::new();
        loop {
            let mut progressed = false;
            if let Some(h) = lh.get(li) {
                if h.start <= end {
                    end = end.max(h.end);
                    lcluster.push(h.clone());
                    li += 1;
                    progressed = true;
                }
            }
            if let Some(h) = rh.get(ri) {
                if h.start <= end {
                    end = end.max(h.end);
                    rcluster.push(h.clone());
                    ri += 1;
                    progressed = true;
                }
            }
            if !progressed {
                break;
            }
        }
        if lcluster.is_empty() && rcluster.is_empty() {
            break;
        }

        let base_region: Vec<String> =
            base[pos..end.min(base.len())].iter().map(|s| s.to_string()).collect();
        let local_repl = apply_hunks(&base, &lcluster, pos, end);
        let remote_repl = apply_hunks(&base, &rcluster, pos, end);

        let merged = if local_repl == remote_repl {
            local_repl
        } else if local_repl == base_region {
            remote_repl
        } else if remote_repl == base_region {
            local_repl
        } else {
            let mut both = local_repl;
            for line in remote_repl {
                if !both.contains(&line) {
                    both.push(line);
                }
            }
            both
        };
        out.extend(merged);
        pos = end;
    }
    if pos < base.len() {
        out.extend(base[pos..].iter().map(|s| s.to_string()));
    }
    out.join("\n")
}

fn is_subsequence(a: &[&str], b: &[&str]) -> bool {
    let mut i = 0;
    for line in b {
        if i < a.len() && a[i] == *line {
            i += 1;
        }
    }
    i == a.len()
}

fn base_file_path(vault_path: &str, share_id: &str, rel_path: &str) -> PathBuf {
    let hash = blake3::hash(rel_path.as_bytes()).to_hex().to_string();
    PathBuf::from(vault_path)
        .join(".riddlenote")
        .join("sync-base")
        .join(share_id)
        .join(format!("{hash}.base"))
}

fn read_base(vault_path: &str, share_id: &str, rel_path: &str) -> Option<String> {
    fs::read_to_string(base_file_path(vault_path, share_id, rel_path)).ok()
}

fn write_base(vault_path: &str, share_id: &str, rel_path: &str, content: &str) {
    let path = base_file_path(vault_path, share_id, rel_path);
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::write(path, content);
}

fn merge_text_intelligently(
    vault_path: &str,
    share_id: &str,
    rel_path: &str,
    local: &str,
    remote: &str,
) -> String {
    if local == remote {
        return local.to_string();
    }
    if local.trim().is_empty() {
        return remote.to_string();
    }
    if remote.trim().is_empty() {
        return local.to_string();
    }
    let merged = match read_base(vault_path, share_id, rel_path) {
        Some(base) => merge3(&base, local, remote),
        None => {
            let local_lines: Vec<&str> = local.lines().collect();
            let remote_lines: Vec<&str> = remote.lines().collect();
            if is_subsequence(&local_lines, &remote_lines) {
                remote.to_string()
            } else if is_subsequence(&remote_lines, &local_lines) {
                local.to_string()
            } else {
                let mut lines: Vec<String> = local_lines.iter().map(|l| l.to_string()).collect();
                for line in remote.lines() {
                    if !lines.iter().any(|l| l == line) {
                        lines.push(line.to_string());
                    }
                }
                lines.join("\n")
            }
        }
    };
    write_base(vault_path, share_id, rel_path, &merged);
    merged
}

fn record_file_synced(
    vault_path: &str,
    share_id: &str,
    rel_path: &str,
    abs: &Path,
    bytes: &[u8],
    is_text: bool,
    index: &mut HashMap<String, FileIndexEntry>,
) {
    let hex = blake3::hash(bytes).to_hex().to_string();
    let meta = fs::metadata(abs).ok();
    let modified_ms = meta
        .as_ref()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let size = meta.map(|m| m.len()).unwrap_or(bytes.len() as u64);
    index.insert(
        rel_path.to_string(),
        FileIndexEntry {
            blake3_hex: hex.clone(),
            modified_ms,
            size,
            synced_hash: hex,
        },
    );
    if is_text {
        if let Ok(text) = String::from_utf8(bytes.to_vec()) {
            write_base(vault_path, share_id, rel_path, &text);
        }
    }
}

fn seed_client_id(share_id: &str, share_rel_path: &str) -> u64 {
    let hash = blake3::hash(format!("{share_id}:{share_rel_path}").as_bytes());
    let mut arr = [0u8; 8];
    arr.copy_from_slice(&hash.as_bytes()[..8]);
    (u64::from_le_bytes(arr) & ((1u64 << 53) - 1)) | 1
}

// ---------------------------------------------------------------------------
// Engine
// ---------------------------------------------------------------------------

impl CollabEngine {
    async fn ensure_node(&self, app: &AppHandle) -> Result<Arc<IrohNode>, String> {
        let mut guard = self.inner.node.lock().await;
        if let Some(existing) = guard.as_ref() {
            return Ok(existing.clone());
        }
        let secret_key = load_or_create_secret_key(app)?;
        let endpoint = Endpoint::builder(presets::N0)
            .secret_key(secret_key)
            .bind()
            .await
            .map_err(|e| format!("Failed to bind iroh endpoint: {e}"))?;
        let node_id_str = endpoint.id().to_string();
        let gossip = Gossip::builder().spawn(endpoint.clone());
        let router = Router::builder(endpoint.clone())
            .accept(iroh_gossip::ALPN, gossip.clone())
            .accept(
                SYNC_ALPN,
                SyncProtocolHandler {
                    engine: self.clone(),
                    app: app.clone(),
                },
            )
            .spawn();
        let node = Arc::new(IrohNode {
            endpoint,
            gossip,
            _router: router,
            node_id_str,
        });
        *guard = Some(node.clone());
        Ok(node)
    }

    async fn local_node_id(&self) -> Result<String, String> {
        let guard = self.inner.node.lock().await;
        guard
            .as_ref()
            .map(|n| n.node_id_str.clone())
            .ok_or_else(|| "Iroh node not initialized".to_string())
    }

    async fn state_response_full(
        &self,
        vault_path: &str,
        local_node_id: &str,
    ) -> Result<CollabStateResponse, String> {
        let state = load_collab_file(vault_path)?;
        let now = now_unix_secs();
        let peer_statuses: Vec<PeerStatus> = {
            let mut map = self.inner.peer_statuses.lock().await;
            for p in map.values_mut() {
                if p.online && p.last_seen > 0 && now.saturating_sub(p.last_seen) > 12 {
                    p.online = false;
                    p.open_files.clear();
                }
            }
            map.values().cloned().collect()
        };
        Ok(CollabStateResponse {
            local_node_id: local_node_id.to_string(),
            shares: state.shares,
            pending_requests: state.pending_requests,
            outgoing_joins: state.outgoing_joins,
            trusted_devices: state.trusted_devices,
            incoming_offers: state.incoming_offers,
            peer_statuses,
        })
    }

    async fn emit_state(&self, app: &AppHandle, vault_path: &str) {
        if let Ok(node) = self.ensure_node(app).await {
            if let Ok(resp) = self.state_response_full(vault_path, &node.node_id_str).await {
                let _ = app.emit("collab-state-changed", resp);
            }
        }
    }

    fn peer_ids_for_share(share: &ShareEntry, local_node_id: &str) -> Vec<EndpointId> {
        let mut peer_ids: Vec<EndpointId> = Vec::new();
        if let Ok(owner) = share.owner_node_id.parse::<EndpointId>() {
            if owner.to_string() != local_node_id {
                peer_ids.push(owner);
            }
        }
        for peer in &share.peers {
            if let Ok(id) = peer.node_id.parse::<EndpointId>() {
                if id.to_string() != local_node_id && !peer_ids.contains(&id) {
                    peer_ids.push(id);
                }
            }
        }
        peer_ids
    }

    fn scoped_open_files_for_peer(
        shares: &[ShareEntry],
        local_id: &str,
        peer_id: &str,
        open_map: &HashMap<String, String>,
    ) -> HashMap<String, String> {
        let mut scoped = HashMap::new();
        for share in shares {
            let peer_allowed = share
                .owner_node_id == peer_id
                || share.peers.iter().any(|p| p.node_id == peer_id);
            if !peer_allowed {
                continue;
            }
            if share.owner_node_id != local_id && share.local_root.trim().is_empty() {
                continue;
            }
            if let Some(rel) = open_map.get(&share.id) {
                scoped.insert(share.id.clone(), rel.clone());
            }
        }
        scoped
    }

    async fn ensure_topic_sender(
        &self,
        app: &AppHandle,
        share: &ShareEntry,
    ) -> Result<Arc<Mutex<GossipSender>>, String> {
        let node = self.ensure_node(app).await?;
        let desired_peers = Self::peer_ids_for_share(share, &node.node_id_str);

        {
            let topics = self.inner.topics.lock().await;
            if let Some(sender) = topics.get(&share.topic_id).cloned() {
                drop(topics);
                let mut newly_added = Vec::new();
                {
                    let mut joined = self.inner.joined_topic_peers.lock().await;
                    let set = joined.entry(share.topic_id.clone()).or_default();
                    for p in &desired_peers {
                        if set.insert(*p) {
                            newly_added.push(*p);
                        }
                    }
                }
                if !newly_added.is_empty() {
                    let s = sender.lock().await;
                    let _ = s.join_peers(newly_added).await;
                }
                return Ok(sender);
            }
        }

        let topic_id = parse_topic_id(&share.topic_id)?;
        let topic = node
            .gossip
            .subscribe(topic_id, desired_peers.clone())
            .await
            .map_err(|e| format!("Gossip subscribe failed: {e}"))?;
        let (sender, mut receiver) = topic.split();
        let sender = Arc::new(Mutex::new(sender));
        {
            let mut topics = self.inner.topics.lock().await;
            topics.insert(share.topic_id.clone(), sender.clone());
        }
        {
            let mut joined = self.inner.joined_topic_peers.lock().await;
            joined
                .entry(share.topic_id.clone())
                .or_default()
                .extend(desired_peers);
        }

        let engine = self.clone();
        let app_clone = app.clone();
        let local_id = node.node_id_str.clone();
        let topic_hex = share.topic_id.clone();
        tokio::spawn(async move {
            use futures_lite::StreamExt;
            while let Some(Ok(ev)) = receiver.next().await {
                match ev {
                    GossipEvent::NeighborUp(peer) => {
                        let mut map = engine.inner.gossip_neighbors.lock().await;
                        map.entry(topic_hex.clone()).or_default().insert(peer);
                    }
                    GossipEvent::NeighborDown(peer) => {
                        let mut map = engine.inner.gossip_neighbors.lock().await;
                        if let Some(set) = map.get_mut(&topic_hex) {
                            set.remove(&peer);
                        }
                    }
                    GossipEvent::Received(msg) => {
                        if let Ok(parsed) = serde_json::from_slice::<GossipMessage>(&msg.content) {
                            engine
                                .handle_live_message(&app_clone, &local_id, parsed)
                                .await;
                        }
                    }
                    _ => {}
                }
            }
        });

        Ok(sender)
    }

    async fn apply_yrs_update_to_doc(
        &self,
        vault_path: &str,
        share_id: &str,
        share_rel_path: &str,
        update_bytes: &[u8],
    ) -> Result<String, String> {
        let mut docs = self.inner.docs.lock().await;
        let key = (
            vault_path.to_string(),
            share_id.to_string(),
            share_rel_path.to_string(),
        );
        let doc = docs
            .entry(key)
            .or_insert_with(|| Doc::with_client_id(seed_client_id(share_id, share_rel_path)));
        let update = Update::decode_v1(update_bytes).map_err(|e| format!("Yrs decode: {e}"))?;
        let txt = doc.get_or_insert_text("content");
        let mut txn = doc.transact_mut();
        let _ = txn.apply_update(update);
        Ok(txt.get_string(&txn))
    }

    async fn mark_peer_online(
        &self,
        app: &AppHandle,
        vault_path: Option<&str>,
        peer_id: &str,
        open_file: Option<(&str, &str)>,
    ) {
        if peer_id.is_empty() {
            return;
        }
        let now = now_unix_secs();
        let changed = {
            let mut statuses = self.inner.peer_statuses.lock().await;
            let entry = statuses.entry(peer_id.to_string()).or_insert_with(|| PeerStatus {
                node_id: peer_id.to_string(),
                name: peer_id[..6.min(peer_id.len())].to_string(),
                avatar_id: String::new(),
                online: false,
                last_seen: now,
                open_files: HashMap::new(),
            });
            let was_online = entry.online;
            entry.online = true;
            entry.last_seen = now;
            let mut file_changed = false;
            if let Some((sid, rp)) = open_file {
                if !sid.is_empty() && !rp.is_empty() {
                    if entry.open_files.get(sid).map(|v| v.as_str()) != Some(rp) {
                        entry.open_files.insert(sid.to_string(), rp.to_string());
                        file_changed = true;
                    }
                }
            }
            !was_online || file_changed
        };
        if changed {
            if let Some(vp) = vault_path {
                self.emit_state(app, vp).await;
            } else if let Some(vp) = self.inner.active_vault.read().await.clone() {
                self.emit_state(app, &vp).await;
            }
        }
    }

    async fn handle_live_message(
        &self,
        app: &AppHandle,
        local_id: &str,
        parsed: GossipMessage,
    ) {
        match parsed {
            GossipMessage::DocUpdate {
                share_id,
                rel_path,
                sender_id,
                update_b64,
            } => {
                if sender_id == local_id {
                    return;
                }
                self.mark_peer_online(app, None, &sender_id, Some((&share_id, &rel_path)))
                    .await;
                if let Some(vp) = self.inner.active_vault.read().await.clone() {
                    if let Ok(state) = load_collab_file(&vp) {
                        if let Some(share) = state.shares.iter().find(|s| s.id == share_id) {
                            let allowed = if share.owner_node_id == sender_id {
                                true
                            } else if let Some(p) = share.peers.iter().find(|p| p.node_id == sender_id) {
                                p.role != "viewer"
                                    && (p.allowed_paths.is_empty()
                                        || p.allowed_paths.iter().any(|r| {
                                            let c = clean_rel(r);
                                            let rp = clean_rel(&rel_path);
                                            rp == c || rp.starts_with(&format!("{c}/"))
                                        }))
                            } else {
                                false
                            };
                            if !allowed {
                                return;
                            }
                        }
                    }
                    if let Ok(bytes) = BASE64.decode(&update_b64) {
                        if let Ok(merged_text) = self
                            .apply_yrs_update_to_doc(&vp, &share_id, &rel_path, &bytes)
                            .await
                        {
                            // Keep sync base/index aligned on disk so background file sync does not treat CRDT state as conflict.
                            if let Ok(state) = load_collab_file(&vp) {
                                if let Some(share) = state.shares.iter().find(|s| s.id == share_id) {
                                    let root = local_root_for_share(share, local_id);
                                    if share.owner_node_id == local_id
                                        || share.scope != ShareScope::Folder
                                        || !root.is_empty()
                                    {
                                        let abs = PathBuf::from(&vp).join(&root).join(&rel_path);
                                        if let Some(parent) = abs.parent() {
                                            let _ = fs::create_dir_all(parent);
                                        }
                                        if fs::write(&abs, merged_text.as_bytes()).is_ok() {
                                            let mut index = load_sync_index(&vp, &share_id);
                                            record_file_synced(
                                                &vp,
                                                &share_id,
                                                &rel_path,
                                                &abs,
                                                merged_text.as_bytes(),
                                                true,
                                                &mut index,
                                            );
                                            save_sync_index(&vp, &share_id, &index);
                                        }
                                    }
                                }
                            }
                        }
                    }
                    let _ = app.emit(
                        "collab-doc-update",
                        serde_json::json!({
                            "shareId": share_id,
                            "relPath": rel_path,
                            "senderId": sender_id,
                            "updateB64": update_b64,
                        }),
                    );
                }
            }
            GossipMessage::Awareness {
                share_id,
                rel_path,
                sender_id,
                update_b64,
            } => {
                if sender_id == local_id {
                    return;
                }
                self.mark_peer_online(app, None, &sender_id, Some((&share_id, &rel_path)))
                    .await;
                let _ = app.emit(
                    "collab-awareness",
                    serde_json::json!({
                        "shareId": share_id,
                        "relPath": rel_path,
                        "senderId": sender_id,
                        "updateB64": update_b64,
                    }),
                );
            }
            GossipMessage::FileChanged {
                share_id,
                rel_path,
                sender_id,
            } => {
                if sender_id == local_id {
                    return;
                }
                self.mark_peer_online(app, None, &sender_id, None).await;
                let _ = app.emit(
                    "collab-peer-sync-hint",
                    serde_json::json!({
                        "shareId": share_id,
                        "relPath": rel_path,
                    }),
                );
            }
            GossipMessage::Presence {
                share_id,
                rel_path,
                sender_id,
                sender_name,
            } => {
                if sender_id == local_id {
                    return;
                }
                {
                    let mut statuses = self.inner.peer_statuses.lock().await;
                    let entry = statuses.entry(sender_id.clone()).or_insert_with(|| PeerStatus {
                        node_id: sender_id.clone(),
                        name: sender_name.clone(),
                        avatar_id: String::new(),
                        online: true,
                        last_seen: now_unix_secs(),
                        open_files: HashMap::new(),
                    });
                    entry.online = true;
                    entry.last_seen = now_unix_secs();
                    if !sender_name.is_empty() {
                        entry.name = sender_name.clone();
                    }
                    if rel_path.is_empty() {
                        entry.open_files.remove(&share_id);
                    } else {
                        entry.open_files.insert(share_id.clone(), rel_path.clone());
                    }
                }
                let _ = app.emit(
                    "collab-presence",
                    serde_json::json!({
                        "shareId": share_id,
                        "relPath": rel_path,
                        "senderId": sender_id,
                        "senderName": sender_name,
                    }),
                );
            }
        }
    }

    async fn broadcast_live_message(
        &self,
        app: &AppHandle,
        share: &ShareEntry,
        msg: GossipMessage,
    ) {
        let Ok(node) = self.ensure_node(app).await else {
            return;
        };
        if let Ok(sender) = self.ensure_topic_sender(app, share).await {
            if let Ok(payload) = serde_json::to_vec(&msg) {
                let s = sender.lock().await;
                let _ = s.broadcast(payload.into()).await;
            }
        }

        // Fallback/direct delivery to any peer not yet connected in the gossip mesh
        // so 2-node NAT/relay live collaboration works immediately without waiting for mesh warmup.
        let neighbors = {
            let map = self.inner.gossip_neighbors.lock().await;
            map.get(&share.topic_id).cloned().unwrap_or_default()
        };
        let peers = Self::peer_ids_for_share(share, &node.node_id_str);
        for peer in peers {
            if neighbors.contains(&peer) {
                continue;
            }
            let online = {
                let map = self.inner.peer_statuses.lock().await;
                map.get(&peer.to_string()).map(|s| s.online).unwrap_or(true)
            };
            if !online {
                continue;
            }
            let n = node.clone();
            let req = SyncWireRequest::LiveMsg { msg: msg.clone() };
            tokio::spawn(async move {
                let _ = Self::send_request(&n, peer, &req).await;
            });
        }
    }

    async fn handle_sync_request(
        &self,
        app: &AppHandle,
        vault_path: &str,
        remote_id: &str,
        req: SyncWireRequest,
    ) -> SyncWireResponse {
        let local_id = match self.local_node_id().await {
            Ok(id) => id,
            Err(e) => return SyncWireResponse::Error { message: e },
        };
        if remote_id != local_id {
            self.mark_peer_online(app, Some(vault_path), remote_id, None)
                .await;
        }
        let Ok(mut state) = load_collab_file(vault_path) else {
            return SyncWireResponse::Error {
                message: "Could not load collab state".to_string(),
            };
        };

        match &req {
            SyncWireRequest::Ping {
                requester_node_id,
                requester_name,
                requester_avatar_id,
                scoped_open_files,
            } => {
                let changed = {
                    let mut statuses = self.inner.peer_statuses.lock().await;
                    let prev_sig = statuses.get(requester_node_id.as_str()).map(|p| {
                        (p.online, p.name.clone(), p.avatar_id.clone(), p.open_files.clone())
                    });
                    let entry = statuses
                        .entry(requester_node_id.clone())
                        .or_insert_with(|| PeerStatus {
                            node_id: requester_node_id.clone(),
                            name: requester_name.clone(),
                            avatar_id: requester_avatar_id.clone(),
                            online: true,
                            last_seen: now_unix_secs(),
                            open_files: HashMap::new(),
                        });
                    entry.online = true;
                    entry.last_seen = now_unix_secs();
                    if !requester_name.is_empty() {
                        entry.name = requester_name.clone();
                    }
                    if !requester_avatar_id.is_empty() {
                        entry.avatar_id = requester_avatar_id.clone();
                    }
                    entry.open_files = scoped_open_files.clone();
                    let next_sig = (
                        entry.online,
                        entry.name.clone(),
                        entry.avatar_id.clone(),
                        entry.open_files.clone(),
                    );
                    prev_sig.as_ref() != Some(&next_sig)
                };
                if !requester_avatar_id.is_empty() {
                    if let Some(td) = state
                        .trusted_devices
                        .iter_mut()
                        .find(|d| d.node_id == *requester_node_id)
                    {
                        if td.avatar_id != *requester_avatar_id {
                            td.avatar_id = requester_avatar_id.clone();
                            let _ = save_collab_file(vault_path, &state);
                        }
                    }
                }
                if changed {
                    self.emit_state(app, vault_path).await;
                }
                let open_map = self.inner.presence.lock().await.clone();
                let my_scoped = Self::scoped_open_files_for_peer(
                    &state.shares,
                    &local_id,
                    remote_id,
                    &open_map,
                );
                let my_name = self.inner.local_device_name.read().await.clone();
                let my_avatar = self.inner.local_avatar_id.read().await.clone();
                return SyncWireResponse::Pong {
                    node_name: if my_name.is_empty() {
                        local_id[..6.min(local_id.len())].to_string()
                    } else {
                        my_name
                    },
                    node_avatar_id: my_avatar,
                    scoped_open_files: my_scoped,
                };
            }
            SyncWireRequest::LiveMsg { msg } => {
                self.handle_live_message(app, &local_id, msg.clone()).await;
                return SyncWireResponse::LiveAck;
            }
            SyncWireRequest::JoinRequest {
                share_id,
                requester_node_id,
                requester_name,
            } => {
                let Some(share) = state.shares.iter().find(|s| &s.id == share_id).cloned() else {
                    return SyncWireResponse::Error {
                        message: "Share not found".to_string(),
                    };
                };
                if share.owner_node_id != local_id {
                    return SyncWireResponse::Error {
                        message: "Only the owner can approve this share".to_string(),
                    };
                }
                if share.peers.iter().any(|p| &p.node_id == requester_node_id) {
                    return SyncWireResponse::JoinAccepted {
                        share_id: share.id,
                        share_name: share.name,
                        scope: share.scope,
                        target_path: share.target_path,
                        topic_id: share.topic_id,
                        owner_node_id: local_id,
                        owner_name: share.owner_name,
                    };
                }
                let code = pairing_code(share_id, &local_id, requester_node_id);
                let req_id = format!("{share_id}:{requester_node_id}");
                let mut dirty = false;
                if let Some(existing) = state.pending_requests.iter_mut().find(|r| r.id == req_id) {
                    if existing.status == "rejected" {
                        return SyncWireResponse::JoinRejected;
                    }
                    if existing.requester_name != *requester_name {
                        existing.requester_name = requester_name.clone();
                        dirty = true;
                    }
                    if existing.pairing_code != code {
                        existing.pairing_code = code.clone();
                        dirty = true;
                    }
                    if existing.status.is_empty() {
                        existing.status = "pending".to_string();
                        dirty = true;
                    }
                } else {
                    state.pending_requests.push(PairingRequest {
                        id: req_id,
                        share_id: share_id.clone(),
                        share_name: share.name,
                        requester_node_id: requester_node_id.clone(),
                        requester_name: requester_name.clone(),
                        pairing_code: code.clone(),
                        status: "pending".to_string(),
                        created_at: now_unix_secs(),
                    });
                    dirty = true;
                }
                if dirty {
                    let _ = save_collab_file(vault_path, &state);
                    self.emit_state(app, vault_path).await;
                    let _ = app.emit(
                        "collab-join-request",
                        serde_json::json!({
                            "shareId": share_id,
                            "pairingCode": code,
                        }),
                    );
                }
                return SyncWireResponse::JoinPending { pairing_code: code };
            }
            SyncWireRequest::JoinStatus {
                share_id,
                requester_node_id,
            } => {
                let req_id = format!("{share_id}:{requester_node_id}");
                let Some(share) = state.shares.iter().find(|s| &s.id == share_id).cloned() else {
                    return SyncWireResponse::Error {
                        message: "Share not found".to_string(),
                    };
                };
                if share.peers.iter().any(|p| &p.node_id == requester_node_id) {
                    return SyncWireResponse::JoinAccepted {
                        share_id: share.id,
                        share_name: share.name,
                        scope: share.scope,
                        target_path: share.target_path,
                        topic_id: share.topic_id,
                        owner_node_id: local_id,
                        owner_name: share.owner_name,
                    };
                }
                return match state.pending_requests.iter().find(|r| r.id == req_id) {
                    Some(r) if r.status == "rejected" => SyncWireResponse::JoinRejected,
                    Some(r) => SyncWireResponse::JoinPending {
                        pairing_code: r.pairing_code.clone(),
                    },
                    None => SyncWireResponse::JoinPending {
                        pairing_code: pairing_code(share_id, &local_id, requester_node_id),
                    },
                };
            }
            SyncWireRequest::JoinNotify {
                share_id,
                share_name,
                scope,
                target_path,
                topic_id,
                owner_node_id,
                owner_name,
            } => {
                let accepted = SyncWireResponse::JoinAccepted {
                    share_id: share_id.clone(),
                    share_name: share_name.clone(),
                    scope: scope.clone(),
                    target_path: target_path.clone(),
                    topic_id: topic_id.clone(),
                    owner_node_id: owner_node_id.clone(),
                    owner_name: owner_name.clone(),
                };
                if let Some(join) = state
                    .outgoing_joins
                    .iter()
                    .find(|j| &j.share_id == share_id)
                    .cloned()
                {
                    self.apply_join_accepted(&mut state, &join, &accepted);
                    let _ = save_collab_file(vault_path, &state);
                    self.emit_state(app, vault_path).await;
                }
                return SyncWireResponse::Pong {
                    node_name: String::new(),
                    node_avatar_id: String::new(),
                    scoped_open_files: HashMap::new(),
                };
            }
            SyncWireRequest::ShareRevoked {
                share_id,
                owner_node_id,
            } => {
                let mut removed_topic: Option<String> = None;
                let mut removed_name = String::new();
                let mut owner_name = String::new();
                state.shares.retain(|s| {
                    if s.id == *share_id && s.owner_node_id == *owner_node_id {
                        removed_topic = Some(s.topic_id.clone());
                        removed_name = s.name.clone();
                        owner_name = s.owner_name.clone();
                        false
                    } else {
                        true
                    }
                });
                state.incoming_offers.retain(|o| o.share_id != *share_id);
                if let Some(topic_id) = removed_topic {
                    self.inner.topics.lock().await.remove(&topic_id);
                    self.inner.joined_topic_peers.lock().await.remove(&topic_id);
                    self.inner.gossip_neighbors.lock().await.remove(&topic_id);
                    self.inner
                        .docs
                        .lock()
                        .await
                        .retain(|(sid, _, _), _| sid != share_id);
                    let _ = save_collab_file(vault_path, &state);
                    let _ = app.emit(
                        "collab-share-revoked",
                        serde_json::json!({
                            "shareId": share_id,
                            "shareName": removed_name,
                            "ownerName": owner_name,
                        }),
                    );
                    self.emit_state(app, vault_path).await;
                }
                return SyncWireResponse::Pong {
                    node_name: String::new(),
                    node_avatar_id: String::new(),
                    scoped_open_files: HashMap::new(),
                };
            }
            SyncWireRequest::ShareOffer { offer } => {
                let trusted = state
                    .trusted_devices
                    .iter()
                    .any(|d| d.node_id == offer.owner_node_id);
                if trusted {
                    let already_mounted =
                        state.shares.iter().any(|s| s.id == offer.share_id);
                    if !already_mounted {
                        if let Some(existing) = state
                            .incoming_offers
                            .iter_mut()
                            .find(|o| o.share_id == offer.share_id)
                        {
                            *existing = offer.clone();
                            existing.status = "pending".to_string();
                        } else {
                            let mut next = offer.clone();
                            next.status = "pending".to_string();
                            state.incoming_offers.push(next);
                        }
                        let _ = save_collab_file(vault_path, &state);
                        self.emit_state(app, vault_path).await;
                    }
                }
                return SyncWireResponse::Pong {
                    node_name: String::new(),
                    node_avatar_id: String::new(),
                    scoped_open_files: HashMap::new(),
                };
            }
            _ => {}
        }

        let share_id = match &req {
            SyncWireRequest::Manifest { share_id } => share_id,
            SyncWireRequest::PullFiles { share_id, .. } => share_id,
            SyncWireRequest::PushFiles { share_id, .. } => share_id,
            SyncWireRequest::CollabDocSync { share_id, .. } => share_id,
            _ => unreachable!(),
        };
        let Some(share) = state.shares.iter().find(|s| &s.id == share_id).cloned() else {
            return SyncWireResponse::Error {
                message: "Share or file was removed by the owner".to_string(),
            };
        };
        if share.owner_node_id != local_id && share.local_root.trim().is_empty() {
            return SyncWireResponse::Error {
                message: "Share is not mounted on this device".to_string(),
            };
        }
        let peer_allowed = share
            .peers
            .iter()
            .find(|p| p.node_id == remote_id)
            .map(|p| p.allowed_paths.as_slice());
        let peer_role = share
            .peers
            .iter()
            .find(|p| p.node_id == remote_id)
            .map(|p| p.role.as_str())
            .unwrap_or("editor");
        let remote_trusted = state.trusted_devices.iter().any(|d| d.node_id == remote_id);

        if share.owner_node_id != remote_id && peer_allowed.is_none() && !remote_trusted {
            return SyncWireResponse::Error {
                message: "Unauthorized peer".to_string(),
            };
        }
        let local_root = local_root_for_share(&share, &local_id);
        let base = PathBuf::from(vault_path).join(&local_root);

        match req {
            SyncWireRequest::Manifest { .. } => {
                let files = build_share_manifest(vault_path, &share, &local_id, peer_allowed);
                SyncWireResponse::Manifest { files }
            }
            SyncWireRequest::PullFiles { paths, .. } => {
                let allowed_set =
                    collect_share_files(vault_path, &share, &local_id, peer_allowed)
                        .unwrap_or_default();
                let index = load_sync_index(vault_path, &share.id);
                let mut files = Vec::new();
                for rel in paths {
                    if !allowed_set.contains(&rel) {
                        continue;
                    }
                    let abs = base.join(&rel);
                    if let Ok(bytes) = fs::read(&abs) {
                        let base_hash = index
                            .get(&rel)
                            .map(|e| e.synced_hash.clone())
                            .unwrap_or_default();
                        files.push(SyncFileData {
                            is_text: is_text_rel_path(&rel),
                            content_b64: BASE64.encode(bytes),
                            base_hash,
                            rel_path: rel,
                        });
                    }
                }
                SyncWireResponse::Files { files }
            }
            SyncWireRequest::PushFiles { files, .. } => {
                if share.owner_node_id != remote_id && peer_role == "viewer" {
                    return SyncWireResponse::Error {
                        message: "Read-only viewer cannot push files".to_string(),
                    };
                }
                let mut index = load_sync_index(vault_path, &share.id);
                let peer_short = &remote_id[..8.min(remote_id.len())];
                let mut updated = Vec::new();
                let mut merged = Vec::new();
                let mut conflicts = Vec::new();

                for f in files {
                    let clean_rel_p = clean_rel(&f.rel_path);
                    if clean_rel_p.is_empty() || clean_rel_p.contains("..") {
                        continue;
                    }
                    if let Some(allowed) = peer_allowed {
                        if !allowed.is_empty()
                            && !allowed.iter().any(|r| {
                                let c = clean_rel(r);
                                clean_rel_p == c || clean_rel_p.starts_with(&format!("{c}/"))
                            })
                        {
                            continue;
                        }
                    }
                    let Ok(raw) = BASE64.decode(&f.content_b64) else {
                        continue;
                    };
                    let abs = base.join(&clean_rel_p);
                    if let Some(parent) = abs.parent() {
                        let _ = fs::create_dir_all(parent);
                    }
                    if !abs.exists() {
                        if fs::write(&abs, &raw).is_ok() {
                            record_file_synced(
                                vault_path,
                                &share.id,
                                &clean_rel_p,
                                &abs,
                                &raw,
                                f.is_text,
                                &mut index,
                            );
                            updated.push(clean_rel_p);
                        }
                        continue;
                    }
                    let Ok(local_bytes) = fs::read(&abs) else {
                        continue;
                    };
                    let local_hash = blake3::hash(&local_bytes).to_hex().to_string();
                    let remote_hash = blake3::hash(&raw).to_hex().to_string();
                    if local_hash == remote_hash {
                        record_file_synced(
                            vault_path,
                            &share.id,
                            &clean_rel_p,
                            &abs,
                            &local_bytes,
                            f.is_text,
                            &mut index,
                        );
                        continue;
                    }
                    let synced_hash = index
                        .get(&clean_rel_p)
                        .map(|e| e.synced_hash.as_str())
                        .unwrap_or("");
                    if !synced_hash.is_empty() && local_hash == synced_hash {
                        // Local hasn't changed since last sync -> clean fast-forward to pushed file!
                        if fs::write(&abs, &raw).is_ok() {
                            record_file_synced(
                                vault_path,
                                &share.id,
                                &clean_rel_p,
                                &abs,
                                &raw,
                                f.is_text,
                                &mut index,
                            );
                            updated.push(clean_rel_p);
                        }
                        continue;
                    }
                    if f.is_text {
                        if let (Ok(local_str), Ok(remote_str)) =
                            (String::from_utf8(local_bytes), String::from_utf8(raw))
                        {
                            let merged_str = merge_text_intelligently(
                                vault_path,
                                &share.id,
                                &clean_rel_p,
                                &local_str,
                                &remote_str,
                            );
                            if fs::write(&abs, merged_str.as_bytes()).is_ok() {
                                if merged_str == remote_str {
                                    record_file_synced(
                                        vault_path,
                                        &share.id,
                                        &clean_rel_p,
                                        &abs,
                                        merged_str.as_bytes(),
                                        true,
                                        &mut index,
                                    );
                                } else {
                                    write_base(vault_path, &share.id, &clean_rel_p, &merged_str);
                                }
                                merged.push(clean_rel_p);
                            }
                        }
                    } else {
                        let path = Path::new(&clean_rel_p);
                        let stem = path
                            .file_stem()
                            .map(|s| s.to_string_lossy().to_string())
                            .unwrap_or_else(|| "file".to_string());
                        let ext = path
                            .extension()
                            .map(|s| format!(".{}", s.to_string_lossy()))
                            .unwrap_or_default();
                        let parent = path.parent().map(|p| p.to_path_buf()).unwrap_or_default();
                        let conflict = parent.join(format!("conflict-{peer_short}-{stem}{ext}"));
                        if fs::write(base.join(&conflict), raw).is_ok() {
                            conflicts.push(conflict.to_string_lossy().replace('\\', "/"));
                        }
                    }
                }
                save_sync_index(vault_path, &share.id, &index);
                if !updated.is_empty() || !merged.is_empty() || !conflicts.is_empty() {
                    let _ = app.emit("vault-fs-changed", ());
                }
                SyncWireResponse::PushAck {
                    updated,
                    merged,
                    conflicts,
                }
            }
            SyncWireRequest::CollabDocSync {
                rel_path,
                state_vector_b64,
                ..
            } => {
                let remote_sv = BASE64
                    .decode(&state_vector_b64)
                    .ok()
                    .and_then(|b| StateVector::decode_v1(&b).ok())
                    .unwrap_or_default();
                let docs = self.inner.docs.lock().await;
                let key = (
                    vault_path.to_string(),
                    share.id.clone(),
                    clean_rel(&rel_path),
                );
                if let Some(doc) = docs.get(&key) {
                    let txn = doc.transact();
                    let sv = txn.state_vector().encode_v1();
                    let update = txn.encode_state_as_update_v1(&remote_sv);
                    SyncWireResponse::CollabDocState {
                        has_doc: true,
                        update_b64: BASE64.encode(update),
                        state_vector_b64: BASE64.encode(sv),
                    }
                } else {
                    SyncWireResponse::CollabDocState {
                        has_doc: false,
                        update_b64: String::new(),
                        state_vector_b64: String::new(),
                    }
                }
            }
            _ => SyncWireResponse::Error {
                message: "Unsupported request".to_string(),
            },
        }
    }

    async fn send_request(
        node: &IrohNode,
        peer: EndpointId,
        req: &SyncWireRequest,
    ) -> Result<SyncWireResponse, String> {
        let fut = async {
            let conn = node
                .endpoint
                .connect(peer, SYNC_ALPN)
                .await
                .map_err(|e| format!("connect failed: {e}"))?;
            let (mut send, mut recv) = conn
                .open_bi()
                .await
                .map_err(|e| format!("open stream failed: {e}"))?;
            let payload = serde_json::to_vec(req).map_err(|e| e.to_string())?;
            send.write_all(&payload)
                .await
                .map_err(|e| format!("write failed: {e}"))?;
            send.finish().map_err(|e| format!("finish failed: {e}"))?;
            let bytes = recv
                .read_to_end(64 * 1024 * 1024)
                .await
                .map_err(|e| format!("read failed: {e}"))?;
            serde_json::from_slice(&bytes).map_err(|e| format!("invalid response: {e}"))
        };
        tokio::time::timeout(Duration::from_secs(5), fut)
            .await
            .map_err(|_| "request timed out".to_string())?
    }

    async fn ping_all_peers(&self, app: &AppHandle, vault_path: &str) {
        let Ok(node) = self.ensure_node(app).await else {
            return;
        };
        let local_id = node.node_id_str.clone();
        let state = load_collab_file(vault_path).unwrap_or_default();
        let open_map = self.inner.presence.lock().await.clone();
        let my_name = {
            let n = self.inner.local_device_name.read().await.clone();
            if n.is_empty() {
                local_id[..6.min(local_id.len())].to_string()
            } else {
                n
            }
        };

        let mut peer_names: HashMap<String, String> = HashMap::new();
        for d in &state.trusted_devices {
            if d.node_id != local_id {
                peer_names.insert(d.node_id.clone(), d.name.clone());
            }
        }
        for s in &state.shares {
            if !s.owner_node_id.is_empty() && s.owner_node_id != local_id {
                peer_names
                    .entry(s.owner_node_id.clone())
                    .or_insert_with(|| {
                        if s.owner_name.is_empty() {
                            "Owner".to_string()
                        } else {
                            s.owner_name.clone()
                        }
                    });
            }
            for p in &s.peers {
                if p.node_id != local_id {
                    peer_names.entry(p.node_id.clone()).or_insert_with(|| p.name.clone());
                }
            }
        }

        if peer_names.is_empty() {
            return;
        }

        let my_avatar = self.inner.local_avatar_id.read().await.clone();
        let mut handles = Vec::new();
        for (peer_id_str, fallback_name) in peer_names {
            let Ok(ep) = peer_id_str.parse::<EndpointId>() else {
                continue;
            };
            let scoped =
                Self::scoped_open_files_for_peer(&state.shares, &local_id, &peer_id_str, &open_map);
            let n = node.clone();
            let req = SyncWireRequest::Ping {
                requester_node_id: local_id.clone(),
                requester_name: my_name.clone(),
                requester_avatar_id: my_avatar.clone(),
                scoped_open_files: scoped,
            };
            handles.push(tokio::spawn(async move {
                let res = Self::send_request(&n, ep, &req).await;
                (peer_id_str, fallback_name, res)
            }));
        }

        let mut changed = false;
        let now = now_unix_secs();
        for h in handles {
            let Ok((peer_id_str, fallback_name, res)) = h.await else {
                continue;
            };
            let mut statuses = self.inner.peer_statuses.lock().await;
            let prev = statuses.get(&peer_id_str).cloned();
            match res {
                Ok(SyncWireResponse::Pong {
                    node_name,
                    node_avatar_id,
                    scoped_open_files,
                }) => {
                    let next = PeerStatus {
                        node_id: peer_id_str.clone(),
                        name: if node_name.is_empty() {
                            fallback_name
                        } else {
                            node_name
                        },
                        avatar_id: if node_avatar_id.is_empty() {
                            prev.as_ref().map(|p| p.avatar_id.clone()).unwrap_or_default()
                        } else {
                            node_avatar_id
                        },
                        online: true,
                        last_seen: now,
                        open_files: scoped_open_files,
                    };
                    if prev
                        .as_ref()
                        .map(|p| (&p.online, &p.name, &p.avatar_id, &p.open_files))
                        != Some((&next.online, &next.name, &next.avatar_id, &next.open_files))
                    {
                        changed = true;
                    }
                    statuses.insert(peer_id_str, next);
                }
                _ => {
                    let was_online = prev.as_ref().map(|p| p.online).unwrap_or(false);
                    let last = prev.as_ref().map(|p| p.last_seen).unwrap_or(0);
                    let next_online = if last > 0 && now.saturating_sub(last) <= 12 {
                        was_online
                    } else {
                        false
                    };
                    let next = PeerStatus {
                        node_id: peer_id_str.clone(),
                        name: prev.as_ref().map(|p| p.name.clone()).unwrap_or(fallback_name),
                        avatar_id: prev.as_ref().map(|p| p.avatar_id.clone()).unwrap_or_default(),
                        online: next_online,
                        last_seen: last,
                        open_files: if next_online {
                            prev.as_ref().map(|p| p.open_files.clone()).unwrap_or_default()
                        } else {
                            HashMap::new()
                        },
                    };
                    if prev.as_ref().map(|p| (&p.online, &p.open_files))
                        != Some((&next.online, &next.open_files))
                    {
                        changed = true;
                    }
                    statuses.insert(peer_id_str, next);
                }
            }
        }

        if changed {
            self.emit_state(app, vault_path).await;
        }
    }

    async fn sync_share_internal(
        &self,
        app: &AppHandle,
        vault_path: &str,
        share_id: &str,
    ) -> Result<CollabSyncResult, String> {
        let node = self.ensure_node(app).await?;
        let local_id = node.node_id_str.clone();
        let state = load_collab_file(vault_path)?;
        let share = state
            .shares
            .iter()
            .find(|s| s.id == share_id)
            .cloned()
            .ok_or_else(|| "Share not found".to_string())?;

        let peer_ids = Self::peer_ids_for_share(&share, &local_id);
        let local_root = local_root_for_share(&share, &local_id);
        if share.owner_node_id != local_id
            && share.scope == ShareScope::Folder
            && local_root.is_empty()
        {
            return Ok(CollabSyncResult {
                updated_files: Vec::new(),
                merged_files: Vec::new(),
                pushed_files: Vec::new(),
                conflict_files: Vec::new(),
                peers_contacted: 0,
                errors: Vec::new(),
            });
        }
        let base = PathBuf::from(vault_path).join(&local_root);

        let mut updated_files = Vec::new();
        let mut merged_files = Vec::new();
        let mut pushed_files = Vec::new();
        let mut conflict_files = Vec::new();
        let mut errors = Vec::new();
        let mut peers_contacted = 0usize;

        for peer_id in peer_ids {
            let peer_str = peer_id.to_string();
            let peer_short = peer_str[..8.min(peer_str.len())].to_string();

            let local_manifest = build_share_manifest(vault_path, &share, &local_id, None);
            let local_map: HashMap<String, SyncFileMeta> = local_manifest
                .iter()
                .map(|m| (m.rel_path.clone(), m.clone()))
                .collect();

            let manifest = match Self::send_request(
                &node,
                peer_id,
                &SyncWireRequest::Manifest {
                    share_id: share.id.clone(),
                },
            )
            .await
            {
                Ok(resp) => resp,
                Err(e) => {
                    errors.push(format!("{peer_short}: {e}"));
                    continue;
                }
            };
            peers_contacted += 1;
            let remote_files = match manifest {
                SyncWireResponse::Manifest { files } => files,
                SyncWireResponse::Error { message } => {
                    errors.push(format!("{peer_short}: {message}"));
                    continue;
                }
                _ => continue,
            };

            let local_open = {
                let map = self.inner.presence.lock().await;
                map.get(&share.id).cloned().unwrap_or_default()
            };
            let peer_open = {
                let map = self.inner.peer_statuses.lock().await;
                map.get(&peer_str)
                    .and_then(|s| s.open_files.get(&share.id))
                    .cloned()
                    .unwrap_or_default()
            };
            let live_open_file = if !local_open.is_empty() && local_open == peer_open {
                Some(local_open)
            } else {
                None
            };

            let mut index = load_sync_index(vault_path, &share.id);
            let mut index_dirty = false;
            let mut to_pull = Vec::new();
            let mut to_push = Vec::new();
            let mut remote_seen = HashSet::new();

            for rmeta in &remote_files {
                remote_seen.insert(rmeta.rel_path.clone());
                if live_open_file.as_deref() == Some(rmeta.rel_path.as_str()) {
                    continue;
                }
                let Some(lmeta) = local_map.get(&rmeta.rel_path) else {
                    // Missing locally: pull it.
                    to_pull.push(rmeta.clone());
                    continue;
                };
                if lmeta.blake3_hex == rmeta.blake3_hex {
                    // Both sides agree! Record synced_hash + common .base on BOTH sides.
                    if lmeta.synced_hash != lmeta.blake3_hex
                        || !base_file_path(vault_path, &share.id, &lmeta.rel_path).exists()
                    {
                        let abs = base.join(&lmeta.rel_path);
                        if let Ok(bytes) = fs::read(&abs) {
                            record_file_synced(
                                vault_path,
                                &share.id,
                                &lmeta.rel_path,
                                &abs,
                                &bytes,
                                lmeta.is_text,
                                &mut index,
                            );
                            index_dirty = true;
                        }
                    }
                    continue;
                }
                let local_unchanged =
                    !lmeta.synced_hash.is_empty() && lmeta.blake3_hex == lmeta.synced_hash;
                let remote_unchanged =
                    !rmeta.synced_hash.is_empty() && rmeta.blake3_hex == rmeta.synced_hash;

                if !local_unchanged && remote_unchanged {
                    // ONLY local modified since last sync -> push cleanly to peer!
                    to_push.push(lmeta.clone());
                } else {
                    // Either only remote modified, or both modified -> pull & fast-forward or 3-way merge.
                    to_pull.push(rmeta.clone());
                }
            }

            // Files that exist locally but are missing on remote -> push to remote!
            for lmeta in &local_manifest {
                if !remote_seen.contains(&lmeta.rel_path) {
                    to_push.push(lmeta.clone());
                }
            }

            if index_dirty {
                save_sync_index(vault_path, &share.id, &index);
            }

            // Push local-only changes / new local files
            if !to_push.is_empty() {
                let mut push_payload = Vec::new();
                for meta in to_push {
                    let abs = base.join(&meta.rel_path);
                    if let Ok(bytes) = fs::read(&abs) {
                        push_payload.push(SyncFileData {
                            rel_path: meta.rel_path.clone(),
                            content_b64: BASE64.encode(&bytes),
                            base_hash: meta.synced_hash.clone(),
                            is_text: meta.is_text,
                        });
                    }
                }
                if !push_payload.is_empty() {
                    if let Ok(SyncWireResponse::PushAck { updated, merged, .. }) =
                        Self::send_request(
                            &node,
                            peer_id,
                            &SyncWireRequest::PushFiles {
                                share_id: share.id.clone(),
                                files: push_payload,
                            },
                        )
                        .await
                    {
                        let mut idx = load_sync_index(vault_path, &share.id);
                        for p in updated.iter() {
                            let abs = base.join(p);
                            if let Ok(bytes) = fs::read(&abs) {
                                record_file_synced(
                                    vault_path,
                                    &share.id,
                                    p,
                                    &abs,
                                    &bytes,
                                    is_text_rel_path(p),
                                    &mut idx,
                                );
                            }
                            if !pushed_files.contains(p) {
                                pushed_files.push(p.clone());
                            }
                        }
                        for p in merged {
                            if !merged_files.contains(&p) {
                                merged_files.push(p);
                            }
                        }
                        save_sync_index(vault_path, &share.id, &idx);
                    }
                }
            }

            if to_pull.is_empty() {
                continue;
            }

            let pull_paths: Vec<String> = to_pull.iter().map(|m| m.rel_path.clone()).collect();
            let fetched = match Self::send_request(
                &node,
                peer_id,
                &SyncWireRequest::PullFiles {
                    share_id: share.id.clone(),
                    paths: pull_paths,
                },
            )
            .await
            {
                Ok(SyncWireResponse::Files { files }) => files,
                Ok(SyncWireResponse::Error { message }) => {
                    errors.push(format!("{peer_short}: {message}"));
                    continue;
                }
                Ok(_) => continue,
                Err(e) => {
                    errors.push(format!("{peer_short}: {e}"));
                    continue;
                }
            };

            let mut idx = load_sync_index(vault_path, &share.id);
            let mut push_back_merged = Vec::new();

            for f in fetched {
                let Ok(raw) = BASE64.decode(&f.content_b64) else {
                    continue;
                };
                let abs = base.join(&f.rel_path);
                if let Some(parent) = abs.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                if !abs.exists() {
                    if fs::write(&abs, &raw).is_ok() {
                        record_file_synced(
                            vault_path,
                            &share.id,
                            &f.rel_path,
                            &abs,
                            &raw,
                            f.is_text,
                            &mut idx,
                        );
                        updated_files.push(f.rel_path);
                    }
                    continue;
                }
                let Ok(local_bytes) = fs::read(&abs) else {
                    continue;
                };
                let local_hash = blake3::hash(&local_bytes).to_hex().to_string();
                let synced_hash = idx
                    .get(&f.rel_path)
                    .map(|e| e.synced_hash.clone())
                    .unwrap_or_default();

                // Clean fast-forward: only remote changed since last agreed sync hash.
                if !synced_hash.is_empty() && local_hash == synced_hash {
                    if fs::write(&abs, &raw).is_ok() {
                        record_file_synced(
                            vault_path,
                            &share.id,
                            &f.rel_path,
                            &abs,
                            &raw,
                            f.is_text,
                            &mut idx,
                        );
                        updated_files.push(f.rel_path);
                    }
                    continue;
                }

                if f.is_text {
                    if let (Ok(local_str), Ok(remote_str)) =
                        (String::from_utf8(local_bytes), String::from_utf8(raw))
                    {
                        if local_str != remote_str {
                            let merged = merge_text_intelligently(
                                vault_path,
                                &share.id,
                                &f.rel_path,
                                &local_str,
                                &remote_str,
                            );
                            if fs::write(&abs, merged.as_bytes()).is_ok() {
                                if merged == remote_str {
                                    record_file_synced(
                                        vault_path,
                                        &share.id,
                                        &f.rel_path,
                                        &abs,
                                        merged.as_bytes(),
                                        true,
                                        &mut idx,
                                    );
                                } else {
                                    write_base(vault_path, &share.id, &f.rel_path, &merged);
                                    push_back_merged.push(SyncFileData {
                                        rel_path: f.rel_path.clone(),
                                        content_b64: BASE64.encode(merged.as_bytes()),
                                        base_hash: synced_hash.clone(),
                                        is_text: true,
                                    });
                                }
                                merged_files.push(f.rel_path);
                            }
                            continue;
                        }
                        record_file_synced(
                            vault_path,
                            &share.id,
                            &f.rel_path,
                            &abs,
                            local_str.as_bytes(),
                            true,
                            &mut idx,
                        );
                    }
                    continue;
                }

                let path = Path::new(&f.rel_path);
                let stem = path
                    .file_stem()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| "file".to_string());
                let ext = path
                    .extension()
                    .map(|s| format!(".{}", s.to_string_lossy()))
                    .unwrap_or_default();
                let parent = path.parent().map(|p| p.to_path_buf()).unwrap_or_default();
                let conflict = parent.join(format!("conflict-{peer_short}-{stem}{ext}"));
                if fs::write(base.join(&conflict), raw).is_ok() {
                    conflict_files.push(conflict.to_string_lossy().replace('\\', "/"));
                }
            }

            if !push_back_merged.is_empty() {
                if let Ok(SyncWireResponse::PushAck { .. }) = Self::send_request(
                    &node,
                    peer_id,
                    &SyncWireRequest::PushFiles {
                        share_id: share.id.clone(),
                        files: push_back_merged.clone(),
                    },
                )
                .await
                {
                    for f in push_back_merged {
                        let abs = base.join(&f.rel_path);
                        if let Ok(bytes) = fs::read(&abs) {
                            record_file_synced(
                                vault_path,
                                &share.id,
                                &f.rel_path,
                                &abs,
                                &bytes,
                                true,
                                &mut idx,
                            );
                        }
                    }
                }
            }

            save_sync_index(vault_path, &share.id, &idx);
        }

        if !updated_files.is_empty()
            || !merged_files.is_empty()
            || !conflict_files.is_empty()
        {
            let _ = app.emit("vault-fs-changed", ());
        }

        Ok(CollabSyncResult {
            updated_files,
            merged_files,
            pushed_files,
            conflict_files,
            peers_contacted,
            errors,
        })
    }

    fn apply_join_accepted(
        &self,
        state: &mut CollabFileState,
        join: &OutgoingJoin,
        accepted: &SyncWireResponse,
    ) {
        let SyncWireResponse::JoinAccepted {
            share_id,
            share_name,
            scope,
            target_path,
            topic_id,
            owner_node_id,
            owner_name,
        } = accepted.clone()
        else {
            return;
        };
        if !state.shares.iter().any(|s| s.id == share_id) {
            state.shares.push(ShareEntry {
                id: share_id.clone(),
                name: share_name.clone(),
                scope,
                target_path,
                topic_id,
                owner_node_id: owner_node_id.clone(),
                owner_name: owner_name.clone(),
                share_media: true,
                peers: vec![SharePeerPermission {
                    node_id: owner_node_id.clone(),
                    name: if owner_name.is_empty() {
                        "Owner".to_string()
                    } else {
                        owner_name.clone()
                    },
                    role: "editor".to_string(),
                    allowed_paths: Vec::new(),
                }],
                local_root: String::new(),
                created_at: now_unix_secs(),
            });
        }
        if let Some(existing) = state.shares.iter_mut().find(|s| s.id == share_id) {
            if !existing.peers.iter().any(|p| p.node_id == owner_node_id) {
                existing.peers.push(SharePeerPermission {
                    node_id: owner_node_id.clone(),
                    name: "Owner".to_string(),
                    role: "editor".to_string(),
                    allowed_paths: Vec::new(),
                });
            }
        }
        if !state.trusted_devices.iter().any(|d| d.node_id == owner_node_id) {
            state.trusted_devices.push(TrustedDevice {
                node_id: owner_node_id.clone(),
                name: if owner_name.is_empty() {
                    "Owner".to_string()
                } else {
                    owner_name
                },
                avatar_id: String::new(),
                trusted_at: now_unix_secs(),
            });
        }
        if let Some(existing) = state
            .outgoing_joins
            .iter_mut()
            .find(|j| j.share_id == join.share_id)
        {
            if existing.status != "mounted" {
                existing.status = "accepted".to_string();
            }
            existing.last_error.clear();
        }
    }

    async fn poll_outgoing_joins(
        &self,
        app: &AppHandle,
        vault_path: &str,
        device_name: &str,
    ) -> Result<(), String> {
        let node = self.ensure_node(app).await?;
        let mut state = load_collab_file(vault_path)?;
        let waiting: Vec<OutgoingJoin> = state
            .outgoing_joins
            .iter()
            .filter(|j| j.status == "waiting" || j.status == "accepted")
            .cloned()
            .collect();
        if waiting.is_empty() {
            return Ok(());
        }
        let mut changed = false;
        for join in waiting {
            let Ok(owner) = join.owner_node_id.parse::<EndpointId>() else {
                continue;
            };
            let req = SyncWireRequest::JoinRequest {
                share_id: join.share_id.clone(),
                requester_node_id: node.node_id_str.clone(),
                requester_name: device_name.to_string(),
            };
            let resp = match Self::send_request(&node, owner, &req).await {
                Ok(r) => r,
                Err(e) => {
                    if let Some(existing) = state
                        .outgoing_joins
                        .iter_mut()
                        .find(|j| j.share_id == join.share_id)
                    {
                        existing.last_error = e;
                        changed = true;
                    }
                    continue;
                }
            };
            let resp = if matches!(
                resp,
                SyncWireResponse::JoinPending { .. } | SyncWireResponse::Error { .. }
            ) {
                let status_req = SyncWireRequest::JoinStatus {
                    share_id: join.share_id.clone(),
                    requester_node_id: node.node_id_str.clone(),
                };
                match Self::send_request(&node, owner, &status_req).await {
                    Ok(status @ SyncWireResponse::JoinAccepted { .. }) => status,
                    _ => resp,
                }
            } else {
                resp
            };
            match resp {
                SyncWireResponse::JoinAccepted { .. } => {
                    self.apply_join_accepted(&mut state, &join, &resp);
                    if join.status != "accepted" {
                        changed = true;
                    }
                }
                SyncWireResponse::JoinRejected => {
                    if let Some(existing) = state
                        .outgoing_joins
                        .iter_mut()
                        .find(|j| j.share_id == join.share_id)
                    {
                        existing.status = "rejected".to_string();
                        existing.last_error.clear();
                        changed = true;
                    }
                }
                SyncWireResponse::JoinPending { pairing_code } => {
                    if let Some(existing) = state
                        .outgoing_joins
                        .iter_mut()
                        .find(|j| j.share_id == join.share_id)
                    {
                        if existing.pairing_code != pairing_code {
                            existing.pairing_code = pairing_code;
                            changed = true;
                        }
                        if !existing.last_error.is_empty() {
                            existing.last_error.clear();
                            changed = true;
                        }
                    }
                }
                SyncWireResponse::Error { message } => {
                    if let Some(existing) = state
                        .outgoing_joins
                        .iter_mut()
                        .find(|j| j.share_id == join.share_id)
                    {
                        existing.last_error = message;
                        changed = true;
                    }
                }
                _ => {}
            }
        }
        if changed {
            save_collab_file(vault_path, &state)?;
            self.emit_state(app, vault_path).await;
        }
        Ok(())
    }

    async fn broadcast_presence(
        &self,
        app: &AppHandle,
        vault_path: &str,
        share_id: &str,
        rel_path: &str,
    ) {
        let Ok(state) = load_collab_file(vault_path) else {
            return;
        };
        let Some(share) = state.shares.iter().find(|s| s.id == share_id) else {
            return;
        };
        let Ok(node) = self.ensure_node(app).await else {
            return;
        };
        let dev_name = {
            let n = self.inner.local_device_name.read().await.clone();
            if n.is_empty() {
                node.node_id_str[..6.min(node.node_id_str.len())].to_string()
            } else {
                n
            }
        };
        let msg = GossipMessage::Presence {
            share_id: share_id.to_string(),
            rel_path: rel_path.to_string(),
            sender_id: node.node_id_str.clone(),
            sender_name: dev_name,
        };
        self.broadcast_live_message(app, share, msg).await;
    }

    fn start_background_loop(&self, app: AppHandle) {
        if self.inner.loop_started.swap(true, Ordering::SeqCst) {
            return;
        }
        let engine = self.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(5)).await;
                let Some(vault_path) = engine.inner.active_vault.read().await.clone() else {
                    continue;
                };
                let dev_name = {
                    let n = engine.inner.local_device_name.read().await.clone();
                    if n.is_empty() {
                        "Peer".to_string()
                    } else {
                        n
                    }
                };
                let _ = engine
                    .poll_outgoing_joins(&app, &vault_path, &dev_name)
                    .await;

                // 1. Ping all trusted & share peers concurrently and exchange scoped open-file info.
                engine.ping_all_peers(&app, &vault_path).await;

                // 2. Sync shares concurrently with online peers (never blocking across shares).
                let state = load_collab_file(&vault_path).unwrap_or_default();
                let mut sync_handles = Vec::new();
                for share in state.shares {
                    let eng = engine.clone();
                    let a = app.clone();
                    let vp = vault_path.clone();
                    let sid = share.id.clone();
                    let sname = share.name.clone();
                    sync_handles.push(tokio::spawn(async move {
                        let res = eng.sync_share_internal(&a, &vp, &sid).await;
                        (sid, sname, res)
                    }));
                }
                for h in sync_handles {
                    if let Ok((share_id, share_name, Ok(result))) = h.await {
                        if !result.errors.is_empty()
                            || !result.updated_files.is_empty()
                            || !result.merged_files.is_empty()
                            || !result.pushed_files.is_empty()
                            || !result.conflict_files.is_empty()
                        {
                            let _ = app.emit(
                                "collab-sync-result",
                                serde_json::json!({
                                    "shareId": share_id,
                                    "shareName": share_name,
                                    "updatedFiles": result.updated_files,
                                    "mergedFiles": result.merged_files,
                                    "pushedFiles": result.pushed_files,
                                    "conflictFiles": result.conflict_files,
                                    "peersContacted": result.peers_contacted,
                                    "errors": result.errors,
                                }),
                            );
                        }
                    }
                }

                let presence: Vec<(String, String)> = {
                    let map = engine.inner.presence.lock().await;
                    map.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
                };
                for (share_id, rel_path) in presence {
                    engine
                        .broadcast_presence(&app, &vault_path, &share_id, &rel_path)
                        .await;
                }
                let _ = app.emit("collab-heartbeat", now_unix_secs());
            }
        });
    }
}

// ---------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn collab_get_state(
    app: AppHandle,
    engine: State<'_, CollabEngine>,
    vault_path: String,
    device_name: Option<String>,
    avatar_id: Option<String>,
) -> Result<CollabStateResponse, String> {
    *engine.inner.active_vault.write().await = Some(vault_path.clone());
    if let Some(name) = device_name {
        if !name.trim().is_empty() {
            *engine.inner.local_device_name.write().await = name.trim().to_string();
        }
    }
    if let Some(avatar) = avatar_id {
        if !avatar.trim().is_empty() {
            *engine.inner.local_avatar_id.write().await = avatar.trim().to_string();
        }
    }
    let node = engine.ensure_node(&app).await?;
    let file_state = load_collab_file(&vault_path)?;
    for share in &file_state.shares {
        let _ = engine.ensure_topic_sender(&app, share).await;
    }
    engine.start_background_loop(app.clone());
    engine.state_response_full(&vault_path, &node.node_id_str).await
}

#[tauri::command]
pub async fn collab_save_share(
    app: AppHandle,
    engine: State<'_, CollabEngine>,
    vault_path: String,
    mut share: ShareEntry,
) -> Result<CollabStateResponse, String> {
    *engine.inner.active_vault.write().await = Some(vault_path.clone());
    let node = engine.ensure_node(&app).await?;
    if share.owner_node_id.is_empty() {
        share.owner_node_id = node.node_id_str.clone();
    }
    if share.owner_name.is_empty() {
        let dev = engine.inner.local_device_name.read().await.clone();
        if !dev.is_empty() {
            share.owner_name = dev;
        }
    }
    if share.topic_id.is_empty() {
        share.topic_id = deterministic_topic_hex(&format!(
            "{}:{}:{}:{}",
            share.owner_node_id,
            share.id,
            share.target_path,
            now_unix_secs()
        ));
    }
    if share.created_at == 0 {
        share.created_at = now_unix_secs();
    }

    let mut file_state = load_collab_file(&vault_path)?;
    let mut removed_peers: Vec<String> = Vec::new();
    if let Some(existing) = file_state.shares.iter_mut().find(|s| s.id == share.id) {
        if existing.owner_node_id != node.node_id_str {
            return Err("Only the share owner can edit permissions".to_string());
        }
        for old_p in &existing.peers {
            if !share.peers.iter().any(|p| p.node_id == old_p.node_id) {
                removed_peers.push(old_p.node_id.clone());
            }
        }
        *existing = share.clone();
    } else {
        file_state.shares.push(share.clone());
    }
    save_collab_file(&vault_path, &file_state)?;
    if !removed_peers.is_empty() {
        {
            let mut joined = engine.inner.joined_topic_peers.lock().await;
            if let Some(set) = joined.get_mut(&share.topic_id) {
                for pid in &removed_peers {
                    if let Ok(ep) = pid.parse::<EndpointId>() {
                        set.remove(&ep);
                    }
                }
            }
        }
        {
            let mut neighbors = engine.inner.gossip_neighbors.lock().await;
            if let Some(set) = neighbors.get_mut(&share.topic_id) {
                for pid in &removed_peers {
                    if let Ok(ep) = pid.parse::<EndpointId>() {
                        set.remove(&ep);
                    }
                }
            }
        }
        for pid in removed_peers {
            if let Ok(ep) = pid.parse::<EndpointId>() {
                let n = node.clone();
                let req = SyncWireRequest::ShareRevoked {
                    share_id: share.id.clone(),
                    owner_node_id: node.node_id_str.clone(),
                };
                tokio::spawn(async move {
                    let _ = CollabEngine::send_request(&n, ep, &req).await;
                });
            }
        }
    }
    let _ = engine.ensure_topic_sender(&app, &share).await;
    let resp = engine.state_response_full(&vault_path, &node.node_id_str).await?;
    let _ = app.emit("collab-state-changed", &resp);
    Ok(resp)
}

#[tauri::command]
pub async fn collab_delete_share(
    app: AppHandle,
    engine: State<'_, CollabEngine>,
    vault_path: String,
    share_id: String,
) -> Result<CollabStateResponse, String> {
    let node = engine.ensure_node(&app).await?;
    let mut file_state = load_collab_file(&vault_path)?;
    file_state.shares.retain(|s| s.id != share_id);
    file_state.pending_requests.retain(|r| r.share_id != share_id);
    file_state.outgoing_joins.retain(|j| j.share_id != share_id);
    save_collab_file(&vault_path, &file_state)?;
    let resp = engine.state_response_full(&vault_path, &node.node_id_str).await?;
    let _ = app.emit("collab-state-changed", &resp);
    Ok(resp)
}

#[tauri::command]
pub async fn collab_request_join(
    app: AppHandle,
    engine: State<'_, CollabEngine>,
    vault_path: String,
    invite: String,
    device_name: Option<String>,
) -> Result<CollabStateResponse, String> {
    *engine.inner.active_vault.write().await = Some(vault_path.clone());
    if let Some(ref name) = device_name {
        if !name.trim().is_empty() {
            *engine.inner.local_device_name.write().await = name.trim().to_string();
        }
    }
    let node = engine.ensure_node(&app).await?;
    let trimmed = invite.trim();

    let payload: InvitePayload = if let Some(rest) = trimmed.strip_prefix("riddlenote://invite") {
        let encoded = rest
            .trim_start_matches('?')
            .split('&')
            .find_map(|kv| kv.strip_prefix("payload="))
            .ok_or_else(|| "Invite link missing payload".to_string())?;
        let raw = URL_SAFE_NO_PAD
            .decode(encoded)
            .map_err(|e| format!("Invalid invite payload: {e}"))?;
        serde_json::from_slice(&raw).map_err(|e| format!("Invalid invite JSON: {e}"))?
    } else if trimmed.starts_with('{') {
        serde_json::from_str(trimmed).map_err(|e| format!("Invalid invite JSON: {e}"))?
    } else {
        let peer_id: EndpointId = trimmed
            .parse()
            .map_err(|_| "Enter a valid riddlenote:// link, invite JSON, or iroh key".to_string())?;
        InvitePayload {
            id: format!("peer-{}", &peer_id.to_string()[..8.min(peer_id.to_string().len())]),
            name: "Shared Vault".to_string(),
            scope: ShareScope::Vault,
            target_path: String::new(),
            topic_id: deterministic_topic_hex(&format!("vault-peer:{}", peer_id)),
            owner_node_id: peer_id.to_string(),
            owner_name: String::new(),
            share_media: true,
        }
    };

    let code = pairing_code(&payload.id, &payload.owner_node_id, &node.node_id_str);
    let mut file_state = load_collab_file(&vault_path)?;
    if let Some(existing) = file_state
        .outgoing_joins
        .iter_mut()
        .find(|j| j.share_id == payload.id)
    {
        existing.pairing_code = code.clone();
        if existing.status != "mounted" {
            existing.status = "waiting".to_string();
        }
    } else {
        file_state.outgoing_joins.push(OutgoingJoin {
            share_id: payload.id.clone(),
            share_name: payload.name.clone(),
            scope: payload.scope.clone(),
            target_path: payload.target_path.clone(),
            topic_id: payload.topic_id.clone(),
            owner_node_id: payload.owner_node_id.clone(),
            owner_name: payload.owner_name.clone(),
            pairing_code: code,
            status: "waiting".to_string(),
            local_path: String::new(),
            last_error: String::new(),
            created_at: now_unix_secs(),
        });
    }
    save_collab_file(&vault_path, &file_state)?;
    let resp = engine.state_response_full(&vault_path, &node.node_id_str).await?;
    let _ = app.emit("collab-state-changed", &resp);
    drop(resp);

    let requester_name = device_name
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| "Peer".to_string());
    if let Ok(owner) = payload.owner_node_id.parse::<EndpointId>() {
        let req = SyncWireRequest::JoinRequest {
            share_id: payload.id.clone(),
            requester_node_id: node.node_id_str.clone(),
            requester_name,
        };
        let _ = CollabEngine::send_request(&node, owner, &req).await;
    }

    engine.state_response_full(&vault_path, &node.node_id_str).await
}

#[tauri::command]
pub async fn collab_join_status(
    app: AppHandle,
    engine: State<'_, CollabEngine>,
    vault_path: String,
    device_name: Option<String>,
) -> Result<CollabStateResponse, String> {
    *engine.inner.active_vault.write().await = Some(vault_path.clone());
    if let Some(ref name) = device_name {
        if !name.trim().is_empty() {
            *engine.inner.local_device_name.write().await = name.trim().to_string();
        }
    }
    engine
        .poll_outgoing_joins(&app, &vault_path, device_name.as_deref().unwrap_or("Peer"))
        .await?;
    let node = engine.ensure_node(&app).await?;
    engine.state_response_full(&vault_path, &node.node_id_str).await
}

#[tauri::command]
pub async fn collab_respond_join(
    app: AppHandle,
    engine: State<'_, CollabEngine>,
    vault_path: String,
    request_id: String,
    accept: boolean_alias,
) -> Result<CollabStateResponse, String> {
    let accept: bool = accept;
    let node = engine.ensure_node(&app).await?;
    let mut state = load_collab_file(&vault_path)?;
    let Some(request) = state.pending_requests.iter_mut().find(|r| r.id == request_id) else {
        return Err("Join request not found".to_string());
    };
    request.status = if accept { "accepted" } else { "rejected" }.to_string();
    let requester = request.requester_node_id.clone();
    let requester_name = request.requester_name.clone();
    let share_id = request.share_id.clone();
    if accept {
        if let Some(share) = state.shares.iter_mut().find(|s| s.id == share_id) {
            if !share.peers.iter().any(|p| p.node_id == requester) {
                share.peers.push(SharePeerPermission {
                    node_id: requester.clone(),
                    name: requester_name.clone(),
                    role: "editor".to_string(),
                    allowed_paths: Vec::new(),
                });
            }
        }
        if !state.trusted_devices.iter().any(|d| d.node_id == requester) {
            state.trusted_devices.push(TrustedDevice {
                node_id: requester.clone(),
                name: requester_name,
                avatar_id: String::new(),
                trusted_at: now_unix_secs(),
            });
        }
    }
    if !accept {
        state.pending_requests.retain(|r| r.id != request_id);
    }
    save_collab_file(&vault_path, &state)?;
    if accept {
        if let Some(share) = state.shares.iter().find(|s| s.id == share_id).cloned() {
            // Join the new peer into the gossip topic mesh right away!
            let _ = engine.ensure_topic_sender(&app, &share).await;
            if let Ok(requester_ep) = requester.parse::<EndpointId>() {
                let push_node = node.clone();
                let owner_node_id = node.node_id_str.clone();
                tokio::spawn(async move {
                    let notify = SyncWireRequest::JoinNotify {
                        share_id: share.id,
                        share_name: share.name,
                        scope: share.scope,
                        target_path: share.target_path,
                        topic_id: share.topic_id,
                        owner_node_id,
                        owner_name: share.owner_name,
                    };
                    let _ = CollabEngine::send_request(&push_node, requester_ep, &notify).await;
                });
            }
        }
        engine.ping_all_peers(&app, &vault_path).await;
    }
    let resp = engine.state_response_full(&vault_path, &node.node_id_str).await?;
    let _ = app.emit("collab-state-changed", &resp);
    Ok(resp)
}

#[allow(non_camel_case_types)]
type boolean_alias = bool;

#[tauri::command]
pub async fn collab_mount_share(
    app: AppHandle,
    engine: State<'_, CollabEngine>,
    vault_path: String,
    share_id: String,
    local_path: String,
    supersede_share_ids: Option<Vec<String>>,
) -> Result<CollabStateResponse, String> {
    *engine.inner.active_vault.write().await = Some(vault_path.clone());
    let node = engine.ensure_node(&app).await?;
    let clean = clean_rel(&local_path);
    let mut state = load_collab_file(&vault_path)?;
    if let Some(sup_ids) = supersede_share_ids.as_ref() {
        if !sup_ids.is_empty() {
            state
                .shares
                .retain(|s| s.id == share_id || !sup_ids.iter().any(|id| id == &s.id));
            state
                .outgoing_joins
                .retain(|j| j.share_id == share_id || !sup_ids.iter().any(|id| id == &j.share_id));
        }
    }
    let share_copy = if let Some(share) = state.shares.iter_mut().find(|s| s.id == share_id) {
        if share.scope == ShareScope::Folder && clean.is_empty() {
            return Err("Choose a folder inside the vault".to_string());
        }
        if !clean.is_empty() {
            let abs = PathBuf::from(&vault_path).join(&clean);
            fs::create_dir_all(&abs).map_err(|e| e.to_string())?;
        }
        share.local_root = clean.clone();
        share.clone()
    } else {
        return Err("Share not found".to_string());
    };
    if let Some(join) = state.outgoing_joins.iter_mut().find(|j| j.share_id == share_id) {
        join.local_path = clean;
        join.status = "mounted".to_string();
    }
    save_collab_file(&vault_path, &state)?;
    let _ = engine.ensure_topic_sender(&app, &share_copy).await;

    // Immediately trigger initial sync in the background right after mounting.
    let eng = (*engine).clone();
    let a = app.clone();
    let vp = vault_path.clone();
    let sid = share_id.clone();
    let sname = share_copy.name.clone();
    tokio::spawn(async move {
        eng.ping_all_peers(&a, &vp).await;
        if let Ok(result) = eng.sync_share_internal(&a, &vp, &sid).await {
            let _ = a.emit(
                "collab-sync-result",
                serde_json::json!({
                    "shareId": sid,
                    "shareName": sname,
                    "updatedFiles": result.updated_files,
                    "mergedFiles": result.merged_files,
                    "pushedFiles": result.pushed_files,
                    "conflictFiles": result.conflict_files,
                    "peersContacted": result.peers_contacted,
                    "errors": result.errors,
                }),
            );
        }
    });

    let resp = engine.state_response_full(&vault_path, &node.node_id_str).await?;
    let _ = app.emit("collab-state-changed", &resp);
    Ok(resp)
}

#[tauri::command]
pub async fn collab_set_open_file(
    app: AppHandle,
    engine: State<'_, CollabEngine>,
    vault_path: String,
    rel_path: String,
) -> Result<(), String> {
    *engine.inner.active_vault.write().await = Some(vault_path.clone());
    let node = engine.ensure_node(&app).await?;
    let state = load_collab_file(&vault_path)?;
    let prev_shares: Vec<String> = {
        let presence = engine.inner.presence.lock().await;
        presence.keys().cloned().collect()
    };
    let mut active_shares: Vec<(String, String)> = Vec::new();
    {
        let mut presence = engine.inner.presence.lock().await;
        presence.clear();
        if !rel_path.is_empty() {
            for share in &state.shares {
                if share.owner_node_id != node.node_id_str
                    && share.local_root.trim().is_empty()
                {
                    continue;
                }
                let root = local_root_for_share(share, &node.node_id_str);
                let inside = match share.scope {
                    ShareScope::Vault => true,
                    ShareScope::Folder => {
                        rel_path == root || rel_path.starts_with(&format!("{root}/"))
                    }
                    ShareScope::File => {
                        let target = clean_rel(&share.target_path);
                        rel_path == target
                            || (!root.is_empty() && rel_path == format!("{root}/{target}"))
                    }
                };
                if inside {
                    let share_rel = if share.scope == ShareScope::File {
                        clean_rel(&share.target_path)
                    } else if root.is_empty() {
                        rel_path.clone()
                    } else {
                        rel_path
                            .strip_prefix(&format!("{root}/"))
                            .unwrap_or(&rel_path)
                            .to_string()
                    };
                    presence.insert(share.id.clone(), share_rel.clone());
                    active_shares.push((share.id.clone(), share_rel));
                }
            }
        }
    }
    for old_sid in prev_shares {
        if !active_shares.iter().any(|(sid, _)| sid == &old_sid) {
            engine
                .broadcast_presence(&app, &vault_path, &old_sid, "")
                .await;
        }
    }
    for (share_id, rel) in active_shares {
        engine
            .broadcast_presence(&app, &vault_path, &share_id, &rel)
            .await;
    }
    Ok(())
}

#[tauri::command]
pub async fn collab_open_doc(
    app: AppHandle,
    engine: State<'_, CollabEngine>,
    vault_path: String,
    share_id: String,
    share_rel_path: String,
    seed_content: String,
) -> Result<CollabDocInit, String> {
    let clean_p = clean_rel(&share_rel_path);
    let node = engine.ensure_node(&app).await?;
    let file_state = load_collab_file(&vault_path)?;
    let share = file_state.shares.iter().find(|s| s.id == share_id).cloned();
    if let Some(ref s) = share {
        let _ = engine.ensure_topic_sender(&app, s).await;
    }

    // Check if an online peer already holds a live CRDT Doc for this file so we inherit identical IDs.
    let mut remote_updates: Vec<Vec<u8>> = Vec::new();
    if let Some(ref s) = share {
        let peers = CollabEngine::peer_ids_for_share(s, &node.node_id_str);
        let my_sv = {
            let docs = engine.inner.docs.lock().await;
            let key = (vault_path.clone(), share_id.clone(), clean_p.clone());
            docs.get(&key)
                .map(|d| d.transact().state_vector().encode_v1())
                .unwrap_or_else(|| StateVector::default().encode_v1())
        };
        let req = SyncWireRequest::CollabDocSync {
            share_id: share_id.clone(),
            rel_path: clean_p.clone(),
            state_vector_b64: BASE64.encode(my_sv),
        };
        for peer in peers {
            if let Ok(SyncWireResponse::CollabDocState {
                has_doc: true,
                update_b64,
                ..
            }) = CollabEngine::send_request(&node, peer, &req).await
            {
                if let Ok(bytes) = BASE64.decode(&update_b64) {
                    if !bytes.is_empty() {
                        remote_updates.push(bytes);
                    }
                }
            }
        }
    }

    let mut docs = engine.inner.docs.lock().await;
    let key = (vault_path.clone(), share_id.clone(), clean_p.clone());
    let has_local = docs.contains_key(&key);
    let doc = docs
        .entry(key)
        .or_insert_with(|| Doc::with_client_id(seed_client_id(&share_id, &clean_p)));

    if !remote_updates.is_empty() {
        for bytes in remote_updates {
            if let Ok(u) = Update::decode_v1(&bytes) {
                let mut txn = doc.transact_mut();
                let _ = txn.apply_update(u);
            }
        }
    } else if !has_local && !seed_content.is_empty() {
        let txt = doc.get_or_insert_text("content");
        let existing_len = {
            let txn = doc.transact();
            txt.get_string(&txn).len()
        };
        if existing_len == 0 {
            let mut txn = doc.transact_mut();
            txt.insert(&mut txn, 0, &seed_content);
        }
    }

    let txn = doc.transact();
    let sv = txn.state_vector();
    let update = txn.encode_state_as_update_v1(&StateVector::default());
    Ok(CollabDocInit {
        state_vector_b64: BASE64.encode(sv.encode_v1()),
        update_b64: BASE64.encode(update),
    })
}

#[tauri::command]
pub async fn collab_send_doc_update(
    app: AppHandle,
    engine: State<'_, CollabEngine>,
    vault_path: String,
    rel_path: String,
    share_id: String,
    update_b64: String,
) -> Result<(), String> {
    let clean_p = clean_rel(&rel_path);
    if let Ok(bytes) = BASE64.decode(&update_b64) {
        let _ = engine
            .apply_yrs_update_to_doc(&vault_path, &share_id, &clean_p, &bytes)
            .await;
    }

    let file_state = load_collab_file(&vault_path)?;
    let Some(share) = file_state.shares.iter().find(|s| s.id == share_id) else {
        return Ok(());
    };
    let node = engine.ensure_node(&app).await?;
    let msg = GossipMessage::DocUpdate {
        share_id,
        rel_path: clean_p,
        sender_id: node.node_id_str.clone(),
        update_b64,
    };
    engine.broadcast_live_message(&app, share, msg).await;
    Ok(())
}

#[tauri::command]
pub async fn collab_send_awareness(
    app: AppHandle,
    engine: State<'_, CollabEngine>,
    vault_path: String,
    rel_path: String,
    share_id: String,
    update_b64: String,
) -> Result<(), String> {
    let clean_p = clean_rel(&rel_path);
    let file_state = load_collab_file(&vault_path)?;
    let Some(share) = file_state.shares.iter().find(|s| s.id == share_id) else {
        return Ok(());
    };
    let node = engine.ensure_node(&app).await?;
    let msg = GossipMessage::Awareness {
        share_id,
        rel_path: clean_p,
        sender_id: node.node_id_str.clone(),
        update_b64,
    };
    engine.broadcast_live_message(&app, share, msg).await;
    Ok(())
}

#[tauri::command]
pub async fn collab_sync_now(
    app: AppHandle,
    engine: State<'_, CollabEngine>,
    vault_path: String,
    share_id: String,
) -> Result<CollabSyncResult, String> {
    engine.ping_all_peers(&app, &vault_path).await;
    engine.sync_share_internal(&app, &vault_path, &share_id).await
}

#[tauri::command]
pub async fn collab_push_share_to_peer(
    app: AppHandle,
    engine: State<'_, CollabEngine>,
    vault_path: String,
    share_id: String,
    peer_node_id: String,
    device_name: Option<String>,
    avatar_id: Option<String>,
) -> Result<CollabStateResponse, String> {
    *engine.inner.active_vault.write().await = Some(vault_path.clone());
    if let Some(ref name) = device_name {
        if !name.trim().is_empty() {
            *engine.inner.local_device_name.write().await = name.trim().to_string();
        }
    }
    if let Some(ref avatar) = avatar_id {
        if !avatar.trim().is_empty() {
            *engine.inner.local_avatar_id.write().await = avatar.trim().to_string();
        }
    }
    let node = engine.ensure_node(&app).await?;
    let mut state = load_collab_file(&vault_path)?;
    let Some(trusted_dev) = state
        .trusted_devices
        .iter()
        .find(|d| d.node_id == peer_node_id)
        .cloned()
    else {
        return Err("Device is not in trusted devices".to_string());
    };
    let share_copy = {
        let Some(share) = state.shares.iter_mut().find(|s| s.id == share_id) else {
            return Err("Share not found".to_string());
        };
        if !share.peers.iter().any(|p| p.node_id == peer_node_id) {
            share.peers.push(SharePeerPermission {
                node_id: peer_node_id.clone(),
                name: trusted_dev.name.clone(),
                role: "editor".to_string(),
                allowed_paths: Vec::new(),
            });
        }
        share.clone()
    };
    save_collab_file(&vault_path, &state)?;
    let _ = engine.ensure_topic_sender(&app, &share_copy).await;

    let my_name = engine.inner.local_device_name.read().await.clone();
    let my_avatar = engine.inner.local_avatar_id.read().await.clone();
    if let Ok(ep) = peer_node_id.parse::<EndpointId>() {
        let offer = DirectShareOffer {
            id: format!("offer-{}-{}", share_copy.id, now_unix_secs()),
            share_id: share_copy.id.clone(),
            share_name: share_copy.name.clone(),
            scope: share_copy.scope.clone(),
            target_path: share_copy.target_path.clone(),
            topic_id: share_copy.topic_id.clone(),
            owner_node_id: node.node_id_str.clone(),
            owner_name: if my_name.is_empty() {
                share_copy.owner_name.clone()
            } else {
                my_name
            },
            owner_avatar_id: my_avatar,
            share_media: share_copy.share_media,
            status: "pending".to_string(),
            created_at: now_unix_secs(),
        };
        let n = node.clone();
        tokio::spawn(async move {
            let _ = CollabEngine::send_request(
                &n,
                ep,
                &SyncWireRequest::ShareOffer { offer },
            )
            .await;
        });
    }

    let resp = engine.state_response_full(&vault_path, &node.node_id_str).await?;
    let _ = app.emit("collab-state-changed", &resp);
    Ok(resp)
}

#[tauri::command]
pub async fn collab_respond_share_offer(
    app: AppHandle,
    engine: State<'_, CollabEngine>,
    vault_path: String,
    offer_id: String,
    accept: bool,
    local_path: Option<String>,
    supersede_share_ids: Option<Vec<String>>,
) -> Result<CollabStateResponse, String> {
    *engine.inner.active_vault.write().await = Some(vault_path.clone());
    let node = engine.ensure_node(&app).await?;
    let mut state = load_collab_file(&vault_path)?;
    let Some(idx) = state.incoming_offers.iter().position(|o| o.id == offer_id) else {
        return Err("Share offer not found".to_string());
    };
    let offer = state.incoming_offers[idx].clone();
    if accept {
        let mount_rel = match offer.scope {
            ShareScope::Vault => local_path.map(|p| clean_rel(&p)).unwrap_or_default(),
            ShareScope::Folder | ShareScope::File => local_path
                .map(|p| clean_rel(&p))
                .filter(|p| !p.is_empty())
                .unwrap_or_else(|| clean_rel(&offer.target_path)),
        };
        if !mount_rel.is_empty() && offer.scope != ShareScope::File {
            let abs = PathBuf::from(&vault_path).join(&mount_rel);
            let _ = fs::create_dir_all(&abs);
        }
        if let Some(sup_ids) = supersede_share_ids.as_ref() {
            if !sup_ids.is_empty() {
                state
                    .shares
                    .retain(|s| s.id == offer.share_id || !sup_ids.iter().any(|id| id == &s.id));
                state.outgoing_joins.retain(|j| {
                    j.share_id == offer.share_id || !sup_ids.iter().any(|id| id == &j.share_id)
                });
            }
        }
        if !state.shares.iter().any(|s| s.id == offer.share_id) {
            state.shares.push(ShareEntry {
                id: offer.share_id.clone(),
                name: offer.share_name.clone(),
                scope: offer.scope.clone(),
                target_path: offer.target_path.clone(),
                topic_id: offer.topic_id.clone(),
                owner_node_id: offer.owner_node_id.clone(),
                owner_name: offer.owner_name.clone(),
                share_media: offer.share_media,
                peers: vec![SharePeerPermission {
                    node_id: offer.owner_node_id.clone(),
                    name: if offer.owner_name.is_empty() {
                        "Owner".to_string()
                    } else {
                        offer.owner_name.clone()
                    },
                    role: "editor".to_string(),
                    allowed_paths: Vec::new(),
                }],
                local_root: mount_rel,
                created_at: now_unix_secs(),
            });
        }
        state.incoming_offers[idx].status = "accepted".to_string();
    } else {
        state.incoming_offers[idx].status = "dismissed".to_string();
    }
    save_collab_file(&vault_path, &state)?;

    if accept {
        if let Some(share) = state.shares.iter().find(|s| s.id == offer.share_id).cloned() {
            let _ = engine.ensure_topic_sender(&app, &share).await;
            let eng = (*engine).clone();
            let a = app.clone();
            let vp = vault_path.clone();
            let sid = share.id.clone();
            let sname = share.name.clone();
            tokio::spawn(async move {
                eng.ping_all_peers(&a, &vp).await;
                if let Ok(result) = eng.sync_share_internal(&a, &vp, &sid).await {
                    let _ = a.emit(
                        "collab-sync-result",
                        serde_json::json!({
                            "shareId": sid,
                            "shareName": sname,
                            "updatedFiles": result.updated_files,
                            "mergedFiles": result.merged_files,
                            "pushedFiles": result.pushed_files,
                            "conflictFiles": result.conflict_files,
                            "peersContacted": result.peers_contacted,
                            "errors": result.errors,
                        }),
                    );
                }
            });
        }
    }

    let resp = engine.state_response_full(&vault_path, &node.node_id_str).await?;
    let _ = app.emit("collab-state-changed", &resp);
    Ok(resp)
}

#[tauri::command]
pub async fn collab_remove_trusted_device(
    app: AppHandle,
    engine: State<'_, CollabEngine>,
    vault_path: String,
    peer_node_id: String,
) -> Result<CollabStateResponse, String> {
    let node = engine.ensure_node(&app).await?;
    let mut state = load_collab_file(&vault_path)?;
    state.trusted_devices.retain(|d| d.node_id != peer_node_id);
    save_collab_file(&vault_path, &state)?;
    let resp = engine.state_response_full(&vault_path, &node.node_id_str).await?;
    let _ = app.emit("collab-state-changed", &resp);
    Ok(resp)
}

#[cfg(test)]
mod merge_tests {
    use super::merge3;

    #[test]
    fn takes_remote_when_local_unchanged() {
        let base = "a\nb\nc";
        assert_eq!(merge3(base, base, "a\nB\nc"), "a\nB\nc");
    }

    #[test]
    fn merges_non_overlapping_edits() {
        let base = "one\ntwo\nthree\nfour";
        let local = "ONE\ntwo\nthree\nfour";
        let remote = "one\ntwo\nthree\nFOUR";
        assert_eq!(merge3(base, local, remote), "ONE\ntwo\nthree\nFOUR");
    }

    #[test]
    fn keeps_both_sides_on_conflict() {
        let base = "a\nb\nc";
        let local = "a\nlocal\nc";
        let remote = "a\nremote\nc";
        let merged = merge3(base, local, remote);
        assert!(merged.contains("local"), "{merged}");
        assert!(merged.contains("remote"), "{merged}");
    }

    #[test]
    fn appends_new_lines() {
        let base = "a\nb";
        assert_eq!(merge3(base, base, "a\nb\nc\nd"), "a\nb\nc\nd");
    }

    #[test]
    fn handles_deletions_and_insertions() {
        let base = "1\n2\n3\n4\n5";
        let local = "1\n3\n4\n5";
        let remote = "1\n2\n3\n4\n5\n6";
        assert_eq!(merge3(base, local, remote), "1\n3\n4\n5\n6");
    }

    #[test]
    fn seed_client_id_fits_53_bits() {
        use yrs::{Doc, GetString, Text, Transact};
        for path in ["note.md", "folder/sub/doc.md", "a.md", "b.md"] {
            let cid = super::seed_client_id("share-1", path);
            assert_eq!(cid & (u64::MAX << 53), 0);
            assert_ne!(cid, 0);
            let doc = Doc::with_client_id(cid);
            let text = doc.get_or_insert_text("content");
            let mut txn = doc.transact_mut();
            text.insert(&mut txn, 0, "hello");
            assert_eq!(text.get_string(&txn), "hello");
        }
    }
}
