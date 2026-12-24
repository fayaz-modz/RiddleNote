use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering;
use std::sync::Arc;

use super::host::CollabHost;
use std::time::Duration;

use futures_lite::StreamExt;
use iroh::{EndpointAddr, EndpointId};
use yrs::ReadTxn;

use super::paths::*;
use super::store::*;
use super::types::*;
use super::{
    apply_share_ticket_updates, share_ticket_sync_for_peer,
    upsert_trusted_device, is_share_pending_mount, CollabEngine,
};

impl CollabEngine {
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
        let sync_state = load_docs_sync_state(vault_path);
        let rejected_deletes = sync_state
            .local_delete_tombstones
            .into_iter()
            .filter(|t| t.status == DeleteTombstoneStatus::Rejected)
            .map(|t| {
                let share_name = state
                    .shares
                    .iter()
                    .find(|s| s.id == t.share_id)
                    .map(|s| s.name.clone())
                    .unwrap_or_default();
                RejectedDeleteNotice {
                    op_id: t.op_id,
                    share_id: t.share_id,
                    share_name,
                    rel_path: t.rel_path,
                    is_dir: t.is_dir,
                    rejected_by: t.rejected_peers,
                    created_at: t.created_at,
                }
            })
            .collect();
        Ok(CollabStateResponse {
            local_node_id: local_node_id.to_string(),
            shares: state.shares,
            pending_requests: state.pending_requests,
            outgoing_joins: state.outgoing_joins,
            trusted_devices: state.trusted_devices,
            incoming_offers: state.incoming_offers,
            incoming_deletes: state.incoming_deletes,
            rejected_deletes,
            peer_statuses,
            sync_status,
        })
    }

    pub(crate) async fn emit_state(&self, host: &Arc<dyn CollabHost>, vault_path: &str) {
        if let Ok(node) = self.ensure_node(host).await {
            if let Ok(resp) = self.state_response_full(vault_path, &node.node_id_str).await {
                let _ = host.emit_event("collab-state-changed", serde_json::to_value(resp).unwrap_or(serde_json::Value::Null));
            }
        }
    }

    pub(crate) async fn emit_sync_status(
        &self,
        host: &Arc<dyn CollabHost>,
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
        let _ = host.emit_event("collab-sync-status", serde_json::to_value(payload).unwrap_or(serde_json::Value::Null));
    }

    pub(super) fn apply_join_accepted(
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

    pub(super) async fn poll_outgoing_joins(&self, host: &Arc<dyn CollabHost>, vault_path: &str) {
        let Ok(node) = self.ensure_node(host).await else {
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
            let poll_target = if join.inviter_node_id.trim().is_empty() {
                join.owner_node_id.as_str()
            } else {
                join.inviter_node_id.as_str()
            };
            let Ok(inviter) = poll_target.parse::<EndpointId>() else {
                continue;
            };
            let req = SyncWireRequest::JoinStatus {
                share_id: join.share_id.clone(),
                requester_node_id: node.node_id_str.clone(),
            };
            match Self::send_request_with_timeout(&node, inviter, &req, 6_000).await {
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
            self.emit_state(host, vault_path).await;
        }
    }

    pub(super) async fn ping_all_peers(&self, host: &Arc<dyn CollabHost>, vault_path: &str) {
        let Ok(node) = self.ensure_node(host).await else {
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

        let mut any_ping_ok = false;
        let mut reconnected_peers: HashSet<String> = HashSet::new();

        for peer_ep in unique_peers {
            let peer_str = peer_ep.to_string();
            let was_online = self
                .inner
                .peer_statuses
                .lock()
                .await
                .get(&peer_str)
                .map(|st| st.online)
                .unwrap_or(false);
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
            }) = self.send_request_with_timeout_pooled(&node, peer_ep, &req, 4_500).await
            {
                any_ping_ok = true;
                if !was_online {
                    reconnected_peers.insert(peer_str.clone());
                }
                self.mark_peer_online(host, Some(vault_path), &peer_str, None)
                    .await;
                let mut status_dirty = false;
                {
                    let mut map = self.inner.peer_statuses.lock().await;
                    if let Some(st) = map.get_mut(&peer_str) {
                        if st.open_files != scoped_open_files {
                            st.open_files = scoped_open_files;
                            status_dirty = true;
                        }
                        let clean_name = node_name.trim();
                        if !clean_name.is_empty() && st.name != clean_name {
                            st.name = clean_name.to_string();
                            status_dirty = true;
                        }
                        if !node_avatar_id.trim().is_empty() && st.avatar_id != node_avatar_id {
                            st.avatar_id = node_avatar_id.clone();
                            status_dirty = true;
                        }
                    }
                }
                if let Ok(mut fresh) = load_collab_file(vault_path) {
                    let mut dirty = false;
                    let clean_name = node_name.trim();
                    if !clean_name.is_empty() {
                        for s in &mut fresh.shares {
                            if s.owner_node_id == peer_str && s.owner_name != clean_name {
                                s.owner_name = clean_name.to_string();
                                dirty = true;
                            }
                            for p in &mut s.peers {
                                if p.node_id == peer_str && p.name != clean_name {
                                    p.name = clean_name.to_string();
                                    dirty = true;
                                }
                            }
                        }
                    }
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
                        self.emit_state(host, vault_path).await;
                    } else if status_dirty {
                        self.emit_state(host, vault_path).await;
                    }
                    for sid in updated_shares {
                        let _ = self.reconcile_share_doc(host, vault_path, &sid).await;
                    }
                }
            } else {
                // Evict stale pooled QUIC handle on ping failure so next attempt dials fresh.
                self.inner.sync_conns.lock().await.remove(&peer_ep);
                self.inner.cursor_conns.lock().await.remove(&peer_ep);
                let mut map = self.inner.peer_statuses.lock().await;
                if let Some(st) = map.get_mut(&peer_str) {
                    if st.online {
                        st.online = false;
                        drop(map);
                        self.emit_state(host, vault_path).await;
                        node.endpoint.network_change().await;
                    }
                }
            }
        }

        if !any_ping_ok {
            node.endpoint.network_change().await;
        }

        if !reconnected_peers.is_empty() {
            let _ = host.emit_event("collab-peer-reconnected", serde_json::to_value(serde_json::json!({ "peers": reconnected_peers }),).unwrap_or(serde_json::Value::Null));
            for s in &shares_snapshot {
                let involves = reconnected_peers.contains(&s.owner_node_id)
                    || s.peers.iter().any(|p| reconnected_peers.contains(&p.node_id));
                if !involves {
                    continue;
                }
                self.force_rejoin_share(host, s).await;
                if let Some(open_rel) = presence.get(&s.id) {
                    if !open_rel.is_empty() {
                        self.broadcast_presence(host, vault_path, &s.id, open_rel).await;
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

    pub(super) async fn ensure_all_shares_ready(&self, host: &Arc<dyn CollabHost>, vault_path: &str) {
        let Ok(node) = self.ensure_node(host).await else {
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
            let _ = self.ensure_topic_sender(host, share).await;
            let _ = self.ensure_share_doc(host, vault_path, &share.id).await;
        }
    }

    pub(super) async fn sync_share_internal(
        &self,
        host: &Arc<dyn CollabHost>,
        vault_path: &str,
        share_id: &str,
    ) -> Result<CollabSyncResult, String> {
        struct SyncGuard(CollabEngine);
        impl Drop for SyncGuard {
            fn drop(&mut self) {
                self.0
                    .inner
                    .sync_now_depth
                    .fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
            }
        }
        let prev_depth = self
            .inner
            .sync_now_depth
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let _sync_guard = SyncGuard(self.clone());
        self.flush_dirty_crdt_docs(host).await;
        let (doc, share) = self.ensure_share_doc(host, vault_path, share_id).await?;
        let node = self.ensure_node(host).await?;
        let (scan_files, scan_folders) =
            count_share_files_and_folders(vault_path, &share, &node.node_id_str);
        self.emit_sync_status(
            host,
            "indexing",
            0,
            0,
            scan_files,
            format!("Scanning \"{}\": {scan_files} files, {scan_folders} folders", share.name),
        )
        .await;

        let started_at = std::time::Instant::now();
        let peer_ids = Self::peer_ids_for_share(&share, &node.node_id_str);
        if !peer_ids.is_empty() {
            let sub_opt = doc.subscribe().await.ok();
            let addrs: Vec<EndpointAddr> = peer_ids.into_iter().map(EndpointAddr::from).collect();
            let _ = doc.start_sync(addrs).await;
            if let Some(mut stream) = sub_opt {
                let deadline = tokio::time::sleep(Duration::from_millis(3000));
                tokio::pin!(deadline);
                let mut saw_sync_finished = false;
                loop {
                    tokio::select! {
                        _ = &mut deadline => break,
                        ev = stream.next() => {
                            match ev {
                                Some(Ok(iroh_docs::engine::LiveEvent::SyncFinished(_))) => {
                                    saw_sync_finished = true;
                                }
                                Some(Ok(iroh_docs::engine::LiveEvent::PendingContentReady)) if saw_sync_finished => {
                                    break;
                                }
                                Some(Err(_)) | None => break,
                                _ => {}
                            }
                        }
                    }
                }
            }
        }
        self.emit_sync_status(
            host,
            "syncing",
            0,
            0,
            scan_files,
            format!("Syncing \"{}\" (0/{scan_files} files)…", share.name),
        )
        .await;
        let result = self.reconcile_share_doc(host, vault_path, share_id).await;
        match &result {
            Ok(res) => {
                let total = res.updated_files.len()
                    + res.merged_files.len()
                    + res.pushed_files.len();
                let elapsed_ms = started_at.elapsed().as_millis().max(1) as u64;
                let approx_bytes = (total as u64).saturating_mul(4096);
                let bps = approx_bytes.saturating_mul(1000) / elapsed_ms;
                if prev_depth == 0 {
                    self.emit_sync_status(
                        host,
                        "idle",
                        bps,
                        total,
                        total,
                        String::new(),
                    )
                    .await;
                }
                let _ = host.emit_event("collab-sync-result", serde_json::to_value(res.clone()).unwrap_or(serde_json::Value::Null));
            }
            Err(err) => {
                self.emit_sync_status(host, "error", 0, 0, 0, err.clone())
                    .await;
            }
        }
        result
    }

    /// Explicit user-triggered sync: clears stale text-hash caches so missing
    /// files without tombstones are shared freshly, pushes any un-synced `.rdb`
    /// ops, and runs a full `sync_share_internal`.
    pub(super) async fn rescan_and_sync_share(
        &self,
        host: &Arc<dyn CollabHost>,
        vault_path: &str,
        share_id: &str,
    ) -> Result<CollabSyncResult, String> {
        let node = self.ensure_node(host).await?;
        self.inner
            .doc_registry
            .lock()
            .await
            .clear_share_hashes(vault_path, share_id);

        if let Ok(state) = load_collab_file(vault_path) {
            if let Some(share) = state.shares.iter().find(|s| s.id == share_id) {
                if let Ok(base) = share_base_dir(vault_path, share, &node.node_id_str) {
                    // Ensure any local `.rdb` ops created while offline are pushed to `dbops:`.
                    if let Ok(local_files) =
                        collect_share_files(vault_path, share, &node.node_id_str, None)
                    {
                        for rel in local_files {
                            if rel.to_lowercase().ends_with(".rdb") {
                                let abs = base.join(&rel);
                                let abs_str = abs.to_string_lossy().replace('\\', "/");
                                let ops = host.database_pool().and_then(|pool| {
                                    pool.with_db(&abs_str, &node.node_id_str, |db| db.all_delta_ops())
                                        .ok()
                                });
                                if let Some(ops) = ops {
                                    if !ops.is_empty() {
                                        self.publish_db_ops(host, vault_path, share, &rel, &ops)
                                            .await;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        let res = self.sync_share_internal(host, vault_path, share_id).await;
        // Always refresh the vault tree on explicit rescan so files copied directly to disk show up.
        let _ = host.emit_event("vault-fs-changed", serde_json::to_value(serde_json::json!({})).unwrap_or(serde_json::Value::Null));
        res
    }

    /// Apply a new sync schedule. Takes effect on the next loop
    /// iteration (the running loop re-reads it every pass).
    pub async fn set_sync_schedule(&self, schedule: super::scheduler::SyncSchedule) {
        *self.inner.sync_schedule.write().await = schedule;
        self.inner.schedule_changed.notify_waiters();
    }

    pub async fn sync_schedule(&self) -> super::scheduler::SyncSchedule {
        self.inner.sync_schedule.read().await.clone()
    }

    /// Drop all gossip topic subscriptions. Receiver tasks notice the
    /// topic is no longer current and exit; re-subscription happens via
    /// `ensure_topic_sender` when work resumes. Used to go fully quiet
    /// (no gossip traffic) outside scheduled sync windows.
    pub(crate) async fn suspend_gossip(&self) {
        self.inner.topics.lock().await.clear();
        self.inner.joined_topic_peers.lock().await.clear();
        self.inner.gossip_neighbors.lock().await.clear();
        self.inner.last_topic_rx.lock().await.clear();
    }

    /// True when watcher-triggered reconcile should be deferred until
    /// the next sync window (scheduled/periodic mode, not due now).
    pub(crate) async fn should_defer_sync(&self) -> bool {
        let sched = self.sync_schedule().await;
        !sched.is_always() && !sched.is_due(now_unix_secs())
    }

    /// Queue all shares of a vault for the next sync window. Called by
    /// the fs watcher path when a reconcile is deferred — the watcher
    /// stays the only disk-change detector (event-driven, no polling
    /// or full scans outside windows).
    pub(crate) async fn mark_pending_sync(&self, vault_path: &str) {
        if let Ok(state) = load_collab_file(vault_path) {
            let mut pending = self.inner.pending_sync.lock().await;
            for share in &state.shares {
                pending.insert((vault_path.to_string(), share.id.clone()));
            }
        }
    }

    /// Reconcile only shares queued via `mark_pending_sync` (watcher
    /// events observed outside a window), without scanning the vault
    /// for shares that have no pending changes.
    async fn reconcile_pending_shares(&self, host: &Arc<dyn CollabHost>, vp: &str) {
        let share_ids: Vec<String> = {
            let mut pending = self.inner.pending_sync.lock().await;
            let taken: Vec<(String, String)> = pending
                .iter()
                .filter(|(v, _)| v == vp)
                .cloned()
                .collect();
            for key in &taken {
                pending.remove(key);
            }
            taken.into_iter().map(|(_, s)| s).collect()
        };
        if share_ids.is_empty() {
            return;
        }
        let node_id = {
            let guard = self.inner.node.lock().await;
            guard.as_ref().map(|n| n.node_id_str.clone()).unwrap_or_default()
        };
        let state = load_collab_file(vp).unwrap_or_default();
        for share_id in share_ids {
            let Some(share) = state.shares.iter().find(|s| s.id == share_id) else {
                continue;
            };
            if is_share_pending_mount(&state, share, &node_id) {
                continue;
            }
            if let Ok(res) = self.reconcile_share_doc(host, vp, &share_id).await {
                if !res.updated_files.is_empty()
                    || !res.merged_files.is_empty()
                    || !res.pushed_files.is_empty()
                    || !res.conflict_files.is_empty()
                {
                    let _ = host.emit_event("collab-sync-result", serde_json::to_value(res).unwrap_or(serde_json::Value::Null));
                }
            }
        }
    }

    async fn reconcile_all_shares(&self, host: &Arc<dyn CollabHost>, vp: &str) {
        if let Ok(state) = load_collab_file(vp) {
            let node_id = {
                let guard = self.inner.node.lock().await;
                guard.as_ref().map(|n| n.node_id_str.clone()).unwrap_or_default()
            };
            for share in &state.shares {
                if is_share_pending_mount(&state, share, &node_id) {
                    continue;
                }
                if let Ok(res) = self.reconcile_share_doc(host, vp, &share.id).await {
                    if !res.updated_files.is_empty()
                        || !res.merged_files.is_empty()
                        || !res.pushed_files.is_empty()
                        || !res.conflict_files.is_empty()
                    {
                        let _ = host.emit_event("collab-sync-result", serde_json::to_value(res).unwrap_or(serde_json::Value::Null));
                    }
                }
            }
        }
    }

    pub(super) fn start_background_loop(&self, host: &Arc<dyn CollabHost>) {
        if self.inner.loop_started.swap(true, Ordering::SeqCst) {
            return;
        }
        let engine = self.clone();
        let app_c = host.clone();
        crate::spawn(async move {
            let mut tick: u64 = 0;
            let mut was_due = false;
            let mut first_window = true;
            let mut last_poll = std::time::Instant::now();
            let mut last_ping = std::time::Instant::now();
            let mut last_next_wake_at: Option<u64> = None;
            loop {
                let sched = engine.inner.sync_schedule.read().await.clone();

                if sched.is_always() {
                    was_due = false;
                    last_next_wake_at = None;
                    tokio::time::sleep(Duration::from_millis(1000)).await;
                    tick = tick.wrapping_add(1);

                    let Some(vp) = engine.inner.active_vault.read().await.clone() else {
                        continue;
                    };
                    if tick % 3 == 0 {
                        engine.flush_dirty_crdt_docs(&app_c).await;
                        engine.poll_outgoing_joins(&app_c, &vp).await;
                    }
                    if tick % 6 == 0 {
                        engine.ping_all_peers(&app_c, &vp).await;
                        engine.ensure_all_shares_ready(&app_c, &vp).await;
                    }
                    if tick % 15 == 0 {
                        engine.reconcile_pending_shares(&app_c, &vp).await;
                    }
                    continue;
                }

                // Scheduled / periodic mode (battery-sensitive): no
                // periodic network work outside the window. Bursts at
                // window start, then light 5s passes until it ends.
                let now = now_unix_secs();
                let Some(vp) = engine.inner.active_vault.read().await.clone() else {
                    tokio::time::sleep(Duration::from_secs(5)).await;
                    continue;
                };
                if sched.is_due(now) {
                    last_next_wake_at = None;
                    if !was_due {
                        was_due = true;
                        app_c.emit_event(
                            "bg-window-start",
                            serde_json::json!({ "at": now }),
                        );
                        engine.flush_dirty_crdt_docs(&app_c).await;
                        engine.poll_outgoing_joins(&app_c, &vp).await;
                        last_poll = std::time::Instant::now();
                        engine.ping_all_peers(&app_c, &vp).await;
                        last_ping = std::time::Instant::now();
                        engine.ensure_all_shares_ready(&app_c, &vp).await;
                        if first_window {
                            // One catch-up scan on the first window after
                            // startup (covers disk edits made while the
                            // process was down, which no watcher saw).
                            // Later windows only flush watcher-queued shares.
                            first_window = false;
                            engine.reconcile_all_shares(&app_c, &vp).await;
                        } else {
                            engine.reconcile_pending_shares(&app_c, &vp).await;
                        }
                    } else {
                        engine.flush_dirty_crdt_docs(&app_c).await;
                        if last_poll.elapsed() >= Duration::from_secs(60) {
                            engine.poll_outgoing_joins(&app_c, &vp).await;
                            last_poll = std::time::Instant::now();
                        }
                        if last_ping.elapsed() >= Duration::from_secs(300) {
                            engine.ping_all_peers(&app_c, &vp).await;
                            last_ping = std::time::Instant::now();
                        }
                        engine.reconcile_pending_shares(&app_c, &vp).await;
                    }
                    tokio::time::sleep(Duration::from_secs(5)).await;
                } else {
                    if was_due {
                        was_due = false;
                        engine.suspend_gossip().await;
                        app_c.emit_event(
                            "bg-window-end",
                            serde_json::json!({ "at": now }),
                        );
                    }
                    let until = sched.secs_until_due(now);
                    let next_at = now + until;
                    if last_next_wake_at != Some(next_at) {
                        last_next_wake_at = Some(next_at);
                        app_c.emit_event(
                            "bg-next-wake",
                            serde_json::json!({ "at": next_at, "inSecs": until }),
                        );
                    }
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_secs(until.max(1))) => {}
                        _ = engine.inner.schedule_changed.notified() => {
                            last_next_wake_at = None;
                        }
                    }
                }
            }
        });
    }
}
