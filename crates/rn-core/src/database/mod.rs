//! Syncable SQLite databases (see `SQLITE_SYNC_PLAN.md` /
//! `SQLITE_SYNC_BENCHMARKS.md`).
//!
//! Method C from the lab: per-cell LWW registers whose version tokens are
//! stored compactly in a per-row blob (`_rn_ver`: shared base token +
//! sparse overrides + a separate deleted-flag token), a bounded delta
//! window, a slim changed-row index, and member-horizon GC. Local writes
//! are atomic bundles in a single SQLite transaction; peers apply resolved
//! ops (never SQL) so convergence is order/duplicate/topology independent.

use rusqlite::{params, Connection};
use serde_json::{json, Map, Value as JsonValue};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};


pub mod codec;
pub mod commands;
mod ops;
pub mod sql;
mod sql_eval;
mod sync;
pub mod sync_backend;
pub mod types;

pub use codec::*;
pub use commands::*;
pub use sql::{canonical_json_string, vault_query_tables};
pub use sync_backend::RealDbSyncBackend;
pub use types::*;

#[allow(dead_code)]
pub struct Database {
    conn: Connection,
    pub path: PathBuf,
    pub node_id: String,
    last_phys: i64,
    last_logical: i64,
    next_seq: i64,
    pub delta_cap: Option<usize>,
    /// Fault injection for ACID tests: fail after N ops in apply txn.
    pub fail_after: Option<usize>,
    apply_counter: usize,
}

const META_DDL: &str = "
CREATE TABLE IF NOT EXISTS _rn_meta(key TEXT PRIMARY KEY, value TEXT);
CREATE TABLE IF NOT EXISTS _rn_local_state(id INTEGER PRIMARY KEY CHECK(id=1),
  node_id TEXT, last_phys INT, last_logical INT, next_seq INT);
CREATE TABLE IF NOT EXISTS _rn_schema_tables(table_id TEXT PRIMARY KEY, name TEXT,
  dedup_mode TEXT, dropped INT DEFAULT 0, ver_token BLOB);
CREATE TABLE IF NOT EXISTS _rn_schema_columns(column_id TEXT PRIMARY KEY, table_id TEXT,
  ordinal INT, name TEXT, kind TEXT, target_table_id TEXT, target_column_id TEXT,
  indexed INT DEFAULT 0, dropped INT DEFAULT 0, ver_token BLOB);
CREATE INDEX IF NOT EXISTS _rn_schema_columns_table ON _rn_schema_columns(table_id, ordinal);
CREATE TABLE IF NOT EXISTS _rn_delta(_seq_row INTEGER PRIMARY KEY AUTOINCREMENT,
  op_id TEXT UNIQUE, origin TEXT, seq INT, bundle TEXT, bidx INT, bcount INT,
  kind TEXT, table_id TEXT, row_id TEXT, column_id TEXT, value_json TEXT,
  phys INT, logical INT, node TEXT, UNIQUE(origin, seq));
CREATE TABLE IF NOT EXISTS _rn_inbox(op_id TEXT PRIMARY KEY, origin TEXT, seq INT,
  bundle TEXT, bidx INT, bcount INT, kind TEXT, table_id TEXT, row_id TEXT,
  column_id TEXT, value_json TEXT, phys INT, logical INT, node TEXT);
CREATE TABLE IF NOT EXISTS _rn_applied_bundles(bundle TEXT PRIMARY KEY);
CREATE TABLE IF NOT EXISTS _rn_frontier(origin TEXT PRIMARY KEY, seq INT);
CREATE TABLE IF NOT EXISTS _rn_covered(origin TEXT PRIMARY KEY, seq INT);
CREATE TABLE IF NOT EXISTS _rn_changed(table_id TEXT, row_id TEXT, origin TEXT,
  max_seq INT, PRIMARY KEY(table_id, row_id, origin));
CREATE TABLE IF NOT EXISTS _rn_changed_floor(origin TEXT PRIMARY KEY, seq INT);
CREATE TABLE IF NOT EXISTS _rn_members(node_id TEXT PRIMARY KEY, ack_json TEXT,
  retired INT DEFAULT 0);
CREATE TABLE IF NOT EXISTS _rn_transfer(stream TEXT, table_id TEXT, cursor TEXT,
  manifest_json TEXT, PRIMARY KEY(stream, table_id));
CREATE TABLE IF NOT EXISTS _rn_rejected(op_id TEXT PRIMARY KEY, reason TEXT);
";

fn phys_table_name(table_id: &str) -> String {
    let clean: String = table_id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    format!("data_{clean}")
}

fn qident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn new_id() -> String {
    uuid::Uuid::now_v7().to_string()
}

/// Normalize mixed forward/back slashes in Windows verbatim paths (`\\?\...`).
/// Win32 disables slash normalization for `\\?\` paths, so a path like
/// `\\?\C:\vault/sub/file.rdb` fails `exists()` / SQLite `open()` unless `/` -> `\`.
pub(crate) fn normalize_db_path(path: &Path) -> PathBuf {
    if let Some(raw) = path.to_str() {
        if raw.starts_with(r"\\?\") && raw.contains('/') {
            return PathBuf::from(raw.replace('/', r"\"));
        }
    }
    path.to_path_buf()
}


#[allow(dead_code)]
impl Database {
    pub fn create(path: impl AsRef<Path>, node_id: &str) -> DbResult<Database> {
        Self::open_inner(path.as_ref(), node_id, Some(250_000), "FULL", true)
    }

    pub fn create_with(path: impl AsRef<Path>, node_id: &str, delta_cap: Option<usize>, synchronous: &str) -> DbResult<Database> {
        Self::open_inner(path.as_ref(), node_id, delta_cap, synchronous, true)
    }

    pub fn open(path: impl AsRef<Path>, node_id: &str) -> DbResult<Database> {
        Self::open_inner(path.as_ref(), node_id, Some(250_000), "FULL", false)
    }

    pub fn open_with(path: impl AsRef<Path>, node_id: &str, delta_cap: Option<usize>, synchronous: &str) -> DbResult<Database> {
        Self::open_inner(path.as_ref(), node_id, delta_cap, synchronous, false)
    }

    fn open_inner(path: &Path, node_id: &str, delta_cap: Option<usize>, synchronous: &str, create: bool) -> DbResult<Database> {
        let norm_path = normalize_db_path(path);
        let path = norm_path.as_path();
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let existed = path.exists() && std::fs::metadata(path).map(|m| m.len() > 0).unwrap_or(false);
        if create && existed {
            return err(format!("database already exists: {}", path.display()));
        }
        if !create && !existed {
            return err(format!("database does not exist: {}", path.display()));
        }
        let conn = Connection::open(path)?;
        // PRAGMA statements that return a row must go through query_row.
        // Use DELETE journal mode so every commit flushes directly into the `.rdb`
        // file without leaving `-wal` / `-shm` sidecar files on disk.
        // Only issue write-capable PRAGMAs when needed so opening an existing `.rdb`
        // does not mutate its SQLite header / mtime and trigger VaultFsWatcher loops.
        let current_mode: String = conn
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .unwrap_or_default();
        if !current_mode.eq_ignore_ascii_case("delete") {
            conn.query_row("PRAGMA journal_mode=DELETE", [], |r| r.get::<_, String>(0))?;
        }
        conn.pragma_update(None, "synchronous", synchronous)?;
        conn.pragma_update(None, "busy_timeout", 10_000)?;
        conn.pragma_update(None, "cache_size", -2000)?;
        conn.pragma_update(None, "mmap_size", 0)?;
        conn.pragma_update(None, "temp_store", "FILE")?;
        if create {
            conn.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
        }
        conn.execute_batch(META_DDL)?;
        // Additive migration: databases created before the column existed.
        {
            let names: Vec<String> = {
                let mut stmt = conn.prepare("PRAGMA table_info(_rn_schema_columns)")?;
                stmt.query_map([], |r| r.get::<_, String>(1))?
                    .collect::<Result<Vec<_>, _>>()?
            };
            if !names.iter().any(|c| c == "indexed") {
                conn.execute_batch(
                    "ALTER TABLE _rn_schema_columns ADD COLUMN indexed INT DEFAULT 0",
                )?;
            }
        }
        if create {
            let db_id = new_id();
            conn.execute(
                "INSERT OR IGNORE INTO _rn_meta(key,value) VALUES('db_id',?1)",
                params![db_id],
            )?;
            conn.execute(
                "INSERT OR IGNORE INTO _rn_local_state(id,node_id,last_phys,last_logical,next_seq) VALUES(1,?1,0,0,1)",
                params![node_id],
            )?;
        }
        let mut db = Database {
            conn,
            path: path.to_path_buf(),
            node_id: node_id.to_string(),
            last_phys: 0,
            last_logical: 0,
            next_seq: 1,
            delta_cap,
            fail_after: None,
            apply_counter: 0,
        };
        db.reload_local_state_for_open(node_id)?;
        Ok(db)
    }

    pub fn db_id(&self) -> DbResult<String> {
        self.conn.query_row(
            "SELECT value FROM _rn_meta WHERE key='db_id'", [], |r| r.get::<_, String>(0))
            .map_err(|e| DbError(e.to_string()))
    }

    /// Atomically replace `_rn_meta.db_id` (used when a deleted `.rdb` is recreated).
    pub fn set_db_id(&mut self, new_db_id: &str) -> DbResult<()> {
        self.conn.execute("BEGIN IMMEDIATE", [])?;
        let res = self.conn.execute(
            "INSERT INTO _rn_meta(key,value) VALUES('db_id',?1)              ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![new_db_id],
        );
        match res {
            Ok(_) => {
                self.conn.execute("COMMIT", [])?;
                Ok(())
            }
            Err(e) => {
                let _ = self.conn.execute("ROLLBACK", []);
                Err(e.into())
            }
        }
    }

    /// Mint and persist a fresh writer `node_id` (used when an older `.rdb` backup is
    /// restored externally so `(origin, seq)` pairs are never reused).
    pub fn rotate_writer_id(&mut self) -> DbResult<String> {
        let new_writer = format!("w-{}", new_id());
        self.conn.execute("BEGIN IMMEDIATE", [])?;
        let res = self.conn.execute(
            "UPDATE _rn_local_state SET node_id=?1, next_seq=1 WHERE id=1",
            params![new_writer],
        );
        match res {
            Ok(_) => {
                self.conn.execute("COMMIT", [])?;
                self.node_id = new_writer.clone();
                self.next_seq = 1;
                Ok(new_writer)
            }
            Err(e) => {
                let _ = self.conn.execute("ROLLBACK", []);
                Err(e.into())
            }
        }
    }

    /// Run SQLite `PRAGMA integrity_check` and fail unless SQLite reports `"ok"`.
    pub fn integrity_check(&self) -> DbResult<()> {
        let result: String = self
            .conn
            .query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
        if result.eq_ignore_ascii_case("ok") {
            Ok(())
        } else {
            err(format!("SQLite integrity_check failed: {result}"))
        }
    }

    /// Export a transactionally consistent, self-contained single-file SQLite snapshot
    /// via `VACUUM INTO` (zero `-wal`/`-shm` sidecars) and verify `PRAGMA integrity_check`.
    pub fn export_clean_snapshot_bytes(&self) -> DbResult<Vec<u8>> {
        let tmp_path = std::env::temp_dir().join(format!(
            "rn_rdb_export_{}_{}.rdb",
            std::process::id(),
            new_id()
        ));
        let _ = std::fs::remove_file(&tmp_path);
        let tmp_str = tmp_path.to_string_lossy().to_string();
        self.conn.execute("VACUUM INTO ?1", params![tmp_str])?;

        let verify = (|| -> DbResult<Vec<u8>> {
            let check_conn = Connection::open(&tmp_path)?;
            check_conn.query_row("PRAGMA journal_mode=DELETE", [], |r| r.get::<_, String>(0))?;
            check_conn.pragma_update(None, "synchronous", "FULL")?;
            let status: String =
                check_conn.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
            if !status.eq_ignore_ascii_case("ok") {
                return err(format!("exported snapshot failed integrity_check: {status}"));
            }
            drop(check_conn);
            Ok(std::fs::read(&tmp_path)?)
        })();
        let _ = std::fs::remove_file(&tmp_path);
        verify
    }

    /// Validate and atomically install a clean single-file SQLite snapshot at `target_path`.
    /// Rejects corrupt or truncated bytes via `PRAGMA integrity_check` BEFORE touching
    /// `target_path`, forces `PRAGMA journal_mode=DELETE`, and removes any stray WAL/SHM files.
    pub fn import_clean_snapshot_bytes(target_path: &Path, bytes: &[u8]) -> DbResult<()> {
        if bytes.len() < 100 || &bytes[..16] != b"SQLite format 3\0" {
            return err("invalid SQLite snapshot header");
        }
        let parent = target_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        std::fs::create_dir_all(parent)?;

        let file_name = target_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("db.rdb");
        let tmp_path = parent.join(format!(
            ".{file_name}.rn-snap-{}-{}.tmp",
            std::process::id(),
            new_id()
        ));

        let install = (|| -> DbResult<()> {
            {
                use std::io::Write as _;
                let mut f = std::fs::OpenOptions::new()
                    .write(true)
                    .create(true)
                    .truncate(true)
                    .open(&tmp_path)?;
                f.write_all(bytes)?;
                f.sync_all()?;
            }
            {
                let check_conn = Connection::open(&tmp_path)?;
                check_conn.query_row("PRAGMA journal_mode=DELETE", [], |r| {
                    r.get::<_, String>(0)
                })?;
                check_conn.pragma_update(None, "synchronous", "FULL")?;
                let status: String =
                    check_conn.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
                if !status.eq_ignore_ascii_case("ok") {
                    return err(format!("incoming snapshot failed integrity_check: {status}"));
                }
                // Confirm RiddleNote metadata table is present and readable.
                let _: String = check_conn
                    .query_row("SELECT value FROM _rn_meta WHERE key='db_id'", [], |r| r.get(0))
                    .map_err(|e| DbError(format!("incoming snapshot missing _rn_meta.db_id: {e}")))?;
            }
            // Remove any stray sidecar files left by external tools before atomic swap.
            for suffix in ["-wal", "-shm", "-journal"] {
                let sidecar = format!("{}{}", target_path.display(), suffix);
                let _ = std::fs::remove_file(sidecar);
            }
            std::fs::rename(&tmp_path, target_path)?;
            #[cfg(unix)]
            {
                if let Ok(dir) = std::fs::File::open(parent) {
                    let _ = dir.sync_all();
                }
            }
            Ok(())
        })();

        if install.is_err() {
            let _ = std::fs::remove_file(&tmp_path);
        }
        install
    }

    fn max_seen_seq_for_origin(&self, origin: &str) -> DbResult<i64> {
        let frontier_seq: i64 = self
            .conn
            .query_row(
                "SELECT COALESCE(seq, 0) FROM _rn_frontier WHERE origin=?1",
                params![origin],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let delta_seq: i64 = self
            .conn
            .query_row(
                "SELECT COALESCE(MAX(seq), 0) FROM _rn_delta WHERE origin=?1",
                params![origin],
                |r| r.get(0),
            )
            .unwrap_or(0);
        Ok(frontier_seq.max(delta_seq))
    }

    /// Initialize writer state on `Database::open` without mutating the file on disk.
    /// When a `.rdb` was created on another device and synced over, its `_rn_local_state`
    /// still holds the remote creator's `node_id`; using `caller_node_id` ensures each
    /// device writes under its own unique origin and never collides on `(origin, seq)`.
    fn reload_local_state_for_open(&mut self, caller_node_id: &str) -> DbResult<()> {
        let (stored_node, phys, logical, stored_next) = self.conn.query_row(
            "SELECT node_id,last_phys,last_logical,next_seq FROM _rn_local_state WHERE id=1",
            [], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?)))?;
        let use_caller = !caller_node_id.trim().is_empty() && !stored_node.starts_with("w-");
        let effective_node = if use_caller {
            caller_node_id.to_string()
        } else {
            stored_node.clone()
        };
        let max_seen = self.max_seen_seq_for_origin(&effective_node)?;
        self.node_id = effective_node.clone();
        self.last_phys = phys;
        self.last_logical = logical;
        self.next_seq = if effective_node == stored_node {
            stored_next.max(max_seen + 1)
        } else {
            max_seen + 1
        };
        Ok(())
    }

    pub(super) fn reload_local_state(&mut self) -> DbResult<()> {
        let current = self.node_id.clone();
        self.reload_local_state_for_open(&current)
    }

    fn save_local_state(&self) -> DbResult<()> {
        self.conn.execute(
            "UPDATE _rn_local_state SET node_id=?1,last_phys=?2,last_logical=?3,next_seq=?4 WHERE id=1",
            params![self.node_id, self.last_phys, self.last_logical, self.next_seq],
        )?;
        Ok(())
    }

    pub fn checkpoint(&self) -> DbResult<()> {
        self.conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get::<_, i64>(0).map(|_| ()))?;
        Ok(())
    }

    pub fn file_bytes(&self) -> u64 {
        let _ = self.checkpoint();
        let mut total = std::fs::metadata(&self.path).map(|m| m.len()).unwrap_or(0);
        for suffix in ["-wal", "-shm"] {
            let p = format!("{}{}", self.path.display(), suffix);
            total += std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
        }
        total
    }

    // -- HLC -----------------------------------------------------------------
    pub(super) fn tick(&mut self, phys_override: Option<i64>) -> (i64, i64, String) {
        let now = phys_override.unwrap_or_else(now_ms);
        let p = now.max(self.last_phys);
        if p == self.last_phys {
            self.last_logical += 1;
            if self.last_logical > 0xFFFF {
                self.last_phys += 1;
                self.last_logical = 0;
                return (self.last_phys, 0, self.node_id.clone());
            }
        } else {
            self.last_logical = 0;
        }
        self.last_phys = p;
        (p, self.last_logical, self.node_id.clone())
    }

    pub(super) fn observe(&mut self, phys: i64, logical: i64) {
        if phys > self.last_phys {
            self.last_phys = phys;
            self.last_logical = logical;
        } else if phys == self.last_phys && logical > self.last_logical {
            self.last_logical = logical;
        }
    }

    // -- schema registry -------------------------------------------------------
    pub fn tables(&self) -> DbResult<Vec<TableInfo>> {
        let mut stmt = self.conn.prepare(
            "SELECT table_id,name,dedup_mode,dropped,ver_token FROM _rn_schema_tables ORDER BY table_id")?;
        let rows = stmt.query_map([], |r| {
            Ok(TableInfo {
                table_id: r.get(0)?,
                name: r.get(1)?,
                dedup_mode: r.get::<_, Option<String>>(2)?.unwrap_or_else(|| "none".into()),
                dropped: r.get::<_, i64>(3)? != 0,
                ver_token: r.get::<_, Option<Vec<u8>>>(4)?.unwrap_or_default(),
            })
        })?.collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn columns(&self, table_id: &str) -> DbResult<Vec<ColumnInfo>> {
        let mut stmt = self.conn.prepare(
            "SELECT column_id,table_id,ordinal,name,kind,target_table_id,target_column_id,dropped,ver_token,indexed \
             FROM _rn_schema_columns WHERE table_id=?1 ORDER BY ordinal")?;
        let rows = stmt.query_map(params![table_id], |r| {
            Ok(ColumnInfo {
                column_id: r.get(0)?,
                table_id: r.get(1)?,
                ordinal: r.get(2)?,
                name: r.get(3)?,
                kind: r.get::<_, Option<String>>(4)?.unwrap_or_else(|| "text".into()),
                target_table_id: r.get(5)?,
                target_column_id: r.get(6)?,
                dropped: r.get::<_, i64>(7)? != 0,
                ver_token: r.get::<_, Option<Vec<u8>>>(8)?.unwrap_or_default(),
                indexed: r.get::<_, Option<i64>>(9).ok().flatten().unwrap_or(0) != 0,
            })
        })?.collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn all_columns(&self) -> DbResult<Vec<ColumnInfo>> {
        let mut out = Vec::new();
        for t in self.tables()? {
            out.extend(self.columns(&t.table_id)?);
        }
        Ok(out)
    }

    pub fn table_by_id(&self, table_id: &str) -> DbResult<Option<TableInfo>> {
        Ok(self.tables()?.into_iter().find(|t| t.table_id == table_id))
    }

    /// Resolve a table reference (id or canonical live name -> lowest id).
    pub fn resolve_table(&self, r: &str) -> DbResult<TableInfo> {
        let tables = self.tables()?;
        if let Some(t) = tables.iter().find(|t| t.table_id == r) {
            return Ok(t.clone());
        }
        let mut cands: Vec<&TableInfo> = tables.iter().filter(|t| !t.dropped && t.name == r).collect();
        cands.sort_by(|a, b| a.table_id.cmp(&b.table_id));
        cands.first().map(|t| (*t).clone()).ok_or_else(|| DbError(format!("no such table: {r}")))
    }

    pub fn resolve_column(&self, table_id: &str, r: &str) -> DbResult<ColumnInfo> {
        let cols = self.columns(table_id)?;
        if let Some(c) = cols.iter().find(|c| c.column_id == r) {
            return Ok(c.clone());
        }
        let mut cands: Vec<&ColumnInfo> = cols.iter().filter(|c| !c.dropped && c.name == r).collect();
        cands.sort_by_key(|c| c.ordinal);
        // Lab semantics: canonical name resolution = lowest ordinal.
        cands.first().map(|c| (*c).clone()).ok_or_else(|| DbError(format!("no such column: {table_id}.{r}")))
    }

    pub(super) fn column_by_id(&self, column_id: &str) -> DbResult<Option<ColumnInfo>> {
        let mut stmt = self.conn.prepare(
            "SELECT column_id,table_id,ordinal,name,kind,target_table_id,target_column_id,dropped,ver_token,indexed \
             FROM _rn_schema_columns WHERE column_id=?1")?;
        let mut rows = stmt.query(params![column_id])?;
        if let Some(r) = rows.next()? {
            Ok(Some(ColumnInfo {
                column_id: r.get(0)?,
                table_id: r.get(1)?,
                ordinal: r.get(2)?,
                name: r.get(3)?,
                kind: r.get::<_, Option<String>>(4)?.unwrap_or_else(|| "text".into()),
                target_table_id: r.get(5)?,
                target_column_id: r.get(6)?,
                dropped: r.get::<_, i64>(7)? != 0,
                ver_token: r.get::<_, Option<Vec<u8>>>(8)?.unwrap_or_default(),
                indexed: r.get::<_, Option<i64>>(9).ok().flatten().unwrap_or(0) != 0,
            }))
        } else {
            Ok(None)
        }
    }

    pub(super) fn max_ordinal(&self, table_id: &str) -> DbResult<i64> {
        let v: Option<i64> = self.conn.query_row(
            "SELECT MAX(ordinal) FROM _rn_schema_columns WHERE table_id=?1",
            params![table_id], |r| r.get(0))?;
        Ok(v.unwrap_or(-1) + 1)
    }

    pub(super) fn ensure_physical_table(&self, table_id: &str) -> DbResult<()> {
        let cols = self.columns(table_id)?;
        if cols.is_empty() {
            return Ok(());
        }
        let tname = phys_table_name(table_id);
        let mut defs = vec![
            "\"row_id\" TEXT PRIMARY KEY".to_string(),
            "\"_deleted\" INT NOT NULL DEFAULT 0".to_string(),
            "\"_rn_ver\" BLOB".to_string(),
            "\"_del_origin\" TEXT".to_string(),
            "\"_del_seq\" INT".to_string(),
        ];
        defs.push("\"_rn_dup_of\" TEXT".to_string());
        defs.push("\"_rn_hash\" BLOB".to_string());
        for c in &cols {
            defs.push(format!("\"c{}\" TEXT", c.ordinal));
        }
        self.conn.execute_batch(&format!(
            "CREATE TABLE IF NOT EXISTS {}({})", qident(&tname), defs.join(",")))?;
        // additive columns for schemas learned later
        let mut stmt = self.conn.prepare(&format!("PRAGMA table_info({})", qident(&tname)))?;
        let existing: std::collections::HashSet<String> = stmt
            .query_map([], |r| r.get::<_, String>(1))?
            .collect::<Result<_, _>>()?;
        drop(stmt);
        for c in &cols {
            let cn = format!("c{}", c.ordinal);
            if !existing.contains(&cn) {
                self.conn.execute_batch(&format!(
                    "ALTER TABLE {} ADD COLUMN {} TEXT", qident(&tname), qident(&cn)))?;
            }
        }
        if let Some(t) = self.table_by_id(table_id)? {
            if t.dedup_mode == "exact" {
                self.conn.execute_batch(&format!(
                    "CREATE INDEX IF NOT EXISTS {} ON {}(_rn_hash) WHERE _deleted=0",
                    qident(&format!("idx_hash_{table_id}")), qident(&tname)))?;
            }
        }
        for c in &cols {
            let idx_name = format!("idx_{}_{}", table_id, c.ordinal);
            if c.indexed && !c.dropped {
                self.conn.execute_batch(&format!(
                    "CREATE INDEX IF NOT EXISTS {} ON {}({}) WHERE _deleted=0 AND _rn_dup_of IS NULL",
                    qident(&idx_name), qident(&tname), qident(&format!("c{}", c.ordinal))))?;
            } else {
                self.conn.execute_batch(&format!("DROP INDEX IF EXISTS {}", qident(&idx_name)))?;
            }
        }
        Ok(())
    }

    pub(super) fn physical_exists(&self, table_id: &str) -> DbResult<bool> {
        let n: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
            params![phys_table_name(table_id)], |r| r.get(0))?;
        Ok(n > 0)
    }

    // -- bundle construction ---------------------------------------------------
    pub(super) fn resolve_ref_value(&self, target_table: &str, target_column: &str, key: &Value) -> DbResult<Value> {
        let tinfo = self.resolve_table(target_table)?;
        let cinfo = self.resolve_column(&tinfo.table_id, target_column)?;
        // Try the key as supplied, then numeric/text coercions (grid edits
        // arrive as text while natural keys are often ints).
        let mut variants: Vec<Value> = vec![key.clone()];
        match key {
            Value::Text(s) => {
                if let Ok(i) = s.trim().parse::<i64>() {
                    variants.push(Value::Int(i));
                }
                if let Ok(f) = s.trim().parse::<f64>() {
                    variants.push(Value::from_f64(f));
                }
            }
            Value::Int(i) => variants.push(Value::Text(i.to_string())),
            _ => {}
        }
        let rows = self.raw_rows(&tinfo.table_id)?;
        for variant in &variants {
            let mut cands: Vec<String> = Vec::new();
            for (rid, vals) in &rows {
                if vals.deleted || vals.dup_of.is_some() {
                    continue;
                }
                if let Some(v) = vals.values.get(&cinfo.ordinal) {
                    if v == variant {
                        cands.push(rid.clone());
                    }
                }
            }
            if !cands.is_empty() {
                cands.sort();
                return Ok(Value::Ref { uuid: cands.first().cloned(), key: Box::new(variant.clone()) });
            }
        }
        Ok(Value::Ref { uuid: None, key: Box::new(key.clone()) })
    }


    pub fn raw_rows(&self, table_id: &str) -> DbResult<BTreeMap<String, RawRow>> {
        let mut out = BTreeMap::new();
        if !self.physical_exists(table_id)? {
            return Ok(out);
        }
        let cols = self.columns(table_id)?;
        if cols.is_empty() {
            return Ok(out);
        }
        let colsql = cols.iter().map(|c| format!("\"c{}\"", c.ordinal)).collect::<Vec<_>>().join(",");
        let sql = format!(
            "SELECT row_id,_deleted,_rn_dup_of,{colsql} FROM {} ORDER BY row_id",
            qident(&phys_table_name(table_id)));
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, Option<String>>(2)?,
                cols.iter().enumerate().map(|(i, c)| {
                    let s: Option<String> = r.get(3 + i).ok().flatten();
                    let v = match &s {
                        Some(txt) => serde_json::from_str::<JsonValue>(txt)
                            .map(|j| tagged_to_value(&j).unwrap_or(Value::Null))
                            .unwrap_or(Value::Null),
                        None => Value::Null,
                    };
                    (c.ordinal, v)
                }).collect::<BTreeMap<_, _>>()))
        })?.collect::<Result<Vec<_>, _>>()?;
        for (rid, deleted, dup_of, values) in rows {
            out.insert(rid, RawRow { deleted: deleted != 0, dup_of, values });
        }
        Ok(out)
    }

    pub(super) fn read_row_values(&self, table_id: &str, rid: &str) -> DbResult<Option<BTreeMap<i64, Value>>> {
        Ok(self.raw_rows(table_id)?.get(rid).map(|r| r.values.clone()))
    }

    // -- exact dedup ------------------------------------------------------------------

    fn row_content_hash(&self, table_id: &str, rid: &str) -> DbResult<Option<Vec<u8>>> {
        let vals = match self.read_row_values(table_id, rid)? {
            Some(v) => v,
            None => return Ok(None),
        };
        let mut pairs: Vec<(i64, JsonValue)> = vals.iter().map(|(o, v)| (*o, value_to_tagged(v))).collect();
        pairs.sort_by_key(|(o, _)| *o);
        let s = canonical_json_string(&JsonValue::Array(
            pairs.into_iter().map(|(_, j)| j).collect::<Vec<_>>()));
        Ok(Some(blake3::hash(s.as_bytes()).as_bytes()[..8].to_vec()))
    }

    pub(super) fn refresh_row_hash(&self, table_id: &str, rid: &str) -> DbResult<()> {
        if !self.physical_exists(table_id)? {
            return Ok(());
        }
        let hash = self.row_content_hash(table_id, rid)?;
        if let Some(h) = hash {
            self.conn.execute(
                &format!("UPDATE {} SET _rn_hash=?1 WHERE row_id=?2", qident(&phys_table_name(table_id))),
                params![h, rid])?;
        }
        Ok(())
    }

    pub(super) fn recompute_dup(&self, table_id: &str) -> DbResult<()> {
        if !self.physical_exists(table_id)? {
            return Ok(());
        }
        let dt = qident(&phys_table_name(table_id));
        self.conn.execute(&format!("UPDATE {} SET _rn_dup_of=NULL WHERE _rn_dup_of IS NOT NULL", dt), [])?;
        let rows: Vec<(Vec<u8>, String)> = {
            let mut stmt = self.conn.prepare(&format!(
                "SELECT _rn_hash,row_id FROM {} WHERE _deleted=0 AND _rn_hash IS NOT NULL ORDER BY _rn_hash,row_id", dt))?;
            stmt.query_map([], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, String>(1)?)))?
                .collect::<Result<Vec<_>, _>>()?
        };
        let mut i = 0;
        while i < rows.len() {
            let mut j = i + 1;
            while j < rows.len() && rows[j].0 == rows[i].0 {
                j += 1;
            }
            if j - i > 1 {
                let survivor = rows[i].1.clone();
                for k in i + 1..j {
                    self.conn.execute(
                        &format!("UPDATE {} SET _rn_dup_of=?1 WHERE row_id=?2", dt),
                        params![survivor, rows[k].1])?;
                }
            }
            i = j;
        }
        Ok(())
    }

    // -- snapshot / state transfer ------------------------------------------------------


    pub fn insert_row(&mut self, table_ref: &str, values: &[(String, Value)]) -> DbResult<String> {
        let table = self.resolve_table(table_ref)?;
        let mut resolved: Vec<(String, Value)> = Vec::new();
        for (col_ref, v) in values {
            let col = self.resolve_column(&table.table_id, col_ref)?;
            resolved.push((col.column_id, v.clone()));
        }
        let row_id = new_id();
        let bundle = self.make_bundle(&[Action::Create {
            table_id: table.table_id.clone(), row_id: row_id.clone(), values: resolved }])?;
        self.apply_bundle(bundle)?;
        Ok(row_id)
    }

    pub fn update_cells(&mut self, table_ref: &str, row_id: &str, cells: &[(String, Value)]) -> DbResult<()> {
        let table = self.resolve_table(table_ref)?;
        let mut actions = Vec::new();
        for (col_ref, v) in cells {
            let col_id = if col_ref == DELETED_COL {
                DELETED_COL.to_string()
            } else {
                self.resolve_column(&table.table_id, col_ref)?.column_id
            };
            actions.push(Action::Set {
                table_id: table.table_id.clone(), row_id: row_id.to_string(),
                column_id: col_id, value: v.clone() });
        }
        let bundle = self.make_bundle(&actions)?;
        self.apply_bundle(bundle)?;
        Ok(())
    }

    pub fn set_deleted(&mut self, table_ref: &str, row_id: &str, deleted: bool) -> DbResult<()> {
        self.update_cells(table_ref, row_id, &[(DELETED_COL.to_string(), Value::Bool(deleted))])
    }

    // -- canonical dump ---------------------------------------------------------------------

    pub fn canonical_dump(&self, visible_only: bool) -> DbResult<JsonValue> {
        // raw state by table_id
        let tables = self.tables()?;
        let mut raw_by_table: BTreeMap<String, BTreeMap<String, RawRow>> = BTreeMap::new();
        let mut cols_by_table: BTreeMap<String, Vec<ColumnInfo>> = BTreeMap::new();
        for t in &tables {
            raw_by_table.insert(t.table_id.clone(), self.raw_rows(&t.table_id)?);
            cols_by_table.insert(t.table_id.clone(), self.columns(&t.table_id)?);
        }
        let mut out = Map::new();
        for t in &tables {
            let cols = cols_by_table.get(&t.table_id).cloned().unwrap_or_default();
            let mut table_obj = Map::new();
            let rows = raw_by_table.get(&t.table_id).cloned().unwrap_or_default();
            for (rid, row) in &rows {
                let mut vals = Map::new();
                for c in &cols {
                    if c.dropped {
                        continue;
                    }
                    let v = row.values.get(&c.ordinal).cloned().unwrap_or(Value::Null);
                    let plain = match &v {
                        Value::Ref { uuid, key } => {
                            let mut chosen: Option<String> = None;
                            let mut broken = true;
                            if let (Some(tt), Some(tc)) = (&c.target_table_id, &c.target_column_id) {
                                let tcols = cols_by_table.get(tt).cloned().unwrap_or_default();
                                let tord = tcols.iter().find(|x| &x.column_id == tc).map(|x| x.ordinal);
                                if let (Some(trows), Some(tord)) = (raw_by_table.get(tt), tord) {
                                    let mut cands: Vec<String> = trows.iter()
                                        .filter(|(_, r)| !r.deleted && r.dup_of.is_none()
                                            && r.values.get(&tord).map(|x| x == key.as_ref()).unwrap_or(false))
                                        .map(|(id, _)| id.clone()).collect();
                                    cands.sort();
                                    if let Some(first) = cands.first() {
                                        chosen = Some(first.clone());
                                        broken = false;
                                    }
                                }
                            }
                            if chosen.is_none() {
                                if let (Some(u), Some(tt)) = (uuid, &c.target_table_id) {
                                    if let Some(trows) = raw_by_table.get(tt) {
                                        if let Some(parent) = trows.get(u) {
                                            chosen = Some(u.clone());
                                            broken = parent.deleted;
                                        }
                                    }
                                }
                            }
                            json!({"uuid": chosen, "key": value_to_json(key), "broken": broken})
                        }
                        other => value_to_json(other),
                    };
                    vals.insert(c.column_id.clone(), plain);
                }
                let mut entry = Map::new();
                entry.insert("deleted".into(), json!(row.deleted));
                entry.insert("values".into(), JsonValue::Object(vals));
                table_obj.insert(rid.clone(), JsonValue::Object(entry));
            }
            out.insert(t.table_id.clone(), JsonValue::Object(table_obj));
        }
        let full = JsonValue::Object(out);
        if !visible_only {
            return Ok(full);
        }
        // visible projection: live rows, exact-dedup hidden rows excluded
        let mut vis = Map::new();
        let obj = full.as_object().cloned().unwrap_or_default();
        for t in &tables {
            let rows = obj.get(&t.table_id).and_then(|x| x.as_object()).cloned().unwrap_or_default();
            let mut live: BTreeMap<String, JsonValue> = BTreeMap::new();
            for (rid, entry) in &rows {
                if entry.get("deleted").and_then(|x| x.as_bool()).unwrap_or(false) {
                    continue;
                }
                live.insert(rid.clone(), entry.get("values").cloned().unwrap_or(JsonValue::Null));
            }
            if t.dedup_mode == "exact" {
                let mut groups: BTreeMap<String, Vec<String>> = BTreeMap::new();
                for (rid, vals) in &live {
                    groups.entry(canonical_json_string(vals)).or_default().push(rid.clone());
                }
                let mut hidden: BTreeSet<String> = BTreeSet::new();
                for rids in groups.values_mut() {
                    if rids.len() > 1 {
                        rids.sort();
                        hidden.extend(rids[1..].iter().cloned());
                    }
                }
                live.retain(|rid, _| !hidden.contains(rid));
            } else {
                // honor materialized dup marks even in none mode? No: none
                // tables never maintain dup_of. Keep live as-is.
            }
            let mut table_obj = Map::new();
            for (rid, vals) in live {
                let mut e = Map::new();
                e.insert("deleted".into(), json!(false));
                e.insert("values".into(), vals);
                table_obj.insert(rid, JsonValue::Object(e));
            }
            vis.insert(t.table_id.clone(), JsonValue::Object(table_obj));
        }
        Ok(JsonValue::Object(vis))
    }

    pub fn dump_hash(&self, visible_only: bool) -> DbResult<String> {
        let dump = self.canonical_dump(visible_only)?;
        Ok(hex::encode(blake3::hash(canonical_json_string(&dump).as_bytes()).as_bytes()[..16].to_vec()))
    }

    // -- visible row lookup by natural refs for tests/UI -------------------------------------

    pub fn visible_rows_named(&self, table_ref: &str) -> DbResult<BTreeMap<String, BTreeMap<String, Value>>> {
        let t = self.resolve_table(table_ref)?;
        let cols = self.columns(&t.table_id)?;
        let mut out = BTreeMap::new();
        for (rid, row) in self.raw_rows(&t.table_id)? {
            if row.deleted || row.dup_of.is_some() {
                continue;
            }
            let mut m = BTreeMap::new();
            for c in &cols {
                if c.dropped {
                    continue;
                }
                m.insert(c.name.clone(), row.values.get(&c.ordinal).cloned().unwrap_or(Value::Null));
            }
            out.insert(rid, m);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests_helpers;
#[cfg(test)]
mod tests_crdt;
#[cfg(test)]
mod tests_sync;
