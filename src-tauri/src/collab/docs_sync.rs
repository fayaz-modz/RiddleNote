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
use tauri::{AppHandle, Emitter};

use super::crdt::{
    apply_text_diff, apply_updates, doc_full_state, doc_is_empty_sv, doc_text, new_device_doc,
    seed_doc_if_empty,
};
use super::paths::{clean_rel, share_base_dir, share_rel_to_vault_rel};
use super::types::{
    collect_share_files, conflict_duplicate_rel_path,
    is_authorized_for_path, is_text_rel_path, load_collab_file, load_docs_sync_state,
    load_local_sync_profile, merge_json_settings, now_unix_secs, save_collab_file,
    save_docs_sync_state, share_peer_set,
    CollabFileState, CollabSyncResult, DocDeleteOp, DocMembersManifest, DocRenameOp,
    DocsSyncLocalState, IncomingDeleteNotice, LocalDeleteTombstone, ShareEntry,
    SharePeerPermission, ShareScope, SignedAuthorClaim, TrustedDevice,
};
use super::is_share_pending_mount;
use super::CollabEngine;

const KEY_MEMBERS: &[u8] = b"__meta__/members.json";
const PREFIX_AUTHOR: &str = "__meta__/author/";
pub(crate) const PREFIX_CRDT: &str = "crdt/";
const PREFIX_BLOB: &str = "blob/";
const PREFIX_DELETE: &str = "del/";
const PREFIX_RENAME: &str = "ren/";

fn author_claim_message(share_id: &str, node_id: &str, author_id: &str) -> String {
    format!("riddlenote-author-v1:{share_id}:{node_id}:{author_id}")
}

pub(crate) fn sign_author_claim(
    secret_key: &SecretKey,
    share_id: &str,
    node_id: &str,
    author_id: &str,
    name: &str,
    avatar_id: &str,
) -> SignedAuthorClaim {
    let msg = author_claim_message(share_id, node_id, author_id);
    let sig = secret_key.sign(msg.as_bytes());
    SignedAuthorClaim {
        node_id: node_id.to_string(),
        author_id: author_id.to_string(),
        name: name.to_string(),
        avatar_id: avatar_id.to_string(),
        sig_b64: BASE64.encode(sig.to_bytes()),
    }
}

pub(crate) fn verify_author_claim(share_id: &str, claim: &SignedAuthorClaim) -> bool {
    let Ok(pk) = PublicKey::from_str(&claim.node_id) else {
        return false;
    };
    let Ok(sig_bytes) = BASE64.decode(&claim.sig_b64) else {
        return false;
    };
    let Ok(sig_arr): Result<[u8; 64], _> = sig_bytes.try_into() else {
        return false;
    };
    let sig = Signature::from_bytes(&sig_arr);
    let msg = author_claim_message(share_id, &claim.node_id, &claim.author_id);
    pk.verify(msg.as_bytes(), &sig).is_ok()
}

fn path_matches_delete(rel_path: &str, del_path: &str, is_dir: bool) -> bool {
    rel_path == del_path || (is_dir && rel_path.starts_with(&format!("{del_path}/")))
}

fn is_delete_pending(state: &CollabFileState, share_id: &str, rel_path: &str) -> bool {
    state.incoming_deletes.iter().any(|d| {
        d.share_id == share_id
            && d.status == "pending"
            && path_matches_delete(rel_path, &d.rel_path, d.is_dir)
    })
}

fn is_locally_deleted(sync_state: &DocsSyncLocalState, share_id: &str, rel_path: &str) -> bool {
    sync_state.local_delete_tombstones.iter().any(|t| {
        t.share_id == share_id && path_matches_delete(rel_path, &t.rel_path, t.is_dir)
    })
}

fn rel_matches_key(key: &str, share_id: &str, rel_path: &str, is_dir: bool) -> bool {
    // Keys here are "{share}|{rel}".
    let Some((sid, rel)) = key.split_once('|') else {
        return false;
    };
    sid == share_id && path_matches_delete(rel, rel_path, is_dir)
}

pub(crate) fn add_local_delete_tombstone(
    sync_state: &mut DocsSyncLocalState,
    share_id: &str,
    rel_path: &str,
    is_dir: bool,
    created_at: u64,
) {
    sync_state
        .local_delete_tombstones
        .retain(|t| !(t.share_id == share_id && t.rel_path == rel_path));
    sync_state.local_delete_tombstones.push(LocalDeleteTombstone {
        share_id: share_id.to_string(),
        rel_path: rel_path.to_string(),
        is_dir,
        created_at,
    });
    // Force a fresh publish if this path is recreated later.
    let keys_to_drop: Vec<String> = sync_state
        .published_crdt_hashes
        .keys()
        .chain(sync_state.published_blob_hashes.keys())
        .filter(|k| rel_matches_key(k, share_id, rel_path, is_dir))
        .cloned()
        .collect();
    for k in keys_to_drop {
        sync_state.published_crdt_hashes.remove(&k);
        sync_state.published_blob_hashes.remove(&k);
    }
}

fn all_member_addrs(share: &ShareEntry, local_node_id: &str) -> Vec<EndpointAddr> {
    let mut addrs = Vec::new();
    for id_str in share_peer_set(share, local_node_id) {
        if let Ok(ep) = id_str.parse::<EndpointId>() {
            addrs.push(EndpointAddr::new(ep));
        }
    }
    addrs
}

impl CollabEngine {
    pub(crate) async fn ensure_share_doc(
        &self,
        app: &AppHandle,
        vault_path: &str,
        share_id: &str,
    ) -> Result<(IrohDoc, ShareEntry), String> {
        let node = self.ensure_node(app).await?;
        let local_id = node.node_id_str.clone();
        let my_author = node.my_author;

        let mut state = load_collab_file(vault_path)?;
        let Some(idx) = state.shares.iter().position(|s| s.id == share_id) else {
            return Err("Share not found".to_string());
        };
        let mut share = state.shares[idx].clone();
        let mut state_dirty = false;

        let doc: IrohDoc = if !share.namespace_id.is_empty() {
            let ns = NamespaceId::from_str(&share.namespace_id)
                .map_err(|e| format!("Invalid namespace id: {e}"))?;
            match node.docs.open(ns).await {
                Ok(Some(existing)) => existing,
                _ if !share.doc_ticket.is_empty() => {
                    let ticket = DocTicket::from_str(&share.doc_ticket)
                        .map_err(|e| format!("Invalid doc ticket: {e}"))?;
                    node.docs
                        .import_namespace(ticket.capability)
                        .await
                        .map_err(|e| format!("Failed to import namespace: {e}"))?
                }
                Ok(None) | Err(_) => {
                    if share.owner_node_id == local_id || share.owner_node_id.is_empty() {
                        let created = node
                            .docs
                            .create()
                            .await
                            .map_err(|e| format!("Failed to create doc: {e}"))?;
                        share.namespace_id = created.id().to_string();
                        share.owner_author_id = my_author.to_string();
                        state_dirty = true;
                        created
                    } else {
                        return Err("Waiting for share doc ticket from owner".to_string());
                    }
                }
            }
        } else if share.owner_node_id == local_id || share.owner_node_id.is_empty() {
            let created = node
                .docs
                .create()
                .await
                .map_err(|e| format!("Failed to create iroh-docs replica: {e}"))?;
            share.namespace_id = created.id().to_string();
            share.owner_author_id = my_author.to_string();
            state_dirty = true;
            created
        } else if !share.doc_ticket.is_empty() {
            let ticket = DocTicket::from_str(&share.doc_ticket)
                .map_err(|e| format!("Invalid doc ticket: {e}"))?;
            let imported = node
                .docs
                .import_namespace(ticket.capability)
                .await
                .map_err(|e| format!("Failed to import iroh-docs replica: {e}"))?;
            share.namespace_id = imported.id().to_string();
            state_dirty = true;
            imported
        } else {
            return Err("Share is awaiting iroh-docs ticket from owner".to_string());
        };

        if share.owner_node_id == local_id {
            if share.owner_author_id.is_empty() {
                share.owner_author_id = my_author.to_string();
                state_dirty = true;
            }
            if share.doc_ticket.is_empty() {
                if let Ok(ticket) = doc
                    .share(ShareMode::Write, AddrInfoOptions::RelayAndAddresses)
                    .await
                {
                    share.doc_ticket = ticket.to_string();
                    state_dirty = true;
                }
            }
        }

        if state_dirty {
            state.shares[idx] = share.clone();
            let _ = save_collab_file(vault_path, &state);
        }

        let _ = doc
            .set_download_policy(DownloadPolicy::EverythingExcept(Vec::new()))
            .await;

        {
            let mut open_docs = self.inner.iroh_docs.lock().await;
            open_docs.insert((vault_path.to_string(), share.id.clone()), doc.clone());
        }

        // Publish signed author claim so multi-hop peers can verify our AuthorId -> EndpointId.
        let (dev_name, avatar_id) = load_local_sync_profile(app);
        let claim = sign_author_claim(
            &node.secret_key,
            &share.id,
            &local_id,
            &my_author.to_string(),
            &dev_name,
            &avatar_id,
        );
        if let Ok(bytes) = serde_json::to_vec(&claim) {
            let key = format!("{PREFIX_AUTHOR}{local_id}");
            let needs_publish = doc
                .get_exact(my_author, key.as_bytes(), false)
                .await
                .ok()
                .flatten()
                .is_none();
            if needs_publish {
                let _ = doc.set_bytes(my_author, key.into_bytes(), bytes).await;
            }
        }

        if share.owner_node_id == local_id {
            let _ = self.publish_members_manifest(&doc, my_author, &share).await;
        }

        let first_subscribe = {
            let mut subs = self.inner.subscribed_docs.lock().await;
            subs.insert((vault_path.to_string(), share.id.clone()))
        };
        if first_subscribe {
            self.spawn_doc_subscription(app, vault_path, &share.id, &doc);
        }

        if first_subscribe {
            let mut peer_addrs = all_member_addrs(&share, &local_id);
            if !share.doc_ticket.is_empty() {
                if let Ok(ticket) = DocTicket::from_str(&share.doc_ticket) {
                    for addr in ticket.nodes {
                        if addr.id.to_string() != local_id
                            && !peer_addrs.iter().any(|a| a.id == addr.id)
                        {
                            peer_addrs.push(addr);
                        }
                    }
                }
            }
            if !peer_addrs.is_empty() {
                let _ = doc.start_sync(peer_addrs).await;
            }
        }

        Ok((doc, share))
    }

    pub(crate) async fn publish_members_manifest(
        &self,
        doc: &IrohDoc,
        owner_author: AuthorId,
        share: &ShareEntry,
    ) -> Result<(), String> {
        // Include the owner in the published peer list: receivers replace
        // their peer list with the manifest, and the owner must stay listed.
        let mut peers = share.peers.clone();
        if !share.owner_node_id.is_empty()
            && !peers.iter().any(|p| p.node_id == share.owner_node_id)
        {
            peers.push(SharePeerPermission {
                node_id: share.owner_node_id.clone(),
                name: if share.owner_name.is_empty() {
                    "Owner".to_string()
                } else {
                    share.owner_name.clone()
                },
                role: "editor".to_string(),
                allowed_paths: Vec::new(),
            });
        }
        let manifest = DocMembersManifest {
            owner_node_id: share.owner_node_id.clone(),
            owner_author_id: owner_author.to_string(),
            owner_name: share.owner_name.clone(),
            share_media: share.share_media,
            peers,
            updated_at: now_unix_secs(),
        };
        let bytes = serde_json::to_vec(&manifest).map_err(|e| e.to_string())?;
        doc.set_bytes(owner_author, KEY_MEMBERS.to_vec(), bytes)
            .await
            .map_err(|e| format!("Failed to publish share members manifest: {e}"))?;
        Ok(())
    }

    fn spawn_doc_subscription(
        &self,
        app: &AppHandle,
        vault_path: &str,
        share_id: &str,
        doc: &IrohDoc,
    ) {
        let engine = self.clone();
        let app_clone = app.clone();
        let vp = vault_path.to_string();
        let sid = share_id.to_string();
        let doc = doc.clone();

        tokio::spawn(async move {
            let Ok(mut stream) = doc.subscribe().await else {
                engine
                    .inner
                    .subscribed_docs
                    .lock()
                    .await
                    .remove(&(vp.clone(), sid.clone()));
                return;
            };
            let mut pending = false;
            let mut debounce = tokio::time::interval(Duration::from_millis(250));
            debounce.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    ev = stream.next() => {
                        match ev {
                            Some(Ok(LiveEvent::InsertRemote { from, content_status, .. })) => {
                                engine.mark_peer_online(&app_clone, Some(&vp), &from.to_string(), None).await;
                                if matches!(content_status, iroh_docs::ContentStatus::Complete) {
                                    pending = true;
                                }
                            }
                            Some(Ok(LiveEvent::ContentReady { .. })) => {
                                pending = true;
                            }
                            Some(Ok(LiveEvent::SyncFinished(ev))) => {
                                engine.mark_peer_online(&app_clone, Some(&vp), &ev.peer.to_string(), None).await;
                                pending = true;
                            }
                            Some(Ok(LiveEvent::NeighborUp(peer))) => {
                                engine.mark_peer_online(&app_clone, Some(&vp), &peer.to_string(), None).await;
                            }
                            Some(Ok(LiveEvent::PendingContentReady)) => {
                                if pending {
                                    pending = false;
                                    let _ = engine.reconcile_share_doc(&app_clone, &vp, &sid).await;
                                }
                            }
                            Some(Ok(_)) => {}
                            Some(Err(_)) | None => {
                                engine.inner.subscribed_docs.lock().await.remove(&(vp.clone(), sid.clone()));
                                break;
                            }
                        }
                    }
                    _ = debounce.tick() => {
                        if pending {
                            pending = false;
                            let _ = engine.reconcile_share_doc(&app_clone, &vp, &sid).await;
                        }
                    }
                }
            }
        });
    }

    pub(crate) async fn read_entry_bytes(&self, app: &AppHandle, entry: &Entry) -> Option<Vec<u8>> {
        let node = self.ensure_node(app).await.ok()?;
        let hash: BlobHash = entry.content_hash();
        let has = node.blob_store.blobs().has(hash).await.unwrap_or(false);
        if !has {
            return None;
        }
        node.blob_store
            .blobs()
            .get_bytes(hash)
            .await
            .ok()
            .map(|b| b.to_vec())
    }

    pub(crate) async fn read_entries_with_prefix(&self, doc: &IrohDoc, prefix: &str) -> Vec<Entry> {
        let mut out = Vec::new();
        let Ok(stream) = doc.get_many(Query::key_prefix(prefix)).await else {
            return out;
        };
        let mut stream = std::pin::pin!(stream);
        while let Some(item) = stream.next().await {
            if let Ok(entry) = item {
                out.push(entry);
            }
        }
        out
    }

    pub(crate) async fn authorized_crdt_updates_for_path(
        &self,
        app: &AppHandle,
        doc: &IrohDoc,
        share: &ShareEntry,
        my_author: AuthorId,
        local_id: &str,
        clean_p: &str,
    ) -> Vec<Vec<u8>> {
        let mut author_to_node: HashMap<AuthorId, String> = HashMap::new();
        author_to_node.insert(my_author, local_id.to_string());
        if let Ok(owner_auth) = AuthorId::from_str(&share.owner_author_id) {
            author_to_node.insert(owner_auth, share.owner_node_id.clone());
        }
        for entry in self.read_entries_with_prefix(doc, PREFIX_AUTHOR).await {
            if let Some(bytes) = self.read_entry_bytes(app, &entry).await {
                if let Ok(claim) = serde_json::from_slice::<SignedAuthorClaim>(&bytes) {
                    if claim.author_id == entry.author().to_string()
                        && verify_author_claim(&share.id, &claim)
                    {
                        author_to_node.insert(entry.author(), claim.node_id);
                    }
                }
            }
        }

        let key = format!("{PREFIX_CRDT}{clean_p}");
        let Ok(stream) = doc.get_many(Query::key_exact(key.into_bytes())).await else {
            return Vec::new();
        };
        let mut updates = Vec::new();
        let mut stream = std::pin::pin!(stream);
        while let Some(Ok(entry)) = stream.next().await {
            let Some(sender_node) = author_to_node.get(&entry.author()) else {
                continue;
            };
            if !is_authorized_for_path(share, sender_node, clean_p, true) {
                continue;
            }
            if let Some(bytes) = self.read_entry_bytes(app, &entry).await {
                if !bytes.is_empty() {
                    updates.push(bytes);
                }
            }
        }
        updates
    }

    pub(crate) async fn get_or_open_yrs_doc(
        &self,
        vault_path: &str,
        share_id: &str,
        share_rel_path: &str,
        local_node_id: &str,
    ) -> yrs::Doc {
        let mut docs = self.inner.yrs_docs.lock().await;
        let key = (
            vault_path.to_string(),
            share_id.to_string(),
            share_rel_path.to_string(),
        );
        docs.entry(key)
            .or_insert_with(|| new_device_doc(local_node_id, share_id, share_rel_path))
            .clone()
    }

    /// Flush all open `yrs::Doc` states that have un-published edits into `iroh-docs`.
    pub(crate) async fn flush_dirty_crdt_docs(&self, app: &AppHandle) {
        let dirty: Vec<(String, String, String)> = {
            let mut set = self.inner.dirty_crdt_docs.lock().await;
            set.drain().collect()
        };
        for (vault_path, share_id, rel_path) in dirty {
            let Ok((doc, share)) = self.ensure_share_doc(app, &vault_path, &share_id).await else {
                continue;
            };
            let Ok(node) = self.ensure_node(app).await else {
                continue;
            };
            let local_id = node.node_id_str.clone();
            if !is_authorized_for_path(&share, &local_id, &rel_path, true) {
                continue;
            }
            let ydoc = self
                .get_or_open_yrs_doc(&vault_path, &share_id, &rel_path, &local_id)
                .await;
            {
                let sync_state = load_docs_sync_state(&vault_path);
                if is_locally_deleted(&sync_state, &share_id, &rel_path) {
                    continue;
                }
            }
            let state_bytes = doc_full_state(&ydoc);
            if state_bytes.is_empty() || doc_is_empty_sv(&ydoc) {
                continue;
            }
            let hash_hex = blake3::hash(&state_bytes).to_hex().to_string();
            let key_str = format!("{share_id}|{rel_path}");
            let mut local_state = load_docs_sync_state(&vault_path);
            if local_state.published_crdt_hashes.get(&key_str) == Some(&hash_hex) {
                continue;
            }
            let doc_key = format!("{PREFIX_CRDT}{rel_path}");
            if doc
                .set_bytes(node.my_author, doc_key.into_bytes(), state_bytes)
                .await
                .is_ok()
            {
                local_state.published_crdt_hashes.insert(key_str, hash_hex);
                save_docs_sync_state(&vault_path, &local_state);
            }
        }
    }

    /// Full topological reconciliation of a share against its `iroh-docs` replica + local disk.
    pub(crate) async fn reconcile_share_doc(
        &self,
        app: &AppHandle,
        vault_path: &str,
        share_id: &str,
    ) -> Result<CollabSyncResult, String> {
        let lock = self.share_sync_lock(vault_path, share_id).await;
        let _guard = lock.lock().await;

        let node = self.ensure_node(app).await?;
        let local_id = node.node_id_str.clone();
        let my_author = node.my_author;

        let (doc, mut share) = self.ensure_share_doc(app, vault_path, share_id).await?;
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

        // 1. Resolve verified AuthorId -> EndpointId claims from all peers in this replica.
        let mut author_to_node: HashMap<AuthorId, String> = HashMap::new();
        author_to_node.insert(my_author, local_id.clone());
        if let Ok(owner_auth) = AuthorId::from_str(&share.owner_author_id) {
            author_to_node.insert(owner_auth, share.owner_node_id.clone());
        }
        let author_entries = self.read_entries_with_prefix(&doc, PREFIX_AUTHOR).await;
        for entry in author_entries {
            if let Some(bytes) = self.read_entry_bytes(app, &entry).await {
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
                    if let Some(bytes) = self.read_entry_bytes(app, &member_entry).await {
                        if let Ok(manifest) = serde_json::from_slice::<DocMembersManifest>(&bytes) {
                            if manifest.owner_node_id == share.owner_node_id {
                                let mut collab_file = load_collab_file(vault_path)?;
                                let am_member = manifest.peers.iter().any(|p| p.node_id == local_id);
                                if !am_member {
                                    collab_file.shares.retain(|s| s.id != share.id);
                                    let _ = save_collab_file(vault_path, &collab_file);
                                    let _ = doc.leave().await;
                                    let _ = app.emit(
                                        "collab-share-revoked",
                                        serde_json::json!({
                                            "shareId": share.id,
                                            "shareName": share.name,
                                            "ownerName": share.owner_name,
                                        }),
                                    );
                                    self.emit_state(app, vault_path).await;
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
                                    let _ = self.ensure_topic_sender(app, &share).await;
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

        let mut local_sync_state = load_docs_sync_state(vault_path);
        // A tombstoned path that exists on disk again was recreated locally; drop the tombstone.
        local_sync_state.local_delete_tombstones.retain(|t| {
            t.share_id != share.id || !base.join(&t.rel_path).exists()
        });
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
            let Some(bytes) = self.read_entry_bytes(app, &entry).await else {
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
            let Some(bytes) = self.read_entry_bytes(app, &entry).await else {
                continue;
            };
            let Ok(op) = serde_json::from_slice::<DocDeleteOp>(&bytes) else {
                continue;
            };
            if seen_deletes.contains(&op.id) {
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
            if rel.is_empty() {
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

        for rel in all_text_rels {
            if rel == ".riddlenote/settings.json" && share.scope != ShareScope::Vault {
                continue;
            }
            let abs = base.join(&rel);
            let ydoc = self
                .get_or_open_yrs_doc(vault_path, &share.id, &rel, &local_id)
                .await;

            // Collect new unapplied remote CRDT state updates from authorized authors.
            let mut updates_to_apply: Vec<Vec<u8>> = Vec::new();
            let mut newly_applied_keys: Vec<(String, String)> = Vec::new();
            let mut remote_entries_count = 0usize;

            if let Some(entries) = crdt_by_rel.get(&rel) {
                remote_entries_count = entries.len();
                for (author, _node_id, entry) in entries {
                    let hash_hex = entry.content_hash().to_hex().to_string();
                    let cache_key = format!("{}|{}|{}", share.id, author, rel);
                    if local_sync_state.applied_crdt_hashes.get(&cache_key) == Some(&hash_hex) {
                        continue;
                    }
                    if let Some(bytes) = self.read_entry_bytes(app, entry).await {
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
                    let _ = app.emit(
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
            let disk_str_opt = fs::read_to_string(&abs).ok();
            let mut local_disk_changed_crdt = false;

            if let Some(ref disk_str) = disk_str_opt {
                if rel == ".riddlenote/settings.json" {
                    let cur_y = doc_text(&ydoc);
                    if !cur_y.is_empty() && cur_y != *disk_str {
                        if let Some(merged_json) = merge_json_settings(disk_str, &cur_y) {
                            if merged_json != cur_y && is_authorized_for_path(&share, &local_id, &rel, true) {
                                local_disk_changed_crdt |= apply_text_diff(&ydoc, &merged_json);
                            }
                        }
                    } else if doc_is_empty_sv(&ydoc) && !disk_str.is_empty() {
                        local_disk_changed_crdt |= seed_doc_if_empty(&ydoc, &share.id, &rel, disk_str);
                    }
                } else if doc_is_empty_sv(&ydoc) && remote_entries_count == 0 && !disk_str.is_empty() {
                    if share.owner_node_id == local_id {
                        local_disk_changed_crdt |= seed_doc_if_empty(&ydoc, &share.id, &rel, disk_str);
                    } else if is_authorized_for_path(&share, &local_id, &rel, true) {
                        local_disk_changed_crdt |= apply_text_diff(&ydoc, disk_str);
                    }
                } else if is_authorized_for_path(&share, &local_id, &rel, true) {
                    let disk_hash = blake3::hash(disk_str.as_bytes()).to_hex().to_string();
                    let last_disk_key = (vault_path.to_string(), share.id.clone(), rel.clone());
                    let prev_disk_hash = self
                        .inner
                        .last_disk_text_hashes
                        .lock()
                        .await
                        .get(&last_disk_key)
                        .cloned();
                    // Only treat disk differences as new local edits if disk actually differs from our
                    // own last-written/last-synced text snapshot.
                    let disk_edited_locally = prev_disk_hash
                        .as_ref()
                        .map(|h| h != &disk_hash)
                        .unwrap_or(!remote_changed);
                    if disk_edited_locally {
                        local_disk_changed_crdt |= apply_text_diff(&ydoc, disk_str);
                    }
                }
            }

            let merged_text = doc_text(&ydoc);
            let should_write_disk = !doc_is_empty_sv(&ydoc)
                && match &disk_str_opt {
                    None => remote_entries_count > 0,
                    Some(d) => d != &merged_text && (remote_changed || !local_disk_changed_crdt),
                };

            if should_write_disk
                && !crate::vault::is_recently_written_locally(&abs, Duration::from_secs(3))
            {
                if let Some(parent) = abs.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                crate::vault::mark_recent_local_write(&abs);
                if fs::write(&abs, merged_text.as_bytes()).is_ok() {
                    crate::vault::mark_recent_local_write(&abs);
                    let disk_hash = blake3::hash(merged_text.as_bytes()).to_hex().to_string();
                    self.inner.last_disk_text_hashes.lock().await.insert(
                        (vault_path.to_string(), share.id.clone(), rel.clone()),
                        disk_hash,
                    );
                    disk_changed = true;
                    if remote_changed && local_disk_changed_crdt {
                        merged_files.push(rel.clone());
                    } else {
                        updated_files.push(rel.clone());
                    }
                }
            } else if let Some(ref disk_str) = disk_str_opt {
                if disk_str == &merged_text {
                    let disk_hash = blake3::hash(disk_str.as_bytes()).to_hex().to_string();
                    self.inner.last_disk_text_hashes.lock().await.insert(
                        (vault_path.to_string(), share.id.clone(), rel.clone()),
                        disk_hash,
                    );
                }
            }

            // Publish our updated Yrs state snapshot into iroh-docs if changed and authorized.
            if !doc_is_empty_sv(&ydoc) && is_authorized_for_path(&share, &local_id, &rel, true) {
                let state_bytes = doc_full_state(&ydoc);
                let state_hash = blake3::hash(&state_bytes).to_hex().to_string();
                let pub_key = format!("{}|{}", share.id, rel);
                if local_sync_state.published_crdt_hashes.get(&pub_key) != Some(&state_hash) {
                    let doc_key = format!("{PREFIX_CRDT}{rel}");
                    if doc
                        .set_bytes(my_author, doc_key.into_bytes(), state_bytes)
                        .await
                        .is_ok()
                    {
                        local_sync_state.published_crdt_hashes.insert(pub_key, state_hash);
                        pushed_files.push(rel.clone());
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
                if rel.is_empty() || is_text_rel_path(&rel) {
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
                let remote_hash = entry.content_hash().to_hex().to_string();
                let app_key = format!("{}|{}", share.id, rel);
                if local_sync_state.applied_blob_hashes.get(&app_key) == Some(&remote_hash) {
                    continue;
                }
                let Some(bytes) = self.read_entry_bytes(app, &entry).await else {
                    continue;
                };
                let abs = base.join(&rel);
                if crate::vault::is_recently_written_locally(&abs, Duration::from_secs(3)) {
                    continue;
                }
                if !abs.exists() {
                    if let Some(parent) = abs.parent() {
                        let _ = fs::create_dir_all(parent);
                    }
                    crate::vault::mark_recent_local_write(&abs);
                    if fs::write(&abs, &bytes).is_ok() {
                        crate::vault::mark_recent_local_write(&abs);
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
                    crate::vault::mark_recent_local_write(&abs);
                    if fs::write(&abs, &bytes).is_ok() {
                        crate::vault::mark_recent_local_write(&abs);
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
                        local_sync_state.applied_blob_hashes.insert(app_key, remote_hash);
                        disk_changed = true;
                        conflict_files.push(conflict_rel);
                    }
                }
            }
        }

        save_docs_sync_state(vault_path, &local_sync_state);

        if !applied_renames.is_empty() {
            let renames: Vec<_> = applied_renames
                .iter()
                .map(|(old_rel, new_rel)| {
                    serde_json::json!({ "oldRel": old_rel, "newRel": new_rel })
                })
                .collect();
            let _ = app.emit(
                "vault-fs-renamed",
                serde_json::json!({
                    "vaultPath": vault_path,
                    "renames": renames,
                }),
            );
        }
        if disk_changed {
            let _ = app.emit("vault-fs-changed", ());
        }
        if collab_state_changed {
            self.emit_state(app, vault_path).await;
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

    /// Move cached per-path state after a local rename so old paths are not
    /// re-published and the moved document keeps its live Yrs state.
    pub(crate) async fn move_local_path_state(
        &self,
        vault_path: &str,
        share_id: &str,
        old_rel: &str,
        new_rel: &str,
        is_dir: bool,
    ) {
        let prefix = format!("{old_rel}/");
        let map_rel = |rel: &str| -> Option<String> {
            if rel == old_rel {
                Some(new_rel.to_string())
            } else if is_dir {
                rel.strip_prefix(&prefix)
                    .map(|rest| format!("{new_rel}/{rest}"))
            } else {
                None
            }
        };
        let key_matches = |k: &(String, String, String)| {
            k.0 == vault_path && k.1 == share_id && map_rel(&k.2).is_some()
        };

        {
            let mut docs = self.inner.yrs_docs.lock().await;
            let keys: Vec<(String, String, String)> =
                docs.keys().filter(|k| key_matches(k)).cloned().collect();
            for k in keys {
                if let Some(new_r) = map_rel(&k.2) {
                    if let Some(v) = docs.remove(&k) {
                        docs.insert((k.0.clone(), k.1.clone(), new_r), v);
                    }
                }
            }
        }
        {
            let mut dirty = self.inner.dirty_crdt_docs.lock().await;
            let keys: Vec<(String, String, String)> =
                dirty.iter().filter(|k| key_matches(k)).cloned().collect();
            for k in keys {
                dirty.remove(&k);
                if let Some(new_r) = map_rel(&k.2) {
                    dirty.insert((k.0.clone(), k.1.clone(), new_r));
                }
            }
        }
        {
            let mut hashes = self.inner.last_disk_text_hashes.lock().await;
            let keys: Vec<(String, String, String)> =
                hashes.keys().filter(|k| key_matches(k)).cloned().collect();
            for k in keys {
                if let Some(new_r) = map_rel(&k.2) {
                    if let Some(v) = hashes.remove(&k) {
                        hashes.insert((k.0.clone(), k.1.clone(), new_r), v);
                    }
                }
            }
        }
    }

    /// Drop in-memory per-path state after a local deletion so stale Yrs docs
    /// cannot be flushed/re-published and rewrite the deleted path.
    pub(crate) async fn forget_local_deleted_paths(
        &self,
        vault_path: &str,
        share_id: &str,
        rel_path: &str,
        is_dir: bool,
    ) {
        let matches = |key: &(String, String, String)| {
            key.0 == vault_path
                && key.1 == share_id
                && path_matches_delete(&key.2, rel_path, is_dir)
        };
        self.inner.yrs_docs.lock().await.retain(|k, _| !matches(k));
        self.inner.dirty_crdt_docs.lock().await.retain(|k| !matches(k));
        self.inner
            .last_disk_text_hashes
            .lock()
            .await
            .retain(|k, _| !matches(k));
    }

    pub(crate) async fn publish_delete_op(
        &self,
        app: &AppHandle,
        vault_path: &str,
        share: &ShareEntry,
        op: &DocDeleteOp,
    ) {
        let Ok((doc, _)) = self.ensure_share_doc(app, vault_path, &share.id).await else {
            return;
        };
        let Ok(node) = self.ensure_node(app).await else {
            return;
        };
        if !is_authorized_for_path(share, &node.node_id_str, &op.rel_path, true) {
            return;
        }
        let _ = self
            .erase_own_path_entries_for_doc(&doc, node.my_author, op.rel_path.as_str(), op.is_dir)
            .await;
        if let Ok(bytes) = serde_json::to_vec(op) {
            let key = format!("{PREFIX_DELETE}{}", op.id);
            let _ = doc.set_bytes(node.my_author, key.into_bytes(), bytes).await;
        }
        let _ = self.reconcile_share_doc(app, vault_path, &share.id).await;
    }

    /// Delete this device's own CRDT/blob entries for a path (or directory).
    /// `iroh-docs` only permits deleting entries authored locally.
    pub(crate) async fn erase_own_path_entries_for_doc(
        &self,
        doc: &IrohDoc,
        author: AuthorId,
        rel_path: &str,
        is_dir: bool,
    ) -> usize {
        let (crdt_key, blob_key) = if is_dir {
            (
                format!("{PREFIX_CRDT}{rel_path}/"),
                format!("{PREFIX_BLOB}{rel_path}/"),
            )
        } else {
            (
                format!("{PREFIX_CRDT}{rel_path}"),
                format!("{PREFIX_BLOB}{rel_path}"),
            )
        };
        let mut removed = 0usize;
        if let Ok(n) = doc.del(author, crdt_key.into_bytes()).await {
            removed += n;
        }
        if let Ok(n) = doc.del(author, blob_key.into_bytes()).await {
            removed += n;
        }
        removed
    }

    /// Used when accepting a remote delete notice: remove our own stale entries
    /// so we do not republish the deleted file back to the space later.
    pub(crate) async fn erase_own_path_entries(
        &self,
        app: &AppHandle,
        vault_path: &str,
        share_id: &str,
        rel_path: &str,
        is_dir: bool,
    ) {
        let Ok(node) = self.ensure_node(app).await else {
            return;
        };
        let Ok((doc, _)) = self.ensure_share_doc(app, vault_path, share_id).await else {
            return;
        };
        let _ = self
            .erase_own_path_entries_for_doc(&doc, node.my_author, rel_path, is_dir)
            .await;
    }

    pub(crate) async fn publish_rename_op(
        &self,
        app: &AppHandle,
        vault_path: &str,
        share: &ShareEntry,
        op: &DocRenameOp,
    ) {
        let Ok((doc, _)) = self.ensure_share_doc(app, vault_path, &share.id).await else {
            return;
        };
        let Ok(node) = self.ensure_node(app).await else {
            return;
        };
        if !is_authorized_for_path(share, &node.node_id_str, &op.old_path, true)
            || !is_authorized_for_path(share, &node.node_id_str, &op.new_path, true)
        {
            return;
        }
        if let Ok(bytes) = serde_json::to_vec(op) {
            let key = format!("{PREFIX_RENAME}{}", op.id);
            let _ = doc.set_bytes(node.my_author, key.into_bytes(), bytes).await;
        }
        // Move cached Yrs doc entry locally so edits continue smoothly under new path.
        self.move_local_path_state(
            vault_path,
            &share.id,
            &op.old_path,
            &op.new_path,
            op.is_dir,
        )
        .await;
        // Drop our old-path CRDT/blob entries so the renamed file is not
        // republished under its old path during reconcile.
        self.erase_own_path_entries_for_doc(&doc, node.my_author, &op.old_path, op.is_dir)
            .await;
        let _ = self.reconcile_share_doc(app, vault_path, &share.id).await;
    }
}
