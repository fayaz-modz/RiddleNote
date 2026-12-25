use std::collections::HashMap;
use std::sync::Arc;
use std::str::FromStr;
use std::time::Duration;

use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use futures_lite::StreamExt as _;
use iroh::{EndpointAddr, EndpointId, PublicKey, SecretKey, Signature};
use iroh_blobs::Hash as BlobHash;
use iroh_docs::api::protocol::{AddrInfoOptions, ShareMode};
use iroh_docs::api::Doc as IrohDoc;
use iroh_docs::engine::LiveEvent;
use iroh_docs::store::{DownloadPolicy, Query};
use iroh_docs::{AuthorId, DocTicket, Entry, NamespaceId};

use super::crdt::{
    doc_full_state, doc_is_empty_sv,
};
use super::host::CollabHost;
use super::store::{
    is_authorized_for_path,
    load_collab_file, load_docs_sync_state,
    now_unix_secs, save_collab_file, save_docs_sync_state, share_peer_set,
};
use super::types::{
    CollabFileState, DocDeleteAck, DocDeleteOp,
    DocMemberAddOp, DocMembersManifest, DocRenameOp, DocsSyncLocalState, ShareEntry, SharePeerPermission, SignedAuthorClaim,
    SyncWireRequest,
};
use super::CollabEngine;

pub(super) const KEY_MEMBERS: &[u8] = b"__meta__/members.json";
pub(super) const PREFIX_MEMBER_ADD: &str = "__meta__/member-add/";
pub(super) const PREFIX_AUTHOR: &str = "__meta__/author/";
pub(crate) const PREFIX_CRDT: &str = "crdt/";
pub(super) const PREFIX_BLOB: &str = "blob/";
pub(super) const PREFIX_DIR: &str = "dir/";
pub(super) const PREFIX_DELETE: &str = "del/";
pub(super) const PREFIX_DELETE_ACK: &str = "del-ack/";
pub(super) const PREFIX_RENAME: &str = "ren/";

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

pub(super) use super::tombstones::path_matches_delete;

pub(super) fn is_delete_pending(state: &CollabFileState, share_id: &str, rel_path: &str) -> bool {
    state.incoming_deletes.iter().any(|d| {
        d.share_id == share_id
            && d.status == "pending"
            && path_matches_delete(rel_path, &d.rel_path, d.is_dir)
    })
}

pub(super) fn is_locally_deleted(sync_state: &DocsSyncLocalState, share_id: &str, rel_path: &str) -> bool {
    sync_state.local_delete_tombstones.iter().any(|t| {
        t.share_id == share_id && path_matches_delete(rel_path, &t.rel_path, t.is_dir)
    })
}

pub(crate) use super::tombstones::{
    add_local_delete_tombstone, add_local_delete_tombstone_acked, add_local_delete_tombstone_tracked,
    apply_delete_ack_to_tombstones, gc_acked_tombstones_when_clean,
    gc_tombstones_for_removed_peers, DeleteAckOutcome,
};

pub(super) fn all_member_addrs(share: &ShareEntry, local_node_id: &str) -> Vec<EndpointAddr> {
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
        host: &Arc<dyn CollabHost>,
        vault_path: &str,
        share_id: &str,
    ) -> Result<(IrohDoc, ShareEntry), String> {
        self.ensure_share_doc_with_host(host, vault_path, share_id)
            .await
    }

    pub(crate) async fn ensure_share_doc_with_host(
        &self,
        host: &Arc<dyn CollabHost>,
        vault_path: &str,
        share_id: &str,
    ) -> Result<(IrohDoc, ShareEntry), String> {
        // Serialize doc opening/creation engine-wide: concurrent first
        // opens must not race to create duplicate namespaces.
        let _ensure_guard = self.inner.doc_ensure_lock.lock().await;
        let node = self.ensure_node_with_host(host).await?;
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
        let (dev_name, avatar_id) = host.local_sync_profile();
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
            let needs_publish = match doc.get_exact(my_author, key.as_bytes(), false).await {
                Ok(Some(existing)) => self
                    .read_entry_bytes_with_host(host, &existing)
                    .await
                    .and_then(|b| serde_json::from_slice::<SignedAuthorClaim>(&b).ok())
                    .map(|old| {
                        old.name != claim.name
                            || old.avatar_id != claim.avatar_id
                            || old.author_id != claim.author_id
                            || !verify_author_claim(&share.id, &old)
                    })
                    .unwrap_or(true),
                _ => true,
            };
            if needs_publish {
                if let Err(e) = doc.set_bytes(my_author, key.into_bytes(), bytes).await {
                    crate::collab::store::append_sync_log(
                        vault_path,
                        &format!("author_claim: set_bytes failed for share={}: {e}", share.id),
                    );
                }
            }
        }

        if share.owner_node_id == local_id {
            // Only seed the initial manifest if none exists yet so opening the doc
            // on reconnect does not bump `updated_at` past a peer's pending member-add ops.
            let has_manifest = matches!(doc.get_exact(my_author, KEY_MEMBERS, false).await, Ok(Some(_)));
            if !has_manifest {
                let _ = self.publish_members_manifest(&doc, my_author, &share).await;
            }
        }

        let first_subscribe = {
            let mut subs = self.inner.subscribed_docs.lock().await;
            subs.insert((vault_path.to_string(), share.id.clone()))
        };
        if first_subscribe {
            self.spawn_doc_subscription(host, vault_path, &share.id, &doc);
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

    pub(crate) async fn publish_member_add(
        &self,
        doc: &IrohDoc,
        author: AuthorId,
        share_id: &str,
        peer: &SharePeerPermission,
        added_by_node_id: &str,
    ) -> Result<(), String> {
        let op = DocMemberAddOp {
            share_id: share_id.to_string(),
            node_id: peer.node_id.clone(),
            name: peer.name.clone(),
            role: if peer.role.is_empty() {
                "editor".to_string()
            } else {
                peer.role.clone()
            },
            allowed_paths: peer.allowed_paths.clone(),
            added_by_node_id: added_by_node_id.to_string(),
            added_at: now_unix_secs(),
        };
        let bytes = serde_json::to_vec(&op).map_err(|e| e.to_string())?;
        let key = format!("{PREFIX_MEMBER_ADD}{}", peer.node_id);
        doc.set_bytes(author, key.into_bytes(), bytes)
            .await
            .map_err(|e| format!("Failed to publish member-add op: {e}"))?;
        Ok(())
    }

    fn spawn_doc_subscription(
        &self,
        host: &Arc<dyn CollabHost>,
        vault_path: &str,
        share_id: &str,
        doc: &IrohDoc,
    ) {
        let engine = self.clone();
        let app_clone = host.clone();
        let vp = vault_path.to_string();
        let sid = share_id.to_string();
        let doc = doc.clone();

        crate::spawn(async move {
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
            let mut debounce = tokio::time::interval(Duration::from_millis(2000));
            debounce.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    ev = stream.next() => {
                        match ev {
                            Some(Ok(LiveEvent::InsertRemote { from, entry, content_status, .. })) => {
                                engine.mark_peer_online(&app_clone, Some(&vp), &from.to_string(), None).await;
                                let key_str = String::from_utf8_lossy(entry.key()).to_string();
                                let is_open_crdt = if let Some(rel) = key_str.strip_prefix(PREFIX_CRDT) {
                                    engine
                                        .inner
                                        .presence
                                        .lock()
                                        .await
                                        .get(&sid)
                                        .map(|open_rel| open_rel == rel)
                                        .unwrap_or(false)
                                } else {
                                    false
                                };
                                if !is_open_crdt && matches!(content_status, iroh_docs::ContentStatus::Complete) {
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

    pub(crate) async fn read_entry_bytes(&self, host: &Arc<dyn CollabHost>, entry: &Entry) -> Option<Vec<u8>> {
        self.read_entry_bytes_with_host(host, entry)
            .await
    }

    pub(crate) async fn read_entry_bytes_with_host(
        &self,
        host: &Arc<dyn CollabHost>,
        entry: &Entry,
    ) -> Option<Vec<u8>> {
        let node = self.ensure_node_with_host(host).await.ok()?;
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

    pub(crate) async fn read_entry_bytes_or_fetch(
        &self,
        host: &Arc<dyn CollabHost>,
        entry: &Entry,
        peer_ids: &[EndpointId],
    ) -> Result<Vec<u8>, String> {
        self.read_entry_bytes_or_fetch_timeout(host, entry, peer_ids, 2500)
            .await
    }

    pub(crate) async fn read_entry_bytes_or_fetch_timeout(
        &self,
        host: &Arc<dyn CollabHost>,
        entry: &Entry,
        peer_ids: &[EndpointId],
        timeout_ms: u64,
    ) -> Result<Vec<u8>, String> {
        let node = self.ensure_node_with_host(host).await?;
        let hash: BlobHash = entry.content_hash();
        if !node.blob_store.blobs().has(hash).await.unwrap_or(false) {
            if peer_ids.is_empty() {
                return Err(format!("missing blob {} (no peers)", hash.to_hex()));
            }
            let dl = iroh_blobs::api::downloader::Downloader::new(&node.blob_store, &node.endpoint);
            match tokio::time::timeout(
                Duration::from_millis(timeout_ms),
                dl.download(hash, peer_ids.to_vec()),
            )
            .await
            {
                Ok(Ok(())) => {}
                Ok(Err(e)) => {
                    return Err(format!("blob {} download failed: {e}", hash.to_hex()));
                }
                Err(_) => {
                    return Err(format!("blob {} download timed out", hash.to_hex()));
                }
            }
        }
        node.blob_store
            .blobs()
            .get_bytes(hash)
            .await
            .map(|b| b.to_vec())
            .map_err(|e| format!("blob {} read failed: {e}", hash.to_hex()))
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
        host: &Arc<dyn CollabHost>,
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
            if let Some(bytes) = self.read_entry_bytes(host, &entry).await {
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
            if let Some(bytes) = self.read_entry_bytes(host, &entry).await {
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
        let mut reg = self.inner.doc_registry.lock().await;
        let key = (
            vault_path.to_string(),
            share_id.to_string(),
            share_rel_path.to_string(),
        );
        reg.open_or_create(&key, local_node_id)
    }

    /// Flush all open `yrs::Doc` states that have un-published edits into `iroh-docs`.
    pub(crate) async fn flush_dirty_crdt_docs(&self, host: &Arc<dyn CollabHost>) {
        let now = now_unix_secs();
        let presence_snapshot = self.inner.presence.lock().await.clone();
        let dirty: Vec<((String, String, String), yrs::Doc)> = {
            let mut reg = self.inner.doc_registry.lock().await;
            reg.claim_due_flushes(now, |key| {
                // During active live collab (file open locally), peers already receive
                // incremental Yjs deltas in real time. Checkpoint full Yjs state to
                // iroh_docs only every 15s (vs 5s offline) to avoid full-file sync storms.
                let is_open_live = presence_snapshot
                    .get(&key.1)
                    .map(|open_rel| open_rel == &key.2)
                    .unwrap_or(false);
                if is_open_live { 15 } else { 5 }
            })
        };
        for ((vault_path, share_id, rel_path), ydoc) in dirty {
            let Ok((doc, share)) = self.ensure_share_doc(host, &vault_path, &share_id).await else {
                continue;
            };
            let Ok(node) = self.ensure_node(host).await else {
                continue;
            };
            let local_id = node.node_id_str.clone();
            if !is_authorized_for_path(&share, &local_id, &rel_path, true) {
                continue;
            }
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
            let publish_result = {
                let _pg = self.inner.publish_lock.lock().await;
                doc.set_bytes(node.my_author, doc_key.into_bytes(), state_bytes)
                    .await
            };
            match publish_result {
                Ok(_) => {
                    local_state.published_crdt_hashes.insert(key_str, hash_hex);
                    save_docs_sync_state(&vault_path, &local_state);
                }
                Err(e) => {
                    eprintln!("[collab:flush] set_bytes failed for {rel_path}: {e}");
                }
            }
        }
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
        self.inner
            .doc_registry
            .lock()
            .await
            .move_paths(vault_path, share_id, old_rel, new_rel, is_dir);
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
        self.inner
            .doc_registry
            .lock()
            .await
            .forget_paths(vault_path, share_id, rel_path, is_dir);
    }

    pub(crate) async fn publish_delete_op(
        &self,
        host: &Arc<dyn CollabHost>,
        vault_path: &str,
        share: &ShareEntry,
        op: &DocDeleteOp,
    ) {
        let Ok((doc, _)) = self.ensure_share_doc(host, vault_path, &share.id).await else {
            return;
        };
        let Ok(node) = self.ensure_node(host).await else {
            return;
        };
        if !is_authorized_for_path(share, &node.node_id_str, &op.rel_path, true) {
            return;
        }
        // Serialize the erase+publish section against flush/reconcile
        // publishes; release before start_sync/reconcile below.
        let publish_guard = self.inner.publish_lock.lock().await;
        let _ = self
            .erase_own_path_entries_for_doc(&doc, node.my_author, op.rel_path.as_str(), op.is_dir)
            .await;
        if let Ok(bytes) = serde_json::to_vec(op) {
            let key = format!("{PREFIX_DELETE}{}", op.id);
            let _ = doc.set_bytes(node.my_author, key.into_bytes(), bytes).await;
        }
        drop(publish_guard);
        let addrs = all_member_addrs(share, &node.node_id_str);
        if !addrs.is_empty() {
            let _ = doc.start_sync(addrs).await;
        }
        let _ = self.reconcile_share_doc(host, vault_path, &share.id).await;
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
        let (crdt_key, blob_key, dbops_key, dir_key) = if is_dir {
            (
                format!("{PREFIX_CRDT}{rel_path}/"),
                format!("{PREFIX_BLOB}{rel_path}/"),
                format!("{}{rel_path}/", super::db_sync::PREFIX_DBOPS),
                format!("{PREFIX_DIR}{rel_path}"),
            )
        } else {
            (
                format!("{PREFIX_CRDT}{rel_path}"),
                format!("{PREFIX_BLOB}{rel_path}"),
                format!("{}{rel_path}/", super::db_sync::PREFIX_DBOPS),
                String::new(),
            )
        };
        let mut removed = 0usize;
        if let Ok(n) = doc.del(author, crdt_key.into_bytes()).await {
            removed += n;
        }
        if let Ok(n) = doc.del(author, blob_key.into_bytes()).await {
            removed += n;
        }
        if let Ok(n) = doc.del(author, dbops_key.into_bytes()).await {
            removed += n;
        }
        if !dir_key.is_empty() {
            if let Ok(n) = doc.del(author, dir_key.into_bytes()).await {
                removed += n;
            }
            if let Ok(n) = doc.del(author, format!("{PREFIX_DIR}{rel_path}/").into_bytes()).await {
                removed += n;
            }
        }
        removed
    }

    /// Used when accepting a remote delete notice: remove our own stale entries
    /// so we do not republish the deleted file back to the space later.
    pub(crate) async fn erase_own_path_entries(
        &self,
        host: &Arc<dyn CollabHost>,
        vault_path: &str,
        share_id: &str,
        rel_path: &str,
        is_dir: bool,
    ) {
        let Ok(node) = self.ensure_node(host).await else {
            return;
        };
        let Ok((doc, _)) = self.ensure_share_doc(host, vault_path, share_id).await else {
            return;
        };
        let _ = self
            .erase_own_path_entries_for_doc(&doc, node.my_author, rel_path, is_dir)
            .await;
    }

    pub(crate) async fn publish_delete_ack(
        &self,
        host: &Arc<dyn CollabHost>,
        vault_path: &str,
        share: &ShareEntry,
        sender_node_id: &str,
        ack: &DocDeleteAck,
    ) {
        let Ok(node) = self.ensure_node(host).await else {
            return;
        };
        if let Ok((doc, _)) = self.ensure_share_doc(host, vault_path, &share.id).await {
            if let Ok(bytes) = serde_json::to_vec(ack) {
                let key = format!("{PREFIX_DELETE_ACK}{}/{}", ack.op_id, ack.peer_node_id);
                let _ = doc.set_bytes(node.my_author, key.into_bytes(), bytes).await;
            }
            let addrs = all_member_addrs(share, &node.node_id_str);
            if !addrs.is_empty() {
                let _ = doc.start_sync(addrs).await;
            }
        }
        if let Ok(peer_ep) = sender_node_id.parse::<EndpointId>() {
            let req = SyncWireRequest::DeleteAck { ack: ack.clone() };
            let _ = CollabEngine::send_request_with_timeout(&node, peer_ep, &req, 5_000).await;
        }
    }

    pub(crate) async fn erase_own_delete_op(
        &self,
        host: &Arc<dyn CollabHost>,
        vault_path: &str,
        share_id: &str,
        op_id: &str,
    ) {
        if op_id.is_empty() {
            return;
        }
        let Ok(node) = self.ensure_node(host).await else {
            return;
        };
        let Ok((doc, _)) = self.ensure_share_doc(host, vault_path, share_id).await else {
            return;
        };
        let key = format!("{PREFIX_DELETE}{op_id}");
        let _ = doc.del(node.my_author, key.into_bytes()).await;
    }

    pub(crate) async fn publish_rename_op(
        &self,
        host: &Arc<dyn CollabHost>,
        vault_path: &str,
        share: &ShareEntry,
        op: &DocRenameOp,
    ) {
        let Ok((doc, _)) = self.ensure_share_doc(host, vault_path, &share.id).await else {
            return;
        };
        let Ok(node) = self.ensure_node(host).await else {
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
        let addrs = all_member_addrs(share, &node.node_id_str);
        if !addrs.is_empty() {
            let _ = doc.start_sync(addrs).await;
        }
        let _ = self.reconcile_share_doc(host, vault_path, &share.id).await;
    }
}
