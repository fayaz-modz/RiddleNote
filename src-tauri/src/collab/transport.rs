use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

fn log_rate_limited(bucket: &str, msg: &str) {
    static LAST_LOGS: OnceLock<std::sync::Mutex<HashMap<String, u64>>> = OnceLock::new();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let map = LAST_LOGS.get_or_init(|| std::sync::Mutex::new(HashMap::new()));
    if let Ok(mut guard) = map.lock() {
        let prev = guard.get(bucket).copied().unwrap_or(0);
        if now.saturating_sub(prev) >= 5 {
            guard.insert(bucket.to_string(), now);
            eprintln!("{msg}");
        }
    }
}

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use futures_lite::StreamExt;
use iroh::endpoint::Connection;
use iroh::protocol::Router;
use iroh::{Endpoint, EndpointAddr, EndpointId, SecretKey};
use iroh_blobs::store::fs::FsStore;
use iroh_blobs::BlobsProtocol;
use iroh_docs::protocol::Docs;
use iroh_gossip::api::{Event as GossipEvent, GossipSender};
use iroh_gossip::net::Gossip;
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::Mutex;
use yrs::updates::encoder::Encode;
use yrs::{ReadTxn, StateVector, Transact};

use super::crdt::{
    apply_text_diff, apply_updates, device_client_id, doc_full_state, doc_is_empty_sv, doc_text,
    new_device_doc, seed_client_id, seed_doc_if_empty,
};
use super::docs_sync::{add_local_delete_tombstone, PREFIX_CRDT};
use super::paths::*;
use super::crdt;
use super::store::*;
use super::types::*;
use super::host::{CollabHost, TauriCollabHost};
use super::{
    apply_share_ticket_updates, clear_removed_trusted, load_or_create_secret_key_in, parse_invite,
    parse_topic_id, peers_including_owner, resolve_vault_rel_target, share_ticket_sync_for_peer,
    upsert_trusted_device, is_share_pending_mount, CollabEngine, IrohNode, SyncProtocolHandler, BLOBS_DIR_NAME, DOCS_DIR_NAME,
};

impl CollabEngine {
    pub(crate) async fn load_collab_file_hot(&self, vault_path: &str) -> Result<CollabFileState, String> {
        let now = now_unix_secs();
        {
            let guard = self.inner.hot_collab_cache.lock().await;
            if let Some((ref vp, ts, ref state)) = *guard {
                if vp == vault_path && now.saturating_sub(ts) < 2 {
                    return Ok(state.clone());
                }
            }
        }
        let state = load_collab_file(vault_path)?;
        *self.inner.hot_collab_cache.lock().await = Some((vault_path.to_string(), now, state.clone()));
        Ok(state)
    }

    pub(crate) async fn share_sync_lock(&self, vault_path: &str, share_id: &str) -> Arc<Mutex<()>> {
        let mut locks = self.inner.share_sync_locks.lock().await;
        locks
            .entry((vault_path.to_string(), share_id.to_string()))
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    }

    pub(crate) async fn ensure_node(&self, app: &AppHandle) -> Result<Arc<IrohNode>, String> {
        self.ensure_node_with_host(&TauriCollabHost(app.clone())).await
    }

    pub(crate) async fn ensure_node_with_host(&self, host: &dyn CollabHost) -> Result<Arc<IrohNode>, String> {
        let mut guard = self.inner.node.lock().await;
        if let Some(existing) = guard.as_ref() {
            return Ok(existing.clone());
        }

        let app_data = host
            .app_data_dir()
            .map_err(|e| format!("Missing app data dir: {e}"))?;
        let blobs_dir = app_data.join(BLOBS_DIR_NAME);
        let docs_dir = app_data.join(DOCS_DIR_NAME);
        fs::create_dir_all(&blobs_dir).map_err(|e| e.to_string())?;
        fs::create_dir_all(&docs_dir).map_err(|e| e.to_string())?;

        let secret_key = load_or_create_secret_key_in(&app_data)?;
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
            app: host.tauri_app().cloned(),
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

    pub(super) async fn get_sync_conn(
        &self,
        node: &IrohNode,
        peer: EndpointId,
        timeout_ms: u64,
    ) -> Result<Connection, String> {
        {
            let conns = self.inner.sync_conns.lock().await;
            if let Some(existing) = conns.get(&peer) {
                if existing.close_reason().is_none() {
                    return Ok(existing.clone());
                }
            }
        }
        let connect_fut = node.endpoint.connect(EndpointAddr::from(peer), SYNC_ALPN);
        let conn = match tokio::time::timeout(Duration::from_millis(timeout_ms), connect_fut).await {
            Ok(Ok(c)) => c,
            Ok(Err(e)) => return Err(format!("Connect failed: {e}")),
            Err(_) => return Err("Peer connect timed out".to_string()),
        };
        self.inner.sync_conns.lock().await.insert(peer, conn.clone());
        Ok(conn)
    }

    pub(super) async fn send_live_preview(
        &self,
        app: &AppHandle,
        share: &ShareEntry,
        msg: GossipMessage,
    ) {
        let Ok(node) = self.ensure_node(app).await else {
            return;
        };
        let Ok(bytes) = serde_json::to_vec(&msg) else {
            return;
        };
        let peers = Self::peer_ids_for_share(share, &node.node_id_str);
        for peer in peers {
            let slot = self
                .inner
                .preview_slots
                .lock()
                .await
                .entry(peer)
                .or_default()
                .clone();
            *slot.pending.lock().await = Some(bytes.clone());
            if slot
                .sending
                .compare_exchange(
                    false,
                    true,
                    std::sync::atomic::Ordering::SeqCst,
                    std::sync::atomic::Ordering::SeqCst,
                )
                .is_err()
            {
                continue;
            }
            let eng = self.clone();
            let node_c = node.clone();
            tauri::async_runtime::spawn(async move {
                loop {
                    let next = slot.pending.lock().await.take();
                    let Some(frame) = next else {
                        slot.sending
                            .store(false, std::sync::atomic::Ordering::SeqCst);
                        if slot.pending.lock().await.is_some()
                            && slot
                                .sending
                                .compare_exchange(
                                    false,
                                    true,
                                    std::sync::atomic::Ordering::SeqCst,
                                    std::sync::atomic::Ordering::SeqCst,
                                )
                                .is_ok()
                        {
                            continue;
                        }
                        break;
                    };
                    eng.send_preview_frame(&node_c, peer, frame).await;
                }
            });
        }
    }

    async fn send_preview_frame(&self, node: &IrohNode, peer: EndpointId, frame: Vec<u8>) {
        let conn = {
            let cached = self
                .inner
                .cursor_conns
                .lock()
                .await
                .get(&peer)
                .filter(|c| c.close_reason().is_none())
                .cloned();
            if let Some(c) = cached {
                c
            } else {
                let connect_fut = node.endpoint.connect(EndpointAddr::from(peer), SYNC_ALPN);
                match tokio::time::timeout(Duration::from_millis(800), connect_fut).await {
                    Ok(Ok(c)) => {
                        self.inner.cursor_conns.lock().await.insert(peer, c.clone());
                        c
                    }
                    _ => return,
                }
            }
        };
        if let Some(max_sz) = conn.max_datagram_size() {
            if frame.len() <= max_sz {
                if let Err(e) = conn.send_datagram(frame.into()) {
                    log_rate_limited(
                        "lp-dg-err",
                        &format!("[collab:preview] datagram failed to {peer}: {e}"),
                    );
                    self.inner.cursor_conns.lock().await.remove(&peer);
                }
                return;
            }
        }
        // Frame exceeds QUIC datagram MTU: send losslessly on a uni-stream
        // inside the same pooled connection (zero head-of-line blocking, zero Y.Doc).
        match tokio::time::timeout(Duration::from_millis(1200), conn.open_uni()).await {
            Ok(Ok(mut send)) => {
                let write_ok = tokio::time::timeout(
                    Duration::from_millis(1200),
                    send.write_all(&frame),
                )
                .await;
                if matches!(write_ok, Ok(Ok(()))) {
                    let _ = send.finish();
                } else {
                    log_rate_limited(
                        "lp-uni-write",
                        &format!("[collab:preview] uni write failed/timed out to {peer}"),
                    );
                }
            }
            _ => {
                log_rate_limited(
                    "lp-uni-open",
                    &format!("[collab:preview] uni open failed/timed out to {peer}"),
                );
                self.inner.cursor_conns.lock().await.remove(&peer);
            }
        }
    }

    pub(super) async fn send_cursor_datagram(
        &self,
        node: &IrohNode,
        peer: EndpointId,
        msg: &GossipMessage,
    ) {
        let Ok(bytes) = serde_json::to_vec(msg) else {
            return;
        };
        // Respect QUIC datagram MTU so oversized drafts simply drop instead of stalling.
        if let Some(conn) = self
            .inner
            .cursor_conns
            .lock()
            .await
            .get(&peer)
            .filter(|c| c.close_reason().is_none())
            .cloned()
        {
            if let Some(max_sz) = conn.max_datagram_size() {
                if bytes.len() > max_sz {
                    log_rate_limited(
                        "dg-oversized",
                        &format!(
                            "[collab:datagram] dropped oversized packet ({}B > max {}B) to {peer}",
                            bytes.len(),
                            max_sz
                        ),
                    );
                    return;
                }
            }
            if let Err(e) = conn.send_datagram(bytes.into()) {
                log_rate_limited(
                    "dg-send-err",
                    &format!("[collab:datagram] send failed to {peer}: {e}"),
                );
                self.inner.cursor_conns.lock().await.remove(&peer);
            }
            return;
        }
        let connect_fut = node.endpoint.connect(EndpointAddr::from(peer), SYNC_ALPN);
        match tokio::time::timeout(Duration::from_millis(800), connect_fut).await {
            Ok(Ok(c)) => {
                if let Some(max_sz) = c.max_datagram_size() {
                    if bytes.len() > max_sz {
                        log_rate_limited(
                            "dg-oversized",
                            &format!(
                                "[collab:datagram] dropped oversized packet ({}B > max {}B) to {peer}",
                                bytes.len(),
                                max_sz
                            ),
                        );
                        self.inner.cursor_conns.lock().await.insert(peer, c);
                        return;
                    }
                }
                if let Err(e) = c.send_datagram(bytes.into()) {
                    log_rate_limited(
                        "dg-send-err",
                        &format!("[collab:datagram] initial send failed to {peer}: {e}"),
                    );
                }
                self.inner.cursor_conns.lock().await.insert(peer, c);
            }
            Ok(Err(e)) => {
                log_rate_limited(
                    "dg-connect-err",
                    &format!("[collab:datagram] connect failed to {peer}: {e}"),
                );
            }
            Err(_) => {
                log_rate_limited(
                    "dg-connect-timeout",
                    &format!("[collab:datagram] connect timed out to {peer}"),
                );
            }
        }
    }

    pub(super) async fn send_request_with_timeout_pooled(
        &self,
        node: &IrohNode,
        peer: EndpointId,
        req: &SyncWireRequest,
        timeout_ms: u64,
    ) -> Result<SyncWireResponse, String> {
        let req_bytes = serde_json::to_vec(req).map_err(|e| e.to_string())?;
        for attempt in 0..2 {
            let conn = self.get_sync_conn(node, peer, timeout_ms).await?;
            let res = tokio::time::timeout(Duration::from_millis(timeout_ms), async {
                let (mut send, mut recv) = conn
                    .open_bi()
                    .await
                    .map_err(|e| format!("Stream open failed: {e}"))?;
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
            })
            .await;
            match res {
                Ok(Ok(resp)) => return Ok(resp),
                Ok(Err(e)) => {
                    self.inner.sync_conns.lock().await.remove(&peer);
                    if attempt == 1 {
                        return Err(e);
                    }
                }
                Err(_) => {
                    self.inner.sync_conns.lock().await.remove(&peer);
                    return Err("Peer request timed out".to_string());
                }
            }
        }
        Err("Peer request failed".to_string())
    }

    pub(super) async fn send_request_with_timeout(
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

    pub(super) async fn send_request(
        node: &IrohNode,
        peer: EndpointId,
        req: &SyncWireRequest,
    ) -> Result<SyncWireResponse, String> {
        Self::send_request_with_timeout(node, peer, req, 15_000).await
    }

    pub(crate) async fn force_rejoin_share(&self, app: &AppHandle, share: &ShareEntry) {
        self.inner.topics.lock().await.remove(&share.topic_id);
        self.inner.joined_topic_peers.lock().await.remove(&share.topic_id);
        self.inner.gossip_neighbors.lock().await.remove(&share.topic_id);
        let _ = self.ensure_topic_sender(app, share).await;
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
            let now = now_unix_secs();
            let has_neighbors = self
                .inner
                .gossip_neighbors
                .lock()
                .await
                .get(&share.topic_id)
                .map(|s| !s.is_empty())
                .unwrap_or(false);
            let last_rx = self
                .inner
                .last_topic_rx
                .lock()
                .await
                .get(&share.topic_id)
                .copied()
                .unwrap_or(0);
            let stale_no_neighbors = !has_neighbors && now.saturating_sub(last_rx) > 12;
            if stale_no_neighbors {
                self.inner.topics.lock().await.remove(&share.topic_id);
                self.inner.joined_topic_peers.lock().await.remove(&share.topic_id);
                self.inner.gossip_neighbors.lock().await.remove(&share.topic_id);
            } else {
                let mut new_peers = Vec::new();
                {
                    let mut joined = self.inner.joined_topic_peers.lock().await;
                    let set = joined.entry(share.topic_id.clone()).or_default();
                    for p in &peer_ids {
                        if set.insert(*p) || !has_neighbors {
                            new_peers.push(*p);
                        }
                    }
                }
                if !new_peers.is_empty() {
                    let s = sender.lock().await;
                    let _ = tokio::time::timeout(
                        Duration::from_millis(800),
                        s.join_peers(new_peers),
                    )
                    .await;
                }
                return Ok(sender);
            }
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
        let my_sender = sender_arc.clone();
        tauri::async_runtime::spawn(async move {
            while let Some(item) = receiver.next().await {
                let is_current = {
                    let topics = engine.inner.topics.lock().await;
                    topics
                        .get(&topic_hex)
                        .map(|cur| Arc::ptr_eq(cur, &my_sender))
                        .unwrap_or(false)
                };
                if !is_current {
                    return;
                }
                let Ok(event) = item else {
                    break;
                };
                match event {
                    GossipEvent::NeighborUp(peer) => {
                        engine
                            .inner
                            .last_topic_rx
                            .lock()
                            .await
                            .insert(topic_hex.clone(), now_unix_secs());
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
                        engine
                            .inner
                            .last_topic_rx
                            .lock()
                            .await
                            .insert(topic_hex.clone(), now_unix_secs());
                        if let Ok(gossip_msg) = serde_json::from_slice::<GossipMessage>(&msg.content) {
                            let eng = engine.clone();
                            let app_c = app_clone.clone();
                            tauri::async_runtime::spawn(async move {
                                eng.handle_live_message(&app_c, gossip_msg).await;
                            });
                        }
                    }
                    _ => {}
                }
            }
            let should_clear = {
                let mut topics = engine.inner.topics.lock().await;
                if topics
                    .get(&topic_hex)
                    .map(|cur| Arc::ptr_eq(cur, &my_sender))
                    .unwrap_or(false)
                {
                    topics.remove(&topic_hex);
                    true
                } else {
                    false
                }
            };
            if should_clear {
                engine.inner.joined_topic_peers.lock().await.remove(&topic_hex);
                engine.inner.gossip_neighbors.lock().await.remove(&topic_hex);
            }
        });

        Ok(sender_arc)
    }

    pub(super) async fn broadcast_live_message(&self, app: &AppHandle, share: &ShareEntry, msg: GossipMessage) {
        let Ok(node) = self.ensure_node(app).await else {
            return;
        };
        let is_ephemeral = matches!(msg, GossipMessage::Awareness { .. });
        // Ephemeral live state (cursors, selections, draft strokes) uses true
        // unreliable UDP-style QUIC datagrams — zero backlog, zero gossip queue,
        // zero head-of-line blocking, safe to drop frames.
        if is_ephemeral {
            let peers = Self::peer_ids_for_share(share, &node.node_id_str);
            for peer in peers {
                let eng = self.clone();
                let node_c = node.clone();
                let msg_c = msg.clone();
                tauri::async_runtime::spawn(async move {
                    eng.send_cursor_datagram(&node_c, peer, &msg_c).await;
                });
            }
            return;
        }
        let also_direct = matches!(
            msg,
            GossipMessage::DbCursor { .. }
                | GossipMessage::DocUpdate { .. }
                | GossipMessage::Presence { .. }
        );
        let mut gossip_sent = false;
        if let Ok(sender_arc) = self.ensure_topic_sender(app, share).await {
            if let Ok(bytes) = serde_json::to_vec(&msg) {
                let sender = sender_arc.lock().await;
                let bres = tokio::time::timeout(
                    Duration::from_millis(800),
                    sender.broadcast(bytes.into()),
                )
                .await;
                if matches!(bres, Ok(Ok(()))) {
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
        // Durable messages + Presence ride the pooled SYNC_ALPN QUIC connection
        // (zero handshake storm). Ephemeral cursors stay on gossip with a 1-slot
        // pooled fallback when gossip has no live neighbors.
        if also_direct || !gossip_sent {
            static DIRECT_LIVE_SEM: std::sync::OnceLock<tokio::sync::Semaphore> =
                std::sync::OnceLock::new();
            let sem = DIRECT_LIVE_SEM.get_or_init(|| tokio::sync::Semaphore::new(4));
            let peers = Self::peer_ids_for_share(share, &node.node_id_str);
            let req = SyncWireRequest::LiveMsg { msg };
            for peer in peers {
                let Ok(permit) = sem.try_acquire() else {
                    break;
                };
                let eng = self.clone();
                let node_c = node.clone();
                let req_c = req.clone();
                tauri::async_runtime::spawn(async move {
                    let _permit = permit;
                    let _ = eng
                        .send_request_with_timeout_pooled(&node_c, peer, &req_c, 2_500)
                        .await;
                });
            }
        }
    }

    pub(super) async fn broadcast_presence(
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

    pub(super) async fn handle_live_message(&self, app: &AppHandle, msg: GossipMessage) {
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
                if let Ok(state) = self.load_collab_file_hot(&vp).await {
                    let Some(share) = state.shares.iter().find(|s| s.id == share_id) else {
                        return;
                    };
                    if !is_authorized_for_path(share, &sender_id, &clean_p, true) {
                        return;
                    }
                    self.mark_peer_online(app, Some(&vp), &sender_id, Some((&share_id, &clean_p)))
                        .await;
                    let did_change;
                    match BASE64.decode(&update_b64) {
                        Ok(bytes) => {
                            let key = (vp.clone(), share_id.clone(), clean_p.clone());
                            did_change = self
                                .inner
                                .doc_registry
                                .lock()
                                .await
                                .apply_remote_updates(&key, &local_id, &[bytes])
                                .0;
                        }
                        Err(e) => {
                            eprintln!(
                                "[collab:rx] invalid DocUpdate base64 for {clean_p} from {sender_id}: {e}"
                            );
                            return;
                        }
                    }
                    if !did_change {
                        return;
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
                    if let Ok(state) = self.load_collab_file_hot(vp).await {
                        if let Some(share) = state.shares.iter().find(|s| s.id == share_id) {
                            let allowed = sender_id == share.owner_node_id
                                || share.peers.iter().any(|p| p.node_id == sender_id);
                            if !allowed {
                                return;
                            }
                        }
                    }
                }
                let clean_p = clean_rel(&rel_path);
                self.mark_peer_online(
                    app,
                    vault_path.as_deref(),
                    &sender_id,
                    Some((&share_id, &clean_p)),
                )
                .await;
                let _ = app.emit(
                    "collab-awareness",
                    serde_json::json!({
                        "shareId": share_id,
                        "relPath": clean_p,
                        "senderId": sender_id,
                        "updateB64": update_b64,
                    }),
                );
            }
            GossipMessage::LivePreview {
                share_id,
                rel_path,
                sender_id,
                payload_json,
            } => {
                if sender_id == local_id {
                    return;
                }
                if let Some(ref vp) = vault_path {
                    if let Ok(state) = self.load_collab_file_hot(vp).await {
                        if let Some(share) = state.shares.iter().find(|s| s.id == share_id) {
                            let allowed = sender_id == share.owner_node_id
                                || share.peers.iter().any(|p| p.node_id == sender_id);
                            if !allowed {
                                return;
                            }
                        }
                    }
                }
                let clean_p = clean_rel(&rel_path);
                self.mark_peer_online(
                    app,
                    vault_path.as_deref(),
                    &sender_id,
                    Some((&share_id, &clean_p)),
                )
                .await;
                let _ = app.emit(
                    "collab-live-preview",
                    serde_json::json!({
                        "shareId": share_id,
                        "relPath": clean_p,
                        "senderId": sender_id,
                        "payloadJson": payload_json,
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
                let clean_p = clean_rel(&rel_path);
                self.mark_peer_online(
                    app,
                    vault_path.as_deref(),
                    &sender_id,
                    Some((&share_id, &clean_p)),
                )
                .await;
                let _ = app.emit(
                    "collab-presence",
                    serde_json::json!({
                        "shareId": share_id,
                        "relPath": clean_p,
                        "senderId": sender_id,
                    }),
                );
            }
            GossipMessage::DbOps {
                share_id,
                rel_path,
                sender_id,
                ops_json,
            } => {
                if sender_id == local_id {
                    return;
                }
                let Some(vp) = vault_path else {
                    return;
                };
                let clean_p = clean_rel(&rel_path);
                let Ok(state) = load_collab_file(&vp) else {
                    return;
                };
                let Some(share) = state.shares.iter().find(|s| s.id == share_id) else {
                    return;
                };
                if !is_authorized_for_path(share, &sender_id, &clean_p, true) {
                    return;
                }
                self.mark_peer_online(app, Some(&vp), &sender_id, Some((&share_id, &clean_p)))
                    .await;
                if let Ok(ops) = serde_json::from_str::<Vec<crate::database::Op>>(&ops_json) {
                    self.apply_remote_db_ops_to_share(app, &vp, share, &local_id, &clean_p, &ops)
                        .await;
                }
            }
            GossipMessage::DbCursor {
                share_id,
                rel_path,
                sender_id,
                sender_name,
                table_id,
                row_id,
                column_id,
                seq,
            } => {
                if sender_id == local_id {
                    return;
                }
                let clean_p = clean_rel(&rel_path);
                self.mark_peer_online(
                    app,
                    vault_path.as_deref(),
                    &sender_id,
                    Some((&share_id, &clean_p)),
                )
                .await;
                let _ = app.emit(
                    "collab-db-cursor",
                    serde_json::json!({
                        "shareId": share_id,
                        "relPath": clean_p,
                        "senderId": sender_id,
                        "senderName": sender_name,
                        "tableId": table_id,
                        "rowId": row_id,
                        "columnId": column_id,
                        "seq": seq,
                    }),
                );
            }
        }
    }

}
