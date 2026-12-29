use super::codec::{err, json_input_to_value, tagged_to_value, value_to_json, value_to_tagged, DbError, DbResult, Value};
use super::sql_eval::{count_placeholders, eval_write_expr, has_numbered_placeholder, WriteEnv};
use super::types::{Action, ColumnInfo, ExecResult, QueryResult, RowsPage, TableInfo, TempTableInput, DELETED_COL, KIND_CREATE};
use super::{new_id, phys_table_name, qident, Database};
use rusqlite::{params, Connection};
use serde_json::{json, Map, Value as JsonValue};
use sqlparser::ast::{
    AssignmentTarget, Expr as SqlExpr, ObjectName, ObjectNamePart,
    SetExpr, Statement as SqlStatement, TableFactor, TableObject,
};
use sqlparser::dialect::GenericDialect;
use sqlparser::parser::Parser as SqlParser;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;

struct TempDb {
    conn: Connection,
    path: PathBuf,
}

impl TempDb {
    fn new() -> DbResult<TempDb> {
        let path = std::env::temp_dir().join(format!("rn-sqltemp-{}-{}.db", std::process::id(), new_id()));
        let conn = Connection::open(&path)?;
        conn.pragma_update(None, "cache_size", -2000)?;
        conn.pragma_update(None, "mmap_size", 0)?;
        conn.pragma_update(None, "journal_mode", "OFF")?;
        conn.pragma_update(None, "synchronous", "OFF")?;
        Ok(TempDb { conn, path })
    }
}

impl Drop for TempDb {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
        let _ = std::fs::remove_file(format!("{}-wal", self.path.display()));
        let _ = std::fs::remove_file(format!("{}-shm", self.path.display()));
    }
}

fn domain_to_rusqlite(v: &Value) -> rusqlite::types::Value {
    use rusqlite::types::Value as RV;
    match v {
        Value::Null => RV::Null,
        Value::Int(i) => RV::Integer(*i),
        Value::Real(bits) => RV::Real(f64::from_bits(*bits)),
        Value::Text(s) => RV::Text(s.clone()),
        Value::Bool(b) => RV::Integer(if *b { 1 } else { 0 }),
        Value::Bytes(b) => RV::Blob(b.clone()),
        Value::Ref { key, .. } => domain_to_rusqlite(key),
        Value::RefKey(key) => domain_to_rusqlite(key),
    }
}

fn rusqlite_to_json(v: &rusqlite::types::Value) -> JsonValue {
    use rusqlite::types::Value as RV;
    match v {
        RV::Null => JsonValue::Null,
        RV::Integer(i) => json!(i),
        RV::Real(f) => serde_json::Number::from_f64(*f).map(JsonValue::Number).unwrap_or_else(|| json!(f.to_string())),
        RV::Text(s) => json!(s),
        RV::Blob(b) => json!({"$bytes": hex::encode(b)}),
    }
}

pub(super) fn object_name_last(name: &ObjectName) -> String {
    match name.0.last() {
        Some(ObjectNamePart::Identifier(id)) => id.value.clone(),
        Some(ObjectNamePart::Function(f)) => f.name.value.clone(),
        _ => name.to_string(),
    }
}

fn parse_one_statement(sql: &str) -> DbResult<SqlStatement> {
    let mut stmts = SqlParser::parse_sql(&GenericDialect {}, sql)
        .map_err(|e| DbError(format!("SQL parse error: {e}")))?;
    if stmts.len() != 1 {
        return err(format!("expected exactly one statement, got {}", stmts.len()));
    }
    Ok(stmts.remove(0))
}

fn validate_read_query(q: &sqlparser::ast::Query, depth: usize) -> DbResult<()> {
    if depth > 16 {
        return err("query nested too deeply");
    }
    if let Some(w) = &q.with {
        if w.recursive {
            return err("WITH RECURSIVE is not allowed");
        }
        for cte in &w.cte_tables {
            validate_read_query(&cte.query, depth + 1)?;
        }
    }
    if !q.locks.is_empty() || q.fetch.is_some() {
        return err("locking/FETCH clauses are not allowed");
    }
    validate_set_expr(&q.body, depth + 1)
}

fn validate_set_expr(e: &SetExpr, depth: usize) -> DbResult<()> {
    match e {
        SetExpr::Select(sel) => {
            if sel.into.is_some() {
                return err("SELECT INTO is not allowed");
            }
            for twj in &sel.from {
                validate_table_factor(&twj.relation, depth)?;
                for j in &twj.joins {
                    validate_table_factor(&j.relation, depth)?;
                }
            }
            Ok(())
        }
        SetExpr::Query(q) => validate_read_query(q, depth),
        SetExpr::SetOperation { left, right, .. } => {
            validate_set_expr(left, depth)?;
            validate_set_expr(right, depth)
        }
        SetExpr::Values(_) => Ok(()),
        _ => err("only SELECT queries are allowed here"),
    }
}

fn validate_table_factor(f: &TableFactor, depth: usize) -> DbResult<()> {
    match f {
        TableFactor::Table { args, .. } => {
            if args.is_some() {
                return err("table-valued functions are not allowed");
            }
            Ok(())
        }
        TableFactor::Derived { subquery, .. } => validate_read_query(subquery, depth + 1),
        TableFactor::NestedJoin { table_with_joins, .. } => {
            validate_table_factor(&table_with_joins.relation, depth)?;
            for j in &table_with_joins.joins {
                validate_table_factor(&j.relation, depth)?;
            }
            Ok(())
        }
        _ => err("unsupported FROM clause"),
    }
}

fn run_temp_query(temp: &Connection, sql: &str, params: &[JsonValue], max_rows: usize) -> DbResult<QueryResult> {
    let stmt = parse_one_statement(sql)?;
    match &stmt {
        SqlStatement::Query(q) => validate_read_query(q, 0)?,
        _ => return err("only a single SELECT statement is allowed"),
    }
    temp.pragma_update(None, "query_only", 1)?;
    let mut stmt = temp.prepare(sql)?;
    let columns: Vec<String> = stmt.column_names().iter().map(|s| s.to_string()).collect();
    let domain_params: Vec<Value> = params.iter().map(json_input_to_value).collect();
    let rusqlite_params: Vec<rusqlite::types::Value> = domain_params.iter().map(domain_to_rusqlite).collect();
    let mut rows_iter = stmt.query(rusqlite::params_from_iter(rusqlite_params.iter()))?;
    let mut rows: Vec<Vec<JsonValue>> = Vec::new();
    let mut truncated = false;
    while let Some(row) = rows_iter.next()? {
        if rows.len() >= max_rows {
            truncated = true;
            break;
        }
        let mut out = Vec::with_capacity(columns.len());
        for i in 0..columns.len() {
            let v: rusqlite::types::Value = row.get(i)?;
            out.push(rusqlite_to_json(&v));
        }
        rows.push(out);
    }
    Ok(QueryResult { columns, rows, truncated })
}

/// Materialize payload tables (vault notes/properties/links from the
/// frontend) into a temp DB and run one validated SELECT.
pub fn vault_query_tables(tables: &[TempTableInput], sql: &str, params: &[JsonValue]) -> DbResult<QueryResult> {
    let temp = TempDb::new()?;
    for t in tables {
        if t.columns.is_empty() || t.name.trim().is_empty() {
            continue;
        }
        let colsql = t.columns.iter().map(|c| qident(c)).collect::<Vec<_>>().join(",");
        temp.conn.execute_batch(&format!(
            "CREATE TABLE {}(\"_rn_row_id\" TEXT,{})", qident(&t.name), colsql))?;
        let ph = (0..=t.columns.len()).map(|_| "?").collect::<Vec<_>>().join(",");
        let mut stmt = temp.conn.prepare(&format!(
            "INSERT INTO {} VALUES({ph})", qident(&t.name)))?;
        temp.conn.execute_batch("BEGIN")?;
        for (idx, row) in t.rows.iter().enumerate() {
            let vals: Vec<rusqlite::types::Value> = t.columns.iter().map(|c| {
                let v = row.get(c).map(json_input_to_value).unwrap_or(Value::Null);
                domain_to_rusqlite(&v)
            }).collect();
            let mut all: Vec<rusqlite::types::Value> = vec![rusqlite::types::Value::Text(idx.to_string())];
            all.extend(vals);
            stmt.execute(rusqlite::params_from_iter(all.iter()))?;
        }
        temp.conn.execute_batch("COMMIT")?;
    }
    run_temp_query(&temp.conn, sql, params, 10_000)
}

pub(super) fn strip_sql_literals(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\'' || c == '"' {
            let quote = c;
            out.push(' ');
            while let Some(c2) = chars.next() {
                if c2 == quote {
                    if chars.peek() == Some(&quote) {
                        chars.next();
                        continue;
                    }
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}


impl Database {
    fn fk_key_maps(&self) -> DbResult<HashMap<String, BTreeMap<String, Value>>> {
        // key: "{target_table_id}|{target_column_id}" -> tagged-key -> plain target value
        let mut maps: HashMap<String, BTreeMap<String, Value>> = HashMap::new();
        for t in self.tables()? {
            if t.dropped { continue; }
            for c in self.columns(&t.table_id)? {
                if c.dropped { continue; }
                if let (Some(tt), Some(tc)) = (c.target_table_id.clone(), c.target_column_id.clone()) {
                    let key = format!("{tt}|{tc}");
                    if maps.contains_key(&key) { continue; }
                    let tcols = self.columns(&tt)?;
                    let tord = tcols.iter().find(|x| x.column_id == tc).map(|x| x.ordinal).unwrap_or(0);
                    let mut m: BTreeMap<String, Value> = BTreeMap::new();
                    for (_rid, row) in self.raw_rows(&tt)? {
                        if row.deleted || row.dup_of.is_some() { continue; }
                        if let Some(v) = row.values.get(&tord) {
                            m.entry(canonical_json_string(&value_to_tagged(v))).or_insert_with(|| v.clone());
                        }
                    }
                    maps.insert(key, m);
                }
            }
        }
        Ok(maps)
    }

    fn fk_display_plain(&self, col: &ColumnInfo, v: &Value,
                        maps: &HashMap<String, BTreeMap<String, Value>>) -> DbResult<Value> {
        if let Value::Ref { uuid, key } = v {
            if let (Some(tt), Some(tc)) = (&col.target_table_id, &col.target_column_id) {
                let map_key = format!("{tt}|{tc}");
                if let Some(m) = maps.get(&map_key) {
                    if let Some(found) = m.get(&canonical_json_string(&value_to_tagged(key))) {
                        return Ok(found.clone());
                    }
                }
                if let Some(u) = uuid {
                    let tcols = self.columns(tt)?;
                    if let Some(tord) = tcols.iter().find(|x| &x.column_id == tc).map(|x| x.ordinal) {
                        if let Some(parent) = self.raw_rows(tt)?.get(u) {
                            if let Some(pv) = parent.values.get(&tord) {
                                return Ok(pv.clone());
                            }
                        }
                    }
                }
            }
            Ok((**key).clone())
        } else {
            Ok(v.clone())
        }
    }

    fn materialize_table_into_temp(&self, temp: &Connection, table_id: &str,
                                   fk_maps: &HashMap<String, BTreeMap<String, Value>>) -> DbResult<()> {
        let tinfo = match self.table_by_id(table_id)? {
            Some(t) => t,
            None => return Ok(()),
        };
        let cols: Vec<ColumnInfo> = self.columns(table_id)?.into_iter().filter(|c| !c.dropped).collect();
        let colsql = cols.iter().map(|c| qident(&c.name)).collect::<Vec<_>>().join(",");
        let prefix = if colsql.is_empty() { "\"_rn_row_id\" TEXT".to_string() } else { format!("\"_rn_row_id\" TEXT,{colsql}") };
        temp.execute_batch(&format!("CREATE TABLE {}({})", qident(&tinfo.name), prefix))?;
        if !self.physical_exists(table_id)? || cols.is_empty() {
            return Ok(());
        }
        let cidx = cols.iter().map(|c| format!("\"c{}\"", c.ordinal)).collect::<Vec<_>>().join(",");
        let sql = format!(
            "SELECT row_id,{cidx} FROM {} WHERE _deleted=0 AND _rn_dup_of IS NULL ORDER BY row_id",
            qident(&phys_table_name(table_id)));
        let mut stmt = temp.conn_prepare_insert(&tinfo.name, cols.len())?;
        let mut src = self.conn.prepare(&sql)?;
        let fk_cols: std::collections::HashSet<i64> = cols.iter()
            .filter(|c| c.target_table_id.is_some()).map(|c| c.ordinal).collect();
        temp.execute_batch("BEGIN")?;
        let mut rows = src.query([])?;
        let mut count = 0usize;
        while let Some(row) = rows.next()? {
            let rid: String = row.get(0)?;
            let mut vals: Vec<rusqlite::types::Value> = Vec::with_capacity(cols.len() + 1);
            vals.push(rusqlite::types::Value::Text(rid));
            for (i, c) in cols.iter().enumerate() {
                let s: Option<String> = row.get(1 + i).ok().flatten();
                let mut v = match &s {
                    Some(txt) => serde_json::from_str::<JsonValue>(txt)
                        .map(|j| tagged_to_value(&j).unwrap_or(Value::Null)).unwrap_or(Value::Null),
                    None => Value::Null,
                };
                if fk_cols.contains(&c.ordinal) {
                    v = self.fk_display_plain(c, &v, fk_maps)?;
                }
                vals.push(domain_to_rusqlite(&v));
            }
            stmt.execute(rusqlite::params_from_iter(vals.iter()))?;
            count += 1;
            if count % 512 == 0 {
                // keep the write txn bounded on huge tables
                temp.execute_batch("COMMIT")?;
                temp.execute_batch("BEGIN")?;
            }
        }
        temp.execute_batch("COMMIT")?;
        for c in &cols {
            if c.indexed {
                temp.execute_batch(&format!(
                    "CREATE INDEX IF NOT EXISTS {} ON {}({})",
                    qident(&format!("idx_temp_{}_{}", table_id, c.ordinal)),
                    qident(&tinfo.name),
                    qident(&c.name)))?;
            }
        }
        Ok(())
    }

    fn materialize_all_into_temp(&self, temp: &Connection) -> DbResult<()> {
        let fk_maps = self.fk_key_maps()?;
        let mut seen_names: BTreeSet<String> = BTreeSet::new();
        for t in self.tables()? {
            if t.dropped { continue; }
            if !seen_names.insert(t.name.clone()) { continue; } // canonical (lowest id first)
            self.materialize_table_into_temp(temp, &t.table_id, &fk_maps)?;
        }
        Ok(())
    }

    pub fn query(&self, sql: &str, params: &[JsonValue]) -> DbResult<QueryResult> {
        self.query_with_limit(sql, params, 10_000)
    }

    pub fn query_with_limit(&self, sql: &str, params: &[JsonValue], max_rows: usize) -> DbResult<QueryResult> {
        let temp = TempDb::new()?;
        self.materialize_all_into_temp(&temp.conn)?;
        run_temp_query(&temp.conn, sql, params, max_rows)
    }

    fn resolve_rows_via_temp(&self, table: &TableInfo, selection: &Option<SqlExpr>,
                             params_json: &[JsonValue], bind_all: bool,
                             param_offset: usize) -> DbResult<Vec<String>> {
        let temp = TempDb::new()?;
        let fk_maps = self.fk_key_maps()?;
        self.materialize_table_into_temp(&temp.conn, &table.table_id, &fk_maps)?;
        let where_sql = match selection {
            Some(e) => format!(" WHERE {}", e),
            None => String::new(),
        };
        let sql = format!("SELECT \"_rn_row_id\" FROM {}{}", qident(&table.name), where_sql);
        let bind: &[JsonValue] = if bind_all { params_json } else { &params_json[param_offset.min(params_json.len())..] };
        let res = run_temp_query(&temp.conn, &sql, bind, 1_000_000)?;
        let mut ids = Vec::new();
        for row in res.rows {
            if let Some(JsonValue::String(s)) = row.first() {
                ids.push(s.clone());
            }
        }
        Ok(ids)
    }

    fn row_write_env(&self, table: &TableInfo, row_id: &str, alias: Option<&str>) -> DbResult<WriteEnv> {
        let raw = self.raw_rows(&table.table_id)?;
        let row = raw.get(row_id).ok_or_else(|| DbError(format!("row vanished: {row_id}")))?;
        let cols = self.columns(&table.table_id)?;
        let fk_maps = self.fk_key_maps()?;
        let mut env: WriteEnv = HashMap::new();
        for c in &cols {
            if c.dropped { continue; }
            let mut v = row.values.get(&c.ordinal).cloned().unwrap_or(Value::Null);
            if c.target_table_id.is_some() {
                v = self.fk_display_plain(c, &v, &fk_maps)?;
            }
            let lname = c.name.to_lowercase();
            env.insert(lname.clone(), v.clone());
            env.insert(c.column_id.to_lowercase(), v.clone());
            env.insert(format!("{}.{}", table.name.to_lowercase(), lname), v.clone());
            if let Some(a) = alias {
                env.insert(format!("{}.{}", a.to_lowercase(), lname), v);
            }
        }
        Ok(env)
    }

    fn wrap_fk_value(&self, table_id: &str, column_id: &str, v: Value) -> DbResult<Value> {
        if matches!(v, Value::Ref { .. }) {
            return Ok(v);
        }
        if column_id == DELETED_COL {
            return Ok(v);
        }
        if let Some(col) = self.column_by_id(column_id)? {
            if col.table_id == table_id && col.target_table_id.is_some() {
                return Ok(Value::RefKey(Box::new(v)));
            }
        }
        Ok(v)
    }

    pub fn exec(&mut self, sql: &str, params: &[JsonValue]) -> DbResult<ExecResult> {
        let stmt = parse_one_statement(sql)?;
        let domain_params: Vec<Value> = params.iter().map(json_input_to_value).collect();
        match stmt {
            SqlStatement::Insert(ins) => {
                if ins.or.is_some() || ins.ignore || ins.replace_into || ins.on.is_some()
                    || ins.returning.is_some() || ins.overwrite || ins.by_name
                    || !ins.assignments.is_empty() {
                    return err("only plain INSERT ... VALUES is allowed (no OR REPLACE/IGNORE/UPSERT/RETURNING/SET)");
                }
                let table_name = match &ins.table {
                    TableObject::TableName(n) => object_name_last(n),
                    _ => return err("INSERT into a table function is not allowed"),
                };
                let table = self.resolve_table(&table_name)?;
                let source = ins.source.ok_or_else(|| DbError("INSERT without VALUES is not allowed".into()))?;
                let values_rows = match &*source.body {
                    SetExpr::Values(v) => &v.rows,
                    _ => return err("only INSERT ... VALUES is allowed (no INSERT ... SELECT)"),
                };
                if source.with.is_some() || source.order_by.is_some() || source.limit_clause.is_some() {
                    return err("INSERT ... VALUES with WITH/ORDER BY/LIMIT is not allowed");
                }
                let live_cols: Vec<ColumnInfo> = self.columns(&table.table_id)?.into_iter().filter(|c| !c.dropped).collect();
                let target_cols: Vec<ColumnInfo> = if ins.columns.is_empty() {
                    live_cols.clone()
                } else {
                    let mut out = Vec::new();
                    for cn in &ins.columns {
                        out.push(self.resolve_column(&table.table_id, &object_name_last(cn))?);
                    }
                    out
                };
                let mut actions: Vec<Action> = Vec::new();
                let mut cursor = 0usize;
                let empty_env: WriteEnv = HashMap::new();
                for row_parens in values_rows.iter() {
                    let exprs = &row_parens.content;
                    if exprs.len() != target_cols.len() {
                        return err(format!("INSERT row has {} values for {} columns", exprs.len(), target_cols.len()));
                    }
                    let mut vals: Vec<(String, Value)> = Vec::new();
                    for (col, expr) in target_cols.iter().zip(exprs.iter()) {
                        let v = eval_write_expr(expr, &empty_env, &domain_params, &mut cursor)?;
                        let v = self.wrap_fk_value(&table.table_id, &col.column_id, v)?;
                        vals.push((col.column_id.clone(), v));
                    }
                    actions.push(Action::Create { table_id: table.table_id.clone(), row_id: new_id(), values: vals });
                }
                if actions.len() > 10_000 {
                    return err("INSERT exceeds 10000 rows per statement");
                }
                let row_ids: Vec<String> = actions.iter().map(|a| match a {
                    Action::Create { row_id, .. } => row_id.clone(), _ => unreachable!() }).collect();
                let bundle = self.make_bundle(&actions)?;
                self.apply_bundle(bundle)?;
                Ok(ExecResult { affected: row_ids.len(), row_ids, warnings: Vec::new() })
            }
            SqlStatement::Update(upd) => {
                if upd.from.is_some() || upd.returning.is_some() || upd.or.is_some()
                    || upd.limit.is_some() || !upd.order_by.is_empty() {
                    return err("only single-table UPDATE ... SET ... WHERE is allowed (no FROM/RETURNING/limit)");
                }
                if !upd.table.joins.is_empty() {
                    return err("UPDATE with joins is not allowed");
                }
                let (table_name, alias) = match &upd.table.relation {
                    TableFactor::Table { name, alias, args, .. } => {
                        if args.is_some() { return err("table functions are not allowed"); }
                        (object_name_last(name), alias.as_ref().map(|a| a.name.value.clone()))
                    }
                    _ => return err("UPDATE target must be a plain table"),
                };
                let table = self.resolve_table(&table_name)?;
                let mut targets: Vec<ColumnInfo> = Vec::new();
                for a in &upd.assignments {
                    match &a.target {
                        AssignmentTarget::ColumnName(n) => {
                            targets.push(self.resolve_column(&table.table_id, &object_name_last(n))?);
                        }
                        _ => return err("tuple assignments are not allowed"),
                    }
                }
                let set_placeholders: usize = upd.assignments.iter().map(|a| count_placeholders(&a.value)).sum();
                let numbered = upd.selection.as_ref().map(has_numbered_placeholder).unwrap_or(false);
                let row_ids = self.resolve_rows_via_temp(&table, &upd.selection, params, numbered, set_placeholders)?;
                if row_ids.len() > 10_000 {
                    return err("UPDATE matches too many rows (>10000); narrow the WHERE");
                }
                let mut actions: Vec<Action> = Vec::new();
                for rid in &row_ids {
                    let env = self.row_write_env(&table, rid, alias.as_deref())?;
                    let mut cursor = 0usize;
                    for (col, assign) in targets.iter().zip(upd.assignments.iter()) {
                        let v = eval_write_expr(&assign.value, &env, &domain_params, &mut cursor)?;
                        let v = self.wrap_fk_value(&table.table_id, &col.column_id, v)?;
                        actions.push(Action::Set { table_id: table.table_id.clone(), row_id: rid.clone(),
                                                   column_id: col.column_id.clone(), value: v });
                    }
                }
                let affected = row_ids.len();
                if !actions.is_empty() {
                    let bundle = self.make_bundle(&actions)?;
                    self.apply_bundle(bundle)?;
                }
                Ok(ExecResult { affected, row_ids, warnings: Vec::new() })
            }
            SqlStatement::Delete(del) => {
                if !del.tables.is_empty() || del.using.is_some() || del.returning.is_some()
                    || del.limit.is_some() || !del.order_by.is_empty() {
                    return err("only single-table DELETE ... WHERE is allowed");
                }
                let tables = match &del.from {
                    sqlparser::ast::FromTable::WithFromKeyword(t) => t.clone(),
                    _ => return err("DELETE must use FROM <table>"),
                };
                if tables.len() != 1 || !tables[0].joins.is_empty() {
                    return err("only single-table DELETE is allowed");
                }
                let table_name = match &tables[0].relation {
                    TableFactor::Table { name, args, .. } => {
                        if args.is_some() { return err("table functions are not allowed"); }
                        object_name_last(name)
                    }
                    _ => return err("DELETE target must be a plain table"),
                };
                let table = self.resolve_table(&table_name)?;
                let numbered = del.selection.as_ref().map(has_numbered_placeholder).unwrap_or(false);
                let row_ids = self.resolve_rows_via_temp(&table, &del.selection, params, numbered, 0)?;
                if row_ids.len() > 10_000 {
                    return err("DELETE matches too many rows (>10000); narrow the WHERE");
                }
                let actions: Vec<Action> = row_ids.iter().map(|rid| Action::Set {
                    table_id: table.table_id.clone(), row_id: rid.clone(),
                    column_id: DELETED_COL.into(), value: Value::Bool(true) }).collect();
                let affected = row_ids.len();
                if !actions.is_empty() {
                    let bundle = self.make_bundle(&actions)?;
                    self.apply_bundle(bundle)?;
                }
                Ok(ExecResult { affected, row_ids, warnings: Vec::new() })
            }
            _ => err("only INSERT, UPDATE and DELETE statements are allowed in db_exec"),
        }
    }

    pub fn list_rows(&self, table_ref: &str, limit: usize, after: Option<&str>) -> DbResult<RowsPage> {
        let table = self.resolve_table(table_ref)?;
        let cols: Vec<ColumnInfo> = self.columns(&table.table_id)?.into_iter().filter(|c| !c.dropped).collect();
        let columns_json: Vec<JsonValue> = cols.iter().map(|c| {
            json!({
                "columnId": c.column_id, "name": c.name, "kind": c.kind, "ordinal": c.ordinal,
                "targetTableId": c.target_table_id, "targetColumnId": c.target_column_id, "indexed": c.indexed
            })
        }).collect();
        if !self.physical_exists(&table.table_id)? || cols.is_empty() {
            return Ok(RowsPage { columns: columns_json, rows: Vec::new(), next_cursor: None });
        }
        let limit = limit.clamp(1, 10_000);
        let cidx = cols.iter().map(|c| format!("\"c{}\"", c.ordinal)).collect::<Vec<_>>().join(",");
        let sql = format!(
            "SELECT row_id,{cidx} FROM {} WHERE _deleted=0 AND _rn_dup_of IS NULL AND row_id>?1 ORDER BY row_id LIMIT ?2",
            qident(&phys_table_name(&table.table_id)));
        let mut stmt = self.conn.prepare(&sql)?;
        let raw = stmt.query_map(params![after.unwrap_or(""), (limit + 1) as i64], |r| {
            let texts: Vec<Option<String>> = cols.iter().enumerate()
                .map(|(i, _)| r.get::<_, Option<String>>(1 + i).ok().flatten()).collect();
            Ok((r.get::<_, String>(0)?, texts))
        })?.collect::<Result<Vec<_>, _>>()?;
        let mut next_cursor: Option<String> = None;
        let mut picked = raw;
        if picked.len() > limit {
            next_cursor = Some(picked[limit - 1].0.clone());
            picked.truncate(limit);
        }
        let mut rows_json = Vec::new();
        for (rid, texts) in picked {
            let mut vals = Map::new();
            for (i, c) in cols.iter().enumerate() {
                let v = match &texts[i] {
                    Some(txt) => serde_json::from_str::<JsonValue>(txt)
                        .map(|j| tagged_to_value(&j).unwrap_or(Value::Null)).unwrap_or(Value::Null),
                    None => Value::Null,
                };
                vals.insert(c.column_id.clone(), value_to_json(&v));
            }
            rows_json.push(json!({"rowId": rid, "values": JsonValue::Object(vals)}));
        }
        Ok(RowsPage { columns: columns_json, rows: rows_json, next_cursor })
    }
}

trait TempInsertExt {
    fn conn_prepare_insert(&self, table_name: &str, ncols: usize) -> DbResult<rusqlite::Statement<'_>>;
}

impl TempInsertExt for Connection {
    fn conn_prepare_insert(&self, table_name: &str, ncols: usize) -> DbResult<rusqlite::Statement<'_>> {
        let ph = (0..=ncols).map(|_| "?").collect::<Vec<_>>().join(",");
        let sql = format!("INSERT INTO {} VALUES({})", qident(table_name), ph);
        Ok(self.prepare(&sql)?)
    }
}

pub(super) fn op_order(kind: &str) -> i64 {
    if kind.starts_with("schema_") {
        0
    } else if kind == KIND_CREATE {
        1
    } else {
        2
    }
}

/// Deterministic JSON stringify with sorted object keys (for hashing).
pub fn canonical_json_string(v: &JsonValue) -> String {
    match v {
        JsonValue::Null => "null".into(),
        JsonValue::Bool(b) => b.to_string(),
        JsonValue::Number(n) => n.to_string(),
        JsonValue::String(s) => serde_json::to_string(s).unwrap_or_default(),
        JsonValue::Array(a) => format!("[{}]", a.iter().map(canonical_json_string).collect::<Vec<_>>().join(",")),
        JsonValue::Object(m) => {
            let mut keys: Vec<&String> = m.keys().collect();
            keys.sort();
            format!("{{{}}}", keys.iter()
                .map(|k| format!("{}:{}", serde_json::to_string(*k).unwrap_or_default(),
                                 canonical_json_string(&m[*k])))
                .collect::<Vec<_>>().join(","))
        }
    }
}

