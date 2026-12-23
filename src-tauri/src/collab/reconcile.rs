use std::collections::{HashMap, HashSet};
use std::fs;
use std::str::FromStr;
use std::time::Duration;

use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use futures_lite::StreamExt as _;
use iroh::{EndpointAddr, EndpointId, PublicKey, SecretKey, Signature};
use iroh_blobs::api::blobs::ImportMode;
use iroh_blobs::Hash as BlobHash;
use iroh_docs::api::protocol::{AddrInfoOptions, ShareMode};
use iroh_docs::api::Doc as IrohDoc;
use iroh_docs::engine::LiveEvent;
use iroh_docs::store::{DownloadPolicy, Query};
use iroh_docs::{AuthorId, DocTicket, Entry, NamespaceId};
use tauri::AppHandle;
use yrs::{ReadTxn as _, Transact as _};
use super::host::{CollabHost, TauriCollabHost};

use super::json_crdt::{
    apply_json_diff, is_json_rel_path, json_doc_to_string, seed_json_doc_if_empty,
};
use super::crdt::{
    apply_text_diff, apply_updates, doc_full_state, doc_is_empty_sv, doc_text, new_device_doc,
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
    CollabFileState, CollabSyncResult, DocDeleteAck, DocDeleteOp, DocMembersManifest, DocRenameOp,
    DocsSyncLocalState, IncomingDeleteNotice, LocalDeleteTombstone, ShareEntry,
    SharePeerPermission, ShareScope, SignedAuthorClaim, TrustedDevice,
};
use super::is_share_pending_mount;
use super::CollabEngine;


use super::docs_sync::{
    all_member_addrs, apply_delete_ack_to_tombstones, gc_tombstones_for_removed_peers,
    is_delete_pending, is_locally_deleted, path_matches_delete, add_local_delete_tombstone,
    verify_author_claim, DeleteAckOutcome, KEY_MEMBERS, PREFIX_AUTHOR, PREFIX_BLOB, PREFIX_CRDT,
    PREFIX_DELETE, PREFIX_DELETE_ACK, PREFIX_RENAME,
};

impl CollabEngine {
    /// Full topological reconciliation of a share against its `iroh-docs` replica + local disk.
    pub(crate) async fn reconcile_share_doc(
        &self,
        app: &AppHandle,
        vault_path: &str,
        share_id: &str,
    ) -> Result<CollabSyncResult, String> {
        self.reconcile_share_doc_with_host(&TauriCollabHost(app.clone()), vault_path, share_id)
            .await
    }

    pub(crate) async fn reconcile_share_doc_with_host(
        &self,
        host: &dyn CollabHost,
        vault_path: &str,
        share_id: &str,
    ) -> Result<CollabSyncResult, String> {
        let lock = self.share_sync_lock(vault_path, share_id).await;
        let _guard = lock.lock().await;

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

        // 1. Resolve verified AuthorId -> EndpointId claims from all peers in this replica.
        let mut author_to_node: HashMap<AuthorId, String> = HashMap::new();
        author_to_node.insert(my_author, local_id.clone());
        if let Ok(owner_auth) = AuthorId::from_str(&share.owner_author_id) {
            author_to_node.insert(owner_auth, share.owner_node_id.clone());
        }
        let author_entries = self.read_entries_with_prefix(&doc, PREFIX_AUTHOR).await;
        for entry in author_entries {
            if let Some(bytes) = self.read_entry_bytes_with_host(host, &entry).await {
                if let Ok(claim) = serde_json::from_slice::<SignedAuthorClaim>(&bytes) {
                    if claim.author_id == entry.author().to_string()
                        && verify_author_claim(&share.id, &claim)
                    {
                        author_to_node.insert(entry.author(), claim.node_id.clone());
                        if !claim.name.is_empty() && claim.node_id != local_id {
                            let mut collab_file = load_collab_file(vault_path).unwrap_or_default();
                            if !collab_file
                                .trusted_devices
                                .iter()
                                .any(|d| d.node_id == claim.node_id)
                                && !collab_file
                                    .removed_trusted_devices
                                    .iter()
                                    .any(|id| id == &claim.node_id)
                            {
                                collab_file.trusted_devices.push(TrustedDevice {
                                    node_id: claim.node_id.clone(),
                                    name: claim.name.clone(),
                                    avatar_id: claim.avatar_id.clone(),
                                    trusted_at: now_unix_secs(),
                                });
                                let _ = save_collab_file(vault_path, &collab_file);
                                collab_state_changed = true;
                            }
                        }
                    }
                }
            }
        }

        // 2. Sync membership from Owner's __meta__/members.json (propagates A -> B -> C automatically!).
        if share.owner_node_id != local_id {
            if let Ok(owner_auth) = AuthorId::from_str(&share.owner_author_id) {
                if let Ok(Some(member_entry)) = doc.get_exact(owner_auth, KEY_MEMBERS, false).await {
                    if let Some(bytes) = self.read_entry_bytes_with_host(host, &member_entry).await {
                        if let Ok(manifest) = serde_json::from_slice::<DocMembersManifest>(&bytes) {
                            if manifest.owner_node_id == share.owner_node_id {
                                let mut collab_file = load_collab_file(vault_path)?;
                                let am_member = manifest.peers.iter().any(|p| p.node_id == local_id);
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

                                let old_peers_json =
                                    serde_json::to_string(&share.peers).unwrap_or_default();
                                let new_peers_json =
                                    serde_json::to_string(&manifest.peers).unwrap_or_default();
                                if old_peers_json != new_peers_json
                                    || share.share_media != manifest.share_media
                                    || (!manifest.owner_name.is_empty()
                                        && share.owner_name != manifest.owner_name)
                                {
                                    if let Some(s) =
                                        collab_file.shares.iter_mut().find(|s| s.id == share.id)
                                    {
                                        // Older manifests omit the owner; keep
                                        // them listed as owner on the receiver.
                                        let mut peers = manifest.peers.clone();
                                        if !share.owner_node_id.is_empty()
                                            && !peers
                                                .iter()
                                                .any(|p| p.node_id == share.owner_node_id)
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
                                        s.peers = peers;
                                        s.share_media = manifest.share_media;
                                        if !manifest.owner_name.is_empty() {
                                            s.owner_name = manifest.owner_name.clone();
                                        }
                                        share = s.clone();
                                    }
                                    let _ = save_collab_file(vault_path, &collab_file);
                                    collab_state_changed = true;
                                    if let Some(app) = host.tauri_app() {
                                        let _ = self.ensure_topic_sender(app, &share).await;
                                    }
                                    let addrs = all_member_addrs(&share, &local_id);
                                    if !addrs.is_empty() {
                                        let _ = doc.start_sync(addrs).await;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        let base = share_base_dir(vault_path, &share, &local_id)?;
        let _ = fs::create_dir_all(&base);
        let excluded_nested = excluded_nested_prefixes(vault_path, &share, &local_id);

        let mut local_sync_state = load_docs_sync_state(vault_path);
        let mut gc_tombstone_keys: HashSet<(String, String)> = HashSet::new();
        // A tombstoned path that exists on disk again was recreated locally; drop the tombstone.
        local_sync_state.local_delete_tombstones.retain(|t| {
            let keep = t.share_id != share.id || !base.join(&t.rel_path).exists();
            if !keep {
                gc_tombstone_keys.insert((t.share_id.clone(), t.rel_path.clone()));
            }
            keep
        });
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
                    // The old path is gone now; tombstone it so stale CRDT/blob
                    // entries from any device do not restore the old file.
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
                }
            }
        }

        // 4. Apply topologically synced Delete notices (`del/*`) from authorized editors.
        let delete_entries = self.read_entries_with_prefix(&doc, PREFIX_DELETE).await;
        for entry in delete_entries {
            let Some(sender_node) = author_to_node.get(&entry.author()) else {
                continue;
            };
            if sender_node == &local_id {
                continue;
            }
            let Some(bytes) = self.read_entry_bytes_with_host(host, &entry).await else {
                continue;
            };
            let Ok(op) = serde_json::from_slice::<DocDeleteOp>(&bytes) else {
                continue;
            };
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
                }
            } else {
                // File is already gone here: remember the deletion locally so stale
                // CRDT/blob entries from other authors cannot bring it back.
                if !is_locally_deleted(&local_sync_state, &share.id, &op.rel_path) {
                    add_local_delete_tombstone(
                        &mut local_sync_state,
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
                    gc_tombstone_keys.insert((ack.share_id.clone(), ack.rel_path.clone()));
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
            if share.scope == ShareScope::File && rel != clean_rel(&share.target_path) {
                continue;
            }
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
        for rel in all_text_rels {
            completed_count += 1;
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

            if let Some(entries) = crdt_by_rel.get(&rel) {
                remote_entries_count = entries.len();
                for (author, _node_id, entry) in entries {
                    let hash_hex = entry.content_hash().to_hex().to_string();
                    let cache_key = format!("{}|{}|{}", share.id, author, rel);
                    if !force_reload_crdt
                        && local_sync_state.applied_crdt_hashes.get(&cache_key) == Some(&hash_hex)
                    {
                        continue;
                    }
                    if let Some(bytes) = self.read_entry_bytes_with_host(host, entry).await {
                        updates_to_apply.push(bytes);
                        newly_applied_keys.push((cache_key, hash_hex));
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
                        let cur_y = doc_text(&ydoc);
                        if !cur_y.is_empty() && cur_y != *disk_str {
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
                                .unwrap_or(!remote_changed);
                            if disk_edited_locally {
                                local_disk_changed_crdt |= if is_json_rel_path(&rel) {
                                    apply_json_diff(&ydoc, disk_str)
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
                && !doc_is_empty_sv(&ydoc)
                && match (&merged_text_opt, &disk_str_opt) {
                    (None, _) => false,
                    (Some(_), None) => remote_entries_count > 0,
                    (Some(m), Some(d)) => d != m && (remote_changed || !local_disk_changed_crdt),
                };

            if should_write_disk
                && !host.is_recently_written_locally(&abs, Duration::from_secs(3))
                && (abs.exists()
                    || !is_locally_deleted(&local_sync_state, &share.id, &rel))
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
                    host.mark_recent_local_write(&abs);
                    let disk_hash = blake3::hash(merged_text.as_bytes()).to_hex().to_string();
                    self.inner
                        .doc_registry
                        .lock()
                        .await
                        .ack_disk_hash(&doc_key, &local_id, disk_hash);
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
                    let disk_hash = blake3::hash(disk_str.as_bytes()).to_hex().to_string();
                    self.inner
                        .doc_registry
                        .lock()
                        .await
                        .ack_disk_hash(&doc_key, &local_id, disk_hash);
                }
            }

            // Publish our updated Yrs state snapshot into iroh-docs only when this
            // device actually authored a local change (or no remote entry exists yet).
            // Never re-publish a peer's incoming update back as "1 up".
            if !doc_is_empty_sv(&ydoc) && is_authorized_for_path(&share, &local_id, &rel, true) {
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
                    match doc
                        .set_bytes(my_author, doc_key.into_bytes(), state_bytes)
                        .await
                    {
                        Ok(_) => {
                            local_sync_state
                                .published_crdt_hashes
                                .insert(pub_key, state_hash);
                            pushed_files.push(rel.clone());
                        }
                        Err(e) => {
                            eprintln!("[collab:reconcile] set_bytes failed for {rel}: {e}");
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
                let abs = base.join(rel);
                let Ok(bytes) = fs::read(&abs) else {
                    continue;
                };
                let blake = blake3::hash(&bytes).to_hex().to_string();
                let pub_key = format!("{}|{}", share.id, rel);
                if local_sync_state.published_blob_hashes.get(&pub_key) == Some(&blake) {
                    continue;
                }
                let doc_key = format!("{PREFIX_BLOB}{rel}");
                if let Ok(progress) = doc
                    .import_file(
                        &node.blob_store,
                        my_author,
                        doc_key.into_bytes().into(),
                        &abs,
                        ImportMode::Copy,
                    )
                    .await
                {
                    if progress.await.is_ok() {
                        local_sync_state
                            .published_blob_hashes
                            .insert(pub_key.clone(), blake.clone());
                        local_sync_state.applied_blob_hashes.insert(pub_key, blake);
                        pushed_files.push(rel.clone());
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
                let Some(bytes) = self.read_entry_bytes_with_host(host, &entry).await else {
                    continue;
                };
                let abs = base.join(&rel);
                if !abs.exists()
                    && is_locally_deleted(&local_sync_state, &share.id, &rel)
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

        let disk_sync_state = load_docs_sync_state(vault_path);
        for t in disk_sync_state.local_delete_tombstones {
            if !base.join(&t.rel_path).exists()
                && !gc_tombstone_keys.contains(&(t.share_id.clone(), t.rel_path.clone()))
                && !local_sync_state
                    .local_delete_tombstones
                    .iter()
                    .any(|x| x.share_id == t.share_id && x.rel_path == t.rel_path)
            {
                local_sync_state.local_delete_tombstones.push(t);
            }
        }
        for id in disk_sync_state.seen_delete_ids {
            if !local_sync_state.seen_delete_ids.contains(&id) {
                local_sync_state.seen_delete_ids.push(id);
            }
        }
        save_docs_sync_state(vault_path, &local_sync_state);

        // 7. Reconcile CRDT database ops (`dbops:<rel_path>/<batch_id>`).
        self.reconcile_db_ops_with_host(
            host,
            &doc,
            &base,
            &share,
            &local_id,
            &author_to_node,
            &excluded_nested,
            &mut disk_changed,
            &mut updated_files,
        )
        .await;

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
            if let Some(app) = host.tauri_app() {
                self.emit_state(app, vault_path).await;
            }
        }

        let peers_contacted = doc
            .get_sync_peers()
            .await
            .ok()
            .flatten()
            .map(|p| p.len())
            .unwrap_or(0);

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
