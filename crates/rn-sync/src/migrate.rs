use serde::Deserialize;
use uuid::Uuid;

use crate::index::IndexDb;
use crate::paths::validate_rel_path;
use crate::traits::{Clock, Fs};
use crate::types::{Entry, FileKind, PendingItem, PendingKind, VersionVector};
use crate::SyncResult;

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LegacyDocsSyncState {
    #[serde(default)]
    local_delete_tombstones: Vec<LegacyDeleteTombstone>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LegacyDeleteTombstone {
    #[serde(default)]
    op_id: String,
    #[serde(default)]
    share_id: String,
    rel_path: String,
    #[serde(default)]
    is_dir: bool,
    #[serde(default)]
    status: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MigrationReport {
    pub imported_tombstones: usize,
    pub imported_pending_deletes: usize,
    pub join_mode_enabled: bool,
    pub backed_up_legacy_file: bool,
}

const LEGACY_STATE_PATH: &str = ".riddlenote/collab-docs-state.json";
const LEGACY_BACKUP_PATH: &str = ".riddlenote/collab-docs-state.json.migrated.bak";

/// One-time migration from legacy `collab-docs-state.json` into `index.db`.
/// Safe to re-run if interrupted mid-migration:
/// 1. Imports delete tombstones & pending delete notices idempotently.
/// 2. Switches `index.db` into `join_mode = true` (bumping epoch) so the first
///    startup scan never infers spurious deletes on existing vault files.
/// 3. Moves `collab-docs-state.json` to `collab-docs-state.json.migrated.bak`.
pub fn migrate_from_legacy_docs_state(
    fs: &dyn Fs,
    db: &IndexDb,
    clock: &dyn Clock,
) -> SyncResult<MigrationReport> {
    let mut report = MigrationReport::default();
    if !fs.exists(LEGACY_STATE_PATH) {
        return Ok(report);
    }

    let raw = fs.read(LEGACY_STATE_PATH)?;
    let legacy: LegacyDocsSyncState = serde_json::from_slice(&raw).unwrap_or_default();
    let meta = db.get_meta()?;
    let replica_id = meta.replica_id.clone();

    for t in legacy.local_delete_tombstones {
        let Ok(clean_path) = validate_rel_path(&t.rel_path) else {
            continue;
        };
        let deterministic_id = format!(
            "mig-{}",
            &hex::encode(blake3::hash(format!("rn-mig-del|{clean_path}").as_bytes()).as_bytes())
                [..24]
        );
        if db.get_entry(&deterministic_id)?.is_none() {
            let mut loc_vv = VersionVector::new();
            loc_vv.increment(&replica_id);
            let mut content_vv = VersionVector::new();
            content_vv.increment(&replica_id);
            let seq = db.alloc_local_seq()?;
            let name = clean_path
                .rsplit('/')
                .next()
                .unwrap_or(&clean_path)
                .to_string();
            db.upsert_entry(&Entry {
                file_id: deterministic_id.clone(),
                parent_id: String::new(),
                name,
                rel_path: clean_path.clone(),
                kind: if t.is_dir {
                    FileKind::Dir
                } else {
                    FileKind::File
                },
                hash: String::new(),
                size: 0,
                mtime_ns: clock.now_ns(),
                inode: None,
                loc_vv,
                content_vv,
                deleted: true,
                local_seq: seq,
                generation: 1,
                last_writer: replica_id.clone(),
            })?;
            report.imported_tombstones += 1;
        }

        if t.status.eq_ignore_ascii_case("pending") && fs.exists(&clean_path) {
            let pending_id = if t.op_id.is_empty() {
                format!("mig-del-{}", Uuid::now_v7())
            } else {
                format!("mig-del-{}", t.op_id)
            };
            db.insert_pending(&PendingItem {
                id: pending_id,
                kind: PendingKind::DeleteApproval,
                file_id: deterministic_id,
                peer_id: None,
                payload_json: serde_json::json!({
                    "shareId": t.share_id,
                    "relPath": clean_path,
                    "isDir": t.is_dir,
                })
                .to_string(),
                created_at_ms: clock.now_ms(),
            })?;
            report.imported_pending_deletes += 1;
        }
    }

    // Enter join mode so first scan never invents deletes.
    db.bump_epoch_enter_join_mode()?;
    report.join_mode_enabled = true;

    // Back up legacy file so subsequent startups skip migration cleanly.
    fs.rename_replace(LEGACY_STATE_PATH, LEGACY_BACKUP_PATH)?;
    report.backed_up_legacy_file = true;

    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crdt::AdapterRegistry;
    use crate::scanner::{scan_vault, ScanConfig};
    use crate::traits::{SimClock, SimFs};

    #[test]
    fn migration_imports_delete_tombstones_in_join_mode_without_spurious_deletes() {
        let fs = SimFs::with_vault_id(10_000_000_000, "v-mig");
        let clock = SimClock::new(20_000_000_000);
        let db = IndexDb::open_in_memory().unwrap();
        db.init_meta("dev-A", false).unwrap();

        fs.write_bytes(
            LEGACY_STATE_PATH,
            br#"{
                "localDeleteTombstones": [
                    {
                        "opId": "del-42",
                        "shareId": "s1",
                        "relPath": "notes/old.md",
                        "isDir": false,
                        "status": "pending"
                    }
                ]
            }"#,
        )
        .unwrap();
        fs.external_edit_in_place("notes/keep.md", b"keep me");

        let rep = migrate_from_legacy_docs_state(&fs, &db, &clock).unwrap();
        assert_eq!(rep.imported_tombstones, 1);
        assert_eq!(rep.imported_pending_deletes, 0);
        assert!(rep.join_mode_enabled);
        assert!(rep.backed_up_legacy_file);
        assert!(db.get_meta().unwrap().join_mode);
        assert!(!fs.exists(LEGACY_STATE_PATH));
        assert!(fs.exists(LEGACY_BACKUP_PATH));

        // Startup scan in join mode must index `notes/keep.md` without inventing any deletes.
        let scan = scan_vault(
            &fs,
            &db,
            &clock,
            &AdapterRegistry::default(),
            &ScanConfig::default(),
        )
        .unwrap();
        assert_eq!(scan.created, 1);
        assert_eq!(scan.deleted, 0);

        // Re-running migration is a safe no-op.
        let rep2 = migrate_from_legacy_docs_state(&fs, &db, &clock).unwrap();
        assert_eq!(rep2.imported_tombstones, 0);
    }
}
