use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use rusqlite::types::Value as SqlValue;
use rusqlite::{params_from_iter, Connection};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value as JsonValue};
use tauri::State;

#[derive(Default)]
pub struct PluginDbPool {
    conns: Mutex<HashMap<PathBuf, Connection>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginDbQueryResult {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<JsonValue>>,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginDbExecResult {
    pub changes: usize,
    pub last_insert_rowid: i64,
}

fn validate_segment(raw: &str, label: &str) -> Result<String, String> {
    let s = raw.trim();
    if s.is_empty()
        || s.contains("..")
        || s.contains('/')
        || s.contains('\\')
        || !s
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
    {
        return Err(format!("Invalid {label}: {raw}"));
    }
    Ok(s.to_string())
}

pub fn plugin_local_db_path(vault_path: &str, plugin_id: &str, db_name: &str) -> Result<PathBuf, String> {
    let pid = validate_segment(plugin_id, "plugin id")?;
    let name = validate_segment(db_name, "database name")?;
    let file_name = if name.ends_with(".local.db") {
        name
    } else {
        format!("{name}.local.db")
    };
    let root = Path::new(vault_path)
        .canonicalize()
        .map_err(|e| format!("Invalid vault path: {e}"))?;
    let dir = root.join(".riddlenote").join("plugins").join(pid).join("local");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir.join(file_name))
}

fn json_to_sql(val: &JsonValue) -> SqlValue {
    match val {
        JsonValue::Null => SqlValue::Null,
        JsonValue::Bool(b) => SqlValue::Integer(if *b { 1 } else { 0 }),
        JsonValue::Number(n) => {
            if let Some(i) = n.as_i64() {
                SqlValue::Integer(i)
            } else {
                SqlValue::Real(n.as_f64().unwrap_or(0.0))
            }
        }
        JsonValue::String(s) => SqlValue::Text(s.clone()),
        other => SqlValue::Text(other.to_string()),
    }
}

fn sql_to_json(val: SqlValue) -> JsonValue {
    match val {
        SqlValue::Null => JsonValue::Null,
        SqlValue::Integer(i) => json!(i),
        SqlValue::Real(f) => json!(f),
        SqlValue::Text(s) => JsonValue::String(s),
        SqlValue::Blob(bytes) => {
            use base64::engine::general_purpose::STANDARD as BASE64;
            use base64::Engine as _;
            json!({ "$blob": BASE64.encode(bytes) })
        }
    }
}

fn open_local_conn(path: &Path) -> Result<Connection, String> {
    let conn = Connection::open(path).map_err(|e| e.to_string())?;
    let _ = conn.query_row("PRAGMA journal_mode=WAL", [], |r| r.get::<_, String>(0));
    let _ = conn.pragma_update(None, "foreign_keys", "ON");
    let _ = conn.pragma_update(None, "busy_timeout", 5000);
    Ok(conn)
}

impl PluginDbPool {
    fn with_conn<T>(
        &self,
        path: &Path,
        f: impl FnOnce(&mut Connection) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut guard = self
            .conns
            .lock()
            .map_err(|_| "PluginDbPool poisoned".to_string())?;
        if !guard.contains_key(path) {
            let conn = open_local_conn(path)?;
            guard.insert(path.to_path_buf(), conn);
        }
        let conn = guard.get_mut(path).expect("inserted above");
        f(conn)
    }
}

const MAX_PLUGIN_QUERY_ROWS: usize = 20_000;

#[tauri::command]
pub fn plugin_local_db_query(
    pool: State<'_, PluginDbPool>,
    vault_path: String,
    plugin_id: String,
    db_name: Option<String>,
    sql: String,
    params: Option<Vec<JsonValue>>,
) -> Result<PluginDbQueryResult, String> {
    let path = plugin_local_db_path(&vault_path, &plugin_id, db_name.as_deref().unwrap_or("data"))?;
    let sql_params: Vec<SqlValue> = params
        .unwrap_or_default()
        .iter()
        .map(json_to_sql)
        .collect();
    pool.with_conn(&path, |conn| {
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        let col_count = stmt.column_count();
        let columns: Vec<String> = stmt.column_names().iter().map(|s| (*s).to_string()).collect();
        let mut rows_iter = stmt
            .query(params_from_iter(sql_params.iter()))
            .map_err(|e| e.to_string())?;
        let mut rows = Vec::new();
        let mut truncated = false;
        while let Some(row) = rows_iter.next().map_err(|e| e.to_string())? {
            if rows.len() >= MAX_PLUGIN_QUERY_ROWS {
                truncated = true;
                break;
            }
            let mut out = Vec::with_capacity(col_count);
            for idx in 0..col_count {
                let v = row.get::<_, SqlValue>(idx).map_err(|e| e.to_string())?;
                out.push(sql_to_json(v));
            }
            rows.push(out);
        }
        Ok(PluginDbQueryResult {
            columns,
            rows,
            truncated,
        })
    })
}

#[tauri::command]
pub fn plugin_local_db_exec(
    pool: State<'_, PluginDbPool>,
    vault_path: String,
    plugin_id: String,
    db_name: Option<String>,
    sql: String,
    params: Option<Vec<JsonValue>>,
) -> Result<PluginDbExecResult, String> {
    let path = plugin_local_db_path(&vault_path, &plugin_id, db_name.as_deref().unwrap_or("data"))?;
    let sql_params: Vec<SqlValue> = params
        .unwrap_or_default()
        .iter()
        .map(json_to_sql)
        .collect();
    pool.with_conn(&path, |conn| {
        let changes = conn
            .execute(&sql, params_from_iter(sql_params.iter()))
            .map_err(|e| e.to_string())?;
        Ok(PluginDbExecResult {
            changes,
            last_insert_rowid: conn.last_insert_rowid(),
        })
    })
}

#[tauri::command]
pub fn plugin_local_db_batch(
    pool: State<'_, PluginDbPool>,
    vault_path: String,
    plugin_id: String,
    db_name: Option<String>,
    sql: String,
) -> Result<(), String> {
    let path = plugin_local_db_path(&vault_path, &plugin_id, db_name.as_deref().unwrap_or("data"))?;
    pool.with_conn(&path, |conn| {
        conn.execute_batch(&sql).map_err(|e| e.to_string())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_path_traversal_in_plugin_id_and_db_name() {
        let dir = std::env::temp_dir().join(format!("rn-plugindb-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let vp = dir.to_string_lossy().to_string();

        assert!(plugin_local_db_path(&vp, "../escape", "data").is_err());
        assert!(plugin_local_db_path(&vp, "my/plugin", "data").is_err());
        assert!(plugin_local_db_path(&vp, "ok-plugin", "../secret").is_err());

        let ok = plugin_local_db_path(&vp, "ok-plugin", "cache").unwrap();
        assert!(ok.to_string_lossy().ends_with(".riddlenote/plugins/ok-plugin/local/cache.local.db"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn local_db_supports_full_sqlite_transactions_and_indexes() {
        let dir = std::env::temp_dir().join(format!("rn-plugindb-sql-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let vp = dir.to_string_lossy().to_string();

        let path = plugin_local_db_path(&vp, "test-plugin", "data").unwrap();
        let pool = PluginDbPool::default();
        pool.with_conn(&path, |conn| {
            conn.execute_batch(
                "CREATE TABLE items (id INTEGER PRIMARY KEY, label TEXT NOT NULL);
                 CREATE INDEX idx_items_label ON items(label);
                 INSERT INTO items(label) VALUES ('alpha'), ('beta');",
            )
            .map_err(|e| e.to_string())
        })
        .unwrap();

        let count: i64 = pool
            .with_conn(&path, |conn| {
                conn.query_row("SELECT COUNT(*) FROM items", [], |r| r.get(0))
                    .map_err(|e| e.to_string())
            })
            .unwrap();
        assert_eq!(count, 2);

        let _ = fs::remove_dir_all(&dir);
    }
}
