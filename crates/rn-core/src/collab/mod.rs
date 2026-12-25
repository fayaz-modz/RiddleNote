pub mod crdt;
pub mod db_sync;
pub(crate) mod doc_registry;
pub mod docs_sync;
pub mod host;
pub mod json_crdt;
pub mod paths;
pub mod reconcile;
pub mod scheduler;
pub mod store;
pub(crate) mod tombstones;
pub mod types;
mod commands;
mod commands_peers;
mod sync_loop;
mod transport;
mod wire;

pub use commands::*;
pub use commands_peers::*;
pub use db_sync::notify_db_ops;
pub use paths::*;
pub use store::*;
pub use types::*;


use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::sync::Arc;

use self::host::CollabHost;
use std::time::{SystemTime, UNIX_EPOCH};

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use futures_lite::StreamExt;
use iroh::endpoint::Connection;
use iroh::protocol::{AcceptError, ProtocolHandler, Router};
use iroh::{Endpoint, EndpointId, SecretKey};
use iroh_docs::protocol::Docs;
use iroh_gossip::api::GossipSender;
use iroh_gossip::net::Gossip;
use iroh_gossip::proto::TopicId;
use tokio::sync::{Mutex, RwLock};

const DOCS_DIR_NAME: &str = "iroh_docs";
const BLOBS_DIR_NAME: &str = "iroh_blobs";

pub(crate) struct IrohNode {
    pub endpoint: Endpoint,
    pub secret_key: SecretKey,
    pub gossip: Gossip,
    pub blob_store: iroh_blobs::api::Store,
    pub docs: Docs,
    pub my_author: iroh_docs::AuthorId,
    pub _router: Router,
    pub node_id_str: String,
}

#[derive(Clone, Default)]
pub struct CollabEngine {
    pub(crate) inner: Arc<CollabEngineInner>,
}

impl std::fmt::Debug for CollabEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CollabEngine").finish()
    }
}

pub(crate) struct PreviewSlot {
    pub pending: Mutex<Option<Vec<u8>>>,
    pub sending: AtomicBool,
}

impl Default for PreviewSlot {
    fn default() -> Self {
        Self {
            pending: Mutex::new(None),
            sending: AtomicBool::new(false),
        }
    }
}

pub(crate) struct CollabEngineInner {
    pub node: Mutex<Option<Arc<IrohNode>>>,
    pub topics: Mutex<HashMap<String, Arc<Mutex<GossipSender>>>>,
    pub joined_topic_peers: Mutex<HashMap<String, HashSet<EndpointId>>>,
    pub gossip_neighbors: Mutex<HashMap<String, HashSet<EndpointId>>>,
    pub last_topic_rx: Mutex<HashMap<String, u64>>,
    pub sync_conns: Mutex<HashMap<EndpointId, Connection>>,
    pub cursor_conns: Mutex<HashMap<EndpointId, Connection>>,
    pub preview_slots: Mutex<HashMap<EndpointId, Arc<PreviewSlot>>>,
    pub hot_collab_cache: Mutex<Option<(String, u64, CollabFileState)>>,
    pub iroh_docs: Mutex<HashMap<(String, String), iroh_docs::api::Doc>>,
    pub subscribed_docs: Mutex<HashSet<(String, String)>>,
    pub doc_registry: Mutex<doc_registry::CrdtDocRegistry>,
    pub peer_statuses: Mutex<HashMap<String, PeerStatus>>,
    pub pending_outgoing_offers: Mutex<HashMap<(String, String, String), DirectShareOffer>>,
    pub share_sync_locks: Mutex<HashMap<(String, String), Arc<Mutex<()>>>>,
    /// Serializes `ensure_share_doc` (namespace create/import race).
    pub doc_ensure_lock: Mutex<()>,
    /// Serializes iroh-docs `set_bytes` publishing: flush, reconcile and
    /// delete-op publishing must never write entries concurrently.
    pub publish_lock: Mutex<()>,
    pub sync_status: Mutex<SyncStatusPayload>,
    pub active_vault: RwLock<Option<String>>,
    pub local_device_name: RwLock<String>,
    pub local_avatar_id: RwLock<String>,
    pub presence: Mutex<HashMap<String, String>>,
    pub sync_schedule: RwLock<scheduler::SyncSchedule>,
    pub schedule_changed: tokio::sync::Notify,
    /// Shares with watcher-observed disk changes queued while outside a
    /// sync window (scheduled modes). Drained at the next window start;
    /// receiving via iroh-docs subscriptions is never deferred.
    pub pending_sync: Mutex<HashSet<(String, String)>>,
    pub loop_started: AtomicBool,
    pub sync_now_depth: AtomicUsize,
}

impl Default for CollabEngineInner {
    fn default() -> Self {
        Self {
            node: Mutex::new(None),
            topics: Mutex::new(HashMap::new()),
            joined_topic_peers: Mutex::new(HashMap::new()),
            gossip_neighbors: Mutex::new(HashMap::new()),
            last_topic_rx: Mutex::new(HashMap::new()),
            sync_conns: Mutex::new(HashMap::new()),
            cursor_conns: Mutex::new(HashMap::new()),
            preview_slots: Mutex::new(HashMap::new()),
            hot_collab_cache: Mutex::new(None),
            iroh_docs: Mutex::new(HashMap::new()),
            subscribed_docs: Mutex::new(HashSet::new()),
            doc_registry: Mutex::new(doc_registry::CrdtDocRegistry::default()),
            peer_statuses: Mutex::new(HashMap::new()),
            pending_outgoing_offers: Mutex::new(HashMap::new()),
            share_sync_locks: Mutex::new(HashMap::new()),
            doc_ensure_lock: Mutex::new(()),
            publish_lock: Mutex::new(()),
            sync_status: Mutex::new(SyncStatusPayload {
                state: "idle".to_string(),
                bytes_per_sec: 0,
                completed_files: 0,
                total_files: 0,
                message: String::new(),
            }),
            active_vault: RwLock::new(None),
            local_device_name: RwLock::new("My Device".to_string()),
            local_avatar_id: RwLock::new("orbit-01".to_string()),
            presence: Mutex::new(HashMap::new()),
            sync_schedule: RwLock::new(scheduler::SyncSchedule::Always),
            schedule_changed: tokio::sync::Notify::new(),
            pending_sync: Mutex::new(HashSet::new()),
            loop_started: AtomicBool::new(false),
            sync_now_depth: AtomicUsize::new(0),
        }
    }
}

#[derive(Clone)]
pub(super) struct SyncProtocolHandler {
    pub(super) host: Option<Arc<dyn CollabHost>>,
    pub(super) engine: CollabEngine,
}

impl std::fmt::Debug for SyncProtocolHandler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SyncProtocolHandler")
            .field("host", &self.host.as_ref().map(|_| "<host>"))
            .field("engine", &self.engine)
            .finish()
    }
}

impl ProtocolHandler for SyncProtocolHandler {
    async fn accept(&self, connection: Connection) -> Result<(), AcceptError> {
        let Some(host) = self.host.as_ref() else {
            return Ok(());
        };
        let remote_id = connection.remote_id().to_string();

        // Receive unreliable UDP-style QUIC datagrams for ephemeral live state
        // (cursors, selections, draft strokes) — zero backlog, zero head-of-line blocking.
        {
            let conn_dg = connection.clone();
            let app_dg = host.clone();
            let engine_dg = self.engine.clone();
            let remote_dg = remote_id.clone();
            crate::spawn(async move {
                while let Ok(bytes) = conn_dg.read_datagram().await {
                    if let Ok(msg) = serde_json::from_slice::<GossipMessage>(&bytes) {
                        let sender_matches = match &msg {
                            GossipMessage::Awareness { sender_id, .. }
                            | GossipMessage::LivePreview { sender_id, .. }
                            | GossipMessage::DbCursor { sender_id, .. } => sender_id == &remote_dg,
                            _ => false,
                        };
                        if sender_matches {
                            engine_dg.handle_live_message(&app_dg, msg).await;
                        }
                    }
                }
            });
        }

        // Receive unbounded ephemeral LivePreview frames over uni-streams
        // (exact Excalidraw/plugin elements — zero Y.Doc, zero dirty mark, zero MTU limit).
        {
            let conn_uni = connection.clone();
            let app_uni = host.clone();
            let engine_uni = self.engine.clone();
            let remote_uni = remote_id.clone();
            crate::spawn(async move {
                while let Ok(mut recv) = conn_uni.accept_uni().await {
                    let app_c = app_uni.clone();
                    let engine_c = engine_uni.clone();
                    let remote_c = remote_uni.clone();
                    crate::spawn(async move {
                        let Ok(bytes) = recv.read_to_end(2 * 1024 * 1024).await else {
                            return;
                        };
                        let Ok(msg) = serde_json::from_slice::<GossipMessage>(&bytes) else {
                            return;
                        };
                        if matches!(&msg, GossipMessage::LivePreview { sender_id, .. } if sender_id == &remote_c)
                        {
                            engine_c.handle_live_message(&app_c, msg).await;
                        }
                    });
                }
            });
        }

        loop {
            let Ok((mut send, mut recv)) = connection.accept_bi().await else {
                break;
            };
            let app_c = host.clone();
            let engine_c = self.engine.clone();
            let remote_c = remote_id.clone();
            crate::spawn(async move {
                let Ok(req_bytes) = recv.read_to_end(16 * 1024 * 1024).await else {
                    return;
                };
                let Ok(req) = serde_json::from_slice::<SyncWireRequest>(&req_bytes) else {
                    return;
                };
                let resp = engine_c.handle_sync_request(&app_c, &remote_c, req).await;
                let Ok(resp_bytes) = serde_json::to_vec(&resp) else {
                    return;
                };
                if send.write_all(&resp_bytes).await.is_ok() {
                    let _ = send.finish();
                }
            });
        }
        Ok(())
    }
}

pub(super) fn load_or_create_secret_key_in(dir: &std::path::Path) -> Result<SecretKey, String> {
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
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

pub fn local_endpoint_id(data_dir: &std::path::Path) -> Result<String, String> {
    let key = load_or_create_secret_key_in(data_dir)?;
    Ok(key.public().to_string())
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

fn parse_invite(invite: &str) -> Result<InvitePayload, String> {
    let trimmed = invite.trim();
    if let Ok(p) = serde_json::from_str::<InvitePayload>(trimmed) {
        return Ok(p);
    }
    let b64 = if let Some(after) = trimmed.split("payload=").nth(1) {
        after.split('&').next().unwrap_or(after)
    } else {
        trimmed
            .strip_prefix("riddlenote://share/")
            .or_else(|| trimmed.strip_prefix("riddlenote://"))
            .unwrap_or(trimmed)
    }
    .trim();
    let decoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(b64)
        .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(b64))
        .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(b64))
        .or_else(|_| BASE64.decode(b64))
        .map_err(|e| format!("Invalid invite token: {e}"))?;
    serde_json::from_slice::<InvitePayload>(&decoded)
        .map_err(|e| format!("Invalid invite payload: {e}"))
}

fn share_ticket_sync_for_peer(
    share: &ShareEntry,
    local_node_id: &str,
    peer_id: &str,
) -> Option<ShareTicketSync> {
    if share.doc_ticket.is_empty() || share.namespace_id.is_empty() {
        return None;
    }
    let is_owner = share.owner_node_id == local_node_id || share.owner_node_id.is_empty();
    let shared_with_peer = peer_id == share.owner_node_id
        || share.peers.iter().any(|p| p.node_id == peer_id);
    if !shared_with_peer && !is_owner {
        return None;
    }
    if is_owner && !share.peers.iter().any(|p| p.node_id == peer_id) {
        return None;
    }
    Some(ShareTicketSync {
        namespace_id: share.namespace_id.clone(),
        doc_ticket: share.doc_ticket.clone(),
        owner_author_id: share.owner_author_id.clone(),
        owner_name: share.owner_name.clone(),
        peers: if is_owner {
            peers_including_owner(&share.owner_node_id, &share.owner_name, &share.peers)
        } else {
            share.peers.clone()
        },
    })
}

fn apply_share_ticket_updates(
    state: &mut CollabFileState,
    remote_peer: &str,
    tickets: &HashMap<String, ShareTicketSync>,
) -> Vec<String> {
    let mut updated_share_ids = Vec::new();
    for (sid, info) in tickets {
        let Some(share) = state.shares.iter_mut().find(|s| &s.id == sid) else {
            continue;
        };
        let from_owner = share.owner_node_id == remote_peer;
        let same_namespace =
            !share.namespace_id.is_empty() && share.namespace_id == info.namespace_id;
        if !from_owner && !same_namespace {
            continue;
        }
        let mut changed = false;
        if (from_owner || share.namespace_id.is_empty())
            && !info.namespace_id.is_empty()
            && share.namespace_id != info.namespace_id
        {
            share.namespace_id = info.namespace_id.clone();
            changed = true;
        }
        if (from_owner || share.doc_ticket.is_empty())
            && !info.doc_ticket.is_empty()
            && share.doc_ticket != info.doc_ticket
        {
            share.doc_ticket = info.doc_ticket.clone();
            changed = true;
        }
        if (from_owner || share.owner_author_id.is_empty())
            && !info.owner_author_id.is_empty()
            && share.owner_author_id != info.owner_author_id
        {
            share.owner_author_id = info.owner_author_id.clone();
            changed = true;
        }
        if from_owner && !info.owner_name.is_empty() && share.owner_name != info.owner_name {
            share.owner_name = info.owner_name.clone();
            changed = true;
        }
        if from_owner && !info.peers.is_empty() {
            // Owner's ticket may predate owner-in-peers or omit the owner; never
            // drop the owner from the receiver's peer list.
            let merged =
                peers_including_owner(&share.owner_node_id, &share.owner_name, &info.peers);
            let cur_json = serde_json::to_string(&share.peers).unwrap_or_default();
            let next_json = serde_json::to_string(&merged).unwrap_or_default();
            if cur_json != next_json {
                share.peers = merged;
                changed = true;
            }
        }
        if changed {
            updated_share_ids.push(sid.clone());
        }
    }
    updated_share_ids
}

fn upsert_trusted_device(
    state: &mut CollabFileState,
    node_id: &str,
    name: &str,
    avatar_id: &str,
) -> bool {
    if node_id.trim().is_empty() {
        return false;
    }
    if state
        .removed_trusted_devices
        .iter()
        .any(|id| id == node_id)
    {
        return false;
    }
    if let Some(existing) = state.trusted_devices.iter_mut().find(|d| d.node_id == node_id) {
        let mut changed = false;
        if !name.trim().is_empty() && existing.name != name {
            existing.name = name.to_string();
            changed = true;
        }
        if !avatar_id.trim().is_empty() && existing.avatar_id != avatar_id {
            existing.avatar_id = avatar_id.to_string();
            changed = true;
        }
        return changed;
    }
    state.trusted_devices.push(TrustedDevice {
        node_id: node_id.to_string(),
        name: if name.trim().is_empty() {
            "Peer".to_string()
        } else {
            name.to_string()
        },
        avatar_id: avatar_id.to_string(),
        trusted_at: now_unix_secs(),
    });
    true
}

/// True when this is a receiver share that is still waiting for the user to
/// choose where to mount it (pending/accepted outgoing join, empty local root).
/// A vault-scope receiver mounted at the vault root also has an empty local
/// root, so the outgoing join status is the deciding signal.
pub(crate) fn is_share_pending_mount(
    state: &CollabFileState,
    share: &ShareEntry,
    local_node_id: &str,
) -> bool {
    if share.owner_node_id == local_node_id || !share.local_root.trim().is_empty() {
        return false;
    }
    state
        .outgoing_joins
        .iter()
        .any(|j| j.share_id == share.id && j.status != "mounted")
}

fn peers_including_owner(
    owner_node_id: &str,
    owner_name: &str,
    peers: &[SharePeerPermission],
) -> Vec<SharePeerPermission> {
    let mut out = peers.to_vec();
    if !owner_node_id.is_empty() && !out.iter().any(|p| p.node_id == owner_node_id) {
        out.push(SharePeerPermission {
            node_id: owner_node_id.to_string(),
            name: if owner_name.is_empty() {
                "Owner".to_string()
            } else {
                owner_name.to_string()
            },
            role: "editor".to_string(),
            allowed_paths: Vec::new(),
        });
    }
    out
}

fn clear_removed_trusted(state: &mut CollabFileState, node_id: &str) {
    state
        .removed_trusted_devices
        .retain(|id| id != node_id);
}

fn resolve_vault_rel_target(vault_path: &str, rel_path: &str) -> Option<PathBuf> {
    let clean = clean_rel(rel_path);
    if clean.is_empty() {
        return None;
    }
    let vault = PathBuf::from(vault_path);
    let candidate = vault.join(&clean);
    if let (Ok(canon_v), Ok(canon_p)) = (fs::canonicalize(&vault), fs::canonicalize(&candidate)) {
        if canon_p.starts_with(&canon_v) && canon_p != canon_v {
            return Some(canon_p);
        }
        return None;
    }
    Some(candidate)
}


#[cfg(test)]
mod tests_integration;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removed_trusted_device_stays_removed_until_explicit_retrust() {
        let mut state = CollabFileState::default();
        assert!(upsert_trusted_device(&mut state, "peer1", "Phone", ""));
        state.trusted_devices.retain(|d| d.node_id != "peer1");
        state.removed_trusted_devices.push("peer1".to_string());
        // Automatic paths (author claims, offers, pings) must not resurrect it.
        assert!(!upsert_trusted_device(&mut state, "peer1", "Phone", ""));
        assert!(state.trusted_devices.is_empty());
        // Explicit re-approval/re-add clears the tombstone first.
        clear_removed_trusted(&mut state, "peer1");
        assert!(upsert_trusted_device(&mut state, "peer1", "Phone", ""));
        assert_eq!(state.trusted_devices.len(), 1);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn smoke_iroh_docs_startup_and_state() {
        use iroh_blobs::store::fs::FsStore;
        use iroh_blobs::BlobsProtocol;
        let base = std::env::temp_dir().join(format!("rn-smoke-{}", now_unix_secs()));
        let blobs_dir = base.join("iroh_blobs");
        let docs_dir = base.join("iroh_docs");
        let vault_dir = base.join("vault");
        fs::create_dir_all(&blobs_dir).unwrap();
        fs::create_dir_all(&docs_dir).unwrap();
        fs::create_dir_all(&vault_dir).unwrap();

        let secret = SecretKey::from_bytes(&[7u8; 32]);
        let endpoint = Endpoint::builder(iroh::endpoint::presets::N0)
            .secret_key(secret)
            .bind()
            .await
            .expect("bind endpoint");
        let gossip = Gossip::builder().spawn(endpoint.clone());
        let fs_store = FsStore::load(&blobs_dir).await.expect("load fs_store");
        let blob_store: iroh_blobs::api::Store = fs_store.into();
        let blobs_proto = BlobsProtocol::new(&blob_store, None);
        let docs = Docs::persistent(docs_dir)
            .spawn(endpoint.clone(), blob_store.clone(), gossip.clone())
            .await
            .expect("spawn docs");
        let author = docs.author_default().await.expect("default author");
        let router = Router::builder(endpoint.clone())
            .accept(iroh_gossip::ALPN, gossip.clone())
            .accept(iroh_blobs::ALPN, blobs_proto)
            .accept(iroh_docs::ALPN, docs.clone())
            .spawn();

        let vp = vault_dir.to_string_lossy().to_string();
        let engine = CollabEngine::default();
        let resp = engine
            .state_response_full(&vp, &endpoint.id().to_string())
            .await
            .expect("state_response_full");
        assert_eq!(resp.local_node_id, endpoint.id().to_string());
        assert!(!author.to_string().is_empty());

        drop(router);
        let _ = fs::remove_dir_all(&base);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn reconcile_share_doc_with_host_works_without_tauri_app() {
        use crate::collab::host::MemoryCollabHost;
        let base = std::env::temp_dir().join(format!("rn-rec-test-{}", now_unix_secs()));
        let _ = fs::remove_dir_all(&base);
        let data_dir = base.join("app_data");
        let vault_dir = base.join("vault");
        fs::create_dir_all(&data_dir).unwrap();
        fs::create_dir_all(&vault_dir).unwrap();
        fs::write(vault_dir.join("note.md"), "# Hello\nWorld\n").unwrap();

        let host: Arc<dyn super::host::CollabHost> = Arc::new(MemoryCollabHost::new(data_dir));
        let engine = CollabEngine::default();
        let node = engine.ensure_node_with_host(&host).await.unwrap();
        let vp = vault_dir.to_string_lossy().to_string();

        let share = ShareEntry {
            id: "share-1".to_string(),
            name: "Vault".to_string(),
            scope: ShareScope::Vault,
            target_path: String::new(),
            local_root: String::new(),
            owner_node_id: node.node_id_str.clone(),
            owner_name: "Test Device".to_string(),
            owner_author_id: node.my_author.to_string(),
            namespace_id: String::new(),
            doc_ticket: String::new(),
            peers: Vec::new(),
            topic_id: "00".repeat(32),
            share_media: false,
            created_at: now_unix_secs(),
        };
        save_collab_file(
            &vp,
            &CollabFileState {
                shares: vec![share],
                ..Default::default()
            },
        )
        .unwrap();

        let res = engine
            .reconcile_share_doc_with_host(&host, &vp, "share-1")
            .await
            .expect("reconcile_share_doc_with_host");
        assert!(res.pushed_files.iter().any(|p| p == "note.md"));
        assert!(res.errors.is_empty());

        let _ = fs::remove_dir_all(&base);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn delete_tombstone_prevents_respawn_until_entries_cleared() {
        use crate::collab::docs_sync::{
            add_local_delete_tombstone_acked, add_local_delete_tombstone_tracked,
            apply_delete_ack_to_tombstones, DeleteAckOutcome, PREFIX_CRDT,
        };
        use crate::collab::host::MemoryCollabHost;

        let base = std::env::temp_dir().join(format!("rn-del-respawn-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let data_dir = base.join("app_data");
        let vault_dir = base.join("vault");
        fs::create_dir_all(&data_dir).unwrap();
        fs::create_dir_all(&vault_dir).unwrap();
        let note_path = vault_dir.join("note.md");
        fs::write(&note_path, "# Secret\n").unwrap();

        let host: Arc<dyn super::host::CollabHost> = Arc::new(MemoryCollabHost::new(data_dir));
        let engine = CollabEngine::default();
        let node = engine.ensure_node_with_host(&host).await.unwrap();
        let vp = vault_dir.to_string_lossy().to_string();

        let share = ShareEntry {
            id: "share-del".to_string(),
            name: "Vault".to_string(),
            scope: ShareScope::Vault,
            target_path: String::new(),
            local_root: String::new(),
            owner_node_id: node.node_id_str.clone(),
            owner_name: "Device A".to_string(),
            owner_author_id: node.my_author.to_string(),
            namespace_id: String::new(),
            doc_ticket: String::new(),
            peers: vec![SharePeerPermission {
                node_id: "peer-b".to_string(),
                name: "Device B".to_string(),
                role: "editor".to_string(),
                allowed_paths: Vec::new(),
            }],
            topic_id: "11".repeat(32),
            share_media: false,
            created_at: now_unix_secs(),
        };
        save_collab_file(
            &vp,
            &CollabFileState {
                shares: vec![share],
                ..Default::default()
            },
        )
        .unwrap();

        // Push note.md to iroh-docs.
        let res = engine
            .reconcile_share_doc_with_host(&host, &vp, "share-del")
            .await
            .unwrap();
        assert!(res.pushed_files.contains(&"note.md".to_string()));

        // Simulate local delete while crdt/note.md is STILL in iroh-docs.
        fs::remove_file(&note_path).unwrap();
        let mut st = load_docs_sync_state(&vp);
        add_local_delete_tombstone_tracked(
            &mut st,
            "del-1",
            "share-del",
            "note.md",
            false,
            now_unix_secs(),
            vec!["peer-b".to_string()],
        );
        save_docs_sync_state(&vp, &st);
        engine
            .forget_local_deleted_paths(&vp, "share-del", "note.md", false)
            .await;

        // Reconcile while Pending: must NOT respawn.
        engine
            .reconcile_share_doc_with_host(&host, &vp, "share-del")
            .await
            .unwrap();
        assert!(!note_path.exists(), "note.md respawned while tombstone Pending");

        // Peer B accepts before doc.del replicates: tombstone becomes Acked, still must NOT respawn.
        let mut st = load_docs_sync_state(&vp);
        let ack = DocDeleteAck {
            op_id: "del-1".to_string(),
            share_id: "share-del".to_string(),
            rel_path: "note.md".to_string(),
            is_dir: false,
            peer_node_id: "peer-b".to_string(),
            peer_name: "Device B".to_string(),
            peer_avatar_id: String::new(),
            accepted: true,
            created_at: now_unix_secs(),
        };
        assert_eq!(apply_delete_ack_to_tombstones(&mut st, &ack), DeleteAckOutcome::GcDeleted);
        save_docs_sync_state(&vp, &st);

        engine
            .reconcile_share_doc_with_host(&host, &vp, "share-del")
            .await
            .unwrap();
        assert!(!note_path.exists(), "note.md respawned while tombstone Acked with entry still present");
        let st = load_docs_sync_state(&vp);
        assert_eq!(st.local_delete_tombstones.len(), 1, "tombstone GC'd prematurely while crdt/note.md still in doc");

        // Once crdt/note.md is deleted from iroh-docs, reconcile GCs the tombstone cleanly.
        let (doc, _) = engine.ensure_share_doc_with_host(&host, &vp, "share-del").await.unwrap();
        doc.del(node.my_author, format!("{PREFIX_CRDT}note.md").into_bytes())
            .await
            .unwrap();
        engine
            .reconcile_share_doc_with_host(&host, &vp, "share-del")
            .await
            .unwrap();
        assert!(!note_path.exists(), "note.md respawned after entry deletion");
        let st = load_docs_sync_state(&vp);
        assert!(st.local_delete_tombstones.is_empty(), "Acked tombstone should be GC'd once doc is clean");

        // Also test Device B's 2-peer accept tombstone helper.
        let mut st_b = DocsSyncLocalState::default();
        add_local_delete_tombstone_acked(&mut st_b, "del-2", "share-del", "other.md", false, now_unix_secs());
        assert_eq!(st_b.local_delete_tombstones[0].status, DeleteTombstoneStatus::Acked);

        let _ = fs::remove_dir_all(&base);
    }
}
