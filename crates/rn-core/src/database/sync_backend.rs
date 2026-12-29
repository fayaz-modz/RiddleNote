//! Real `rn_sync::db_transport::DbSyncBackend` implementation wrapping `DatabasePool`
//! and `rn_core::database::Database`.
//!
//! Safety guarantees:
//! - Every `.rdb` file uses `PRAGMA journal_mode = DELETE`, `PRAGMA synchronous = FULL`,
//!   and `PRAGMA busy_timeout = 10000` — zero `-wal`/`-shm` sidecar files on disk.
//! - All reads and writes go through the shared `DatabasePool` mutex so sync and UI/API
//!   queries never open racing SQLite writers on the same `.rdb` file.
//! - Full snapshot transfers use `VACUUM INTO` on export and `PRAGMA integrity_check`
//!   verification + atomic `rename` on import so corrupt or truncated payloads can never
//!   damage an existing `.rdb`.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use rn_sync::db_transport::DbSyncBackend;
use rn_sync::proto::DbDeltaPayload;
use rn_sync::{SyncError, SyncResult};
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;

use super::codec::{tagged_to_value, value_to_tagged, Token};
use super::commands::DatabasePool;
use super::types::{DeltaExport, Manifest, Op, RowState};
use super::Database;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct WireRowState {
    table_id: String,
    row_id: String,
    deleted: bool,
    del_origin: Option<String>,
    del_seq: Option<i64>,
    values: BTreeMap<String, JsonValue>,
    tokens: BTreeMap<String, String>,
    deleted_token: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ChangedRowsWire {
    manifest: Manifest,
    rows: Vec<WireRowState>,
}

fn encode_token(t: &Token) -> String {
    hex::encode(t)
}

fn decode_token(s: &str) -> SyncResult<Token> {
    let bytes = hex::decode(s)
        .map_err(|e| SyncError::Db(format!("invalid hex token '{s}': {e}")))?;
    if bytes.len() != 12 {
        return Err(SyncError::Db(format!(
            "invalid token length {}: expected 12",
            bytes.len()
        )));
    }
    let mut arr = [0u8; 12];
    arr.copy_from_slice(&bytes);
    Ok(arr)
}

fn row_to_wire(r: &RowState) -> WireRowState {
    WireRowState {
        table_id: r.table_id.clone(),
        row_id: r.row_id.clone(),
        deleted: r.deleted,
        del_origin: r.del_origin.clone(),
        del_seq: r.del_seq,
        values: r
            .values
            .iter()
            .map(|(k, v)| (k.clone(), value_to_tagged(v)))
            .collect(),
        tokens: r
            .tokens
            .iter()
            .map(|(k, t)| (k.clone(), encode_token(t)))
            .collect(),
        deleted_token: encode_token(&r.deleted_token),
    }
}

fn wire_to_row(w: &WireRowState) -> SyncResult<RowState> {
    let mut tokens = BTreeMap::new();
    for (k, v) in &w.tokens {
        tokens.insert(k.clone(), decode_token(v)?);
    }
    let mut values = BTreeMap::new();
    for (k, v) in &w.values {
        let decoded = tagged_to_value(v).map_err(|e| SyncError::Db(e.to_string()))?;
        values.insert(k.clone(), decoded);
    }
    Ok(RowState {
        table_id: w.table_id.clone(),
        row_id: w.row_id.clone(),
        deleted: w.deleted,
        del_origin: w.del_origin.clone(),
        del_seq: w.del_seq,
        values,
        tokens,
        deleted_token: decode_token(&w.deleted_token)?,
    })
}

pub type FilePathResolver = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

pub struct RealDbSyncBackend {
    vault_root: PathBuf,
    pool: DatabasePool,
    node_id: String,
    resolver: FilePathResolver,
}

impl RealDbSyncBackend {
    pub fn with_resolver(
        vault_root: PathBuf,
        pool: DatabasePool,
        node_id: String,
        resolver: FilePathResolver,
    ) -> Self {
        Self {
            vault_root,
            pool,
            node_id,
            resolver,
        }
    }

    /// Convenience constructor backed by a static/shared `file_id -> rel_path` map.
    pub fn from_path_map(
        vault_root: PathBuf,
        pool: DatabasePool,
        node_id: String,
        map: Arc<Mutex<HashMap<String, String>>>,
    ) -> Self {
        let resolver: FilePathResolver = Arc::new(move |file_id: &str| {
            map.lock().ok().and_then(|m| m.get(file_id).cloned())
        });
        Self::with_resolver(vault_root, pool, node_id, resolver)
    }

    fn resolve_abs_path(&self, file_id: &str) -> SyncResult<PathBuf> {
        let rel = (self.resolver)(file_id)
            .ok_or_else(|| SyncError::InvalidPath(format!("unknown .rdb file_id: {file_id}")))?;
        Ok(self.vault_root.join(rel))
    }

    fn with_db<T>(&self, file_id: &str, f: impl FnOnce(&mut Database) -> super::DbResult<T>) -> SyncResult<T> {
        let abs = self.resolve_abs_path(file_id)?;
        let abs_str = abs.to_string_lossy().to_string();
        self.pool
            .with_db(&abs_str, &self.node_id, f)
            .map_err(SyncError::Db)
    }
}

impl DbSyncBackend for RealDbSyncBackend {
    fn db_id(&self, file_id: &str) -> SyncResult<String> {
        self.with_db(file_id, |db| db.db_id())
    }

    fn set_db_id(&mut self, file_id: &str, new_db_id: &str) -> SyncResult<()> {
        self.with_db(file_id, |db| db.set_db_id(new_db_id))
    }

    fn rotate_writer_id(&mut self, file_id: &str) -> SyncResult<String> {
        self.with_db(file_id, |db| db.rotate_writer_id())
    }

    fn frontier(&self, file_id: &str) -> SyncResult<BTreeMap<String, i64>> {
        self.with_db(file_id, |db| db.frontier())
    }

    fn export_delta(
        &self,
        file_id: &str,
        peer_frontier: &BTreeMap<String, i64>,
    ) -> SyncResult<DbDeltaPayload> {
        self.with_db(file_id, |db| {
            match db.export_delta(peer_frontier)? {
                DeltaExport::Ops(ops) => {
                    let ops_json = ops
                        .iter()
                        .map(|op| serde_json::to_string(op).map_err(super::DbError::from))
                        .collect::<super::DbResult<Vec<_>>>()?;
                    Ok(DbDeltaPayload::Ops { ops_json })
                }
                DeltaExport::ChangedRows { vector, from } => {
                    let manifest = db.snapshot_manifest()?;
                    let keys = db.changed_row_keys(&from)?;
                    let mut by_table: BTreeMap<String, Vec<String>> = BTreeMap::new();
                    for (t, rid) in keys {
                        by_table.entry(t).or_default().push(rid);
                    }
                    let mut wire_rows = Vec::new();
                    for (table_id, rids) in &by_table {
                        for chunk in rids.chunks(512) {
                            let rows = db.export_state_by_keys(table_id, chunk)?;
                            wire_rows.extend(rows.iter().map(row_to_wire));
                        }
                    }
                    let wire = ChangedRowsWire {
                        manifest,
                        rows: wire_rows,
                    };
                    let rows_json = serde_json::to_string(&wire)?;
                    Ok(DbDeltaPayload::ChangedRows {
                        vector,
                        from,
                        rows_json,
                    })
                }
                DeltaExport::SnapshotRequired => {
                    let frontier = db.frontier()?;
                    let snapshot_bytes = db.export_clean_snapshot_bytes()?;
                    Ok(DbDeltaPayload::Snapshot {
                        frontier,
                        snapshot_bytes,
                    })
                }
            }
        })
    }

    fn apply_delta(&mut self, file_id: &str, payload: &DbDeltaPayload) -> SyncResult<usize> {
        match payload {
            DbDeltaPayload::Ops { ops_json } => {
                if ops_json.is_empty() {
                    return Ok(0);
                }
                let mut ops = Vec::with_capacity(ops_json.len());
                for s in ops_json {
                    let op: Op = serde_json::from_str(s)
                        .map_err(|e| SyncError::Db(format!("decode Op failed: {e}")))?;
                    ops.push(op);
                }
                self.with_db(file_id, |db| db.apply_remote_ops(&ops))
            }
            DbDeltaPayload::ChangedRows {
                vector,
                rows_json,
                ..
            } => {
                let wire: ChangedRowsWire = serde_json::from_str(rows_json)
                    .map_err(|e| SyncError::Db(format!("decode ChangedRowsWire failed: {e}")))?;
                let mut rows = Vec::with_capacity(wire.rows.len());
                for wr in &wire.rows {
                    rows.push(wire_to_row(wr)?);
                }
                self.with_db(file_id, |db| {
                    db.import_schema(&wire.manifest)?;
                    let applied = db.import_state_rows(&rows)?;
                    db.merge_frontier(vector)?;
                    Ok(applied)
                })
            }
            DbDeltaPayload::Snapshot { snapshot_bytes, .. } => {
                let abs = self.resolve_abs_path(file_id)?;
                let abs_str = abs.to_string_lossy().to_string();
                // Evict any cached handle in DatabasePool BEFORE atomic swap so no
                // open connection points at the unlinked inode.
                self.pool.evict(&abs_str);
                Database::import_clean_snapshot_bytes(&abs, snapshot_bytes)
                    .map_err(|e| SyncError::Db(e.to_string()))?;
                // Re-open through pool and verify integrity_check.
                self.with_db(file_id, |db| {
                    db.integrity_check()?;
                    Ok(1)
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::commands::{db_add_table, db_create, db_dump_hash, db_insert_row};
    use rn_sync::db_transport::{DbStartupRepair, DbSyncCoordinator};
    use rn_sync::index::IndexDb;
    use serde_json::Map;

    fn assert_no_wal_sidecars(path: &std::path::Path) {
        let wal = format!("{}-wal", path.display());
        let shm = format!("{}-shm", path.display());
        assert!(!std::path::Path::new(&wal).exists(), "unexpected -wal sidecar: {wal}");
        assert!(!std::path::Path::new(&shm).exists(), "unexpected -shm sidecar: {shm}");
    }

    fn text_col(name: &str) -> Map<String, JsonValue> {
        let mut m = Map::new();
        m.insert("name".to_string(), JsonValue::String(name.to_string()));
        m.insert("kind".to_string(), JsonValue::String("text".to_string()));
        m
    }

    #[test]
    fn real_rdb_sync_ops_and_snapshot_converge_without_wal() {
        let base = std::env::temp_dir().join(format!(
            "rn_core_real_rdb_sync_{}",
            uuid::Uuid::now_v7()
        ));
        let vault_a = base.join("a");
        let vault_b = base.join("b");
        std::fs::create_dir_all(&vault_a).unwrap();
        std::fs::create_dir_all(&vault_b).unwrap();

        let pool_a = DatabasePool::default();
        let pool_b = DatabasePool::default();
        let path_a = vault_a.join("tasks.rdb");
        let path_b = vault_b.join("tasks.rdb");
        let path_a_s = path_a.to_string_lossy().to_string();
        let path_b_s = path_b.to_string_lossy().to_string();

        db_create(&pool_a, path_a_s.clone(), "node-A".to_string()).unwrap();
        db_add_table(
            None,
            &pool_a,
            path_a_s.clone(),
            "node-A".to_string(),
            "Tasks".to_string(),
            vec![text_col("Title")],
            None,
        )
        .unwrap();
        let mut row1 = BTreeMap::new();
        row1.insert("Title".to_string(), JsonValue::String("Ship Sync v2".to_string()));
        db_insert_row(None, &pool_a, path_a_s.clone(), "node-A".to_string(), "Tasks".to_string(), row1)
            .unwrap();

        // Seed B via clean snapshot export/import (no WAL files created).
        let map_a = Arc::new(Mutex::new(HashMap::from([(
            "f-rdb".to_string(),
            "tasks.rdb".to_string(),
        )])));
        let map_b = Arc::new(Mutex::new(HashMap::from([(
            "f-rdb".to_string(),
            "tasks.rdb".to_string(),
        )])));
        let mut backend_a =
            RealDbSyncBackend::from_path_map(vault_a.clone(), pool_a.clone(), "node-A".to_string(), map_a);
        let mut backend_b =
            RealDbSyncBackend::from_path_map(vault_b.clone(), pool_b.clone(), "node-B".to_string(), map_b);

        let snap_bytes = pool_a
            .with_db(&path_a_s, "node-A", |db| db.export_clean_snapshot_bytes())
            .unwrap();
        backend_b
            .apply_delta(
                "f-rdb",
                &DbDeltaPayload::Snapshot {
                    frontier: BTreeMap::new(),
                    snapshot_bytes: snap_bytes,
                },
            )
            .unwrap();
        // Give B its own writer id after cloning snapshot.
        backend_b.rotate_writer_id("f-rdb").unwrap();

        // Concurrent edits on A and B.
        let mut row_a = BTreeMap::new();
        row_a.insert("Title".to_string(), JsonValue::String("From A".to_string()));
        db_insert_row(None, &pool_a, path_a_s.clone(), "node-A".to_string(), "Tasks".to_string(), row_a)
            .unwrap();

        let mut row_b = BTreeMap::new();
        row_b.insert("Title".to_string(), JsonValue::String("From B".to_string()));
        db_insert_row(None, &pool_b, path_b_s.clone(), "node-B".to_string(), "Tasks".to_string(), row_b)
            .unwrap();

        let idx_a = IndexDb::open_in_memory().unwrap();
        let idx_b = IndexDb::open_in_memory().unwrap();
        idx_a.init_meta("node-A", false).unwrap();
        idx_b.init_meta("node-B", false).unwrap();

        DbSyncCoordinator::sync_pair(&idx_a, &mut backend_a, &idx_b, &mut backend_b, "f-rdb")
            .unwrap();

        let hash_a = db_dump_hash(&pool_a, path_a_s.clone(), "node-A".to_string()).unwrap();
        let hash_b = db_dump_hash(&pool_b, path_b_s.clone(), "node-B".to_string()).unwrap();
        assert_eq!(hash_a, hash_b, "both real .rdb replicas must converge identically");

        assert_no_wal_sidecars(&path_a);
        assert_no_wal_sidecars(&path_b);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn real_rdb_rejects_corrupt_snapshot_without_damaging_existing_db() {
        let base = std::env::temp_dir().join(format!(
            "rn_core_corrupt_rdb_{}",
            uuid::Uuid::now_v7()
        ));
        std::fs::create_dir_all(&base).unwrap();
        let pool = DatabasePool::default();
        let path = base.join("safe.rdb");
        let path_s = path.to_string_lossy().to_string();

        db_create(&pool, path_s.clone(), "node-A".to_string()).unwrap();
        db_add_table(
            None,
            &pool,
            path_s.clone(),
            "node-A".to_string(),
            "Notes".to_string(),
            vec![text_col("Body")],
            None,
        )
        .unwrap();
        let before_hash = db_dump_hash(&pool, path_s.clone(), "node-A".to_string()).unwrap();

        let map = Arc::new(Mutex::new(HashMap::from([(
            "f-safe".to_string(),
            "safe.rdb".to_string(),
        )])));
        let mut backend =
            RealDbSyncBackend::from_path_map(base.clone(), pool.clone(), "node-A".to_string(), map);

        // Truncated/corrupt payload must be rejected before touching safe.rdb.
        let res = backend.apply_delta(
            "f-safe",
            &DbDeltaPayload::Snapshot {
                frontier: BTreeMap::new(),
                snapshot_bytes: b"SQLite format 3\0CORRUPT_TRUNCATED_GARBAGE_BYTES_012345678901234567890123456789012345678901234567890123456789".to_vec(),
            },
        );
        assert!(res.is_err(), "corrupt snapshot must be rejected");

        // Existing .rdb must be completely intact and pass integrity_check.
        pool.with_db(&path_s, "node-A", |db| db.integrity_check())
            .expect("existing .rdb must remain intact");
        let after_hash = db_dump_hash(&pool, path_s, "node-A".to_string()).unwrap();
        assert_eq!(before_hash, after_hash);
        assert_no_wal_sidecars(&path);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn real_rdb_startup_reconcile_recreated_and_restored_backup() {
        let base = std::env::temp_dir().join(format!(
            "rn_core_startup_rdb_{}",
            uuid::Uuid::now_v7()
        ));
        std::fs::create_dir_all(&base).unwrap();
        let pool = DatabasePool::default();
        let path = base.join("rec.rdb");
        let path_s = path.to_string_lossy().to_string();

        db_create(&pool, path_s.clone(), "node-A".to_string()).unwrap();
        db_add_table(
            None,
            &pool,
            path_s.clone(),
            "node-A".to_string(),
            "Items".to_string(),
            vec![text_col("Name")],
            None,
        )
        .unwrap();

        // Take a backup BEFORE inserting a row.
        let older_backup = pool
            .with_db(&path_s, "node-A", |db| db.export_clean_snapshot_bytes())
            .unwrap();

        let mut row = BTreeMap::new();
        row.insert("Name".to_string(), JsonValue::String("Newer".to_string()));
        db_insert_row(None, &pool, path_s.clone(), "node-A".to_string(), "Items".to_string(), row)
            .unwrap();

        let map = Arc::new(Mutex::new(HashMap::from([(
            "f-rec".to_string(),
            "rec.rdb".to_string(),
        )])));
        let mut backend =
            RealDbSyncBackend::from_path_map(base.clone(), pool.clone(), "node-A".to_string(), map);
        let idx = IndexDb::open_in_memory().unwrap();
        idx.init_meta("node-A", false).unwrap();

        assert!(matches!(
            DbSyncCoordinator::reconcile_startup(&idx, &mut backend, "f-rec", false).unwrap(),
            DbStartupRepair::Initialized { .. }
        ));

        // 1. Deleted and recreated with same db_id -> mints fresh db_id.
        let old_id = backend.db_id("f-rec").unwrap();
        let repair = DbSyncCoordinator::reconcile_startup(&idx, &mut backend, "f-rec", true).unwrap();
        assert!(matches!(repair, DbStartupRepair::RecreatedWithNewDbId { .. }));
        assert_ne!(backend.db_id("f-rec").unwrap(), old_id);

        // 2. Restore older backup externally -> frontier regresses -> rotates writer ID.
        pool.evict(&path_s);
        Database::import_clean_snapshot_bytes(&path, &older_backup).unwrap();
        let repair2 = DbSyncCoordinator::reconcile_startup(&idx, &mut backend, "f-rec", false).unwrap();
        assert!(matches!(
            repair2,
            DbStartupRepair::OlderBackupRotatedWriter { .. }
        ));
        assert_no_wal_sidecars(&path);

        let _ = std::fs::remove_dir_all(&base);
    }
}
