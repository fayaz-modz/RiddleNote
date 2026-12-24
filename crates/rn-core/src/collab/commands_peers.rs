use std::collections::HashSet;
use std::fs;
use std::sync::Arc;

use super::host::CollabHost;
use std::time::Duration;

use futures_lite::StreamExt;
use iroh::EndpointId;

use super::docs_sync::{
    add_local_delete_tombstone, add_local_delete_tombstone_acked,
    add_local_delete_tombstone_tracked,
};
use super::paths::*;
use super::store::*;
use super::types::*;
use super::{
    clear_removed_trusted, resolve_vault_rel_target,
    upsert_trusted_device, is_share_pending_mount, CollabEngine,
};

pub async fn collab_push_share_to_peer(
    host: Arc<dyn CollabHost>,
    engine: &CollabEngine,
    vault_path: String,
    share_id: String,
    peer_node_id: String,
    device_name: Option<String>,
    avatar_id: Option<String>,
) -> Result<CollabStateResponse, String> {
    let node = engine.ensure_node(&host).await?;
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

    let (doc, updated_share) = engine.ensure_share_doc(&host, &vault_path, &share_id).await?;
    if updated_share.owner_node_id == node.node_id_str || updated_share.owner_node_id.is_empty() {
        let _ = engine
            .publish_members_manifest(&doc, node.my_author, &updated_share)
            .await;
    }
    let _ = engine.ensure_topic_sender(&host, &updated_share).await;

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
    let app_c = host.clone();
    let vp_c = vault_path.clone();
    let sid_c = share_id.clone();
    crate::spawn(async move {
        let eng = CollabEngine { inner: eng_c };
        let _ = eng.reconcile_share_doc(&app_c, &vp_c, &sid_c).await;
    });

    let resp = engine
        .state_response_full(&vault_path, &node.node_id_str)
        .await?;
    let _ = host.emit_event("collab-state-changed", serde_json::to_value(resp.clone()).unwrap_or(serde_json::Value::Null));
    Ok(resp)
}


pub async fn collab_respond_share_offer(
    host: Arc<dyn CollabHost>,
    engine: &CollabEngine,
    vault_path: String,
    offer_id: String,
    accept: bool,
    local_path: Option<String>,
    supersede_share_ids: Option<Vec<String>>,
) -> Result<CollabStateResponse, String> {
    let node = engine.ensure_node(&host).await?;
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
            .sync_share_internal(&host, &vault_path, &offer.share_id)
            .await;
    } else {
        save_collab_file(&vault_path, &state)?;
    }

    let resp = engine
        .state_response_full(&vault_path, &node.node_id_str)
        .await?;
    let _ = host.emit_event("collab-state-changed", serde_json::to_value(resp.clone()).unwrap_or(serde_json::Value::Null));
    Ok(resp)
}


pub async fn collab_remove_trusted_device(
    host: Arc<dyn CollabHost>,
    engine: &CollabEngine,
    vault_path: String,
    peer_node_id: String,
) -> Result<CollabStateResponse, String> {
    let node = engine.ensure_node(&host).await?;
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
        if let Ok((doc, updated_share)) = engine.ensure_share_doc(&host, &vault_path, &sid).await {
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
            crate::spawn(async move {
                let _ = CollabEngine::send_request_with_timeout(&node_c, peer_ep, &req, 5_000)
                    .await;
            });
        }
    }

    let resp = engine
        .state_response_full(&vault_path, &node.node_id_str)
        .await?;
    let _ = host.emit_event("collab-state-changed", serde_json::to_value(resp.clone()).unwrap_or(serde_json::Value::Null));
    Ok(resp)
}


pub async fn collab_respond_delete_notice(
    host: Arc<dyn CollabHost>,
    engine: &CollabEngine,
    vault_path: String,
    notice_id: String,
    accept: bool,
) -> Result<CollabStateResponse, String> {
    let node = engine.ensure_node(&host).await?;
    let mut state = load_collab_file(&vault_path)?;
    let Some(idx) = state.incoming_deletes.iter().position(|n| n.id == notice_id) else {
        return Err("Delete notice not found".to_string());
    };
    let notice = state.incoming_deletes.remove(idx);
    let share_opt = state.shares.iter().find(|s| s.id == notice.share_id).cloned();

    if accept {
        let vault_rel = share_opt
            .as_ref()
            .map(|s| share_rel_to_vault_rel(s, &node.node_id_str, &notice.rel_path))
            .unwrap_or_else(|| clean_rel(&notice.rel_path));
        if let Some(target) = resolve_vault_rel_target(&vault_path, &vault_rel) {
            if notice.is_dir {
                let _ = fs::remove_dir_all(&target);
            } else {
                if vault_rel.to_lowercase().ends_with(".rdb") {
                    if let Some(pool) = host.database_pool() {
                        pool.evict(&target.to_string_lossy().replace('\\', "/"));
                    }
                }
                let _ = fs::remove_file(&target);
            }
            let _ = host.emit_event("vault-fs-changed", serde_json::to_value(vec![target.to_string_lossy().to_string()],).unwrap_or(serde_json::Value::Null));
        }
        if let Some(share) = &share_opt {
            // Always keep a local tombstone until all CRDT/blob entries for this path
            // are gone from iroh-docs; otherwise a 2-peer share respawns the file immediately.
            let other_pending: Vec<String> = share_peer_set(share, &node.node_id_str)
                .into_iter()
                .filter(|id| id != &notice.sender_node_id)
                .collect();
            let mut sync_state = load_docs_sync_state(&vault_path);
            if other_pending.is_empty() {
                add_local_delete_tombstone_acked(
                    &mut sync_state,
                    &notice.id,
                    &share.id,
                    &notice.rel_path,
                    notice.is_dir,
                    notice.created_at,
                );
            } else {
                add_local_delete_tombstone_tracked(
                    &mut sync_state,
                    &notice.id,
                    &share.id,
                    &notice.rel_path,
                    notice.is_dir,
                    notice.created_at,
                    other_pending,
                );
            }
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
                    &host,
                    &vault_path,
                    &share.id,
                    &notice.rel_path,
                    notice.is_dir,
                )
                .await;
        }
    }
    save_collab_file(&vault_path, &state)?;

    if let Some(share) = share_opt {
        let local_name = engine.inner.local_device_name.read().await.clone();
        let local_avatar = engine.inner.local_avatar_id.read().await.clone();
        let ack = DocDeleteAck {
            op_id: notice.id.clone(),
            share_id: share.id.clone(),
            rel_path: notice.rel_path.clone(),
            is_dir: notice.is_dir,
            peer_node_id: node.node_id_str.clone(),
            peer_name: local_name,
            peer_avatar_id: local_avatar,
            accepted: accept,
            created_at: now_unix_secs(),
        };
        let app_c = host.clone();
        let eng_c = engine.clone();
        let vp_c = vault_path.clone();
        let sender_id = notice.sender_node_id.clone();
        crate::spawn(async move {
            let eng = eng_c;
            eng.publish_delete_ack(&app_c, &vp_c, &share, &sender_id, &ack)
                .await;
        });
    }

    let resp = engine
        .state_response_full(&vault_path, &node.node_id_str)
        .await?;
    let _ = host.emit_event("collab-state-changed", serde_json::to_value(resp.clone()).unwrap_or(serde_json::Value::Null));
    Ok(resp)
}


pub async fn collab_restore_rejected_delete(
    host: Arc<dyn CollabHost>,
    engine: &CollabEngine,
    vault_path: String,
    share_id: String,
    rel_path: String,
) -> Result<CollabStateResponse, String> {
    let node = engine.ensure_node(&host).await?;
    let clean_p = clean_rel(&rel_path);
    let mut sync_state = load_docs_sync_state(&vault_path);
    let mut removed_op_ids: Vec<String> = Vec::new();
    sync_state.local_delete_tombstones.retain(|t| {
        let drop_it = t.share_id == share_id && t.rel_path == clean_p;
        if drop_it && !t.op_id.is_empty() {
            removed_op_ids.push(t.op_id.clone());
        }
        !drop_it
    });
    for op_id in &removed_op_ids {
        sync_state.seen_delete_ids.retain(|id| id != op_id);
    }
    save_docs_sync_state(&vault_path, &sync_state);

    for op_id in removed_op_ids {
        engine
            .erase_own_delete_op(&host, &vault_path, &share_id, &op_id)
            .await;
    }

    let app_c = host.clone();
    let eng_c = engine.clone();
    let vp_c = vault_path.clone();
    let sid_c = share_id.clone();
    crate::spawn(async move {
        let eng = eng_c;
        let _ = eng.reconcile_share_doc(&app_c, &vp_c, &sid_c).await;
    });

    let resp = engine
        .state_response_full(&vault_path, &node.node_id_str)
        .await?;
    let _ = host.emit_event("collab-state-changed", serde_json::to_value(resp.clone()).unwrap_or(serde_json::Value::Null));
    Ok(resp)
}

pub async fn collab_dismiss_rejected_delete(
    host: Arc<dyn CollabHost>,
    engine: &CollabEngine,
    vault_path: String,
    share_id: String,
    rel_path: String,
) -> Result<CollabStateResponse, String> {
    let node = engine.ensure_node(&host).await?;
    let clean_p = clean_rel(&rel_path);
    let mut sync_state = load_docs_sync_state(&vault_path);
    for t in sync_state.local_delete_tombstones.iter_mut() {
        if t.share_id == share_id
            && t.rel_path == clean_p
            && t.status == crate::collab::types::DeleteTombstoneStatus::Rejected
        {
            t.status = if t.pending_peers.is_empty() {
                crate::collab::types::DeleteTombstoneStatus::Acked
            } else {
                crate::collab::types::DeleteTombstoneStatus::Pending
            };
            t.rejected_peers.clear();
        }
    }
    save_docs_sync_state(&vault_path, &sync_state);

    let resp = engine
        .state_response_full(&vault_path, &node.node_id_str)
        .await?;
    let _ = host.emit_event("collab-state-changed", serde_json::to_value(resp.clone()).unwrap_or(serde_json::Value::Null));
    Ok(resp)
}

fn rewrite_path_prefix(path: &str, old_prefix: &str, new_prefix: &str) -> Option<String> {
    let p = clean_rel(path);
    if p.is_empty() || old_prefix.is_empty() {
        return None;
    }
    if p == old_prefix {
        return Some(new_prefix.to_string());
    }
    let with_slash = format!("{old_prefix}/");
    p.strip_prefix(&with_slash).map(|rest| {
        if new_prefix.is_empty() {
            rest.to_string()
        } else {
            format!("{new_prefix}/{rest}")
        }
    })
}

pub fn notify_local_rename(
    engine: &CollabEngine,
    host: &Arc<dyn CollabHost>,
    vault_path: &str,
    old_rel: &str,
    new_rel: &str,
    is_dir: bool,
) {
    let app_c = host.clone();
    let eng_c = engine.clone();
    let vp = vault_path.to_string();
    let old_r = clean_rel(old_rel);
    let new_r = clean_rel(new_rel);

    crate::spawn(async move {
        let engine = eng_c;
        let Ok(node) = engine.ensure_node(&app_c).await else {
            return;
        };
        let Ok(mut state) = load_collab_file(&vp) else {
            return;
        };

        // Keep mounted share roots aligned when a share folder or any parent folder is moved/renamed.
        let mut collab_dirty = false;
        let mut remapped_share_ids: HashSet<String> = HashSet::new();
        for share in &mut state.shares {
            let is_owner = share.owner_node_id == node.node_id_str;
            if is_owner {
                if share.scope == ShareScope::Folder && is_dir {
                    if let Some(updated) = rewrite_path_prefix(&share.target_path, &old_r, &new_r) {
                        share.target_path = updated;
                        collab_dirty = true;
                        remapped_share_ids.insert(share.id.clone());
                    }
                } else if share.scope == ShareScope::File
                    && !is_dir
                    && clean_rel(&share.target_path) == old_r
                {
                    share.target_path = new_r.clone();
                    collab_dirty = true;
                    remapped_share_ids.insert(share.id.clone());
                }
            } else if is_dir {
                if let Some(updated) = rewrite_path_prefix(&share.local_root, &old_r, &new_r) {
                    share.local_root = updated;
                    collab_dirty = true;
                    remapped_share_ids.insert(share.id.clone());
                }
            }
        }
        if collab_dirty {
            if save_collab_file(&vp, &state).is_ok() {
                if let Ok(resp) = engine.state_response_full(&vp, &node.node_id_str).await {
                    let _ = app_c.emit_event(
                        "collab-state-changed",
                        serde_json::to_value(resp).unwrap_or(serde_json::Value::Null),
                    );
                }
            }
        }

        let mut sync_state = load_docs_sync_state(&vp);
        let mut sync_dirty = false;
        let mut pending_renames: Vec<(ShareEntry, DocRenameOp)> = Vec::new();

        for share in &state.shares {
            if remapped_share_ids.contains(&share.id) {
                continue;
            }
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
                update_links: false,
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

pub fn notify_fs_change(engine: &CollabEngine, host: &Arc<dyn CollabHost>, vault_path: &str) {
    static FS_SYNC_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let generation = FS_SYNC_GEN.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
    let app_c = host.clone();
    let eng_c = engine.clone();
    let vp = vault_path.to_string();
    crate::spawn(async move {
        tokio::time::sleep(Duration::from_millis(1200)).await;
        if FS_SYNC_GEN.load(std::sync::atomic::Ordering::SeqCst) != generation {
            return;
        }
        let engine = eng_c;
        // Power-aware scheduling: outside a sync window, watcher events
        // only queue the shares for the next window — no reconcile scan
        // and no network traffic until then. (Receiving changes via
        // iroh-docs subscriptions is unaffected and stays live.)
        if engine.should_defer_sync().await {
            engine.mark_pending_sync(&vp).await;
            return;
        }
        let Ok(node) = engine.ensure_node(&app_c).await else {
            return;
        };
        let Ok(state) = load_collab_file(&vp) else {
            return;
        };
        for share in &state.shares {
            if is_share_pending_mount(&state, share, &node.node_id_str) {
                continue;
            }
            if let Ok(res) = engine.reconcile_share_doc(&app_c, &vp, &share.id).await {
                if !res.updated_files.is_empty()
                    || !res.merged_files.is_empty()
                    || !res.pushed_files.is_empty()
                    || !res.conflict_files.is_empty()
                {
                    let _ = app_c.emit_event("collab-sync-result", serde_json::to_value(res).unwrap_or(serde_json::Value::Null));
                }
            }
        }
    });
}

pub fn notify_local_create(engine: &CollabEngine, host: &Arc<dyn CollabHost>, vault_path: &str, rel_path: &str, is_dir: bool) {
    let clean_p = clean_rel(rel_path);
    if clean_p.is_empty() {
        return;
    }
    let app_c = host.clone();
    let eng_c = engine.clone();
    let vp = vault_path.to_string();
    crate::spawn(async move {
        let engine = eng_c;
        let Ok(node) = engine.ensure_node(&app_c).await else {
            return;
        };
        let Ok(state) = load_collab_file(&vp) else {
            return;
        };
        for share in &state.shares {
            let Some(share_rel) = vault_rel_to_share_rel(share, &node.node_id_str, &clean_p) else {
                continue;
            };
            if !is_authorized_for_path(share, &node.node_id_str, &share_rel, true) {
                continue;
            }
            if let Ok((doc, _)) = engine.ensure_share_doc(&app_c, &vp, &share.id).await {
                if is_dir {
                    let key = format!("{}{share_rel}", super::docs_sync::PREFIX_DIR);
                    if let Err(e) = doc.set_bytes(node.my_author, key.into_bytes(), b"1".to_vec()).await {
                        append_sync_log(&vp, &format!("create_dir: set_bytes failed for {share_rel}: {e}"));
                    }
                    let addrs = super::docs_sync::all_member_addrs(share, &node.node_id_str);
                    if !addrs.is_empty() {
                        let _ = doc.start_sync(addrs).await;
                    }
                } else {
                    let _ = engine.reconcile_share_doc(&app_c, &vp, &share.id).await;
                }
            }
        }
    });
}

pub async fn notify_local_deletes(engine: &CollabEngine, host: &Arc<dyn CollabHost>, vault_path: &str, items: &[(String, bool)]) {
    let items_vec: Vec<(String, bool)> = items
        .iter()
        .map(|(p, d)| (clean_rel(p), *d))
        .filter(|(p, _)| !p.is_empty())
        .collect();
    if items_vec.is_empty() {
        return;
    }

    let Ok(node) = engine.ensure_node(&host).await else {
        return;
    };
    let Ok(state) = load_collab_file(vault_path) else {
        return;
    };
    let mut sync_state = load_docs_sync_state(vault_path);
    let mut sync_dirty = false;
    let mut to_publish: Vec<(ShareEntry, DocDeleteOp)> = Vec::new();
    let local_name = engine.inner.local_device_name.read().await.clone();
    let local_avatar = engine.inner.local_avatar_id.read().await.clone();

    let mut forget_targets: Vec<(String, String, bool)> = Vec::new();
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
            let pending_peers = share_peer_set(share, &node.node_id_str);
            if !pending_peers.is_empty() {
                add_local_delete_tombstone_tracked(
                    &mut sync_state,
                    &op_id,
                    &share.id,
                    &share_rel,
                    is_dir,
                    created_at,
                    pending_peers,
                );
                sync_dirty = true;
            }
            forget_targets.push((share.id.clone(), share_rel.clone(), is_dir));
            let op = DocDeleteOp {
                id: op_id,
                rel_path: share_rel,
                is_dir,
                sender_node_id: node.node_id_str.clone(),
                sender_name: local_name.clone(),
                sender_avatar_id: local_avatar.clone(),
                created_at,
            };
            to_publish.push((share.clone(), op));
        }
    }
    if sync_dirty {
        save_docs_sync_state(vault_path, &sync_state);
    }
    for (share_id, share_rel, is_dir) in forget_targets {
        engine
            .forget_local_deleted_paths(vault_path, &share_id, &share_rel, is_dir)
            .await;
    }

    if !to_publish.is_empty() {
        let app_c = host.clone();
        let eng_c = engine.clone();
        let vp = vault_path.to_string();
        crate::spawn(async move {
            let engine = eng_c;
            for (share, op) in to_publish {
                engine.publish_delete_op(&app_c, &vp, &share, &op).await;
            }
        });
    }
}

