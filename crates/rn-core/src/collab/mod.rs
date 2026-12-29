pub mod crdt;
pub(crate) mod doc_registry;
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
use iroh_gossip::api::GossipSender;
use iroh_gossip::net::Gossip;
use iroh_gossip::proto::TopicId;
use tokio::sync::{Mutex, RwLock};


pub const SYNC_V2_ALPN: &[u8] = b"riddlenote/sync/2";

pub type SyncV2AcceptFn = Arc<
    dyn Fn(Connection) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>
        + Send
        + Sync,
>;

/// Callback invoked by `CollabEngine` when a share sync or rescan+sync is requested
/// (e.g. "Sync now" button, remote `SyncTrigger`, share mount, or offer accept).
/// Arguments: `(vault_path, share_id, do_rescan)`.
pub type SyncV2TriggerFn = Arc<
    dyn Fn(
            String,
            String,
            bool,
        ) -> std::pin::Pin<
            Box<dyn std::future::Future<Output = Result<CollabSyncResult, String>> + Send>,
        >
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

    /// Register the host callback that runs `rn-sync` v2 rescan + peer sync passes
    /// whenever `CollabEngine::rescan_and_sync_share` or `sync_share_internal` is invoked.
    pub fn register_sync_v2_trigger(&self, trigger: SyncV2TriggerFn) {
        if let Ok(mut guard) = self.inner.sync_v2_trigger.write() {
            *guard = Some(trigger);
        }
    }

    /// Enable or disable low-power background/daemon mode (zero periodic peer pings;
    /// purely event-driven wakeups for joins/syncs).
    pub fn set_background_mode(&self, background: bool) {
        self.inner
            .background_mode
            .store(background, std::sync::atomic::Ordering::SeqCst);
        self.inner.wake_loop.notify_waiters();
    }

    /// Rebind the shared Iroh endpoint sockets and evict stale pooled collab QUIC
    /// connections after an Android Doze wake, network switch, or foreground resume.
    pub async fn handle_network_or_foreground_resume(&self) {
        self.inner.sync_conns.lock().await.clear();
        self.inner.cursor_conns.lock().await.clear();
        let node_opt = self.inner.node.lock().await.clone();
        if let Some(node) = node_opt {
            node.endpoint.network_change().await;
        }
        self.inner.wake_loop.notify_waiters();
    }

    /// Wake the background loop immediately (e.g. when a new outgoing join is started).
    pub fn wake_background_loop(&self) {
        self.inner.wake_loop.notify_waiters();
    }

    /// Gracefully shut down the underlying iroh router & endpoint and clear cached connections.
    pub async fn shutdown(&self) {
        self.inner
            .shutting_down
            .store(true, std::sync::atomic::Ordering::SeqCst);
        self.inner.schedule_changed.notify_waiters();
        self.inner.wake_loop.notify_waiters();
        *self.inner.active_vault.write().await = None;
        self.inner.sync_conns.lock().await.clear();
        self.inner.cursor_conns.lock().await.clear();
        self.inner.topics.lock().await.clear();
        let node_opt = self.inner.node.lock().await.take();
        if let Some(arc_node) = node_opt {
            let _ = tokio::time::timeout(
                std::time::Duration::from_secs(2),
                arc_node.endpoint.close(),
            )
            .await;
            if let Ok(owned) = Arc::try_unwrap(arc_node) {
                let _ = tokio::time::timeout(
                    std::time::Duration::from_secs(2),
                    owned._router.shutdown(),
                )
                .await;
            }
        }
    }

    /// Exchange share membership (`peers` + `removed_peers`) with a single peer over `SYNC_ALPN`.
    /// Returns `Ok(true)` if local `collab.json` was updated with new or updated peer info.
    pub async fn sync_membership_with_peer(
        &self,
        host: &Arc<dyn host::CollabHost>,
        vault_path: &str,
        share_id: &str,
        peer_node_id: &str,
    ) -> Result<bool, String> {
        let node = self.ensure_node(host).await?;
        if peer_node_id.trim().is_empty() || peer_node_id == node.node_id_str {
            return Ok(false);
        }
        let peer_ep = peer_node_id
            .parse::<EndpointId>()
            .map_err(|e| format!("Invalid peer node id: {e}"))?;
        let state = load_collab_file(vault_path)?;
        let Some(share) = state.shares.iter().find(|s| s.id == share_id).cloned() else {
            return Ok(false);
        };
        let true_owner = if share.owner_node_id.is_empty() {
            node.node_id_str.clone()
        } else {
            share.owner_node_id.clone()
        };
        let req = SyncWireRequest::SyncMembership {
            share_id: share.id.clone(),
            sender_node_id: node.node_id_str.clone(),
            owner_node_id: true_owner,
            owner_name: share.owner_name.clone(),
            peers: peers_including_owner(&share.owner_node_id, &share.owner_name, &share.peers),
            removed_peers: share.removed_peers.clone(),
        };
        let resp = Self::send_request_with_timeout(&node, peer_ep, &req, 12_000).await?;
        let (resp_share_id, owner_name, peers, removed_peers) = match resp {
            SyncWireResponse::MembershipState {
                share_id,
                owner_node_id: _,
                owner_name,
                peers,
                removed_peers,
            } => (share_id, owner_name, peers, removed_peers),
            SyncWireResponse::Error { message } => return Err(message),
            other => return Err(format!("Unexpected membership response: {other:?}")),
        };
        if resp_share_id != share_id {
            return Ok(false);
        }
        let mut fresh = load_collab_file(vault_path)?;
        let changed = merge_share_membership(
            &mut fresh,
            share_id,
            peer_node_id,
            &node.node_id_str,
            &owner_name,
            &peers,
            &removed_peers,
        );
        if changed {
            save_collab_file(vault_path, &fresh)?;
            self.emit_state(host, vault_path).await;
        }
        Ok(changed)
    }

    /// Register a vault path with `CollabEngine` so multi-vault `sync/1` and live collab
    /// messages can route by `share_id` even when the vault is not `active_vault`.
    pub async fn register_vault(&self, vault_path: &str) {
        let trimmed = vault_path.trim();
        if trimmed.is_empty() {
            return;
        }
        self.inner
            .known_vaults
            .write()
            .await
            .insert(trimmed.to_string());
    }

    /// Resolve which open/known vault owns `share_id`, preferring `active_vault` first
    /// and falling back to all registered vaults so secondary vaults never drop live
    /// collab or membership frames.
    pub async fn resolve_vault_for_share(&self, share_id: &str) -> Option<String> {
        let active = self.inner.active_vault.read().await.clone();
        if let Some(ref vp) = active {
            if let Ok(st) = load_collab_file(vp) {
                if st.shares.iter().any(|s| s.id == share_id) {
                    return Some(vp.clone());
                }
            }
        }
        let known: Vec<String> = self
            .inner
            .known_vaults
            .read()
            .await
            .iter()
            .cloned()
            .collect();
        for vp in known {
            if active.as_deref() == Some(vp.as_str()) {
                continue;
            }
            if let Ok(st) = load_collab_file(&vp) {
                if st.shares.iter().any(|s| s.id == share_id) {
                    return Some(vp);
                }
            }
        }
        active
    }

    /// Bridge a `sync/2` disk update into any open live collab `yrs::Doc` for `vault_rel_path`.
    /// Strictly idempotent: if the open `yrs::Doc` already matches disk bytes (or its
    /// `last_disk_hash` already matches), this is a zero-op so live collab + sync/2 never
    /// double-apply or echo each other. When an offline peer's edits arrive via `sync/2`,
    /// this diffs them into the live `yrs::Doc` and emits `collab-doc-update` so active
    /// editors converge without overwriting the offline peer's work.
    pub async fn reconcile_synced_file(
        &self,
        host: &Arc<dyn host::CollabHost>,
        vault_path: &str,
        vault_rel_path: &str,
    ) -> bool {
        let clean_p = clean_rel(vault_rel_path);
        if clean_p.is_empty()
            || clean_p.ends_with(".rdb")
            || is_json_rel_path(&clean_p)
        {
            return false;
        }
        let Ok(state) = load_collab_file(vault_path) else {
            return false;
        };
        let local_id = {
            let guard = self.inner.node.lock().await;
            guard
                .as_ref()
                .map(|n| n.node_id_str.clone())
                .unwrap_or_default()
        };
        let abs = std::path::Path::new(vault_path).join(&clean_p);
        let Ok(disk_content) = std::fs::read_to_string(&abs) else {
            return false;
        };
        let disk_hash = blake3::hash(disk_content.as_bytes()).to_hex().to_string();

        let open_presence = self.inner.presence.lock().await.clone();
        let peer_statuses = self.inner.peer_statuses.lock().await.clone();

        let mut any_reconciled = false;
        for share in &state.shares {
            let Some(share_rel) = vault_rel_to_share_rel(share, &local_id, &clean_p) else {
                continue;
            };
            let key = (vault_path.to_string(), share.id.clone(), share_rel.clone());
            let is_open_locally = open_presence
                .get(&share.id)
                .map(|p| p == &share_rel)
                .unwrap_or(false);
            if !is_open_locally {
                // Single-actor boundary: disk (rn-sync v2) is authoritative for closed files.
                // Evict any cached yrs::Doc instead of synthesizing Rust-clientID diffs that
                // collide with live gossip DocUpdates and duplicate text on reopen.
                self.inner.doc_registry.lock().await.remove(&key);
                rn_sync::debug_log::log(
                    "collab",
                    &format!("reconcile_synced_file evicted_closed rel={} disk={}", share_rel, disk_content.len()),
                );
                continue;
            }
            let live_with_remote_peer = peer_statuses.values().any(|ps| {
                ps.online && ps.open_files.get(&share.id).map(|p| p == &share_rel).unwrap_or(false)
            });
            let delta_b64_opt = {
                use yrs::updates::encoder::Encode;
                use yrs::{ReadTxn, Transact};
                let mut reg = self.inner.doc_registry.lock().await;
                let Some(doc) = reg.get(&key) else {
                    continue;
                };
                if reg.last_disk_hash(&key).as_deref() == Some(disk_hash.as_str()) {
                    continue;
                }
                let existing = crdt::doc_text(&doc);
                if existing == disk_content {
                    reg.ack_disk_snapshot(&key, &local_id, &disk_content);
                    continue;
                }
                if live_with_remote_peer {
                    // During active live collab, GossipMessage::DocUpdate is the sole live
                    // authority; never inject delayed rn-sync autosaves under a second clientID.
                    continue;
                }
                let target_text = match reg.last_disk_text(&key) {
                    Some(base) if existing != base => {
                        if disk_content == base {
                            continue;
                        }
                        crdt::merge_text_three_way(&base, &existing, &disk_content)
                    }
                    _ => disk_content.clone(),
                };
                if target_text == existing {
                    reg.ack_disk_snapshot(&key, &local_id, &disk_content);
                    continue;
                }
                let before_sv = doc.transact().state_vector();
                let changed = crdt::apply_text_diff(&doc, &target_text);
                reg.ack_disk_snapshot(&key, &local_id, &disk_content);
                if !changed {
                    continue;
                }
                let delta = doc.transact().encode_diff_v1(&before_sv);
                if delta.is_empty() {
                    None
                } else {
                    Some(BASE64.encode(delta))
                }
            };
            if let Some(update_b64) = delta_b64_opt {
                any_reconciled = true;
                // Update only the local open editor; never re-broadcast sync/2 arrivals back
                // over live gossip (other peers receive the canonical state via sync/2, and
                // echoing a locally synthesized yrs diff causes save->sync->save duplication loops).
                let _ = host.emit_event(
                    "collab-doc-update",
                    serde_json::json!({
                        "shareId": share.id,
                        "relPath": share_rel,
                        "senderId": "sync-v2",
                        "updateB64": update_b64,
                    }),
                );
            }
        }
        any_reconciled
    }

    /// Gossip membership for a share with all other known peers concurrently
    /// (best-effort, skips offline peers without sequential timeout stalls).
    /// Returns the count of peers whose response updated local `collab.json`.
    pub async fn gossip_share_membership(
        &self,
        host: &Arc<dyn host::CollabHost>,
        vault_path: &str,
        share_id: &str,
    ) -> Result<usize, String> {
        let node = self.ensure_node(host).await?;
        let state = load_collab_file(vault_path)?;
        let Some(share) = state.shares.iter().find(|s| s.id == share_id).cloned() else {
            return Ok(0);
        };
        let targets = share_peer_set(&share, &node.node_id_str);
        if targets.is_empty() {
            return Ok(0);
        }
        let mut join_set = tokio::task::JoinSet::new();
        for peer_id in targets {
            let eng = self.clone();
            let host_c = host.clone();
            let vp = vault_path.to_string();
            let sid = share_id.to_string();
            join_set.spawn(async move {
                matches!(
                    tokio::time::timeout(
                        std::time::Duration::from_secs(4),
                        eng.sync_membership_with_peer(&host_c, &vp, &sid, &peer_id),
                    )
                    .await,
                    Ok(Ok(true))
                )
            });
        }
        let mut updates = 0usize;
        while let Some(res) = join_set.join_next().await {
            if matches!(res, Ok(true)) {
                updates += 1;
            }
        }
        Ok(updates)
    }
}

/// Deterministically merge incoming share membership (`peers` + owner-issued `removed_peers`)
/// into local `CollabFileState` for `share_id`.
/// Enables transitive A/B/C gossip: when A is offline while B approves C, and C later goes
/// offline while A & B sync, A learns about C from B and adds C to `share.peers` and
/// `trusted_devices`.
pub fn merge_share_membership(
    state: &mut CollabFileState,
    share_id: &str,
    remote_peer: &str,
    local_node_id: &str,
    remote_owner_name: &str,
    remote_peers: &[SharePeerPermission],
    remote_removed: &[RemovedPeerTombstone],
) -> bool {
    let Some(share_idx) = state.shares.iter().position(|s| s.id == share_id) else {
        return false;
    };
    let owner_id = {
        let s = &state.shares[share_idx];
        if s.owner_node_id.is_empty() {
            local_node_id.to_string()
        } else {
            s.owner_node_id.clone()
        }
    };
    let sender_authorized = remote_peer == owner_id
        || state.shares[share_idx]
            .peers
            .iter()
            .any(|p| p.node_id == remote_peer);
    if !sender_authorized {
        return false;
    }

    let mut changed = false;
    let from_owner = remote_peer == owner_id;

    {
        let share = &mut state.shares[share_idx];
        if from_owner && !remote_owner_name.trim().is_empty() && share.owner_name != remote_owner_name {
            share.owner_name = remote_owner_name.to_string();
            changed = true;
        }

        // 1. Apply removal tombstones issued by the owner or an active editor
        // (enables any device to rescan/replace a reinstalled peer's ID and gossip it).
        for tomb in remote_removed {
            if tomb.node_id.is_empty() || tomb.node_id == owner_id {
                continue;
            }
            let issuer_is_editor = share
                .peers
                .iter()
                .any(|p| p.node_id == tomb.removed_by && p.role != "viewer");
            let valid_issuer = from_owner || tomb.removed_by == owner_id || issuer_is_editor;
            if !valid_issuer {
                continue;
            }
            if let Some(existing_tomb) = share
                .removed_peers
                .iter_mut()
                .find(|t| t.node_id == tomb.node_id)
            {
                if tomb.removed_at > existing_tomb.removed_at {
                    existing_tomb.removed_at = tomb.removed_at;
                    existing_tomb.removed_by = tomb.removed_by.clone();
                    changed = true;
                }
            } else {
                share.removed_peers.push(tomb.clone());
                changed = true;
            }
            let before = share.peers.len();
            share.peers.retain(|p| {
                !(p.node_id == tomb.node_id && p.updated_at <= tomb.removed_at)
            });
            if share.peers.len() != before {
                changed = true;
            }
        }
    }

    // 2. Merge active peers (LWW by `updated_at`, honoring newer tombstones).
    let mut newly_trusted: Vec<(String, String)> = Vec::new();
    {
        let share = &mut state.shares[share_idx];
        for rp in remote_peers {
            if rp.node_id.trim().is_empty() {
                continue;
            }
            let tombstoned = share
                .removed_peers
                .iter()
                .any(|t| t.node_id == rp.node_id && t.removed_at >= rp.updated_at);
            if tombstoned {
                continue;
            }
            if let Some(existing) = share.peers.iter_mut().find(|p| p.node_id == rp.node_id) {
                let should_update = rp.updated_at > existing.updated_at
                    || (from_owner && rp.updated_at >= existing.updated_at && (existing.role != rp.role || existing.allowed_paths != rp.allowed_paths));
                if should_update {
                    if !rp.name.trim().is_empty() {
                        existing.name = rp.name.clone();
                    }
                    existing.role = rp.role.clone();
                    existing.allowed_paths = rp.allowed_paths.clone();
                    if !rp.added_by.is_empty() {
                        existing.added_by = rp.added_by.clone();
                    }
                    existing.updated_at = rp.updated_at;
                    changed = true;
                } else if existing.name.trim().is_empty() && !rp.name.trim().is_empty() {
                    existing.name = rp.name.clone();
                    changed = true;
                }
            } else {
                share.peers.push(rp.clone());
                changed = true;
            }
            if rp.node_id != local_node_id {
                newly_trusted.push((rp.node_id.clone(), rp.name.clone()));
            }
        }
    }

    for (nid, name) in newly_trusted {
        if upsert_trusted_device(state, &nid, &name, "") {
            changed = true;
        }
    }

    changed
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
    pub doc_registry: Mutex<doc_registry::CrdtDocRegistry>,
    pub peer_statuses: Mutex<HashMap<String, PeerStatus>>,
    pub pending_outgoing_offers: Mutex<HashMap<(String, String, String), DirectShareOffer>>,
    pub share_sync_locks: Mutex<HashMap<(String, String), Arc<Mutex<()>>>>,
    pub sync_status: Mutex<SyncStatusPayload>,
    pub active_vault: RwLock<Option<String>>,
    pub known_vaults: RwLock<HashSet<String>>,
    pub local_device_name: RwLock<String>,
    pub local_avatar_id: RwLock<String>,
    pub presence: Mutex<HashMap<String, String>>,
    pub sync_schedule: RwLock<scheduler::SyncSchedule>,
    pub schedule_changed: tokio::sync::Notify,
    pub wake_loop: tokio::sync::Notify,
    pub pending_sync: Mutex<HashSet<(String, String)>>,
    pub loop_started: AtomicBool,
    pub background_mode: AtomicBool,
    pub shutting_down: AtomicBool,
    pub sync_now_depth: AtomicUsize,
    pub sync_v2_handler: Arc<std::sync::RwLock<Option<SyncV2AcceptFn>>>,
    pub sync_v2_trigger: Arc<std::sync::RwLock<Option<SyncV2TriggerFn>>>,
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
            doc_registry: Mutex::new(doc_registry::CrdtDocRegistry::default()),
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
            known_vaults: RwLock::new(HashSet::new()),
            local_device_name: RwLock::new("My Device".to_string()),
            local_avatar_id: RwLock::new("orbit-01".to_string()),
            presence: Mutex::new(HashMap::new()),
            sync_schedule: RwLock::new(scheduler::SyncSchedule::Always),
            schedule_changed: tokio::sync::Notify::new(),
            wake_loop: tokio::sync::Notify::new(),
            pending_sync: Mutex::new(HashSet::new()),
            loop_started: AtomicBool::new(false),
            background_mode: AtomicBool::new(false),
            shutting_down: AtomicBool::new(false),
            sync_now_depth: AtomicUsize::new(0),
            sync_v2_handler: Arc::new(std::sync::RwLock::new(None)),
            sync_v2_trigger: Arc::new(std::sync::RwLock::new(None)),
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
            added_by: owner_node_id.to_string(),
            updated_at: 0,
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
    async fn smoke_collab_v2_startup_and_state() {
        let base = std::env::temp_dir().join(format!("rn-smoke-v2-{}", now_unix_secs()));
        let vault_dir = base.join("vault");
        fs::create_dir_all(&vault_dir).unwrap();

        let secret = SecretKey::from_bytes(&[7u8; 32]);
        let endpoint = Endpoint::builder(iroh::endpoint::presets::N0)
            .secret_key(secret)
            .bind()
            .await
            .expect("bind endpoint");
        let gossip = Gossip::builder().spawn(endpoint.clone());
        let router = Router::builder(endpoint.clone())
            .accept(iroh_gossip::ALPN, gossip.clone())
            .spawn();

        let vp = vault_dir.to_string_lossy().to_string();
        let engine = CollabEngine::default();
        let resp = engine
            .state_response_full(&vp, &endpoint.id().to_string())
            .await
            .expect("state_response_full");
        assert_eq!(resp.local_node_id, endpoint.id().to_string());

        let _ = router.shutdown().await;
        let _ = fs::remove_dir_all(&base);
    }


    struct RecordingHost {
        events: std::sync::Mutex<Vec<(String, serde_json::Value)>>,
    }
    impl host::CollabHost for RecordingHost {
        fn app_data_dir(&self) -> Result<std::path::PathBuf, String> {
            Ok(std::env::temp_dir())
        }
        fn local_sync_profile(&self) -> (String, String) {
            ("test".to_string(), "orbit-01".to_string())
        }
        fn emit_event(&self, event: &str, payload: serde_json::Value) {
            self.events.lock().unwrap().push((event.to_string(), payload));
        }
        fn is_recently_written_locally(&self, _path: &std::path::Path, _within: std::time::Duration) -> bool {
            false
        }
        fn mark_recent_local_write(&self, _path: &std::path::Path) {}
    }

    #[tokio::test]
    async fn reconcile_synced_file_enforces_single_actor_boundary() {
        let base = std::env::temp_dir().join(format!("rn-reconcile-boundary-{}", now_unix_secs()));
        let _ = fs::remove_dir_all(&base);
        let vault_dir = base.join("vault");
        fs::create_dir_all(vault_dir.join(".riddlenote")).unwrap();
        let vp = vault_dir.to_string_lossy().to_string();

        let share = ShareEntry {
            id: "s1".to_string(),
            name: "Vault".to_string(),
            scope: ShareScope::Vault,
            target_path: String::new(),
            local_root: String::new(),
            share_media: false,
            topic_id: String::new(),
            owner_node_id: "owner-1".to_string(),
            owner_name: "PC".to_string(),
            namespace_id: String::new(),
            doc_ticket: String::new(),
            owner_author_id: String::new(),
            peers: vec![],
            removed_peers: vec![],
            created_at: 0,
        };
        let mut cf = CollabFileState::default();
        cf.shares.push(share);
        save_collab_file(&vp, &cf).unwrap();

        fs::write(vault_dir.join("note.md"), b"from-disk-v2\n").unwrap();

        let engine = CollabEngine::default();
        let rec = Arc::new(RecordingHost {
            events: std::sync::Mutex::new(Vec::new()),
        });
        let host: Arc<dyn host::CollabHost> = rec.clone();
        let key = (vp.clone(), "s1".to_string(), "note.md".to_string());

        // 1) Closed file: doc_registry entry MUST be evicted instead of diffed under Rust clientID.
        {
            let mut reg = engine.inner.doc_registry.lock().await;
            let doc = reg.open_or_create(&key, "local");
            crdt::seed_doc_if_empty(&doc, "s1", "note.md", "stale-cached\n");
        }
        assert!(!engine.reconcile_synced_file(&host, &vp, "note.md").await);
        assert!(!engine.inner.doc_registry.lock().await.has(&key));
        assert!(rec.events.lock().unwrap().is_empty());

        // 2) Actively open WITH an online remote peer on the same file: delayed rn-sync must NOT
        // inject a competing Rust clientID edit into the live yrs::Doc.
        {
            let mut reg = engine.inner.doc_registry.lock().await;
            let doc = reg.open_or_create(&key, "local");
            crdt::seed_doc_if_empty(&doc, "s1", "note.md", "live-typing\n");
        }
        engine
            .inner
            .presence
            .lock()
            .await
            .insert("s1".to_string(), "note.md".to_string());
        let mut open_map = HashMap::new();
        open_map.insert("s1".to_string(), "note.md".to_string());
        engine.inner.peer_statuses.lock().await.insert(
            "peer-b".to_string(),
            PeerStatus {
                node_id: "peer-b".to_string(),
                name: "Android".to_string(),
                avatar_id: String::new(),
                online: true,
                last_seen: 0,
                open_files: open_map,
            },
        );
        assert!(!engine.reconcile_synced_file(&host, &vp, "note.md").await);
        let live_text = crdt::doc_text(&engine.inner.doc_registry.lock().await.get(&key).unwrap());
        assert_eq!(live_text, "live-typing\n");
        assert!(rec.events.lock().unwrap().is_empty());

        // 3) Open SOLO (no remote peer has the file open): offline peer's rn-sync update DOES reconcile.
        engine.inner.peer_statuses.lock().await.clear();
        assert!(engine.reconcile_synced_file(&host, &vp, "note.md").await);
        let reconciled_text = crdt::doc_text(&engine.inner.doc_registry.lock().await.get(&key).unwrap());
        assert_eq!(reconciled_text, "from-disk-v2\n");
        assert_eq!(rec.events.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn closed_file_doc_sync_reconciles_disk_even_when_last_disk_hash_matches() {
        let base = std::env::temp_dir().join(format!("rn-wire-reconcile-{}", now_unix_secs()));
        let _ = fs::remove_dir_all(&base);
        let vault_dir = base.join("vault");
        fs::create_dir_all(vault_dir.join(".riddlenote")).unwrap();
        let vp = vault_dir.to_string_lossy().to_string();

        let share = ShareEntry {
            id: "s-reconcile".to_string(),
            name: "Vault".to_string(),
            scope: ShareScope::Vault,
            target_path: String::new(),
            local_root: String::new(),
            share_media: false,
            topic_id: String::new(),
            owner_node_id: "peer-a".to_string(),
            owner_name: "PC".to_string(),
            namespace_id: String::new(),
            doc_ticket: String::new(),
            owner_author_id: String::new(),
            peers: vec![SharePeerPermission {
                node_id: "peer-b".to_string(),
                name: "Android".to_string(),
                role: "editor".to_string(),
                allowed_paths: vec![],
                added_by: "peer-a".to_string(),
                updated_at: 0,
            }],
            removed_peers: vec![],
            created_at: 0,
        };
        let mut cf = CollabFileState::default();
        cf.shares.push(share);
        save_collab_file(&vp, &cf).unwrap();

        // A wrote "v0\nchange from A\n" to disk and acked disk save, while doc_registry still
        // held stale "v0\n" (e.g. tab closed before coalesced Yjs update flushed).
        let v1 = "v0\nchange from A\n";
        fs::write(vault_dir.join("note.md"), v1.as_bytes()).unwrap();

        let engine = CollabEngine::default();
        engine.register_vault(&vp).await;
        let key = (vp.clone(), "s-reconcile".to_string(), "note.md".to_string());
        {
            let mut reg = engine.inner.doc_registry.lock().await;
            let doc = reg.open_or_create(&key, "peer-a");
            crdt::seed_doc_if_empty(&doc, "s-reconcile", "note.md", "v0\n");
            // Simulate collab_ack_disk_saved having already recorded v1's hash!
            reg.ack_disk_snapshot(&key, "peer-a", v1);
        }
        // A has closed note.md (presence is empty).
        let rec = Arc::new(RecordingHost {
            events: std::sync::Mutex::new(Vec::new()),
        });
        let host: Arc<dyn host::CollabHost> = rec;

        // B opens note.md and sends CollabDocSync to A.
        let resp = engine
            .handle_sync_request(
                &host,
                "peer-b",
                SyncWireRequest::CollabDocSync {
                    share_id: "s-reconcile".to_string(),
                    rel_path: "note.md".to_string(),
                    state_vector_b64: String::new(),
                },
            )
            .await;

        match resp {
            SyncWireResponse::CollabDocState {
                has_doc: true,
                update_b64,
                ..
            } => {
                let bytes = BASE64.decode(&update_b64).unwrap();
                let b_doc = crdt::new_device_doc("peer-b", "s-reconcile", "note.md");
                crdt::apply_updates(&b_doc, &[bytes]);
                assert_eq!(crdt::doc_text(&b_doc), v1);
            }
            other => panic!("expected CollabDocState with has_doc=true, got {other:?}"),
        }
    }

    #[test]
    fn reopen_after_close_uses_only_synced_baseline_not_local_disk_hash() {
        // Exact repro of user bug:
        // 1. Synced baseline in BaselineStore is "v0\n".
        // 2. A edits to "v0\nfrom A\n", saves to disk (setting reg.last_disk_hash = H(v1)), closes.
        // 3. B opens stale "v0\n".
        // 4. A reopens: disk_hash == H(v1) == reg.last_disk_hash, peer existing_str == "v0\n" == baseline.
        //    A MUST keep "v0\nfrom A\n" (peer_matches_base = true) and NEVER revert to "v0\n"!
        let tmp = std::env::temp_dir().join(format!("rn-baseline-repro-{}", now_unix_secs()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let rfs = rn_sync::traits::RealFs::new(tmp.clone());

        let v0 = "v0\n";
        let v1 = "v0\nfrom A\n";
        let h0 = blake3::hash(v0.as_bytes()).to_hex().to_string();
        let h1 = blake3::hash(v1.as_bytes()).to_hex().to_string();
        rn_sync::baseline::BaselineStore::record_synced(
            &rfs,
            "note.md",
            "fid-1",
            &h0,
            Some(v0.as_bytes()),
        ).unwrap();

        let (entry, bytes) = rn_sync::baseline::BaselineStore::lookup(&rfs, "note.md").unwrap();
        let baseline_hash = Some(entry.hash.as_str());
        let baseline_text = bytes.and_then(|b| String::from_utf8(b).ok());

        // A's disk has v1 (unsynced), peer B's live doc has v0 (stale baseline).
        let disk_matches_base = baseline_hash == Some(h1.as_str());
        let peer_matches_base = baseline_hash == Some(h0.as_str());
        assert!(!disk_matches_base, "unsynced local edit must NEVER match synced baseline");
        assert!(peer_matches_base, "stale peer B must match synced baseline");

        // Now verify the symmetric case: A's disk is untouched at v0, peer B edited to v2.
        let v2 = "v0\nfrom B\n";
        let h2 = blake3::hash(v2.as_bytes()).to_hex().to_string();
        assert_eq!(baseline_hash == Some(h0.as_str()), true);
        assert_eq!(baseline_hash == Some(h2.as_str()), false);

        // And concurrent edits (A has v1, B has v2, baseline is v0): 3-way merge preserves both without duplication.
        let merged = commands::merge_offline_with_live(baseline_text.as_deref().unwrap(), v2, v1);
        assert!(merged.contains("from A"));
        assert!(merged.contains("from B"));
        assert_eq!(merged.matches("v0").count(), 1);
    }
}
