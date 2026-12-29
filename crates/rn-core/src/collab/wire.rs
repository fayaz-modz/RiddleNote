use std::collections::HashMap;
use std::sync::Arc;

use super::host::CollabHost;

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use futures_lite::StreamExt;
use yrs::updates::encoder::Encode;
use yrs::{ReadTxn, StateVector, Transact};

use super::crdt::doc_is_empty_sv;
use super::paths::*;
use super::store::*;
use super::types::*;
use super::{
    apply_share_ticket_updates, merge_share_membership, peers_including_owner,
    share_ticket_sync_for_peer, upsert_trusted_device, is_share_pending_mount, CollabEngine,
};

impl CollabEngine {
    pub(super) async fn handle_sync_request(
        &self,
        host: &Arc<dyn CollabHost>,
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
                let Some(vp) = self.resolve_vault_for_share(&share_id).await else {
                    return SyncWireResponse::CollabDocState {
                        has_doc: false,
                        update_b64: String::new(),
                        state_vector_b64: String::new(),
                    };
                };
                let clean_p = clean_rel(&rel_path);
                let mut disk_file_path: Option<std::path::PathBuf> = None;
                if let Ok(state) = load_collab_file(&vp) {
                    if let Some(share) = state.shares.iter().find(|s| s.id == share_id) {
                        if !is_authorized_for_path(share, remote_peer, &clean_p, false) {
                            return SyncWireResponse::Error {
                                message: "Not authorized".to_string(),
                            };
                        }
                        if !is_json_rel_path(&clean_p) && !clean_p.ends_with(".rdb") {
                            if let Ok(base_dir) = share_base_dir(&vp, share, &local_id) {
                                let abs = if share.scope == ShareScope::File {
                                    base_dir
                                } else {
                                    base_dir.join(&clean_p)
                                };
                                disk_file_path = Some(abs);
                            }
                        }
                    }
                }
                let key = (vp, share_id.clone(), clean_p.clone());
                // Ensure CollabDocSync never returns stale doc_registry state (or `has_doc: false`)
                // when this device has newer committed content on disk (e.g. after closing a file
                // or saving via `write_vault_file` / `rn-sync`).
                if let Some(abs_path) = disk_file_path {
                    let is_open_locally = self
                        .inner
                        .presence
                        .lock()
                        .await
                        .get(&share_id)
                        .map(|p| p == &clean_p)
                        .unwrap_or(false);
                    if let Ok(disk_text) = std::fs::read_to_string(&abs_path) {
                        let disk_hash = blake3::hash(disk_text.as_bytes()).to_hex().to_string();
                        let mut reg = self.inner.doc_registry.lock().await;
                        let has_non_empty_live = reg
                            .get(&key)
                            .map(|d| !doc_is_empty_sv(&d))
                            .unwrap_or(false);
                        // If this device actively has the file open with a live yrs::Doc,
                        // never clobber unsaved keystrokes with older disk content!
                        // When the file is NOT open locally, disk is the committed truth:
                        // reconcile whenever the cached yrs::Doc is empty or differs from disk
                        // (even if `last_disk_hash` already matched disk_hash).
                        if !(is_open_locally && has_non_empty_live) {
                            let doc = reg.open_or_create(&key, &local_id);
                            let mut changed = false;
                            if doc_is_empty_sv(&doc) {
                                if !disk_text.is_empty() {
                                    super::crdt::seed_doc_if_empty(&doc, &share_id, &clean_p, &disk_text);
                                    changed = true;
                                }
                            } else if super::crdt::doc_text(&doc) != disk_text {
                                super::crdt::apply_text_diff(&doc, &disk_text);
                                changed = true;
                            }
                            if changed || reg.last_disk_hash(&key).as_deref() != Some(disk_hash.as_str()) {
                                reg.ack_disk_snapshot(&key, &local_id, &disk_text);
                            }
                        }
                    }
                }
                if let Some(doc) = self.inner.doc_registry.lock().await.get(&key) {
                    if !doc_is_empty_sv(&doc) {
                        let remote_sv = BASE64
                            .decode(&state_vector_b64)
                            .ok()
                            .and_then(|b| {
                                <StateVector as yrs::updates::decoder::Decode>::decode_v1(&b).ok()
                            })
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
                    | GossipMessage::LivePreview { sender_id, .. }
                    | GossipMessage::Presence { sender_id, .. }
                    | GossipMessage::DbOps { sender_id, .. }
                    | GossipMessage::DbCursor { sender_id, .. } => sender_id == remote_peer,
                };
                if sender_matches {
                    self.handle_live_message(host, msg).await;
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
                let Some(vp) = self.resolve_vault_for_share(&share_id).await else {
                    return SyncWireResponse::JoinRejected;
                };
                let Ok(mut state) = load_collab_file(&vp) else {
                    return SyncWireResponse::JoinRejected;
                };
                let Some(share) = state.shares.iter().find(|s| s.id == share_id).cloned() else {
                    return SyncWireResponse::JoinRejected;
                };
                let is_owner = share.owner_node_id == local_id || share.owner_node_id.is_empty();
                let is_editor = share
                    .peers
                    .iter()
                    .any(|p| p.node_id == local_id && p.role != "viewer");
                if !is_owner && !is_editor {
                    return SyncWireResponse::JoinRejected;
                }
                let true_owner_id = if share.owner_node_id.is_empty() {
                    local_id.clone()
                } else {
                    share.owner_node_id.clone()
                };
                if share.peers.iter().any(|p| p.node_id == remote_peer) {
                    let peers = peers_including_owner(&true_owner_id, &share.owner_name, &share.peers);
                    return SyncWireResponse::JoinAccepted {
                        share_id: share.id,
                        share_name: share.name,
                        scope: share.scope,
                        target_path: share.target_path,
                        topic_id: share.topic_id,
                        owner_node_id: true_owner_id,
                        owner_name: share.owner_name,
                        namespace_id: share.namespace_id,
                        doc_ticket: share.doc_ticket,
                        owner_author_id: share.owner_author_id,
                        peers,
                    };
                }
                let code = pairing_code(&share_id, &local_id, remote_peer);
                let req_name_for_notif = requester_name.clone();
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
                let notify_title = "New share join request".to_string();
                let notify_body = format!(
                    "{} requested to join \"{}\" (code {})",
                    if req_name_for_notif.is_empty() {
                        "A device"
                    } else {
                        req_name_for_notif.as_str()
                    },
                    share.name,
                    code
                );
                let _ = save_collab_file(&vp, &state);
                self.emit_state(host, &vp).await;
                host.emit_event(
                    "collab-notification",
                    serde_json::json!({
                        "kind": "join-request",
                        "title": notify_title,
                        "body": notify_body,
                    }),
                );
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
                    let true_owner_id = if share.owner_node_id.is_empty() {
                        local_id
                    } else {
                        share.owner_node_id.clone()
                    };
                    let peers = peers_including_owner(&true_owner_id, &share.owner_name, &share.peers);
                    return SyncWireResponse::JoinAccepted {
                        share_id: share.id,
                        share_name: share.name,
                        scope: share.scope,
                        target_path: share.target_path,
                        topic_id: share.topic_id,
                        owner_node_id: true_owner_id,
                        owner_name: share.owner_name,
                        namespace_id: share.namespace_id,
                        doc_ticket: share.doc_ticket,
                        owner_author_id: share.owner_author_id,
                        peers,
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
                sender_node_id,
                namespace_id,
                doc_ticket,
                owner_author_id,
                peers,
            } => {
                let effective_sender = if sender_node_id.is_empty() {
                    owner_node_id.as_str()
                } else {
                    sender_node_id.as_str()
                };
                if effective_sender != remote_peer {
                    return SyncWireResponse::Error {
                        message: "Mismatched sender identity".to_string(),
                    };
                }
                if let Some(vp) = vault_opt {
                    if let Ok(mut state) = load_collab_file(&vp) {
                        let authorized_inviter = owner_node_id == remote_peer
                            || peers.iter().any(|p| p.node_id == remote_peer)
                            || state.outgoing_joins.iter().any(|j| {
                                j.share_id == share_id
                                    && (j.inviter_node_id == remote_peer
                                        || j.owner_node_id == remote_peer)
                            });
                        if !authorized_inviter {
                            return SyncWireResponse::Error {
                                message: "Unauthorized share inviter".to_string(),
                            };
                        }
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
                            inviter_node_id: String::new(),
                            inviter_name: String::new(),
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
                        self.emit_state(host, &vp).await;
                        let _ = is_mounted;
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
                            self.emit_state(host, &vp).await;
                            return SyncWireResponse::LiveAck;
                        }
                        if offer.id.is_empty() {
                            offer.id = next_op_id("offer");
                        }
                        let offer_share_name = offer.share_name.clone();
                        let offer_sender_name = if offer.owner_name.is_empty() {
                            "A device".to_string()
                        } else {
                            offer.owner_name.clone()
                        };
                        state
                            .incoming_offers
                            .retain(|o| o.share_id != offer.share_id && o.id != offer.id);
                        state.incoming_offers.push(offer);
                        let _ = save_collab_file(&vp, &state);
                        self.emit_state(host, &vp).await;
                        host.emit_event(
                            "collab-notification",
                            serde_json::json!({
                                "kind": "share-offer",
                                "title": "Incoming share offer",
                                "body": format!("{offer_sender_name} shared \"{offer_share_name}\" with you"),
                            }),
                        );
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
                            self.emit_state(host, &vp).await;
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
                    self.mark_peer_online(host, vault_opt.as_deref(), remote_peer, None)
                        .await;
                    let mut status_dirty = false;
                    {
                        let mut map = self.inner.peer_statuses.lock().await;
                        if let Some(st) = map.get_mut(remote_peer) {
                            if st.open_files != scoped_open_files {
                                st.open_files = scoped_open_files;
                                status_dirty = true;
                            }
                            let clean_name = requester_name.trim();
                            if !clean_name.is_empty() && st.name != clean_name {
                                st.name = clean_name.to_string();
                                status_dirty = true;
                            }
                            if !requester_avatar_id.trim().is_empty() && st.avatar_id != requester_avatar_id {
                                st.avatar_id = requester_avatar_id.clone();
                                status_dirty = true;
                            }
                        }
                    }
                    if let Some(ref vp) = vault_opt {
                        if let Ok(mut state) = load_collab_file(vp) {
                            let mut dirty = false;
                            let clean_name = requester_name.trim();
                            if !clean_name.is_empty() {
                                for s in &mut state.shares {
                                    if s.owner_node_id == remote_peer && s.owner_name != clean_name {
                                        s.owner_name = clean_name.to_string();
                                        dirty = true;
                                    }
                                    for p in &mut s.peers {
                                        if p.node_id == remote_peer && p.name != clean_name {
                                            p.name = clean_name.to_string();
                                            dirty = true;
                                        }
                                    }
                                }
                            }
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
                                self.emit_state(host, vp).await;
                            } else if status_dirty {
                                self.emit_state(host, vp).await;
                            }
                            let _ = updated_shares;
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
            SyncWireRequest::SyncMembership {
                share_id,
                sender_node_id,
                owner_node_id: _,
                owner_name,
                peers,
                removed_peers,
            } => {
                if sender_node_id != remote_peer {
                    return SyncWireResponse::Error {
                        message: "Mismatched membership sender".to_string(),
                    };
                }
                let Some(vp) = self.resolve_vault_for_share(&share_id).await else {
                    return SyncWireResponse::Error {
                        message: "No active vault".to_string(),
                    };
                };
                let Ok(mut state) = load_collab_file(&vp) else {
                    return SyncWireResponse::Error {
                        message: "Failed to load collab state".to_string(),
                    };
                };
                let changed = merge_share_membership(
                    &mut state,
                    &share_id,
                    remote_peer,
                    &local_id,
                    &owner_name,
                    &peers,
                    &removed_peers,
                );
                if changed {
                    let _ = save_collab_file(&vp, &state);
                    self.emit_state(host, &vp).await;
                }
                let Some(share) = state.shares.iter().find(|s| s.id == share_id) else {
                    return SyncWireResponse::Error {
                        message: "Share not found".to_string(),
                    };
                };
                let true_owner = if share.owner_node_id.is_empty() {
                    local_id
                } else {
                    share.owner_node_id.clone()
                };
                SyncWireResponse::MembershipState {
                    share_id: share.id.clone(),
                    owner_node_id: true_owner.clone(),
                    owner_name: share.owner_name.clone(),
                    peers: peers_including_owner(&true_owner, &share.owner_name, &share.peers),
                    removed_peers: share.removed_peers.clone(),
                }
            }
            SyncWireRequest::DeleteAck { .. } => SyncWireResponse::DeleteAckOk,
            SyncWireRequest::SyncTrigger { share_id } => {
                let Some(vp) = self.resolve_vault_for_share(&share_id).await else {
                    return SyncWireResponse::SyncAck {
                        ok: false,
                        errors: vec!["No active vault".to_string()],
                    };
                };
                let short = &remote_peer[..remote_peer.len().min(8)];
                append_sync_log(
                    &vp,
                    &format!("wire: SyncTrigger received from {short} for share={share_id}"),
                );
                match tokio::time::timeout(
                    std::time::Duration::from_secs(5),
                    self.rescan_and_sync_share(host, &vp, &share_id),
                )
                .await
                {
                    Ok(Ok(res)) => {
                        append_sync_log(
                            &vp,
                            &format!(
                                "wire: SyncTrigger done share={share_id} up={} down={} merged={} err={:?}",
                                res.pushed_files.len(),
                                res.updated_files.len(),
                                res.merged_files.len(),
                                res.errors
                            ),
                        );
                        SyncWireResponse::SyncAck {
                            ok: res.errors.is_empty(),
                            errors: res.errors,
                        }
                    }
                    Ok(Err(e)) => {
                        append_sync_log(
                            &vp,
                            &format!("wire: SyncTrigger failed share={share_id}: {e}"),
                        );
                        SyncWireResponse::SyncAck {
                            ok: false,
                            errors: vec![e],
                        }
                    }
                    Err(_) => {
                        let msg = "Share sync busy (timed out)".to_string();
                        append_sync_log(
                            &vp,
                            &format!("wire: SyncTrigger timed out share={share_id}"),
                        );
                        SyncWireResponse::SyncAck {
                            ok: false,
                            errors: vec![msg],
                        }
                    }
                }
            }
        }
    }

}
