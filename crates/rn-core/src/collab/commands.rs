use std::collections::HashSet;
use std::fs;
use std::sync::Arc;

use super::host::CollabHost;

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use futures_lite::StreamExt;
use iroh::EndpointId;
use yrs::updates::encoder::Encode;
use yrs::{ReadTxn, StateVector, Transact};

use super::paths::is_json_rel_path;
use super::paths::*;
use super::crdt;
use super::store::*;
use super::types::*;
use super::{
    clear_removed_trusted, parse_invite,
    upsert_trusted_device, is_share_pending_mount, CollabEngine,
};

pub async fn collab_get_state(
    host: Arc<dyn CollabHost>,
    engine: &CollabEngine,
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

    let node = engine.ensure_node(&host).await?;
    let local_name_now = engine.inner.local_device_name.read().await.clone();
    if !local_name_now.trim().is_empty() {
        if let Ok(mut state) = load_collab_file(&vault_path) {
            let mut dirty = false;
            for s in &mut state.shares {
                if s.owner_node_id == node.node_id_str && s.owner_name != local_name_now {
                    s.owner_name = local_name_now.clone();
                    dirty = true;
                }
                for p in &mut s.peers {
                    if p.node_id == node.node_id_str && p.name != local_name_now {
                        p.name = local_name_now.clone();
                        dirty = true;
                    }
                }
            }
            if dirty {
                let _ = save_collab_file(&vault_path, &state);
            }
        }
    }
    engine.start_background_loop(&host);

    let eng_c = engine.inner.clone();
    let app_c = host.clone();
    let vp_c = vault_path.clone();
    crate::spawn(async move {
        let eng = CollabEngine { inner: eng_c };
        eng.ensure_all_shares_ready(&app_c, &vp_c).await;
    });

    let resp = engine
        .state_response_full(&vault_path, &node.node_id_str)
        .await?;
    Ok(resp)
}

pub async fn collab_save_share(
    host: Arc<dyn CollabHost>,
    engine: &CollabEngine,
    vault_path: String,
    mut share: ShareEntry,
) -> Result<CollabStateResponse, String> {
    *engine.inner.active_vault.write().await = Some(vault_path.clone());
    let node = engine.ensure_node(&host).await?;
    let local_name_now = engine.inner.local_device_name.read().await.clone();
    if !local_name_now.trim().is_empty() {
        if let Ok(mut state) = load_collab_file(&vault_path) {
            let mut dirty = false;
            for s in &mut state.shares {
                if s.owner_node_id == node.node_id_str && s.owner_name != local_name_now {
                    s.owner_name = local_name_now.clone();
                    dirty = true;
                }
                for p in &mut s.peers {
                    if p.node_id == node.node_id_str && p.name != local_name_now {
                        p.name = local_name_now.clone();
                        dirty = true;
                    }
                }
            }
            if dirty {
                let _ = save_collab_file(&vault_path, &state);
            }
        }
    }
    engine.start_background_loop(&host);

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
    let mut added_peers: Vec<SharePeerPermission> = Vec::new();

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
            let now = now_unix_secs();
            for old_p in &prev.peers {
                if old_p.node_id != node.node_id_str
                    && !share.peers.iter().any(|np| np.node_id == old_p.node_id)
                {
                    removed_peers.push(old_p.node_id.clone());
                    share.removed_peers.retain(|t| t.node_id != old_p.node_id);
                    share.removed_peers.push(RemovedPeerTombstone {
                        node_id: old_p.node_id.clone(),
                        removed_by: node.node_id_str.clone(),
                        removed_at: now,
                    });
                }
            }
        } else {
            for np in &share.peers {
                if np.node_id != node.node_id_str
                    && !prev.peers.iter().any(|old_p| old_p.node_id == np.node_id)
                {
                    added_peers.push(np.clone());
                }
            }
        }
        state.shares[idx] = share.clone();
    } else {
        state.shares.push(share.clone());
    }
    save_collab_file(&vault_path, &state)?;

    if share.owner_node_id == node.node_id_str {
        for peer_id in removed_peers {
            if let Ok(peer_ep) = peer_id.parse::<EndpointId>() {
                let node_c = node.clone();
                let req = SyncWireRequest::ShareRevoked {
                    share_id: share.id.clone(),
                    owner_node_id: node.node_id_str.clone(),
                };
                crate::spawn(async move {
                    let _ = CollabEngine::send_request_with_timeout(&node_c, peer_ep, &req, 5_000)
                        .await;
                });
            }
        }
    }
    if share.owner_node_id == node.node_id_str || !added_peers.is_empty() {
        let eng_g = engine.clone();
        let host_g = host.clone();
        let vp_g = vault_path.clone();
        let sid_g = share.id.clone();
        crate::spawn(async move {
            let _ = eng_g.gossip_share_membership(&host_g, &vp_g, &sid_g).await;
        });
    }

    let resp = engine
        .state_response_full(&vault_path, &node.node_id_str)
        .await?;
    let _ = host.emit_event("collab-state-changed", serde_json::to_value(resp.clone()).unwrap_or(serde_json::Value::Null));
    Ok(resp)
}

pub async fn collab_delete_share(
    host: Arc<dyn CollabHost>,
    engine: &CollabEngine,
    vault_path: String,
    share_id: String,
) -> Result<CollabStateResponse, String> {
    let node = engine.ensure_node(&host).await?;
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
                        crate::spawn(async move {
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



    let resp = engine
        .state_response_full(&vault_path, &node.node_id_str)
        .await?;
    let _ = host.emit_event("collab-state-changed", serde_json::to_value(resp.clone()).unwrap_or(serde_json::Value::Null));
    Ok(resp)
}

pub async fn collab_request_join(
    host: Arc<dyn CollabHost>,
    engine: &CollabEngine,
    vault_path: String,
    invite: String,
    device_name: String,
) -> Result<CollabStateResponse, String> {
    *engine.inner.active_vault.write().await = Some(vault_path.clone());
    if !device_name.trim().is_empty() {
        *engine.inner.local_device_name.write().await = device_name.trim().to_string();
    }
    let node = engine.ensure_node(&host).await?;
    let payload = parse_invite(&invite)?;
    let inviter_node_id = if payload.inviter_node_id.trim().is_empty() {
        payload.owner_node_id.clone()
    } else {
        payload.inviter_node_id.trim().to_string()
    };
    let inviter_name = if payload.inviter_name.trim().is_empty() {
        payload.owner_name.clone()
    } else {
        payload.inviter_name.trim().to_string()
    };
    if inviter_node_id == node.node_id_str {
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
        inviter_node_id: inviter_node_id.clone(),
        inviter_name,
        pairing_code: pairing_code(&payload.id, &inviter_node_id, &node.node_id_str),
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

    let inviter_ep = inviter_node_id
        .parse::<EndpointId>()
        .map_err(|e| format!("Invalid inviter node id: {e}"))?;
    let req = SyncWireRequest::JoinRequest {
        share_id: payload.id.clone(),
        requester_node_id: node.node_id_str.clone(),
        requester_name: if device_name.trim().is_empty() {
            "Device".to_string()
        } else {
            device_name.trim().to_string()
        },
    };

    match CollabEngine::send_request(&node, inviter_ep, &req).await {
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
    engine.wake_background_loop();
    let resp = engine
        .state_response_full(&vault_path, &node.node_id_str)
        .await?;
    let _ = host.emit_event("collab-state-changed", serde_json::to_value(resp.clone()).unwrap_or(serde_json::Value::Null));
    Ok(resp)
}

pub async fn collab_join_status(
    host: Arc<dyn CollabHost>,
    engine: &CollabEngine,
    vault_path: String,
    device_name: String,
) -> Result<CollabStateResponse, String> {
    if !device_name.trim().is_empty() {
        *engine.inner.local_device_name.write().await = device_name.trim().to_string();
    }
    let node = engine.ensure_node(&host).await?;
    engine.poll_outgoing_joins(&host, &vault_path).await;
    engine
        .state_response_full(&vault_path, &node.node_id_str)
        .await
}

pub async fn collab_respond_join(
    host: Arc<dyn CollabHost>,
    engine: &CollabEngine,
    vault_path: String,
    request_id: String,
    accept: bool,
) -> Result<CollabStateResponse, String> {
    let node = engine.ensure_node(&host).await?;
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
        let mut updated_share_opt: Option<ShareEntry> = None;
        if let Some(share) = state.shares.iter_mut().find(|s| s.id == req_item.share_id) {
            share
                .removed_peers
                .retain(|t| t.node_id != req_item.requester_node_id);
            let now = now_unix_secs();
            if let Some(existing) = share
                .peers
                .iter_mut()
                .find(|p| p.node_id == req_item.requester_node_id)
            {
                if !req_item.requester_name.is_empty() {
                    existing.name = req_item.requester_name.clone();
                }
                existing.added_by = node.node_id_str.clone();
                existing.updated_at = now;
            } else {
                share.peers.push(SharePeerPermission {
                    node_id: req_item.requester_node_id.clone(),
                    name: if req_item.requester_name.is_empty() {
                        "Peer".to_string()
                    } else {
                        req_item.requester_name.clone()
                    },
                    role: "editor".to_string(),
                    allowed_paths: Vec::new(),
                    added_by: node.node_id_str.clone(),
                    updated_at: now,
                });
            }
            updated_share_opt = Some(share.clone());
        }
        save_collab_file(&vault_path, &state)?;

        // Always send JoinNotify directly from collab.json without depending on legacy iroh-docs.
        // This guarantees delegated joins (B approving C while owner A is offline) succeed cleanly.
        if let Some(updated_share) = updated_share_opt {
            let true_owner_id = if updated_share.owner_node_id.is_empty() {
                node.node_id_str.clone()
            } else {
                updated_share.owner_node_id.clone()
            };
            let full_peers =
                super::peers_including_owner(&true_owner_id, &updated_share.owner_name, &updated_share.peers);
            {
                let eng_t = engine.clone();
                let host_t = host.clone();
                let share_t = updated_share.clone();
                crate::spawn(async move {
                    let _ = eng_t.ensure_topic_sender(&host_t, &share_t).await;
                });
            }

            if let Ok(peer_ep) = req_item.requester_node_id.parse::<EndpointId>() {
                let notify = SyncWireRequest::JoinNotify {
                    share_id: updated_share.id.clone(),
                    share_name: updated_share.name.clone(),
                    scope: updated_share.scope.clone(),
                    target_path: updated_share.target_path.clone(),
                    topic_id: updated_share.topic_id.clone(),
                    owner_node_id: true_owner_id.clone(),
                    owner_name: updated_share.owner_name.clone(),
                    sender_node_id: node.node_id_str.clone(),
                    namespace_id: updated_share.namespace_id.clone(),
                    doc_ticket: updated_share.doc_ticket.clone(),
                    owner_author_id: updated_share.owner_author_id.clone(),
                    peers: full_peers,
                };
                let node_c = node.clone();
                crate::spawn(async move {
                    let _ = CollabEngine::send_request_with_timeout(&node_c, peer_ep, &notify, 8_000)
                        .await;
                });
            }

            // Best-effort v2 membership gossip to any other currently online peers on this share.
            let eng_gossip = engine.clone();
            let host_gossip = host.clone();
            let vp_gossip = vault_path.clone();
            let sid_gossip = updated_share.id.clone();
            crate::spawn(async move {
                let _ = eng_gossip
                    .gossip_share_membership(&host_gossip, &vp_gossip, &sid_gossip)
                    .await;
            });
        }

    } else {
        save_collab_file(&vault_path, &state)?;
    }

    let resp = engine
        .state_response_full(&vault_path, &node.node_id_str)
        .await?;
    let _ = host.emit_event("collab-state-changed", serde_json::to_value(resp.clone()).unwrap_or(serde_json::Value::Null));
    Ok(resp)
}

pub async fn collab_mount_share(
    host: Arc<dyn CollabHost>,
    engine: &CollabEngine,
    vault_path: String,
    share_id: String,
    local_path: String,
    supersede_share_ids: Option<Vec<String>>,
    target_vault_path: Option<String>,
) -> Result<CollabStateResponse, String> {
    let node = engine.ensure_node(&host).await?;
    let clean_mount = clean_rel(&local_path);
    let mut state = load_collab_file(&vault_path)?;

    if let Some(dest_vault) = target_vault_path.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let idx = state
            .shares
            .iter()
            .position(|s| s.id == share_id)
            .ok_or_else(|| "Share not found".to_string())?;
        let mut moved_share = state.shares.remove(idx);
        moved_share.local_root = clean_mount.clone();
        state.outgoing_joins.retain(|j| j.share_id != share_id);
        let owner_device = state
            .trusted_devices
            .iter()
            .find(|d| d.node_id == moved_share.owner_node_id)
            .cloned();
        save_collab_file(&vault_path, &state)?;

        let mut dest_state = load_collab_file(dest_vault).unwrap_or_default();
        if let Some(dev) = owner_device {
            if !dest_state.trusted_devices.iter().any(|d| d.node_id == dev.node_id) {
                dest_state.trusted_devices.push(dev);
            }
        }
        dest_state.shares.retain(|s| s.id != share_id);
        dest_state.shares.push(moved_share.clone());
        let mount_base = share_base_dir(dest_vault, &moved_share, &node.node_id_str)?;
        fs::create_dir_all(&mount_base)
            .map_err(|e| format!("Failed to create mount folder: {e}"))?;
        save_collab_file(dest_vault, &dest_state)?;

        *engine.inner.active_vault.write().await = Some(dest_vault.to_string());
        engine.ensure_all_shares_ready(&host, dest_vault).await;
        let _ = engine.sync_share_internal(&host, dest_vault, &share_id).await;
        let resp = engine
            .state_response_full(dest_vault, &node.node_id_str)
            .await?;
        let _ = host.emit_event("collab-state-changed", serde_json::to_value(resp.clone()).unwrap_or(serde_json::Value::Null));
        return Ok(resp);
    }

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

    let _ = engine.sync_share_internal(&host, &vault_path, &share_id).await;
    let resp = engine
        .state_response_full(&vault_path, &node.node_id_str)
        .await?;
    let _ = host.emit_event("collab-state-changed", serde_json::to_value(resp.clone()).unwrap_or(serde_json::Value::Null));
    Ok(resp)
}

pub async fn collab_set_open_file(
    host: Arc<dyn CollabHost>,
    engine: &CollabEngine,
    vault_path: String,
    rel_path: String,
) -> Result<(), String> {
    *engine.inner.active_vault.write().await = Some(vault_path.clone());
    let node = engine.ensure_node(&host).await?;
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
                .broadcast_presence(&host, &vault_path, &old_sid, "")
                .await;
        }
    }
    for (share_id, rel) in active_shares {
        engine
            .broadcast_presence(&host, &vault_path, &share_id, &rel)
            .await;
    }
    Ok(())
}

pub async fn collab_open_doc(
    host: Arc<dyn CollabHost>,
    engine: &CollabEngine,
    vault_path: String,
    share_id: String,
    share_rel_path: String,
    seed_content: String,
) -> Result<CollabDocInit, String> {
    collab_open_doc_with_dirty(
        host,
        engine,
        vault_path,
        share_id,
        share_rel_path,
        seed_content,
        false,
    )
    .await
}

pub async fn collab_open_doc_with_dirty(
    host: Arc<dyn CollabHost>,
    engine: &CollabEngine,
    vault_path: String,
    share_id: String,
    share_rel_path: String,
    seed_content: String,
    seed_is_dirty: bool,
) -> Result<CollabDocInit, String> {
    let clean_p = clean_rel(&share_rel_path);
    let node = engine.ensure_node(&host).await?;
    let file_state = load_collab_file(&vault_path)?;
    let share = file_state.shares.iter().find(|s| s.id == share_id).cloned();

    let iroh_doc_updates: Vec<Vec<u8>> = Vec::new();
    let mut peer_updates: Vec<Vec<u8>> = Vec::new();
    let mut peer_svs: Vec<StateVector> = Vec::new();
    let mut peer_had_doc = false;

    if let Some(ref s) = share {
        let _ = engine.ensure_topic_sender(&host, s).await;

        let peers = CollabEngine::peer_ids_for_share(s, &node.node_id_str);
        let my_sv = {
            use yrs::updates::encoder::Encode;
            let key = (vault_path.clone(), share_id.clone(), clean_p.clone());
            engine
                .inner
                .doc_registry
                .lock()
                .await
                .get(&key)
                .map(|d| d.transact().state_vector().encode_v1())
                .unwrap_or_else(|| StateVector::default().encode_v1())
        };
        engine.register_vault(&vault_path).await;
        let req = SyncWireRequest::CollabDocSync {
            share_id: share_id.clone(),
            rel_path: clean_p.clone(),
            state_vector_b64: BASE64.encode(my_sv),
        };
        let mut doc_sync_set = tokio::task::JoinSet::new();
        for peer in peers {
            let eng_c = engine.clone();
            let node_c = node.clone();
            let req_c = req.clone();
            doc_sync_set.spawn(async move {
                eng_c
                    .send_request_with_timeout_pooled(&node_c, peer, &req_c, 3_000)
                    .await
            });
        }
        while let Some(joined) = doc_sync_set.join_next().await {
            if let Ok(Ok(SyncWireResponse::CollabDocState {
                has_doc: true,
                update_b64,
                state_vector_b64: peer_sv_b64,
            })) = joined
            {
                peer_had_doc = true;
                if let Ok(sv_bytes) = BASE64.decode(&peer_sv_b64) {
                    if let Ok(sv) = <StateVector as yrs::updates::decoder::Decode>::decode_v1(&sv_bytes) {
                        peer_svs.push(sv);
                    }
                }
                if let Ok(bytes) = BASE64.decode(&update_b64) {
                    if !bytes.is_empty() {
                        peer_updates.push(bytes);
                    }
                }
            }
        }
    }

    let key = (vault_path.clone(), share_id.clone(), clean_p.clone());
    // Resolve authoritative last-synced baseline from rn-sync's `.riddlenote/baselines/` so
    // even after closing a file or restarting the app we can distinguish untouched stale disk
    // (Peer B) from genuinely newer local edits (Peer A).
    let vault_rel_for_disk: Option<String> = if !is_json_rel_path(&clean_p) {
        Some(
            share
                .as_ref()
                .map(|s| {
                    let root = local_root_for_share(s, &node.node_id_str);
                    if s.scope == ShareScope::File {
                        if root.is_empty() {
                            clean_rel(&s.target_path)
                        } else {
                            format!("{root}/{}", clean_rel(&s.target_path))
                        }
                    } else if root.is_empty() {
                        clean_p.clone()
                    } else {
                        format!("{root}/{clean_p}")
                    }
                })
                .unwrap_or_else(|| clean_p.clone()),
        )
    } else {
        None
    };
    let disk_content_opt: Option<String> = vault_rel_for_disk.as_ref().and_then(|vr| {
        let abs = std::path::Path::new(&vault_path).join(vr);
        std::fs::read_to_string(&abs)
            .ok()
            .map(|s| s.replace("
", "
"))
    });
    // Defense-in-depth: when opening a clean tab (`!seed_is_dirty`), disk is the sole
    // local truth. Never allow a stale frontend tab cache (e.g. an inactive tab that missed
    // a reload while a remote peer was editing) to impersonate a "newer local edit" against
    // `BaselineStore` and revert a peer's already-synced changes.
    let raw_seed_bytes = seed_content.len();
    let seed_content: String = if !seed_is_dirty {
        match disk_content_opt {
            Some(ref disk_text) => disk_text.clone(),
            None => seed_content.replace("
", "
"),
        }
    } else {
        seed_content.replace("
", "
")
    };
    let baseline_info: Option<(String, Option<String>)> = vault_rel_for_disk.as_ref().and_then(|vr| {
        let rfs = rn_sync::traits::RealFs::new(std::path::PathBuf::from(&vault_path));
        rn_sync::baseline::BaselineStore::lookup(&rfs, vr).map(|(entry, bytes)| {
            let text = bytes.and_then(|b| String::from_utf8(b).ok());
            (entry.hash, text)
        })
    });

    let (is_dirty, has_local, mut doc) = {
        let mut reg = engine.inner.doc_registry.lock().await;
        let is_dirty = reg.is_dirty(&key);
        let has_local = reg.has(&key);
        let doc = reg.open_or_create(&key, &node.node_id_str);
        (is_dirty, has_local, doc)
    };

    let mut applied_remote = false;
    if !iroh_doc_updates.is_empty() {
        crdt::apply_updates(&doc, &iroh_doc_updates);
        applied_remote = true;
    }
    if !peer_updates.is_empty() {
        let local_sv = doc.transact().state_vector();
        let is_disjoint_lineage = !local_sv.is_empty()
            && !peer_svs.is_empty()
            && !peer_svs
                .iter()
                .any(|psv| psv.iter().any(|(cid, _)| local_sv.get(cid) > 0));
        if is_disjoint_lineage {
            // Peer and local doc have completely disjoint Yrs clientID lineages
            // (e.g. one side restarted and re-seeded from disk). Adopt the peer's
            // canonical Yrs lineage instead of concatenating two independent histories;
            // the 3-way merge block below will preserve any genuinely newer local edits.
            let canonical = crdt::new_device_doc(&node.node_id_str, &share_id, &clean_p);
            crdt::apply_updates(&canonical, &peer_updates);
            engine
                .inner
                .doc_registry
                .lock()
                .await
                .replace_doc(&key, &node.node_id_str, canonical.clone());
            doc = canonical;
        } else {
            crdt::apply_updates(&doc, &peer_updates);
        }
        applied_remote = true;
    }

    if !applied_remote && !peer_had_doc {
        if crdt::doc_is_empty_sv(&doc) && !seed_content.is_empty() && !is_json_rel_path(&clean_p) {
            if crdt::seed_doc_if_empty(&doc, &share_id, &clean_p, &seed_content) {
                let mut reg = engine.inner.doc_registry.lock().await;
                reg.ack_disk_snapshot(&key, &node.node_id_str, &seed_content);
                reg.mark_dirty(&key, &node.node_id_str);
            }
        } else if has_local && !is_dirty && !is_json_rel_path(&clean_p) {
            let existing_str = crdt::doc_text(&doc);
            let disk_hash = blake3::hash(seed_content.as_bytes()).to_hex().to_string();
            let prev_hash = engine
                .inner
                .doc_registry
                .lock()
                .await
                .last_disk_hash(&key)
                .unwrap_or_default();
            if existing_str != seed_content && (prev_hash.is_empty() || prev_hash != disk_hash) {
                crdt::apply_text_diff(&doc, &seed_content);
                let mut reg = engine.inner.doc_registry.lock().await;
                reg.ack_disk_snapshot(&key, &node.node_id_str, &seed_content);
                reg.mark_dirty(&key, &node.node_id_str);
            }
        }
    } else if !seed_content.is_empty() && !is_json_rel_path(&clean_p) {
        // Peer supplied live Yrs state. Use the authoritative baseline (in-memory snapshot or
        // rn-sync BaselineStore) to decide cleanly:
        // - `seed_content == base`: our disk is stale/untouched -> keep peer's live text.
        // - `existing_str == base`: peer's live doc is stale at baseline -> apply our newer disk!
        // - both != base: genuine concurrent edits -> 3-way merge and broadcast delta.
        let existing_str = crdt::doc_text(&doc);
        if existing_str == seed_content {
            {
                let mut reg = engine.inner.doc_registry.lock().await;
                reg.ack_disk_snapshot(&key, &node.node_id_str, &existing_str);
            }
            // If any responding peer's StateVector is behind our local doc (e.g. A had
            // unsynced edits in `doc_registry` and B replied with an older subset),
            // push our missing delta immediately so B converges without waiting for rn-sync.
            if let Some(ref s) = share {
                let delta_opt: Option<Vec<u8>> = {
                    let txn = doc.transact();
                    let local_sv = txn.state_vector();
                    let mut behind_sv: Option<StateVector> = None;
                    for psv in &peer_svs {
                        let peer_behind = local_sv
                            .iter()
                            .any(|(cid, &clock)| clock > psv.get(cid));
                        if peer_behind {
                            behind_sv = Some(psv.clone());
                            break;
                        }
                    }
                    behind_sv.map(|psv| txn.encode_diff_v1(&psv))
                };
                if let Some(delta) = delta_opt {
                    if !delta.is_empty() {
                        let msg = GossipMessage::DocUpdate {
                            share_id: share_id.clone(),
                            rel_path: clean_p.clone(),
                            sender_id: node.node_id_str.clone(),
                            update_b64: BASE64.encode(delta),
                        };
                        engine.broadcast_live_message(&host, s, msg).await;
                    }
                }
            }
        } else {
            let disk_hash = blake3::hash(seed_content.as_bytes()).to_hex().to_string();
            let existing_hash = blake3::hash(existing_str.as_bytes()).to_hex().to_string();
            // ONLY rn-sync's persisted BaselineStore proves a snapshot was mutually synced
            // with a peer. Never treat `reg.last_disk_hash` (what THIS device last wrote to
            // disk) as a peer-synced baseline: if A edited & saved locally, closed, B opened
            // stale v0, and A reopened, `reg.last_disk_hash == disk_hash` would falsely mark
            // A's newer disk as "untouched" and revert A back to B's stale v0!
            let baseline_hash = baseline_info.as_ref().map(|(bh, _)| bh.as_str());
            let baseline_text = baseline_info.as_ref().and_then(|(_, bt)| bt.as_deref());
            let disk_matches_base = baseline_hash == Some(disk_hash.as_str());
            let peer_matches_base = baseline_hash == Some(existing_hash.as_str());

            let target_merged: Option<String> = if disk_matches_base {
                None
            } else if peer_matches_base {
                Some(seed_content.clone())
            } else if let Some(bt) = baseline_text {
                let merged = merge_offline_with_live(bt, &existing_str, &seed_content);
                if merged != existing_str { Some(merged) } else { None }
            } else {
                let merged = if existing_str.is_empty() {
                    seed_content.clone()
                } else {
                    rn_sync::baseline::merge_text_without_baseline(&existing_str, &seed_content)
                };
                if merged != existing_str { Some(merged) } else { None }
            };

            if let Some(merged) = target_merged {
                let before_sv = doc.transact().state_vector();
                if crdt::apply_text_diff(&doc, &merged) {
                    let delta = doc.transact().encode_diff_v1(&before_sv);
                    {
                        let mut reg = engine.inner.doc_registry.lock().await;
                        reg.ack_disk_snapshot(&key, &node.node_id_str, &merged);
                        reg.mark_dirty(&key, &node.node_id_str);
                    }
                    if let Some(ref s) = share {
                        if !delta.is_empty() {
                            let msg = GossipMessage::DocUpdate {
                                share_id: share_id.clone(),
                                rel_path: clean_p.clone(),
                                sender_id: node.node_id_str.clone(),
                                update_b64: BASE64.encode(delta),
                            };
                            engine.broadcast_live_message(&host, s, msg).await;
                        }
                    }
                }
            } else {
                let mut reg = engine.inner.doc_registry.lock().await;
                reg.ack_disk_snapshot(&key, &node.node_id_str, &existing_str);
            }
        }
    }

    let result_bytes = crdt::doc_text(&doc).len();
    rn_sync::debug_log::log(
        "collab",
        &format!(
            "collab_open_doc rel={} raw_seed={} eff_seed={} disk={} dirty={} peer_had_doc={} result={}",
            clean_p,
            raw_seed_bytes,
            seed_content.len(),
            disk_content_opt.as_ref().map(|s| s.len() as isize).unwrap_or(-1),
            seed_is_dirty,
            peer_had_doc,
            result_bytes,
        ),
    );

    let (sv_b64, update_b64) = {
        use yrs::updates::encoder::Encode;
        let txn = doc.transact();
        let sv = yrs::ReadTxn::state_vector(&txn);
        let update = yrs::ReadTxn::encode_state_as_update_v1(&txn, &StateVector::default());
        (BASE64.encode(sv.encode_v1()), BASE64.encode(update))
    };
    if share.is_some() {
        engine
            .inner
            .presence
            .lock()
            .await
            .insert(share_id.clone(), clean_p.clone());
        engine
            .broadcast_presence(&host, &vault_path, &share_id, &clean_p)
            .await;
    }
    Ok(CollabDocInit {
        state_vector_b64: sv_b64,
        update_b64,
    })
}

pub async fn collab_send_doc_update(
    host: Arc<dyn CollabHost>,
    engine: &CollabEngine,
    vault_path: String,
    rel_path: String,
    share_id: String,
    update_b64: String,
) -> Result<(), String> {
    let clean_p = clean_rel(&rel_path);
    let node = engine.ensure_node(&host).await?;
    match BASE64.decode(&update_b64) {
        Ok(bytes) => {
            let key = (vault_path.clone(), share_id.clone(), clean_p.clone());
            engine
                .inner
                .doc_registry
                .lock()
                .await
                .apply_local_updates(&key, &node.node_id_str, &[bytes]);
        }
        Err(e) => {
            eprintln!("[collab:tx] invalid DocUpdate base64 for {clean_p}: {e}");
            return Err(format!("Invalid DocUpdate payload: {e}"));
        }
    }

    let file_state = engine.load_collab_file_hot(&vault_path).await?;
    let Some(share) = file_state.shares.iter().find(|s| s.id == share_id) else {
        return Ok(());
    };
    let msg = GossipMessage::DocUpdate {
        share_id,
        rel_path: clean_p,
        sender_id: node.node_id_str.clone(),
        update_b64,
    };
    engine.broadcast_live_message(&host, share, msg).await;
    Ok(())
}

pub async fn collab_ack_disk_saved(
    host: Arc<dyn CollabHost>,
    engine: &CollabEngine,
    vault_path: String,
    share_id: String,
    rel_path: String,
    content: String,
) -> Result<(), String> {
    let clean_p = clean_rel(&rel_path);
    let node_id = engine
        .ensure_node(&host)
        .await
        .map(|n| n.node_id_str.clone())
        .unwrap_or_default();
    engine.inner.doc_registry.lock().await.ack_disk_snapshot(
        &(vault_path, share_id, clean_p),
        &node_id,
        &content,
    );
    Ok(())
}

pub async fn collab_send_awareness(
    host: Arc<dyn CollabHost>,
    engine: &CollabEngine,
    vault_path: String,
    rel_path: String,
    share_id: String,
    update_b64: String,
) -> Result<(), String> {
    let clean_p = clean_rel(&rel_path);
    let file_state = engine.load_collab_file_hot(&vault_path).await?;
    let Some(share) = file_state.shares.iter().find(|s| s.id == share_id) else {
        return Ok(());
    };
    let node = engine.ensure_node(&host).await?;
    let msg = GossipMessage::Awareness {
        share_id,
        rel_path: clean_p,
        sender_id: node.node_id_str.clone(),
        update_b64,
    };
    engine.broadcast_live_message(&host, share, msg).await;
    Ok(())
}

pub async fn collab_send_live_preview(
    host: Arc<dyn CollabHost>,
    engine: &CollabEngine,
    vault_path: String,
    rel_path: String,
    share_id: String,
    payload_json: String,
) -> Result<(), String> {
    let clean_p = clean_rel(&rel_path);
    let file_state = engine.load_collab_file_hot(&vault_path).await?;
    let Some(share) = file_state.shares.iter().find(|s| s.id == share_id) else {
        return Ok(());
    };
    let node = engine.ensure_node(&host).await?;
    let msg = GossipMessage::LivePreview {
        share_id,
        rel_path: clean_p,
        sender_id: node.node_id_str.clone(),
        payload_json,
    };
    engine.send_live_preview(&host, share, msg).await;
    Ok(())
}

pub async fn collab_send_db_cursor(
    host: Arc<dyn CollabHost>,
    engine: &CollabEngine,
    vault_path: String,
    rel_path: String,
    table_id: String,
    row_id: Option<String>,
    column_id: Option<String>,
    seq: Option<u64>,
) -> Result<(), String> {
    let node = engine.ensure_node(&host).await?;
    let state = load_collab_file(&vault_path)?;
    let clean_p = clean_rel(&rel_path);
    let sender_name = engine.inner.local_device_name.read().await.clone();
    let seq = seq.unwrap_or(0);
    for share in &state.shares {
        if let Some(share_rel) = vault_rel_to_share_rel(share, &node.node_id_str, &clean_p) {
            let msg = GossipMessage::DbCursor {
                share_id: share.id.clone(),
                rel_path: share_rel,
                sender_id: node.node_id_str.clone(),
                sender_name: sender_name.clone(),
                table_id: table_id.clone(),
                row_id: row_id.clone(),
                column_id: column_id.clone(),
                seq,
            };
            engine.broadcast_live_message(&host, share, msg).await;
        }
    }
    Ok(())
}

pub async fn collab_debug_stats(
    engine: &CollabEngine,
) -> Result<serde_json::Value, String> {
    let topics_count = engine.inner.topics.lock().await.len();
    let neighbors_count: usize = engine
        .inner
        .gossip_neighbors
        .lock()
        .await
        .values()
        .map(|s| s.len())
        .sum();
    let sync_conns_count = engine.inner.sync_conns.lock().await.len();
    let cursor_conns_count = engine.inner.cursor_conns.lock().await.len();
    let (dirty_count, docs_count, total_yrs_bytes, largest_doc_bytes, largest_doc_key) =
        engine.inner.doc_registry.lock().await.stats();
    Ok(serde_json::json!({
        "topics": topics_count,
        "neighbors": neighbors_count,
        "syncConns": sync_conns_count,
        "cursorConns": cursor_conns_count,
        "dirtyDocs": dirty_count,
        "yrsDocs": docs_count,
        "yrsTotalBytes": total_yrs_bytes,
        "largestDocBytes": largest_doc_bytes,
        "largestDocKey": largest_doc_key,
    }))
}

pub async fn collab_sync_now(
    host: Arc<dyn CollabHost>,
    engine: &CollabEngine,
    vault_path: String,
    share_id: String,
) -> Result<CollabSyncResult, String> {
    append_sync_log(
        &vault_path,
        &format!("sync_now: start share={share_id}"),
    );
    struct SyncNowGuard(CollabEngine);
    impl Drop for SyncNowGuard {
        fn drop(&mut self) {
            self.0
                .inner
                .sync_now_depth
                .fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
        }
    }
    engine
        .inner
        .sync_now_depth
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let _sync_guard = SyncNowGuard(engine.clone());
    engine
        .emit_sync_status(&host, "indexing", 0, 0, 0, "Refreshing network & peers…".to_string())
        .await;
    if let Ok(node) = engine.ensure_node(&host).await {
        node.endpoint.network_change().await;
    }
    engine.ping_all_peers(&host, &vault_path).await;
    if let Ok(state) = load_collab_file(&vault_path) {
        if let Some(share) = state.shares.iter().find(|s| s.id == share_id) {
            engine.force_rejoin_share(&host, share).await;
        }
    }
    let mut local_res = engine
        .rescan_and_sync_share(&host, &vault_path, &share_id)
        .await?;
    append_sync_log(
        &vault_path,
        &format!(
            "sync_now: local pass share={share_id} up={} down={} merged={} conflicts={} err={:?}",
            local_res.pushed_files.len(),
            local_res.updated_files.len(),
            local_res.merged_files.len(),
            local_res.conflict_files.len(),
            local_res.errors
        ),
    );

    let mut contacted_peers = 0usize;
    let mut acked_peers = 0usize;
    let mut offline_peers: Vec<String> = Vec::new();
    if let Ok(node) = engine.ensure_node(&host).await {
        if let Ok(state) = load_collab_file(&vault_path) {
            if let Some(share) = state.shares.iter().find(|s| s.id == share_id) {
                let peers = CollabEngine::peer_ids_for_share(share, &node.node_id_str);
                contacted_peers = peers.len();
                if contacted_peers > 0 {
                    engine
                        .emit_sync_status(
                            &host,
                            "syncing",
                            0,
                            0,
                            contacted_peers,
                            format!("Asking {contacted_peers} peer(s) to reindex…"),
                        )
                        .await;
                }
                append_sync_log(
                    &vault_path,
                    &format!("sync_now: sending SyncTrigger share={share_id} to {contacted_peers} peer(s)"),
                );
                let mut tasks = Vec::new();
                for peer_ep in peers {
                    let eng_c = engine.clone();
                    let node_c = node.clone();
                    let sid = share_id.clone();
                    let peer_label = peer_ep.to_string();
                    tasks.push((
                        peer_label,
                        crate::spawn(async move {
                            let req = SyncWireRequest::SyncTrigger { share_id: sid };
                            eng_c
                                .send_request_with_timeout_pooled(&node_c, peer_ep, &req, 6_000)
                                .await
                        }),
                    ));
                }
                for (peer_label, task) in tasks {
                    let short = &peer_label[..peer_label.len().min(8)];
                    match task.await {
                        Ok(Ok(SyncWireResponse::SyncAck { ok, errors })) => {
                            acked_peers += 1;
                            append_sync_log(
                                &vault_path,
                                &format!("sync_now: SyncAck from {short} ok={ok} errors={errors:?}"),
                            );
                            if !ok {
                                local_res.errors.extend(errors);
                            }
                        }
                        Ok(Ok(SyncWireResponse::Error { message })) => {
                            append_sync_log(
                                &vault_path,
                                &format!("sync_now: Error from {short}: {message}"),
                            );
                            let msg = format!("Peer {short}: {message}");
                            if !local_res.errors.contains(&msg) {
                                local_res.errors.push(msg);
                            }
                        }
                        Ok(Ok(_)) => {
                            append_sync_log(
                                &vault_path,
                                &format!("sync_now: unexpected response from {short}"),
                            );
                            let msg = format!("Peer {short}: unexpected sync response");
                            if !local_res.errors.contains(&msg) {
                                local_res.errors.push(msg);
                            }
                        }
                        Ok(Err(e)) => {
                            append_sync_log(
                                &vault_path,
                                &format!("sync_now: trigger failed for {short}: {e}"),
                            );
                            // Unreachable/offline peer should not abort or fail sync with online peers.
                            if e.to_lowercase().contains("timed out")
                                || e.to_lowercase().contains("connect")
                            {
                                let s = short.to_string();
                                if !offline_peers.contains(&s) {
                                    offline_peers.push(s);
                                }
                            } else {
                                let msg = format!("Peer {short}: {e}");
                                if !local_res.errors.contains(&msg) {
                                    local_res.errors.push(msg);
                                }
                            }
                        }
                        Err(_) => {
                            let msg = format!("Peer {short}: sync trigger task failed");
                            if !local_res.errors.contains(&msg) {
                                local_res.errors.push(msg);
                            }
                        }
                    }
                }
            }
        }
    }

    // Pull any new files/edits that online peers discovered and published during SyncTrigger.
    if contacted_peers > 0 && (acked_peers > 0 || local_res.peers_contacted > 0) {
        engine
            .emit_sync_status(&host, "syncing", 0, 0, 0, "Pulling updates from peers…".to_string())
            .await;
        if let Ok(follow_up) = engine
            .sync_share_internal(&host, &vault_path, &share_id)
            .await
        {
            append_sync_log(
                &vault_path,
                &format!(
                    "sync_now: follow_up share={share_id} up={} down={} merged={} conflicts={} err={:?}",
                    follow_up.pushed_files.len(),
                    follow_up.updated_files.len(),
                    follow_up.merged_files.len(),
                    follow_up.conflict_files.len(),
                    follow_up.errors
                ),
            );
            for f in follow_up.updated_files {
                if !local_res.updated_files.contains(&f) {
                    local_res.updated_files.push(f);
                }
            }
            for f in follow_up.merged_files {
                if !local_res.merged_files.contains(&f) {
                    local_res.merged_files.push(f);
                }
            }
            for f in follow_up.pushed_files {
                if !local_res.pushed_files.contains(&f) {
                    local_res.pushed_files.push(f);
                }
            }
            for f in follow_up.conflict_files {
                if !local_res.conflict_files.contains(&f) {
                    local_res.conflict_files.push(f);
                }
            }
            for err in follow_up.errors {
                if !local_res.errors.contains(&err) {
                    local_res.errors.push(err);
                }
            }
            local_res.peers_contacted = local_res.peers_contacted.max(follow_up.peers_contacted);
        }
    }
    local_res.peers_contacted = local_res.peers_contacted.max(acked_peers);

    let total_done = local_res.updated_files.len()
        + local_res.pushed_files.len()
        + local_res.merged_files.len();
    let offline_note = if offline_peers.is_empty() {
        String::new()
    } else {
        format!(" ({} offline: {})", offline_peers.len(), offline_peers.join(", "))
    };
    if !local_res.errors.is_empty() {
        engine
            .emit_sync_status(&host, "error", 0, total_done, total_done, local_res.errors[0].clone())
            .await;
    } else if !local_res.conflict_files.is_empty() {
        engine
            .emit_sync_status(
                &host,
                "conflict",
                0,
                total_done,
                total_done,
                format!("{} conflict(s) detected{offline_note}", local_res.conflict_files.len()),
            )
            .await;
    } else if contacted_peers > 0 && acked_peers == 0 && !offline_peers.is_empty() {
        engine
            .emit_sync_status(
                &host,
                "offline",
                0,
                total_done,
                total_done,
                format!("All peers offline{offline_note}"),
            )
            .await;
    } else {
        let msg = if total_done > 0 {
            format!(
                "Synced {} down, {} up, {} merged{offline_note}",
                local_res.updated_files.len(),
                local_res.pushed_files.len(),
                local_res.merged_files.len()
            )
        } else {
            format!("Up to date{offline_note}")
        };
        engine
            .emit_sync_status(&host, "idle", 0, total_done, total_done, msg)
            .await;
    }

    append_sync_log(
        &vault_path,
        &format!(
            "sync_now: done share={share_id} up={:?} down={:?} merged={:?} conflicts={:?} offline={offline_peers:?} err={:?}",
            local_res.pushed_files,
            local_res.updated_files,
            local_res.merged_files,
            local_res.conflict_files,
            local_res.errors
        ),
    );
    let _ = host.emit_event("collab-sync-result", serde_json::to_value(local_res.clone()).unwrap_or(serde_json::Value::Null));
    Ok(local_res)
}

/// Line-level 3-way merge for recovering local offline edits into an active live collab
/// document without clobbering either peer's work. Preserves live additions/edits and
/// appends or splices non-overlapping offline additions cleanly.
pub fn merge_offline_with_live(base: &str, live: &str, local_offline: &str) -> String {
    rn_sync::baseline::merge_text_three_way(base, local_offline, live)
}
