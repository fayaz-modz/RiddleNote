use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::fs;
use std::str::FromStr;
use std::time::Duration;

use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use futures_lite::StreamExt as _;
use iroh::EndpointId;
use iroh_blobs::api::blobs::ImportMode;
use iroh_docs::{AuthorId, Entry};
use yrs::{ReadTxn as _, Transact as _};
use super::host::CollabHost;

use super::json_crdt::{
    apply_json_diff, is_json_rel_path, json_doc_to_string, seed_json_doc_if_empty,
};
use super::crdt::{
    apply_text_diff, apply_updates, doc_full_state, doc_is_empty_sv, doc_text,
    seed_doc_if_empty,
};
use super::paths::{clean_rel, share_base_dir, share_rel_to_vault_rel};
use super::store::{
    collect_share_files, conflict_duplicate_rel_path, excluded_nested_prefixes,
    is_authorized_for_path, is_excluded_nested, is_text_rel_path, load_collab_file,
    load_docs_sync_state, merge_json_settings, now_unix_secs, save_collab_file,
    save_docs_sync_state, share_peer_set,
};
use super::types::{
    CollabSyncResult, DocDeleteAck, DocDeleteOp, DocMemberAddOp,
    DocMembersManifest, DocRenameOp, IncomingDeleteNotice, SharePeerPermission, ShareScope, SignedAuthorClaim,
    TrustedDevice,
};
use super::is_share_pending_mount;
use super::CollabEngine;


use super::docs_sync::{
    all_member_addrs, apply_delete_ack_to_tombstones, gc_acked_tombstones_when_clean,
    gc_tombstones_for_removed_peers,
    is_delete_pending, is_locally_deleted, path_matches_delete, add_local_delete_tombstone,
    verify_author_claim, DeleteAckOutcome, KEY_MEMBERS, PREFIX_AUTHOR, PREFIX_BLOB, PREFIX_CRDT,
    PREFIX_DELETE, PREFIX_DELETE_ACK, PREFIX_DIR, PREFIX_MEMBER_ADD, PREFIX_RENAME,
};

impl CollabEngine {
    /// Full topological reconciliation of a share against its `iroh-docs` replica + local disk.
    pub(crate) async fn reconcile_share_doc(
        &self,
        host: &Arc<dyn CollabHost>,
        vault_path: &str,
        share_id: &str,
    ) -> Result<CollabSyncResult, String> {
        self.reconcile_share_doc_with_host(host, vault_path, share_id)
            .await
    }

    pub(crate) async fn reconcile_share_doc_with_host(
        &self,
        host: &Arc<dyn CollabHost>,
        vault_path: &str,
        share_id: &str,
    ) -> Result<CollabSyncResult, String> {
        let lock = self.share_sync_lock(vault_path, share_id).await;
        // Single-flight with coalescing: never run two reconciles for
        // the same share concurrently (background loop, iroh-docs
        // subscription, and manual sync_now all funnel through here).
        // If a run is already in progress, wait for it; afterwards only
        // re-run if new pending work was marked while it was running
        // (the in-progress run clears the pending mark when it starts,
        // so a mark present now means changes arrived after its scan).
        let _guard = match lock.try_lock() {
            Ok(g) => g,
            Err(_) => {
                let g = lock.lock().await;
                let has_pending = self
                    .inner
                    .pending_sync
                    .lock()
                    .await
                    .remove(&(vault_path.to_string(), share_id.to_string()));
                if !has_pending {
                    return Ok(CollabSyncResult {
                        updated_files: Vec::new(),
                        merged_files: Vec::new(),
                        pushed_files: Vec::new(),
                        conflict_files: Vec::new(),
                        peers_contacted: 0,
                        errors: Vec::new(),
                    });
                }
                g
            }
        };
        self.inner
            .pending_sync
            .lock()
            .await
            .remove(&(vault_path.to_string(), share_id.to_string()));

        let node = self.ensure_node_with_host(host).await?;
        let local_id = node.node_id_str.clone();
        let my_author = node.my_author;

        let (doc, mut share) = self.ensure_share_doc_with_host(host, vault_path, share_id).await?;
        let pending_mount = {
            let state = load_collab_file(vault_path).unwrap_or_default();
            is_share_pending_mount(&state, &share, &local_id)
        };
        if pending_mount {
            return Ok(CollabSyncResult {
                updated_files: Vec::new(),
                merged_files: Vec::new(),
                pushed_files: Vec::new(),
                conflict_files: Vec::new(),
                peers_contacted: 0,
                errors: Vec::new(),
            });
        }

        let mut updated_files = Vec::new();
        let mut merged_files = Vec::new();
        let mut pushed_files = Vec::new();
        let mut conflict_files = Vec::new();
        let mut disk_changed = false;
        let mut collab_state_changed = false;
        let sync_started = std::time::Instant::now();
        let mut bytes_transferred: u64 = 0;
        let mut completed_count: usize = 0;
        let in_sync_now = self
            .inner
            .sync_now_depth
            .load(std::sync::atomic::Ordering::SeqCst)
            > 0;

        let mut local_sync_state = load_docs_sync_state(vault_path);
        let member_peer_ids: Vec<EndpointId> = Self::peer_ids_for_share(&share, &local_id);

        // 1. Resolve verified AuthorId -> EndpointId claims from all peers in this replica.
        let mut author_to_node: HashMap<AuthorId, String> = HashMap::new();
        author_to_node.insert(my_author, local_id.clone());
        if let Ok(owner_auth) = AuthorId::from_str(&share.owner_author_id) {
            author_to_node.insert(owner_auth, share.owner_node_id.clone());
        }
        let verified_prefix = format!("{}|", share.id);
        for (k, node_id) in &local_sync_state.verified_authors {
            if let Some(auth_hex) = k.strip_prefix(&verified_prefix) {
                if let Ok(auth) = AuthorId::from_str(auth_hex) {
                    author_to_node.entry(auth).or_insert_with(|| node_id.clone());
                }
            }
        }
        let author_entries = self.read_entries_with_prefix(&doc, PREFIX_AUTHOR).await;
        if author_entries.is_empty() && in_sync_now {
            crate::collab::store::append_sync_log(
                vault_path,
                &format!("reconcile: no __meta__/author/* entries found for share={}", share.id),
            );
        }
        for entry in author_entries {
            let entry_key = String::from_utf8_lossy(entry.key()).to_string();
            let entry_author = entry.author().to_string();
            let bytes = match self
                .read_entry_bytes_or_fetch(host, &entry, &member_peer_ids)
                .await
            {
                Ok(b) => b,
                Err(reason) => {
                    let cached = author_to_node.contains_key(&entry.author());
                    crate::collab::store::append_sync_log(
                        vault_path,
                        &format!(
                            "reconcile: author claim {entry_key} (author={entry_author}) {reason} (cached={cached})"
                        ),
                    );
                    continue;
                }
            };
            let claim = match serde_json::from_slice::<SignedAuthorClaim>(&bytes) {
                Ok(c) => c,
                Err(e) => {
                    crate::collab::store::append_sync_log(
                        vault_path,
                        &format!("reconcile: author claim {entry_key} bad json: {e}"),
                    );
                    continue;
                }
            };
            if claim.author_id != entry_author {
                crate::collab::store::append_sync_log(
                    vault_path,
                    &format!(
                        "reconcile: author claim {entry_key} author mismatch claim={} entry={entry_author}",
                        claim.author_id
                    ),
                );
                continue;
            }
            if !verify_author_claim(&share.id, &claim) {
                crate::collab::store::append_sync_log(
                    vault_path,
                    &format!(
                        "reconcile: author claim {entry_key} signature verify FAILED node={} author={entry_author}",
                        claim.node_id
                    ),
                );
                continue;
            }
            author_to_node.insert(entry.author(), claim.node_id.clone());
            local_sync_state
                .verified_authors
                .insert(format!("{verified_prefix}{entry_author}"), claim.node_id.clone());
            if !claim.name.is_empty() && claim.node_id != local_id {
                let clean_name = claim.name.trim();
                {
                    let mut map = self.inner.peer_statuses.lock().await;
                    if let Some(st) = map.get_mut(&claim.node_id) {
                        if !clean_name.is_empty() && st.name != clean_name {
                            st.name = clean_name.to_string();
                            collab_state_changed = true;
                        }
                        if !claim.avatar_id.trim().is_empty() && st.avatar_id != claim.avatar_id {
                            st.avatar_id = claim.avatar_id.clone();
                            collab_state_changed = true;
                        }
                    }
                }
                let mut collab_file = load_collab_file(vault_path).unwrap_or_default();
                let mut dirty = false;
                if let Some(d) = collab_file
                    .trusted_devices
                    .iter_mut()
                    .find(|d| d.node_id == claim.node_id)
                {
                    if d.name != clean_name {
                        d.name = clean_name.to_string();
                        dirty = true;
                    }
                    if !claim.avatar_id.trim().is_empty() && d.avatar_id != claim.avatar_id {
                        d.avatar_id = claim.avatar_id.clone();
                        dirty = true;
                    }
                } else if !collab_file
                    .removed_trusted_devices
                    .iter()
                    .any(|id| id == &claim.node_id)
                {
                    collab_file.trusted_devices.push(TrustedDevice {
                        node_id: claim.node_id.clone(),
                        name: clean_name.to_string(),
                        avatar_id: claim.avatar_id.clone(),
                        trusted_at: now_unix_secs(),
                    });
                    dirty = true;
                }
                for s in &mut collab_file.shares {
                    if s.owner_node_id == claim.node_id && s.owner_name != clean_name {
                        s.owner_name = clean_name.to_string();
                        dirty = true;
                    }
                    for p in &mut s.peers {
                        if p.node_id == claim.node_id && p.name != clean_name {
                            p.name = clean_name.to_string();
                            dirty = true;
                        }
                    }
                }
                if dirty {
                    let _ = save_collab_file(vault_path, &collab_file);
                    collab_state_changed = true;
                }
            }
        }

        // 2. Sync membership from Owner's __meta__/members.json + editor __meta__/member-add/* ops.
        let mut manifest_updated_at: u64 = 0;
        let mut manifest_opt: Option<DocMembersManifest> = None;
        if share.owner_node_id != local_id {
            if let Ok(owner_auth) = AuthorId::from_str(&share.owner_author_id) {
                if let Ok(Some(member_entry)) = doc.get_exact(owner_auth, KEY_MEMBERS, false).await {
                    if let Ok(bytes) = self
                        .read_entry_bytes_or_fetch(host, &member_entry, &member_peer_ids)
                        .await
                    {
                        if let Ok(manifest) = serde_json::from_slice::<DocMembersManifest>(&bytes) {
                            if manifest.owner_node_id == share.owner_node_id {
                                manifest_updated_at = manifest.updated_at;
                                manifest_opt = Some(manifest);
                            }
                        }
                    }
                }
            }
        } else if let Ok(Some(member_entry)) = doc.get_exact(my_author, KEY_MEMBERS, false).await {
            if let Some(bytes) = self.read_entry_bytes_with_host(host, &member_entry).await {
                if let Ok(manifest) = serde_json::from_slice::<DocMembersManifest>(&bytes) {
                    manifest_updated_at = manifest.updated_at;
                }
            }
        }

        let mut pending_member_adds: Vec<DocMemberAddOp> = Vec::new();
        let member_add_entries = self.read_entries_with_prefix(&doc, PREFIX_MEMBER_ADD).await;
        for entry in member_add_entries {
            let Some(sender_node) = author_to_node.get(&entry.author()) else {
                continue;
            };
            let is_editor = sender_node == &share.owner_node_id
                || share
                    .peers
                    .iter()
                    .any(|p| &p.node_id == sender_node && p.role != "viewer")
                || manifest_opt
                    .as_ref()
                    .map(|m| m.peers.iter().any(|p| &p.node_id == sender_node && p.role != "viewer"))
                    .unwrap_or(false);
            if !is_editor {
                continue;
            }
            let Ok(bytes) = self
                .read_entry_bytes_or_fetch(host, &entry, &member_peer_ids)
                .await
            else {
                continue;
            };
            let Ok(op) = serde_json::from_slice::<DocMemberAddOp>(&bytes) else {
                continue;
            };
            if op.share_id != share.id || op.added_by_node_id != *sender_node {
                continue;
            }
            if op.added_at > manifest_updated_at && !op.node_id.trim().is_empty() {
                pending_member_adds.push(op);
            }
        }

        if let Some(manifest) = manifest_opt {
            let mut collab_file = load_collab_file(vault_path)?;
            let am_member = manifest.peers.iter().any(|p| p.node_id == local_id)
                || pending_member_adds.iter().any(|op| op.node_id == local_id);
            if !am_member {
                collab_file.shares.retain(|s| s.id != share.id);
                let _ = save_collab_file(vault_path, &collab_file);
                let _ = doc.leave().await;
                host.emit_event(
                    "collab-share-revoked",
                    serde_json::json!({
                        "shareId": share.id,
                        "shareName": share.name,
                        "ownerName": share.owner_name,
                    }),
                );
                return Ok(CollabSyncResult {
                    updated_files,
                    merged_files,
                    pushed_files,
                    conflict_files,
                    peers_contacted: 0,
                    errors: Vec::new(),
                });
            }

            let mut peers = manifest.peers.clone();
            if !share.owner_node_id.is_empty()
                && !peers.iter().any(|p| p.node_id == share.owner_node_id)
            {
                peers.push(SharePeerPermission {
                    node_id: share.owner_node_id.clone(),
                    name: if !manifest.owner_name.is_empty() {
                        manifest.owner_name.clone()
                    } else if !share.owner_name.is_empty() {
                        share.owner_name.clone()
                    } else {
                        "Owner".to_string()
                    },
                    role: "editor".to_string(),
                    allowed_paths: Vec::new(),
                });
            }
            for op in &pending_member_adds {
                if !peers.iter().any(|p| p.node_id == op.node_id) {
                    peers.push(SharePeerPermission {
                        node_id: op.node_id.clone(),
                        name: if op.name.is_empty() {
                            "Peer".to_string()
                        } else {
                            op.name.clone()
                        },
                        role: if op.role.is_empty() {
                            "editor".to_string()
                        } else {
                            op.role.clone()
                        },
                        allowed_paths: op.allowed_paths.clone(),
                    });
                }
            }

            let old_peers_json = serde_json::to_string(&share.peers).unwrap_or_default();
            let new_peers_json = serde_json::to_string(&peers).unwrap_or_default();
            if old_peers_json != new_peers_json
                || share.share_media != manifest.share_media
                || (!manifest.owner_name.is_empty() && share.owner_name != manifest.owner_name)
            {
                if let Some(s) = collab_file.shares.iter_mut().find(|s| s.id == share.id) {
                    s.peers = peers;
                    s.share_media = manifest.share_media;
                    if !manifest.owner_name.is_empty() {
                        s.owner_name = manifest.owner_name.clone();
                    }
                    share = s.clone();
                }
                for op in &pending_member_adds {
                    if op.node_id != local_id
                        && !collab_file
                            .removed_trusted_devices
                            .iter()
                            .any(|id| id == &op.node_id)
                        && !collab_file.trusted_devices.iter().any(|d| d.node_id == op.node_id)
                    {
                        collab_file.trusted_devices.push(TrustedDevice {
                            node_id: op.node_id.clone(),
                            name: if op.name.is_empty() {
                                "Peer".to_string()
                            } else {
                                op.name.clone()
                            },
                            avatar_id: String::new(),
                            trusted_at: now_unix_secs(),
                        });
                    }
                }
                let _ = save_collab_file(vault_path, &collab_file);
                collab_state_changed = true;
                let _ = self.ensure_topic_sender(host, &share).await;
                let addrs = all_member_addrs(&share, &local_id);
                if !addrs.is_empty() {
                    let _ = doc.start_sync(addrs).await;
                }
            }
        } else if !pending_member_adds.is_empty() {
            let mut collab_file = load_collab_file(vault_path)?;
            let mut dirty = false;
            for op in &pending_member_adds {
                if op.node_id == local_id {
                    continue;
                }
                if let Some(s) = collab_file.shares.iter_mut().find(|s| s.id == share.id) {
                    if !s.peers.iter().any(|p| p.node_id == op.node_id) {
                        s.peers.push(SharePeerPermission {
                            node_id: op.node_id.clone(),
                            name: if op.name.is_empty() {
                                "Peer".to_string()
                            } else {
                                op.name.clone()
                            },
                            role: if op.role.is_empty() {
                                "editor".to_string()
                            } else {
                                op.role.clone()
                            },
                            allowed_paths: op.allowed_paths.clone(),
                        });
                        share = s.clone();
                        dirty = true;
                    }
                }
                if !collab_file
                    .removed_trusted_devices
                    .iter()
                    .any(|id| id == &op.node_id)
                    && !collab_file.trusted_devices.iter().any(|d| d.node_id == op.node_id)
                {
                    collab_file.trusted_devices.push(TrustedDevice {
                        node_id: op.node_id.clone(),
                        name: if op.name.is_empty() {
                            "Peer".to_string()
                        } else {
                            op.name.clone()
                        },
                        avatar_id: String::new(),
                        trusted_at: now_unix_secs(),
                    });
                    dirty = true;
                }
            }
            if dirty {
                let _ = save_collab_file(vault_path, &collab_file);
                collab_state_changed = true;
                if share.owner_node_id == local_id {
                    let _ = self.publish_members_manifest(&doc, my_author, &share).await;
                }
                let _ = self.ensure_topic_sender(host, &share).await;
                let addrs = all_member_addrs(&share, &local_id);
                if !addrs.is_empty() {
                    let _ = doc.start_sync(addrs).await;
                }
            }
        }

        let base = share_base_dir(vault_path, &share, &local_id)?;
        let _ = fs::create_dir_all(&base);
        let excluded_nested = excluded_nested_prefixes(vault_path, &share, &local_id);

        let mut gc_tombstone_keys: HashSet<(String, String)> = HashSet::new();
        let mut recreated_delete_ops: Vec<String> = Vec::new();
        // A tombstoned path that exists on disk again was recreated locally; drop the tombstone
        // and remove any matching `del/<op_id>` we published so peers can sync the recreated file.
        local_sync_state.local_delete_tombstones.retain(|t| {
            let keep = t.share_id != share.id || !base.join(&t.rel_path).exists();
            if !keep {
                gc_tombstone_keys.insert((t.share_id.clone(), t.rel_path.clone()));
                if !t.op_id.is_empty() {
                    recreated_delete_ops.push(t.op_id.clone());
                }
            }
            keep
        });
        for op_id in recreated_delete_ops {
            let key = format!("{PREFIX_DELETE}{op_id}");
            let _ = doc.del(my_author, key.into_bytes()).await;
        }
        let valid_peers = share_peer_set(&share, &local_id);
        for key in gc_tombstones_for_removed_peers(&mut local_sync_state, &share.id, &valid_peers) {
            gc_tombstone_keys.insert(key);
            collab_state_changed = true;
        }
        let mut seen_renames: HashSet<String> = local_sync_state.seen_rename_ids.iter().cloned().collect();
        let mut seen_deletes: HashSet<String> = local_sync_state.seen_delete_ids.iter().cloned().collect();

        // 3. Apply topologically synced Renames (`ren/*`) from authorized editors.
        let mut applied_renames: Vec<(String, String)> = Vec::new();
        let rename_entries = self.read_entries_with_prefix(&doc, PREFIX_RENAME).await;
        for entry in rename_entries {
            let Some(sender_node) = author_to_node.get(&entry.author()) else {
                let k = String::from_utf8_lossy(entry.key());
                crate::collab::store::append_sync_log(
                    vault_path,
                    &format!("reconcile: skip {k} (unverified author {})", entry.author()),
                );
                continue;
            };
            if sender_node == &local_id {
                continue;
            }
            let Some(bytes) = self.read_entry_bytes_with_host(host, &entry).await else {
                continue;
            };
            let Ok(op) = serde_json::from_slice::<DocRenameOp>(&bytes) else {
                continue;
            };
            if seen_renames.contains(&op.id) {
                continue;
            }
            if !is_authorized_for_path(&share, sender_node, &op.old_path, true)
                || !is_authorized_for_path(&share, sender_node, &op.new_path, true)
            {
                continue;
            }
            seen_renames.insert(op.id.clone());
            local_sync_state.seen_rename_ids.push(op.id.clone());

            let old_abs = base.join(&op.old_path);
            let new_abs = base.join(&op.new_path);
            let mut handled = false;
            if old_abs.exists() && !new_abs.exists() {
                if let Some(parent) = new_abs.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                if fs::rename(&old_abs, &new_abs).is_ok() {
                    disk_changed = true;
                    updated_files.push(op.new_path.clone());
                    applied_renames.push((
                        share_rel_to_vault_rel(&share, &local_id, &op.old_path),
                        share_rel_to_vault_rel(&share, &local_id, &op.new_path),
                    ));
                    handled = true;
                }
            } else if old_abs.exists() && new_abs.exists() {
                let removed = if op.is_dir {
                    fs::remove_dir_all(&old_abs).is_ok()
                } else {
                    fs::remove_file(&old_abs).is_ok()
                };
                if removed {
                    disk_changed = true;
                    updated_files.push(op.new_path.clone());
                    handled = true;
                }
            } else {
                // old_path is already absent locally; still tombstone and erase stale entries.
                handled = true;
            }
            if handled {
                add_local_delete_tombstone(
                    &mut local_sync_state,
                    &share.id,
                    &op.old_path,
                    op.is_dir,
                    now_unix_secs(),
                );
                self.forget_local_deleted_paths(
                    vault_path,
                    &share.id,
                    &op.old_path,
                    op.is_dir,
                )
                .await;
                self.erase_own_path_entries_for_doc(
                    &doc,
                    my_author,
                    &op.old_path,
                    op.is_dir,
                )
                .await;
            } else {
                seen_renames.remove(&op.id);
                local_sync_state.seen_rename_ids.retain(|id| id != &op.id);
            }
        }

        // 4. Apply topologically synced Delete notices (`del/*`) from authorized editors.
        let mut active_delete_ops: HashSet<String> = HashSet::new();
        let delete_entries = self.read_entries_with_prefix(&doc, PREFIX_DELETE).await;
        for entry in delete_entries {
            let Some(sender_node) = author_to_node.get(&entry.author()) else {
                let k = String::from_utf8_lossy(entry.key());
                crate::collab::store::append_sync_log(
                    vault_path,
                    &format!("reconcile: skip {k} (unverified author {})", entry.author()),
                );
                continue;
            };
            if sender_node == &local_id {
                // If we previously deleted a file and later recreated it on disk, remove our stale `del/*` entry.
                if let Some(bytes) = self.read_entry_bytes_with_host(host, &entry).await {
                    if let Ok(op) = serde_json::from_slice::<DocDeleteOp>(&bytes) {
                        if base.join(&op.rel_path).exists() {
                            let _ = doc.del(my_author, entry.key().to_vec()).await;
                            crate::collab::store::append_sync_log(
                                vault_path,
                                &format!("reconcile: erased stale own del/{} ({} exists locally)", op.id, op.rel_path),
                            );
                            continue;
                        }
                        active_delete_ops.insert(op.id);
                    }
                }
                continue;
            }
            let Some(bytes) = self.read_entry_bytes_with_host(host, &entry).await else {
                continue;
            };
            let Ok(op) = serde_json::from_slice::<DocDeleteOp>(&bytes) else {
                continue;
            };
            active_delete_ops.insert(op.id.clone());
            if seen_deletes.contains(&op.id) || is_excluded_nested(&op.rel_path, &excluded_nested) {
                continue;
            }
            if !is_authorized_for_path(&share, sender_node, &op.rel_path, true) {
                continue;
            }
            seen_deletes.insert(op.id.clone());
            local_sync_state.seen_delete_ids.push(op.id.clone());

            if base.join(&op.rel_path).exists() {
                let mut collab_file = load_collab_file(vault_path)?;
                if !collab_file
                    .incoming_deletes
                    .iter()
                    .any(|d| d.id == op.id || (d.share_id == share.id && d.rel_path == op.rel_path && d.status == "pending"))
                {
                    collab_file.incoming_deletes.push(IncomingDeleteNotice {
                        id: op.id.clone(),
                        share_id: share.id.clone(),
                        share_name: share.name.clone(),
                        rel_path: op.rel_path.clone(),
                        is_dir: op.is_dir,
                        sender_node_id: op.sender_node_id.clone(),
                        sender_name: op.sender_name.clone(),
                        sender_avatar_id: op.sender_avatar_id.clone(),
                        status: "pending".to_string(),
                        created_at: op.created_at,
                    });
                    let _ = save_collab_file(vault_path, &collab_file);
                    collab_state_changed = true;
                    let sender = if op.sender_name.is_empty() {
                        "A peer"
                    } else {
                        op.sender_name.as_str()
                    };
                    host.emit_event(
                        "collab-notification",
                        serde_json::json!({
                            "kind": "delete-request",
                            "title": "Deletion pending review",
                            "body": format!("{sender} deleted \"{}\" in \"{}\"", op.rel_path, share.name),
                        }),
                    );
                }
            } else {
                // File is already gone here: remember the deletion with its op_id so
                // stale entries cannot bring it back, while recreations can clear it.
                if !is_locally_deleted(&local_sync_state, &share.id, &op.rel_path) {
                    crate::collab::tombstones::add_local_delete_tombstone_acked(
                        &mut local_sync_state,
                        &op.id,
                        &share.id,
                        &op.rel_path,
                        op.is_dir,
                        op.created_at,
                    );
                }
            }
        }

        // 4b. Apply durable Delete Acks (`del-ack/*`) from authorized share peers.
        let ack_entries = self.read_entries_with_prefix(&doc, PREFIX_DELETE_ACK).await;
        for entry in ack_entries {
            let Some(sender_node) = author_to_node.get(&entry.author()) else {
                let k = String::from_utf8_lossy(entry.key());
                crate::collab::store::append_sync_log(
                    vault_path,
                    &format!("reconcile: skip {k} (unverified author {})", entry.author()),
                );
                continue;
            };
            if sender_node == &local_id {
                continue;
            }
            let Some(bytes) = self.read_entry_bytes_with_host(host, &entry).await else {
                continue;
            };
            let Ok(ack) = serde_json::from_slice::<DocDeleteAck>(&bytes) else {
                continue;
            };
            if ack.share_id != share.id || ack.peer_node_id != *sender_node {
                continue;
            }
            match apply_delete_ack_to_tombstones(&mut local_sync_state, &ack) {
                DeleteAckOutcome::GcDeleted => {
                    if !ack.op_id.is_empty() {
                        let key = format!("{PREFIX_DELETE}{}", ack.op_id);
                        let _ = doc.del(my_author, key.into_bytes()).await;
                    }
                    collab_state_changed = true;
                }
                DeleteAckOutcome::MarkedRejected | DeleteAckOutcome::Updated => {
                    collab_state_changed = true;
                }
                DeleteAckOutcome::NotFound => {}
            }
        }

        let collab_file_snapshot = load_collab_file(vault_path).unwrap_or_default();

        // 5. Reconcile CRDT Markdown/Settings documents (`crdt/*`).
        let mut remaining_doc_rels: HashSet<String> = HashSet::new();
        let crdt_entries = self.read_entries_with_prefix(&doc, PREFIX_CRDT).await;
        let mut crdt_by_rel: HashMap<String, Vec<(AuthorId, String, Entry)>> = HashMap::new();
        for entry in crdt_entries {
            let Ok(key_str) = std::str::from_utf8(entry.key()) else {
                continue;
            };
            let Some(raw_rel) = key_str.strip_prefix(PREFIX_CRDT) else {
                continue;
            };
            let rel = clean_rel(raw_rel);
            if rel.is_empty() || is_excluded_nested(&rel, &excluded_nested) {
                continue;
            }
            remaining_doc_rels.insert(rel.clone());
            if share.scope == ShareScope::File && rel != clean_rel(&share.target_path) {
                continue;
            }
            let Some(sender_node) = author_to_node.get(&entry.author()) else {
                crate::collab::store::append_sync_log(
                    vault_path,
                    &format!("reconcile: skip crdt/{rel} (unverified author {})", entry.author()),
                );
                continue;
            };
            if !is_authorized_for_path(&share, sender_node, &rel, true) {
                continue;
            }
            if is_delete_pending(&collab_file_snapshot, &share.id, &rel) {
                crate::collab::store::append_sync_log(
                    vault_path,
                    &format!("reconcile: skip crdt/{rel} (pending incoming delete)"),
                );
                continue;
            }
            if is_locally_deleted(&local_sync_state, &share.id, &rel) {
                let entry_ts = entry.timestamp();
                let recreated = local_sync_state.local_delete_tombstones.iter().any(|t| {
                    t.share_id == share.id
                        && path_matches_delete(&rel, &t.rel_path, t.is_dir)
                        && !t.op_id.is_empty()
                        && !active_delete_ops.contains(&t.op_id)
                        && entry_ts > t.created_at.saturating_add(2).saturating_mul(1_000_000)
                });
                if recreated {
                    let mut dropped_ops = Vec::new();
                    local_sync_state.local_delete_tombstones.retain(|t| {
                        let drop_it = t.share_id == share.id
                            && path_matches_delete(&rel, &t.rel_path, t.is_dir)
                            && !t.op_id.is_empty()
                            && !active_delete_ops.contains(&t.op_id)
                            && entry_ts > t.created_at.saturating_add(2).saturating_mul(1_000_000);
                        if drop_it {
                            gc_tombstone_keys.insert((t.share_id.clone(), t.rel_path.clone()));
                            dropped_ops.push(t.op_id.clone());
                        }
                        !drop_it
                    });
                    crate::collab::store::append_sync_log(
                        vault_path,
                        &format!("reconcile: cleared stale tombstone for recreated {rel} (ops={dropped_ops:?})"),
                    );
                } else {
                    let mut newly_marked = false;
                    // While a tombstone is Pending, keep waiting quietly for the
                    // peer's accept/reject ack. Surface the Restore option only
                    // for still-Pending tombstones on manual sync (`in_sync_now`).
                    // An Acked tombstone (every peer accepted the delete) must
                    // stay Acked even while the entry erase is still
                    // replicating — flipping it to Rejected would block GC
                    // forever and offer a bogus restore for a confirmed delete.
                    for t in local_sync_state.local_delete_tombstones.iter_mut() {
                        let should_offer = t.share_id == share.id
                            && path_matches_delete(&rel, &t.rel_path, t.is_dir)
                            && t.status == crate::collab::types::DeleteTombstoneStatus::Pending
                            && in_sync_now;
                        if should_offer {
                            t.status = crate::collab::types::DeleteTombstoneStatus::Rejected;
                            if !t.rejected_peers.contains(sender_node) {
                                t.rejected_peers.push(sender_node.clone());
                            }
                            newly_marked = true;
                        }
                    }
                    if newly_marked {
                        collab_state_changed = true;
                        host.emit_event(
                            "collab-notification",
                            serde_json::json!({
                                "kind": "recover-file",
                                "title": "File available to recover",
                                "body": format!("\"{rel}\" exists on a peer in \"{}\" but was skipped by a local delete record.", share.name),
                            }),
                        );
                    }
                    crate::collab::store::append_sync_log(
                        vault_path,
                        &format!("reconcile: skip crdt/{rel} (local delete tombstone, recovery offered={newly_marked})"),
                    );
                    continue;
                }
            }
            crdt_by_rel
                .entry(rel)
                .or_default()
                .push((entry.author(), sender_node.clone(), entry));
        }

        let local_files = collect_share_files(vault_path, &share, &local_id, None).unwrap_or_default();
        let mut all_text_rels: HashSet<String> = crdt_by_rel.keys().cloned().collect();
        for rel in &local_files {
            if is_text_rel_path(rel) && !is_locally_deleted(&local_sync_state, &share.id, rel) {
                all_text_rels.insert(rel.clone());
            }
        }

        let total_text_count = all_text_rels.len();
        let mut emitted_busy = false;
        crate::collab::store::append_sync_log(
            vault_path,
            &format!(
                "reconcile: start share={} local_files={} text_rels={total_text_count}",
                share.id,
                local_files.len()
            ),
        );
        if in_sync_now {
            host.emit_event(
                "collab-sync-status",
                serde_json::json!({
                    "state": "indexing",
                    "bytesPerSec": 0,
                    "completedFiles": 0,
                    "totalFiles": total_text_count,
                    "message": format!("Indexing \"{}\" (0/{total_text_count} files)…", share.name),
                }),
            );
            emitted_busy = true;
        }
        for rel in all_text_rels {
            completed_count += 1;
            if in_sync_now
                && (completed_count == 1
                    || completed_count == total_text_count
                    || completed_count % 10 == 0)
            {
                host.emit_event(
                    "collab-sync-status",
                    serde_json::json!({
                        "state": "indexing",
                        "bytesPerSec": 0,
                        "completedFiles": completed_count,
                        "totalFiles": total_text_count,
                        "message": format!("Indexing \"{}\" ({completed_count}/{total_text_count} files)…", share.name),
                    }),
                );
            }
            if (rel == ".riddlenote/settings.json" || rel == ".riddlenote/pinned-tags.json")
                && share.scope != ShareScope::Vault
            {
                continue;
            }
            let abs = base.join(&rel);
            let ydoc = self
                .get_or_open_yrs_doc(vault_path, &share.id, &rel, &local_id)
                .await;

            // Collect new unapplied remote CRDT state updates from authorized authors.
            let force_reload_crdt = doc_is_empty_sv(&ydoc);
            let mut updates_to_apply: Vec<Vec<u8>> = Vec::new();
            let mut newly_applied_keys: Vec<(String, String)> = Vec::new();
            let mut remote_entries_count = 0usize;
            let mut has_new_remote_entry = false;

            if let Some(entries) = crdt_by_rel.get(&rel) {
                remote_entries_count = entries.len();
                for (author, _node_id, entry) in entries {
                    let hash_hex = entry.content_hash().to_hex().to_string();
                    let cache_key = format!("{}|{}|{}", share.id, author, rel);
                    let already_applied =
                        local_sync_state.applied_crdt_hashes.get(&cache_key) == Some(&hash_hex);
                    if !force_reload_crdt && already_applied {
                        continue;
                    }
                    if !already_applied {
                        has_new_remote_entry = true;
                    }
                    match self
                        .read_entry_bytes_or_fetch_timeout(host, entry, &member_peer_ids, 5_000)
                        .await
                    {
                        Ok(bytes) => {
                            updates_to_apply.push(bytes);
                            newly_applied_keys.push((cache_key, hash_hex));
                        }
                        Err(reason) => {
                            crate::collab::store::append_sync_log(
                                vault_path,
                                &format!("reconcile: skip crdt/{rel} ({reason})"),
                            );
                        }
                    }
                }
            }

            let mut remote_changed = false;
            if !updates_to_apply.is_empty() {
                let (changed, delta, _merged) = apply_updates(&ydoc, &updates_to_apply);
                remote_changed = changed;
                for (k, h) in newly_applied_keys {
                    local_sync_state.applied_crdt_hashes.insert(k, h);
                }
                if changed && !delta.is_empty() {
                    host.emit_event(
                        "collab-doc-update",
                        serde_json::json!({
                            "shareId": share.id,
                            "relPath": rel,
                            "senderId": "docs-sync",
                            "updateB64": BASE64.encode(&delta),
                        }),
                    );
                }
            }

            // Reconcile with local disk text.
            let is_open_locally = {
                let pres = self.inner.presence.lock().await;
                pres.get(&share.id).map(|p| p.as_str()) == Some(rel.as_str())
            };
            let doc_key = (vault_path.to_string(), share.id.clone(), rel.clone());
            let is_dirty_crdt = self.inner.doc_registry.lock().await.is_dirty(&doc_key);
            let disk_str_opt = fs::read_to_string(&abs).ok();
            let mut local_disk_changed_crdt = false;

            if !is_open_locally && !is_dirty_crdt {
                if let Some(ref disk_str) = disk_str_opt {
                    if rel == ".riddlenote/settings.json" || rel == ".riddlenote/pinned-tags.json" {
                        let cur_y = if is_json_rel_path(&rel) {
                            json_doc_to_string(&ydoc).unwrap_or_default()
                        } else {
                            doc_text(&ydoc)
                        };
                        if !cur_y.is_empty() && cur_y != *disk_str {
                            let disk_hash = blake3::hash(disk_str.as_bytes()).to_hex().to_string();
                            let prev_disk_hash = self
                                .inner
                                .doc_registry
                                .lock()
                                .await
                                .last_disk_hash(&doc_key);
                            let edited_locally = prev_disk_hash
                                .as_ref()
                                .map(|h| h != &disk_hash)
                                .unwrap_or(!has_new_remote_entry);
                            if edited_locally && is_authorized_for_path(&share, &local_id, &rel, true) {
                                local_disk_changed_crdt |= if is_json_rel_path(&rel) {
                                    apply_json_diff(&ydoc, disk_str)
                                } else {
                                    apply_text_diff(&ydoc, disk_str)
                                };
                            } else {
                                let merged_opt = if rel == ".riddlenote/pinned-tags.json" {
                                    crate::collab::store::merge_pinned_tags_json(disk_str, &cur_y)
                                } else {
                                    merge_json_settings(disk_str, &cur_y)
                                };
                                if let Some(merged_json) = merged_opt {
                                    if merged_json != cur_y && is_authorized_for_path(&share, &local_id, &rel, true) {
                                        local_disk_changed_crdt |= if is_json_rel_path(&rel) {
                                            apply_json_diff(&ydoc, &merged_json)
                                        } else {
                                            apply_text_diff(&ydoc, &merged_json)
                                        };
                                    }
                                }
                            }
                        } else if doc_is_empty_sv(&ydoc) && !disk_str.is_empty() {
                            local_disk_changed_crdt |= if is_json_rel_path(&rel) {
                                seed_json_doc_if_empty(&ydoc, &share.id, &rel, disk_str)
                            } else {
                                seed_doc_if_empty(&ydoc, &share.id, &rel, disk_str)
                            };
                        }
                    } else if doc_is_empty_sv(&ydoc) && !disk_str.is_empty() {
                        if remote_entries_count == 0 {
                            local_disk_changed_crdt |= if is_json_rel_path(&rel) {
                                seed_json_doc_if_empty(&ydoc, &share.id, &rel, disk_str)
                            } else {
                                seed_doc_if_empty(&ydoc, &share.id, &rel, disk_str)
                            };
                        }
                    } else if is_authorized_for_path(&share, &local_id, &rel, true) {
                        // Skip root/content disk diffs for live plugin Y.Map docs (e.g. Excalidraw's
                        // `excalidraw-elements`), which don't store data in `root` or `content`.
                        let is_plugin_map_doc = is_json_rel_path(&rel)
                            && !doc_is_empty_sv(&ydoc)
                            && ydoc.transact().get_map("root").is_none();
                        if !is_plugin_map_doc {
                            let disk_hash = blake3::hash(disk_str.as_bytes()).to_hex().to_string();
                            let prev_disk_hash = self
                                .inner
                                .doc_registry
                                .lock()
                                .await
                                .last_disk_hash(&doc_key);
                            // Only treat disk differences as new local edits if disk actually differs from our
                            // own last-written/last-synced text snapshot.
                            let disk_edited_locally = prev_disk_hash
                                .as_ref()
                                .map(|h| h != &disk_hash)
                                .unwrap_or(!has_new_remote_entry);
                            if disk_edited_locally {
                                local_disk_changed_crdt |= if is_json_rel_path(&rel) {
                                    apply_json_diff(&ydoc, disk_str)
                                } else if remote_changed {
                                    // Both sides changed since the last synced
                                    // snapshot: three-way merge instead of
                                    // diffing the CRDT state straight to disk
                                    // text (which would erase the remote edit
                                    // and break convergence).
                                    let base_text = self
                                        .inner
                                        .doc_registry
                                        .lock()
                                        .await
                                        .last_disk_text(&doc_key);
                                    match base_text {
                                        Some(base) => {
                                            let remote_text = doc_text(&ydoc);
                                            let merged =
                                                crate::collab::crdt::merge_text_three_way(
                                                    &base,
                                                    disk_str,
                                                    &remote_text,
                                                );
                                            apply_text_diff(&ydoc, &merged)
                                        }
                                        None => apply_text_diff(&ydoc, disk_str),
                                    }
                                } else {
                                    apply_text_diff(&ydoc, disk_str)
                                };
                            }
                        }
                    }
                }
            }

            let merged_text_opt = if is_json_rel_path(&rel) {
                json_doc_to_string(&ydoc)
            } else {
                Some(doc_text(&ydoc))
            };
            let should_write_disk = !is_open_locally
                && match (&merged_text_opt, &disk_str_opt) {
                    (None, _) => false,
                    // Allow creating brand-new remote empty text files (e.g. newly created .typ/.md).
                    (Some(_), None) => remote_entries_count > 0 && (!doc_is_empty_sv(&ydoc) || !is_json_rel_path(&rel)),
                    (Some(m), Some(d)) => {
                        !doc_is_empty_sv(&ydoc) && d != m && (remote_changed || !local_disk_changed_crdt)
                    }
                };

            if should_write_disk
                && !host.is_recently_written_locally(&abs, Duration::from_secs(3))
                && (abs.exists()
                    || (!is_locally_deleted(&local_sync_state, &share.id, &rel)
                        && (gc_tombstone_keys.contains(&(share.id.clone(), rel.clone()))
                            || !is_locally_deleted(&load_docs_sync_state(vault_path), &share.id, &rel))))
            {
                let Some(ref merged_text) = merged_text_opt else {
                    continue;
                };
                if let Some(parent) = abs.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                host.mark_recent_local_write(&abs);
                if fs::write(&abs, merged_text.as_bytes()).is_ok() {
                    bytes_transferred += merged_text.len() as u64;
                    let elapsed_ms = sync_started.elapsed().as_millis().max(1) as u64;
                    let bps = bytes_transferred.saturating_mul(1000) / elapsed_ms;
                    host.emit_event(
                        "collab-sync-status",
                        serde_json::json!({
                            "state": "syncing",
                            "bytesPerSec": bps,
                            "completedFiles": completed_count,
                            "totalFiles": total_text_count,
                            "message": format!("Syncing {rel}"),
                        }),
                    );
                    emitted_busy = true;
                    host.mark_recent_local_write(&abs);
                    self.inner
                        .doc_registry
                        .lock()
                        .await
                        .ack_disk_snapshot(&doc_key, &local_id, merged_text);
                    disk_changed = true;
                    if remote_changed && local_disk_changed_crdt {
                        merged_files.push(rel.clone());
                    } else {
                        updated_files.push(rel.clone());
                    }
                }
            } else if let (Some(merged_text), Some(disk_str)) =
                (&merged_text_opt, &disk_str_opt)
            {
                if disk_str == merged_text {
                    self.inner
                        .doc_registry
                        .lock()
                        .await
                        .ack_disk_snapshot(&doc_key, &local_id, disk_str);
                }
            }

            // Publish our updated Yrs state snapshot into iroh-docs only when this
            // device actually authored a local change (or no remote entry exists yet).
            // Never re-publish a peer's incoming update back as "1 up".
            let is_new_empty_local = disk_str_opt.as_deref() == Some("")
                && remote_entries_count == 0
                && !is_json_rel_path(&rel);
            if (!doc_is_empty_sv(&ydoc) || is_new_empty_local)
                && is_authorized_for_path(&share, &local_id, &rel, true)
            {
                let state_bytes = doc_full_state(&ydoc);
                let state_hash = blake3::hash(&state_bytes).to_hex().to_string();
                let pub_key = format!("{}|{}", share.id, rel);
                let was_remote_only = self
                    .inner
                    .doc_registry
                    .lock()
                    .await
                    .is_remote_only(&doc_key);
                let locally_modified = local_disk_changed_crdt
                    || is_dirty_crdt
                    || (remote_entries_count == 0 && !was_remote_only);
                if !locally_modified {
                    if local_sync_state.published_crdt_hashes.get(&pub_key) != Some(&state_hash) {
                        local_sync_state
                            .published_crdt_hashes
                            .insert(pub_key, state_hash);
                    }
                } else if local_sync_state.published_crdt_hashes.get(&pub_key) != Some(&state_hash) {
                    let doc_key = format!("{PREFIX_CRDT}{rel}");
                    let publish_result = {
                        let _pg = self.inner.publish_lock.lock().await;
                        tokio::time::timeout(
                            Duration::from_secs(10),
                            doc.set_bytes(my_author, doc_key.into_bytes(), state_bytes),
                        )
                        .await
                    };
                    match publish_result {
                        Ok(Ok(_)) => {
                            local_sync_state
                                .published_crdt_hashes
                                .insert(pub_key, state_hash);
                            pushed_files.push(rel.clone());
                        }
                        Ok(Err(e)) => {
                            eprintln!("[collab:reconcile] set_bytes failed for {rel}: {e}");
                        }
                        Err(_) => {
                            crate::collab::store::append_sync_log(
                                vault_path,
                                &format!("reconcile: set_bytes timed out for crdt/{rel}"),
                            );
                        }
                    }
                }
            }
        }

        // 6. Reconcile non-text / binary assets (`blob/*`).
        if share.share_media || share.scope == ShareScope::Vault {
            // Publish locally added or modified binary files.
            for rel in &local_files {
                if is_text_rel_path(rel) {
                    continue;
                }
                if is_locally_deleted(&local_sync_state, &share.id, rel) {
                    continue;
                }
                if !is_authorized_for_path(&share, &local_id, rel, true) {
                    continue;
                }
                let pub_key = format!("{}|{}", share.id, rel);
                // `.rdb` databases sync mutations via `dbops:`; only upload the initial
                // snapshot blob once so SQLite checkpoint/open header churn doesn't re-upload it.
                if rel.to_lowercase().ends_with(".rdb")
                    && local_sync_state.published_blob_hashes.contains_key(&pub_key)
                {
                    continue;
                }
                let abs = base.join(rel);
                let Ok(bytes) = fs::read(&abs) else {
                    continue;
                };
                let blake = blake3::hash(&bytes).to_hex().to_string();
                if local_sync_state.published_blob_hashes.get(&pub_key) == Some(&blake) {
                    continue;
                }
                let doc_key = format!("{PREFIX_BLOB}{rel}");
                match tokio::time::timeout(
                    Duration::from_secs(30),
                    async {
                        let progress = doc
                            .import_file(
                                &node.blob_store,
                                my_author,
                                doc_key.into_bytes().into(),
                                &abs,
                                ImportMode::Copy,
                            )
                            .await
                            .map_err(|e| e.to_string())?;
                        progress.await.map_err(|e| e.to_string())
                    },
                )
                .await
                {
                    Ok(Ok(_)) => {
                        local_sync_state
                            .published_blob_hashes
                            .insert(pub_key.clone(), blake.clone());
                        local_sync_state.applied_blob_hashes.insert(pub_key, blake);
                        pushed_files.push(rel.clone());
                    }
                    Ok(Err(e)) => {
                        crate::collab::store::append_sync_log(
                            vault_path,
                            &format!("reconcile: blob import failed for {rel}: {e}"),
                        );
                    }
                    Err(_) => {
                        crate::collab::store::append_sync_log(
                            vault_path,
                            &format!("reconcile: blob import timed out for {rel}"),
                        );
                    }
                }
            }

            // Pick latest authorized entry per binary path.
            let blob_entries = self.read_entries_with_prefix(&doc, PREFIX_BLOB).await;
            let mut latest_by_rel: HashMap<String, Entry> = HashMap::new();
            for entry in blob_entries {
                let Ok(key_str) = std::str::from_utf8(entry.key()) else {
                    continue;
                };
                let Some(raw_rel) = key_str.strip_prefix(PREFIX_BLOB) else {
                    continue;
                };
                let rel = clean_rel(raw_rel);
                if rel.is_empty() || is_text_rel_path(&rel) || is_excluded_nested(&rel, &excluded_nested) {
                    continue;
                }
                remaining_doc_rels.insert(rel.clone());
                let Some(sender_node) = author_to_node.get(&entry.author()) else {
                    continue;
                };
                if !is_authorized_for_path(&share, sender_node, &rel, true) {
                    continue;
                }
                if is_delete_pending(&collab_file_snapshot, &share.id, &rel) {
                    continue;
                }
                if is_locally_deleted(&local_sync_state, &share.id, &rel) {
                    continue;
                }
                match latest_by_rel.get(&rel) {
                    Some(prev) if prev.timestamp() > entry.timestamp() => {}
                    Some(prev) if prev.timestamp() == entry.timestamp() && prev.author() >= entry.author() => {}
                    _ => {
                        latest_by_rel.insert(rel, entry);
                    }
                }
            }

            for (rel, entry) in latest_by_rel {
                if rel.to_lowercase().ends_with(".rdb") && base.join(&rel).exists() {
                    continue;
                }
                let remote_hash = entry.content_hash().to_hex().to_string();
                let app_key = format!("{}|{}", share.id, rel);
                if local_sync_state.applied_blob_hashes.get(&app_key) == Some(&remote_hash) {
                    continue;
                }
                let bytes = match self
                    .read_entry_bytes_or_fetch_timeout(host, &entry, &member_peer_ids, 15_000)
                    .await
                {
                    Ok(b) => b,
                    Err(reason) => {
                        crate::collab::store::append_sync_log(
                            vault_path,
                            &format!("reconcile: skip blob/{rel} ({reason})"),
                        );
                        continue;
                    }
                };
                let abs = base.join(&rel);
                if !abs.exists()
                    && (is_locally_deleted(&local_sync_state, &share.id, &rel)
                        || is_locally_deleted(&load_docs_sync_state(vault_path), &share.id, &rel))
                {
                    continue;
                }
                if host.is_recently_written_locally(&abs, Duration::from_secs(3)) {
                    continue;
                }
                if !abs.exists() {
                    if let Some(parent) = abs.parent() {
                        let _ = fs::create_dir_all(parent);
                    }
                    host.mark_recent_local_write(&abs);
                    if fs::write(&abs, &bytes).is_ok() {
                        host.mark_recent_local_write(&abs);
                        local_sync_state.applied_blob_hashes.insert(app_key, remote_hash);
                        disk_changed = true;
                        updated_files.push(rel);
                    }
                    continue;
                }
                let Ok(local_bytes) = fs::read(&abs) else {
                    continue;
                };
                let local_hash = blake3::hash(&local_bytes).to_hex().to_string();
                if local_hash == remote_hash {
                    local_sync_state.applied_blob_hashes.insert(app_key, remote_hash);
                    continue;
                }
                let prev_applied = local_sync_state.applied_blob_hashes.get(&app_key);
                if prev_applied == Some(&local_hash) || prev_applied.is_none() && local_bytes.is_empty() {
                    host.mark_recent_local_write(&abs);
                    if fs::write(&abs, &bytes).is_ok() {
                        host.mark_recent_local_write(&abs);
                        local_sync_state.applied_blob_hashes.insert(app_key, remote_hash);
                        disk_changed = true;
                        updated_files.push(rel);
                    }
                } else {
                    let conflict_rel = conflict_duplicate_rel_path(&rel, &base);
                    let conflict_abs = base.join(&conflict_rel);
                    if let Some(parent) = conflict_abs.parent() {
                        let _ = fs::create_dir_all(parent);
                    }
                    if fs::write(&conflict_abs, &bytes).is_ok() {
                        local_sync_state.applied_blob_hashes.insert(app_key, remote_hash.clone());
                        disk_changed = true;
                        conflict_files.push(conflict_rel.clone());
                        host.emit_event(
                            "plugin-sync-conflict",
                            serde_json::json!({
                                "vaultPath": vault_path,
                                "shareId": share.id,
                                "relPath": rel,
                                "conflictRel": conflict_rel,
                                "localHash": local_hash,
                                "remoteHash": remote_hash,
                            }),
                        );
                    }
                }
            }
        }

        // 7. Reconcile directories (`dir/*`): publish local dirs (including empty ones) & create remote dirs.
        let dir_entries = self.read_entries_with_prefix(&doc, PREFIX_DIR).await;
        let mut published_own_dirs: HashSet<String> = HashSet::new();
        let mut remote_dir_rels: Vec<String> = Vec::new();
        for entry in dir_entries {
            let Ok(key_str) = std::str::from_utf8(entry.key()) else {
                continue;
            };
            let Some(raw_rel) = key_str.strip_prefix(PREFIX_DIR) else {
                continue;
            };
            let rel = clean_rel(raw_rel);
            if rel.is_empty() || is_excluded_nested(&rel, &excluded_nested) {
                continue;
            }
            if entry.author() == my_author {
                published_own_dirs.insert(rel.clone());
            }
            remote_dir_rels.push(rel.clone());
            remaining_doc_rels.insert(rel.clone());
            let Some(sender_node) = author_to_node.get(&entry.author()) else {
                crate::collab::store::append_sync_log(
                    vault_path,
                    &format!("reconcile: skip dir/{rel} (unverified author {})", entry.author()),
                );
                continue;
            };
            if !is_authorized_for_path(&share, sender_node, &rel, true) {
                crate::collab::store::append_sync_log(
                    vault_path,
                    &format!("reconcile: skip dir/{rel} (unauthorized sender {sender_node})"),
                );
                continue;
            }
            if is_delete_pending(&collab_file_snapshot, &share.id, &rel)
                || is_locally_deleted(&local_sync_state, &share.id, &rel)
            {
                crate::collab::store::append_sync_log(
                    vault_path,
                    &format!("reconcile: skip dir/{rel} (delete pending/tombstone)"),
                );
                continue;
            }
            let dir_abs = base.join(&rel);
            if !dir_abs.exists() {
                match fs::create_dir_all(&dir_abs) {
                    Ok(()) => {
                        disk_changed = true;
                        updated_files.push(rel);
                    }
                    Err(e) => {
                        crate::collab::store::append_sync_log(
                            vault_path,
                            &format!("reconcile: mkdir failed for dir/{rel}: {e}"),
                        );
                    }
                }
            }
        }
        let local_dirs = crate::collab::store::collect_share_dirs(vault_path, &share, &local_id)
            .unwrap_or_default();
        if in_sync_now || !remote_dir_rels.is_empty() || !local_dirs.is_empty() {
            let mut missing_local: Vec<&String> = local_dirs
                .iter()
                .filter(|d| !published_own_dirs.contains(*d))
                .collect();
            missing_local.sort();
            if in_sync_now || !missing_local.is_empty() {
                crate::collab::store::append_sync_log(
                    vault_path,
                    &format!(
                        "reconcile: dirs local={local_dirs:?} remote={remote_dir_rels:?} own_published={:?}",
                        published_own_dirs.iter().collect::<Vec<_>>()
                    ),
                );
            }
        }
        for rel in local_dirs {
            if published_own_dirs.contains(&rel)
                || is_locally_deleted(&local_sync_state, &share.id, &rel)
                || !is_authorized_for_path(&share, &local_id, &rel, true)
            {
                continue;
            }
            let key = format!("{PREFIX_DIR}{rel}");
            match tokio::time::timeout(
                Duration::from_secs(10),
                doc.set_bytes(my_author, key.into_bytes(), b"1".to_vec()),
            )
            .await
            {
                Ok(Ok(_)) => pushed_files.push(rel),
                Ok(Err(e)) => {
                    crate::collab::store::append_sync_log(
                        vault_path,
                        &format!("reconcile: set_bytes failed for dir/{rel}: {e}"),
                    );
                }
                Err(_) => {
                    crate::collab::store::append_sync_log(
                        vault_path,
                        &format!("reconcile: set_bytes timed out for dir/{rel}"),
                    );
                }
            }
        }

        // 8. Reconcile CRDT database ops (`dbops:<rel_path>/<batch_id>`) before GCing tombstones
        // so Acked `.rdb` tombstones stay alive until all `dbops:` entries are removed too.
        self.reconcile_db_ops_with_host(
            host,
            vault_path,
            &doc,
            &base,
            &share,
            &local_id,
            &author_to_node,
            &excluded_nested,
            &local_sync_state,
            &collab_file_snapshot,
            &mut remaining_doc_rels,
            &mut disk_changed,
            &mut updated_files,
        )
        .await;

        // Only GC Acked tombstones once zero CRDT/blob/dbops entries remain for that path in `doc`.
        for key in gc_acked_tombstones_when_clean(&mut local_sync_state, &share.id, &remaining_doc_rels) {
            gc_tombstone_keys.insert(key);
            collab_state_changed = true;
        }

        let disk_sync_state = load_docs_sync_state(vault_path);
        for t in disk_sync_state.local_delete_tombstones {
            if (t.share_id == share.id && base.join(&t.rel_path).exists())
                || gc_tombstone_keys.contains(&(t.share_id.clone(), t.rel_path.clone()))
            {
                continue;
            }
            if let Some(existing) = local_sync_state
                .local_delete_tombstones
                .iter_mut()
                .find(|x| x.share_id == t.share_id && x.rel_path == t.rel_path)
            {
                // Preserve concurrent acks/status updates written by `wire.rs`.
                for p in t.accepted_peers {
                    existing.pending_peers.retain(|pp| pp != &p);
                    if !existing.accepted_peers.contains(&p) {
                        existing.accepted_peers.push(p);
                    }
                }
                for p in t.rejected_peers {
                    existing.pending_peers.retain(|pp| pp != &p);
                    if !existing.rejected_peers.contains(&p) {
                        existing.rejected_peers.push(p);
                    }
                }
                if t.status == crate::collab::types::DeleteTombstoneStatus::Rejected {
                    existing.status = crate::collab::types::DeleteTombstoneStatus::Rejected;
                } else if t.status == crate::collab::types::DeleteTombstoneStatus::Acked
                    && existing.status == crate::collab::types::DeleteTombstoneStatus::Pending
                {
                    existing.status = crate::collab::types::DeleteTombstoneStatus::Acked;
                }
            } else {
                local_sync_state.local_delete_tombstones.push(t);
            }
        }
        for id in disk_sync_state.seen_delete_ids {
            if !local_sync_state.seen_delete_ids.contains(&id) {
                local_sync_state.seen_delete_ids.push(id);
            }
        }
        save_docs_sync_state(vault_path, &local_sync_state);

        // NOTE: do not start_sync merely because a delete tombstone is
        // still Pending — that self-sustains: start_sync -> peer sync
        // session -> subscription event -> reconcile -> start_sync...
        // (~1s spin with zero changes). Delete ops already start_sync
        // at publish time (`publish_delete_op`), and pushed files /
        // renames from this round are the only real triggers here.
        if !pushed_files.is_empty() || !applied_renames.is_empty() {
            let addrs = all_member_addrs(&share, &local_id);
            if !addrs.is_empty() {
                if tokio::time::timeout(Duration::from_secs(5), doc.start_sync(addrs))
                    .await
                    .is_err()
                {
                    crate::collab::store::append_sync_log(
                        vault_path,
                        &format!("reconcile: start_sync timed out for share={}", share.id),
                    );
                }
            }
        }

        if !applied_renames.is_empty() {
            let renames: Vec<_> = applied_renames
                .iter()
                .map(|(old_rel, new_rel)| {
                    serde_json::json!({ "oldRel": old_rel, "newRel": new_rel })
                })
                .collect();
            host.emit_event(
                "vault-fs-renamed",
                serde_json::json!({
                    "vaultPath": vault_path,
                    "renames": renames,
                }),
            );
        }
        if disk_changed {
            host.emit_event("vault-fs-changed", serde_json::json!({}));
        }
        if collab_state_changed {
            self.emit_state(host, vault_path).await;
        }

        let peers_contacted =
            match tokio::time::timeout(Duration::from_secs(5), doc.get_sync_peers()).await {
                Ok(Ok(Some(p))) => p.len(),
                Ok(_) => 0,
                Err(_) => {
                    crate::collab::store::append_sync_log(
                        vault_path,
                        &format!("reconcile: get_sync_peers timed out for share={}", share.id),
                    );
                    0
                }
            };

        if emitted_busy && !in_sync_now {
            let total_done = updated_files.len() + merged_files.len() + pushed_files.len();
            self.emit_sync_status(host, "idle", 0, total_done, total_done, String::new())
                .await;
        }

        crate::collab::store::append_sync_log(
            vault_path,
            &format!(
                "reconcile: done share={} up={pushed_files:?} down={updated_files:?} merged={merged_files:?} conflicts={conflict_files:?} elapsed={}ms",
                share.id,
                sync_started.elapsed().as_millis()
            ),
        );
        Ok(CollabSyncResult {
            updated_files,
            merged_files,
            pushed_files,
            conflict_files,
            peers_contacted,
            errors: Vec::new(),
        })
    }
}
