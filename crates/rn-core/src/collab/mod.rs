pub mod crdt;
pub(crate) mod doc_registry;
pub mod docs_sync;
pub mod host;
pub mod paths;
pub mod scheduler;
pub mod store;
pub mod types;
mod commands;
mod commands_peers;
mod sync_loop;
mod transport;
mod wire;

pub use commands::*;
pub use commands_peers::*;
pub use paths::*;
pub use store::*;
pub use types::*;


use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::sync::Arc;

use self::host::CollabHost;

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

pub const SYNC_V2_ALPN: &[u8] = b"riddlenote/sync/2";

pub type SyncV2AcceptFn = Arc<
    dyn Fn(Connection) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>
        + Send
        + Sync,
>;

#[derive(Clone)]
pub(crate) struct SyncV2BridgeHandler {
    pub slot: Arc<std::sync::RwLock<Option<SyncV2AcceptFn>>>,
}

impl std::fmt::Debug for SyncV2BridgeHandler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SyncV2BridgeHandler").finish()
    }
}

impl iroh::protocol::ProtocolHandler for SyncV2BridgeHandler {
    async fn accept(&self, connection: Connection) -> Result<(), iroh::protocol::AcceptError> {
        let handler = self.slot.read().ok().and_then(|g| g.clone());
        if let Some(cb) = handler {
            cb(connection).await;
        }
        Ok(())
    }
}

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

impl CollabEngine {
    /// Ensure the shared `iroh_secret.key` endpoint is booted and return a clone of it
    /// so `rn-sync` v2 can share the exact same QUIC endpoint and peer NodeId.
    pub async fn shared_endpoint(&self, host: &Arc<dyn host::CollabHost>) -> Result<Endpoint, String> {
        let node = self.ensure_node(host).await?;
        Ok(node.endpoint.clone())
    }

    /// Register the `riddlenote/sync/2` QUIC accept callback on `CollabEngine`'s shared `Router`.
    pub fn register_sync_v2_handler(&self, handler: SyncV2AcceptFn) {
        if let Ok(mut guard) = self.inner.sync_v2_handler.write() {
            *guard = Some(handler);
        }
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
    pub sync_v2_handler: Arc<std::sync::RwLock<Option<SyncV2AcceptFn>>>,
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
            sync_v2_handler: Arc::new(std::sync::RwLock::new(None)),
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
    getrandom::getrandom(&mut seed)
        .map_err(|e| format!("OS CSPRNG failed while generating device key: {e}"))?;
    let key = SecretKey::from_bytes(&seed);
    let tmp_path = dir.join(format!("iroh_secret.key.{}.tmp", std::process::id()));
    {
        use std::io::Write as _;
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&tmp_path)
            .map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let _ = f.set_permissions(fs::Permissions::from_mode(0o600));
        }
        f.write_all(&key.to_bytes()).map_err(|e| e.to_string())?;
        f.sync_all().map_err(|e| e.to_string())?;
    }
    fs::rename(&tmp_path, &key_path).map_err(|e| {
        let _ = fs::remove_file(&tmp_path);
        e.to_string()
    })?;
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

}
