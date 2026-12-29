use std::collections::HashMap;

use uuid::Uuid;

use crate::baseline::{merge_json_three_way, merge_text_three_way, merge_text_without_baseline, BaselineStore};
use crate::convergence::{
    reject_delete_version, resolve_entry_pair, resolve_path_clash, ContentResolution,
    LocationResolution, PathClashResolution, Side,
};
use crate::crdt::{fresh_external_client_id, AdapterRegistry};
use crate::index::IndexDb;
use crate::paths::{
    casefold_key, deterministic_conflict_file_id, deterministic_conflict_name, validate_rel_path,
};
use crate::proto::{
    validate_incoming_announcement, IndexAnnouncement, PeerRole, SyncMessage,
    SYNC_V2_PROTOCOL_VERSION,
};
use crate::scanner::{scan_vault, ScanConfig, ScanSummary};
use crate::traits::{Clock, Fs};
use crate::types::{
    CrdtDocRecord, Entry, FileKind, PeerCursor, PendingItem, PendingKind, VersionVector,
};
use crate::versions::{VersionStore, DEFAULT_RETENTION_MS};
use crate::writer::{recover_journal, safe_write, SafeWriteRequest};
use crate::{SyncError, SyncResult};

#[derive(Debug, Clone)]
pub struct ClientWriteCmd {
    pub request_id: String,
    pub rel_path: String,
    /// Must match current entry's `generation` (or `0` when creating a new file).
    pub base_generation: u64,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientWriteAck {
    pub file_id: String,
    pub generation: u64,
    pub hash: String,
    pub deduplicated: bool,
}

/// Single-owner vault sync actor. All disk mutations, index commits, CRDT merges,
/// and network message handling pass serially through `VaultEngine`.
pub struct VaultEngine<F: Fs, C: Clock> {
    pub fs: F,
    pub clock: C,
    pub db: IndexDb,
    pub registry: AdapterRegistry,
    pub scan_cfg: ScanConfig,
    pub require_delete_approval: bool,
    started: bool,
    dedup_writes: HashMap<String, ClientWriteAck>,
}

impl<F: Fs, C: Clock> VaultEngine<F, C> {
    pub fn new(fs: F, clock: C, db: IndexDb) -> Self {
        Self {
            fs,
            clock,
            db,
            registry: AdapterRegistry::default(),
            scan_cfg: ScanConfig::default(),
            require_delete_approval: false,
            started: false,
            dedup_writes: HashMap::new(),
        }
    }

    pub fn is_started(&self) -> bool {
        self.started
    }

    fn record_baseline(
        &self,
        rel_path: &str,
        file_id: &str,
        kind: FileKind,
        hash: &str,
        bytes: Option<&[u8]>,
    ) {
        let crdt_bytes = if kind.is_crdt() { bytes } else { None };
        let _ = BaselineStore::record_synced(&self.fs, rel_path, file_id, hash, crdt_bytes);
    }

    /// Strict startup sequence:
    /// 1. Recover unfinished journal entries
    /// 2. Full tree scan & 5-step matcher
    /// 3. Reconcile CRDT docs against disk (external edits diffed against `last_written_state`)
    /// 4. Mark ready for networking & client commands
    pub fn startup(&mut self) -> SyncResult<ScanSummary> {
        recover_journal(&self.fs, &self.db)?;
        let summary = scan_vault(
            &self.fs,
            &self.db,
            &self.clock,
            &self.registry,
            &self.scan_cfg,
        )?;
        self.reconcile_crdt_docs_from_disk()?;
        self.prune_stale_delete_approvals()?;
        self.started = true;
        Ok(summary)
    }

    /// Re-run scan (periodic or after watcher notification) and reconcile CRDTs.
    pub fn rescan(&mut self) -> SyncResult<ScanSummary> {
        let summary = scan_vault(
            &self.fs,
            &self.db,
            &self.clock,
            &self.registry,
            &self.scan_cfg,
        )?;
        self.reconcile_crdt_docs_from_disk()?;
        self.prune_stale_delete_approvals()?;
        Ok(summary)
    }

    /// Prepare an already-opened local vault for a two-way Merge Vault sync (e.g. after app
    /// reinstall with a new node_id, opening the existing folder locally, and then scanning a
    /// peer's QR code to merge).
    ///
    /// Rescans disk, bumps `index_epoch`, enters `join_mode = true`, resets peer cursors, and
    /// clears `loc_vv` / `content_vv` on all live entries so the first peer `IndexDelta`:
    /// - adopts identical files silently (zero rewrite, zero conflict copy),
    /// - preserves unique files on both sides,
    /// - 3-way merges files with a shared baseline (or creates deterministic `.sync-conflict-...`
    ///   copies when real content conflicts exist without a common baseline),
    /// - CRDT-merges `.rdb` databases without overwriting local rows.
    pub fn enter_join_mode(&mut self) -> SyncResult<usize> {
        let _ = self.rescan()?;
        self.db.bump_epoch_enter_join_mode()?;
        self.db.reset_all_peer_cursors()?;
        let live = self.db.list_live_entries()?;
        Ok(live.len())
    }

    fn reconcile_crdt_docs_from_disk(&mut self) -> SyncResult<()> {
        let live = self.db.list_live_entries()?;
        for entry in live {
            if !entry.kind.is_crdt() {
                continue;
            }
            let Some(adapter) = self.registry.adapter_for(entry.kind) else {
                continue;
            };
            let bytes = match self.fs.read(&entry.rel_path) {
                Ok(b) => b,
                Err(_) => continue,
            };
            if adapter.validate(&bytes).is_err() {
                continue;
            }

            let new_state = match self.db.get_crdt_doc(&entry.file_id)? {
                None => Some(adapter.seed_empty(&entry.file_id, &bytes)?),
                Some(doc) if doc.last_written_hash != entry.hash => Some(
                    adapter.apply_external_edit(
                        &doc.live_state,
                        &doc.last_written_state,
                        fresh_external_client_id(),
                        &bytes,
                    )?,
                ),
                Some(_) => None,
            };

            if let Some(state) = new_state {
                let canonical = adapter.export_canonical_bytes(&state)?;
                let canonical_hash = hex::encode(blake3::hash(&canonical).as_bytes());
                if canonical != bytes {
                    safe_write(
                        &self.fs,
                        &self.db,
                        &self.clock,
                        SafeWriteRequest {
                            file_id: entry.file_id.clone(),
                            target_rel_path: entry.rel_path.clone(),
                            bytes: canonical,
                            expected_old_hash: Some(entry.hash.clone()),
                            kind: entry.kind,
                            loc_vv: entry.loc_vv.clone(),
                            content_vv: entry.content_vv.clone(),
                            last_writer: entry.last_writer.clone(),
                        },
                    )?;
                }
                self.db.upsert_crdt_doc(&CrdtDocRecord {
                    file_id: entry.file_id.clone(),
                    adapter_kind: adapter.kind().to_string(),
                    live_state: state.clone(),
                    last_written_state: state,
                    last_written_hash: canonical_hash,
                })?;
            }
        }
        Ok(())
    }

    /// Generation-gated commit for async background workers (hashing/transfers).
    /// Discards stale results if `entry.generation != expected_generation`.
    pub fn apply_worker_result(
        &mut self,
        file_id: &str,
        expected_generation: u64,
        verified_hash: String,
    ) -> SyncResult<bool> {
        let Some(mut entry) = self.db.get_entry(file_id)? else {
            return Ok(false);
        };
        if entry.generation != expected_generation {
            return Ok(false);
        }
        entry.hash = verified_hash;
        entry.generation += 1;
        self.db.upsert_entry(&entry)?;
        Ok(true)
    }

    /// Client write command (from Tauri, CLI, or MCP):
    /// - Idempotent by `request_id`
    /// - Enforces optimistic concurrency via `base_generation`
    /// - Writes atomically via 6-step `safe_write`
    pub fn client_write(&mut self, cmd: ClientWriteCmd) -> SyncResult<ClientWriteAck> {
        if !self.started {
            return Err(SyncError::NotReady("startup scan not completed"));
        }
        if let Some(prev) = self.dedup_writes.get(&cmd.request_id) {
            let mut dup = prev.clone();
            dup.deduplicated = true;
            return Ok(dup);
        }

        let clean_path = validate_rel_path(&cmd.rel_path)?;
        let meta = self.db.get_meta()?;
        let replica_id = meta.replica_id;
        let existing = self.db.get_live_entry_by_path(&clean_path)?;

        let current_gen = existing.as_ref().map(|e| e.generation).unwrap_or(0);
        if cmd.base_generation != current_gen {
            return Err(SyncError::StaleBaseVersion {
                expected: cmd.base_generation,
                actual: current_gen,
            });
        }

        let new_hash = hex::encode(blake3::hash(&cmd.bytes).as_bytes());
        if let Some(ref e) = existing {
            if !e.deleted && e.hash == new_hash && self.fs.exists(&clean_path) {
                let ack = ClientWriteAck {
                    file_id: e.file_id.clone(),
                    generation: e.generation,
                    hash: e.hash.clone(),
                    deduplicated: true,
                };
                self.dedup_writes.insert(cmd.request_id, ack.clone());
                return Ok(ack);
            }
        }

        let kind = self.registry.classify_path(&clean_path);
        let (file_id, loc_vv, mut content_vv, expected_old_hash) = match existing {
            Some(e) => (e.file_id, e.loc_vv, e.content_vv, Some(e.hash)),
            None => {
                let mut lvv = VersionVector::new();
                lvv.increment(&replica_id);
                (Uuid::now_v7().to_string(), lvv, VersionVector::new(), None)
            }
        };
        content_vv.increment(&replica_id);

        let outcome = safe_write(
            &self.fs,
            &self.db,
            &self.clock,
            SafeWriteRequest {
                file_id: file_id.clone(),
                target_rel_path: clean_path,
                bytes: cmd.bytes.clone(),
                expected_old_hash,
                kind,
                loc_vv,
                content_vv,
                last_writer: replica_id,
            },
        )?;

        let entry = match outcome {
            crate::writer::WriteOutcome::Committed { entry, .. }
            | crate::writer::WriteOutcome::ConcurrentLocalEdit { entry, .. } => entry,
        };

        if entry.kind.is_crdt() {
            if let Some(adapter) = self.registry.adapter_for(entry.kind) {
                if adapter.validate(&cmd.bytes).is_ok() {
                    let state = match self.db.get_crdt_doc(&entry.file_id)? {
                        Some(doc) => adapter.apply_external_edit(
                            &doc.live_state,
                            &doc.last_written_state,
                            fresh_external_client_id(),
                            &cmd.bytes,
                        )?,
                        None => adapter.seed_empty(&entry.file_id, &cmd.bytes)?,
                    };
                    self.db.upsert_crdt_doc(&CrdtDocRecord {
                        file_id: entry.file_id.clone(),
                        adapter_kind: adapter.kind().to_string(),
                        live_state: state.clone(),
                        last_written_state: state,
                        last_written_hash: entry.hash.clone(),
                    })?;
                }
            }
        }

        let ack = ClientWriteAck {
            file_id: entry.file_id,
            generation: entry.generation,
            hash: entry.hash,
            deduplicated: false,
        };
        self.dedup_writes.insert(cmd.request_id, ack.clone());
        Ok(ack)
    }

    pub fn build_handshake(&self, share_id: &str, peer_id: &str) -> SyncResult<SyncMessage> {
        let meta = self.db.get_meta()?;
        let last_recv_seq = self
            .db
            .get_peer(peer_id)?
            .map(|p| p.last_recv_seq)
            .unwrap_or(0);
        Ok(SyncMessage::Handshake {
            protocol_version: SYNC_V2_PROTOCOL_VERSION,
            share_id: share_id.to_string(),
            replica_id: meta.replica_id,
            index_epoch: meta.index_epoch,
            last_recv_seq,
        })
    }

    pub fn build_index_delta(&self, peer_id: &str) -> SyncResult<SyncMessage> {
        self.build_index_delta_scoped(peer_id, &[])
    }

    /// Build an outbound `IndexDelta` filtered to `allowed_prefixes` (enforcing `ShareScope::Folder`
    /// and `ShareScope::File` on outbound sync as well as inbound validation).
    pub fn build_index_delta_scoped(
        &self,
        peer_id: &str,
        allowed_prefixes: &[String],
    ) -> SyncResult<SyncMessage> {
        let meta = self.db.get_meta()?;
        if meta.join_mode {
            // Do not push unadopted local entries before receiving the remote peer's IndexDelta;
            // once join_mode exits after adoption, local-only and conflict-copy entries are promoted
            // and pushed cleanly.
            return Ok(SyncMessage::IndexDelta {
                from_replica: meta.replica_id,
                index_epoch: meta.index_epoch,
                entries: Vec::new(),
            });
        }
        let last_sent = self
            .db
            .get_peer(peer_id)?
            .map(|p| p.last_sent_seq)
            .unwrap_or(0);

        let all = self.db.list_entries()?;
        let mut anns = Vec::new();
        for e in all {
            if e.local_seq > last_sent && crate::proto::is_path_in_scope(&e.rel_path, allowed_prefixes) {
                let crdt_state = if e.kind.is_crdt() && !e.deleted {
                    self.db.get_crdt_doc(&e.file_id)?.map(|d| d.live_state)
                } else {
                    None
                };
                anns.push(IndexAnnouncement::from_entry(&e, crdt_state));
            }
        }
        Ok(SyncMessage::IndexDelta {
            from_replica: meta.replica_id,
            index_epoch: meta.index_epoch,
            entries: anns,
        })
    }

    /// Process an incoming `riddlenote/sync/2` message. Safe to repeat, drop, or reorder.
    pub fn handle_sync_message<B>(
        &mut self,
        from_peer: &str,
        sender_role: PeerRole,
        allowed_prefixes: &[String],
        msg: SyncMessage,
        fetch_blob: B,
    ) -> SyncResult<Vec<SyncMessage>>
    where
        B: Fn(&str) -> Option<Vec<u8>>,
    {
        if !self.started {
            return Err(SyncError::NotReady("cannot apply remote messages before startup scan"));
        }
        let meta = self.db.get_meta()?;
        let replica_id = meta.replica_id.clone();
        let mut replies = Vec::new();

        match msg {
            SyncMessage::Handshake {
                replica_id: peer_rep,
                index_epoch,
                last_recv_seq,
                ..
            } => {
                let mut cursor = self.db.get_peer(&peer_rep)?.unwrap_or(PeerCursor {
                    peer_id: peer_rep.clone(),
                    peer_epoch: index_epoch,
                    last_sent_seq: 0,
                    last_recv_seq: 0,
                    last_acked_seq: 0,
                });
                if cursor.peer_epoch != index_epoch {
                    // Peer rebuilt its index -> reset recv cursor.
                    cursor.peer_epoch = index_epoch;
                    cursor.last_recv_seq = 0;
                }
                if last_recv_seq < cursor.last_sent_seq {
                    cursor.last_sent_seq = last_recv_seq;
                }
                self.db.upsert_peer(&cursor)?;
                replies.push(self.build_index_delta_scoped(&peer_rep, allowed_prefixes)?);
            }
            SyncMessage::IndexAck {
                from_replica,
                acked_up_to_seq,
            } => {
                let mut cursor = self.db.get_peer(&from_replica)?.unwrap_or(PeerCursor {
                    peer_id: from_replica.clone(),
                    peer_epoch: 1,
                    last_sent_seq: 0,
                    last_recv_seq: 0,
                    last_acked_seq: 0,
                });
                if acked_up_to_seq > cursor.last_acked_seq {
                    cursor.last_acked_seq = acked_up_to_seq;
                }
                if acked_up_to_seq > cursor.last_sent_seq {
                    cursor.last_sent_seq = acked_up_to_seq;
                }
                self.db.upsert_peer(&cursor)?;
                if let Ok(live) = self.db.list_live_entries() {
                    for e in live {
                        if e.local_seq <= acked_up_to_seq && !e.hash.is_empty() {
                            let existing_hash = BaselineStore::lookup(&self.fs, &e.rel_path)
                                .map(|(b, _)| b.hash);
                            if existing_hash.as_deref() != Some(e.hash.as_str()) {
                                let bytes = if e.kind.is_crdt() {
                                    self.fs.read(&e.rel_path).ok()
                                } else {
                                    None
                                };
                                self.record_baseline(
                                    &e.rel_path,
                                    &e.file_id,
                                    e.kind,
                                    &e.hash,
                                    bytes.as_deref(),
                                );
                            }
                        }
                    }
                }
            }
            SyncMessage::IndexDelta {
                from_replica,
                index_epoch,
                entries,
            } => {
                let mut max_seq = self
                    .db
                    .get_peer(&from_replica)?
                    .map(|p| p.last_recv_seq)
                    .unwrap_or(0);

                for ann in entries {
                    let clean_path = match validate_incoming_announcement(
                        &ann,
                        sender_role,
                        allowed_prefixes,
                    ) {
                        Ok(p) => p,
                        Err(_) => continue,
                    };
                    if ann.seq > max_seq {
                        max_seq = ann.seq;
                    }
                    let remote = ann.to_remote_entry(&from_replica);
                    self.db.upsert_remote_entry(&remote)?;

                    self.apply_remote_announcement(
                        &replica_id,
                        &from_replica,
                        &clean_path,
                        &ann,
                        &fetch_blob,
                    )?;
                }

                // Exit join mode once we have merged at least one peer's index,
                // promoting any remaining unadopted local files (brand-new files created
                // locally while offline/uninstalled) into normal synced entries.
                if meta.join_mode {
                    self.db.set_join_mode(false)?;
                    for mut e in self.db.list_live_entries()? {
                        if e.content_vv.is_empty() && e.loc_vv.is_empty() {
                            e.loc_vv.increment(&replica_id);
                            e.content_vv.increment(&replica_id);
                            e.local_seq = self.db.alloc_local_seq()?;
                            e.last_writer = replica_id.clone();
                            self.db.upsert_entry(&e)?;
                        }
                    }
                }

                let mut cursor = self.db.get_peer(&from_replica)?.unwrap_or(PeerCursor {
                    peer_id: from_replica.clone(),
                    peer_epoch: index_epoch,
                    last_sent_seq: 0,
                    last_recv_seq: 0,
                    last_acked_seq: 0,
                });
                cursor.peer_epoch = index_epoch;
                cursor.last_recv_seq = max_seq;
                self.db.upsert_peer(&cursor)?;

                // Acknowledge ONLY after committing to index.db.
                replies.push(SyncMessage::IndexAck {
                    from_replica: replica_id,
                    acked_up_to_seq: max_seq,
                });
            }
            SyncMessage::DeleteDecision {
                file_id,
                accepted,
                restored_content_vv,
            } => {
                if !accepted {
                    if let (Some(mut local), Some(rvv)) =
                        (self.db.get_entry(&file_id)?, restored_content_vv)
                    {
                        local.content_vv.merge(&rvv);
                        local.deleted = false;
                        local.local_seq = self.db.alloc_local_seq()?;
                        local.generation += 1;
                        self.db.upsert_entry(&local)?;
                    }
                }
            }
            _ => {
                let _ = from_peer;
            }
        }

        Ok(replies)
    }

    fn apply_remote_announcement<B>(
        &mut self,
        replica_id: &str,
        from_peer: &str,
        clean_path: &str,
        ann: &IndexAnnouncement,
        fetch_blob: &B,
    ) -> SyncResult<()>
    where
        B: Fn(&str) -> Option<Vec<u8>>,
    {
        let remote = ann.to_remote_entry(from_peer);
        let existing_by_id = self.db.get_entry(&ann.file_id)?;

        match existing_by_id {
            None => {
                // Check for an existing live entry at the same path (case/NFC folded).
                let mut clash_target = self
                    .db
                    .list_live_entries()?
                    .into_iter()
                    .find(|e| casefold_key(&e.rel_path) == casefold_key(clean_path));

                // Reinstall / re-join adoption: if the local entry at this path is an
                // unadopted join-mode baseline (empty VVs) OR a local-only entry in join_mode
                // (never synced with another replica), adopt the remote identity cleanly
                // instead of treating it as a concurrent path clash or resurrecting a delete.
                let in_join_mode = self.db.get_meta()?.join_mode;
                if let Some(unadopted) = clash_target
                    .as_ref()
                    .filter(|e| {
                        (e.content_vv.is_empty() && e.loc_vv.is_empty())
                            || (in_join_mode
                                && e.content_vv.0.keys().all(|k| k == replica_id)
                                && e.loc_vv.0.keys().all(|k| k == replica_id))
                    })
                    .cloned()
                {
                    self.db.delete_entry(&unadopted.file_id)?;
                    clash_target = None;

                    let baseline_opt = BaselineStore::lookup(&self.fs, clean_path);
                    let local_matches_baseline = baseline_opt
                        .as_ref()
                        .map(|(b, _)| b.hash == unadopted.hash)
                        .unwrap_or(false);

                    if ann.deleted {
                        // If we have a saved baseline AND local bytes diverged from it, the user
                        // edited this file offline while uninstalled: edit-beats-delete preserves
                        // their offline work under `ann.file_id`.
                        if baseline_opt.is_some() && !local_matches_baseline {
                            let mut kept_vv = ann.content_vv.clone();
                            kept_vv.increment(replica_id);
                            let seq = self.db.alloc_local_seq()?;
                            self.db.upsert_entry(&Entry {
                                file_id: ann.file_id.clone(),
                                parent_id: ann.parent_id.clone(),
                                name: ann.name.clone(),
                                rel_path: clean_path.to_string(),
                                kind: ann.kind,
                                hash: unadopted.hash.clone(),
                                size: unadopted.size,
                                mtime_ns: unadopted.mtime_ns,
                                inode: unadopted.inode,
                                loc_vv: ann.loc_vv.clone(),
                                content_vv: kept_vv,
                                deleted: false,
                                local_seq: seq,
                                generation: 1,
                                last_writer: replica_id.to_string(),
                            })?;
                            if ann.kind.is_crdt() {
                                if let (Ok(local_bytes), Some(adapter)) = (
                                    self.fs.read(&unadopted.rel_path),
                                    self.registry.adapter_for(ann.kind),
                                ) {
                                    if adapter.validate(&local_bytes).is_ok() {
                                        let state = adapter.seed_empty(&ann.file_id, &local_bytes)?;
                                        self.db.upsert_crdt_doc(&CrdtDocRecord {
                                            file_id: ann.file_id.clone(),
                                            adapter_kind: adapter.kind().to_string(),
                                            live_state: state.clone(),
                                            last_written_state: state,
                                            last_written_hash: unadopted.hash.clone(),
                                        })?;
                                    }
                                }
                            }
                            return Ok(());
                        }

                        // Remote deleted this file while we were uninstalled and local was untouched:
                        // back up local copy into `.riddlenote/versions/` and respect the tombstone.
                        if self.fs.exists(&unadopted.rel_path) {
                            let ver_id = format!("rejoin-del-{}", Uuid::now_v7());
                            let _ = VersionStore::backup_existing_file(
                                &self.fs,
                                &self.db,
                                &self.clock,
                                &ann.file_id,
                                &unadopted.rel_path,
                                &ver_id,
                                DEFAULT_RETENTION_MS,
                            );
                        }
                        let _ = BaselineStore::remove(&self.fs, clean_path);
                        let seq = self.db.alloc_local_seq()?;
                        self.db.upsert_entry(&Entry {
                            file_id: ann.file_id.clone(),
                            parent_id: ann.parent_id.clone(),
                            name: ann.name.clone(),
                            rel_path: clean_path.to_string(),
                            kind: ann.kind,
                            hash: String::new(),
                            size: 0,
                            mtime_ns: ann.mtime_ns,
                            inode: None,
                            loc_vv: ann.loc_vv.clone(),
                            content_vv: ann.content_vv.clone(),
                            deleted: true,
                            local_seq: seq,
                            generation: 1,
                            last_writer: ann.last_writer.clone(),
                        })?;
                        return Ok(());
                    }

                    if unadopted.hash == ann.hash && !ann.hash.is_empty() {
                        // Identical bytes already on disk: adopt remote file_id + VVs silently
                        // with zero disk rewrite, zero blob download, and zero conflict copy.
                        let seq = self.db.alloc_local_seq()?;
                        self.db.upsert_entry(&Entry {
                            file_id: ann.file_id.clone(),
                            parent_id: ann.parent_id.clone(),
                            name: ann.name.clone(),
                            rel_path: clean_path.to_string(),
                            kind: ann.kind,
                            hash: unadopted.hash.clone(),
                            size: unadopted.size,
                            mtime_ns: unadopted.mtime_ns,
                            inode: unadopted.inode,
                            loc_vv: ann.loc_vv.clone(),
                            content_vv: ann.content_vv.clone(),
                            deleted: false,
                            local_seq: seq,
                            generation: 1,
                            last_writer: ann.last_writer.clone(),
                        })?;
                        if ann.kind.is_crdt() {
                            if let Some(state) = ann.crdt_state.as_ref() {
                                self.db.upsert_crdt_doc(&CrdtDocRecord {
                                    file_id: ann.file_id.clone(),
                                    adapter_kind: ann.kind.as_str().to_string(),
                                    live_state: state.clone(),
                                    last_written_state: state.clone(),
                                    last_written_hash: unadopted.hash.clone(),
                                })?;
                            }
                        }
                        let disk_bytes = if ann.kind.is_crdt() {
                            self.fs.read(clean_path).ok()
                        } else {
                            None
                        };
                        self.record_baseline(
                            clean_path,
                            &ann.file_id,
                            ann.kind,
                            &unadopted.hash,
                            disk_bytes.as_deref(),
                        );
                        return Ok(());
                    }

                    // Hashes differ on reinstall/re-join:
                    // - If `local_matches_baseline`: local disk is stale & untouched -> fall through
                    //   to `safe_write` to cleanly install remote without reverting remote edits.
                    // - If `.rdb` database: adopt `ann.file_id` keeping local bytes intact on disk so
                    //   the `DbFrontier`/`DbDeltaResponse` CRDT pass merges both sides' rows cleanly
                    //   with zero conflict copies.
                    // - If CRDT file WITH a saved baseline in `.riddlenote/baselines/`: 3-way merge
                    //   non-overlapping offline edits cleanly in place.
                    // - Otherwise (real content conflict without a common baseline, or binary file):
                    //   preserve the local copy under a deterministic `.sync-conflict-...` name so
                    //   both versions survive and sync back to peers, then install remote at `clean_path`.
                    if !local_matches_baseline && ann.kind == FileKind::Database {
                        let mut merged_vv = ann.content_vv.clone();
                        merged_vv.increment(replica_id);
                        let seq = self.db.alloc_local_seq()?;
                        self.db.upsert_entry(&Entry {
                            file_id: ann.file_id.clone(),
                            parent_id: ann.parent_id.clone(),
                            name: ann.name.clone(),
                            rel_path: clean_path.to_string(),
                            kind: FileKind::Database,
                            hash: unadopted.hash.clone(),
                            size: unadopted.size,
                            mtime_ns: unadopted.mtime_ns,
                            inode: unadopted.inode,
                            loc_vv: ann.loc_vv.clone(),
                            content_vv: merged_vv,
                            deleted: false,
                            local_seq: seq,
                            generation: 1,
                            last_writer: replica_id.to_string(),
                        })?;
                        return Ok(());
                    }

                    let has_baseline = baseline_opt.is_some();
                    if !local_matches_baseline && ann.kind.is_crdt() && has_baseline {
                        if let (Ok(local_bytes), Some(adapter)) = (
                            self.fs.read(&unadopted.rel_path),
                            self.registry.adapter_for(ann.kind),
                        ) {
                            let remote_bytes = self.resolve_incoming_bytes(ann, fetch_blob)?;
                            let base_bytes = baseline_opt.and_then(|(_, b)| b);
                            let merged_bytes_opt: Option<Vec<u8>> = match ann.kind {
                                FileKind::CrdtText => match (
                                    std::str::from_utf8(&local_bytes),
                                    std::str::from_utf8(&remote_bytes),
                                ) {
                                    (Ok(l_str), Ok(r_str)) => {
                                        let b_str = base_bytes
                                            .as_deref()
                                            .and_then(|b| std::str::from_utf8(b).ok())
                                            .unwrap_or("");
                                        Some(merge_text_three_way(b_str, l_str, r_str).into_bytes())
                                    }
                                    _ => None,
                                },
                                FileKind::CrdtJson => match (
                                    serde_json::from_slice::<serde_json::Value>(&local_bytes),
                                    serde_json::from_slice::<serde_json::Value>(&remote_bytes),
                                ) {
                                    (Ok(l_val), Ok(r_val)) => {
                                        let b_val = base_bytes.as_deref().and_then(|b| {
                                            serde_json::from_slice::<serde_json::Value>(b).ok()
                                        });
                                        let merged_val =
                                            merge_json_three_way(b_val.as_ref(), &l_val, &r_val);
                                        serde_json::to_vec_pretty(&merged_val).ok()
                                    }
                                    _ => None,
                                },
                                _ => None,
                            };

                            if let Some(merged_raw) = merged_bytes_opt {
                                if adapter.validate(&merged_raw).is_ok() {
                                    let ver_id = format!("rejoin-merge-{}", Uuid::now_v7());
                                    let _ = VersionStore::backup_existing_file(
                                        &self.fs,
                                        &self.db,
                                        &self.clock,
                                        &ann.file_id,
                                        &unadopted.rel_path,
                                        &ver_id,
                                        DEFAULT_RETENTION_MS,
                                    );
                                    let remote_state = match &ann.crdt_state {
                                        Some(s) => s.clone(),
                                        None => adapter.seed_empty(&ann.file_id, &remote_bytes)?,
                                    };
                                    let merged_state = adapter.apply_external_edit(
                                        &remote_state,
                                        &remote_state,
                                        fresh_external_client_id(),
                                        &merged_raw,
                                    )?;
                                    let canonical = adapter.export_canonical_bytes(&merged_state)?;
                                    let canonical_hash =
                                        hex::encode(blake3::hash(&canonical).as_bytes());
                                    let mut merged_content_vv = ann.content_vv.clone();
                                    let writer = if canonical_hash != ann.hash {
                                        merged_content_vv.increment(replica_id);
                                        replica_id.to_string()
                                    } else {
                                        ann.last_writer.clone()
                                    };

                                    safe_write(
                                        &self.fs,
                                        &self.db,
                                        &self.clock,
                                        SafeWriteRequest {
                                            file_id: ann.file_id.clone(),
                                            target_rel_path: clean_path.to_string(),
                                            bytes: canonical.clone(),
                                            expected_old_hash: None,
                                            kind: ann.kind,
                                            loc_vv: ann.loc_vv.clone(),
                                            content_vv: merged_content_vv,
                                            last_writer: writer,
                                        },
                                    )?;
                                    self.db.upsert_crdt_doc(&CrdtDocRecord {
                                        file_id: ann.file_id.clone(),
                                        adapter_kind: adapter.kind().to_string(),
                                        live_state: merged_state.clone(),
                                        last_written_state: merged_state,
                                        last_written_hash: canonical_hash.clone(),
                                    })?;
                                    self.record_baseline(
                                        clean_path,
                                        &ann.file_id,
                                        ann.kind,
                                        &canonical_hash,
                                        Some(&canonical),
                                    );
                                    return Ok(());
                                }
                            }
                        }
                    }
                    // Real content conflict with no common baseline (CRDT without baseline, or binary):
                    // preserve local bytes as a deterministic `.sync-conflict-...` copy so both versions
                    // survive and replicate to peers, then fall through to install remote at `clean_path`.
                    if !local_matches_baseline && ann.kind != FileKind::Database {
                        if let Ok(local_bytes) = self.fs.read(&unadopted.rel_path) {
                            let mtime_secs = (unadopted.mtime_ns / 1_000_000_000).max(0);
                            let conflict_name = deterministic_conflict_name(
                                &unadopted.name,
                                replica_id,
                                mtime_secs,
                            );
                            let conflict_rel = match clean_path.rsplit_once('/') {
                                Some((dir, _)) => format!("{dir}/{conflict_name}"),
                                None => conflict_name,
                            };
                            let conflict_id = deterministic_conflict_file_id(
                                &ann.file_id,
                                replica_id,
                                &unadopted.hash,
                            );
                            let mut cf_vv = VersionVector::default();
                            cf_vv.increment(replica_id);
                            let _ = safe_write(
                                &self.fs,
                                &self.db,
                                &self.clock,
                                SafeWriteRequest {
                                    file_id: conflict_id.clone(),
                                    target_rel_path: conflict_rel.clone(),
                                    bytes: local_bytes.clone(),
                                    expected_old_hash: None,
                                    kind: unadopted.kind,
                                    loc_vv: cf_vv.clone(),
                                    content_vv: cf_vv,
                                    last_writer: replica_id.to_string(),
                                },
                            );
                            if unadopted.kind.is_crdt() {
                                if let Some(adapter) = self.registry.adapter_for(unadopted.kind) {
                                    if adapter.validate(&local_bytes).is_ok() {
                                        if let Ok(state) = adapter.seed_empty(&conflict_id, &local_bytes) {
                                            let _ = self.db.upsert_crdt_doc(&CrdtDocRecord {
                                                file_id: conflict_id,
                                                adapter_kind: adapter.kind().to_string(),
                                                live_state: state.clone(),
                                                last_written_state: state,
                                                last_written_hash: unadopted.hash.clone(),
                                            });
                                        }
                                    }
                                }
                            }
                        }
                    }
                    // Fall through to `safe_write` to install the authoritative remote version at `clean_path`.
                }

                if ann.deleted {
                    let seq = self.db.alloc_local_seq()?;
                    self.db.upsert_entry(&Entry {
                        file_id: ann.file_id.clone(),
                        parent_id: ann.parent_id.clone(),
                        name: ann.name.clone(),
                        rel_path: clean_path.to_string(),
                        kind: ann.kind,
                        hash: String::new(),
                        size: 0,
                        mtime_ns: ann.mtime_ns,
                        inode: None,
                        loc_vv: ann.loc_vv.clone(),
                        content_vv: ann.content_vv.clone(),
                        deleted: true,
                        local_seq: seq,
                        generation: 1,
                        last_writer: ann.last_writer.clone(),
                    })?;
                    return Ok(());
                }

                let mut target_path = clean_path.to_string();
                let mut eff_loc_vv = ann.loc_vv.clone();
                if let Some(local_clash) = clash_target {
                    if ann.kind == FileKind::Database && local_clash.kind == FileKind::Database {
                        let canonical_id = if local_clash.file_id <= ann.file_id {
                            local_clash.file_id.clone()
                        } else {
                            ann.file_id.clone()
                        };
                        if canonical_id == local_clash.file_id {
                            let mut kept = local_clash;
                            kept.loc_vv.merge(&ann.loc_vv);
                            kept.content_vv.merge(&ann.content_vv);
                            kept.local_seq = self.db.alloc_local_seq()?;
                            self.db.upsert_entry(&kept)?;

                            let mut drop_vv = ann.content_vv.clone();
                            drop_vv.increment(replica_id);
                            let drop_seq = self.db.alloc_local_seq()?;
                            self.db.upsert_entry(&Entry {
                                file_id: ann.file_id.clone(),
                                parent_id: ann.parent_id.clone(),
                                name: ann.name.clone(),
                                rel_path: clean_path.to_string(),
                                kind: FileKind::Database,
                                hash: String::new(),
                                size: 0,
                                mtime_ns: ann.mtime_ns,
                                inode: None,
                                loc_vv: ann.loc_vv.clone(),
                                content_vv: drop_vv,
                                deleted: true,
                                local_seq: drop_seq,
                                generation: 1,
                                last_writer: replica_id.to_string(),
                            })?;
                        } else {
                            let mut merged_loc = local_clash.loc_vv.clone();
                            merged_loc.merge(&ann.loc_vv);
                            let mut merged_content = local_clash.content_vv.clone();
                            merged_content.merge(&ann.content_vv);
                            let mut retired = local_clash.clone();
                            retired.deleted = true;
                            retired.inode = None;
                            retired.content_vv.increment(replica_id);
                            retired.local_seq = self.db.alloc_local_seq()?;
                            self.db.upsert_entry(&retired)?;

                            let seq = self.db.alloc_local_seq()?;
                            self.db.upsert_entry(&Entry {
                                file_id: ann.file_id.clone(),
                                parent_id: ann.parent_id.clone(),
                                name: local_clash.name,
                                rel_path: local_clash.rel_path,
                                kind: FileKind::Database,
                                hash: local_clash.hash,
                                size: local_clash.size,
                                mtime_ns: local_clash.mtime_ns,
                                inode: local_clash.inode,
                                loc_vv: merged_loc,
                                content_vv: merged_content,
                                deleted: false,
                                local_seq: seq,
                                generation: 1,
                                last_writer: replica_id.to_string(),
                            })?;
                        }
                        return Ok(());
                    }
                    let temp_remote_entry = Entry {
                        file_id: ann.file_id.clone(),
                        parent_id: ann.parent_id.clone(),
                        name: ann.name.clone(),
                        rel_path: clean_path.to_string(),
                        kind: ann.kind,
                        hash: ann.hash.clone(),
                        size: ann.size,
                        mtime_ns: ann.mtime_ns,
                        inode: None,
                        loc_vv: ann.loc_vv.clone(),
                        content_vv: ann.content_vv.clone(),
                        deleted: false,
                        local_seq: 0,
                        generation: 1,
                        last_writer: ann.last_writer.clone(),
                    };
                    if let Some(res) = resolve_path_clash(&local_clash, &temp_remote_entry) {
                        match res {
                            PathClashResolution::UnifyIdentical {
                                canonical_file_id, ..
                            } => {
                                if canonical_file_id == local_clash.file_id {
                                    // Local keeps the canonical ID; publish tombstone for dropped remote ID.
                                    let mut kept = local_clash;
                                    kept.loc_vv.merge(&ann.loc_vv);
                                    kept.content_vv.merge(&ann.content_vv);
                                    kept.local_seq = self.db.alloc_local_seq()?;
                                    self.db.upsert_entry(&kept)?;

                                    let mut drop_vv = ann.content_vv.clone();
                                    drop_vv.increment(replica_id);
                                    let drop_seq = self.db.alloc_local_seq()?;
                                    self.db.upsert_entry(&Entry {
                                        file_id: ann.file_id.clone(),
                                        parent_id: ann.parent_id.clone(),
                                        name: ann.name.clone(),
                                        rel_path: clean_path.to_string(),
                                        kind: ann.kind,
                                        hash: String::new(),
                                        size: 0,
                                        mtime_ns: ann.mtime_ns,
                                        inode: None,
                                        loc_vv: ann.loc_vv.clone(),
                                        content_vv: drop_vv,
                                        deleted: true,
                                        local_seq: drop_seq,
                                        generation: 1,
                                        last_writer: replica_id.to_string(),
                                    })?;
                                    return Ok(());
                                } else {
                                    // Remote ID is canonical -> retire local ID and adopt remote ID.
                                    let mut retired = local_clash;
                                    retired.deleted = true;
                                    retired.inode = None;
                                    retired.content_vv.increment(replica_id);
                                    retired.local_seq = self.db.alloc_local_seq()?;
                                    self.db.upsert_entry(&retired)?;
                                }
                            }
                            PathClashResolution::SuffixLoser {
                                winner_file_id,
                                loser_new_name,
                                ..
                            } => {
                                let parent_prefix = clean_path
                                    .rsplit_once('/')
                                    .map(|(p, _)| format!("{p}/"))
                                    .unwrap_or_default();
                                if winner_file_id == ann.file_id {
                                    // Move local loser out of the way and bump its loc_vv so peers learn.
                                    let loser_path = format!("{parent_prefix}{loser_new_name}");
                                    if self.fs.exists(&local_clash.rel_path) {
                                        self.fs.rename_replace(&local_clash.rel_path, &loser_path)?;
                                    }
                                    let mut moved_local = local_clash;
                                    moved_local.rel_path = loser_path;
                                    moved_local.name = loser_new_name;
                                    moved_local.loc_vv.increment(replica_id);
                                    moved_local.local_seq = self.db.alloc_local_seq()?;
                                    moved_local.generation += 1;
                                    self.db.upsert_entry(&moved_local)?;
                                } else {
                                    // Remote lost -> install at suffixed path and bump loc_vv so remote converges.
                                    target_path = format!("{parent_prefix}{loser_new_name}");
                                    eff_loc_vv.increment(replica_id);
                                }
                            }
                        }
                    }
                }

                let bytes = self.resolve_incoming_bytes(ann, fetch_blob)?;
                let bytes_hash = hex::encode(blake3::hash(&bytes).as_bytes());
                safe_write(
                    &self.fs,
                    &self.db,
                    &self.clock,
                    SafeWriteRequest {
                        file_id: ann.file_id.clone(),
                        target_rel_path: target_path.clone(),
                        bytes: bytes.clone(),
                        expected_old_hash: None,
                        kind: ann.kind,
                        loc_vv: eff_loc_vv,
                        content_vv: ann.content_vv.clone(),
                        last_writer: ann.last_writer.clone(),
                    },
                )?;
                if ann.kind.is_crdt() {
                    if let Some(state) = &ann.crdt_state {
                        self.db.upsert_crdt_doc(&CrdtDocRecord {
                            file_id: ann.file_id.clone(),
                            adapter_kind: ann.kind.as_str().to_string(),
                            live_state: state.clone(),
                            last_written_state: state.clone(),
                            last_written_hash: bytes_hash.clone(),
                        })?;
                    }
                }
                self.record_baseline(&target_path, &ann.file_id, ann.kind, &bytes_hash, Some(&bytes));
            }
            Some(mut local) => {
                let resolution =
                    resolve_entry_pair(&local, &remote, self.require_delete_approval);

                // Apply location change first if remote won location.
                let mut active_path = local.rel_path.clone();
                let mut merged_loc = local.loc_vv.clone();
                merged_loc.merge(&remote.loc_vv);
                let mut loc_changed = false;

                match resolution.location {
                    LocationResolution::TakeRemote
                    | LocationResolution::ConcurrentRenameWinner {
                        winner: Side::Remote,
                    } => {
                        if active_path != clean_path && !local.deleted {
                            if self.fs.exists(&active_path) && !self.fs.exists(clean_path) {
                                self.fs.rename_no_replace(&active_path, clean_path)?;
                            }
                            active_path = clean_path.to_string();
                            loc_changed = true;
                        }
                    }
                    _ => {}
                }

                // Apply content resolution.
                let mut merged_content = local.content_vv.clone();
                merged_content.merge(&remote.content_vv);

                // Live `.rdb` databases sync row-by-row via `db_transport` (`DbFrontier`/`DbOps`),
                // never by raw file overwrite or `.sync-conflict-*.rdb` copies.
                if local.kind == FileKind::Database
                    && remote.kind == FileKind::Database
                    && !local.deleted
                    && !remote.deleted
                {
                    let vv_changed =
                        local.content_vv != merged_content || local.loc_vv != merged_loc;
                    if loc_changed || vv_changed {
                        local.rel_path = active_path.clone();
                        local.name = active_path
                            .rsplit('/')
                            .next()
                            .unwrap_or(&active_path)
                            .to_string();
                        local.loc_vv = merged_loc;
                        local.content_vv = merged_content;
                        if loc_changed {
                            local.local_seq = self.db.alloc_local_seq()?;
                        }
                        local.generation += 1;
                        self.db.upsert_entry(&local)?;
                    }
                    return Ok(());
                }

                match resolution.content {
                    ContentResolution::NoChange | ContentResolution::KeepLocal => {
                        let vv_merged = matches!(resolution.content, ContentResolution::NoChange)
                            && (local.content_vv != merged_content || local.loc_vv != merged_loc);
                        if loc_changed || vv_merged {
                            local.rel_path = active_path.clone();
                            local.name = active_path
                                .rsplit('/')
                                .next()
                                .unwrap_or(&active_path)
                                .to_string();
                            local.loc_vv = merged_loc;
                            if vv_merged {
                                local.content_vv = merged_content;
                            }
                            local.local_seq = self.db.alloc_local_seq()?;
                            local.generation += 1;
                            self.db.upsert_entry(&local)?;
                            if vv_merged && !local.deleted && !local.hash.is_empty() {
                                let disk = if local.kind.is_crdt() {
                                    self.fs.read(&active_path).ok()
                                } else {
                                    None
                                };
                                self.record_baseline(
                                    &active_path,
                                    &local.file_id,
                                    local.kind,
                                    &local.hash,
                                    disk.as_deref(),
                                );
                            }
                        }
                    }
                    ContentResolution::DeleteNeedsApproval => {
                        self.db.insert_pending(&PendingItem {
                            id: format!("del-approval-{}", local.file_id),
                            kind: PendingKind::DeleteApproval,
                            file_id: local.file_id.clone(),
                            peer_id: Some(from_peer.to_string()),
                            payload_json: serde_json::json!({
                                "relPath": local.rel_path,
                                "remoteContentVv": remote.content_vv,
                            })
                            .to_string(),
                            created_at_ms: self.clock.now_ms(),
                        })?;
                    }
                    ContentResolution::TakeRemote => {
                        if remote.deleted {
                            if !local.deleted && self.fs.exists(&active_path) {
                                let vid = Uuid::now_v7().to_string();
                                VersionStore::backup_existing_file(
                                    &self.fs,
                                    &self.db,
                                    &self.clock,
                                    &local.file_id,
                                    &active_path,
                                    &vid,
                                    DEFAULT_RETENTION_MS,
                                )?;
                            }
                            local.deleted = true;
                            local.inode = None;
                            local.hash.clear();
                            local.size = 0;
                            local.loc_vv = merged_loc;
                            local.content_vv = merged_content;
                            local.local_seq = self.db.alloc_local_seq()?;
                            local.generation += 1;
                            local.last_writer = remote.last_writer;
                            self.db.upsert_entry(&local)?;
                            let _ = BaselineStore::remove(&self.fs, &active_path);
                        } else {
                            let bytes = self.resolve_incoming_bytes(ann, fetch_blob)?;
                            let (write_path, loc_bumped) = if local.deleted {
                                self.clear_path_clash_for_live_path(
                                    replica_id,
                                    &local.file_id,
                                    &active_path,
                                    &remote.name,
                                    remote.kind,
                                    &remote.hash,
                                    remote.size,
                                    remote.mtime_ns,
                                    &merged_loc,
                                    &merged_content,
                                    &remote.last_writer,
                                )?
                            } else {
                                (active_path.clone(), false)
                            };
                            if loc_bumped {
                                merged_loc.increment(replica_id);
                            }
                            let bytes_hash = hex::encode(blake3::hash(&bytes).as_bytes());
                            safe_write(
                                &self.fs,
                                &self.db,
                                &self.clock,
                                SafeWriteRequest {
                                    file_id: local.file_id.clone(),
                                    target_rel_path: write_path.clone(),
                                    bytes: bytes.clone(),
                                    expected_old_hash: if local.deleted {
                                        None
                                    } else {
                                        Some(local.hash.clone())
                                    },
                                    kind: remote.kind,
                                    loc_vv: merged_loc,
                                    content_vv: merged_content,
                                    last_writer: remote.last_writer,
                                },
                            )?;
                            if remote.kind.is_crdt() {
                                if let Some(state) = &ann.crdt_state {
                                    self.db.upsert_crdt_doc(&CrdtDocRecord {
                                        file_id: local.file_id.clone(),
                                        adapter_kind: remote.kind.as_str().to_string(),
                                        live_state: state.clone(),
                                        last_written_state: state.clone(),
                                        last_written_hash: bytes_hash.clone(),
                                    })?;
                                }
                            }
                            self.record_baseline(
                                &write_path,
                                &local.file_id,
                                remote.kind,
                                &bytes_hash,
                                Some(&bytes),
                            );
                        }
                    }
                    ContentResolution::MergeCrdt => {
                        let Some(adapter) = self.registry.adapter_for(local.kind) else {
                            return Ok(());
                        };
                        let local_state = match self.db.get_crdt_doc(&local.file_id)? {
                            Some(d) => d.live_state,
                            None => {
                                let disk = self.fs.read(&active_path)?;
                                adapter.seed_empty(&local.file_id, &disk)?
                            }
                        };
                        let remote_state = match &ann.crdt_state {
                            Some(s) => s.clone(),
                            None => {
                                let rb = self.resolve_incoming_bytes(ann, fetch_blob)?;
                                adapter.seed_empty(&local.file_id, &rb)?
                            }
                        };
                        let local_bytes_opt = self.fs.read(&active_path).ok();
                        let remote_bytes_opt = adapter.export_canonical_bytes(&remote_state).ok();

                        // Fast path: identical content bytes with concurrent VVs — never re-merge
                        // CRDT states or rewrite disk (prevents Yjs T+T duplication & ping-pong).
                        if let (Some(lb), Some(rb)) = (&local_bytes_opt, &remote_bytes_opt) {
                            if lb == rb {
                                let canonical_state =
                                    if (local.last_writer.as_str(), local.hash.as_str())
                                        <= (remote.last_writer.as_str(), remote.hash.as_str())
                                    {
                                        local_state
                                    } else {
                                        remote_state
                                    };
                                let canonical_hash = hex::encode(blake3::hash(lb).as_bytes());
                                local.rel_path = active_path.clone();
                                local.name = active_path
                                    .rsplit('/')
                                    .next()
                                    .unwrap_or(&active_path)
                                    .to_string();
                                local.hash = canonical_hash.clone();
                                local.loc_vv = merged_loc;
                                local.content_vv = merged_content;
                                if loc_changed {
                                    local.local_seq = self.db.alloc_local_seq()?;
                                }
                                local.generation += 1;
                                self.db.upsert_entry(&local)?;
                                self.db.upsert_crdt_doc(&CrdtDocRecord {
                                    file_id: local.file_id.clone(),
                                    adapter_kind: adapter.kind().to_string(),
                                    live_state: canonical_state.clone(),
                                    last_written_state: canonical_state,
                                    last_written_hash: canonical_hash.clone(),
                                })?;
                                self.record_baseline(
                                    &active_path,
                                    &local.file_id,
                                    local.kind,
                                    &canonical_hash,
                                    Some(lb),
                                );
                                return Ok(());
                            }
                        }

                        // If both sides independently autosaved overlapping edits, a line-level
                        // 3-way merge against `.riddlenote/baselines/` (or LCS merge when no
                        // baseline exists yet) prevents Yjs from concatenating both full texts.
                        let baseline_bytes = BaselineStore::lookup(&self.fs, &active_path)
                            .and_then(|(_, b)| b);
                        let merged_state = match (local.kind, local_bytes_opt, remote_bytes_opt, baseline_bytes) {
                            (FileKind::CrdtText, Some(lb), Some(rb), Some(bb)) => {
                                if let (Ok(ls), Ok(rs), Ok(bs)) = (
                                    std::str::from_utf8(&lb),
                                    std::str::from_utf8(&rb),
                                    std::str::from_utf8(&bb),
                                ) {
                                    let (first_s, second_s, anchor) =
                                        if (local.last_writer.as_str(), local.hash.as_str())
                                            <= (remote.last_writer.as_str(), remote.hash.as_str())
                                        {
                                            (ls, rs, &local_state)
                                        } else {
                                            (rs, ls, &remote_state)
                                        };
                                    let merged_str = merge_text_three_way(bs, first_s, second_s);
                                    adapter.apply_external_edit(
                                        anchor,
                                        anchor,
                                        fresh_external_client_id(),
                                        merged_str.as_bytes(),
                                    )?
                                } else {
                                    adapter.merge_states(&local_state, &remote_state)?
                                }
                            }
                            (FileKind::CrdtText, Some(lb), Some(rb), None) => {
                                if let (Ok(ls), Ok(rs)) = (
                                    std::str::from_utf8(&lb),
                                    std::str::from_utf8(&rb),
                                ) {
                                    let (first_s, second_s, anchor) =
                                        if (local.last_writer.as_str(), local.hash.as_str())
                                            <= (remote.last_writer.as_str(), remote.hash.as_str())
                                        {
                                            (ls, rs, &local_state)
                                        } else {
                                            (rs, ls, &remote_state)
                                        };
                                    let merged_str = merge_text_without_baseline(first_s, second_s);
                                    adapter.apply_external_edit(
                                        anchor,
                                        anchor,
                                        fresh_external_client_id(),
                                        merged_str.as_bytes(),
                                    )?
                                } else {
                                    adapter.merge_states(&local_state, &remote_state)?
                                }
                            }
                            _ => adapter.merge_states(&local_state, &remote_state)?,
                        };
                        let merged_bytes = adapter.export_canonical_bytes(&merged_state)?;
                        let merged_hash = hex::encode(blake3::hash(&merged_bytes).as_bytes());

                        safe_write(
                            &self.fs,
                            &self.db,
                            &self.clock,
                            SafeWriteRequest {
                                file_id: local.file_id.clone(),
                                target_rel_path: active_path.clone(),
                                bytes: merged_bytes.clone(),
                                expected_old_hash: Some(local.hash.clone()),
                                kind: local.kind,
                                loc_vv: merged_loc,
                                content_vv: merged_content,
                                last_writer: replica_id.to_string(),
                            },
                        )?;
                        self.db.upsert_crdt_doc(&CrdtDocRecord {
                            file_id: local.file_id.clone(),
                            adapter_kind: adapter.kind().to_string(),
                            live_state: merged_state.clone(),
                            last_written_state: merged_state,
                            last_written_hash: merged_hash.clone(),
                        })?;
                        self.record_baseline(
                            &active_path,
                            &local.file_id,
                            local.kind,
                            &merged_hash,
                            Some(&merged_bytes),
                        );
                    }
                    ContentResolution::BinaryConflict {
                        winner,
                        conflict_file_id,
                        conflict_name,
                    } => {
                        let parent_prefix = active_path
                            .rsplit_once('/')
                            .map(|(p, _)| format!("{p}/"))
                            .unwrap_or_default();
                        let conflict_path = format!("{parent_prefix}{conflict_name}");
                        let remote_bytes = self.resolve_incoming_bytes(ann, fetch_blob)?;

                        match winner {
                            Side::Local => {
                                // Keep local at canonical path with merged VV; write remote as deterministic conflict copy.
                                local.loc_vv = merged_loc.clone();
                                local.content_vv = merged_content.clone();
                                local.local_seq = self.db.alloc_local_seq()?;
                                local.generation += 1;
                                self.db.upsert_entry(&local)?;

                                if self.db.get_entry(&conflict_file_id)?.is_none() {
                                    safe_write(
                                        &self.fs,
                                        &self.db,
                                        &self.clock,
                                        SafeWriteRequest {
                                            file_id: conflict_file_id,
                                            target_rel_path: conflict_path,
                                            bytes: remote_bytes,
                                            expected_old_hash: None,
                                            kind: remote.kind,
                                            loc_vv: merged_loc,
                                            content_vv: merged_content,
                                            last_writer: remote.last_writer,
                                        },
                                    )?;
                                }
                            }
                            Side::Remote => {
                                let local_bytes = self.fs.read(&active_path)?;
                                // Install remote winner at canonical path.
                                safe_write(
                                    &self.fs,
                                    &self.db,
                                    &self.clock,
                                    SafeWriteRequest {
                                        file_id: local.file_id.clone(),
                                        target_rel_path: active_path,
                                        bytes: remote_bytes,
                                        expected_old_hash: Some(local.hash.clone()),
                                        kind: remote.kind,
                                        loc_vv: merged_loc.clone(),
                                        content_vv: merged_content.clone(),
                                        last_writer: remote.last_writer,
                                    },
                                )?;
                                // Write local loser as deterministic conflict copy.
                                if self.db.get_entry(&conflict_file_id)?.is_none() {
                                    safe_write(
                                        &self.fs,
                                        &self.db,
                                        &self.clock,
                                        SafeWriteRequest {
                                            file_id: conflict_file_id,
                                            target_rel_path: conflict_path,
                                            bytes: local_bytes,
                                            expected_old_hash: None,
                                            kind: local.kind,
                                            loc_vv: merged_loc,
                                            content_vv: merged_content,
                                            last_writer: local.last_writer,
                                        },
                                    )?;
                                }
                            }
                        }
                    }
                    ContentResolution::EditBeatsDelete { winner } => match winner {
                        Side::Local => {
                            // Local edit beats remote delete -> merge VV and bump local seq so remote restores it.
                            merged_content.increment(replica_id);
                            local.content_vv = merged_content;
                            local.loc_vv = merged_loc;
                            local.local_seq = self.db.alloc_local_seq()?;
                            local.generation += 1;
                            self.db.upsert_entry(&local)?;
                        }
                        Side::Remote => {
                            // Remote edit beats local delete -> clear any live path clash, then restore remote file + CRDT state.
                            let bytes = self.resolve_incoming_bytes(ann, fetch_blob)?;
                            let (write_path, loc_bumped) = self.clear_path_clash_for_live_path(
                                replica_id,
                                &local.file_id,
                                &active_path,
                                &remote.name,
                                remote.kind,
                                &remote.hash,
                                remote.size,
                                remote.mtime_ns,
                                &merged_loc,
                                &merged_content,
                                &remote.last_writer,
                            )?;
                            if loc_bumped {
                                merged_loc.increment(replica_id);
                            }
                            safe_write(
                                &self.fs,
                                &self.db,
                                &self.clock,
                                SafeWriteRequest {
                                    file_id: local.file_id.clone(),
                                    target_rel_path: write_path,
                                    bytes: bytes.clone(),
                                    expected_old_hash: None,
                                    kind: remote.kind,
                                    loc_vv: merged_loc,
                                    content_vv: merged_content,
                                    last_writer: remote.last_writer,
                                },
                            )?;
                            if remote.kind.is_crdt() {
                                if let Some(state) = &ann.crdt_state {
                                    self.db.upsert_crdt_doc(&CrdtDocRecord {
                                        file_id: local.file_id.clone(),
                                        adapter_kind: remote.kind.as_str().to_string(),
                                        live_state: state.clone(),
                                        last_written_state: state.clone(),
                                        last_written_hash: hex::encode(
                                            blake3::hash(&bytes).as_bytes(),
                                        ),
                                    })?;
                                }
                            }
                        }
                    },
                }
            }
        }
        Ok(())
    }

    /// Ensure no OTHER live entry occupies `casefold_key(desired_path)` before
    /// restoring or moving `entry_id` there. Returns `(actual_path, loc_vv_bumped)`.
    fn clear_path_clash_for_live_path(
        &mut self,
        replica_id: &str,
        incoming_id: &str,
        desired_path: &str,
        incoming_name: &str,
        incoming_kind: crate::types::FileKind,
        incoming_hash: &str,
        incoming_size: u64,
        incoming_mtime_ns: i64,
        incoming_loc_vv: &VersionVector,
        incoming_content_vv: &VersionVector,
        incoming_last_writer: &str,
    ) -> SyncResult<(String, bool)> {
        let Some(other) = self.db.list_live_entries()?.into_iter().find(|e| {
            e.file_id != incoming_id && casefold_key(&e.rel_path) == casefold_key(desired_path)
        }) else {
            return Ok((desired_path.to_string(), false));
        };

        let temp_incoming = Entry {
            file_id: incoming_id.to_string(),
            parent_id: String::new(),
            name: incoming_name.to_string(),
            rel_path: desired_path.to_string(),
            kind: incoming_kind,
            hash: incoming_hash.to_string(),
            size: incoming_size,
            mtime_ns: incoming_mtime_ns,
            inode: None,
            loc_vv: incoming_loc_vv.clone(),
            content_vv: incoming_content_vv.clone(),
            deleted: false,
            local_seq: 0,
            generation: 1,
            last_writer: incoming_last_writer.to_string(),
        };

        let Some(res) = resolve_path_clash(&other, &temp_incoming) else {
            return Ok((desired_path.to_string(), false));
        };

        let parent_prefix = desired_path
            .rsplit_once('/')
            .map(|(p, _)| format!("{p}/"))
            .unwrap_or_default();

        match res {
            PathClashResolution::UnifyIdentical {
                canonical_file_id, ..
            } => {
                if canonical_file_id == incoming_id {
                    let mut retired = other;
                    retired.deleted = true;
                    retired.inode = None;
                    retired.content_vv.increment(replica_id);
                    retired.local_seq = self.db.alloc_local_seq()?;
                    retired.generation += 1;
                    self.db.upsert_entry(&retired)?;
                    Ok((desired_path.to_string(), false))
                } else {
                    // Move incoming to a conflict suffix so both IDs remain disjoint on disk.
                    let loser_name = crate::paths::deterministic_conflict_name(
                        incoming_name,
                        incoming_last_writer,
                        incoming_mtime_ns / 1_000_000_000,
                    );
                    Ok((format!("{parent_prefix}{loser_name}"), true))
                }
            }
            PathClashResolution::SuffixLoser {
                winner_file_id,
                loser_new_name,
                ..
            } => {
                if winner_file_id == incoming_id {
                    let loser_path = format!("{parent_prefix}{loser_new_name}");
                    if self.fs.exists(&other.rel_path) {
                        self.fs.rename_replace(&other.rel_path, &loser_path)?;
                    }
                    let mut moved_other = other;
                    moved_other.rel_path = loser_path;
                    moved_other.name = loser_new_name;
                    moved_other.loc_vv.increment(replica_id);
                    moved_other.local_seq = self.db.alloc_local_seq()?;
                    moved_other.generation += 1;
                    self.db.upsert_entry(&moved_other)?;
                    Ok((desired_path.to_string(), false))
                } else {
                    Ok((format!("{parent_prefix}{loser_new_name}"), true))
                }
            }
        }
    }

    fn resolve_incoming_bytes<B>(
        &self,
        ann: &IndexAnnouncement,
        fetch_blob: &B,
    ) -> SyncResult<Vec<u8>>
    where
        B: Fn(&str) -> Option<Vec<u8>>,
    {
        if ann.kind.is_crdt() {
            if let (Some(state), Some(adapter)) =
                (&ann.crdt_state, self.registry.adapter_for(ann.kind))
            {
                return adapter.export_canonical_bytes(state);
            }
        }
        fetch_blob(&ann.hash)
            .ok_or_else(|| SyncError::Io(format!("missing blob for hash {}", ann.hash)))
    }

    /// Remove stale `DeleteApproval` items for files that are already deleted
    /// or no longer exist on disk (e.g., legacy migrated tombstones).
    fn prune_stale_delete_approvals(&self) -> SyncResult<()> {
        let items = self.db.list_pending()?;
        for item in items {
            if item.kind != PendingKind::DeleteApproval {
                continue;
            }
            let still_live_on_disk = match self.db.get_entry(&item.file_id)? {
                Some(entry) => !entry.deleted && self.fs.exists(&entry.rel_path),
                None => false,
            };
            if !still_live_on_disk {
                self.db.delete_pending(&item.id)?;
            }
        }
        Ok(())
    }

    /// Approve a pending incoming delete for `file_id`: backs up to version store and deletes.
    pub fn approve_delete(&mut self, file_id: &str) -> SyncResult<()> {
        let items: Vec<PendingItem> = self
            .db
            .list_pending_for_file(file_id)?
            .into_iter()
            .filter(|p| p.kind == PendingKind::DeleteApproval)
            .collect();
        let Some(item) = items.first() else {
            return Ok(());
        };
        let payload: serde_json::Value =
            serde_json::from_str(&item.payload_json).unwrap_or(serde_json::Value::Null);
        let remote_vv: VersionVector = serde_json::from_value(payload["remoteContentVv"].clone())
            .unwrap_or_default();

        if let Some(mut local) = self.db.get_entry(file_id)? {
            if !local.deleted && self.fs.exists(&local.rel_path) {
                let vid = Uuid::now_v7().to_string();
                VersionStore::backup_existing_file(
                    &self.fs,
                    &self.db,
                    &self.clock,
                    file_id,
                    &local.rel_path,
                    &vid,
                    DEFAULT_RETENTION_MS,
                )?;
                let _ = self.fs.remove_file(&local.rel_path);
            }
            local.deleted = true;
            local.inode = None;
            local.hash.clear();
            local.size = 0;
            local.content_vv.merge(&remote_vv);
            local.local_seq = self.db.alloc_local_seq()?;
            local.generation += 1;
            self.db.upsert_entry(&local)?;
        }
        for p in &items {
            self.db.delete_pending(&p.id)?;
        }
        Ok(())
    }

    /// Reject a pending incoming delete for `file_id`: publishes a strictly newer
    /// live version so every peer restores the file instead of spinning.
    pub fn reject_delete(&mut self, file_id: &str) -> SyncResult<Option<VersionVector>> {
        let items: Vec<PendingItem> = self
            .db
            .list_pending_for_file(file_id)?
            .into_iter()
            .filter(|p| p.kind == PendingKind::DeleteApproval)
            .collect();
        let Some(item) = items.first() else {
            return Ok(None);
        };
        let payload: serde_json::Value =
            serde_json::from_str(&item.payload_json).unwrap_or(serde_json::Value::Null);
        let remote_vv: VersionVector = serde_json::from_value(payload["remoteContentVv"].clone())
            .unwrap_or_default();
        let meta = self.db.get_meta()?;

        let mut restored = None;
        if let Some(mut local) = self.db.get_entry(file_id)? {
            if !local.deleted && self.fs.exists(&local.rel_path) {
                let next_vv = reject_delete_version(&local.content_vv, &remote_vv, &meta.replica_id);
                local.content_vv = next_vv.clone();
                local.deleted = false;
                local.local_seq = self.db.alloc_local_seq()?;
                local.generation += 1;
                local.last_writer = meta.replica_id;
                self.db.upsert_entry(&local)?;
                restored = Some(next_vv);
            }
        }
        for p in &items {
            self.db.delete_pending(&p.id)?;
        }
        Ok(restored)
    }
}
