use std::collections::BTreeMap;

use uuid::Uuid;

use crate::index::IndexDb;
use crate::proto::DbDeltaPayload;
use crate::types::DbSyncRecord;
use crate::SyncResult;

/// Host-implemented adapter wrapping `rn_core::database::Database` so `rn-sync`
/// drives `.rdb` frontier exchange and `export_delta()` directly over QUIC
/// without block-syncing live SQLite WAL files.
pub trait DbSyncBackend: Send + Sync {
    fn db_id(&self, file_id: &str) -> SyncResult<String>;
    fn set_db_id(&mut self, file_id: &str, new_db_id: &str) -> SyncResult<()>;
    fn rotate_writer_id(&mut self, file_id: &str) -> SyncResult<String>;
    fn frontier(&self, file_id: &str) -> SyncResult<BTreeMap<String, i64>>;
    fn export_delta(
        &self,
        file_id: &str,
        peer_frontier: &BTreeMap<String, i64>,
    ) -> SyncResult<DbDeltaPayload>;
    fn apply_delta(&mut self, file_id: &str, payload: &DbDeltaPayload) -> SyncResult<usize>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DbStartupRepair {
    UpToDate { db_id: String },
    Initialized { db_id: String },
    /// Deleted-then-recreated `.rdb` detected -> minted fresh `db_id`.
    RecreatedWithNewDbId { old_db_id: String, new_db_id: String },
    /// Externally restored older `.rdb` backup detected -> rotated writer ID.
    OlderBackupRotatedWriter { db_id: String, new_writer_id: String },
}

/// Coordinates `.rdb` identity, frontier repair on startup, and direct delta/snapshot
/// sync while keeping each `.rdb` file as the source of truth for its own ops.
pub struct DbSyncCoordinator;

impl DbSyncCoordinator {
    /// Reconcile `index.db`'s cached `db_sync_state` against the live `.rdb` file on startup:
    /// - If the file was previously deleted and recreated, mint a fresh `db_id`.
    /// - If the `.rdb`'s local frontier regressed (older backup restored externally), rotate writer ID.
    /// - Otherwise refresh `last_frontier_json` in `index.db`.
    pub fn reconcile_startup(
        db: &IndexDb,
        backend: &mut dyn DbSyncBackend,
        file_id: &str,
        was_recreated_after_delete: bool,
    ) -> SyncResult<DbStartupRepair> {
        let cur_db_id = backend.db_id(file_id)?;
        let cur_frontier = backend.frontier(file_id)?;
        let cur_frontier_json =
            serde_json::to_string(&cur_frontier).unwrap_or_else(|_| "{}".to_string());

        let Some(prev) = db.get_db_sync_state(file_id)? else {
            db.upsert_db_sync_state(&DbSyncRecord {
                file_id: file_id.to_string(),
                db_id: cur_db_id.clone(),
                last_frontier_json: cur_frontier_json,
            })?;
            return Ok(DbStartupRepair::Initialized { db_id: cur_db_id });
        };

        if was_recreated_after_delete && prev.db_id == cur_db_id {
            let new_db_id = format!("db-{}", Uuid::now_v7());
            backend.set_db_id(file_id, &new_db_id)?;
            let fresh_frontier = backend.frontier(file_id)?;
            db.upsert_db_sync_state(&DbSyncRecord {
                file_id: file_id.to_string(),
                db_id: new_db_id.clone(),
                last_frontier_json: serde_json::to_string(&fresh_frontier)
                    .unwrap_or_else(|_| "{}".to_string()),
            })?;
            return Ok(DbStartupRepair::RecreatedWithNewDbId {
                old_db_id: cur_db_id,
                new_db_id,
            });
        }

        let prev_frontier: BTreeMap<String, i64> =
            serde_json::from_str(&prev.last_frontier_json).unwrap_or_default();
        let regressed = prev_frontier
            .iter()
            .any(|(origin, &prev_seq)| cur_frontier.get(origin).copied().unwrap_or(0) < prev_seq);

        if regressed {
            let new_writer_id = backend.rotate_writer_id(file_id)?;
            db.upsert_db_sync_state(&DbSyncRecord {
                file_id: file_id.to_string(),
                db_id: cur_db_id.clone(),
                last_frontier_json: cur_frontier_json,
            })?;
            return Ok(DbStartupRepair::OlderBackupRotatedWriter {
                db_id: cur_db_id,
                new_writer_id,
            });
        }

        db.upsert_db_sync_state(&DbSyncRecord {
            file_id: file_id.to_string(),
            db_id: cur_db_id.clone(),
            last_frontier_json: cur_frontier_json,
        })?;
        Ok(DbStartupRepair::UpToDate { db_id: cur_db_id })
    }

    /// Exchange frontier and apply `Ops`, `ChangedRows`, or `Snapshot` directly.
    pub fn sync_pair(
        db_a: &IndexDb,
        backend_a: &mut dyn DbSyncBackend,
        db_b: &IndexDb,
        backend_b: &mut dyn DbSyncBackend,
        file_id: &str,
    ) -> SyncResult<(usize, usize)> {
        let fa = backend_a.frontier(file_id)?;
        let fb = backend_b.frontier(file_id)?;

        let delta_a_to_b = backend_a.export_delta(file_id, &fb)?;
        let applied_b = backend_b.apply_delta(file_id, &delta_a_to_b)?;

        let delta_b_to_a = backend_b.export_delta(file_id, &fa)?;
        let applied_a = backend_a.apply_delta(file_id, &delta_b_to_a)?;

        // Update cached frontiers in index.db AFTER committing to each .rdb.
        for (idx, b) in [(db_a, &*backend_a), (db_b, &*backend_b)] {
            let id = b.db_id(file_id)?;
            let f = b.frontier(file_id)?;
            idx.upsert_db_sync_state(&DbSyncRecord {
                file_id: file_id.to_string(),
                db_id: id,
                last_frontier_json: serde_json::to_string(&f).unwrap_or_else(|_| "{}".to_string()),
            })?;
        }
        Ok((applied_a, applied_b))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[derive(Clone, Default)]
    struct MockRdb {
        db_id: String,
        writer_id: String,
        /// (origin, seq) -> (row_key, value)
        delta_log: BTreeMap<(String, i64), (String, String)>,
        /// Materialized rows: row_key -> (lamport_seq, origin, value)
        rows: BTreeMap<String, (i64, String, String)>,
        frontier: BTreeMap<String, i64>,
        /// Simulated delta pruning floor: ops with seq <= pruned_below are absent from delta_log.
        pruned_below: i64,
        /// If false, changed-row index is incomplete -> must fall back to Snapshot.
        changed_index_complete: bool,
    }

    impl MockRdb {
        fn new(db_id: &str, writer_id: &str) -> Self {
            Self {
                db_id: db_id.to_string(),
                writer_id: writer_id.to_string(),
                changed_index_complete: true,
                ..Default::default()
            }
        }

        fn put_local(&mut self, key: &str, val: &str) {
            let next = self.frontier.get(&self.writer_id).copied().unwrap_or(0) + 1;
            self.frontier.insert(self.writer_id.clone(), next);
            self.delta_log
                .insert((self.writer_id.clone(), next), (key.to_string(), val.to_string()));
            self.rows
                .insert(key.to_string(), (next, self.writer_id.clone(), val.to_string()));
        }
    }

    struct MockBackend {
        dbs: HashMap<String, MockRdb>,
    }

    impl DbSyncBackend for MockBackend {
        fn db_id(&self, file_id: &str) -> SyncResult<String> {
            Ok(self.dbs[file_id].db_id.clone())
        }

        fn set_db_id(&mut self, file_id: &str, new_db_id: &str) -> SyncResult<()> {
            self.dbs.get_mut(file_id).unwrap().db_id = new_db_id.to_string();
            Ok(())
        }

        fn rotate_writer_id(&mut self, file_id: &str) -> SyncResult<String> {
            let new_id = format!("writer-{}", Uuid::now_v7());
            self.dbs.get_mut(file_id).unwrap().writer_id = new_id.clone();
            Ok(new_id)
        }

        fn frontier(&self, file_id: &str) -> SyncResult<BTreeMap<String, i64>> {
            Ok(self.dbs[file_id].frontier.clone())
        }

        fn export_delta(
            &self,
            file_id: &str,
            peer_frontier: &BTreeMap<String, i64>,
        ) -> SyncResult<DbDeltaPayload> {
            let db = &self.dbs[file_id];
            let mut needs_fallback = false;
            for (origin, &seq) in &db.frontier {
                let want = peer_frontier.get(origin).copied().unwrap_or(0) + 1;
                if want <= seq && want <= db.pruned_below {
                    needs_fallback = true;
                    break;
                }
            }
            if needs_fallback {
                if db.changed_index_complete {
                    let rows_json = serde_json::to_string(&db.rows).unwrap();
                    return Ok(DbDeltaPayload::ChangedRows {
                        vector: db.frontier.clone(),
                        from: peer_frontier.clone(),
                        rows_json,
                    });
                } else {
                    let snap = serde_json::to_vec(&db.rows).unwrap();
                    return Ok(DbDeltaPayload::Snapshot {
                        frontier: db.frontier.clone(),
                        snapshot_bytes: snap,
                    });
                }
            }

            let mut ops = Vec::new();
            for ((origin, seq), (k, v)) in &db.delta_log {
                let peer_seq = peer_frontier.get(origin).copied().unwrap_or(0);
                if *seq > peer_seq {
                    ops.push(
                        serde_json::json!({
                            "origin": origin,
                            "seq": seq,
                            "key": k,
                            "val": v
                        })
                        .to_string(),
                    );
                }
            }
            Ok(DbDeltaPayload::Ops { ops_json: ops })
        }

        fn apply_delta(&mut self, file_id: &str, payload: &DbDeltaPayload) -> SyncResult<usize> {
            let db = self.dbs.get_mut(file_id).unwrap();
            let mut applied = 0;
            match payload {
                DbDeltaPayload::Ops { ops_json } => {
                    for raw in ops_json {
                        let v: serde_json::Value = serde_json::from_str(raw).unwrap();
                        let origin = v["origin"].as_str().unwrap().to_string();
                        let seq = v["seq"].as_i64().unwrap();
                        let key = v["key"].as_str().unwrap().to_string();
                        let val = v["val"].as_str().unwrap().to_string();
                        let replace = match db.rows.get(&key) {
                            None => true,
                            Some((cur_s, cur_o, _)) => (seq, &origin) > (*cur_s, cur_o),
                        };
                        if replace {
                            db.rows.insert(key, (seq, origin.clone(), val));
                            applied += 1;
                        }
                        let f = db.frontier.entry(origin).or_insert(0);
                        if seq > *f {
                            *f = seq;
                        }
                    }
                }
                DbDeltaPayload::ChangedRows {
                    vector, rows_json, ..
                } => {
                    let incoming: BTreeMap<String, (i64, String, String)> =
                        serde_json::from_str(rows_json).unwrap();
                    for (k, (s, o, val)) in incoming {
                        let replace = match db.rows.get(&k) {
                            None => true,
                            Some((cs, co, _)) => (s, &o) > (*cs, co),
                        };
                        if replace {
                            db.rows.insert(k, (s, o, val));
                            applied += 1;
                        }
                    }
                    for (o, s) in vector {
                        let f = db.frontier.entry(o.clone()).or_insert(0);
                        if *s > *f {
                            *f = *s;
                        }
                    }
                }
                DbDeltaPayload::Snapshot {
                    frontier,
                    snapshot_bytes,
                } => {
                    let incoming: BTreeMap<String, (i64, String, String)> =
                        serde_json::from_slice(snapshot_bytes).unwrap();
                    for (k, (s, o, val)) in incoming {
                        let replace = match db.rows.get(&k) {
                            None => true,
                            Some((cs, co, _)) => (s, &o) > (*cs, co),
                        };
                        if replace {
                            db.rows.insert(k, (s, o, val));
                            applied += 1;
                        }
                    }
                    for (o, s) in frontier {
                        let f = db.frontier.entry(o.clone()).or_insert(0);
                        if *s > *f {
                            *f = *s;
                        }
                    }
                }
            }
            Ok(applied)
        }
    }

    #[test]
    fn db_sync_delta_changed_rows_and_snapshot_fallback_converge() {
        let idx_a = IndexDb::open_in_memory().unwrap();
        idx_a.init_meta("A", false).unwrap();
        let idx_b = IndexDb::open_in_memory().unwrap();
        idx_b.init_meta("B", false).unwrap();

        let mut rdb_a = MockRdb::new("db-1", "A");
        rdb_a.put_local("row-1", "from-A");
        let mut rdb_b = MockRdb::new("db-1", "B");
        rdb_b.put_local("row-2", "from-B");

        let mut ba = MockBackend {
            dbs: HashMap::from([("f-db".to_string(), rdb_a)]),
        };
        let mut bb = MockBackend {
            dbs: HashMap::from([("f-db".to_string(), rdb_b)]),
        };

        // 1. Standard delta ops exchange.
        DbSyncCoordinator::sync_pair(&idx_a, &mut ba, &idx_b, &mut bb, "f-db").unwrap();
        assert_eq!(ba.dbs["f-db"].rows, bb.dbs["f-db"].rows);
        assert_eq!(ba.dbs["f-db"].rows.len(), 2);

        // 2. Pruned delta log with complete changed-row index -> ChangedRows fallback.
        ba.dbs.get_mut("f-db").unwrap().put_local("row-3", "after-prune");
        ba.dbs.get_mut("f-db").unwrap().pruned_below = 2;
        ba.dbs.get_mut("f-db").unwrap().changed_index_complete = true;
        DbSyncCoordinator::sync_pair(&idx_a, &mut ba, &idx_b, &mut bb, "f-db").unwrap();
        assert_eq!(ba.dbs["f-db"].rows, bb.dbs["f-db"].rows);
        assert_eq!(bb.dbs["f-db"].rows["row-3"].2, "after-prune");

        // 3. Pruned delta log with incomplete changed-row index -> Snapshot fallback.
        ba.dbs.get_mut("f-db").unwrap().put_local("row-4", "via-snapshot");
        ba.dbs.get_mut("f-db").unwrap().pruned_below = 3;
        ba.dbs.get_mut("f-db").unwrap().changed_index_complete = false;
        DbSyncCoordinator::sync_pair(&idx_a, &mut ba, &idx_b, &mut bb, "f-db").unwrap();
        assert_eq!(ba.dbs["f-db"].rows, bb.dbs["f-db"].rows);
        assert_eq!(bb.dbs["f-db"].rows["row-4"].2, "via-snapshot");
    }

    #[test]
    fn db_sync_deleted_and_recreated_rdb_mints_new_db_id_and_restored_backup_rotates_writer() {
        let idx = IndexDb::open_in_memory().unwrap();
        idx.init_meta("A", false).unwrap();

        let mut rdb = MockRdb::new("db-orig", "writer-1");
        rdb.put_local("r1", "v1");
        rdb.put_local("r2", "v2");
        let mut backend = MockBackend {
            dbs: HashMap::from([("f-db".to_string(), rdb)]),
        };

        assert!(matches!(
            DbSyncCoordinator::reconcile_startup(&idx, &mut backend, "f-db", false).unwrap(),
            DbStartupRepair::Initialized { .. }
        ));

        // Simulate older backup restored externally (frontier regressed from 2 -> 1).
        backend.dbs.get_mut("f-db").unwrap().frontier.insert("writer-1".to_string(), 1);
        assert!(matches!(
            DbSyncCoordinator::reconcile_startup(&idx, &mut backend, "f-db", false).unwrap(),
            DbStartupRepair::OlderBackupRotatedWriter { .. }
        ));
        assert_ne!(backend.dbs["f-db"].writer_id, "writer-1");

        // Simulate deleted-then-recreated .rdb reusing old db_id -> must mint new db_id.
        let repair =
            DbSyncCoordinator::reconcile_startup(&idx, &mut backend, "f-db", true).unwrap();
        assert!(matches!(repair, DbStartupRepair::RecreatedWithNewDbId { .. }));
        assert_ne!(backend.dbs["f-db"].db_id, "db-orig");
    }
}
