use uuid::Uuid;

use crate::index::IndexDb;
use crate::paths::validate_rel_path;
use crate::traits::{Clock, Fs};
use crate::types::{Entry, FileKind, JournalOp, JournalPhase, VersionRecord, VersionVector};
use crate::versions::{VersionStore, DEFAULT_RETENTION_MS};
use crate::{SyncError, SyncResult};

#[derive(Debug, Clone)]
pub struct SafeWriteRequest {
    pub file_id: String,
    pub target_rel_path: String,
    pub bytes: Vec<u8>,
    pub expected_old_hash: Option<String>,
    pub kind: FileKind,
    pub loc_vv: VersionVector,
    pub content_vv: VersionVector,
    pub last_writer: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WriteOutcome {
    Committed {
        entry: Entry,
        backed_up: Option<VersionRecord>,
    },
    /// The file on disk changed between planning and swap. The new remote
    /// content is installed at `target_rel_path`, and the unexpected local bytes
    /// are preserved safely in `backed_up` + `unexpected_old_bytes` for CRDT
    /// merge or deterministic conflict-copy creation.
    ConcurrentLocalEdit {
        entry: Entry,
        backed_up: VersionRecord,
        unexpected_old_bytes: Vec<u8>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecoveryAction {
    AbortedPrepared { op_id: String },
    RolledForwardFromBackup { op_id: String, target: String },
    RestoredBackup { op_id: String, target: String },
    FinalizedSwapped { op_id: String, target: String },
}

/// 6-step crash-safe writer:
/// 1. Write payload into `.riddlenote/tmp/<op_id>.tmp` & verify BLAKE3 hash.
/// 2. Journal `Prepared` intent in `index.db`.
/// 3. Move current target (if any) into `.riddlenote/versions/` & journal `BackedUp`.
/// 4. Rename tmp into target without replacing anything & journal `Swapped`.
/// 5. Check backed-up hash against `expected_old_hash` (detect mid-flight local edits).
/// 6. Commit `entries` in `index.db` and remove journal row.
pub fn safe_write(
    fs: &dyn Fs,
    db: &IndexDb,
    clock: &dyn Clock,
    req: SafeWriteRequest,
) -> SyncResult<WriteOutcome> {
    let target = validate_rel_path(&req.target_rel_path)?;
    let op_id = Uuid::now_v7().to_string();
    let tmp_rel = format!(".riddlenote/tmp/{op_id}.tmp");
    let new_hash = hex::encode(blake3::hash(&req.bytes).as_bytes());
    let new_size = req.bytes.len() as u64;

    // Step 1: Write to tmp & verify hash.
    fs.mkdir_all(".riddlenote/tmp")?;
    fs.write_bytes(&tmp_rel, &req.bytes)?;
    let verify_bytes = fs.read(&tmp_rel)?;
    let actual_hash = hex::encode(blake3::hash(&verify_bytes).as_bytes());
    if actual_hash != new_hash {
        let _ = fs.remove_file(&tmp_rel);
        return Err(SyncError::HashMismatch {
            expected: new_hash,
            actual: actual_hash,
        });
    }
    fs.crash_point("writer_after_step_1_tmp")?;

    // Step 2: Journal intent before touching target.
    let mut jop = JournalOp {
        op_id: op_id.clone(),
        phase: JournalPhase::Prepared,
        file_id: req.file_id.clone(),
        target_rel_path: target.clone(),
        tmp_rel_path: tmp_rel.clone(),
        version_id: None,
        expected_old_hash: req.expected_old_hash.clone(),
        new_hash: new_hash.clone(),
        new_size,
    };
    db.upsert_journal(&jop)?;
    fs.crash_point("writer_after_step_2_journaled")?;

    // Step 3: Move existing target into version store.
    let backed_up = if fs.exists(&target) {
        let version_id = Uuid::now_v7().to_string();
        let rec = VersionStore::backup_existing_file(
            fs,
            db,
            clock,
            &req.file_id,
            &target,
            &version_id,
            DEFAULT_RETENTION_MS,
        )?;
        jop.phase = JournalPhase::BackedUp;
        jop.version_id = Some(version_id);
        db.upsert_journal(&jop)?;
        Some(rec)
    } else {
        None
    };
    fs.crash_point("writer_after_step_3_backed_up")?;

    // Step 4: Rename tmp into target without clobbering anything.
    fs.rename_no_replace(&tmp_rel, &target)?;
    jop.phase = JournalPhase::Swapped;
    db.upsert_journal(&jop)?;
    fs.crash_point("writer_after_step_4_swapped")?;

    // Step 5: Verify backed-up file matched what we expected.
    let concurrent_bytes = match (&backed_up, &req.expected_old_hash) {
        (Some(rec), Some(expected)) if &rec.hash != expected => {
            Some(VersionStore::read_version_bytes(fs, &rec.version_id)?)
        }
        (Some(rec), None) => Some(VersionStore::read_version_bytes(fs, &rec.version_id)?),
        _ => None,
    };
    fs.crash_point("writer_after_step_5_verified")?;

    // Step 6: Commit entry in index.db and clear journal.
    let stat = fs.stat(&target)?.ok_or_else(|| {
        SyncError::Io(format!("target vanished immediately after swap: {target}"))
    })?;
    let seq = db.alloc_local_seq()?;
    let prev_gen = db
        .get_entry(&req.file_id)?
        .map(|e| e.generation)
        .unwrap_or(0);
    let name = target.rsplit('/').next().unwrap_or(&target).to_string();
    let entry = Entry {
        file_id: req.file_id,
        parent_id: String::new(),
        name,
        rel_path: target,
        kind: req.kind,
        hash: new_hash,
        size: new_size,
        mtime_ns: stat.mtime_ns,
        inode: stat.inode,
        loc_vv: req.loc_vv,
        content_vv: req.content_vv,
        deleted: false,
        local_seq: seq,
        generation: prev_gen + 1,
        last_writer: req.last_writer,
    };
    db.upsert_entry(&entry)?;
    db.delete_journal(&op_id)?;
    fs.crash_point("writer_after_step_6_committed")?;

    if let (Some(rec), Some(unexpected_old_bytes)) = (backed_up.clone(), concurrent_bytes) {
        Ok(WriteOutcome::ConcurrentLocalEdit {
            entry,
            backed_up: rec,
            unexpected_old_bytes,
        })
    } else {
        Ok(WriteOutcome::Committed { entry, backed_up })
    }
}

/// Recover any incomplete journal entries on startup before scanning or networking.
/// Guarantees zero data loss after a crash at any step 1..=6.
pub fn recover_journal(fs: &dyn Fs, db: &IndexDb) -> SyncResult<Vec<RecoveryAction>> {
    let ops = db.list_journal()?;
    let mut actions = Vec::new();

    for op in ops {
        match op.phase {
            JournalPhase::Prepared => {
                // Target was never modified; clean up temp file and drop journal row.
                let _ = fs.remove_file(&op.tmp_rel_path);
                db.delete_journal(&op.op_id)?;
                actions.push(RecoveryAction::AbortedPrepared { op_id: op.op_id });
            }
            JournalPhase::BackedUp => {
                // Old target is safely in version store; check whether tmp is intact.
                let tmp_valid = fs
                    .read(&op.tmp_rel_path)
                    .map(|b| hex::encode(blake3::hash(&b).as_bytes()) == op.new_hash)
                    .unwrap_or(false);

                if !fs.exists(&op.target_rel_path) && tmp_valid {
                    fs.rename_no_replace(&op.tmp_rel_path, &op.target_rel_path)?;
                    db.delete_journal(&op.op_id)?;
                    actions.push(RecoveryAction::RolledForwardFromBackup {
                        op_id: op.op_id,
                        target: op.target_rel_path,
                    });
                } else if !fs.exists(&op.target_rel_path) {
                    // Tmp missing/corrupt -> restore old file from version store.
                    if let Some(vid) = &op.version_id {
                        let blob = VersionStore::blob_rel_path(vid);
                        if fs.exists(&blob) {
                            fs.rename_no_replace(&blob, &op.target_rel_path)?;
                        }
                    }
                    let _ = fs.remove_file(&op.tmp_rel_path);
                    db.delete_journal(&op.op_id)?;
                    actions.push(RecoveryAction::RestoredBackup {
                        op_id: op.op_id,
                        target: op.target_rel_path,
                    });
                } else {
                    // Target already exists; remove leftover tmp and let startup scan reconcile.
                    let _ = fs.remove_file(&op.tmp_rel_path);
                    db.delete_journal(&op.op_id)?;
                    actions.push(RecoveryAction::FinalizedSwapped {
                        op_id: op.op_id,
                        target: op.target_rel_path,
                    });
                }
            }
            JournalPhase::Swapped => {
                // Target already holds the new file; clean any leftover tmp and clear journal.
                let _ = fs.remove_file(&op.tmp_rel_path);
                db.delete_journal(&op.op_id)?;
                actions.push(RecoveryAction::FinalizedSwapped {
                    op_id: op.op_id,
                    target: op.target_rel_path,
                });
            }
        }
    }

    Ok(actions)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::traits::{SimClock, SimFs};

    fn make_req(bytes: &[u8], expected_old: Option<&str>) -> SafeWriteRequest {
        let mut vv = VersionVector::new();
        vv.increment("peer-B");
        SafeWriteRequest {
            file_id: "file-1".to_string(),
            target_rel_path: "notes/doc.md".to_string(),
            bytes: bytes.to_vec(),
            expected_old_hash: expected_old.map(|s| s.to_string()),
            kind: FileKind::CrdtText,
            loc_vv: vv.clone(),
            content_vv: vv,
            last_writer: "peer-B".to_string(),
        }
    }

    #[test]
    fn writer_crash_recovery_after_every_journal_step() {
        let crash_points = [
            "writer_after_step_1_tmp",
            "writer_after_step_2_journaled",
            "writer_after_step_3_backed_up",
            "writer_after_step_4_swapped",
            "writer_after_step_5_verified",
            "writer_after_step_6_committed",
        ];

        for cp in crash_points {
            let fs = SimFs::with_vault_id(10_000_000_000, "v1");
            let clock = SimClock::new(10_000_000_000);
            let db = IndexDb::open_in_memory().unwrap();
            db.init_meta("dev-A", false).unwrap();

            let old_bytes = b"version-1-safe";
            let old_hash = hex::encode(blake3::hash(old_bytes).as_bytes());
            fs.external_edit_in_place("notes/doc.md", old_bytes);
            fs.set_crash_point(Some(cp));

            let res = safe_write(&fs, &db, &clock, make_req(b"version-2-new", Some(&old_hash)));
            assert!(matches!(res, Err(SyncError::CrashInjected(l)) if l == cp));

            // Run startup recovery and verify zero data loss & empty journal.
            recover_journal(&fs, &db).unwrap();
            assert!(db.list_journal().unwrap().is_empty(), "journal must be empty after {cp}");
            let current = fs.read("notes/doc.md").expect("target must exist after recovery");
            assert!(
                current == old_bytes || current == b"version-2-new",
                "unexpected bytes after crash at {cp}"
            );
            if current == b"version-2-new" {
                let versions = db.list_versions_for_file("file-1").unwrap();
                assert_eq!(versions.len(), 1);
                assert_eq!(
                    VersionStore::read_version_bytes(&fs, &versions[0].version_id).unwrap(),
                    old_bytes
                );
            }
        }
    }

    #[test]
    fn writer_detects_concurrent_external_modification_during_swap() {
        let fs = SimFs::with_vault_id(10_000_000_000, "v1");
        let clock = SimClock::new(10_000_000_000);
        let db = IndexDb::open_in_memory().unwrap();
        db.init_meta("dev-A", false).unwrap();

        let expected_hash = hex::encode(blake3::hash(b"stale-base").as_bytes());
        // Disk actually has an external edit that happened before swap:
        fs.external_edit_in_place("notes/doc.md", b"external-midflight-edit");

        let outcome = safe_write(
            &fs,
            &db,
            &clock,
            make_req(b"remote-incoming", Some(&expected_hash)),
        )
        .unwrap();

        match outcome {
            WriteOutcome::ConcurrentLocalEdit {
                unexpected_old_bytes,
                backed_up,
                ..
            } => {
                assert_eq!(unexpected_old_bytes, b"external-midflight-edit");
                assert_eq!(
                    VersionStore::read_version_bytes(&fs, &backed_up.version_id).unwrap(),
                    b"external-midflight-edit"
                );
                assert_eq!(fs.read("notes/doc.md").unwrap(), b"remote-incoming");
            }
            other => panic!("expected ConcurrentLocalEdit, got {other:?}"),
        }
    }
}
