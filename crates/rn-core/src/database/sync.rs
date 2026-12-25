use super::codec::{err, tagged_to_value, value_to_tagged, ver_decode, ver_encode, DbResult, Token, Value, ZERO_TOKEN};
use super::types::{Bundle, ColumnInfo, DeltaExport, Manifest, Op, RowState, TransferStats};
use super::{phys_table_name, qident, Database};
use rusqlite::params;
use serde_json::Value as JsonValue;
use std::collections::{BTreeMap, BTreeSet, HashMap};

#[allow(dead_code)]
impl Database {
    pub(super) fn bump_frontier(&self, origins: &BTreeSet<String>) -> DbResult<()> {
        for origin in origins {
            let cur: Option<i64> = self.conn.query_row(
                "SELECT seq FROM _rn_frontier WHERE origin=?1", params![origin], |r| r.get(0)).ok();
            let mut f = cur.unwrap_or(0);
            loop {
                let nxt: i64 = self.conn.query_row(
                    "SELECT COUNT(*) FROM _rn_delta WHERE origin=?1 AND seq=?2",
                    params![origin, f + 1], |r| r.get(0))?;
                if nxt == 0 {
                    break;
                }
                f += 1;
            }
            if f > 0 {
                self.conn.execute(
                    "INSERT INTO _rn_frontier(origin,seq) VALUES(?1,?2) \
                     ON CONFLICT(origin) DO UPDATE SET seq=excluded.seq",
                    params![origin, f])?;
            }
        }
        Ok(())
    }

    pub(super) fn bump_covered(&self, origins: &BTreeSet<String>) -> DbResult<()> {
        for origin in origins {
            let cur: Option<i64> = self.conn.query_row(
                "SELECT seq FROM _rn_covered WHERE origin=?1", params![origin], |r| r.get(0)).ok();
            let mut cov = cur.unwrap_or(0);
            loop {
                let nxt: i64 = self.conn.query_row(
                    "SELECT COUNT(*) FROM _rn_delta WHERE origin=?1 AND seq=?2",
                    params![origin, cov + 1], |r| r.get(0))?;
                if nxt == 0 {
                    break;
                }
                cov += 1;
            }
            self.conn.execute(
                "INSERT INTO _rn_covered(origin,seq) VALUES(?1,?2) \
                 ON CONFLICT(origin) DO UPDATE SET seq=MAX(seq,excluded.seq)",
                params![origin, cov])?;
        }
        Ok(())
    }

    pub fn frontier(&self) -> DbResult<BTreeMap<String, i64>> {
        let mut stmt = self.conn.prepare("SELECT origin,seq FROM _rn_frontier")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?
            .collect::<Result<BTreeMap<_, _>, _>>()?;
        Ok(rows)
    }

    pub fn covered_frontier(&self) -> DbResult<BTreeMap<String, i64>> {
        let mut stmt = self.conn.prepare("SELECT origin,seq FROM _rn_covered")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?
            .collect::<Result<BTreeMap<_, _>, _>>()?;
        Ok(rows)
    }

    pub fn changed_floor(&self) -> DbResult<BTreeMap<String, i64>> {
        let mut stmt = self.conn.prepare("SELECT origin,seq FROM _rn_changed_floor")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?
            .collect::<Result<BTreeMap<_, _>, _>>()?;
        Ok(rows)
    }

    pub fn merge_frontier(&self, vec: &BTreeMap<String, i64>) -> DbResult<()> {
        for (origin, seq) in vec {
            self.conn.execute(
                "INSERT INTO _rn_frontier(origin,seq) VALUES(?1,?2) \
                 ON CONFLICT(origin) DO UPDATE SET seq=MAX(seq,excluded.seq)",
                params![origin, seq])?;
        }
        Ok(())
    }

    // -- remote apply ------------------------------------------------------------

    pub fn apply_remote_ops(&mut self, ops: &[Op]) -> DbResult<usize> {
        if ops.is_empty() {
            return Ok(0);
        }
        let mut bundles: BTreeSet<String> = BTreeSet::new();
        self.conn.execute("BEGIN IMMEDIATE", [])?;
        let insert_res = (|| -> DbResult<()> {
            for op in ops {
                bundles.insert(op.bundle.clone());
                self.conn.execute(
                    "INSERT OR IGNORE INTO _rn_inbox(op_id,origin,seq,bundle,bidx,bcount,kind,table_id,row_id,column_id,value_json,phys,logical,node) \
                     VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)",
                    params![op.op_id, op.origin, op.seq, op.bundle, op.bidx, op.bcount, op.kind,
                            op.table_id, op.row_id, op.column_id, op.value.to_string(),
                            op.phys, op.logical, op.node])?;
            }
            Ok(())
        })();
        if let Err(e) = insert_res {
            let _ = self.conn.execute("ROLLBACK", []);
            return Err(e);
        }
        self.conn.execute("COMMIT", [])?;

        let mut completed: Vec<Bundle> = Vec::new();
        for b in &bundles {
            let (seen, expected): (i64, i64) = {
                let seen: i64 = self.conn.query_row(
                    "SELECT COUNT(*) FROM _rn_inbox WHERE bundle=?1", params![b], |r| r.get(0))?;
                let exp: i64 = self.conn.query_row(
                    "SELECT bcount FROM _rn_inbox WHERE bundle=?1 LIMIT 1", params![b], |r| r.get(0))?;
                (seen, exp)
            };
            if seen >= expected {
                let ops2 = self.inbox_bundle_ops(b)?;
                completed.push(Bundle { bundle_id: b.clone(), ops: ops2 });
            }
        }
        let mut applied = 0;
        for bundle in completed {
            match self.apply_bundle(bundle) {
                Ok(true) => applied += 1,
                Ok(false) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(applied)
    }

    fn inbox_bundle_ops(&self, bundle: &str) -> DbResult<Vec<Op>> {
        let mut stmt = self.conn.prepare(
            "SELECT op_id,origin,seq,kind,table_id,row_id,column_id,value_json,phys,logical,node,bidx,bcount \
             FROM _rn_inbox WHERE bundle=?1 ORDER BY bidx")?;
        let rows = stmt.query_map(params![bundle], |r| {
            Ok(Op {
                op_id: r.get(0)?,
                origin: r.get(1)?,
                seq: r.get(2)?,
                bundle: bundle.to_string(),
                kind: r.get(3)?,
                table_id: r.get::<_, Option<String>>(4)?.unwrap_or_default(),
                row_id: r.get(5)?,
                column_id: r.get(6)?,
                value: serde_json::from_str::<JsonValue>(&r.get::<_, String>(7)?).unwrap_or(JsonValue::Null),
                phys: r.get(8)?,
                logical: r.get(9)?,
                node: r.get(10)?,
                bidx: r.get(11)?,
                bcount: r.get(12)?,
            })
        })?.collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    // -- delta export / pruning ----------------------------------------------------

    pub fn delta_count(&self) -> DbResult<i64> {
        Ok(self.conn.query_row("SELECT COUNT(*) FROM _rn_delta", [], |r| r.get(0))?)
    }

    pub fn export_delta(&self, peer_frontier: &BTreeMap<String, i64>) -> DbResult<DeltaExport> {
        let my = self.frontier()?;
        // Method C precheck: targeted rows only if EVERY gapped origin is
        // changed-index complete on this node; otherwise snapshot.
        let cov = self.covered_frontier()?;
        let floors = self.changed_floor()?;
        let mut needs_rows = false;
        for (origin, fseq) in &my {
            let want_from = peer_frontier.get(origin).copied().unwrap_or(0) + 1;
            if want_from > *fseq {
                continue;
            }
            let first_avail: Option<i64> = self.conn.query_row(
                "SELECT MIN(seq) FROM _rn_delta WHERE origin=?1", params![origin], |r| r.get(0))?;
            if first_avail.is_none() || first_avail.unwrap() > want_from {
                let peer_seq = peer_frontier.get(origin).copied().unwrap_or(0);
                if cov.get(origin).copied().unwrap_or(0) >= *fseq
                    && peer_seq >= floors.get(origin).copied().unwrap_or(0) {
                    needs_rows = true;
                } else {
                    return Ok(DeltaExport::SnapshotRequired);
                }
            }
        }
        if needs_rows {
            return Ok(DeltaExport::ChangedRows { vector: my, from: peer_frontier.clone() });
        }
        let mut ops = Vec::new();
        for (origin, fseq) in &my {
            let want_from = peer_frontier.get(origin).copied().unwrap_or(0) + 1;
            if want_from > *fseq {
                continue;
            }
            let mut stmt = self.conn.prepare(
                "SELECT op_id,origin,seq,bundle,bidx,bcount,kind,table_id,row_id,column_id,value_json,phys,logical,node \
                 FROM _rn_delta WHERE origin=?1 AND seq>=?2 ORDER BY seq")?;
            let rows = stmt.query_map(params![origin, want_from], |r| {
                Ok(Op {
                    op_id: r.get(0)?,
                    origin: r.get(1)?,
                    seq: r.get(2)?,
                    bundle: r.get::<_, Option<String>>(3)?.unwrap_or_default(),
                    bidx: r.get(4)?,
                    bcount: r.get(5)?,
                    kind: r.get(6)?,
                    table_id: r.get::<_, Option<String>>(7)?.unwrap_or_default(),
                    row_id: r.get(8)?,
                    column_id: r.get(9)?,
                    value: serde_json::from_str::<JsonValue>(&r.get::<_, String>(10)?).unwrap_or(JsonValue::Null),
                    phys: r.get(11)?,
                    logical: r.get(12)?,
                    node: r.get(13)?,
                })
            })?.collect::<Result<Vec<_>, _>>()?;
            ops.extend(rows);
        }
        Ok(DeltaExport::Ops(ops))
    }

    pub(super) fn prune_delta(&mut self) -> DbResult<()> {
        let cap = match self.delta_cap {
            Some(c) => c as i64,
            None => return Ok(()),
        };
        let over = self.delta_count()? - cap;
        if over <= 0 {
            return Ok(());
        }
        let bundles: Vec<String> = {
            let mut stmt = self.conn.prepare(
                "SELECT bundle FROM _rn_delta GROUP BY bundle ORDER BY MIN(_seq_row) LIMIT 10000")?;
            stmt.query_map([], |r| r.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>()?
        };
        self.conn.execute("BEGIN IMMEDIATE", [])?;
        let res = (|| -> DbResult<()> {
            let mut removed: i64 = 0;
            for b in &bundles {
                let n = self.conn.execute("DELETE FROM _rn_delta WHERE bundle=?1", params![b])?;
                removed += n as i64;
                if removed >= over {
                    break;
                }
            }
            self.save_local_state()?;
            Ok(())
        })();
        match res {
            Ok(()) => {
                self.conn.execute("COMMIT", [])?;
                Ok(())
            }
            Err(e) => {
                let _ = self.conn.execute("ROLLBACK", []);
                Err(e)
            }
        }
    }

    // -- raw rows -------------------------------------------------------------------

    /// All rows of a table (including deleted/dup-hidden), keyed by row_id.

    pub fn snapshot_manifest(&self) -> DbResult<Manifest> {
        Ok(Manifest {
            vector: self.frontier()?,
            tables: self.tables()?,
            columns: self.all_columns()?,
        })
    }

    pub fn import_schema(&mut self, manifest: &Manifest) -> DbResult<()> {
        self.conn.execute("BEGIN IMMEDIATE", [])?;
        let res = (|| -> DbResult<()> {
            for t in &manifest.tables {
                let existing = self.table_by_id(&t.table_id)?;
                match existing {
                    None => {
                        self.conn.execute(
                            "INSERT INTO _rn_schema_tables(table_id,name,dedup_mode,dropped,ver_token) VALUES(?1,?2,?3,?4,?5)",
                            params![t.table_id, t.name, t.dedup_mode, if t.dropped { 1 } else { 0 }, t.ver_token])?;
                    }
                    Some(e) if t.ver_token.as_slice() > e.ver_token.as_slice() => {
                        self.conn.execute(
                            "UPDATE _rn_schema_tables SET name=?1,dedup_mode=?2,dropped=?3,ver_token=?4 WHERE table_id=?5",
                            params![t.name, t.dedup_mode, if t.dropped { 1 } else { 0 }, t.ver_token, t.table_id])?;
                    }
                    _ => {}
                }
            }
            for c in &manifest.columns {
                let exists: i64 = self.conn.query_row(
                    "SELECT COUNT(*) FROM _rn_schema_columns WHERE column_id=?1",
                    params![c.column_id], |r| r.get(0))?;
                if exists == 0 {
                    // Import under a fresh LOCAL ordinal (manifest ordinal is
                    // the sender's slot and may collide with a local column).
                    let local_ordinal = self.max_ordinal(&c.table_id)?;
                    self.conn.execute(
                        "INSERT INTO _rn_schema_columns(column_id,table_id,ordinal,name,kind,target_table_id,target_column_id,indexed,dropped,ver_token) \
                         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
                        params![c.column_id, c.table_id, local_ordinal, c.name, c.kind,
                                c.target_table_id, c.target_column_id,
                                if c.indexed { 1 } else { 0 },
                                if c.dropped { 1 } else { 0 }, c.ver_token])?;
                }
            }
            Ok(())
        })();
        match res {
            Ok(()) => {
                self.conn.execute("COMMIT", [])?;
                for t in &manifest.tables {
                    let _ = self.ensure_physical_table(&t.table_id);
                }
                Ok(())
            }
            Err(e) => {
                let _ = self.conn.execute("ROLLBACK", []);
                Err(e)
            }
        }
    }

    pub fn export_state_chunk(&self, table_id: &str, after: &str, limit: usize) -> DbResult<Vec<RowState>> {
        if !self.physical_exists(table_id)? {
            return Ok(Vec::new());
        }
        let cols = self.columns(table_id)?;
        if cols.is_empty() {
            return Ok(Vec::new());
        }
        let colsql = cols.iter().map(|c| format!("\"c{}\"", c.ordinal)).collect::<Vec<_>>().join(",");
        let sql = format!(
            "SELECT row_id,_deleted,_rn_ver,_del_origin,_del_seq,{colsql} FROM {} WHERE row_id>?1 ORDER BY row_id LIMIT ?2",
            qident(&phys_table_name(table_id)));
        let mut stmt = self.conn.prepare(&sql)?;
        let raw = stmt.query_map(params![after, limit as i64], |r| {
            let texts: Vec<Option<String>> = cols.iter().enumerate()
                .map(|(i, _)| r.get::<_, Option<String>>(5 + i).ok().flatten()).collect();
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?,
                r.get::<_, Option<Vec<u8>>>(2)?.unwrap_or_default(),
                r.get::<_, Option<String>>(3)?, r.get::<_, Option<i64>>(4)?, texts))
        })?.collect::<Result<Vec<_>, _>>()?;
        Ok(raw.into_iter().map(|(rid, deleted, ver, del_origin, del_seq, texts)| {
            self.make_row_state(table_id, &cols, rid, deleted != 0, &ver, del_origin, del_seq, &texts)
        }).collect())
    }

    pub fn export_state_by_keys(&self, table_id: &str, row_ids: &[String]) -> DbResult<Vec<RowState>> {
        if row_ids.is_empty() || !self.physical_exists(table_id)? {
            return Ok(Vec::new());
        }
        let cols = self.columns(table_id)?;
        if cols.is_empty() {
            return Ok(Vec::new());
        }
        let colsql = cols.iter().map(|c| format!("\"c{}\"", c.ordinal)).collect::<Vec<_>>().join(",");
        let ph = row_ids.iter().map(|_| "?").collect::<Vec<_>>().join(",");
        let sql = format!(
            "SELECT row_id,_deleted,_rn_ver,_del_origin,_del_seq,{colsql} FROM {} WHERE row_id IN ({ph}) ORDER BY row_id",
            qident(&phys_table_name(table_id)));
        let mut stmt = self.conn.prepare(&sql)?;
        let raw = stmt.query_map(rusqlite::params_from_iter(row_ids.iter()), |r| {
            let texts: Vec<Option<String>> = cols.iter().enumerate()
                .map(|(i, _)| r.get::<_, Option<String>>(5 + i).ok().flatten()).collect();
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?,
                r.get::<_, Option<Vec<u8>>>(2)?.unwrap_or_default(),
                r.get::<_, Option<String>>(3)?, r.get::<_, Option<i64>>(4)?, texts))
        })?.collect::<Result<Vec<_>, _>>()?;
        Ok(raw.into_iter().map(|(rid, deleted, ver, del_origin, del_seq, texts)| {
            self.make_row_state(table_id, &cols, rid, deleted != 0, &ver, del_origin, del_seq, &texts)
        }).collect())
    }

    fn make_row_state(&self, table_id: &str, cols: &[ColumnInfo], row_id: String, deleted: bool,
                      ver_blob: &[u8], del_origin: Option<String>, del_seq: Option<i64>,
                      texts: &[Option<String>]) -> RowState {
        let ncols = cols.iter().map(|c| c.ordinal as usize + 1).max().unwrap_or(0);
        let (tokens_by_ordinal, deleted_token) = ver_decode(ver_blob, ncols);
        let mut values = BTreeMap::new();
        let mut tokens = BTreeMap::new();
        for (i, c) in cols.iter().enumerate() {
            let v = match &texts.get(i).cloned().flatten() {
                Some(txt) => serde_json::from_str::<JsonValue>(txt)
                    .map(|j| tagged_to_value(&j).unwrap_or(Value::Null)).unwrap_or(Value::Null),
                None => Value::Null,
            };
            values.insert(c.column_id.clone(), v);
            tokens.insert(c.column_id.clone(), tokens_by_ordinal.get(&c.ordinal).copied().unwrap_or(ZERO_TOKEN));
        }
        RowState {
            table_id: table_id.to_string(), row_id, deleted, del_origin, del_seq,
            values, tokens, deleted_token,
        }
    }

    pub fn changed_count(&self) -> DbResult<i64> {
        Ok(self.conn.query_row("SELECT COUNT(*) FROM _rn_changed", [], |r| r.get(0))?)
    }

    pub fn changed_row_keys(&self, from_vec: &BTreeMap<String, i64>) -> DbResult<Vec<(String, String)>> {
        let mut keys: BTreeSet<(String, String)> = BTreeSet::new();
        for (origin, fseq) in self.frontier()? {
            let want = from_vec.get(&origin).copied().unwrap_or(0);
            if want >= fseq {
                continue;
            }
            let mut stmt = self.conn.prepare(
                "SELECT table_id,row_id FROM _rn_changed WHERE origin=?1 AND max_seq>?2")?;
            let rows = stmt.query_map(params![origin, want], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?.collect::<Result<Vec<_>, _>>()?;
            for k in rows {
                keys.insert(k);
            }
        }
        Ok(keys.into_iter().collect())
    }

    pub fn import_state_rows(&mut self, rows: &[RowState]) -> DbResult<usize> {
        if rows.is_empty() {
            return Ok(0);
        }
        self.conn.execute("BEGIN IMMEDIATE", [])?;
        let res = (|| -> DbResult<usize> {
            // per-table cache for the duration of this call (schema queries once).
            // Tokens/values arrive keyed by global column_id and are translated
            // into this node's local ordinal slots here.
            struct TCache {
                ncols: usize,
                cols: Vec<ColumnInfo>,
            }
            let mut cache: HashMap<String, TCache> = HashMap::new();
            let mut affected_exact: Vec<(String, String)> = Vec::new();
            for row in rows {
                self.maybe_fail()?;
                let table_id = &row.table_id;
                if !cache.contains_key(table_id) {
                    self.ensure_physical_table(table_id)?;
                    let cols = self.columns(table_id)?;
                    let ncols = self.max_ordinal(table_id)? as usize;
                    cache.insert(table_id.clone(), TCache { ncols, cols });
                }
                let (ncols, cols) = {
                    let c = cache.get(table_id).unwrap();
                    (c.ncols, c.cols.clone())
                };
                let dt = qident(&phys_table_name(table_id));
                let local_ver: Option<Vec<u8>> = self.conn.query_row(
                    &format!("SELECT _rn_ver FROM {dt} WHERE row_id=?1"), params![row.row_id],
                    |r| r.get(0)).ok();
                if local_ver.is_none() {
                    let mut local_tokens: BTreeMap<i64, Token> = BTreeMap::new();
                    for c in &cols {
                        if let Some(t) = row.tokens.get(&c.column_id) {
                            local_tokens.insert(c.ordinal, *t);
                        }
                    }
                    local_tokens.insert(-1, row.deleted_token);
                    let blob = ver_encode(&local_tokens, ncols);
                    // Single multi-column INSERT (shell + per-column UPDATEs
                    // bloat pages badly on bulk snapshot import).
                    let mut bind: Vec<Box<dyn rusqlite::types::ToSql>> = vec![
                        Box::new(row.row_id.clone()),
                        Box::new(if row.deleted { 1i64 } else { 0i64 }),
                        Box::new(blob),
                        Box::new(row.del_origin.clone()),
                        Box::new(row.del_seq),
                    ];
                    let mut colsql = String::new();
                    let mut phsql = String::new();
                    for (i, c) in cols.iter().enumerate() {
                        let v = row.values.get(&c.column_id).unwrap_or(&Value::Null);
                        bind.push(Box::new(value_to_tagged(v).to_string()));
                        colsql.push_str(&format!(",{}", qident(&format!("c{}", c.ordinal))));
                        phsql.push_str(&format!(",?{}", 6 + i));
                    }
                    self.conn.execute(
                        &format!("INSERT INTO {dt}(row_id,_deleted,_rn_ver,_del_origin,_del_seq{colsql}) VALUES(?1,?2,?3,?4,?5{phsql})"),
                        rusqlite::params_from_iter(bind.iter()))?;
                } else {
                    let (lver, ldel) = ver_decode(local_ver.as_deref().unwrap_or(&[]), ncols.max(1));
                    let mut merged = lver.clone();
                    merged.insert(-1, ldel); // preserve deleted token across re-encode
                    let mut changed = false;
                    for c in &cols {
                        let rt = row.tokens.get(&c.column_id).copied().unwrap_or(ZERO_TOKEN);
                        let lt = lver.get(&c.ordinal).copied().unwrap_or(ZERO_TOKEN);
                        if rt > lt {
                            let v = row.values.get(&c.column_id).unwrap_or(&Value::Null);
                            self.conn.execute(
                                &format!("UPDATE {dt} SET {}=?1 WHERE row_id=?2", qident(&format!("c{}", c.ordinal))),
                                params![value_to_tagged(v).to_string(), row.row_id])?;
                            merged.insert(c.ordinal, rt);
                            changed = true;
                        }
                    }
                    if row.deleted_token > ldel {
                        merged.insert(-1, row.deleted_token);
                        self.conn.execute(
                            &format!("UPDATE {dt} SET _deleted=?1,_del_origin=?2,_del_seq=?3 WHERE row_id=?4"),
                            params![if row.deleted { 1 } else { 0 }, row.del_origin, row.del_seq, row.row_id])?;
                        changed = true;
                    }
                    if changed {
                        self.conn.execute(
                            &format!("UPDATE {dt} SET _rn_ver=?1 WHERE row_id=?2"),
                            params![ver_encode(&merged, ncols), row.row_id])?;
                    }
                }
                if self.table_by_id(table_id)?.map(|t| t.dedup_mode == "exact").unwrap_or(false) {
                    affected_exact.push((table_id.clone(), row.row_id.clone()));
                }
            }
            let exact_tables: BTreeSet<String> = affected_exact.iter().map(|(t, _)| t.clone()).collect();
            for (t, rid) in &affected_exact {
                self.refresh_row_hash(t, rid)?;
            }
            for t in &exact_tables {
                self.recompute_dup(t)?;
            }
            Ok(rows.len())
        })();
        match res {
            Ok(n) => {
                self.conn.execute("COMMIT", [])?;
                Ok(n)
            }
            Err(e) => {
                let _ = self.conn.execute("ROLLBACK", []);
                Err(e)
            }
        }
    }

    pub fn pull_snapshot_from(&mut self, src: &Database, chunk_rows: usize,
                              max_chunks: Option<usize>, crash_after_chunks: Option<usize>) -> DbResult<TransferStats> {
        let manifest = src.snapshot_manifest()?;
        self.import_schema(&manifest)?;
        let mut stats = TransferStats::default();
        let mut chunks_done = 0usize;
        for t in &manifest.tables {
            let table_id = &t.table_id;
            let after: String = self.conn.query_row(
                "SELECT cursor FROM _rn_transfer WHERE stream='pull' AND table_id=?1",
                params![table_id], |r| r.get(0)).unwrap_or_default();
            let mut after = after;
            loop {
                if let Some(mc) = max_chunks {
                    if chunks_done >= mc {
                        return Ok(stats);
                    }
                }
                let rows = src.export_state_chunk(table_id, &after, chunk_rows)?;
                if rows.is_empty() {
                    break;
                }
                stats.bytes += rows.iter().map(|r| r.values.values().map(|v| value_to_tagged(v).to_string().len()).sum::<usize>() + r.tokens.len() * 12).sum::<usize>();
                self.import_state_rows(&rows)?;
                stats.rows += rows.len();
                stats.chunks += 1;
                chunks_done += 1;
                after = rows.last().unwrap().row_id.clone();
                self.conn.execute(
                    "INSERT INTO _rn_transfer(stream,table_id,cursor,manifest_json) VALUES('pull',?1,?2,?3) \
                     ON CONFLICT(stream,table_id) DO UPDATE SET cursor=excluded.cursor,manifest_json=excluded.manifest_json",
                    params![table_id, after, serde_json::to_string(&manifest.vector)?])?;
                if let Some(ca) = crash_after_chunks {
                    if chunks_done >= ca {
                        return err("crash during snapshot pull (cursor persisted)".to_string());
                    }
                }
            }
            self.conn.execute(
                "DELETE FROM _rn_transfer WHERE stream='pull' AND table_id=?1",
                params![table_id])?;
        }
        self.merge_frontier(&manifest.vector)?;
        // Full snapshot establishes coverage, with floor raised to match.
        for (o, s) in &manifest.vector {
            self.conn.execute(
                "INSERT INTO _rn_covered(origin,seq) VALUES(?1,?2) \
                 ON CONFLICT(origin) DO UPDATE SET seq=MAX(seq,excluded.seq)", params![o, s])?;
            self.conn.execute(
                "INSERT INTO _rn_changed_floor(origin,seq) VALUES(?1,?2) \
                 ON CONFLICT(origin) DO UPDATE SET seq=MAX(seq,excluded.seq)", params![o, s])?;
        }
        Ok(stats)
    }

    pub fn pull_changed_rows_from(&mut self, src: &Database, from_vec: &BTreeMap<String, i64>) -> DbResult<TransferStats> {
        let manifest = src.snapshot_manifest()?;
        self.import_schema(&manifest)?;
        let keys = src.changed_row_keys(from_vec)?;
        let mut stats = TransferStats::default();
        let mut by_table: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (t, rid) in keys {
            by_table.entry(t).or_default().push(rid);
        }
        for (table_id, rids) in &by_table {
            for chunk in rids.chunks(512) {
                let rows = src.export_state_by_keys(table_id, chunk)?;
                stats.bytes += rows.iter().map(|r| r.tokens.len() * 12 + 64).sum::<usize>();
                self.import_state_rows(&rows)?;
                stats.rows += rows.len();
                stats.chunks += 1;
            }
        }
        self.merge_frontier(&manifest.vector)?;
        Ok(stats)
    }

    // -- members / GC ----------------------------------------------------------------------

    pub fn set_member_ack(&self, node_id: &str, vec: &BTreeMap<String, i64>, retired: bool) -> DbResult<()> {
        self.conn.execute(
            "INSERT INTO _rn_members(node_id,ack_json,retired) VALUES(?1,?2,?3) \
             ON CONFLICT(node_id) DO UPDATE SET ack_json=excluded.ack_json,retired=MAX(retired,excluded.retired)",
            params![node_id, serde_json::to_string(vec)?, if retired { 1 } else { 0 }])?;
        Ok(())
    }

    pub fn gc_horizon(&self) -> DbResult<BTreeMap<String, i64>> {
        let mut stmt = self.conn.prepare("SELECT node_id,ack_json,retired FROM _rn_members")?;
        let members = stmt.query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)? != 0))
        })?.collect::<Result<Vec<_>, _>>()?;
        drop(stmt);
        let mut actives: Vec<BTreeMap<String, i64>> = Vec::new();
        for (n, ack, retired) in &members {
            if *retired || n == "genesis" || *n == self.node_id {
                continue;
            }
            actives.push(serde_json::from_str(ack).unwrap_or_default());
        }
        actives.push(self.frontier()?);
        let mut origins: BTreeSet<String> = BTreeSet::new();
        for a in &actives {
            origins.extend(a.keys().cloned());
        }
        let mut horizon = BTreeMap::new();
        for o in origins {
            horizon.insert(o.clone(), actives.iter().map(|a| a.get(&o).copied().unwrap_or(0)).min().unwrap_or(0));
        }
        Ok(horizon)
    }

    pub fn gc_tombstones(&mut self) -> DbResult<usize> {
        let horizon = self.gc_horizon()?;
        let mut dropped = 0usize;
        for t in self.tables()? {
            if !self.physical_exists(&t.table_id)? {
                continue;
            }
            let dt = qident(&phys_table_name(&t.table_id));
            let victims: Vec<String> = {
                let mut stmt = self.conn.prepare(&format!(
                    "SELECT row_id,_del_origin,_del_seq FROM {dt} WHERE _deleted=1"))?;
                let rows = stmt.query_map([], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, Option<i64>>(2)?))
                })?.collect::<Result<Vec<_>, _>>()?;
                rows.into_iter()
                    .filter(|(_, o, s)| {
                        let (o, s) = match (o, s) { (Some(o), Some(s)) => (o.clone(), *s), _ => return false };
                        horizon.get(&o).copied().unwrap_or(0) >= s
                    })
                    .map(|(rid, _, _)| rid)
                    .collect()
            };
            if !victims.is_empty() {
                self.conn.execute("BEGIN IMMEDIATE", [])?;
                for v in &victims {
                    self.conn.execute(&format!("DELETE FROM {dt} WHERE row_id=?1"), params![v])?;
                }
                self.conn.execute("COMMIT", [])?;
                dropped += victims.len();
            }
        }
        if dropped > 0 {
            let _ = self.conn.execute("PRAGMA incremental_vacuum(1024)", []);
        }
        Ok(dropped)
    }

    pub fn gc_changed_index(&mut self) -> DbResult<usize> {
        let horizon = self.gc_horizon()?;
        self.conn.execute("BEGIN IMMEDIATE", [])?;
        let res = (|| -> DbResult<usize> {
            let mut dropped = 0usize;
            for (origin, hseq) in &horizon {
                let n = self.conn.execute(
                    "DELETE FROM _rn_changed WHERE origin=?1 AND max_seq<=?2",
                    params![origin, hseq])?;
                dropped += n;
                if *hseq > 0 {
                    self.conn.execute(
                        "INSERT INTO _rn_changed_floor(origin,seq) VALUES(?1,?2) \
                         ON CONFLICT(origin) DO UPDATE SET seq=MAX(seq,excluded.seq)",
                        params![origin, hseq])?;
                }
            }
            Ok(dropped)
        })();
        match res {
            Ok(n) => {
                self.conn.execute("COMMIT", [])?;
                Ok(n)
            }
            Err(e) => {
                let _ = self.conn.execute("ROLLBACK", []);
                Err(e)
            }
        }
    }

    pub fn all_delta_ops(&self) -> DbResult<Vec<Op>> {
        let mut stmt = self.conn.prepare(
            "SELECT op_id,origin,seq,kind,table_id,row_id,column_id,value_json,phys,logical,node,bidx,bcount,bundle \
             FROM _rn_delta ORDER BY _seq_row ASC",
        )?;
        let rows = stmt
            .query_map([], |r| {
                let vstr: String = r.get(7)?;
                let val: JsonValue = serde_json::from_str(&vstr).unwrap_or(JsonValue::Null);
                Ok(Op {
                    op_id: r.get(0)?,
                    origin: r.get(1)?,
                    seq: r.get(2)?,
                    kind: r.get(3)?,
                    table_id: r.get(4)?,
                    row_id: r.get(5)?,
                    column_id: r.get(6)?,
                    value: val,
                    phys: r.get(8)?,
                    logical: r.get(9)?,
                    node: r.get(10)?,
                    bidx: r.get(11)?,
                    bcount: r.get(12)?,
                    bundle: r.get(13)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn ops_since(&self, origin: &str, after_seq: i64) -> DbResult<Vec<Op>> {
        let mut stmt = self.conn.prepare(
            "SELECT op_id,origin,seq,kind,table_id,row_id,column_id,value_json,phys,logical,node,bidx,bcount,bundle \
             FROM _rn_delta WHERE origin=?1 AND seq>?2 ORDER BY seq ASC",
        )?;
        let rows = stmt
            .query_map(params![origin, after_seq], |r| {
                let vstr: String = r.get(7)?;
                let val: JsonValue = serde_json::from_str(&vstr).unwrap_or(JsonValue::Null);
                Ok(Op {
                    op_id: r.get(0)?,
                    origin: r.get(1)?,
                    seq: r.get(2)?,
                    kind: r.get(3)?,
                    table_id: r.get(4)?,
                    row_id: r.get(5)?,
                    column_id: r.get(6)?,
                    value: val,
                    phys: r.get(8)?,
                    logical: r.get(9)?,
                    node: r.get(10)?,
                    bidx: r.get(11)?,
                    bcount: r.get(12)?,
                    bundle: r.get(13)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

}
