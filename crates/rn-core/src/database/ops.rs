use super::codec::{err, tagged_to_value, value_to_tagged, ver_decode, ver_encode, DbError, DbResult, Value, ZERO_TOKEN};
use super::sql::op_order;
use super::types::{Action, Bundle, ColumnSpec, Op, DELETED_COL, KIND_CREATE, KIND_SET};
use super::{new_id, phys_table_name, qident, Database};
use rusqlite::params;
use serde_json::{json, Value as JsonValue};
use std::collections::{BTreeMap, BTreeSet};

#[allow(dead_code)]
impl Database {
    pub fn make_bundle(&mut self, actions: &[Action]) -> DbResult<Bundle> {
        self.make_bundle_phys(actions, None)
    }

    pub fn make_bundle_phys(&mut self, actions: &[Action], phys: Option<i64>) -> DbResult<Bundle> {
        let (p, l, node) = self.tick(phys);
        let bundle_id = new_id();
        let mut flat: Vec<(String, String, String, Option<String>, JsonValue)> = Vec::new();
        for act in actions {
            match act {
                Action::Create { table_id, row_id, values } => {
                    flat.push((KIND_CREATE.into(), table_id.clone(), row_id.clone(), None, json!({"t": "null"})));
                    for (col_id, val) in values {
                        let resolved = self.resolve_value_for_column(table_id, col_id, val)?;
                        flat.push((KIND_SET.into(), table_id.clone(), row_id.clone(),
                                   Some(col_id.clone()), value_to_tagged(&resolved)));
                    }
                }
                Action::Set { table_id, row_id, column_id, value } => {
                    let resolved = if column_id == DELETED_COL {
                        value.clone()
                    } else {
                        self.resolve_value_for_column(table_id, column_id, value)?
                    };
                    flat.push((KIND_SET.into(), table_id.clone(), row_id.clone(),
                               Some(column_id.clone()), value_to_tagged(&resolved)));
                }
            }
        }
        let bcount = flat.len() as i64;
        let mut ops = Vec::new();
        for (i, (kind, table_id, row_id, column_id, value)) in flat.into_iter().enumerate() {
            ops.push(self.new_op(bundle_id.clone(), i as i64, bcount, kind, table_id,
                                 Some(row_id), column_id, value, p, l, &node));
        }
        Ok(Bundle { bundle_id, ops })
    }

    fn resolve_value_for_column(&self, table_id: &str, column_id: &str, val: &Value) -> DbResult<Value> {
        if let Value::RefKey(key) = val {
            if let Some(col) = self.column_by_id(column_id)? {
                if let (Some(tt), Some(tc)) = (col.target_table_id.clone(), col.target_column_id.clone()) {
                    return self.resolve_ref_value(&tt, &tc, key);
                }
            }
            let _ = table_id;
            return Ok(Value::Ref { uuid: None, key: key.clone() });
        }
        Ok(val.clone())
    }

    fn new_op(&mut self, bundle: String, bidx: i64, bcount: i64, kind: String, table_id: String,
              row_id: Option<String>, column_id: Option<String>, value: JsonValue,
              phys: i64, logical: i64, node: &str) -> Op {
        let op = Op {
            op_id: new_id(),
            bundle,
            bidx,
            bcount,
            origin: self.node_id.clone(),
            seq: self.next_seq,
            kind,
            table_id,
            row_id,
            column_id,
            value,
            phys,
            logical,
            node: node.to_string(),
        };
        self.next_seq += 1;
        op
    }

    // schema bundles

    pub fn add_table(&mut self, name: &str, columns: &[ColumnSpec], dedup_mode: &str) -> DbResult<(Bundle, String, Vec<String>)> {
        let table_id = new_id();
        let mut col_ids = Vec::new();
        for _ in columns {
            col_ids.push(new_id());
        }
        let (p, l, node) = self.tick(None);
        let bundle_id = new_id();
        let mut ops = Vec::new();
        ops.push(self.new_op(bundle_id.clone(), 0, 1 + columns.len() as i64, "schema_add_table".into(),
                             table_id.clone(), None, None,
                             json!({"name": name, "dedup_mode": dedup_mode}), p, l, &node));
        for (i, (spec, col_id)) in columns.iter().zip(col_ids.iter()).enumerate() {
            let (tt, tc) = self.resolve_fk_ids(spec)?;
            ops.push(self.new_op(bundle_id.clone(), 1 + i as i64, 1 + columns.len() as i64,
                                 "schema_add_column".into(), table_id.clone(), None, Some(col_id.clone()),
                                 json!({"ordinal": i as i64, "name": spec.name, "kind": spec.kind,
                                        "target_table_id": tt, "target_column_id": tc}),
                                 p, l, &node));
        }
        Ok((Bundle { bundle_id, ops }, table_id, col_ids))
    }

    fn resolve_fk_ids(&self, spec: &ColumnSpec) -> DbResult<(Option<String>, Option<String>)> {
        match (&spec.target_table, &spec.target_column) {
            (Some(tt), Some(tc)) => {
                let t = self.resolve_table(tt)?;
                let c = self.resolve_column(&t.table_id, tc)?;
                Ok((Some(t.table_id), Some(c.column_id)))
            }
            _ => Ok((None, None)),
        }
    }

    pub fn add_column(&mut self, table_ref: &str, spec: &ColumnSpec) -> DbResult<(Bundle, String)> {
        let table = self.resolve_table(table_ref)?;
        let ordinal = self.max_ordinal(&table.table_id)?;
        let column_id = new_id();
        let (tt, tc) = self.resolve_fk_ids(spec)?;
        let (p, l, node) = self.tick(None);
        let bundle_id = new_id();
        let op = self.new_op(bundle_id.clone(), 0, 1, "schema_add_column".into(), table.table_id.clone(),
                             None, Some(column_id.clone()),
                             json!({"ordinal": ordinal, "name": spec.name, "kind": spec.kind,
                                    "target_table_id": tt, "target_column_id": tc}),
                             p, l, &node);
        Ok((Bundle { bundle_id, ops: vec![op] }, column_id))
    }

    fn schema_op(&mut self, kind: &str, table_id: &str, column_id: Option<String>, value: JsonValue) -> Bundle {
        let (p, l, node) = self.tick(None);
        let bundle_id = new_id();
        let op = self.new_op(bundle_id.clone(), 0, 1, kind.into(), table_id.into(), None, column_id, value, p, l, &node);
        Bundle { bundle_id, ops: vec![op] }
    }

    pub fn rename_table(&mut self, table_ref: &str, new_name: &str) -> DbResult<Bundle> {
        let t = self.resolve_table(table_ref)?;
        Ok(self.schema_op("schema_rename_table", &t.table_id, None, json!({"new_name": new_name})))
    }

    pub fn drop_table(&mut self, table_ref: &str) -> DbResult<Bundle> {
        let t = self.resolve_table(table_ref)?;
        Ok(self.schema_op("schema_drop_table", &t.table_id, None, json!({})))
    }

    pub fn rename_column(&mut self, table_ref: &str, column_ref: &str, new_name: &str) -> DbResult<Bundle> {
        let t = self.resolve_table(table_ref)?;
        let c = self.resolve_column(&t.table_id, column_ref)?;
        Ok(self.schema_op("schema_rename_column", &t.table_id, Some(c.column_id),
                          json!({"new_name": new_name, "ordinal": c.ordinal})))
    }

    pub fn drop_column(&mut self, table_ref: &str, column_ref: &str) -> DbResult<Bundle> {
        let t = self.resolve_table(table_ref)?;
        let c = self.resolve_column(&t.table_id, column_ref)?;
        Ok(self.schema_op("schema_drop_column", &t.table_id, Some(c.column_id),
                          json!({"ordinal": c.ordinal})))
    }

    pub fn set_column_indexed(&mut self, table_ref: &str, column_ref: &str, indexed: bool) -> DbResult<Bundle> {
        let t = self.resolve_table(table_ref)?;
        let c = self.resolve_column(&t.table_id, column_ref)?;
        Ok(self.schema_op("schema_set_column_indexed", &t.table_id, Some(c.column_id),
                          json!({"indexed": indexed})))
    }

    // -- apply -------------------------------------------------------------------

    pub(super) fn maybe_fail(&mut self) -> DbResult<()> {
        if let Some(limit) = self.fail_after {
            self.apply_counter += 1;
            if self.apply_counter > limit {
                return err("injected failure mid-transaction".to_string());
            }
        }
        Ok(())
    }

    pub fn apply_local(&mut self, bundle: Bundle) -> DbResult<bool> {
        self.apply_bundle(bundle)
    }

    pub fn apply_bundle(&mut self, bundle: Bundle) -> DbResult<bool> {
        let mut ops = bundle.ops.clone();
        for op in &mut ops {
            if op.bundle.is_empty() {
                op.bundle = bundle.bundle_id.clone();
            }
        }
        ops.sort_by_key(|o| (op_order(&o.kind), o.bidx));
        self.apply_counter = 0;
        self.conn.execute("BEGIN IMMEDIATE", [])?;
        let result = (|| -> DbResult<bool> {
            let already: i64 = self.conn.query_row(
                "SELECT COUNT(*) FROM _rn_applied_bundles WHERE bundle=?1",
                params![bundle.bundle_id], |r| r.get(0))?;
            if already > 0 {
                return Ok(false);
            }
            let mut origins: BTreeSet<String> = BTreeSet::new();
            let mut affected_tables: BTreeSet<String> = BTreeSet::new();
            let mut affected_rows: Vec<(String, String)> = Vec::new();
            for op in &ops {
                self.maybe_fail()?;
                self.insert_delta(op)?;
                self.observe(op.phys, op.logical);
                origins.insert(op.origin.clone());
                if !op.table_id.is_empty() {
                    affected_tables.insert(op.table_id.clone());
                }
                if let Some(rid) = &op.row_id {
                    affected_rows.push((op.table_id.clone(), rid.clone()));
                }
                self.apply_op(op)?;
            }
            self.conn.execute("INSERT OR IGNORE INTO _rn_applied_bundles(bundle) VALUES(?1)",
                              params![bundle.bundle_id])?;
            self.conn.execute("DELETE FROM _rn_inbox WHERE bundle=?1", params![bundle.bundle_id])?;
            self.bump_frontier(&origins)?;
            self.bump_covered(&origins)?;
            self.save_local_state()?;
            // exact-dedup maintenance for affected exact-mode tables
            for t in &affected_tables {
                if self.table_by_id(t)?.map(|x| x.dedup_mode == "exact").unwrap_or(false) {
                    for (tt, rid) in &affected_rows {
                        if tt == t {
                            self.refresh_row_hash(t, rid)?;
                        }
                    }
                    self.recompute_dup(t)?;
                }
            }
            Ok(true)
        })();
        match result {
            Ok(v) => {
                self.conn.execute("COMMIT", [])?;
                if v {
                    self.prune_delta()?;
                }
                Ok(v)
            }
            Err(e) => {
                let _ = self.conn.execute("ROLLBACK", []);
                let _ = self.reload_local_state();
                Err(e)
            }
        }
    }

    pub(super) fn insert_delta(&self, op: &Op) -> DbResult<()> {
        self.conn.execute(
            "INSERT OR IGNORE INTO _rn_delta(op_id,origin,seq,bundle,bidx,bcount,kind,table_id,row_id,column_id,value_json,phys,logical,node) \
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)",
            params![op.op_id, op.origin, op.seq, op.bundle, op.bidx, op.bcount, op.kind,
                    op.table_id, op.row_id, op.column_id, op.value.to_string(),
                    op.phys, op.logical, op.node],
        )?;
        Ok(())
    }

    pub(super) fn apply_op(&mut self, op: &Op) -> DbResult<()> {
        if op.kind.starts_with("schema_") {
            return self.apply_schema_op(op);
        }
        // changed-row touch for data ops (win or lose)
        if let Some(rid) = &op.row_id {
            self.conn.execute(
                "INSERT INTO _rn_changed(table_id,row_id,origin,max_seq) VALUES(?1,?2,?3,?4) \
                 ON CONFLICT(table_id,row_id,origin) DO UPDATE SET max_seq=MAX(max_seq,excluded.max_seq)",
                params![op.table_id, rid, op.origin, op.seq])?;
        }
        match op.kind.as_str() {
            KIND_CREATE => {
                self.ensure_physical_table(&op.table_id)?;
                let rid = op.row_id.clone().unwrap_or_default();
                self.insert_shell(&op.table_id, &rid)?;
                Ok(())
            }
            KIND_SET => self.apply_set_cell(op),
            _ => err(format!("unknown op kind: {}", op.kind)),
        }
    }

    pub(super) fn insert_shell(&self, table_id: &str, rid: &str) -> DbResult<()> {
        if !self.physical_exists(table_id)? {
            return Ok(());
        }
        let covered = self.max_ordinal(table_id)? as usize;
        let blob = ver_encode(&BTreeMap::new(), covered);
        self.conn.execute(
            &format!("INSERT OR IGNORE INTO {}(row_id,_deleted,_rn_ver) VALUES(?1,0,?2)",
                     qident(&phys_table_name(table_id))),
            params![rid, blob],
        )?;
        Ok(())
    }

    fn apply_set_cell(&mut self, op: &Op) -> DbResult<()> {
        let table_id = &op.table_id;
        let rid = op.row_id.clone().unwrap_or_default();
        let col_id = op.column_id.clone().unwrap_or_default();
        self.ensure_physical_table(table_id)?;
        self.insert_shell(table_id, &rid)?;
        let tok = op.token();
        let (versions, del_tok) = {
            let blob: Option<Vec<u8>> = self.conn.query_row(
                &format!("SELECT _rn_ver FROM {} WHERE row_id=?1", qident(&phys_table_name(table_id))),
                params![rid], |r| r.get(0))?;
            ver_decode(blob.as_deref().unwrap_or(&[]), self.max_ordinal(table_id)? as usize)
        };
        let dt = qident(&phys_table_name(table_id));
        let covered = self.max_ordinal(table_id)? as usize;
        if col_id == DELETED_COL {
            if tok <= del_tok {
                return Ok(());
            }
            let mut v = versions.clone();
            v.insert(-1, tok);
            let deleted = op.value.get("v").and_then(|x| x.as_bool()).unwrap_or(false)
                || tagged_to_value(&op.value).map(|x| x == Value::Bool(true)).unwrap_or(false);
            self.conn.execute(
                &format!("UPDATE {} SET _rn_ver=?1,_deleted=?2,_del_origin=?3,_del_seq=?4 WHERE row_id=?5", dt),
                params![ver_encode(&v, covered), if deleted { 1 } else { 0 }, op.origin, op.seq, rid],
            )?;
            return Ok(());
        }
        let col = self.column_by_id(&col_id)?
            .ok_or_else(|| DbError(format!("unknown column id {col_id} (schema op not yet applied?)")))?;
        let ordinal = col.ordinal;
        if tok <= versions.get(&ordinal).copied().unwrap_or(ZERO_TOKEN) {
            return Ok(());
        }
        let mut v = versions.clone();
        v.insert(ordinal, tok);
        // Preserve the deleted-flag token across re-encode (lab bug #7).
        v.insert(-1, del_tok);
        self.conn.execute(
            &format!("UPDATE {} SET {}=?1,_rn_ver=?2 WHERE row_id=?3", dt, qident(&format!("c{ordinal}"))),
            params![op.value.to_string(), ver_encode(&v, covered), rid],
        )?;
        Ok(())
    }

    fn apply_schema_op(&mut self, op: &Op) -> DbResult<()> {
        let tok = op.token();
        let tok_vec: Vec<u8> = tok.to_vec();
        match op.kind.as_str() {
            "schema_add_table" => {
                let name = op.value.get("name").and_then(|x| x.as_str()).unwrap_or("");
                let dedup = op.value.get("dedup_mode").and_then(|x| x.as_str()).unwrap_or("none");
                self.conn.execute(
                    "INSERT OR IGNORE INTO _rn_schema_tables(table_id,name,dedup_mode,dropped,ver_token) VALUES(?1,?2,?3,0,?4)",
                    params![op.table_id, name, dedup, tok_vec])?;
            }
            "schema_add_column" => {
                let col_id = op.column_id.clone().unwrap_or_default();
                // Ordinal is a LOCAL slot assigned on first sight; concurrent
                // adds on different nodes legitimately get different local
                // ordinals for different columns. Global identity is column_id.
                let ordinal = self.max_ordinal(&op.table_id)?;
                let name = op.value.get("name").and_then(|x| x.as_str()).unwrap_or("");
                let kind = op.value.get("kind").and_then(|x| x.as_str()).unwrap_or("text");
                let tt = op.value.get("target_table_id").and_then(|x| x.as_str()).map(|s| s.to_string());
                let tc = op.value.get("target_column_id").and_then(|x| x.as_str()).map(|s| s.to_string());
                let indexed = op.value.get("indexed").and_then(|x| x.as_bool()).unwrap_or(false);
                // Ordinal is carried in the op: a peer that already learned
                // this column (same id) keeps one registry row; bundle guard
                // makes whole-op reapply a no-op in practice.
                let exists: i64 = self.conn.query_row(
                    "SELECT COUNT(*) FROM _rn_schema_columns WHERE column_id=?1",
                    params![col_id], |r| r.get(0))?;
                if exists == 0 {
                    self.conn.execute(
                        "INSERT INTO _rn_schema_columns(column_id,table_id,ordinal,name,kind,target_table_id,target_column_id,indexed,dropped,ver_token) \
                         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,0,?9)",
                        params![col_id, op.table_id, ordinal, name, kind, tt, tc, if indexed { 1 } else { 0 }, tok_vec])?;
                }
                self.ensure_physical_table(&op.table_id)?;
            }
            "schema_rename_table" => {
                if let Some(t) = self.table_by_id(&op.table_id)? {
                    if tok_vec.as_slice() > t.ver_token.as_slice() {
                        let nn = op.value.get("new_name").and_then(|x| x.as_str()).unwrap_or("");
                        self.conn.execute(
                            "UPDATE _rn_schema_tables SET name=?1,ver_token=?2 WHERE table_id=?3",
                            params![nn, tok_vec, op.table_id])?;
                    }
                }
            }
            "schema_drop_table" => {
                if let Some(t) = self.table_by_id(&op.table_id)? {
                    if tok_vec.as_slice() > t.ver_token.as_slice() {
                        self.conn.execute(
                            "UPDATE _rn_schema_tables SET dropped=1,ver_token=?1 WHERE table_id=?2",
                            params![tok_vec, op.table_id])?;
                    }
                }
            }
            "schema_rename_column" => {
                let col_id = op.column_id.clone().unwrap_or_default();
                if let Some(c) = self.column_by_id(&col_id)? {
                    if tok_vec.as_slice() > c.ver_token.as_slice() {
                        let nn = op.value.get("new_name").and_then(|x| x.as_str()).unwrap_or("");
                        self.conn.execute(
                            "UPDATE _rn_schema_columns SET name=?1,ver_token=?2 WHERE column_id=?3",
                            params![nn, tok_vec, col_id])?;
                    }
                }
            }
            "schema_drop_column" => {
                let col_id = op.column_id.clone().unwrap_or_default();
                if let Some(c) = self.column_by_id(&col_id)? {
                    if tok_vec.as_slice() > c.ver_token.as_slice() {
                        self.conn.execute(
                            "UPDATE _rn_schema_columns SET dropped=1,ver_token=?1 WHERE column_id=?2",
                            params![tok_vec, col_id])?;
                    }
                }
                self.ensure_physical_table(&op.table_id)?;
            }
            "schema_set_column_indexed" => {
                let col_id = op.column_id.clone().unwrap_or_default();
                if let Some(c) = self.column_by_id(&col_id)? {
                    if tok_vec.as_slice() > c.ver_token.as_slice() {
                        let idx = op.value.get("indexed").and_then(|x| x.as_bool()).unwrap_or(false);
                        self.conn.execute(
                            "UPDATE _rn_schema_columns SET indexed=?1,ver_token=?2 WHERE column_id=?3",
                            params![if idx { 1 } else { 0 }, tok_vec, col_id])?;
                    }
                }
                self.ensure_physical_table(&op.table_id)?;
            }
            other => return err(format!("unknown schema op {other}")),
        }
        Ok(())
    }

}
