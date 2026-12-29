use std::collections::HashSet;
use std::fs;
use std::sync::Arc;

use super::host::CollabHost;
use std::time::Duration;

use futures_lite::StreamExt;
use iroh::EndpointId;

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
        share.removed_peers.retain(|t| t.node_id != clean_peer);
        share.peers.push(SharePeerPermission {
            node_id: clean_peer.clone(),
            name: peer_label,
            role: "editor".to_string(),
            allowed_paths: Vec::new(),
            added_by: node.node_id_str.clone(),
            updated_at: now_unix_secs(),
        });
    }
    save_collab_file(&vault_path, &state)?;

    let updated_share = state
        .shares
        .iter()
        .find(|s| s.id == share_id)
        .cloned()
        .ok_or_else(|| "Share not found".to_string())?;
    {
        let eng_t = engine.clone();
        let host_t = host.clone();
        let share_t = updated_share.clone();
        crate::spawn(async move {
            let _ = eng_t.ensure_topic_sender(&host_t, &share_t).await;
        });
    }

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
                added_by: offer.owner_node_id.clone(),
                updated_at: 0,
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
            removed_peers: Vec::new(),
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
                share.removed_peers.retain(|t| t.node_id != peer_node_id);
                share.removed_peers.push(RemovedPeerTombstone {
                    node_id: peer_node_id.clone(),
                    removed_by: node.node_id_str.clone(),
                    removed_at: now_unix_secs(),
                });
                owned_updated_shares.push(share.id.clone());
            }
        }
    }
    save_collab_file(&vault_path, &state)?;

    for sid in owned_updated_shares {
        {
            let eng_g = engine.clone();
            let host_g = host.clone();
            let vp_g = vault_path.clone();
            let sid_g = sid.clone();
            crate::spawn(async move {
                let _ = eng_g.gossip_share_membership(&host_g, &vp_g, &sid_g).await;
            });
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
    }
    save_collab_file(&vault_path, &state)?;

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
    _share_id: String,
    _rel_path: String,
) -> Result<CollabStateResponse, String> {
    let node = engine.ensure_node(&host).await?;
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
    _share_id: String,
    _rel_path: String,
) -> Result<CollabStateResponse, String> {
    let node = engine.ensure_node(&host).await?;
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

    });
}

/// Pure state helper: replace `old_node_id` with `new_node_id` across `trusted_devices`
/// and all shares (preserving permissions & role, tombstoning `old_node_id`).
/// Returns the list of affected share IDs.
pub fn apply_replace_peer_id_in_state(
    state: &mut CollabFileState,
    share_id: &str,
    local_node_id: &str,
    old_node_id: &str,
    new_node_id: &str,
    new_name: Option<&str>,
    now: u64,
) -> Result<Vec<String>, String> {
    let old_id = old_node_id.trim();
    let new_id = new_node_id.trim();
    if old_id.is_empty() || new_id.is_empty() {
        return Err("Both old and new device IDs are required".to_string());
    }
    if old_id == new_id {
        return Err("New device ID is the same as the current device ID".to_string());
    }
    if new_id == local_node_id {
        return Err("Cannot replace a peer with this device's own ID".to_string());
    }

    let prev_trusted = state
        .trusted_devices
        .iter()
        .find(|d| d.node_id == old_id)
        .cloned();
    let preferred_name = new_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            prev_trusted
                .as_ref()
                .map(|d| d.name.clone())
                .filter(|s| !s.trim().is_empty())
        })
        .unwrap_or_else(|| "Peer".to_string());
    let preferred_avatar = prev_trusted
        .as_ref()
        .map(|d| d.avatar_id.clone())
        .unwrap_or_default();

    state.trusted_devices.retain(|d| d.node_id != old_id);
    if !state.removed_trusted_devices.iter().any(|id| id == old_id) {
        state.removed_trusted_devices.push(old_id.to_string());
    }
    clear_removed_trusted(state, new_id);
    upsert_trusted_device(state, new_id, &preferred_name, &preferred_avatar);

    let mut affected_share_ids = Vec::new();
    for share in &mut state.shares {
        let has_old_owner = share.owner_node_id == old_id;
        let has_old_peer = share.peers.iter().any(|p| p.node_id == old_id);
        if share.id != share_id && !has_old_owner && !has_old_peer {
            continue;
        }
        affected_share_ids.push(share.id.clone());

        if has_old_owner {
            share.owner_node_id = new_id.to_string();
        }

        let mut preserved_role = "editor".to_string();
        let mut preserved_paths = Vec::new();
        let mut preserved_name = preferred_name.clone();
        if let Some(old_peer) = share.peers.iter().find(|p| p.node_id == old_id) {
            preserved_role = old_peer.role.clone();
            preserved_paths = old_peer.allowed_paths.clone();
            if new_name.map(str::trim).filter(|s| !s.is_empty()).is_none()
                && !old_peer.name.trim().is_empty()
            {
                preserved_name = old_peer.name.clone();
            }
        }

        share.peers.retain(|p| p.node_id != old_id);
        share.removed_peers.retain(|t| t.node_id != new_id);
        share.removed_peers.retain(|t| t.node_id != old_id);
        share.removed_peers.push(RemovedPeerTombstone {
            node_id: old_id.to_string(),
            removed_at: now,
            removed_by: local_node_id.to_string(),
        });

        if let Some(existing_new) = share.peers.iter_mut().find(|p| p.node_id == new_id) {
            existing_new.name = preserved_name;
            existing_new.role = preserved_role;
            existing_new.allowed_paths = preserved_paths;
            existing_new.updated_at = now;
        } else {
            share.peers.push(SharePeerPermission {
                node_id: new_id.to_string(),
                name: preserved_name,
                role: preserved_role,
                allowed_paths: preserved_paths,
                added_by: local_node_id.to_string(),
                updated_at: now,
            });
        }
    }

    if affected_share_ids.is_empty() {
        return Err("Share not found".to_string());
    }
    Ok(affected_share_ids)
}

pub async fn collab_replace_peer_id(
    host: Arc<dyn CollabHost>,
    engine: &CollabEngine,
    vault_path: String,
    share_id: String,
    old_node_id: String,
    new_node_id: String,
    new_name: Option<String>,
) -> Result<CollabStateResponse, String> {
    let node = engine.ensure_node(&host).await?;
    let clean_old = old_node_id.trim().to_string();
    let clean_new = new_node_id.trim().to_string();
    let peer_ep = clean_new
        .parse::<EndpointId>()
        .map_err(|e| format!("Invalid new device ID: {e}"))?;

    let mut state = load_collab_file(&vault_path)?;
    let affected_share_ids = apply_replace_peer_id_in_state(
        &mut state,
        &share_id,
        &node.node_id_str,
        &clean_old,
        &clean_new,
        new_name.as_deref(),
        now_unix_secs(),
    )?;
    save_collab_file(&vault_path, &state)?;

    for sid in affected_share_ids {
        let Some(updated_share) = state.shares.iter().find(|s| s.id == sid).cloned() else {
            continue;
        };
        {
            let eng_t = engine.clone();
            let host_t = host.clone();
            let share_t = updated_share.clone();
            crate::spawn(async move {
                let _ = eng_t.ensure_topic_sender(&host_t, &share_t).await;
            });
        }

        // Push a direct share offer to the newly scanned device ID so if it reinstalled
        // fresh, it can immediately accept & rejoin without needing a separate invite link.
        let offer = DirectShareOffer {
            id: next_op_id("offer"),
            share_id: updated_share.id.clone(),
            share_name: updated_share.name.clone(),
            scope: updated_share.scope.clone(),
            target_path: updated_share.target_path.clone(),
            topic_id: updated_share.topic_id.clone(),
            owner_node_id: if updated_share.owner_node_id.is_empty() {
                node.node_id_str.clone()
            } else {
                updated_share.owner_node_id.clone()
            },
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
        if CollabEngine::send_request_with_timeout(&node, peer_ep, &req, 6_000)
            .await
            .is_err()
        {
            engine
                .inner
                .pending_outgoing_offers
                .lock()
                .await
                .insert((vault_path.clone(), sid.clone(), clean_new.clone()), offer);
        }

        // Gossip updated membership to all peers in the share so everyone gets the latest ID.
        let eng_g = engine.clone();
        let host_g = host.clone();
        let vp_g = vault_path.clone();
        let sid_g = sid.clone();
        crate::spawn(async move {
            let _ = eng_g.gossip_share_membership(&host_g, &vp_g, &sid_g).await;
        });
    }

    let resp = engine
        .state_response_full(&vault_path, &node.node_id_str)
        .await?;
    let _ = host.emit_event(
        "collab-state-changed",
        serde_json::to_value(resp.clone()).unwrap_or(serde_json::Value::Null),
    );
    Ok(resp)
}

/// Legacy v1 watcher hook (no-op: `rn-sync` v2 owns vault file & `.rdb` sync).
pub fn notify_fs_change(_engine: &CollabEngine, _host: &Arc<dyn CollabHost>, _vault_path: &str) {}

/// Legacy v1 create hook (no-op: `rn-sync` v2 owns vault file & `.rdb` sync).
pub fn notify_local_create(_engine: &CollabEngine, _host: &Arc<dyn CollabHost>, _vault_path: &str, _rel_path: &str, _is_dir: bool) {}

/// Legacy v1 delete hook (no-op: `rn-sync` v2 owns vault file & `.rdb` sync).
pub async fn notify_local_deletes(_engine: &CollabEngine, _host: &Arc<dyn CollabHost>, _vault_path: &str, _items: &[(String, bool)]) {}
