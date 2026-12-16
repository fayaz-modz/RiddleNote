pub mod crdt;
pub mod docs_sync;
pub mod paths;
pub mod types;

pub use paths::*;
pub use types::*;
use docs_sync::add_local_delete_tombstone;

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use futures_lite::StreamExt;
use iroh::endpoint::Connection;
use iroh::protocol::{AcceptError, ProtocolHandler, Router};
use iroh::{Endpoint, EndpointAddr, EndpointId, SecretKey};
use iroh_blobs::store::fs::FsStore;
use iroh_blobs::BlobsProtocol;
use iroh_docs::protocol::Docs;
use iroh_gossip::api::{Event as GossipEvent, GossipSender};
use iroh_gossip::net::Gossip;
use iroh_gossip::proto::TopicId;
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::{Mutex, RwLock};
use yrs::{ReadTxn, StateVector, Transact};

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

pub(crate) struct CollabEngineInner {
    pub node: Mutex<Option<Arc<IrohNode>>>,
    pub topics: Mutex<HashMap<String, Arc<Mutex<GossipSender>>>>,
    pub joined_topic_peers: Mutex<HashMap<String, HashSet<EndpointId>>>,
    pub gossip_neighbors: Mutex<HashMap<String, HashSet<EndpointId>>>,
    pub iroh_docs: Mutex<HashMap<(String, String), iroh_docs::api::Doc>>,
    pub subscribed_docs: Mutex<HashSet<(String, String)>>,
    pub yrs_docs: Mutex<HashMap<(String, String, String), yrs::Doc>>,
    pub dirty_crdt_docs: Mutex<HashSet<(String, String, String)>>,
    pub last_disk_text_hashes: Mutex<HashMap<(String, String, String), String>>,
    pub peer_statuses: Mutex<HashMap<String, PeerStatus>>,
    pub pending_outgoing_offers: Mutex<HashMap<(String, String, String), DirectShareOffer>>,
    pub share_sync_locks: Mutex<HashMap<(String, String), Arc<Mutex<()>>>>,
    pub sync_status: Mutex<SyncStatusPayload>,
    pub active_vault: RwLock<Option<String>>,
    pub local_device_name: RwLock<String>,
    pub local_avatar_id: RwLock<String>,
    pub presence: Mutex<HashMap<String, String>>,
    pub loop_started: AtomicBool,
}

impl Default for CollabEngineInner {
    fn default() -> Self {
        Self {
            node: Mutex::new(None),
            topics: Mutex::new(HashMap::new()),
            joined_topic_peers: Mutex::new(HashMap::new()),
            gossip_neighbors: Mutex::new(HashMap::new()),
            iroh_docs: Mutex::new(HashMap::new()),
            subscribed_docs: Mutex::new(HashSet::new()),
            yrs_docs: Mutex::new(HashMap::new()),
            dirty_crdt_docs: Mutex::new(HashSet::new()),
            last_disk_text_hashes: Mutex::new(HashMap::new()),
            peer_statuses: Mutex::new(HashMap::new()),
            pending_outgoing_offers: Mutex::new(HashMap::new()),
            share_sync_locks: Mutex::new(HashMap::new()),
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
            loop_started: AtomicBool::new(false),
        }
    }
}

#[derive(Debug, Clone)]
struct SyncProtocolHandler {
    app: AppHandle,
    engine: CollabEngine,
}

impl ProtocolHandler for SyncProtocolHandler {
    async fn accept(&self, connection: Connection) -> Result<(), AcceptError> {
        let remote_id = connection.remote_id().to_string();
        let (mut send, mut recv) = connection.accept_bi().await.map_err(AcceptError::from_err)?;
        let req_bytes = recv
            .read_to_end(16 * 1024 * 1024)
            .await
            .map_err(AcceptError::from_err)?;
        let req: SyncWireRequest = serde_json::from_slice(&req_bytes).map_err(AcceptError::from_err)?;
        let resp = self
            .engine
            .handle_sync_request(&self.app, &remote_id, req)
            .await;
        let resp_bytes = serde_json::to_vec(&resp).map_err(AcceptError::from_err)?;
        send.write_all(&resp_bytes)
            .await
            .map_err(AcceptError::from_err)?;
        send.finish().map_err(AcceptError::from_err)?;
        let _ = connection.closed().await;
        Ok(())
    }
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

pub(crate) fn local_endpoint_id(app: &AppHandle) -> Result<String, String> {
    let key = load_or_create_secret_key(app)?;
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

impl CollabEngine {
    pub(crate) async fn share_sync_lock(&self, vault_path: &str, share_id: &str) -> Arc<Mutex<()>> {
        let mut locks = self.inner.share_sync_locks.lock().await;
        locks
            .entry((vault_path.to_string(), share_id.to_string()))
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    }

    pub(crate) async fn ensure_node(&self, app: &AppHandle) -> Result<Arc<IrohNode>, String> {
        let mut guard = self.inner.node.lock().await;
        if let Some(existing) = guard.as_ref() {
            return Ok(existing.clone());
        }

        let app_data = app
            .path()
            .app_data_dir()
            .map_err(|e| format!("Missing app data dir: {e}"))?;
        let blobs_dir = app_data.join(BLOBS_DIR_NAME);
        let docs_dir = app_data.join(DOCS_DIR_NAME);
        fs::create_dir_all(&blobs_dir).map_err(|e| e.to_string())?;
        fs::create_dir_all(&docs_dir).map_err(|e| e.to_string())?;

        let secret_key = load_or_create_secret_key(app)?;
        let endpoint = Endpoint::builder(iroh::endpoint::presets::N0)
            .secret_key(secret_key.clone())
            .bind()
            .await
            .map_err(|e| format!("Failed to bind iroh endpoint: {e}"))?;
        let node_id_str = endpoint.id().to_string();

        let gossip = Gossip::builder().spawn(endpoint.clone());
        let fs_store = FsStore::load(&blobs_dir)
            .await
            .map_err(|e| format!("Failed to load iroh blob store: {e}"))?;
        let blob_store: iroh_blobs::api::Store = fs_store.into();
        let blobs_proto = BlobsProtocol::new(&blob_store, None);

        let docs = Docs::persistent(docs_dir)
            .spawn(endpoint.clone(), blob_store.clone(), gossip.clone())
            .await
            .map_err(|e| format!("Failed to start iroh-docs engine: {e}"))?;
        let my_author = docs
            .author_default()
            .await
            .map_err(|e| format!("Failed to load iroh-docs default author: {e}"))?;

        let sync_handler = SyncProtocolHandler {
            app: app.clone(),
            engine: self.clone(),
        };

        let router = Router::builder(endpoint.clone())
            .accept(iroh_gossip::ALPN, gossip.clone())
            .accept(iroh_blobs::ALPN, blobs_proto)
            .accept(iroh_docs::ALPN, docs.clone())
            .accept(SYNC_ALPN, sync_handler)
            .spawn();

        let node = Arc::new(IrohNode {
            endpoint,
            secret_key,
            gossip,
            blob_store,
            docs,
            my_author,
            _router: router,
            node_id_str,
        });
        *guard = Some(node.clone());
        Ok(node)
    }

    pub(crate) fn peer_ids_for_share(share: &ShareEntry, local_node_id: &str) -> Vec<EndpointId> {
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

    pub(crate) async fn mark_peer_online(
        &self,
        app: &AppHandle,
        vault_path: Option<&str>,
        peer_id: &str,
        open_file: Option<(&str, &str)>,
    ) {
        if peer_id.trim().is_empty() {
            return;
        }
        let now = now_unix_secs();
        let mut changed = false;
        {
            let mut map = self.inner.peer_statuses.lock().await;
            let entry = map.entry(peer_id.to_string()).or_insert_with(|| {
                changed = true;
                PeerStatus {
                    node_id: peer_id.to_string(),
                    name: String::new(),
                    avatar_id: String::new(),
                    online: true,
                    last_seen: now,
                    open_files: HashMap::new(),
                }
            });
            if !entry.online {
                entry.online = true;
                changed = true;
            }
            entry.last_seen = now;
            if let Some((share_id, rel_path)) = open_file {
                if rel_path.is_empty() {
                    if entry.open_files.remove(share_id).is_some() {
                        changed = true;
                    }
                } else if entry.open_files.get(share_id).map(|s| s.as_str()) != Some(rel_path) {
                    entry
                        .open_files
                        .insert(share_id.to_string(), rel_path.to_string());
                    changed = true;
                }
            }
        }
        if changed {
            if let Some(vp) = vault_path {
                self.emit_state(app, vp).await;
            }
        }
    }

    async fn send_request_with_timeout(
        node: &IrohNode,
        peer: EndpointId,
        req: &SyncWireRequest,
        timeout_ms: u64,
    ) -> Result<SyncWireResponse, String> {
        let fut = async {
            let conn = node
                .endpoint
                .connect(EndpointAddr::from(peer), SYNC_ALPN)
                .await
                .map_err(|e| format!("Connect failed: {e}"))?;
            let (mut send, mut recv) = conn
                .open_bi()
                .await
                .map_err(|e| format!("Stream open failed: {e}"))?;
            let req_bytes = serde_json::to_vec(req).map_err(|e| e.to_string())?;
            send.write_all(&req_bytes)
                .await
                .map_err(|e| format!("Write failed: {e}"))?;
            send.finish().map_err(|e| format!("Finish failed: {e}"))?;
            let resp_bytes = recv
                .read_to_end(16 * 1024 * 1024)
                .await
                .map_err(|e| format!("Read failed: {e}"))?;
            serde_json::from_slice::<SyncWireResponse>(&resp_bytes)
                .map_err(|e| format!("Invalid response: {e}"))
        };
        match tokio::time::timeout(Duration::from_millis(timeout_ms), fut).await {
            Ok(res) => res,
            Err(_) => Err("Peer request timed out".to_string()),
        }
    }

    async fn send_request(
        node: &IrohNode,
        peer: EndpointId,
        req: &SyncWireRequest,
    ) -> Result<SyncWireResponse, String> {
        Self::send_request_with_timeout(node, peer, req, 15_000).await
    }

    pub(crate) async fn ensure_topic_sender(
        &self,
        app: &AppHandle,
        share: &ShareEntry,
    ) -> Result<Arc<Mutex<GossipSender>>, String> {
        let node = self.ensure_node(app).await?;
        let peer_ids = Self::peer_ids_for_share(share, &node.node_id_str);
        let existing_sender = {
            let topics = self.inner.topics.lock().await;
            topics.get(&share.topic_id).cloned()
        };

        if let Some(sender) = existing_sender {
            let mut new_peers = Vec::new();
            {
                let mut joined = self.inner.joined_topic_peers.lock().await;
                let set = joined.entry(share.topic_id.clone()).or_default();
                for p in peer_ids {
                    if set.insert(p) {
                        new_peers.push(p);
                    }
                }
            }
            if !new_peers.is_empty() {
                let s = sender.lock().await;
                let _ = s.join_peers(new_peers).await;
            }
            return Ok(sender);
        }

        let topic_id = parse_topic_id(&share.topic_id)?;
        let topic = node
            .gossip
            .subscribe(topic_id, peer_ids.clone())
            .await
            .map_err(|e| format!("Failed to join gossip topic: {e}"))?;
        let (sender, mut receiver) = topic.split();
        let sender_arc = Arc::new(Mutex::new(sender));

        {
            let mut joined = self.inner.joined_topic_peers.lock().await;
            let set = joined.entry(share.topic_id.clone()).or_default();
            for p in peer_ids {
                set.insert(p);
            }
        }
        {
            let mut topics = self.inner.topics.lock().await;
            topics.insert(share.topic_id.clone(), sender_arc.clone());
        }

        let app_clone = app.clone();
        let engine = self.clone();
        let topic_hex = share.topic_id.clone();
        tauri::async_runtime::spawn(async move {
            while let Some(item) = receiver.next().await {
                let Ok(event) = item else {
                    break;
                };
                match event {
                    GossipEvent::NeighborUp(peer) => {
                        engine
                            .inner
                            .gossip_neighbors
                            .lock()
                            .await
                            .entry(topic_hex.clone())
                            .or_default()
                            .insert(peer);
                        let vp = engine.inner.active_vault.read().await.clone();
                        engine
                            .mark_peer_online(&app_clone, vp.as_deref(), &peer.to_string(), None)
                            .await;
                    }
                    GossipEvent::NeighborDown(peer) => {
                        if let Some(set) = engine.inner.gossip_neighbors.lock().await.get_mut(&topic_hex) {
                            set.remove(&peer);
                        }
                    }
                    GossipEvent::Received(msg) => {
                        if let Ok(gossip_msg) = serde_json::from_slice::<GossipMessage>(&msg.content) {
                            engine.handle_live_message(&app_clone, gossip_msg).await;
                        }
                    }
                    _ => {}
                }
            }
            engine.inner.topics.lock().await.remove(&topic_hex);
            engine.inner.joined_topic_peers.lock().await.remove(&topic_hex);
            engine.inner.gossip_neighbors.lock().await.remove(&topic_hex);
        });

        Ok(sender_arc)
    }

    async fn broadcast_live_message(&self, app: &AppHandle, share: &ShareEntry, msg: GossipMessage) {
        let Ok(node) = self.ensure_node(app).await else {
            return;
        };
        let mut gossip_sent = false;
        if let Ok(sender_arc) = self.ensure_topic_sender(app, share).await {
            if let Ok(bytes) = serde_json::to_vec(&msg) {
                let sender = sender_arc.lock().await;
                if sender.broadcast(bytes.into()).await.is_ok() {
                    let has_neighbors = self
                        .inner
                        .gossip_neighbors
                        .lock()
                        .await
                        .get(&share.topic_id)
                        .map(|s| !s.is_empty())
                        .unwrap_or(false);
                    if has_neighbors {
                        gossip_sent = true;
                    }
                }
            }
        }
        if !gossip_sent {
            let peers = Self::peer_ids_for_share(share, &node.node_id_str);
            let req = SyncWireRequest::LiveMsg { msg };
            for peer in peers {
                let node_c = node.clone();
                let req_c = req.clone();
                tauri::async_runtime::spawn(async move {
                    let _ = Self::send_request_with_timeout(&node_c, peer, &req_c, 4_000).await;
                });
            }
        }
    }

    async fn broadcast_presence(
        &self,
        app: &AppHandle,
        vault_path: &str,
        share_id: &str,
        rel_path: &str,
    ) {
        let Ok(file_state) = load_collab_file(vault_path) else {
            return;
        };
        let Some(share) = file_state.shares.iter().find(|s| s.id == share_id) else {
            return;
        };
        let Ok(node) = self.ensure_node(app).await else {
            return;
        };
        let sender_name = self.inner.local_device_name.read().await.clone();
        let msg = GossipMessage::Presence {
            share_id: share_id.to_string(),
            rel_path: rel_path.to_string(),
            sender_id: node.node_id_str.clone(),
            sender_name,
        };
        self.broadcast_live_message(app, share, msg).await;
    }

    async fn handle_live_message(&self, app: &AppHandle, msg: GossipMessage) {
        let local_id = {
            let guard = self.inner.node.lock().await;
            guard.as_ref().map(|n| n.node_id_str.clone()).unwrap_or_default()
        };
        let vault_path = self.inner.active_vault.read().await.clone();

        match msg {
            GossipMessage::DocUpdate {
                share_id,
                rel_path,
                sender_id,
                update_b64,
            } => {
                if sender_id == local_id {
                    return;
                }
                let clean_p = clean_rel(&rel_path);
                let Some(vp) = vault_path else {
                    return;
                };
                if let Ok(state) = load_collab_file(&vp) {
                    let Some(share) = state.shares.iter().find(|s| s.id == share_id) else {
                        return;
                    };
                    if !is_authorized_for_path(share, &sender_id, &clean_p, true) {
                        return;
                    }
                    self.mark_peer_online(app, Some(&vp), &sender_id, Some((&share_id, &clean_p)))
                        .await;
                    if let Ok(bytes) = BASE64.decode(&update_b64) {
                        let key = (vp.clone(), share_id.clone(), clean_p.clone());
                        {
                            let mut docs = self.inner.yrs_docs.lock().await;
                            if let Some(doc) = docs.get_mut(&key) {
                                crdt::apply_updates(doc, &[bytes]);
                            }
                        }
                        self.inner.dirty_crdt_docs.lock().await.insert(key);
                    }
                }
                let _ = app.emit(
                    "collab-doc-update",
                    serde_json::json!({
                        "shareId": share_id,
                        "relPath": clean_p,
                        "senderId": sender_id,
                        "updateB64": update_b64,
                    }),
                );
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
                if let Some(ref vp) = vault_path {
                    if let Ok(state) = load_collab_file(vp) {
                        if let Some(share) = state.shares.iter().find(|s| s.id == share_id) {
                            let allowed = sender_id == share.owner_node_id
                                || share.peers.iter().any(|p| p.node_id == sender_id);
                            if !allowed {
                                return;
                            }
                        }
                    }
                }
                let _ = app.emit(
                    "collab-awareness",
                    serde_json::json!({
                        "shareId": share_id,
                        "relPath": clean_rel(&rel_path),
                        "senderId": sender_id,
                        "updateB64": update_b64,
                    }),
                );
            }
            GossipMessage::Presence {
                share_id,
                rel_path,
                sender_id,
                sender_name: _,
            } => {
                if sender_id == local_id {
                    return;
                }
                if let Some(ref vp) = vault_path {
                    if let Ok(state) = load_collab_file(vp) {
                        if let Some(share) = state.shares.iter().find(|s| s.id == share_id) {
                            let allowed = sender_id == share.owner_node_id
                                || share.peers.iter().any(|p| p.node_id == sender_id);
                            if !allowed {
                                return;
                            }
                        }
                    }
                }
                self.mark_peer_online(
                    app,
                    vault_path.as_deref(),
                    &sender_id,
                    Some((&share_id, &clean_rel(&rel_path))),
                )
                .await;
            }
        }
    }

    async fn handle_sync_request(
        &self,
        app: &AppHandle,
        remote_peer: &str,
        req: SyncWireRequest,
    ) -> SyncWireResponse {
        let local_id = {
            let guard = self.inner.node.lock().await;
            guard.as_ref().map(|n| n.node_id_str.clone()).unwrap_or_default()
        };
        let vault_opt = self.inner.active_vault.read().await.clone();

        match req {
            SyncWireRequest::CollabDocSync {
                share_id,
                rel_path,
                state_vector_b64,
            } => {
                let Some(vp) = vault_opt else {
                    return SyncWireResponse::CollabDocState {
                        has_doc: false,
                        update_b64: String::new(),
                        state_vector_b64: String::new(),
                    };
                };
                let clean_p = clean_rel(&rel_path);
                if let Ok(state) = load_collab_file(&vp) {
                    if let Some(share) = state.shares.iter().find(|s| s.id == share_id) {
                        if !is_authorized_for_path(share, remote_peer, &clean_p, false) {
                            return SyncWireResponse::Error {
                                message: "Not authorized".to_string(),
                            };
                        }
                    }
                }
                let docs = self.inner.yrs_docs.lock().await;
                let key = (vp, share_id, clean_p);
                if let Some(doc) = docs.get(&key) {
                    let remote_sv = BASE64
                        .decode(&state_vector_b64)
                        .ok()
                        .and_then(|b| <StateVector as yrs::updates::decoder::Decode>::decode_v1(&b).ok())
                        .unwrap_or_default();
                    let txn = doc.transact();
                    let diff = yrs::ReadTxn::encode_diff_v1(&txn, &remote_sv);
                    let my_sv = yrs::ReadTxn::state_vector(&txn);
                    use yrs::updates::encoder::Encode;
                    return SyncWireResponse::CollabDocState {
                        has_doc: true,
                        update_b64: BASE64.encode(diff),
                        state_vector_b64: BASE64.encode(my_sv.encode_v1()),
                    };
                }
                SyncWireResponse::CollabDocState {
                    has_doc: false,
                    update_b64: String::new(),
                    state_vector_b64: String::new(),
                }
            }
            SyncWireRequest::LiveMsg { msg } => {
                let sender_matches = match &msg {
                    GossipMessage::DocUpdate { sender_id, .. }
                    | GossipMessage::Awareness { sender_id, .. }
                    | GossipMessage::Presence { sender_id, .. } => sender_id == remote_peer,
                };
                if sender_matches {
                    self.handle_live_message(app, msg).await;
                }
                SyncWireResponse::LiveAck
            }
            SyncWireRequest::JoinRequest {
                share_id,
                requester_node_id,
                requester_name,
            } => {
                if requester_node_id != remote_peer {
                    return SyncWireResponse::JoinRejected;
                }
                let Some(vp) = vault_opt else {
                    return SyncWireResponse::JoinRejected;
                };
                let Ok(mut state) = load_collab_file(&vp) else {
                    return SyncWireResponse::JoinRejected;
                };
                let Some(share) = state.shares.iter().find(|s| s.id == share_id).cloned() else {
                    return SyncWireResponse::JoinRejected;
                };
                if share.owner_node_id != local_id && !share.owner_node_id.is_empty() {
                    return SyncWireResponse::JoinRejected;
                }
                if share.peers.iter().any(|p| p.node_id == remote_peer) {
                    drop(state);
                    let share = match self.ensure_share_doc(app, &vp, &share_id).await {
                        Ok((_, s)) => s,
                        Err(_) => share,
                    };
                    return SyncWireResponse::JoinAccepted {
                        share_id: share.id,
                        share_name: share.name,
                        scope: share.scope,
                        target_path: share.target_path,
                        topic_id: share.topic_id,
                        owner_node_id: local_id,
                        owner_name: share.owner_name,
                        namespace_id: share.namespace_id,
                        doc_ticket: share.doc_ticket,
                        owner_author_id: share.owner_author_id,
                        peers: share.peers,
                    };
                }
                let code = pairing_code(&share_id, &local_id, remote_peer);
                if let Some(req_item) = state
                    .pending_requests
                    .iter_mut()
                    .find(|r| r.share_id == share_id && r.requester_node_id == remote_peer)
                {
                    req_item.requester_name = requester_name;
                    req_item.pairing_code = code.clone();
                    req_item.status = "pending".to_string();
                    req_item.created_at = now_unix_secs();
                } else {
                    state.pending_requests.push(PairingRequest {
                        id: next_op_id("req"),
                        share_id: share.id.clone(),
                        share_name: share.name.clone(),
                        requester_node_id: remote_peer.to_string(),
                        requester_name,
                        pairing_code: code.clone(),
                        status: "pending".to_string(),
                        created_at: now_unix_secs(),
                    });
                }
                let _ = save_collab_file(&vp, &state);
                self.emit_state(app, &vp).await;
                SyncWireResponse::JoinPending { pairing_code: code }
            }
            SyncWireRequest::JoinStatus {
                share_id,
                requester_node_id,
            } => {
                if requester_node_id != remote_peer {
                    return SyncWireResponse::JoinRejected;
                }
                let Some(vp) = vault_opt else {
                    return SyncWireResponse::JoinRejected;
                };
                let Ok(state) = load_collab_file(&vp) else {
                    return SyncWireResponse::JoinRejected;
                };
                let Some(share) = state.shares.iter().find(|s| s.id == share_id).cloned() else {
                    return SyncWireResponse::JoinRejected;
                };
                if share.peers.iter().any(|p| p.node_id == remote_peer) {
                    let share = match self.ensure_share_doc(app, &vp, &share_id).await {
                        Ok((_, s)) => s,
                        Err(_) => share,
                    };
                    return SyncWireResponse::JoinAccepted {
                        share_id: share.id,
                        share_name: share.name,
                        scope: share.scope,
                        target_path: share.target_path,
                        topic_id: share.topic_id,
                        owner_node_id: if share.owner_node_id.is_empty() {
                            local_id
                        } else {
                            share.owner_node_id
                        },
                        owner_name: share.owner_name,
                        namespace_id: share.namespace_id,
                        doc_ticket: share.doc_ticket,
                        owner_author_id: share.owner_author_id,
                        peers: share.peers,
                    };
                }
                if let Some(pending) = state
                    .pending_requests
                    .iter()
                    .find(|r| r.share_id == share_id && r.requester_node_id == remote_peer)
                {
                    return SyncWireResponse::JoinPending {
                        pairing_code: pending.pairing_code.clone(),
                    };
                }
                SyncWireResponse::JoinRejected
            }
            SyncWireRequest::JoinNotify {
                share_id,
                share_name,
                scope,
                target_path,
                topic_id,
                owner_node_id,
                owner_name,
                namespace_id,
                doc_ticket,
                owner_author_id,
                peers,
            } => {
                if owner_node_id != remote_peer {
                    return SyncWireResponse::Error {
                        message: "Mismatched owner identity".to_string(),
                    };
                }
                if let Some(vp) = vault_opt {
                    if let Ok(mut state) = load_collab_file(&vp) {
                        let accepted = SyncWireResponse::JoinAccepted {
                            share_id: share_id.clone(),
                            share_name,
                            scope,
                            target_path,
                            topic_id,
                            owner_node_id,
                            owner_name,
                            namespace_id,
                            doc_ticket,
                            owner_author_id,
                            peers,
                        };
                        let stub_join = OutgoingJoin {
                            share_id: share_id.clone(),
                            share_name: String::new(),
                            scope: ShareScope::Folder,
                            target_path: String::new(),
                            topic_id: String::new(),
                            owner_node_id: String::new(),
                            owner_name: String::new(),
                            pairing_code: String::new(),
                            status: "accepted".to_string(),
                            local_path: String::new(),
                            last_error: String::new(),
                            created_at: now_unix_secs(),
                            namespace_id: String::new(),
                            doc_ticket: String::new(),
                            owner_author_id: String::new(),
                            peers: Vec::new(),
                        };
                        self.apply_join_accepted(&mut state, &stub_join, &accepted);
                        let is_mounted = state
                            .shares
                            .iter()
                            .find(|s| s.id == share_id)
                            .map(|s| !is_share_pending_mount(&state, s, &local_id))
                            .unwrap_or(false);
                        let _ = save_collab_file(&vp, &state);
                        self.emit_state(app, &vp).await;
                        if is_mounted {
                            let eng = self.clone();
                            let app_c = app.clone();
                            let vp_c = vp.clone();
                            let sid_c = share_id.clone();
                            tauri::async_runtime::spawn(async move {
                                let _ = eng.reconcile_share_doc(&app_c, &vp_c, &sid_c).await;
                            });
                        }
                    }
                }
                SyncWireResponse::LiveAck
            }
            SyncWireRequest::ShareOffer { mut offer } => {
                if offer.owner_node_id != remote_peer {
                    return SyncWireResponse::Error {
                        message: "Mismatched offer owner".to_string(),
                    };
                }
                if let Some(vp) = vault_opt {
                    if let Ok(mut state) = load_collab_file(&vp) {
                        upsert_trusted_device(
                            &mut state,
                            &offer.owner_node_id,
                            &offer.owner_name,
                            &offer.owner_avatar_id,
                        );
                        if let Some(existing_share) = state
                            .shares
                            .iter_mut()
                            .find(|s| s.id == offer.share_id && s.owner_node_id == offer.owner_node_id)
                        {
                            if !offer.namespace_id.is_empty() {
                                existing_share.namespace_id = offer.namespace_id.clone();
                            }
                            if !offer.doc_ticket.is_empty() {
                                existing_share.doc_ticket = offer.doc_ticket.clone();
                            }
                            if !offer.owner_author_id.is_empty() {
                                existing_share.owner_author_id = offer.owner_author_id.clone();
                            }
                            if !offer.peers.is_empty() {
                                existing_share.peers = offer.peers.clone();
                            }
                            existing_share.share_media = offer.share_media;
                            let _ = save_collab_file(&vp, &state);
                            self.emit_state(app, &vp).await;
                            let eng = self.clone();
                            let app_c = app.clone();
                            let sid = offer.share_id.clone();
                            tauri::async_runtime::spawn(async move {
                                let _ = eng.reconcile_share_doc(&app_c, &vp, &sid).await;
                            });
                            return SyncWireResponse::LiveAck;
                        }
                        if offer.id.is_empty() {
                            offer.id = next_op_id("offer");
                        }
                        state
                            .incoming_offers
                            .retain(|o| o.share_id != offer.share_id && o.id != offer.id);
                        state.incoming_offers.push(offer);
                        let _ = save_collab_file(&vp, &state);
                        self.emit_state(app, &vp).await;
                    }
                }
                SyncWireResponse::LiveAck
            }
            SyncWireRequest::ShareRevoked {
                share_id,
                owner_node_id,
            } => {
                if owner_node_id != remote_peer {
                    return SyncWireResponse::Error {
                        message: "Unauthorized revoke".to_string(),
                    };
                }
                if let Some(vp) = vault_opt {
                    if let Ok(mut state) = load_collab_file(&vp) {
                        let before = state.shares.len();
                        state
                            .shares
                            .retain(|s| !(s.id == share_id && s.owner_node_id == remote_peer));
                        state
                            .incoming_offers
                            .retain(|o| !(o.share_id == share_id && o.owner_node_id == remote_peer));
                        if state.shares.len() != before {
                            let _ = save_collab_file(&vp, &state);
                            self.inner
                                .iroh_docs
                                .lock()
                                .await
                                .remove(&(vp.clone(), share_id.clone()));
                            self.inner
                                .subscribed_docs
                                .lock()
                                .await
                                .remove(&(vp.clone(), share_id.clone()));
                            self.emit_state(app, &vp).await;
                        }
                    }
                }
                SyncWireResponse::LiveAck
            }
            SyncWireRequest::Ping {
                requester_node_id,
                requester_name,
                requester_avatar_id,
                scoped_open_files,
                share_tickets,
            } => {
                if requester_node_id == remote_peer {
                    self.mark_peer_online(app, vault_opt.as_deref(), remote_peer, None)
                        .await;
                    if !scoped_open_files.is_empty() {
                        let mut map = self.inner.peer_statuses.lock().await;
                        if let Some(st) = map.get_mut(remote_peer) {
                            st.open_files = scoped_open_files;
                        }
                    }
                    if let Some(ref vp) = vault_opt {
                        if let Ok(mut state) = load_collab_file(vp) {
                            let mut dirty = false;
                            if state.trusted_devices.iter().any(|d| d.node_id == remote_peer)
                                && upsert_trusted_device(
                                    &mut state,
                                    remote_peer,
                                    &requester_name,
                                    &requester_avatar_id,
                                )
                            {
                                dirty = true;
                            }
                            let updated_shares =
                                apply_share_ticket_updates(&mut state, remote_peer, &share_tickets);
                            if !updated_shares.is_empty() {
                                dirty = true;
                            }
                            if dirty {
                                let _ = save_collab_file(vp, &state);
                                self.emit_state(app, vp).await;
                            }
                            for sid in updated_shares {
                                let eng = self.clone();
                                let app_c = app.clone();
                                let vp_c = vp.clone();
                                tauri::async_runtime::spawn(async move {
                                    let _ = eng.reconcile_share_doc(&app_c, &vp_c, &sid).await;
                                });
                            }
                        }
                    }
                }

                let node_name = self.inner.local_device_name.read().await.clone();
                let node_avatar_id = self.inner.local_avatar_id.read().await.clone();
                let mut scoped = HashMap::new();
                let mut out_tickets = HashMap::new();
                if let Some(ref vp) = vault_opt {
                    if let Ok(state) = load_collab_file(vp) {
                        let presence = self.inner.presence.lock().await;
                        for share in &state.shares {
                            if share.owner_node_id == remote_peer
                                || share.peers.iter().any(|p| p.node_id == remote_peer)
                            {
                                if let Some(rel) = presence.get(&share.id) {
                                    scoped.insert(share.id.clone(), rel.clone());
                                }
                                if let Some(t) = share_ticket_sync_for_peer(share, &local_id, remote_peer) {
                                    out_tickets.insert(share.id.clone(), t);
                                }
                            }
                        }
                    }
                }
                SyncWireResponse::Pong {
                    node_name,
                    node_avatar_id,
                    scoped_open_files: scoped,
                    share_tickets: out_tickets,
                }
            }
        }
    }

    pub(crate) async fn state_response_full(
        &self,
        vault_path: &str,
        local_node_id: &str,
    ) -> Result<CollabStateResponse, String> {
        let mut state = load_collab_file(vault_path)?;
        // Prune trusted entries that can never be contacted: ourselves
        // (added by author-claim resolution) and legacy pseudo node ids
        // from before real EndpointIds were used (they fail to parse).
        let trusted_before = state.trusted_devices.len();
        let removed_trusted = state.removed_trusted_devices.clone();
        state.trusted_devices.retain(|d| {
            d.node_id != local_node_id
                && !removed_trusted.contains(&d.node_id)
                && d.node_id.parse::<EndpointId>().is_ok()
        });
        if state.trusted_devices.len() != trusted_before {
            let _ = save_collab_file(vault_path, &state);
        }
        let now = now_unix_secs();
        let peer_statuses = {
            let mut map = self.inner.peer_statuses.lock().await;
            for status in map.values_mut() {
                if status.online && now.saturating_sub(status.last_seen) > 35 {
                    status.online = false;
                    status.open_files.clear();
                }
            }
            for share in &state.shares {
                for peer in &share.peers {
                    if peer.node_id != local_node_id && !map.contains_key(&peer.node_id) {
                        map.insert(
                            peer.node_id.clone(),
                            PeerStatus {
                                node_id: peer.node_id.clone(),
                                name: peer.name.clone(),
                                avatar_id: String::new(),
                                online: false,
                                last_seen: 0,
                                open_files: HashMap::new(),
                            },
                        );
                    }
                }
            }
            for dev in &state.trusted_devices {
                if dev.node_id != local_node_id && !map.contains_key(&dev.node_id) {
                    map.insert(
                        dev.node_id.clone(),
                        PeerStatus {
                            node_id: dev.node_id.clone(),
                            name: dev.name.clone(),
                            avatar_id: dev.avatar_id.clone(),
                            online: false,
                            last_seen: 0,
                            open_files: HashMap::new(),
                        },
                    );
                }
            }
            map.values().cloned().collect()
        };
        for dev in &mut state.trusted_devices {
            if dev.name.trim().is_empty() {
                dev.name = "Peer".to_string();
            }
        }
        let sync_status = self.inner.sync_status.lock().await.clone();
        Ok(CollabStateResponse {
            local_node_id: local_node_id.to_string(),
            shares: state.shares,
            pending_requests: state.pending_requests,
            outgoing_joins: state.outgoing_joins,
            trusted_devices: state.trusted_devices,
            incoming_offers: state.incoming_offers,
            incoming_deletes: state.incoming_deletes,
            peer_statuses,
            sync_status,
        })
    }

    pub(crate) async fn emit_state(&self, app: &AppHandle, vault_path: &str) {
        if let Ok(node) = self.ensure_node(app).await {
            if let Ok(resp) = self.state_response_full(vault_path, &node.node_id_str).await {
                let _ = app.emit("collab-state-changed", resp);
            }
        }
    }

    pub(crate) async fn emit_sync_status(
        &self,
        app: &AppHandle,
        state_name: &str,
        bytes_per_sec: u64,
        completed_files: usize,
        total_files: usize,
        message: String,
    ) {
        let payload = SyncStatusPayload {
            state: state_name.to_string(),
            bytes_per_sec,
            completed_files,
            total_files,
            message,
        };
        *self.inner.sync_status.lock().await = payload.clone();
        let _ = app.emit("collab-sync-status", payload);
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
            namespace_id,
            doc_ticket,
            owner_author_id,
            peers,
        } = accepted.clone()
        else {
            return;
        };

        let mut merged_peers = peers;
        if !merged_peers.iter().any(|p| p.node_id == owner_node_id) {
            merged_peers.push(SharePeerPermission {
                node_id: owner_node_id.clone(),
                name: if owner_name.is_empty() {
                    "Owner".to_string()
                } else {
                    owner_name.clone()
                },
                role: "editor".to_string(),
                allowed_paths: Vec::new(),
            });
        }

        if let Some(existing) = state.shares.iter_mut().find(|s| s.id == share_id) {
            existing.name = share_name;
            existing.scope = scope;
            existing.target_path = target_path;
            existing.topic_id = topic_id;
            existing.owner_node_id = owner_node_id.clone();
            if !owner_name.is_empty() {
                existing.owner_name = owner_name.clone();
            }
            if !namespace_id.is_empty() {
                existing.namespace_id = namespace_id;
            }
            if !doc_ticket.is_empty() {
                existing.doc_ticket = doc_ticket;
            }
            if !owner_author_id.is_empty() {
                existing.owner_author_id = owner_author_id;
            }
            existing.peers = merged_peers;
        } else {
            state.shares.push(ShareEntry {
                id: share_id.clone(),
                name: share_name,
                scope,
                target_path,
                topic_id,
                owner_node_id: owner_node_id.clone(),
                owner_name: owner_name.clone(),
                share_media: true,
                peers: merged_peers,
                local_root: String::new(),
                created_at: now_unix_secs(),
                namespace_id,
                doc_ticket,
                owner_author_id,
            });
        }

        upsert_trusted_device(
            state,
            &owner_node_id,
            if owner_name.is_empty() {
                "Owner"
            } else {
                &owner_name
            },
            "",
        );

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

    async fn poll_outgoing_joins(&self, app: &AppHandle, vault_path: &str) {
        let Ok(node) = self.ensure_node(app).await else {
            return;
        };
        let Ok(mut state) = load_collab_file(vault_path) else {
            return;
        };
        let pending: Vec<OutgoingJoin> = state
            .outgoing_joins
            .iter()
            .filter(|j| j.status == "waiting" || j.status == "pending")
            .cloned()
            .collect();
        if pending.is_empty() {
            return;
        }

        let mut changed = false;
        for join in pending {
            let Ok(owner) = join.owner_node_id.parse::<EndpointId>() else {
                continue;
            };
            let req = SyncWireRequest::JoinStatus {
                share_id: join.share_id.clone(),
                requester_node_id: node.node_id_str.clone(),
            };
            match Self::send_request_with_timeout(&node, owner, &req, 6_000).await {
                Ok(resp @ SyncWireResponse::JoinAccepted { .. }) => {
                    self.apply_join_accepted(&mut state, &join, &resp);
                    changed = true;
                }
                Ok(SyncWireResponse::JoinPending { pairing_code }) => {
                    if let Some(j) = state
                        .outgoing_joins
                        .iter_mut()
                        .find(|x| x.share_id == join.share_id)
                    {
                        if j.pairing_code != pairing_code {
                            j.pairing_code = pairing_code;
                            changed = true;
                        }
                    }
                }
                Ok(SyncWireResponse::JoinRejected) => {
                    if let Some(j) = state
                        .outgoing_joins
                        .iter_mut()
                        .find(|x| x.share_id == join.share_id)
                    {
                        j.status = "rejected".to_string();
                        changed = true;
                    }
                }
                _ => {}
            }
        }
        if changed {
            let _ = save_collab_file(vault_path, &state);
            self.emit_state(app, vault_path).await;
        }
    }

    async fn ping_all_peers(&self, app: &AppHandle, vault_path: &str) {
        let Ok(node) = self.ensure_node(app).await else {
            return;
        };
        let Ok(state) = load_collab_file(vault_path) else {
            return;
        };
        let mut unique_peers: HashSet<EndpointId> = HashSet::new();
        for share in &state.shares {
            for p in Self::peer_ids_for_share(share, &node.node_id_str) {
                unique_peers.insert(p);
            }
        }
        for dev in &state.trusted_devices {
            if let Ok(id) = dev.node_id.parse::<EndpointId>() {
                if id.to_string() != node.node_id_str {
                    unique_peers.insert(id);
                }
            }
        }
        if unique_peers.is_empty() {
            return;
        }

        let dev_name = self.inner.local_device_name.read().await.clone();
        let avatar_id = self.inner.local_avatar_id.read().await.clone();
        let presence = self.inner.presence.lock().await.clone();
        let shares_snapshot = state.shares.clone();

        for peer_ep in unique_peers {
            let peer_str = peer_ep.to_string();
            let mut scoped_open = HashMap::new();
            let mut share_tickets = HashMap::new();
            for s in &shares_snapshot {
                if s.owner_node_id == peer_str || s.peers.iter().any(|p| p.node_id == peer_str) {
                    if let Some(rel) = presence.get(&s.id) {
                        scoped_open.insert(s.id.clone(), rel.clone());
                    }
                    if let Some(t) = share_ticket_sync_for_peer(s, &node.node_id_str, &peer_str) {
                        share_tickets.insert(s.id.clone(), t);
                    }
                }
            }

            let req = SyncWireRequest::Ping {
                requester_node_id: node.node_id_str.clone(),
                requester_name: dev_name.clone(),
                requester_avatar_id: avatar_id.clone(),
                scoped_open_files: scoped_open,
                share_tickets,
            };

            if let Ok(SyncWireResponse::Pong {
                node_name,
                node_avatar_id,
                scoped_open_files,
                share_tickets: pong_tickets,
            }) = Self::send_request_with_timeout(&node, peer_ep, &req, 4_500).await
            {
                self.mark_peer_online(app, Some(vault_path), &peer_str, None)
                    .await;
                if !scoped_open_files.is_empty() {
                    let mut map = self.inner.peer_statuses.lock().await;
                    if let Some(st) = map.get_mut(&peer_str) {
                        st.open_files = scoped_open_files;
                    }
                }
                if let Ok(mut fresh) = load_collab_file(vault_path) {
                    let mut dirty = false;
                    if fresh.trusted_devices.iter().any(|d| d.node_id == peer_str)
                        && upsert_trusted_device(&mut fresh, &peer_str, &node_name, &node_avatar_id)
                    {
                        dirty = true;
                    }
                    let updated_shares =
                        apply_share_ticket_updates(&mut fresh, &peer_str, &pong_tickets);
                    if !updated_shares.is_empty() {
                        dirty = true;
                    }
                    if dirty {
                        let _ = save_collab_file(vault_path, &fresh);
                        self.emit_state(app, vault_path).await;
                    }
                    for sid in updated_shares {
                        let _ = self.reconcile_share_doc(app, vault_path, &sid).await;
                    }
                }
            }
        }

        // Flush any queued direct share offers now that peers may be reachable.
        let queued_offers: Vec<(String, String, String, DirectShareOffer)> = {
            let map = self.inner.pending_outgoing_offers.lock().await;
            map.iter()
                .filter(|((vp, _, _), _)| vp == vault_path)
                .map(|((vp, sid, pid), off)| (vp.clone(), sid.clone(), pid.clone(), off.clone()))
                .collect()
        };
        for (vp, sid, pid, offer) in queued_offers {
            if let Ok(peer_ep) = pid.parse::<EndpointId>() {
                let req = SyncWireRequest::ShareOffer { offer };
                if Self::send_request_with_timeout(&node, peer_ep, &req, 5_000)
                    .await
                    .is_ok()
                {
                    self.inner
                        .pending_outgoing_offers
                        .lock()
                        .await
                        .remove(&(vp, sid, pid));
                }
            }
        }
    }

    async fn ensure_all_shares_ready(&self, app: &AppHandle, vault_path: &str) {
        let Ok(node) = self.ensure_node(app).await else {
            return;
        };
        let Ok(state) = load_collab_file(vault_path) else {
            return;
        };
        for share in &state.shares {
            if share.owner_node_id != node.node_id_str
                && share.local_root.trim().is_empty()
                && share.namespace_id.is_empty()
            {
                continue;
            }
            if is_share_pending_mount(&state, share, &node.node_id_str) {
                continue;
            }
            let _ = self.ensure_topic_sender(app, share).await;
            let _ = self.ensure_share_doc(app, vault_path, &share.id).await;
        }
    }

    async fn sync_share_internal(
        &self,
        app: &AppHandle,
        vault_path: &str,
        share_id: &str,
    ) -> Result<CollabSyncResult, String> {
        self.flush_dirty_crdt_docs(app).await;
        let (doc, share) = self.ensure_share_doc(app, vault_path, share_id).await?;
        let node = self.ensure_node(app).await?;
        let peer_ids = Self::peer_ids_for_share(&share, &node.node_id_str);
        if !peer_ids.is_empty() {
            let addrs: Vec<EndpointAddr> = peer_ids.into_iter().map(EndpointAddr::from).collect();
            let _ = doc.start_sync(addrs).await;
        }
        self.emit_sync_status(
            app,
            "syncing",
            0,
            0,
            0,
            format!("Syncing \"{}\" via iroh-docs...", share.name),
        )
        .await;
        let result = self.reconcile_share_doc(app, vault_path, share_id).await;
        match &result {
            Ok(res) => {
                let total = res.updated_files.len() + res.merged_files.len();
                self.emit_sync_status(
                    app,
                    "idle",
                    0,
                    total,
                    total,
                    String::new(),
                )
                .await;
                let _ = app.emit("collab-sync-result", res.clone());
            }
            Err(err) => {
                self.emit_sync_status(app, "error", 0, 0, 0, err.clone())
                    .await;
            }
        }
        result
    }

    fn start_background_loop(&self, app: &AppHandle) {
        if self.inner.loop_started.swap(true, Ordering::SeqCst) {
            return;
        }
        let engine = self.clone();
        let app_c = app.clone();
        tauri::async_runtime::spawn(async move {
            let mut tick: u64 = 0;
            loop {
                tokio::time::sleep(Duration::from_millis(1000)).await;
                tick = tick.wrapping_add(1);
                engine.flush_dirty_crdt_docs(&app_c).await;

                let Some(vp) = engine.inner.active_vault.read().await.clone() else {
                    continue;
                };
                if tick % 3 == 0 {
                    engine.poll_outgoing_joins(&app_c, &vp).await;
                }
                if tick % 6 == 0 {
                    engine.ping_all_peers(&app_c, &vp).await;
                    engine.ensure_all_shares_ready(&app_c, &vp).await;
                }
                if tick % 8 == 0 {
                    if let Ok(state) = load_collab_file(&vp) {
                        let node_id = {
                            let guard = engine.inner.node.lock().await;
                            guard.as_ref().map(|n| n.node_id_str.clone()).unwrap_or_default()
                        };
                        for share in &state.shares {
                            if is_share_pending_mount(&state, share, &node_id) {
                                continue;
                            }
                            if let Ok(res) = engine.reconcile_share_doc(&app_c, &vp, &share.id).await {
                                if !res.updated_files.is_empty()
                                    || !res.merged_files.is_empty()
                                    || !res.pushed_files.is_empty()
                                    || !res.conflict_files.is_empty()
                                {
                                    let _ = app_c.emit("collab-sync-result", res);
                                }
                            }
                        }
                    }
                }
            }
        });
    }
}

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
    engine.start_background_loop(&app);

    let eng_c = engine.inner.clone();
    let app_c = app.clone();
    let vp_c = vault_path.clone();
    tauri::async_runtime::spawn(async move {
        let eng = CollabEngine { inner: eng_c };
        eng.ensure_all_shares_ready(&app_c, &vp_c).await;
    });

    let resp = engine
        .state_response_full(&vault_path, &node.node_id_str)
        .await?;
    Ok(resp)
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
    engine.start_background_loop(&app);

    if share.topic_id.trim().is_empty() {
        share.topic_id = deterministic_topic_hex(&share.id);
    }
    if share.owner_node_id.trim().is_empty() {
        share.owner_node_id = node.node_id_str.clone();
    }
    if share.owner_name.trim().is_empty() {
        share.owner_name = engine.inner.local_device_name.read().await.clone();
    }
    if share.created_at == 0 {
        share.created_at = now_unix_secs();
    }

    let mut state = load_collab_file(&vault_path)?;
    let mut removed_peers: Vec<String> = Vec::new();

    if let Some(idx) = state.shares.iter().position(|s| s.id == share.id) {
        let prev = &state.shares[idx];
        if share.namespace_id.is_empty() {
            share.namespace_id = prev.namespace_id.clone();
        }
        if share.doc_ticket.is_empty() {
            share.doc_ticket = prev.doc_ticket.clone();
        }
        if share.owner_author_id.is_empty() {
            share.owner_author_id = prev.owner_author_id.clone();
        }
        if share.owner_node_id == node.node_id_str {
            for old_p in &prev.peers {
                if old_p.node_id != node.node_id_str
                    && !share.peers.iter().any(|np| np.node_id == old_p.node_id)
                {
                    removed_peers.push(old_p.node_id.clone());
                }
            }
        }
        state.shares[idx] = share.clone();
    } else {
        state.shares.push(share.clone());
    }
    save_collab_file(&vault_path, &state)?;

    if share.owner_node_id == node.node_id_str {
        if let Ok((doc, updated_share)) = engine.ensure_share_doc(&app, &vault_path, &share.id).await {
            let _ = engine
                .publish_members_manifest(&doc, node.my_author, &updated_share)
                .await;
            let _ = engine.ensure_topic_sender(&app, &updated_share).await;
        }
        for peer_id in removed_peers {
            if let Ok(peer_ep) = peer_id.parse::<EndpointId>() {
                let node_c = node.clone();
                let req = SyncWireRequest::ShareRevoked {
                    share_id: share.id.clone(),
                    owner_node_id: node.node_id_str.clone(),
                };
                tauri::async_runtime::spawn(async move {
                    let _ = CollabEngine::send_request_with_timeout(&node_c, peer_ep, &req, 5_000)
                        .await;
                });
            }
        }
    } else {
        let _ = engine.ensure_share_doc(&app, &vault_path, &share.id).await;
    }

    let eng_c = engine.inner.clone();
    let app_c = app.clone();
    let vp_c = vault_path.clone();
    let sid_c = share.id.clone();
    tauri::async_runtime::spawn(async move {
        let eng = CollabEngine { inner: eng_c };
        let _ = eng.reconcile_share_doc(&app_c, &vp_c, &sid_c).await;
    });

    let resp = engine
        .state_response_full(&vault_path, &node.node_id_str)
        .await?;
    let _ = app.emit("collab-state-changed", resp.clone());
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
    let mut state = load_collab_file(&vault_path)?;
    if let Some(share) = state.shares.iter().find(|s| s.id == share_id).cloned() {
        if share.owner_node_id == node.node_id_str {
            for peer in &share.peers {
                if peer.node_id != node.node_id_str {
                    if let Ok(peer_ep) = peer.node_id.parse::<EndpointId>() {
                        let node_c = node.clone();
                        let req = SyncWireRequest::ShareRevoked {
                            share_id: share.id.clone(),
                            owner_node_id: node.node_id_str.clone(),
                        };
                        tauri::async_runtime::spawn(async move {
                            let _ = CollabEngine::send_request_with_timeout(
                                &node_c,
                                peer_ep,
                                &req,
                                5_000,
                            )
                            .await;
                        });
                    }
                }
            }
        }
    }
    state.shares.retain(|s| s.id != share_id);
    state.pending_requests.retain(|r| r.share_id != share_id);
    state.outgoing_joins.retain(|j| j.share_id != share_id);
    state.incoming_offers.retain(|o| o.share_id != share_id);
    save_collab_file(&vault_path, &state)?;

    engine
        .inner
        .iroh_docs
        .lock()
        .await
        .remove(&(vault_path.clone(), share_id.clone()));
    engine
        .inner
        .subscribed_docs
        .lock()
        .await
        .remove(&(vault_path.clone(), share_id));

    let resp = engine
        .state_response_full(&vault_path, &node.node_id_str)
        .await?;
    let _ = app.emit("collab-state-changed", resp.clone());
    Ok(resp)
}

#[tauri::command]
pub async fn collab_request_join(
    app: AppHandle,
    engine: State<'_, CollabEngine>,
    vault_path: String,
    invite: String,
    device_name: String,
) -> Result<CollabStateResponse, String> {
    *engine.inner.active_vault.write().await = Some(vault_path.clone());
    if !device_name.trim().is_empty() {
        *engine.inner.local_device_name.write().await = device_name.trim().to_string();
    }
    let node = engine.ensure_node(&app).await?;
    let payload = parse_invite(&invite)?;
    if payload.owner_node_id == node.node_id_str {
        return Err("Cannot join your own share invite".to_string());
    }

    let mut state = load_collab_file(&vault_path)?;
    let join = OutgoingJoin {
        share_id: payload.id.clone(),
        share_name: payload.name.clone(),
        scope: payload.scope.clone(),
        target_path: payload.target_path.clone(),
        topic_id: payload.topic_id.clone(),
        owner_node_id: payload.owner_node_id.clone(),
        owner_name: payload.owner_name.clone(),
        pairing_code: pairing_code(&payload.id, &payload.owner_node_id, &node.node_id_str),
        status: "waiting".to_string(),
        local_path: String::new(),
        last_error: String::new(),
        created_at: now_unix_secs(),
        namespace_id: String::new(),
        doc_ticket: String::new(),
        owner_author_id: String::new(),
        peers: Vec::new(),
    };
    state
        .outgoing_joins
        .retain(|j| j.share_id != join.share_id);
    state.outgoing_joins.push(join.clone());

    let owner_ep = payload
        .owner_node_id
        .parse::<EndpointId>()
        .map_err(|e| format!("Invalid owner node id: {e}"))?;
    let req = SyncWireRequest::JoinRequest {
        share_id: payload.id.clone(),
        requester_node_id: node.node_id_str.clone(),
        requester_name: if device_name.trim().is_empty() {
            "Device".to_string()
        } else {
            device_name.trim().to_string()
        },
    };

    match CollabEngine::send_request(&node, owner_ep, &req).await {
        Ok(resp @ SyncWireResponse::JoinAccepted { .. }) => {
            engine.apply_join_accepted(&mut state, &join, &resp);
        }
        Ok(SyncWireResponse::JoinPending { pairing_code }) => {
            if let Some(j) = state
                .outgoing_joins
                .iter_mut()
                .find(|x| x.share_id == join.share_id)
            {
                j.pairing_code = pairing_code;
                j.status = "waiting".to_string();
            }
        }
        Ok(SyncWireResponse::JoinRejected) => {
            if let Some(j) = state
                .outgoing_joins
                .iter_mut()
                .find(|x| x.share_id == join.share_id)
            {
                j.status = "rejected".to_string();
                j.last_error = "Join request was rejected".to_string();
            }
        }
        Ok(_) => {}
        Err(err) => {
            if let Some(j) = state
                .outgoing_joins
                .iter_mut()
                .find(|x| x.share_id == join.share_id)
            {
                j.last_error = err;
            }
        }
    }

    save_collab_file(&vault_path, &state)?;
    let resp = engine
        .state_response_full(&vault_path, &node.node_id_str)
        .await?;
    let _ = app.emit("collab-state-changed", resp.clone());
    Ok(resp)
}

#[tauri::command]
pub async fn collab_join_status(
    app: AppHandle,
    engine: State<'_, CollabEngine>,
    vault_path: String,
    device_name: String,
) -> Result<CollabStateResponse, String> {
    if !device_name.trim().is_empty() {
        *engine.inner.local_device_name.write().await = device_name.trim().to_string();
    }
    let node = engine.ensure_node(&app).await?;
    engine.poll_outgoing_joins(&app, &vault_path).await;
    engine
        .state_response_full(&vault_path, &node.node_id_str)
        .await
}

#[tauri::command]
pub async fn collab_respond_join(
    app: AppHandle,
    engine: State<'_, CollabEngine>,
    vault_path: String,
    request_id: String,
    accept: bool,
) -> Result<CollabStateResponse, String> {
    let node = engine.ensure_node(&app).await?;
    let mut state = load_collab_file(&vault_path)?;
    let Some(idx) = state.pending_requests.iter().position(|r| r.id == request_id) else {
        return Err("Join request not found".to_string());
    };
    let req_item = state.pending_requests.remove(idx);

    if accept {
        clear_removed_trusted(&mut state, &req_item.requester_node_id);
        upsert_trusted_device(
            &mut state,
            &req_item.requester_node_id,
            &req_item.requester_name,
            "",
        );
        if let Some(share) = state.shares.iter_mut().find(|s| s.id == req_item.share_id) {
            if !share
                .peers
                .iter()
                .any(|p| p.node_id == req_item.requester_node_id)
            {
                share.peers.push(SharePeerPermission {
                    node_id: req_item.requester_node_id.clone(),
                    name: if req_item.requester_name.is_empty() {
                        "Peer".to_string()
                    } else {
                        req_item.requester_name.clone()
                    },
                    role: "editor".to_string(),
                    allowed_paths: Vec::new(),
                });
            }
        }
        save_collab_file(&vault_path, &state)?;

        if let Ok((doc, updated_share)) = engine
            .ensure_share_doc(&app, &vault_path, &req_item.share_id)
            .await
        {
            let _ = engine
                .publish_members_manifest(&doc, node.my_author, &updated_share)
                .await;
            let _ = engine.ensure_topic_sender(&app, &updated_share).await;

            if let Ok(peer_ep) = req_item.requester_node_id.parse::<EndpointId>() {
                let notify = SyncWireRequest::JoinNotify {
                    share_id: updated_share.id.clone(),
                    share_name: updated_share.name.clone(),
                    scope: updated_share.scope.clone(),
                    target_path: updated_share.target_path.clone(),
                    topic_id: updated_share.topic_id.clone(),
                    owner_node_id: node.node_id_str.clone(),
                    owner_name: updated_share.owner_name.clone(),
                    namespace_id: updated_share.namespace_id.clone(),
                    doc_ticket: updated_share.doc_ticket.clone(),
                    owner_author_id: updated_share.owner_author_id.clone(),
                    peers: updated_share.peers.clone(),
                };
                let node_c = node.clone();
                tauri::async_runtime::spawn(async move {
                    let _ = CollabEngine::send_request_with_timeout(&node_c, peer_ep, &notify, 8_000)
                        .await;
                });
            }
        }

        let eng_c = engine.inner.clone();
        let app_c = app.clone();
        let vp_c = vault_path.clone();
        let sid_c = req_item.share_id.clone();
        tauri::async_runtime::spawn(async move {
            let eng = CollabEngine { inner: eng_c };
            let _ = eng.reconcile_share_doc(&app_c, &vp_c, &sid_c).await;
        });
    } else {
        save_collab_file(&vault_path, &state)?;
    }

    let resp = engine
        .state_response_full(&vault_path, &node.node_id_str)
        .await?;
    let _ = app.emit("collab-state-changed", resp.clone());
    Ok(resp)
}

#[tauri::command]
pub async fn collab_mount_share(
    app: AppHandle,
    engine: State<'_, CollabEngine>,
    vault_path: String,
    share_id: String,
    local_path: String,
    supersede_share_ids: Option<Vec<String>>,
) -> Result<CollabStateResponse, String> {
    let node = engine.ensure_node(&app).await?;
    let clean_mount = clean_rel(&local_path);
    let mut state = load_collab_file(&vault_path)?;

    if let Some(supersede) = supersede_share_ids {
        let sup_set: HashSet<String> = supersede.into_iter().collect();
        state.shares.retain(|s| s.id == share_id || !sup_set.contains(&s.id));
    }

    let Some(share) = state.shares.iter_mut().find(|s| s.id == share_id) else {
        return Err("Share not found".to_string());
    };
    share.local_root = clean_mount.clone();
    let mount_base = share_base_dir(&vault_path, share, &node.node_id_str)?;
    fs::create_dir_all(&mount_base).map_err(|e| format!("Failed to create mount folder: {e}"))?;

    for join in &mut state.outgoing_joins {
        if join.share_id == share_id {
            join.status = "mounted".to_string();
        }
    }
    save_collab_file(&vault_path, &state)?;

    let _ = engine.sync_share_internal(&app, &vault_path, &share_id).await;
    let resp = engine
        .state_response_full(&vault_path, &node.node_id_str)
        .await?;
    let _ = app.emit("collab-state-changed", resp.clone());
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
                if is_share_pending_mount(&state, share, &node.node_id_str) {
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

    let mut iroh_doc_updates: Vec<Vec<u8>> = Vec::new();
    let mut peer_updates: Vec<Vec<u8>> = Vec::new();
    let mut peer_had_doc = false;

    if let Some(ref s) = share {
        let _ = engine.ensure_topic_sender(&app, s).await;
        if let Ok((doc, updated_share)) = engine.ensure_share_doc(&app, &vault_path, &share_id).await
        {
            iroh_doc_updates = engine
                .authorized_crdt_updates_for_path(
                    &app,
                    &doc,
                    &updated_share,
                    node.my_author,
                    &node.node_id_str,
                    &clean_p,
                )
                .await;
        }

        let peers = CollabEngine::peer_ids_for_share(s, &node.node_id_str);
        let my_sv = {
            let docs = engine.inner.yrs_docs.lock().await;
            let key = (vault_path.clone(), share_id.clone(), clean_p.clone());
            docs.get(&key)
                .map(|d| {
                    use yrs::updates::encoder::Encode;
                    d.transact().state_vector().encode_v1()
                })
                .unwrap_or_else(|| {
                    use yrs::updates::encoder::Encode;
                    StateVector::default().encode_v1()
                })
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
            }) = CollabEngine::send_request_with_timeout(&node, peer, &req, 4_000).await
            {
                peer_had_doc = true;
                if let Ok(bytes) = BASE64.decode(&update_b64) {
                    if !bytes.is_empty() {
                        peer_updates.push(bytes);
                    }
                }
            }
        }
    }

    let key = (vault_path.clone(), share_id.clone(), clean_p.clone());
    let is_dirty = engine.inner.dirty_crdt_docs.lock().await.contains(&key);
    let has_local = engine.inner.yrs_docs.lock().await.contains_key(&key);
    let doc = engine
        .get_or_open_yrs_doc(&vault_path, &share_id, &clean_p, &node.node_id_str)
        .await;

    let mut applied_remote = false;
    if !iroh_doc_updates.is_empty() {
        crdt::apply_updates(&doc, &iroh_doc_updates);
        applied_remote = true;
    }
    if !peer_updates.is_empty() {
        crdt::apply_updates(&doc, &peer_updates);
        applied_remote = true;
    }

    if !applied_remote && !peer_had_doc {
        if !has_local && crdt::doc_is_empty_sv(&doc) && !seed_content.is_empty() {
            crdt::seed_doc_if_empty(&doc, &share_id, &clean_p, &seed_content);
        } else if has_local && !is_dirty {
            let existing_str = crdt::doc_text(&doc);
            let disk_hash = hex::encode(blake3::hash(seed_content.as_bytes()).as_bytes());
            let prev_hash = engine
                .inner
                .last_disk_text_hashes
                .lock()
                .await
                .get(&key)
                .cloned()
                .unwrap_or_default();
            if existing_str != seed_content && (prev_hash.is_empty() || prev_hash != disk_hash) {
                crdt::apply_text_diff(&doc, &seed_content);
                engine
                    .inner
                    .last_disk_text_hashes
                    .lock()
                    .await
                    .insert(key.clone(), disk_hash);
                engine.inner.dirty_crdt_docs.lock().await.insert(key);
            }
        }
    }

    use yrs::updates::encoder::Encode;
    let txn = doc.transact();
    let sv = yrs::ReadTxn::state_vector(&txn);
    let update = yrs::ReadTxn::encode_state_as_update_v1(&txn, &StateVector::default());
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
    let node = engine.ensure_node(&app).await?;
    if let Ok(bytes) = BASE64.decode(&update_b64) {
        let doc = engine
            .get_or_open_yrs_doc(&vault_path, &share_id, &clean_p, &node.node_id_str)
            .await;
        crdt::apply_updates(&doc, &[bytes]);
        engine
            .inner
            .dirty_crdt_docs
            .lock()
            .await
            .insert((vault_path.clone(), share_id.clone(), clean_p.clone()));
    }

    let file_state = load_collab_file(&vault_path)?;
    let Some(share) = file_state.shares.iter().find(|s| s.id == share_id) else {
        return Ok(());
    };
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
    let node = engine.ensure_node(&app).await?;
    let clean_peer = peer_node_id.trim().to_string();
    if clean_peer.is_empty() || clean_peer == node.node_id_str {
        return Err("Invalid peer node id".to_string());
    }
    let peer_ep = clean_peer
        .parse::<EndpointId>()
        .map_err(|e| format!("Invalid peer node id: {e}"))?;

    let mut state = load_collab_file(&vault_path)?;
    let peer_label = device_name
        .as_deref()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .unwrap_or("Peer")
        .to_string();
    let peer_avatar = avatar_id.unwrap_or_default();
    clear_removed_trusted(&mut state, &clean_peer);
    upsert_trusted_device(&mut state, &clean_peer, &peer_label, &peer_avatar);

    let Some(share) = state.shares.iter_mut().find(|s| s.id == share_id) else {
        return Err("Share not found".to_string());
    };
    if !share.peers.iter().any(|p| p.node_id == clean_peer) {
        share.peers.push(SharePeerPermission {
            node_id: clean_peer.clone(),
            name: peer_label,
            role: "editor".to_string(),
            allowed_paths: Vec::new(),
        });
    }
    save_collab_file(&vault_path, &state)?;

    let (doc, updated_share) = engine.ensure_share_doc(&app, &vault_path, &share_id).await?;
    if updated_share.owner_node_id == node.node_id_str || updated_share.owner_node_id.is_empty() {
        let _ = engine
            .publish_members_manifest(&doc, node.my_author, &updated_share)
            .await;
    }
    let _ = engine.ensure_topic_sender(&app, &updated_share).await;

    let offer = DirectShareOffer {
        id: next_op_id("offer"),
        share_id: updated_share.id.clone(),
        share_name: updated_share.name.clone(),
        scope: updated_share.scope.clone(),
        target_path: updated_share.target_path.clone(),
        topic_id: updated_share.topic_id.clone(),
        owner_node_id: node.node_id_str.clone(),
        owner_name: if updated_share.owner_name.is_empty() {
            engine.inner.local_device_name.read().await.clone()
        } else {
            updated_share.owner_name.clone()
        },
        owner_avatar_id: engine.inner.local_avatar_id.read().await.clone(),
        share_media: updated_share.share_media,
        status: "pending".to_string(),
        created_at: now_unix_secs(),
        namespace_id: updated_share.namespace_id.clone(),
        doc_ticket: updated_share.doc_ticket.clone(),
        owner_author_id: updated_share.owner_author_id.clone(),
        peers: updated_share.peers.clone(),
    };

    let req = SyncWireRequest::ShareOffer {
        offer: offer.clone(),
    };
    if CollabEngine::send_request_with_timeout(&node, peer_ep, &req, 8_000)
        .await
        .is_err()
    {
        engine
            .inner
            .pending_outgoing_offers
            .lock()
            .await
            .insert((vault_path.clone(), share_id.clone(), clean_peer), offer);
    }

    let eng_c = engine.inner.clone();
    let app_c = app.clone();
    let vp_c = vault_path.clone();
    let sid_c = share_id.clone();
    tauri::async_runtime::spawn(async move {
        let eng = CollabEngine { inner: eng_c };
        let _ = eng.reconcile_share_doc(&app_c, &vp_c, &sid_c).await;
    });

    let resp = engine
        .state_response_full(&vault_path, &node.node_id_str)
        .await?;
    let _ = app.emit("collab-state-changed", resp.clone());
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
    let node = engine.ensure_node(&app).await?;
    let mut state = load_collab_file(&vault_path)?;
    let Some(idx) = state.incoming_offers.iter().position(|o| o.id == offer_id) else {
        return Err("Share offer not found".to_string());
    };
    let offer = state.incoming_offers.remove(idx);

    if accept {
        if let Some(supersede) = supersede_share_ids {
            let sup_set: HashSet<String> = supersede.into_iter().collect();
            state
                .shares
                .retain(|s| s.id == offer.share_id || !sup_set.contains(&s.id));
        }

        clear_removed_trusted(&mut state, &offer.owner_node_id);
        upsert_trusted_device(
            &mut state,
            &offer.owner_node_id,
            &offer.owner_name,
            &offer.owner_avatar_id,
        );

        let mount_rel = local_path
            .as_deref()
            .map(clean_rel)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                if offer.scope == ShareScope::Vault {
                    String::new()
                } else {
                    clean_rel(&offer.target_path)
                }
            });

        let mut merged_peers = offer.peers.clone();
        if !merged_peers
            .iter()
            .any(|p| p.node_id == offer.owner_node_id)
        {
            merged_peers.push(SharePeerPermission {
                node_id: offer.owner_node_id.clone(),
                name: if offer.owner_name.is_empty() {
                    "Owner".to_string()
                } else {
                    offer.owner_name.clone()
                },
                role: "editor".to_string(),
                allowed_paths: Vec::new(),
            });
        }

        let share = ShareEntry {
            id: offer.share_id.clone(),
            name: offer.share_name,
            scope: offer.scope,
            target_path: offer.target_path,
            topic_id: if offer.topic_id.is_empty() {
                deterministic_topic_hex(&offer.share_id)
            } else {
                offer.topic_id
            },
            owner_node_id: offer.owner_node_id.clone(),
            owner_name: offer.owner_name,
            share_media: offer.share_media,
            peers: merged_peers,
            local_root: mount_rel,
            created_at: now_unix_secs(),
            namespace_id: offer.namespace_id,
            doc_ticket: offer.doc_ticket,
            owner_author_id: offer.owner_author_id,
        };
        let mount_base = share_base_dir(&vault_path, &share, &node.node_id_str)?;
        fs::create_dir_all(&mount_base)
            .map_err(|e| format!("Failed to create mount folder: {e}"))?;

        state.shares.retain(|s| s.id != share.id);
        state.shares.push(share.clone());
        for join in &mut state.outgoing_joins {
            if join.share_id == share.id {
                join.status = "mounted".to_string();
            }
        }
        save_collab_file(&vault_path, &state)?;

        let _ = engine
            .sync_share_internal(&app, &vault_path, &offer.share_id)
            .await;
    } else {
        save_collab_file(&vault_path, &state)?;
    }

    let resp = engine
        .state_response_full(&vault_path, &node.node_id_str)
        .await?;
    let _ = app.emit("collab-state-changed", resp.clone());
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
    if !state
        .removed_trusted_devices
        .iter()
        .any(|id| id == &peer_node_id)
    {
        state.removed_trusted_devices.push(peer_node_id.clone());
    }

    let mut owned_updated_shares = Vec::new();
    for share in &mut state.shares {
        if share.owner_node_id == node.node_id_str {
            let before = share.peers.len();
            share.peers.retain(|p| p.node_id != peer_node_id);
            if share.peers.len() != before {
                owned_updated_shares.push(share.id.clone());
            }
        }
    }
    save_collab_file(&vault_path, &state)?;

    for sid in owned_updated_shares {
        if let Ok((doc, updated_share)) = engine.ensure_share_doc(&app, &vault_path, &sid).await {
            let _ = engine
                .publish_members_manifest(&doc, node.my_author, &updated_share)
                .await;
        }
        if let Ok(peer_ep) = peer_node_id.parse::<EndpointId>() {
            let node_c = node.clone();
            let req = SyncWireRequest::ShareRevoked {
                share_id: sid,
                owner_node_id: node.node_id_str.clone(),
            };
            tauri::async_runtime::spawn(async move {
                let _ = CollabEngine::send_request_with_timeout(&node_c, peer_ep, &req, 5_000)
                    .await;
            });
        }
    }

    let resp = engine
        .state_response_full(&vault_path, &node.node_id_str)
        .await?;
    let _ = app.emit("collab-state-changed", resp.clone());
    Ok(resp)
}

#[tauri::command]
pub async fn collab_respond_delete_notice(
    app: AppHandle,
    engine: State<'_, CollabEngine>,
    vault_path: String,
    notice_id: String,
    accept: bool,
) -> Result<CollabStateResponse, String> {
    let node = engine.ensure_node(&app).await?;
    let mut state = load_collab_file(&vault_path)?;
    let Some(idx) = state.incoming_deletes.iter().position(|n| n.id == notice_id) else {
        return Err("Delete notice not found".to_string());
    };
    let notice = state.incoming_deletes.remove(idx);

    if accept {
        let share = state.shares.iter().find(|s| s.id == notice.share_id).cloned();
        let vault_rel = share
            .as_ref()
            .map(|s| share_rel_to_vault_rel(s, &node.node_id_str, &notice.rel_path))
            .unwrap_or_else(|| clean_rel(&notice.rel_path));
        if let Some(target) = resolve_vault_rel_target(&vault_path, &vault_rel) {
            if notice.is_dir {
                let _ = fs::remove_dir_all(&target);
            } else {
                let _ = fs::remove_file(&target);
            }
            let _ = app.emit(
                "vault-fs-changed",
                vec![target.to_string_lossy().to_string()],
            );
        }
        if let Some(share) = &share {
            let mut sync_state = load_docs_sync_state(&vault_path);
            add_local_delete_tombstone(
                &mut sync_state,
                &share.id,
                &notice.rel_path,
                notice.is_dir,
                notice.created_at,
            );
            save_docs_sync_state(&vault_path, &sync_state);
            engine
                .forget_local_deleted_paths(
                    &vault_path,
                    &share.id,
                    &notice.rel_path,
                    notice.is_dir,
                )
                .await;
            engine
                .erase_own_path_entries(
                    &app,
                    &vault_path,
                    &share.id,
                    &notice.rel_path,
                    notice.is_dir,
                )
                .await;
        }
    }
    save_collab_file(&vault_path, &state)?;

    let resp = engine
        .state_response_full(&vault_path, &node.node_id_str)
        .await?;
    let _ = app.emit("collab-state-changed", resp.clone());
    Ok(resp)
}

pub fn notify_local_rename(
    app: &AppHandle,
    vault_path: &str,
    old_rel: &str,
    new_rel: &str,
    is_dir: bool,
) {
    let app_c = app.clone();
    let vp = vault_path.to_string();
    let old_r = clean_rel(old_rel);
    let new_r = clean_rel(new_rel);

    tauri::async_runtime::spawn(async move {
        let engine = app_c.state::<CollabEngine>().inner().clone();
        let Ok(node) = engine.ensure_node(&app_c).await else {
            return;
        };
        let Ok(state) = load_collab_file(&vp) else {
            return;
        };
        let mut sync_state = load_docs_sync_state(&vp);
        let mut sync_dirty = false;
        let mut pending_renames: Vec<(ShareEntry, DocRenameOp)> = Vec::new();

        for share in &state.shares {
            let Some(old_share_rel) = vault_rel_to_share_rel(share, &node.node_id_str, &old_r) else {
                continue;
            };
            let Some(new_share_rel) = vault_rel_to_share_rel(share, &node.node_id_str, &new_r) else {
                continue;
            };
            if old_share_rel == new_share_rel {
                continue;
            }
            if !is_authorized_for_path(share, &node.node_id_str, &old_share_rel, true)
                || !is_authorized_for_path(share, &node.node_id_str, &new_share_rel, true)
            {
                continue;
            }
            let op_id = next_op_id("ren");
            if !sync_state.seen_rename_ids.contains(&op_id) {
                sync_state.seen_rename_ids.push(op_id.clone());
            }
            let created_at = now_unix_secs();
            // The old path no longer exists locally after rename; tombstone it so
            // remote CRDT/blob entries do not restore a duplicate copy.
            add_local_delete_tombstone(
                &mut sync_state,
                &share.id,
                &old_share_rel,
                is_dir,
                created_at,
            );
            sync_dirty = true;
            let op = DocRenameOp {
                id: op_id,
                old_path: old_share_rel,
                new_path: new_share_rel,
                is_dir,
                sender_node_id: node.node_id_str.clone(),
                created_at,
            };
            pending_renames.push((share.clone(), op));
        }
        if sync_dirty {
            save_docs_sync_state(&vp, &sync_state);
        }
        for (share, op) in pending_renames {
            engine.publish_rename_op(&app_c, &vp, &share, &op).await;
            engine
                .forget_local_deleted_paths(&vp, &share.id, &op.old_path, op.is_dir)
                .await;
        }
    });
}

pub fn notify_local_deletes(app: &AppHandle, vault_path: &str, items: &[(String, bool)]) {
    let app_c = app.clone();
    let vp = vault_path.to_string();
    let items_vec: Vec<(String, bool)> = items
        .iter()
        .map(|(p, d)| (clean_rel(p), *d))
        .filter(|(p, _)| !p.is_empty())
        .collect();
    if items_vec.is_empty() {
        return;
    }

    tauri::async_runtime::spawn(async move {
        let engine = app_c.state::<CollabEngine>().inner().clone();
        let Ok(node) = engine.ensure_node(&app_c).await else {
            return;
        };
        let Ok(state) = load_collab_file(&vp) else {
            return;
        };
        let mut sync_state = load_docs_sync_state(&vp);
        let mut sync_dirty = false;
        let mut to_publish: Vec<(ShareEntry, DocDeleteOp)> = Vec::new();

        for (vault_rel, is_dir) in items_vec {
            for share in &state.shares {
                let Some(share_rel) = vault_rel_to_share_rel(share, &node.node_id_str, &vault_rel) else {
                    continue;
                };
                if !is_authorized_for_path(share, &node.node_id_str, &share_rel, true) {
                    continue;
                }
                let op_id = next_op_id("del");
                if !sync_state.seen_delete_ids.contains(&op_id) {
                    sync_state.seen_delete_ids.push(op_id.clone());
                }
                let created_at = now_unix_secs();
                add_local_delete_tombstone(
                    &mut sync_state,
                    &share.id,
                    &share_rel,
                    is_dir,
                    created_at,
                );
                engine
                    .forget_local_deleted_paths(&vp, &share.id, &share_rel, is_dir)
                    .await;
                sync_dirty = true;
                let op = DocDeleteOp {
                    id: op_id,
                    rel_path: share_rel,
                    is_dir,
                    sender_node_id: node.node_id_str.clone(),
                    sender_name: engine.inner.local_device_name.read().await.clone(),
                    sender_avatar_id: engine.inner.local_avatar_id.read().await.clone(),
                    created_at,
                };
                to_publish.push((share.clone(), op));
            }
        }
        if sync_dirty {
            save_docs_sync_state(&vp, &sync_state);
        }
        for (share, op) in to_publish {
            engine.publish_delete_op(&app_c, &vp, &share, &op).await;
        }
    });
}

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
