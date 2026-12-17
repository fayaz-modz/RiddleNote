use super::codec::{json_input_to_value, DbResult, Value};
use super::sql::vault_query_tables;
use super::types::{Bundle, ColumnSpec, ExecResult, QueryResult, RowsPage, TempTableInput};
use super::Database;
use serde_json::{json, Map, Value as JsonValue};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;
use tauri::{AppHandle, State};

type FileStamp = (u64, Option<SystemTime>);

struct PooledDb {
    db: Database,
    stamp: Option<FileStamp>,
}

/// Caches open `Database` handles by `(canonical_path, node_id)` and
/// automatically reopens a handle if the underlying file's size or mtime
/// changed externally (e.g. after P2P sync).
#[derive(Default)]
pub struct DatabasePool {
    entries: Mutex<HashMap<(PathBuf, String), PooledDb>>,
}

fn file_stamp(path: &Path) -> Option<FileStamp> {
    std::fs::metadata(path)
        .ok()
        .map(|m| (m.len(), m.modified().ok()))
}

fn canonical_key(path: &str) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| PathBuf::from(path))
}

impl DatabasePool {
    pub fn with_db<T>(
        &self,
        path: &str,
        node_id: &str,
        f: impl FnOnce(&mut Database) -> DbResult<T>,
    ) -> Result<T, String> {
        let key = (canonical_key(path), node_id.to_string());
        let current_stamp = file_stamp(&key.0);
        let mut guard = self.entries.lock().map_err(|_| "DatabasePool poisoned".to_string())?;

        let stale = guard
            .get(&key)
            .map(|entry| entry.stamp != current_stamp)
            .unwrap_or(true);
        if stale {
            let db = Database::open(path, node_id).map_err(|e| e.to_string())?;
            let stamp = file_stamp(&db.path);
            guard.insert(key.clone(), PooledDb { db, stamp });
        }

        let entry = guard.get_mut(&key).expect("inserted above");
        let res = f(&mut entry.db).map_err(|e| e.to_string());
        entry.stamp = file_stamp(&entry.db.path);
        res
    }

    pub fn with_db_sync<T>(
        &self,
        app: &AppHandle,
        path: &str,
        node_id: &str,
        f: impl FnOnce(&mut Database) -> DbResult<T>,
    ) -> Result<T, String> {
        let mut ops_to_sync = Vec::new();
        let res = self.with_db(path, node_id, |db| {
            let before_seq = db
                .frontier()
                .ok()
                .and_then(|fr| fr.get(&db.node_id).copied())
                .unwrap_or(0);
            let out = f(db)?;
            let _ = db.checkpoint();
            if let Ok(ops) = db.ops_since(&db.node_id, before_seq) {
                ops_to_sync = ops;
            }
            Ok(out)
        })?;
        if !ops_to_sync.is_empty() {
            crate::collab::notify_db_ops(app, path, ops_to_sync);
        }
        Ok(res)
    }

    pub fn evict(&self, path: &str) {
        let target = canonical_key(path);
        if let Ok(mut guard) = self.entries.lock() {
            guard.retain(|(p, _), _| p != &target);
        }
    }
}

fn apply_bundle_cmd(db: &mut Database, bundle: Bundle) -> DbResult<()> {
    db.apply_bundle(bundle)?;
    Ok(())
}

fn json_map_to_values(m: &BTreeMap<String, JsonValue>) -> Vec<(String, Value)> {
    m.iter().map(|(k, v)| (k.clone(), json_input_to_value(v))).collect()
}

#[tauri::command]
pub fn db_create(pool: State<'_, DatabasePool>, path: String, node_id: String) -> Result<String, String> {
    pool.evict(&path);
    Database::create(&path, &node_id)
        .map(|d| d.db_id().unwrap_or_default())
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn db_open(pool: State<'_, DatabasePool>, path: String, node_id: String) -> Result<JsonValue, String> {
    pool.with_db(&path, &node_id, |db| {
        let mut tables = Vec::new();
        for t in db.tables()? {
            if t.dropped {
                continue;
            }
            let cols: Vec<JsonValue> = db
                .columns(&t.table_id)?
                .iter()
                .filter(|c| !c.dropped)
                .map(|c| {
                    json!({
                        "columnId": c.column_id, "name": c.name, "kind": c.kind, "ordinal": c.ordinal,
                        "targetTableId": c.target_table_id, "targetColumnId": c.target_column_id, "indexed": c.indexed
                    })
                })
                .collect();
            tables.push(json!({"tableId": t.table_id, "name": t.name, "dedupMode": t.dedup_mode, "columns": cols}));
        }
        Ok(json!({"dbId": db.db_id().unwrap_or_default(), "tables": tables}))
    })
}

#[tauri::command]
pub fn db_add_table(
    app: AppHandle,
    pool: State<'_, DatabasePool>,
    path: String,
    node_id: String,
    name: String,
    columns: Vec<Map<String, JsonValue>>,
    dedup_mode: Option<String>,
) -> Result<String, String> {
    pool.with_db_sync(&app, &path, &node_id, |db| {
        let specs: Vec<ColumnSpec> = columns
            .iter()
            .map(|m| ColumnSpec {
                name: m.get("name").and_then(|x| x.as_str()).unwrap_or("").into(),
                kind: m.get("kind").and_then(|x| x.as_str()).unwrap_or("text").into(),
                target_table: m.get("targetTable").and_then(|x| x.as_str()).map(|s| s.into()),
                target_column: m.get("targetColumn").and_then(|x| x.as_str()).map(|s| s.into()),
            })
            .collect();
        let (bundle, table_id, _) = db.add_table(&name, &specs, dedup_mode.as_deref().unwrap_or("none"))?;
        apply_bundle_cmd(db, bundle)?;
        Ok(table_id)
    })
}

#[tauri::command]
pub fn db_add_column(
    app: AppHandle,
    pool: State<'_, DatabasePool>,
    path: String,
    node_id: String,
    table: String,
    name: String,
    kind: Option<String>,
    target_table: Option<String>,
    target_column: Option<String>,
) -> Result<String, String> {
    pool.with_db_sync(&app, &path, &node_id, |db| {
        let spec = ColumnSpec {
            name,
            kind: kind.unwrap_or_else(|| "text".into()),
            target_table,
            target_column,
        };
        let (bundle, col_id) = db.add_column(&table, &spec)?;
        apply_bundle_cmd(db, bundle)?;
        Ok(col_id)
    })
}

#[tauri::command]
pub fn db_rename_table(
    app: AppHandle,
    pool: State<'_, DatabasePool>,
    path: String,
    node_id: String,
    table: String,
    new_name: String,
) -> Result<(), String> {
    pool.with_db_sync(&app, &path, &node_id, |db| {
        let b = db.rename_table(&table, &new_name)?;
        apply_bundle_cmd(db, b)
    })
}

#[tauri::command]
pub fn db_drop_table(app: AppHandle,
    pool: State<'_, DatabasePool>, path: String, node_id: String, table: String) -> Result<(), String> {
    pool.with_db_sync(&app, &path, &node_id, |db| {
        let b = db.drop_table(&table)?;
        apply_bundle_cmd(db, b)
    })
}

#[tauri::command]
pub fn db_rename_column(
    app: AppHandle,
    pool: State<'_, DatabasePool>,
    path: String,
    node_id: String,
    table: String,
    column: String,
    new_name: String,
) -> Result<(), String> {
    pool.with_db_sync(&app, &path, &node_id, |db| {
        let b = db.rename_column(&table, &column, &new_name)?;
        apply_bundle_cmd(db, b)
    })
}

#[tauri::command]
pub fn db_drop_column(
    app: AppHandle,
    pool: State<'_, DatabasePool>,
    path: String,
    node_id: String,
    table: String,
    column: String,
) -> Result<(), String> {
    pool.with_db_sync(&app, &path, &node_id, |db| {
        let b = db.drop_column(&table, &column)?;
        apply_bundle_cmd(db, b)
    })
}

#[tauri::command]
pub fn db_set_column_indexed(
    app: AppHandle,
    pool: State<'_, DatabasePool>,
    path: String,
    node_id: String,
    table: String,
    column: String,
    indexed: bool,
) -> Result<(), String> {
    pool.with_db_sync(&app, &path, &node_id, |db| {
        let b = db.set_column_indexed(&table, &column, indexed)?;
        apply_bundle_cmd(db, b)
    })
}

#[tauri::command]
pub fn db_insert_row(
    app: AppHandle,
    pool: State<'_, DatabasePool>,
    path: String,
    node_id: String,
    table: String,
    values: BTreeMap<String, JsonValue>,
) -> Result<String, String> {
    pool.with_db_sync(&app, &path, &node_id, |db| db.insert_row(&table, &json_map_to_values(&values)))
}

#[tauri::command]
pub fn db_update_cells(
    app: AppHandle,
    pool: State<'_, DatabasePool>,
    path: String,
    node_id: String,
    table: String,
    row_id: String,
    values: BTreeMap<String, JsonValue>,
) -> Result<(), String> {
    pool.with_db_sync(&app, &path, &node_id, |db| db.update_cells(&table, &row_id, &json_map_to_values(&values)))
}

#[tauri::command]
pub fn db_delete_row(
    app: AppHandle,
    pool: State<'_, DatabasePool>,
    path: String,
    node_id: String,
    table: String,
    row_id: String,
) -> Result<(), String> {
    pool.with_db_sync(&app, &path, &node_id, |db| db.set_deleted(&table, &row_id, true))
}

#[tauri::command]
pub fn db_restore_row(
    app: AppHandle,
    pool: State<'_, DatabasePool>,
    path: String,
    node_id: String,
    table: String,
    row_id: String,
) -> Result<(), String> {
    pool.with_db_sync(&app, &path, &node_id, |db| db.set_deleted(&table, &row_id, false))
}

#[tauri::command]
pub fn db_dump_hash(pool: State<'_, DatabasePool>, path: String, node_id: String) -> Result<String, String> {
    pool.with_db(&path, &node_id, |db| db.dump_hash(true))
}

#[tauri::command]
pub fn db_query(
    pool: State<'_, DatabasePool>,
    path: String,
    node_id: String,
    sql: String,
    params: Option<Vec<JsonValue>>,
) -> Result<QueryResult, String> {
    pool.with_db(&path, &node_id, |db| db.query(&sql, params.as_deref().unwrap_or(&[])))
}

#[tauri::command]
pub fn db_exec(
    app: AppHandle,
    pool: State<'_, DatabasePool>,
    path: String,
    node_id: String,
    sql: String,
    params: Option<Vec<JsonValue>>,
) -> Result<ExecResult, String> {
    pool.with_db_sync(&app, &path, &node_id, |db| db.exec(&sql, params.as_deref().unwrap_or(&[])))
}

#[tauri::command]
pub fn db_list_rows(
    pool: State<'_, DatabasePool>,
    path: String,
    node_id: String,
    table: String,
    limit: Option<usize>,
    after: Option<String>,
) -> Result<RowsPage, String> {
    pool.with_db(&path, &node_id, |db| db.list_rows(&table, limit.unwrap_or(200), after.as_deref()))
}

/// Query frontend-materialized tables (vault notes/properties/links for
/// `sql:` blocks in notes) with the same validated SELECT engine.
#[tauri::command]
pub fn vault_query(
    tables: Vec<TempTableInput>,
    sql: String,
    params: Option<Vec<JsonValue>>,
) -> Result<QueryResult, String> {
    vault_query_tables(&tables, &sql, params.as_deref().unwrap_or(&[])).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::tests_helpers::TestDir;

    #[test]
    fn pool_reuses_handle_and_reloads_when_file_replaced() {
        let dir = TestDir::new("pool");
        let p1 = dir.path("a.rdb");
        let p2 = dir.path("b.rdb");
        let p1s = p1.to_string_lossy().to_string();

        let mut d1 = Database::create(&p1, "n1").unwrap();
        let (b1, _, _) = d1.add_table("t1", &[ColumnSpec { name: "x".into(), kind: "int".into(), target_table: None, target_column: None }], "none").unwrap();
        d1.apply_bundle(b1).unwrap();
        let id1 = d1.db_id().unwrap();
        drop(d1);

        let mut d2 = Database::create(&p2, "n1").unwrap();
        let (b2, _, _) = d2.add_table("t2", &[ColumnSpec { name: "y".into(), kind: "text".into(), target_table: None, target_column: None }], "none").unwrap();
        d2.apply_bundle(b2).unwrap();
        let id2 = d2.db_id().unwrap();
        d2.checkpoint().unwrap();
        drop(d2);

        let pool = DatabasePool::default();
        assert_eq!(pool.with_db(&p1s, "n1", |db| db.db_id()).unwrap(), id1);
        // Second call hits the cached handle.
        assert_eq!(pool.with_db(&p1s, "n1", |db| db.tables()).unwrap().len(), 1);

        // Replace p1 on disk with p2 (simulating external file sync).
        std::fs::copy(&p2, &p1).unwrap();
        assert_eq!(pool.with_db(&p1s, "n1", |db| db.db_id()).unwrap(), id2);
        let tables = pool.with_db(&p1s, "n1", |db| db.tables()).unwrap();
        assert_eq!(tables[0].name, "t2");
    }
}
