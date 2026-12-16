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
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value as JsonValue};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::path::{Path, PathBuf};

// ---------------------------------------------------------------------------
// errors
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub struct DbError(pub String);

impl fmt::Display for DbError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}
impl std::error::Error for DbError {}
impl From<rusqlite::Error> for DbError {
    fn from(e: rusqlite::Error) -> Self {
        DbError(e.to_string())
    }
}
impl From<serde_json::Error> for DbError {
    fn from(e: serde_json::Error) -> Self {
        DbError(e.to_string())
    }
}
impl From<std::io::Error> for DbError {
    fn from(e: std::io::Error) -> Self {
        DbError(e.to_string())
    }
}
pub type DbResult<T> = Result<T, DbError>;
fn err<T>(msg: impl Into<String>) -> DbResult<T> {
    Err(DbError(msg.into()))
}

// ---------------------------------------------------------------------------
// HLC tokens: 48b phys_ms | 16b logical | 32b node prefix (blake3).
// This packed byte order IS the canonical total order everywhere.
// ---------------------------------------------------------------------------

pub type Token = [u8; 12];
pub const ZERO_TOKEN: Token = [0u8; 12];

pub fn pack_token(phys_ms: i64, logical: i64, node_id: &str) -> Token {
    let mut t = [0u8; 12];
    let p = (phys_ms.max(0) as u64).to_be_bytes();
    t[..6].copy_from_slice(&p[2..]);
    let l = (logical.clamp(0, 0xFFFF) as u16).to_be_bytes();
    t[6..8].copy_from_slice(&l);
    let h = blake3::hash(node_id.as_bytes());
    t[8..12].copy_from_slice(&h.as_bytes()[..4]);
    t
}

// ---------------------------------------------------------------------------
// typed cell values <-> canonical tagged JSON
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Int(i64),
    /// f64 stored by bit pattern (preserves -0.0 / NaN payloads distinctly).
    Real(u64),
    Text(String),
    Bool(bool),
    Bytes(Vec<u8>),
    /// Stored foreign key: pseudo-key hint + user natural key.
    Ref { uuid: Option<String>, key: Box<Value> },
    /// Pre-resolution input only (`{"$ref": key}`); resolved at bundle build,
    /// never persisted in an op.
    RefKey(Box<Value>),
}

impl Value {
    pub fn from_f64(x: f64) -> Value {
        Value::Real(x.to_bits())
    }
}

pub fn value_to_tagged(v: &Value) -> JsonValue {
    match v {
        Value::Null => json!({"t": "null"}),
        Value::Int(i) => json!({"t": "int", "v": i}),
        Value::Real(bits) => json!({"t": "real", "v": bits}),
        Value::Text(s) => json!({"t": "text", "v": s}),
        Value::Bool(b) => json!({"t": "bool", "v": b}),
        Value::Bytes(b) => json!({"t": "bytes", "v": hex::encode(b)}),
        Value::Ref { uuid, key } => json!({"t": "ref", "uuid": uuid, "key": value_to_tagged(key)}),
        Value::RefKey(key) => json!({"t": "ref", "uuid": JsonValue::Null, "key": value_to_tagged(key)}),
    }
}


pub fn tagged_to_value(j: &JsonValue) -> DbResult<Value> {
    let t = j.get("t").and_then(|x| x.as_str()).unwrap_or("");
    Ok(match t {
        "null" | "" => Value::Null,
        "int" => Value::Int(j.get("v").and_then(|x| x.as_i64()).unwrap_or(0)),
        "real" => Value::Real(j.get("v").and_then(|x| x.as_u64()).unwrap_or(0)),
        "text" => Value::Text(j.get("v").and_then(|x| x.as_str()).unwrap_or("").to_string()),
        "bool" => Value::Bool(j.get("v").and_then(|x| x.as_bool()).unwrap_or(false)),
        "bytes" => {
            let s = j.get("v").and_then(|x| x.as_str()).unwrap_or("");
            Value::Bytes(hex::decode(s).unwrap_or_default())
        }
        "ref" => {
            let uuid = j.get("uuid").and_then(|x| x.as_str()).map(|s| s.to_string());
            let key = match j.get("key") {
                Some(k) => tagged_to_value(k)?,
                None => Value::Null,
            };
            Value::Ref { uuid, key: Box::new(key) }
        }
        _ => Value::Null,
    })
}

/// Frontend JSON input -> domain value. `{"$ref": key}` becomes RefKey,
/// `{"$bytes": "<hex>"}` becomes Bytes, arrays/objects become Text(JSON).
pub fn json_input_to_value(j: &JsonValue) -> Value {
    match j {
        JsonValue::Null => Value::Null,
        JsonValue::Bool(b) => Value::Bool(*b),
        JsonValue::Number(n) => {
            if let Some(i) = n.as_i64() {
                Value::Int(i)
            } else if let Some(u) = n.as_u64() {
                Value::Int(u as i64)
            } else if let Some(f) = n.as_f64() {
                Value::from_f64(f)
            } else {
                Value::Null
            }
        }
        JsonValue::String(s) => Value::Text(s.clone()),
        JsonValue::Object(m) => {
            if let Some(k) = m.get("$ref_uuid") {
                let uuid = if k.is_null() { None } else { Some(k.as_str().unwrap_or_default().to_string()) };
                let key = m.get("key").or_else(|| m.get("$ref"));
                if let Some(key) = key {
                    return Value::Ref { uuid, key: Box::new(json_input_to_value(key)) };
                }
            }
            if let Some(k) = m.get("$ref") {
                return Value::RefKey(Box::new(json_input_to_value(k)));
            }
            if let Some(k) = m.get("$bytes").and_then(|x| x.as_str()) {
                return Value::Bytes(hex::decode(k).unwrap_or_default());
            }
            Value::Text(JsonValue::Object(m.clone()).to_string())
        }
        JsonValue::Array(_) => Value::Text(j.to_string()),
    }
}

pub fn value_to_json(v: &Value) -> JsonValue {
    match v {
        Value::Null => JsonValue::Null,
        Value::Int(i) => json!(i),
        Value::Real(bits) => {
            let f = f64::from_bits(*bits);
            serde_json::Number::from_f64(f).map(JsonValue::Number).unwrap_or_else(|| json!(f.to_string()))
        }
        Value::Text(s) => json!(s),
        Value::Bool(b) => json!(b),
        Value::Bytes(b) => json!({"$bytes": hex::encode(b)}),
        Value::Ref { uuid, key } => json!({"$ref_uuid": uuid, "key": value_to_json(key)}),
        Value::RefKey(key) => json!({"$ref": value_to_json(key)}),
    }
}

// ---------------------------------------------------------------------------
// compact version blob
// ---------------------------------------------------------------------------

fn put_varint(out: &mut Vec<u8>, mut n: u64) {
    loop {
        let b = (n & 0x7F) as u8;
        n >>= 7;
        if n == 0 {
            out.push(b);
            break;
        }
        out.push(b | 0x80);
    }
}

fn get_varint(buf: &[u8], i: &mut usize) -> u64 {
    let mut val: u64 = 0;
    let mut shift = 0;
    loop {
        let b = buf[*i];
        *i += 1;
        val |= ((b & 0x7F) as u64) << shift;
        shift += 7;
        if b & 0x80 == 0 {
            break;
        }
    }
    val
}

/// versions: ordinal -> token, with key -1 = deleted-flag token.
/// covered: columns [0, covered) default to the base token; columns at or
/// beyond it (added later) decode as ZERO_TOKEN.
pub fn ver_encode(versions: &BTreeMap<i64, Token>, covered: usize) -> Vec<u8> {
    let present: Vec<Token> = (0..covered as i64)
        .map(|o| versions.get(&o).copied().unwrap_or(ZERO_TOKEN))
        .collect();
    let deleted_tok = versions.get(&-1).copied().unwrap_or(ZERO_TOKEN);
    // base = modal token (deterministic: highest count, then smallest token)
    let mut counts: BTreeMap<Token, usize> = BTreeMap::new();
    for t in &present {
        *counts.entry(*t).or_insert(0) += 1;
    }
    let base = counts
        .iter()
        .max_by(|a, b| a.1.cmp(b.1).then_with(|| b.0.cmp(a.0)))
        .map(|(t, _)| *t)
        .unwrap_or(ZERO_TOKEN);
    let overrides: Vec<(usize, Token)> = present
        .iter()
        .enumerate()
        .filter(|(_, t)| **t != base)
        .map(|(o, t)| (o, *t))
        .collect();
    let mut out = Vec::with_capacity(26 + overrides.len() * 13);
    out.extend_from_slice(&base);
    out.extend_from_slice(&deleted_tok);
    put_varint(&mut out, covered as u64);
    put_varint(&mut out, overrides.len() as u64);
    for (o, t) in overrides {
        put_varint(&mut out, o as u64);
        out.extend_from_slice(&t);
    }
    out
}

/// Returns (ordinal -> token for 0..ncols, deleted token).
pub fn ver_decode(blob: &[u8], ncols: usize) -> (BTreeMap<i64, Token>, Token) {
    if blob.len() < 24 {
        return ((0..ncols as i64).map(|o| (o, ZERO_TOKEN)).collect(), ZERO_TOKEN);
    }
    let mut base = [0u8; 12];
    base.copy_from_slice(&blob[0..12]);
    let mut deleted_tok = [0u8; 12];
    deleted_tok.copy_from_slice(&blob[12..24]);
    let mut i = 24usize;
    let covered = get_varint(blob, &mut i) as usize;
    let nover = get_varint(blob, &mut i) as usize;
    let mut d: BTreeMap<i64, Token> = (0..ncols as i64)
        .map(|o| (o, if (o as usize) < covered { base } else { ZERO_TOKEN }))
        .collect();
    for _ in 0..nover {
        let o = get_varint(blob, &mut i) as i64;
        let mut t = [0u8; 12];
        t.copy_from_slice(&blob[i..i + 12]);
        i += 12;
        d.insert(o, t);
    }
    (d, deleted_tok)
}

// ---------------------------------------------------------------------------
// ops
// ---------------------------------------------------------------------------

pub const DELETED_COL: &str = "__deleted";
pub const KIND_CREATE: &str = "create_row";
pub const KIND_SET: &str = "set_cell";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Op {
    pub op_id: String,
    pub bundle: String,
    pub bidx: i64,
    pub bcount: i64,
    pub origin: String,
    pub seq: i64,
    pub kind: String,
    pub table_id: String,
    pub row_id: Option<String>,
    pub column_id: Option<String>,
    pub value: JsonValue,
    pub phys: i64,
    pub logical: i64,
    pub node: String,
}

impl Op {
    pub fn token(&self) -> Token {
        pack_token(self.phys, self.logical, &self.node)
    }
}

#[derive(Debug, Clone)]
pub struct Bundle {
    pub bundle_id: String,
    pub ops: Vec<Op>,
}

#[derive(Debug, Clone)]
pub enum Action {
    Create { table_id: String, row_id: String, values: Vec<(String, Value)> },
    Set { table_id: String, row_id: String, column_id: String, value: Value },
}

#[derive(Debug, Clone, Default)]
pub struct ColumnSpec {
    pub name: String,
    pub kind: String,
    pub target_table: Option<String>,
    pub target_column: Option<String>,
}

// ---------------------------------------------------------------------------
// schema registry structs
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableInfo {
    pub table_id: String,
    pub name: String,
    pub dedup_mode: String,
    pub dropped: bool,
    pub ver_token: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ColumnInfo {
    pub column_id: String,
    pub table_id: String,
    pub ordinal: i64,
    pub name: String,
    pub kind: String,
    pub target_table_id: Option<String>,
    pub target_column_id: Option<String>,
    #[serde(default)]
    pub indexed: bool,
    pub dropped: bool,
    pub ver_token: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct Manifest {
    pub vector: BTreeMap<String, i64>,
    pub tables: Vec<TableInfo>,
    pub columns: Vec<ColumnInfo>,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct RowState {
    pub table_id: String,
    pub row_id: String,
    pub deleted: bool,
    pub del_origin: Option<String>,
    pub del_seq: Option<i64>,
    /// Global column_id -> value / token. (Local ordinals differ per node
    /// for concurrently-added columns, so transfers key by column_id and
    /// translate into local slots on import.)
    pub values: BTreeMap<String, Value>,
    pub tokens: BTreeMap<String, Token>,
    pub deleted_token: Token,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub enum DeltaExport {
    Ops(Vec<Op>),
    ChangedRows { vector: BTreeMap<String, i64>, from: BTreeMap<String, i64> },
    SnapshotRequired,
}

#[derive(Debug, Default, Clone)]
#[allow(dead_code)]
pub struct TransferStats {
    pub rows: usize,
    pub bytes: usize,
    pub chunks: usize,
}

// ---------------------------------------------------------------------------
// Database
// ---------------------------------------------------------------------------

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

#[derive(Debug, Clone)]
pub struct RawRow {
    pub deleted: bool,
    pub dup_of: Option<String>,
    pub values: BTreeMap<i64, Value>, // ordinal -> value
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
        conn.query_row("PRAGMA journal_mode=WAL", [], |r| r.get::<_, String>(0))?;
        conn.pragma_update(None, "synchronous", synchronous)?;
        conn.pragma_update(None, "cache_size", -2000)?;
        conn.pragma_update(None, "mmap_size", 0)?;
        conn.pragma_update(None, "temp_store", "FILE")?;
        conn.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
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
                "INSERT INTO _rn_meta(key,value) VALUES('db_id',?1)",
                params![db_id],
            )?;
            conn.execute(
                "INSERT INTO _rn_local_state(id,node_id,last_phys,last_logical,next_seq) VALUES(1,?1,0,0,1)",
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
        db.reload_local_state()?;
        Ok(db)
    }

    pub fn db_id(&self) -> DbResult<String> {
        self.conn.query_row(
            "SELECT value FROM _rn_meta WHERE key='db_id'", [], |r| r.get::<_, String>(0))
            .map_err(|e| DbError(e.to_string()))
    }

    fn reload_local_state(&mut self) -> DbResult<()> {
        let (node, phys, logical, next) = self.conn.query_row(
            "SELECT node_id,last_phys,last_logical,next_seq FROM _rn_local_state WHERE id=1",
            [], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?)))?;
        self.node_id = node;
        self.last_phys = phys;
        self.last_logical = logical;
        self.next_seq = next;
        Ok(())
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
    fn tick(&mut self, phys_override: Option<i64>) -> (i64, i64, String) {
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

    fn observe(&mut self, phys: i64, logical: i64) {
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

    fn column_by_id(&self, column_id: &str) -> DbResult<Option<ColumnInfo>> {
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

    fn max_ordinal(&self, table_id: &str) -> DbResult<i64> {
        let v: Option<i64> = self.conn.query_row(
            "SELECT MAX(ordinal) FROM _rn_schema_columns WHERE table_id=?1",
            params![table_id], |r| r.get(0))?;
        Ok(v.unwrap_or(-1) + 1)
    }

    fn ensure_physical_table(&self, table_id: &str) -> DbResult<()> {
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

    fn physical_exists(&self, table_id: &str) -> DbResult<bool> {
        let n: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
            params![phys_table_name(table_id)], |r| r.get(0))?;
        Ok(n > 0)
    }

    // -- bundle construction ---------------------------------------------------
    fn resolve_ref_value(&self, target_table: &str, target_column: &str, key: &Value) -> DbResult<Value> {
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

    fn maybe_fail(&mut self) -> DbResult<()> {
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

    fn insert_delta(&self, op: &Op) -> DbResult<()> {
        self.conn.execute(
            "INSERT OR IGNORE INTO _rn_delta(op_id,origin,seq,bundle,bidx,bcount,kind,table_id,row_id,column_id,value_json,phys,logical,node) \
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)",
            params![op.op_id, op.origin, op.seq, op.bundle, op.bidx, op.bcount, op.kind,
                    op.table_id, op.row_id, op.column_id, op.value.to_string(),
                    op.phys, op.logical, op.node],
        )?;
        Ok(())
    }

    fn apply_op(&mut self, op: &Op) -> DbResult<()> {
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

    fn insert_shell(&self, table_id: &str, rid: &str) -> DbResult<()> {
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

    fn bump_frontier(&self, origins: &BTreeSet<String>) -> DbResult<()> {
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

    fn bump_covered(&self, origins: &BTreeSet<String>) -> DbResult<()> {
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

    fn merge_frontier(&self, vec: &BTreeMap<String, i64>) -> DbResult<()> {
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

    fn prune_delta(&mut self) -> DbResult<()> {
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

    fn read_row_values(&self, table_id: &str, rid: &str) -> DbResult<Option<BTreeMap<i64, Value>>> {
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

    fn refresh_row_hash(&self, table_id: &str, rid: &str) -> DbResult<()> {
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

    fn recompute_dup(&self, table_id: &str) -> DbResult<()> {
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

    pub fn snapshot_manifest(&self) -> DbResult<Manifest> {
        Ok(Manifest {
            vector: self.frontier()?,
            tables: self.tables()?,
            columns: self.all_columns()?,
        })
    }

    fn import_schema(&mut self, manifest: &Manifest) -> DbResult<()> {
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

    fn changed_row_keys(&self, from_vec: &BTreeMap<String, i64>) -> DbResult<Vec<(String, String)>> {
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

    // -- convenience row ops (name/id refs resolved locally) ------------------------------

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

// ---------------------------------------------------------------------------
// Virtual SQL layer (P2): validated SELECT over a temp materialization,
// restricted writes compiled to op bundles. See SQLITE_SYNC_PLAN.md §7.
// ---------------------------------------------------------------------------

use sqlparser::ast::{
    AssignmentTarget, BinaryOperator, CaseWhen, DataType as SqlDataType, Expr as SqlExpr,
    FunctionArg, FunctionArgExpr, FunctionArguments, ObjectName, ObjectNamePart,
    SetExpr, Statement as SqlStatement, TableFactor, TableObject, UnaryOperator, Value as SqlValueExt,
};
use sqlparser::dialect::GenericDialect;
use sqlparser::parser::Parser as SqlParser;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QueryResult {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<JsonValue>>,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecResult {
    pub affected: usize,
    pub row_ids: Vec<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RowsPage {
    pub columns: Vec<JsonValue>,
    pub rows: Vec<JsonValue>,
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TempTableInput {
    pub name: String,
    pub columns: Vec<String>,
    pub rows: Vec<BTreeMap<String, JsonValue>>,
}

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

fn object_name_last(name: &ObjectName) -> String {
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

fn strip_sql_literals(s: &str) -> String {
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

fn count_placeholders(expr: &SqlExpr) -> usize {
    strip_sql_literals(&expr.to_string()).matches('?').count()
}

fn has_numbered_placeholder(expr: &SqlExpr) -> bool {
    let s = strip_sql_literals(&expr.to_string());
    let b = s.as_bytes();
    (0..b.len().saturating_sub(1)).any(|i| b[i] == b'?' && b[i + 1].is_ascii_digit())
}

fn truthy(v: &Value) -> Option<bool> {
    match v {
        Value::Bool(b) => Some(*b),
        Value::Int(i) => Some(*i != 0),
        Value::Real(bits) => Some(f64::from_bits(*bits) != 0.0),
        Value::Null => None,
        Value::Text(s) => s.parse::<f64>().ok().map(|f| f != 0.0).or(Some(false)),
        _ => Some(false),
    }
}

fn values_equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Null, Value::Null) => true,
        (Value::Int(x), Value::Real(y)) => (*x as f64) == f64::from_bits(*y),
        (Value::Real(x), Value::Int(y)) => f64::from_bits(*x) == (*y as f64),
        (Value::Bool(x), Value::Int(y)) => (*x as i64) == *y,
        (Value::Int(x), Value::Bool(y)) => *x == (*y as i64),
        _ => a == b,
    }
}

fn compare_values(a: &Value, b: &Value) -> Option<std::cmp::Ordering> {
    let num = |v: &Value| -> Option<f64> {
        match v {
            Value::Int(i) => Some(*i as f64),
            Value::Real(bits) => Some(f64::from_bits(*bits)),
            Value::Bool(x) => Some(if *x { 1.0 } else { 0.0 }),
            _ => None,
        }
    };
    if let (Some(x), Some(y)) = (num(a), num(b)) {
        return x.partial_cmp(&y);
    }
    match (a, b) {
        (Value::Text(x), Value::Text(y)) => Some(x.cmp(y)),
        _ => None,
    }
}

fn textify(v: &Value) -> DbResult<String> {
    Ok(match v {
        Value::Null => return err("cannot render NULL as text here"),
        Value::Text(s) => s.clone(),
        Value::Int(i) => i.to_string(),
        Value::Real(bits) => {
            let f = f64::from_bits(*bits);
            serde_json::Number::from_f64(f).map(|n| n.to_string()).unwrap_or_else(|| f.to_string())
        }
        Value::Bool(b) => if *b { "1".into() } else { "0".into() },
        Value::Bytes(b) => String::from_utf8_lossy(b).into_owned(),
        Value::Ref { key, .. } => textify(key)?,
        Value::RefKey(key) => textify(key)?,
    })
}

fn numeric_op(op: &BinaryOperator, a: &Value, b: &Value) -> DbResult<Value> {
    if matches!(a, Value::Null) || matches!(b, Value::Null) {
        return Ok(Value::Null);
    }
    let (xi, xf) = match a {
        Value::Int(i) => (*i, *i as f64),
        Value::Real(bits) => (f64::from_bits(*bits) as i64, f64::from_bits(*bits)),
        _ => return err("arithmetic requires numeric operands"),
    };
    let _ = xi;
    let both_int = matches!(a, Value::Int(_)) && matches!(b, Value::Int(_));
    if both_int {
        let (x, y) = (match a { Value::Int(i) => *i, _ => unreachable!() },
                      match b { Value::Int(i) => *i, _ => unreachable!() });
        let r = match op {
            BinaryOperator::Plus => x.wrapping_add(y),
            BinaryOperator::Minus => x.wrapping_sub(y),
            BinaryOperator::Multiply => x.wrapping_mul(y),
            BinaryOperator::Divide => {
                if y == 0 { return Ok(Value::Null); }
                x.wrapping_div(y)
            }
            BinaryOperator::Modulo => {
                if y == 0 { return Ok(Value::Null); }
                x.wrapping_rem(y)
            }
            _ => return err("unsupported arithmetic operator"),
        };
        return Ok(Value::Int(r));
    }
    let yf = match b {
        Value::Int(i) => *i as f64,
        Value::Real(bits) => f64::from_bits(*bits),
        _ => return err("arithmetic requires numeric operands"),
    };
    let r = match op {
        BinaryOperator::Plus => xf + yf,
        BinaryOperator::Minus => xf - yf,
        BinaryOperator::Multiply => xf * yf,
        BinaryOperator::Divide => {
            if yf == 0.0 { return Ok(Value::Null); }
            xf / yf
        }
        BinaryOperator::Modulo => xf % yf,
        _ => return err("unsupported arithmetic operator"),
    };
    Ok(Value::from_f64(r))
}

fn literal_to_value(v: &SqlValueExt) -> DbResult<Value> {
    Ok(match v {
        SqlValueExt::Number(s, neg) => {
            let txt = if *neg && !s.starts_with('-') { format!("-{s}") } else { s.clone() };
            if let Ok(i) = txt.parse::<i64>() {
                Value::Int(i)
            } else if let Ok(f) = txt.parse::<f64>() {
                Value::from_f64(f)
            } else {
                return err(format!("bad numeric literal: {s}"));
            }
        }
        SqlValueExt::SingleQuotedString(s)
        | SqlValueExt::DoubleQuotedString(s)
        | SqlValueExt::TripleSingleQuotedString(s)
        | SqlValueExt::TripleDoubleQuotedString(s)
        | SqlValueExt::EscapedStringLiteral(s)
        | SqlValueExt::UnicodeStringLiteral(s)
        | SqlValueExt::NationalStringLiteral(s) => Value::Text(s.clone()),
        SqlValueExt::DollarQuotedString(d) => Value::Text(d.value.clone()),
        SqlValueExt::HexStringLiteral(s) => Value::Bytes(hex::decode(s).unwrap_or_default()),
        SqlValueExt::SingleQuotedByteStringLiteral(s)
        | SqlValueExt::DoubleQuotedByteStringLiteral(s) => Value::Bytes(s.clone().into_bytes()),
        SqlValueExt::Boolean(b) => Value::Bool(*b),
        SqlValueExt::Null => Value::Null,
        SqlValueExt::Placeholder(_) => return err("internal: placeholder handled by evaluator"),
        _ => return err("unsupported literal in write expression"),
    })
}

type WriteEnv = HashMap<String, Value>;

fn eval_write_expr(expr: &SqlExpr, env: &WriteEnv, params: &[Value], cursor: &mut usize) -> DbResult<Value> {
    match expr {
        SqlExpr::Value(v) => {
            if let SqlValueExt::Placeholder(p) = &v.value {
                if p == "?" {
                    let val = params.get(*cursor).cloned()
                        .ok_or_else(|| DbError(format!("missing parameter {}", *cursor + 1)))?;
                    *cursor += 1;
                    return Ok(val);
                }
                if let Some(num) = p.strip_prefix('?').and_then(|s| s.parse::<usize>().ok()) {
                    if num >= 1 {
                        if let Some(val) = params.get(num - 1) {
                            return Ok(val.clone());
                        }
                    }
                    return err(format!("missing parameter {p}"));
                }
                return err(format!("named parameters are not supported: {p}"));
            }
            literal_to_value(&v.value)
        }
        SqlExpr::Identifier(id) => {
            let key = id.value.to_lowercase();
            if key == "true" { return Ok(Value::Bool(true)); }
            if key == "false" { return Ok(Value::Bool(false)); }
            env.get(&key).cloned()
                .ok_or_else(|| DbError(format!("unknown column {} in write expression", id.value)))
        }
        SqlExpr::CompoundIdentifier(parts) => {
            let full = parts.iter().map(|p| p.value.to_lowercase()).collect::<Vec<_>>().join(".");
            if let Some(v) = env.get(&full) {
                return Ok(v.clone());
            }
            let last = parts.last().map(|p| p.value.to_lowercase()).unwrap_or_default();
            env.get(&last).cloned()
                .ok_or_else(|| DbError(format!("unknown column {full} in write expression")))
        }
        SqlExpr::Nested(e) => eval_write_expr(e, env, params, cursor),
        SqlExpr::UnaryOp { op, expr } => {
            let v = eval_write_expr(expr, env, params, cursor)?;
            Ok(match op {
                UnaryOperator::Minus => match v {
                    Value::Int(i) => Value::Int(i.wrapping_neg()),
                    Value::Real(bits) => Value::from_f64(-f64::from_bits(bits)),
                    Value::Null => Value::Null,
                    _ => return err("unary minus requires a number"),
                },
                UnaryOperator::Plus => v,
                UnaryOperator::Not => match truthy(&v) {
                    Some(b) => Value::Bool(!b),
                    None => Value::Null,
                },
                _ => return err("unsupported unary operator in write expression"),
            })
        }
        SqlExpr::BinaryOp { left, op, right } => {
            match op {
                BinaryOperator::And => {
                    let l = eval_write_expr(left, env, params, cursor)?;
                    let r = eval_write_expr(right, env, params, cursor)?;
                    return Ok(match (truthy(&l), truthy(&r)) {
                        (Some(false), _) | (_, Some(false)) => Value::Bool(false),
                        (Some(true), Some(true)) => Value::Bool(true),
                        _ => Value::Null,
                    });
                }
                BinaryOperator::Or => {
                    let l = eval_write_expr(left, env, params, cursor)?;
                    let r = eval_write_expr(right, env, params, cursor)?;
                    return Ok(match (truthy(&l), truthy(&r)) {
                        (Some(true), _) | (_, Some(true)) => Value::Bool(true),
                        (Some(false), Some(false)) => Value::Bool(false),
                        _ => Value::Null,
                    });
                }
                BinaryOperator::StringConcat => {
                    let l = eval_write_expr(left, env, params, cursor)?;
                    let r = eval_write_expr(right, env, params, cursor)?;
                    if matches!(l, Value::Null) || matches!(r, Value::Null) {
                        return Ok(Value::Null);
                    }
                    return Ok(Value::Text(format!("{}{}", textify(&l)?, textify(&r)?)));
                }
                BinaryOperator::Eq | BinaryOperator::NotEq | BinaryOperator::Gt
                | BinaryOperator::Lt | BinaryOperator::GtEq | BinaryOperator::LtEq => {
                    let l = eval_write_expr(left, env, params, cursor)?;
                    let r = eval_write_expr(right, env, params, cursor)?;
                    if matches!(l, Value::Null) || matches!(r, Value::Null) {
                        return Ok(Value::Null);
                    }
                    let ord = compare_values(&l, &r);
                    let res = match op {
                        BinaryOperator::Eq => values_equal(&l, &r),
                        BinaryOperator::NotEq => !values_equal(&l, &r),
                        _ => match ord {
                            Some(o) => match op {
                                BinaryOperator::Gt => o == std::cmp::Ordering::Greater,
                                BinaryOperator::Lt => o == std::cmp::Ordering::Less,
                                BinaryOperator::GtEq => o != std::cmp::Ordering::Less,
                                BinaryOperator::LtEq => o != std::cmp::Ordering::Greater,
                                _ => unreachable!(),
                            },
                            None => return err("cannot compare these values"),
                        },
                    };
                    return Ok(Value::Bool(res));
                }
                _ => {}
            }
            let l = eval_write_expr(left, env, params, cursor)?;
            let r = eval_write_expr(right, env, params, cursor)?;
            numeric_op(op, &l, &r)
        }
        SqlExpr::Case { operand, conditions, else_result, .. } => {
            let operand_v = match operand {
                Some(o) => Some(eval_write_expr(o, env, params, cursor)?),
                None => None,
            };
            for CaseWhen { condition, result } in conditions {
                let matched = match &operand_v {
                    None => {
                        let c = eval_write_expr(condition, env, params, cursor)?;
                        truthy(&c).unwrap_or(false)
                    }
                    Some(ov) => {
                        let c = eval_write_expr(condition, env, params, cursor)?;
                        values_equal(ov, &c)
                    }
                };
                if matched {
                    return eval_write_expr(result, env, params, cursor);
                }
            }
            match else_result {
                Some(e) => eval_write_expr(e, env, params, cursor),
                None => Ok(Value::Null),
            }
        }
        SqlExpr::Cast { expr, data_type, .. } => {
            let v = eval_write_expr(expr, env, params, cursor)?;
            let t = data_type.to_string().to_uppercase();
            if t.contains("INT") {
                Ok(match v {
                    Value::Int(i) => Value::Int(i),
                    Value::Real(bits) => Value::Int(f64::from_bits(bits) as i64),
                    Value::Text(s) => Value::Int(s.trim().parse::<f64>().map(|f| f as i64).unwrap_or(0)),
                    Value::Bool(b) => Value::Int(if b { 1 } else { 0 }),
                    other => other,
                })
            } else if t.contains("REAL") || t.contains("DOUBLE") || t.contains("FLOAT") {
                Ok(match v {
                    Value::Int(i) => Value::from_f64(i as f64),
                    Value::Text(s) => Value::from_f64(s.trim().parse::<f64>().unwrap_or(0.0)),
                    other => other,
                })
            } else if t.contains("TEXT") || t.contains("CHAR") || t.contains("CLOB") {
                match v { Value::Null => Ok(Value::Null), other => Ok(Value::Text(textify(&other)?)) }
            } else {
                let _ = SqlDataType::Text;
                Ok(v)
            }
        }
        SqlExpr::IsNull(e) => Ok(Value::Bool(matches!(eval_write_expr(e, env, params, cursor)?, Value::Null))),
        SqlExpr::IsNotNull(e) => Ok(Value::Bool(!matches!(eval_write_expr(e, env, params, cursor)?, Value::Null))),
        SqlExpr::In { expr, target, negated, .. } => {
            let list: &[SqlExpr] = match target {
                sqlparser::ast::InTarget::List(l) => l,
                _ => return err("only IN (value, ...) lists are supported in writes"),
            };
            let v = eval_write_expr(expr, env, params, cursor)?;
            let mut found = false;
            for item in list {
                let iv = eval_write_expr(item, env, params, cursor)?;
                if values_equal(&v, &iv) { found = true; break; }
            }
            Ok(Value::Bool(if *negated { !found } else { found }))
        }
        SqlExpr::Function(f) => {
            let name = object_name_last(&f.name).to_lowercase();
            let mut arg_exprs: Vec<SqlExpr> = Vec::new();
            if let FunctionArguments::List(list) = &f.parameters {
                for a in &list.args {
                    let e = match a {
                        FunctionArg::Unnamed(FunctionArgExpr::Expr(e)) => e.clone(),
                        FunctionArg::Named { arg: FunctionArgExpr::Expr(e), .. } => e.clone(),
                        FunctionArg::ExprNamed { arg: FunctionArgExpr::Expr(e), .. } => e.clone(),
                        _ => return err(format!("unsupported argument form for function {name}")),
                    };
                    arg_exprs.push(e);
                }
            } else {
                return err(format!("unsupported function form for {name}"));
            }
            let mut args: Vec<Value> = Vec::new();
            for e in &arg_exprs {
                args.push(eval_write_expr(e, env, params, cursor)?);
            }
            eval_scalar_function(&name, &args)
        }
        _ => err("unsupported expression in write (only literals, params, columns, arithmetic, CASE and allowlisted functions)"),
    }
}

fn eval_scalar_function(name: &str, args: &[Value]) -> DbResult<Value> {
    let a0 = args.first().cloned().unwrap_or(Value::Null);
    Ok(match name {
        "coalesce" | "ifnull" => args.iter().find(|v| !matches!(v, Value::Null)).cloned().unwrap_or(Value::Null),
        "nullif" => {
            if args.len() == 2 && values_equal(&a0, &args[1]) { Value::Null } else { a0 }
        }
        "abs" => match a0 {
            Value::Int(i) => Value::Int(i.abs()),
            Value::Real(bits) => Value::from_f64(f64::from_bits(bits).abs()),
            Value::Text(s) => Value::from_f64(s.trim().parse::<f64>().map(|f| f.abs()).unwrap_or(0.0)),
            other => other,
        },
        "length" => match &a0 {
            Value::Text(s) => Value::Int(s.chars().count() as i64),
            Value::Bytes(b) => Value::Int(b.len() as i64),
            Value::Null => Value::Null,
            other => Value::Int(textify(other)?.chars().count() as i64),
        },
        "upper" => Value::Text(textify(&a0)?.to_uppercase()),
        "lower" => Value::Text(textify(&a0)?.to_lowercase()),
        "trim" => Value::Text(textify(&a0)?.trim().to_string()),
        "ltrim" => Value::Text(textify(&a0)?.trim_start().to_string()),
        "rtrim" => Value::Text(textify(&a0)?.trim_end().to_string()),
        "round" => {
            let x = match &a0 {
                Value::Int(i) => *i as f64,
                Value::Real(bits) => f64::from_bits(*bits),
                Value::Text(s) => s.trim().parse::<f64>().unwrap_or(0.0),
                _ => 0.0,
            };
            let n = args.get(1).map(|v| match v { Value::Int(i) => *i, _ => 0 }).unwrap_or(0).clamp(-10, 10);
            let f = 10f64.powi(n as i32);
            Value::from_f64((x * f).round() / f)
        }
        "min" | "max" => {
            if args.iter().any(|v| matches!(v, Value::Null)) {
                Value::Null
            } else {
                let mut best = a0.clone();
                for v in &args[1..] {
                    if let (Some(o), true) = (compare_values(v, &best), name == "min") {
                        if o == std::cmp::Ordering::Less { best = v.clone(); }
                    } else if let (Some(o), false) = (compare_values(v, &best), name == "min") {
                        if o == std::cmp::Ordering::Greater { best = v.clone(); }
                    }
                }
                best
            }
        }
        "hex" => {
            let bytes = match &a0 {
                Value::Bytes(b) => b.clone(),
                Value::Text(s) => s.clone().into_bytes(),
                Value::Null => return Ok(Value::Null),
                other => textify(other)?.into_bytes(),
            };
            Value::Text(hex::encode(bytes).to_uppercase())
        }
        "typeof" => Value::Text(match &a0 {
            Value::Null => "null",
            Value::Int(_) | Value::Bool(_) => "integer",
            Value::Real(_) => "real",
            Value::Text(_) => "text",
            Value::Bytes(_) => "blob",
            Value::Ref { .. } | Value::RefKey(_) => "text",
        }.into()),
        "substr" | "substring" => {
            let s = textify(&a0)?;
            let chars: Vec<char> = s.chars().collect();
            let start = args.get(1).map(|v| match v { Value::Int(i) => *i, _ => 1 }).unwrap_or(1);
            let begin = if start < 0 { (chars.len() as i64 + start).max(0) } else if start > 0 { (start - 1).min(chars.len() as i64) } else { 0 } as usize;
            let end = match args.get(2) {
                Some(Value::Int(len)) if *len >= 0 => (begin + *len as usize).min(chars.len()),
                _ => chars.len(),
            };
            Value::Text(chars[begin.min(chars.len())..end.min(chars.len())].iter().collect())
        }
        other => return err(format!("function {other} is not allowed in writes")),
    })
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

fn op_order(kind: &str) -> i64 {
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

// ---------------------------------------------------------------------------
// Tauri commands (thin wrappers; frontend wiring lands in P2)
// ---------------------------------------------------------------------------

fn open_cmd(path: &str, node_id: &str) -> DbResult<Database> {
    Database::open(path, node_id)
}

#[tauri::command]
pub fn db_create(path: String, node_id: String) -> Result<String, String> {
    Database::create(&path, &node_id).map(|d| d.db_id().unwrap_or_default()).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn db_open(path: String, node_id: String) -> Result<JsonValue, String> {
    let db = open_cmd(&path, &node_id).map_err(|e| e.to_string())?;
    let mut tables = Vec::new();
    for t in db.tables().map_err(|e| e.to_string())? {
        if t.dropped {
            continue;
        }
        let cols: Vec<JsonValue> = db.columns(&t.table_id).map_err(|e| e.to_string())?
            .iter().filter(|c| !c.dropped)
            .map(|c| json!({
                "columnId": c.column_id, "name": c.name, "kind": c.kind, "ordinal": c.ordinal,
                "targetTableId": c.target_table_id, "targetColumnId": c.target_column_id, "indexed": c.indexed
            }))
            .collect();
        tables.push(json!({"tableId": t.table_id, "name": t.name, "dedupMode": t.dedup_mode, "columns": cols}));
    }
    Ok(json!({"dbId": db.db_id().unwrap_or_default(), "tables": tables}))
}

#[tauri::command]
pub fn db_add_table(path: String, node_id: String, name: String,
                    columns: Vec<Map<String, JsonValue>>, dedup_mode: Option<String>) -> Result<String, String> {
    let mut db = open_cmd(&path, &node_id).map_err(|e| e.to_string())?;
    let specs: Vec<ColumnSpec> = columns.iter().map(|m| ColumnSpec {
        name: m.get("name").and_then(|x| x.as_str()).unwrap_or("").into(),
        kind: m.get("kind").and_then(|x| x.as_str()).unwrap_or("text").into(),
        target_table: m.get("targetTable").and_then(|x| x.as_str()).map(|s| s.into()),
        target_column: m.get("targetColumn").and_then(|x| x.as_str()).map(|s| s.into()),
    }).collect();
    let (bundle, table_id, _) = db.add_table(&name, &specs, dedup_mode.as_deref().unwrap_or("none"))
        .map_err(|e| e.to_string())?;
    db.apply_bundle(bundle).map_err(|e| e.to_string())?;
    Ok(table_id)
}

#[tauri::command]
pub fn db_add_column(path: String, node_id: String, table: String, name: String,
                     kind: Option<String>, target_table: Option<String>, target_column: Option<String>) -> Result<String, String> {
    let mut db = open_cmd(&path, &node_id).map_err(|e| e.to_string())?;
    let spec = ColumnSpec { name, kind: kind.unwrap_or_else(|| "text".into()), target_table, target_column };
    let (bundle, col_id) = db.add_column(&table, &spec).map_err(|e| e.to_string())?;
    db.apply_bundle(bundle).map_err(|e| e.to_string())?;
    Ok(col_id)
}

#[tauri::command]
pub fn db_rename_table(path: String, node_id: String, table: String, new_name: String) -> Result<(), String> {
    let mut db = open_cmd(&path, &node_id).map_err(|e| e.to_string())?;
    let b = db.rename_table(&table, &new_name).map_err(|e| e.to_string())?;
    db.apply_bundle(b).map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
pub fn db_drop_table(path: String, node_id: String, table: String) -> Result<(), String> {
    let mut db = open_cmd(&path, &node_id).map_err(|e| e.to_string())?;
    let b = db.drop_table(&table).map_err(|e| e.to_string())?;
    db.apply_bundle(b).map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
pub fn db_rename_column(path: String, node_id: String, table: String, column: String, new_name: String) -> Result<(), String> {
    let mut db = open_cmd(&path, &node_id).map_err(|e| e.to_string())?;
    let b = db.rename_column(&table, &column, &new_name).map_err(|e| e.to_string())?;
    db.apply_bundle(b).map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
pub fn db_drop_column(path: String, node_id: String, table: String, column: String) -> Result<(), String> {
    let mut db = open_cmd(&path, &node_id).map_err(|e| e.to_string())?;
    let b = db.drop_column(&table, &column).map_err(|e| e.to_string())?;
    db.apply_bundle(b).map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
pub fn db_set_column_indexed(path: String, node_id: String, table: String, column: String, indexed: bool) -> Result<(), String> {
    let mut db = open_cmd(&path, &node_id).map_err(|e| e.to_string())?;
    let b = db.set_column_indexed(&table, &column, indexed).map_err(|e| e.to_string())?;
    db.apply_bundle(b).map_err(|e| e.to_string())?;
    Ok(())
}

fn json_map_to_values(m: &BTreeMap<String, JsonValue>) -> Vec<(String, Value)> {
    m.iter().map(|(k, v)| (k.clone(), json_input_to_value(v))).collect()
}

#[tauri::command]
pub fn db_insert_row(path: String, node_id: String, table: String,
                     values: BTreeMap<String, JsonValue>) -> Result<String, String> {
    let mut db = open_cmd(&path, &node_id).map_err(|e| e.to_string())?;
    db.insert_row(&table, &json_map_to_values(&values)).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn db_update_cells(path: String, node_id: String, table: String, row_id: String,
                       values: BTreeMap<String, JsonValue>) -> Result<(), String> {
    let mut db = open_cmd(&path, &node_id).map_err(|e| e.to_string())?;
    db.update_cells(&table, &row_id, &json_map_to_values(&values)).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn db_delete_row(path: String, node_id: String, table: String, row_id: String) -> Result<(), String> {
    let mut db = open_cmd(&path, &node_id).map_err(|e| e.to_string())?;
    db.set_deleted(&table, &row_id, true).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn db_restore_row(path: String, node_id: String, table: String, row_id: String) -> Result<(), String> {
    let mut db = open_cmd(&path, &node_id).map_err(|e| e.to_string())?;
    db.set_deleted(&table, &row_id, false).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn db_dump_hash(path: String, node_id: String) -> Result<String, String> {
    let db = open_cmd(&path, &node_id).map_err(|e| e.to_string())?;
    db.dump_hash(true).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn db_query(path: String, node_id: String, sql: String,
                params: Option<Vec<JsonValue>>) -> Result<QueryResult, String> {
    let db = open_cmd(&path, &node_id).map_err(|e| e.to_string())?;
    db.query(&sql, params.as_deref().unwrap_or(&[])).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn db_exec(path: String, node_id: String, sql: String,
               params: Option<Vec<JsonValue>>) -> Result<ExecResult, String> {
    let mut db = open_cmd(&path, &node_id).map_err(|e| e.to_string())?;
    db.exec(&sql, params.as_deref().unwrap_or(&[])).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn db_list_rows(path: String, node_id: String, table: String,
                    limit: Option<usize>, after: Option<String>) -> Result<RowsPage, String> {
    let db = open_cmd(&path, &node_id).map_err(|e| e.to_string())?;
    db.list_rows(&table, limit.unwrap_or(200), after.as_deref()).map_err(|e| e.to_string())
}

/// Query frontend-materialized tables (vault notes/properties/links for
/// `sql:` blocks in notes) with the same validated SELECT engine.
#[tauri::command]
pub fn vault_query(tables: Vec<TempTableInput>, sql: String,
                   params: Option<Vec<JsonValue>>) -> Result<QueryResult, String> {
    vault_query_tables(&tables, &sql, params.as_deref().unwrap_or(&[])).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    // ---- helpers ------------------------------------------------------------

    struct TestDir(PathBuf);
    impl TestDir {
        fn new(tag: &str) -> TestDir {
            let p = std::env::temp_dir().join(format!("rn-db-test-{}-{}-{}", tag, std::process::id(), new_id()));
            std::fs::create_dir_all(&p).unwrap();
            TestDir(p)
        }
        fn path(&self, name: &str) -> PathBuf {
            self.0.join(name)
        }
    }
    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    struct SimpleRng(u64);
    impl SimpleRng {
        fn new(seed: u64) -> SimpleRng {
            SimpleRng(seed ^ 0x9E3779B97F4A7C15)
        }
        fn next_u64(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9E3779B97F4A7C15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
            z ^ (z >> 31)
        }
        fn range(&mut self, n: usize) -> usize {
            (self.next_u64() % (n as u64)) as usize
        }
        fn shuffle<T>(&mut self, v: &mut [T]) {
            for i in (1..v.len()).rev() {
                let j = self.range(i + 1);
                v.swap(i, j);
            }
        }
    }

    fn make_db(dir: &TestDir, file: &str, node: &str, cap: Option<usize>) -> Database {
        Database::create_with(dir.path(file), node, cap, "NORMAL").unwrap()
    }

    fn clone_db(src: &Database, dir: &TestDir, file: &str, new_node: &str) -> Database {
        src.checkpoint().unwrap();
        std::fs::copy(&src.path, dir.path(file)).unwrap();
        let mut db = Database::open_with(dir.path(file), new_node, src.delta_cap, "NORMAL").unwrap();
        db.conn.execute(
            "UPDATE _rn_local_state SET node_id=?1,next_seq=1,last_phys=0,last_logical=0 WHERE id=1",
            params![new_node]).unwrap();
        db.reload_local_state().unwrap();
        let fr = db.frontier().unwrap();
        db.set_member_ack(new_node, &fr, false).unwrap();
        db.set_member_ack(&src.node_id, &fr, false).unwrap();
        db
    }

    fn tid(db: &Database, table: &str) -> String {
        db.resolve_table(table).unwrap().table_id
    }
    fn cid(db: &Database, table: &str, col: &str) -> String {
        db.resolve_column(&tid(db, table), col).unwrap().column_id
    }

    fn seed_cluster(dir: &TestDir, count: usize, cap: Option<usize>, dedup_exact: bool) -> Vec<Database> {
        let mut n0 = make_db(dir, "n0.db", "n0", cap);
        let (b, _, _) = n0.add_table("projects", &[
            ColumnSpec { name: "nat_id".into(), kind: "int".into(), target_table: None, target_column: None },
            ColumnSpec { name: "name".into(), kind: "text".into(), target_table: None, target_column: None },
        ], "none").unwrap();
        n0.apply_bundle(b).unwrap();
        let (b, _, _) = n0.add_table("tasks", &[
            ColumnSpec { name: "nat_id".into(), kind: "int".into(), target_table: None, target_column: None },
            ColumnSpec { name: "title".into(), kind: "text".into(), target_table: None, target_column: None },
            ColumnSpec { name: "status".into(), kind: "text".into(), target_table: None, target_column: None },
            ColumnSpec { name: "priority".into(), kind: "int".into(), target_table: None, target_column: None },
            ColumnSpec { name: "amount".into(), kind: "int".into(), target_table: None, target_column: None },
            ColumnSpec { name: "project_ref".into(), kind: "ref".into(),
                         target_table: Some("projects".into()), target_column: Some("nat_id".into()) },
        ], if dedup_exact { "exact" } else { "none" }).unwrap();
        n0.apply_bundle(b).unwrap();
        let (b, _, _) = n0.add_table("ledger", &[
            ColumnSpec { name: "task_nat".into(), kind: "int".into(), target_table: None, target_column: None },
            ColumnSpec { name: "delta".into(), kind: "int".into(), target_table: None, target_column: None },
            ColumnSpec { name: "note".into(), kind: "text".into(), target_table: None, target_column: None },
        ], "none").unwrap();
        n0.apply_bundle(b).unwrap();

        let pt = tid(&n0, "projects");
        let p_nat = cid(&n0, "projects", "nat_id");
        let p_name = cid(&n0, "projects", "name");
        let acts: Vec<Action> = (0..3).map(|i| Action::Create {
            table_id: pt.clone(), row_id: format!("p{i}"),
            values: vec![(p_nat.clone(), Value::Int(i + 1)), (p_name.clone(), Value::Text(format!("P{i}")))],
        }).collect();
        let b = n0.make_bundle(&acts).unwrap();
        n0.apply_bundle(b).unwrap();

        let tt = tid(&n0, "tasks");
        let cols = ["nat_id", "title", "status", "priority", "amount", "project_ref"]
            .map(|c| cid(&n0, "tasks", c));
        let acts: Vec<Action> = (0..6).map(|i| Action::Create {
            table_id: tt.clone(), row_id: format!("t{i}"),
            values: vec![
                (cols[0].clone(), Value::Int(100 + i)),
                (cols[1].clone(), Value::Text(format!("T{i}"))),
                (cols[2].clone(), Value::Text("open".into())),
                (cols[3].clone(), Value::Int(i)),
                (cols[4].clone(), Value::Int(10 * i)),
                (cols[5].clone(), Value::RefKey(Box::new(Value::Int(i % 3 + 1)))),
            ],
        }).collect();
        let b = n0.make_bundle(&acts).unwrap();
        n0.apply_bundle(b).unwrap();

        let mut nodes = vec![n0];
        for k in 1..count {
            let src_path_node = nodes[0].node_id.clone();
            let _ = src_path_node;
            nodes.push(clone_db(&nodes[0], dir, &format!("n{k}.db"), &format!("n{k}")));
        }
        nodes
    }

    fn vis(db: &Database, table: &str, rid: &str) -> Option<BTreeMap<String, Value>> {
        db.visible_rows_named(table).unwrap().get(rid).cloned()
    }

    fn assert_converged(nodes: &[Database]) {
        let hashes: std::collections::HashSet<String> = nodes.iter().map(|n| n.dump_hash(true).unwrap()).collect();
        assert!(hashes.len() <= 1, "visible dumps diverged: {hashes:?}");
        let full: std::collections::HashSet<String> = nodes.iter().map(|n| n.dump_hash(false).unwrap()).collect();
        assert!(full.len() <= 1, "full dumps diverged: {full:?}");
    }

    fn sync_dir(src: &mut Database, dst: &mut Database, rng: &mut SimpleRng, shuffle: bool, duplicate: bool) {
        let peer_vec = dst.frontier().unwrap();
        match src.export_delta(&peer_vec).unwrap() {
            DeltaExport::Ops(ops) => {
                let mut by_bundle: BTreeMap<String, Vec<Op>> = BTreeMap::new();
                for op in ops {
                    by_bundle.entry(op.bundle.clone()).or_default().push(op);
                }
                let mut bundles: Vec<Vec<Op>> = by_bundle.into_values().collect();
                if shuffle {
                    rng.shuffle(&mut bundles);
                    for b in &mut bundles {
                        rng.shuffle(b);
                    }
                }
                for (i, bops) in bundles.iter().enumerate() {
                    dst.apply_remote_ops(bops).unwrap();
                    if duplicate && i == 0 {
                        dst.apply_remote_ops(bops).unwrap();
                    }
                }
            }
            DeltaExport::ChangedRows { from, .. } => {
                dst.pull_changed_rows_from(src, &from).unwrap();
            }
            DeltaExport::SnapshotRequired => {
                dst.pull_snapshot_from(src, 512, None, None).unwrap();
            }
        }
        let f = dst.frontier().unwrap();
        dst.set_member_ack(&src.node_id.clone(), &f, false).unwrap();
        let f2 = src.frontier().unwrap();
        src.set_member_ack(&dst.node_id.clone(), &f2, false).unwrap();
    }

    fn sync_pair_idx(nodes: &mut Vec<Database>, i: usize, j: usize, rng: &mut SimpleRng,
                     shuffle: bool, duplicate: bool) {
        assert!(i < j);
        let (left, right) = nodes.split_at_mut(j);
        sync_dir(&mut left[i], &mut right[0], rng, shuffle, duplicate);
        // second direction needs the other split
        let (left2, right2) = nodes.split_at_mut(j);
        sync_dir(&mut right2[0], &mut left2[i], rng, shuffle, duplicate);
    }

    fn pair_converged(a: &Database, b: &Database) -> bool {
        a.dump_hash(true).unwrap() == b.dump_hash(true).unwrap()
            && a.frontier().unwrap() == b.frontier().unwrap()
    }

    fn gossip_pair(nodes: &mut Vec<Database>, i: usize, j: usize, rng: &mut SimpleRng) {
        for _ in 0..30 {
            sync_pair_idx(nodes, i, j, rng, true, true);
            if pair_converged(&nodes[i], &nodes[j]) {
                return;
            }
        }
    }

    fn gossip(nodes: &mut Vec<Database>, edges: &[(usize, usize)], rng: &mut SimpleRng) {
        for _round in 0..30 {
            let mut order: Vec<(usize, usize)> = edges.to_vec();
            rng.shuffle(&mut order);
            for (i, j) in order {
                sync_pair_idx(nodes, i, j, rng, true, true);
            }
            let h0 = nodes[0].dump_hash(true).unwrap();
            let f0 = nodes[0].frontier().unwrap();
            if nodes.iter().all(|n| n.dump_hash(true).unwrap() == h0 && n.frontier().unwrap() == f0) {
                return;
            }
        }
    }

    fn mesh_edges(n: usize) -> Vec<(usize, usize)> {
        let mut e = Vec::new();
        for i in 0..n {
            for j in i + 1..n {
                e.push((i, j));
            }
        }
        e
    }

    fn dump_ref_uuid(db: &Database, table: &str, row: &str, col: &str) -> Option<String> {
        let dump = db.canonical_dump(true).unwrap();
        let t = tid(db, table);
        let c = cid(db, table, col);
        dump[&t][row]["values"][&c]["uuid"].as_str().map(|s| s.to_string())
    }

    // ---- version blob -------------------------------------------------------

    #[test]
    fn version_blob_roundtrip_and_compactness() {
        let tok0 = pack_token(1000, 0, "node0");
        let mut same: BTreeMap<i64, Token> = BTreeMap::new();
        for i in 0..20 {
            same.insert(i, tok0);
        }
        let blob = ver_encode(&same, 20);
        assert!(blob.len() <= 40, "shared-base blob too big: {}", blob.len());
        let (dec, del) = ver_decode(&blob, 20);
        assert_eq!(dec, same);
        assert_eq!(del, ZERO_TOKEN);
        let mut mixed = same.clone();
        mixed.insert(3, pack_token(2000, 5, "node1"));
        mixed.insert(-1, pack_token(3000, 0, "node2"));
        let (dec2, del2) = ver_decode(&ver_encode(&mixed, 20), 20);
        assert_eq!(dec2[&3], mixed[&3]);
        assert_eq!(del2, mixed[&-1]);
        assert_eq!(dec2[&0], tok0);
    }

    #[test]
    fn token_ordering_is_canonical() {
        assert!(pack_token(100, 0, "a") < pack_token(101, 0, "a"));
        assert!(pack_token(100, 1, "a") > pack_token(100, 0, "z"));
        let x = pack_token(100, 0, "node-x");
        let y = pack_token(100, 0, "node-y");
        assert_ne!(x, y);
    }

    // ---- core merge ------------------------------------------------------------

    #[test]
    fn concurrent_different_columns_both_survive() {
        let dir = TestDir::new("diffcol");
        let mut nodes = seed_cluster(&dir, 2, None, false);
        let tt = tid(&nodes[0], "tasks");
        let c_status = cid(&nodes[0], "tasks", "status");
        let c_prio = cid(&nodes[0], "tasks", "priority");
        let b = nodes[0].make_bundle(&[Action::Set { table_id: tt.clone(), row_id: "t0".into(), column_id: c_status, value: Value::Text("done".into()) }]).unwrap();
        nodes[0].apply_bundle(b).unwrap();
        let b = nodes[1].make_bundle(&[Action::Set { table_id: tt.clone(), row_id: "t0".into(), column_id: c_prio, value: Value::Int(99) }]).unwrap();
        nodes[1].apply_bundle(b).unwrap();
        let mut rng = SimpleRng::new(1);
        gossip_pair(&mut nodes, 0, 1, &mut rng);
        for n in &nodes {
            let r = vis(n, "tasks", "t0").unwrap();
            assert_eq!(r.get("status"), Some(&Value::Text("done".into())));
            assert_eq!(r.get("priority"), Some(&Value::Int(99)));
        }
    }

    #[test]
    fn same_column_concurrent_deterministic_winner() {
        let dir = TestDir::new("samecol");
        let mut nodes = seed_cluster(&dir, 2, None, false);
        let tt = tid(&nodes[0], "tasks");
        let cs = cid(&nodes[0], "tasks", "status");
        let ba = nodes[0].make_bundle(&[Action::Set { table_id: tt.clone(), row_id: "t0".into(), column_id: cs.clone(), value: Value::Text("from-a".into()) }]).unwrap();
        let bb = nodes[1].make_bundle(&[Action::Set { table_id: tt.clone(), row_id: "t0".into(), column_id: cs.clone(), value: Value::Text("from-b".into()) }]).unwrap();
        let expected = if ba.ops[0].token() > bb.ops[0].token() { "from-a" } else { "from-b" };
        nodes[0].apply_bundle(ba).unwrap();
        nodes[1].apply_bundle(bb).unwrap();
        let mut rng = SimpleRng::new(2);
        gossip_pair(&mut nodes, 0, 1, &mut rng);
        for n in &nodes {
            assert_eq!(vis(n, "tasks", "t0").unwrap().get("status"), Some(&Value::Text(expected.into())));
        }
    }

    #[test]
    fn out_of_order_older_does_not_overwrite_newer() {
        let dir = TestDir::new("ooo");
        let mut nodes = seed_cluster(&dir, 2, None, false);
        let tt = tid(&nodes[0], "tasks");
        let cs = cid(&nodes[0], "tasks", "status");
        let base = now_ms() + 100_000;
        let newer = nodes[0].make_bundle_phys(&[Action::Set { table_id: tt.clone(), row_id: "t0".into(), column_id: cs.clone(), value: Value::Text("new".into()) }], Some(base + 10)).unwrap();
        let older = nodes[1].make_bundle_phys(&[Action::Set { table_id: tt.clone(), row_id: "t0".into(), column_id: cs.clone(), value: Value::Text("old".into()) }], Some(base)).unwrap();
        nodes[0].apply_bundle(newer).unwrap();
        nodes[0].apply_remote_ops(&older.ops).unwrap();
        assert_eq!(vis(&nodes[0], "tasks", "t0").unwrap().get("status"), Some(&Value::Text("new".into())));
    }

    fn insert_task(db: &mut Database, rid: &str, nat: i64, title: &str, amount: i64, proj: Option<i64>) -> String {
        let tt = tid(db, "tasks");
        let vals = vec![
            (cid(db, "tasks", "nat_id"), Value::Int(nat)),
            (cid(db, "tasks", "title"), Value::Text(title.into())),
            (cid(db, "tasks", "status"), Value::Text("open".into())),
            (cid(db, "tasks", "priority"), Value::Int(1)),
            (cid(db, "tasks", "amount"), Value::Int(amount)),
            (cid(db, "tasks", "project_ref"), match proj {
                Some(k) => Value::RefKey(Box::new(Value::Int(k))),
                None => Value::Null,
            }),
        ];
        let b = db.make_bundle(&[Action::Create { table_id: tt, row_id: rid.into(), values: vals }]).unwrap();
        db.apply_bundle(b).unwrap();
        rid.to_string()
    }

    #[test]
    fn identical_rows_merge_visibly_not_destructively() {
        let dir = TestDir::new("identical");
        let mut nodes = seed_cluster(&dir, 2, None, true);
        insert_task(&mut nodes[0], "dup-a", 500, "dup", 1, Some(1));
        insert_task(&mut nodes[1], "dup-b", 500, "dup", 1, Some(1));
        let mut rng = SimpleRng::new(3);
        gossip_pair(&mut nodes, 0, 1, &mut rng);
        for n in &nodes {
            let dump = n.canonical_dump(true).unwrap();
            let tt = tid(n, "tasks");
            assert!(dump[&tt].get("dup-a").is_some(), "survivor visible");
            assert!(dump[&tt].get("dup-b").is_none(), "duplicate hidden");
            let full = n.canonical_dump(false).unwrap();
            assert!(full[&tt].get("dup-b").is_some(), "duplicate retained in full state");
        }
    }

    #[test]
    fn duplicate_natural_pk_different_content_both_visible() {
        let dir = TestDir::new("duppk");
        let mut nodes = seed_cluster(&dir, 2, None, false);
        insert_task(&mut nodes[0], "x1", 700, "one", 1, None);
        insert_task(&mut nodes[1], "x2", 700, "two", 1, None);
        let mut rng = SimpleRng::new(4);
        gossip_pair(&mut nodes, 0, 1, &mut rng);
        for n in &nodes {
            assert!(vis(n, "tasks", "x1").is_some());
            assert!(vis(n, "tasks", "x2").is_some());
        }
    }

    #[test]
    fn delete_vs_concurrent_edit_and_restore() {
        let dir = TestDir::new("delvsedit");
        let mut nodes = seed_cluster(&dir, 2, None, false);
        nodes[0].set_deleted("tasks", "t1", true).unwrap();
        nodes[1].update_cells("tasks", "t1", &[("status".into(), Value::Text("edited-offline".into()))]).unwrap();
        let mut rng = SimpleRng::new(5);
        gossip_pair(&mut nodes, 0, 1, &mut rng);
        for n in &nodes {
            assert!(vis(n, "tasks", "t1").is_none());
        }
        nodes[0].set_deleted("tasks", "t1", false).unwrap();
        gossip_pair(&mut nodes, 0, 1, &mut rng);
        for n in &nodes {
            let r = vis(n, "tasks", "t1").unwrap();
            assert_eq!(r.get("status"), Some(&Value::Text("edited-offline".into())));
        }
    }

    #[test]
    fn stale_delete_after_restore_and_normal_edit_stays_restored() {
        // Regression (lab bug #7): re-encoding a row's version blob for a
        // normal cell must preserve the __deleted token.
        let dir = TestDir::new("staledelete");
        let mut nodes = seed_cluster(&dir, 2, None, false);
        let base = now_ms() + 100_000;
        let tt = tid(&nodes[0], "tasks");
        let del = nodes[1].make_bundle_phys(&[Action::Set { table_id: tt.clone(), row_id: "t0".into(), column_id: DELETED_COL.into(), value: Value::Bool(true) }], Some(base)).unwrap();
        let c_title = cid(&nodes[1], "tasks", "title");
        let normal = nodes[1].make_bundle_phys(&[Action::Set { table_id: tt.clone(), row_id: "t0".into(), column_id: c_title, value: Value::Text("edited".into()) }], Some(base + 1)).unwrap();
        let restore = nodes[1].make_bundle_phys(&[Action::Set { table_id: tt.clone(), row_id: "t0".into(), column_id: DELETED_COL.into(), value: Value::Bool(false) }], Some(base + 2)).unwrap();
        nodes[1].apply_bundle(del.clone()).unwrap();
        nodes[1].apply_bundle(normal.clone()).unwrap();
        nodes[1].apply_bundle(restore.clone()).unwrap();
        // poison delivery order to node 0
        nodes[0].apply_remote_ops(&restore.ops).unwrap();
        nodes[0].apply_remote_ops(&normal.ops).unwrap();
        nodes[0].apply_remote_ops(&del.ops).unwrap();
        let r = vis(&nodes[0], "tasks", "t0").expect("row restored");
        assert_eq!(r.get("title"), Some(&Value::Text("edited".into())));
    }

    #[test]
    fn torn_bundle_invisible_until_complete() {
        let dir = TestDir::new("torn");
        let mut nodes = seed_cluster(&dir, 2, None, false);
        let tt = tid(&nodes[0], "tasks");
        let mk = |db: &Database, rid: &str, nat: i64, title: &str| Action::Create {
            table_id: tt.clone(), row_id: rid.into(),
            values: vec![
                (cid(db, "tasks", "nat_id"), Value::Int(nat)),
                (cid(db, "tasks", "title"), Value::Text(title.into())),
            ],
        };
        let a1 = mk(&nodes[0], "atomic1", 900, "A");
        let a2 = mk(&nodes[0], "atomic2", 901, "B");
        let bundle = nodes[0].make_bundle(&[a1, a2]).unwrap();
        nodes[1].apply_remote_ops(&bundle.ops[..2]).unwrap();
        assert!(vis(&nodes[1], "tasks", "atomic1").is_none());
        assert!(vis(&nodes[1], "tasks", "atomic2").is_none());
        nodes[1].apply_remote_ops(&bundle.ops[2..]).unwrap();
        assert!(vis(&nodes[1], "tasks", "atomic1").is_some());
        assert!(vis(&nodes[1], "tasks", "atomic2").is_some());
    }

    #[test]
    fn idempotent_redelivery() {
        let dir = TestDir::new("idem");
        let mut nodes = seed_cluster(&dir, 2, None, false);
        nodes[0].update_cells("tasks", "t0", &[("status".into(), Value::Text("x".into()))]).unwrap();
        let ops = nodes[0].export_delta(&nodes[1].frontier().unwrap()).unwrap();
        let ops = match ops { DeltaExport::Ops(o) => o, _ => panic!("expected ops") };
        for _ in 0..3 {
            nodes[1].apply_remote_ops(&ops).unwrap();
        }
        let h1 = nodes[1].dump_hash(true).unwrap();
        nodes[1].apply_remote_ops(&ops).unwrap();
        assert_eq!(nodes[1].dump_hash(true).unwrap(), h1);
    }

    // ---- ACID ------------------------------------------------------------------

    #[test]
    fn failed_bundle_rolls_back_atomically() {
        let dir = TestDir::new("rollback");
        let mut nodes = seed_cluster(&dir, 2, None, false);
        let tt = tid(&nodes[0], "tasks");
        let cs = cid(&nodes[0], "tasks", "status");
        let bundle = nodes[0].make_bundle(&[
            Action::Set { table_id: tt.clone(), row_id: "t0".into(), column_id: cs.clone(), value: Value::Text("boom".into()) },
            Action::Set { table_id: tt.clone(), row_id: "t1".into(), column_id: cs.clone(), value: Value::Text("boom".into()) },
            Action::Set { table_id: tt.clone(), row_id: "t2".into(), column_id: cs.clone(), value: Value::Text("boom".into()) },
        ]).unwrap();
        let before_hash = nodes[0].dump_hash(true).unwrap();
        let before_delta = nodes[0].delta_count().unwrap();
        nodes[0].fail_after = Some(1);
        assert!(nodes[0].apply_bundle(bundle.clone()).is_err());
        nodes[0].fail_after = None;
        assert_eq!(nodes[0].dump_hash(true).unwrap(), before_hash);
        assert_eq!(nodes[0].delta_count().unwrap(), before_delta);
        nodes[0].apply_bundle(bundle).unwrap();
        assert_eq!(vis(&nodes[0], "tasks", "t0").unwrap().get("status"), Some(&Value::Text("boom".into())));
    }

    #[test]
    fn wal_reader_sees_snapshot_during_write_txn() {
        let dir = TestDir::new("wal");
        let mut nodes = seed_cluster(&dir, 2, None, false);
        let tt = tid(&nodes[0], "tasks");
        let dt = phys_table_name(&tt);
        let raw = Connection::open(&nodes[0].path).unwrap();
        let count = |c: &Connection| -> i64 {
            c.query_row(&format!("SELECT COUNT(*) FROM {}", qident(&dt)), [], |r| r.get(0)).unwrap()
        };
        let before = count(&raw);
        nodes[0].conn.execute("BEGIN IMMEDIATE", []).unwrap();
        nodes[0].conn.execute(
            &format!("INSERT INTO {}(row_id,_deleted,_rn_ver) VALUES('wal-probe',0,x'')", qident(&dt)), []).unwrap();
        let during = count(&raw);
        nodes[0].conn.execute("ROLLBACK", []).unwrap();
        let after = count(&raw);
        assert_eq!(before, during);
        assert_eq!(before, after);
    }

    // ---- FK ------------------------------------------------------------------------

    #[test]
    fn fk_dangling_then_parent_arrives_links() {
        let dir = TestDir::new("fkdangle");
        let mut nodes = seed_cluster(&dir, 2, None, false);
        insert_task(&mut nodes[0], "orphan", 300, "o", 1, Some(4242));
        nodes[1].insert_row("projects", &[("nat_id".into(), Value::Int(4242)), ("name".into(), Value::Text("Future".into()))]).unwrap();
        // give the future project the deterministic row id other node expects
        // (insert_row mints random ids; instead rename: check via dump helper)
        let mut rng = SimpleRng::new(6);
        gossip_pair(&mut nodes, 0, 1, &mut rng);
        for n in &nodes {
            let u = dump_ref_uuid(n, "tasks", "orphan", "project_ref");
            assert!(u.is_some(), "dangling ref linked after parent arrived");
        }
    }

    #[test]
    fn fk_duplicate_parent_picks_lowest_pseudo_key() {
        let dir = TestDir::new("fkdup");
        let mut nodes = seed_cluster(&dir, 2, None, false);
        let pt = tid(&nodes[0], "projects");
        let mk = |db: &mut Database, rid: &str, name: &str| {
            let b = db.make_bundle(&[Action::Create { table_id: pt.clone(), row_id: rid.into(),
                values: vec![(cid(db, "projects", "nat_id"), Value::Int(77)),
                             (cid(db, "projects", "name"), Value::Text(name.into()))] }]).unwrap();
            db.apply_bundle(b).unwrap();
        };
        mk(&mut nodes[0], "pz", "Z");
        mk(&mut nodes[1], "pa", "A");
        insert_task(&mut nodes[0], "child", 301, "c", 1, Some(77));
        let mut rng = SimpleRng::new(7);
        gossip_pair(&mut nodes, 0, 1, &mut rng);
        for n in &nodes {
            assert_eq!(dump_ref_uuid(n, "tasks", "child", "project_ref").as_deref(), Some("pa"));
        }
    }

    #[test]
    fn fk_link_stable_after_parent_natural_key_edit() {
        let dir = TestDir::new("fkedit");
        let mut nodes = seed_cluster(&dir, 2, None, false);
        nodes[0].update_cells("projects", "p0", &[("nat_id".into(), Value::Int(111))]).unwrap();
        let mut rng = SimpleRng::new(8);
        gossip_pair(&mut nodes, 0, 1, &mut rng);
        for n in &nodes {
            assert_eq!(dump_ref_uuid(n, "tasks", "t0", "project_ref").as_deref(), Some("p0"));
        }
    }

    // ---- schema ----------------------------------------------------------------------

    #[test]
    fn add_column_on_two_nodes_offline_both_survive() {
        let dir = TestDir::new("addcol");
        let mut nodes = seed_cluster(&dir, 2, None, false);
        let (b, _) = nodes[0].add_column("tasks", &ColumnSpec { name: "due".into(), kind: "text".into(), target_table: None, target_column: None }).unwrap();
        nodes[0].apply_bundle(b).unwrap();
        let (b, _) = nodes[1].add_column("tasks", &ColumnSpec { name: "reviewer".into(), kind: "text".into(), target_table: None, target_column: None }).unwrap();
        nodes[1].apply_bundle(b).unwrap();
        let mut rng = SimpleRng::new(9);
        gossip_pair(&mut nodes, 0, 1, &mut rng);
        for n in &nodes {
            let cols: Vec<String> = n.columns(&tid(n, "tasks")).unwrap().iter().filter(|c| !c.dropped).map(|c| c.name.clone()).collect();
            assert!(cols.contains(&"due".to_string()));
            assert!(cols.contains(&"reviewer".to_string()));
        }
        nodes[0].update_cells("tasks", "t0", &[("due".into(), Value::Text("2025-06-01".into()))]).unwrap();
        nodes[1].update_cells("tasks", "t0", &[("reviewer".into(), Value::Text("sam".into()))]).unwrap();
        gossip_pair(&mut nodes, 0, 1, &mut rng);
        for n in &nodes {
            let r = vis(n, "tasks", "t0").unwrap();
            assert_eq!(r.get("due"), Some(&Value::Text("2025-06-01".into())));
            assert_eq!(r.get("reviewer"), Some(&Value::Text("sam".into())));
        }
    }

    #[test]
    fn add_same_name_column_concurrently_both_kept() {
        let dir = TestDir::new("samename");
        let mut nodes = seed_cluster(&dir, 2, None, false);
        let spec = || ColumnSpec { name: "tagx".into(), kind: "text".into(), target_table: None, target_column: None };
        let (b, _) = nodes[0].add_column("tasks", &spec()).unwrap();
        nodes[0].apply_bundle(b).unwrap();
        let (b, _) = nodes[1].add_column("tasks", &spec()).unwrap();
        nodes[1].apply_bundle(b).unwrap();
        let mut rng = SimpleRng::new(10);
        gossip_pair(&mut nodes, 0, 1, &mut rng);
        for n in &nodes {
            let count = n.columns(&tid(n, "tasks")).unwrap().iter().filter(|c| !c.dropped && c.name == "tagx").count();
            assert_eq!(count, 2);
        }
    }

    #[test]
    fn rename_column_concurrent_deterministic_by_ordinal() {
        let dir = TestDir::new("rename");
        let mut nodes = seed_cluster(&dir, 2, None, false);
        let ba = nodes[0].rename_column("tasks", "status", "state").unwrap();
        let bb = nodes[1].rename_column("tasks", "status", "phase").unwrap();
        let expected = if ba.ops[0].token() > bb.ops[0].token() { "state" } else { "phase" };
        // rename bundles already carry new_name from the builder call above
        nodes[0].apply_bundle(ba).unwrap();
        nodes[1].apply_bundle(bb).unwrap();
        let mut rng = SimpleRng::new(11);
        gossip_pair(&mut nodes, 0, 1, &mut rng);
        for n in &nodes {
            let cols: Vec<String> = n.columns(&tid(n, "tasks")).unwrap().iter().filter(|c| !c.dropped).map(|c| c.name.clone()).collect();
            assert!(cols.contains(&expected.to_string()), "expected {expected} in {cols:?}");
        }
    }

    #[test]
    fn drop_column_hides_data_other_columns_intact() {
        let dir = TestDir::new("dropcol");
        let mut nodes = seed_cluster(&dir, 2, None, false);
        let b = nodes[0].drop_column("tasks", "amount").unwrap();
        nodes[0].apply_bundle(b).unwrap();
        let mut rng = SimpleRng::new(12);
        gossip_pair(&mut nodes, 0, 1, &mut rng);
        for n in &nodes {
            let cols: Vec<String> = n.columns(&tid(n, "tasks")).unwrap().iter().filter(|c| !c.dropped).map(|c| c.name.clone()).collect();
            assert!(!cols.contains(&"amount".to_string()));
            let r = vis(n, "tasks", "t0").unwrap();
            assert_eq!(r.get("title"), Some(&Value::Text("T0".into())));
            assert!(!r.contains_key("amount"));
        }
    }

    #[test]
    fn set_column_indexed_syncs_and_creates_indexes() {
        let dir = TestDir::new("colidx");
        let mut nodes = seed_cluster(&dir, 2, None, false);
        let b = nodes[0].set_column_indexed("tasks", "title", true).unwrap();
        nodes[0].apply_bundle(b).unwrap();
        let mut rng = SimpleRng::new(21);
        gossip_pair(&mut nodes, 0, 1, &mut rng);
        for n in &nodes {
            let col = n.columns(&tid(n, "tasks")).unwrap().into_iter()
                .find(|c| c.name == "title").unwrap();
            assert!(col.indexed);
            let idx_name = format!("idx_{}_{}", tid(n, "tasks"), col.ordinal);
            let cnt: i64 = n.conn.query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='index' AND name=?1",
                params![idx_name], |r| r.get(0)).unwrap();
            assert_eq!(cnt, 1);
        }
        // Toggling off drops the physical index again.
        let b = nodes[0].set_column_indexed("tasks", "title", false).unwrap();
        nodes[0].apply_bundle(b).unwrap();
        let col = nodes[0].columns(&tid(&nodes[0], "tasks")).unwrap().into_iter()
            .find(|c| c.name == "title").unwrap();
        assert!(!col.indexed);
        let idx_name = format!("idx_{}_{}", tid(&nodes[0], "tasks"), col.ordinal);
        let cnt: i64 = nodes[0].conn.query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='index' AND name=?1",
            params![idx_name], |r| r.get(0)).unwrap();
        assert_eq!(cnt, 0);
    }

    #[test]
    fn add_new_table_via_schema_op_syncs() {
        let dir = TestDir::new("newtable");
        let mut nodes = seed_cluster(&dir, 2, None, false);
        let (b, _, _) = nodes[0].add_table("extra", &[
            ColumnSpec { name: "label".into(), kind: "text".into(), target_table: None, target_column: None }], "none").unwrap();
        nodes[0].apply_bundle(b).unwrap();
        let mut rng = SimpleRng::new(13);
        gossip_pair(&mut nodes, 0, 1, &mut rng);
        assert!(nodes[1].resolve_table("extra").is_ok());
        nodes[0].insert_row("extra", &[("label".into(), Value::Text("hi".into()))]).unwrap();
        gossip_pair(&mut nodes, 0, 1, &mut rng);
        assert_eq!(nodes[1].visible_rows_named("extra").unwrap().len(), 1);
    }

    // ---- ledger / clock skew --------------------------------------------------------------

    #[test]
    fn ledger_rows_converge() {
        let dir = TestDir::new("ledger");
        let mut nodes = seed_cluster(&dir, 2, None, false);
        nodes[0].insert_row("ledger", &[
            ("task_nat".into(), Value::Int(100)), ("delta".into(), Value::Int(5)), ("note".into(), Value::Text("in".into()))]).unwrap();
        nodes[1].insert_row("ledger", &[
            ("task_nat".into(), Value::Int(100)), ("delta".into(), Value::Int(-2)), ("note".into(), Value::Text("out".into()))]).unwrap();
        let mut rng = SimpleRng::new(14);
        gossip_pair(&mut nodes, 0, 1, &mut rng);
        for n in &nodes {
            let total: i64 = n.visible_rows_named("ledger").unwrap().values()
                .filter_map(|r| r.get("delta")).map(|v| match v { Value::Int(i) => *i, _ => 0 }).sum();
            assert_eq!(total, 3);
        }
    }

    #[test]
    fn clock_skew_fast_clock_wins_same_cell() {
        let dir = TestDir::new("skew");
        let mut nodes = seed_cluster(&dir, 2, None, false);
        let tt = tid(&nodes[0], "tasks");
        let cs = cid(&nodes[0], "tasks", "status");
        let now = now_ms();
        let fast = nodes[0].make_bundle_phys(&[Action::Set { table_id: tt.clone(), row_id: "t0".into(), column_id: cs.clone(), value: Value::Text("fast".into()) }], Some(now + 10_000_000)).unwrap();
        let slow = nodes[1].make_bundle_phys(&[Action::Set { table_id: tt.clone(), row_id: "t0".into(), column_id: cs.clone(), value: Value::Text("slow".into()) }], Some(now)).unwrap();
        nodes[0].apply_bundle(fast).unwrap();
        nodes[1].apply_bundle(slow).unwrap();
        let mut rng = SimpleRng::new(15);
        gossip_pair(&mut nodes, 0, 1, &mut rng);
        for n in &nodes {
            assert_eq!(vis(n, "tasks", "t0").unwrap().get("status"), Some(&Value::Text("fast".into())));
        }
    }

    // ---- chaos ---------------------------------------------------------------------------

    fn random_actions(db: &Database, rng: &mut SimpleRng, counters: &mut HashMap<String, i64>, n: usize) -> Vec<Action> {
        let mut acts = Vec::new();
        for _ in 0..n {
            let table = ["projects", "tasks", "ledger"][rng.range(3)];
            let roll = rng.next_u64() % 100;
            let visible = db.visible_rows_named(table).unwrap();
            if roll < 30 || visible.is_empty() {
                let c = counters.entry(db.node_id.clone()).or_insert(0);
                *c += 1;
                let rid = format!("{}-r{}", db.node_id, *c);
                let tt = tid(db, table);
                let values: Vec<(String, Value)> = match table {
                    "projects" => vec![
                        (cid(db, table, "nat_id"), Value::Int(rng.range(9999) as i64 + 1)),
                        (cid(db, table, "name"), Value::Text(format!("P{rid}")))],
                    "tasks" => vec![
                        (cid(db, table, "nat_id"), Value::Int(rng.range(99999) as i64 + 100)),
                        (cid(db, table, "title"), Value::Text(format!("T{rid}"))),
                        (cid(db, table, "status"), Value::Text(["open", "done", "wip"][rng.range(3)].into())),
                        (cid(db, table, "priority"), Value::Int(rng.range(10) as i64)),
                        (cid(db, table, "amount"), Value::Int(rng.range(500) as i64)),
                        (cid(db, table, "project_ref"), Value::RefKey(Box::new(Value::Int([1, 2, 3, 424242][rng.range(4)]))))],
                    _ => vec![
                        (cid(db, table, "task_nat"), Value::Int(rng.range(99999) as i64 + 100)),
                        (cid(db, table, "delta"), Value::Int(rng.range(101) as i64 - 50)),
                        (cid(db, table, "note"), Value::Text(format!("L{rid}")))],
                };
                acts.push(Action::Create { table_id: tt, row_id: rid, values });
            } else if roll < 80 {
                let ids: Vec<String> = visible.keys().cloned().collect();
                let rid = ids[rng.range(ids.len())].clone();
                let tt = tid(db, table);
                let (col, val): (&str, Value) = match table {
                    "tasks" => match rng.range(4) {
                        0 => ("status", Value::Text(["open", "done", "wip", "blocked"][rng.range(4)].into())),
                        1 => ("priority", Value::Int(rng.range(10) as i64)),
                        2 => ("amount", Value::Int(rng.range(500) as i64)),
                        _ => ("title", Value::Text(format!("U{rid}-{}", rng.range(1000)))),
                    },
                    "projects" => ("name", Value::Text(format!("U{rid}-{}", rng.range(1000)))),
                    _ => ("note", Value::Text(format!("U{rid}"))),
                };
                acts.push(Action::Set { table_id: tt, row_id: rid, column_id: cid(db, table, col), value: val });
            } else if roll < 88 {
                let ids: Vec<String> = visible.keys().cloned().collect();
                let rid = ids[rng.range(ids.len())].clone();
                acts.push(Action::Set { table_id: tid(db, table), row_id: rid, column_id: DELETED_COL.into(), value: Value::Bool(true) });
            } else {
                let raw = db.raw_rows(&tid(db, table)).unwrap();
                let deleted: Vec<String> = raw.iter().filter(|(_, r)| r.deleted).map(|(id, _)| id.clone()).collect();
                if !deleted.is_empty() {
                    let rid = deleted[rng.range(deleted.len())].clone();
                    acts.push(Action::Set { table_id: tid(db, table), row_id: rid, column_id: DELETED_COL.into(), value: Value::Bool(false) });
                }
            }
        }
        acts
    }

    fn chaos(dir: &TestDir, heal: &str, seed: u64, node_count: usize, cap: Option<usize>) {
        let mut rng = SimpleRng::new(seed);
        let mut nodes = seed_cluster(dir, node_count, cap, false);
        let mut counters: HashMap<String, i64> = HashMap::new();
        for _round in 0..3 {
            for ni in 0..nodes.len() {
                for _ in 0..20 {
                    let nact = 1 + rng.range(3);
                    let acts = random_actions(&nodes[ni], &mut rng, &mut counters, nact);
                    if !acts.is_empty() {
                        let b = nodes[ni].make_bundle(&acts).unwrap();
                        nodes[ni].apply_bundle(b).unwrap();
                    }
                }
            }
            match heal {
                "all-at-once" => { let e = mesh_edges(nodes.len()); gossip(&mut nodes, &e, &mut rng) }
                "one-by-one" => {
                    for i in 0..nodes.len() {
                        for j in i + 1..nodes.len() {
                            gossip_pair(&mut nodes, i, j, &mut rng);
                        }
                    }
                    let e = mesh_edges(nodes.len());
                    gossip(&mut nodes, &e, &mut rng);
                }
                _ => { // chain cycle
                    let mut edges: Vec<(usize, usize)> = (0..nodes.len() - 1).map(|i| (i, i + 1)).collect();
                    edges.push((0, nodes.len() - 1));
                    gossip(&mut nodes, &edges, &mut rng);
                }
            }
            assert_converged(&nodes);
        }
    }

    #[test]
    fn chaos_all_at_once() {
        let dir = TestDir::new("chaos-all");
        chaos(&dir, "all-at-once", 7, 5, None);
    }

    #[test]
    fn chaos_one_by_one() {
        let dir = TestDir::new("chaos-one");
        chaos(&dir, "one-by-one", 7, 5, None);
    }

    #[test]
    fn chaos_chain() {
        let dir = TestDir::new("chaos-chain");
        chaos(&dir, "chain", 7, 5, None);
    }

    #[test]
    fn chaos_with_delta_pruning() {
        let dir = TestDir::new("chaos-prune");
        chaos(&dir, "one-by-one", 11, 4, Some(30));
    }

    #[test]
    fn complex_relations_after_chaos() {
        let dir = TestDir::new("chaos-rel");
        let mut rng = SimpleRng::new(3);
        let mut nodes = seed_cluster(&dir, 4, None, false);
        let mut counters: HashMap<String, i64> = HashMap::new();
        for ni in 0..nodes.len() {
            for _ in 0..30 {
                let nact = 1 + rng.range(3);
                let acts = random_actions(&nodes[ni], &mut rng, &mut counters, nact);
                if !acts.is_empty() {
                    let b = nodes[ni].make_bundle(&acts).unwrap();
                    nodes[ni].apply_bundle(b).unwrap();
                }
            }
        }
        { let e = mesh_edges(nodes.len()); gossip(&mut nodes, &e, &mut rng); }
        assert_converged(&nodes);
        let dump = nodes[0].canonical_dump(true).unwrap();
        let full = nodes[0].canonical_dump(false).unwrap();
        let tt = tid(&nodes[0], "tasks");
        let pt = tid(&nodes[0], "projects");
        let cref = cid(&nodes[0], "tasks", "project_ref");
        if let Some(tasks) = dump[&tt].as_object() {
            for (rid, entry) in tasks {
                let r = &entry["values"][&cref];
                if let Some(u) = r["uuid"].as_str() {
                    if r["broken"].as_bool().unwrap_or(false) {
                        assert!(full[&pt].get(u).is_some(), "task {rid} broken hint parent missing from full state");
                    } else {
                        assert!(dump[&pt].get(u).is_some(), "task {rid} resolved to missing project");
                    }
                }
            }
        }
    }

    // ---- snapshot / pruning / GC ----------------------------------------------------

    fn bulk_big(db: &mut Database, rows: usize) {
        let (b, _, _) = db.add_table("big", &[
            ColumnSpec { name: "nat_id".into(), kind: "int".into(), target_table: None, target_column: None },
            ColumnSpec { name: "name".into(), kind: "text".into(), target_table: None, target_column: None },
            ColumnSpec { name: "amount".into(), kind: "int".into(), target_table: None, target_column: None },
        ], "none").unwrap();
        db.apply_bundle(b).unwrap();
        let tt = tid(db, "big");
        let c_nat = cid(db, "big", "nat_id");
        let c_name = cid(db, "big", "name");
        let c_amt = cid(db, "big", "amount");
        let mut i = 0;
        while i < rows {
            let mut acts = Vec::new();
            for _ in 0..100 {
                if i >= rows { break; }
                acts.push(Action::Create { table_id: tt.clone(), row_id: format!("r{i:05}"),
                    values: vec![(c_nat.clone(), Value::Int(i as i64)),
                                 (c_name.clone(), Value::Text(format!("name{i}"))),
                                 (c_amt.clone(), Value::Int((i * 3) as i64))] });
                i += 1;
            }
            let b = db.make_bundle(&acts).unwrap();
            db.apply_bundle(b).unwrap();
        }
    }

    #[test]
    fn snapshot_pull_crash_resumes() {
        let dir = TestDir::new("snapcrash");
        let mut src = make_db(&dir, "src.db", "src", None);
        bulk_big(&mut src, 3000);
        let mut dst = make_db(&dir, "dst.db", "dst", None);
        let r = dst.pull_snapshot_from(&src, 512, None, Some(2));
        assert!(r.is_err());
        let st = dst.pull_snapshot_from(&src, 512, None, None).unwrap();
        assert!(st.rows > 0);
        assert_eq!(dst.visible_rows_named("big").unwrap().len(), 3000);
        assert_eq!(dst.dump_hash(true).unwrap(), src.dump_hash(true).unwrap());
    }

    #[test]
    fn delta_pruning_frontier_and_targeted_heal() {
        let dir = TestDir::new("prune");
        let mut nodes = seed_cluster(&dir, 2, Some(25), false);
        let tt = tid(&nodes[0], "tasks");
        let c_amt = cid(&nodes[0], "tasks", "amount");
        for i in 0..80 {
            let b = nodes[0].make_bundle(&[Action::Set { table_id: tt.clone(), row_id: "t0".into(), column_id: c_amt.clone(), value: Value::Int(i) }]).unwrap();
            nodes[0].apply_bundle(b).unwrap();
        }
        assert!(nodes[0].delta_count().unwrap() <= 50, "delta {} > cap slack", nodes[0].delta_count().unwrap());
        assert!(nodes[0].frontier().unwrap().get("n0").copied().unwrap_or(0) > 80);
        let mut rng = SimpleRng::new(21);
        gossip_pair(&mut nodes, 0, 1, &mut rng);
        assert_converged(&nodes);
    }

    #[test]
    fn far_behind_peer_heals_divergent_edit_preserved() {
        let dir = TestDir::new("farbehind");
        let mut nodes = seed_cluster(&dir, 2, Some(40), false);
        nodes[1].update_cells("tasks", "t0", &[("priority".into(), Value::Int(77))]).unwrap();
        insert_task(&mut nodes[1], "dst-only", 606, "mine", 1, None);
        let mut rng = SimpleRng::new(5);
        let mut counters: HashMap<String, i64> = HashMap::new();
        for _ in 0..120 {
            let acts = random_actions(&nodes[0], &mut rng, &mut counters, 1);
            if !acts.is_empty() {
                let b = nodes[0].make_bundle(&acts).unwrap();
                nodes[0].apply_bundle(b).unwrap();
            }
        }
        let exp = nodes[0].export_delta(&nodes[1].frontier().unwrap()).unwrap();
        assert!(matches!(exp, DeltaExport::ChangedRows { .. } | DeltaExport::SnapshotRequired),
                "expected fallback transfer, got ops");
        gossip_pair(&mut nodes, 0, 1, &mut rng);
        assert_converged(&nodes);
        for n in &nodes {
            assert_eq!(vis(n, "tasks", "t0").unwrap().get("priority"), Some(&Value::Int(77)));
            assert!(vis(n, "tasks", "dst-only").is_some());
        }
    }

    #[test]
    fn state_chunk_keyset_pagination() {
        let dir = TestDir::new("keyset");
        let mut src = make_db(&dir, "src.db", "src", None);
        bulk_big(&mut src, 2500);
        let big_id = tid(&src, "big");
        let mut seen: Vec<String> = Vec::new();
        let mut after = String::new();
        loop {
            let rows = src.export_state_chunk(&big_id, &after, 700).unwrap();
            if rows.is_empty() { break; }
            for r in &rows { seen.push(r.row_id.clone()); }
            after = rows.last().unwrap().row_id.clone();
        }
        assert_eq!(seen.len(), 2500);
        let mut sorted = seen.clone();
        sorted.sort();
        assert_eq!(seen, sorted);
        let uniq: std::collections::HashSet<String> = seen.iter().cloned().collect();
        assert_eq!(uniq.len(), 2500);
    }

    fn refresh_acks(nodes: &[Database]) {
        let frontiers: Vec<BTreeMap<String, i64>> = nodes.iter().map(|n| n.frontier().unwrap()).collect();
        let ids: Vec<String> = nodes.iter().map(|n| n.node_id.clone()).collect();
        for n in nodes {
            for (id, f) in ids.iter().zip(frontiers.iter()) {
                n.set_member_ack(id, f, false).unwrap();
            }
        }
    }

    #[test]
    fn tombstone_gc_blocked_until_all_members_ack() {
        let dir = TestDir::new("tombgc");
        let mut nodes = seed_cluster(&dir, 3, None, false);
        refresh_acks(&nodes);
        nodes[0].set_deleted("tasks", "t0", true).unwrap();
        let mut rng = SimpleRng::new(31);
        gossip_pair(&mut nodes, 0, 1, &mut rng); // node 2 has not acked
        refresh_acks(&nodes);
        // node2's ack is its own pre-delete frontier (stale re: the delete)
        let stale = nodes[2].frontier().unwrap();
        nodes[0].set_member_ack("n2", &stale, false).unwrap();
        nodes[1].set_member_ack("n2", &stale, false).unwrap();
        assert_eq!(nodes[0].gc_tombstones().unwrap(), 0);
        gossip(&mut nodes, &mesh_edges(3), &mut rng);
        refresh_acks(&nodes);
        assert_eq!(nodes[0].gc_tombstones().unwrap(), 1);
        let full = nodes[0].canonical_dump(false).unwrap();
        let tt = tid(&nodes[0], "tasks");
        assert!(full[&tt].get("t0").is_none());
    }

    #[test]
    fn tombstone_gc_unblocked_after_member_retired() {
        let dir = TestDir::new("tombretire");
        let mut nodes = seed_cluster(&dir, 3, None, false);
        nodes[0].set_deleted("tasks", "t0", true).unwrap();
        let mut rng = SimpleRng::new(32);
        gossip_pair(&mut nodes, 0, 1, &mut rng);
        let f = nodes[0].frontier().unwrap();
        nodes[0].set_member_ack("n2", &f, true).unwrap();
        nodes[0].set_member_ack("n1", &f, false).unwrap();
        assert_eq!(nodes[0].gc_tombstones().unwrap(), 1);
    }

    #[test]
    fn bulk_storage_per_row_bounded() {
        let dir = TestDir::new("storage");
        let mut db = make_db(&dir, "big.db", "n0", None);
        let (b, _, _) = db.add_table("big", &[
            ColumnSpec { name: "nat_id".into(), kind: "int".into(), target_table: None, target_column: None },
            ColumnSpec { name: "name".into(), kind: "text".into(), target_table: None, target_column: None },
            ColumnSpec { name: "cat".into(), kind: "text".into(), target_table: None, target_column: None },
            ColumnSpec { name: "amount".into(), kind: "int".into(), target_table: None, target_column: None },
            ColumnSpec { name: "note".into(), kind: "text".into(), target_table: None, target_column: None },
        ], "none").unwrap();
        db.apply_bundle(b).unwrap();
        let tt = tid(&db, "big");
        // Load as genesis state via state import (no delta history), the
        // same baseline a snapshot bootstrap produces.
        let genesis_tok = pack_token(1, 0, "genesis");
        let col_ids: Vec<String> = ["nat_id", "name", "cat", "amount", "note"].map(|c| cid(&db, "big", c)).to_vec();
        let token_map: BTreeMap<String, Token> = col_ids.iter().map(|c| (c.clone(), genesis_tok)).collect();
        let mut i = 0usize;
        while i < 4000 {
            let mut rows = Vec::new();
            for _ in 0..512 {
                if i >= 4000 { break; }
                let mut values = BTreeMap::new();
                values.insert(col_ids[0].clone(), Value::Int(i as i64));
                values.insert(col_ids[1].clone(), Value::Text(format!("name{i}")));
                values.insert(col_ids[2].clone(), Value::Text(format!("cat-{}", i % 50)));
                values.insert(col_ids[3].clone(), Value::Int((i * 7) as i64));
                values.insert(col_ids[4].clone(), Value::Text(format!("note {i} body text")));
                rows.push(RowState {
                    table_id: tt.clone(), row_id: format!("r{i:06}"), deleted: false,
                    del_origin: None, del_seq: None, values,
                    tokens: token_map.clone(), deleted_token: ZERO_TOKEN });
                i += 1;
            }
            db.import_state_rows(&rows).unwrap();
        }
        let per_row = db.file_bytes() as f64 / 4000.0;
        eprintln!("STORAGE bytes_per_row={per_row:.1}");
        assert!(per_row < 300.0, "storage/row too high: {per_row:.1} B");
    }

    #[test]
    fn many_tables_smoke() {
        let dir = TestDir::new("manytables");
        let mut src = make_db(&dir, "src.db", "n0", None);
        for t in 0..150 {
            let (b, _, _) = src.add_table(&format!("t{t:03}"), &[
                ColumnSpec { name: "nat_id".into(), kind: "int".into(), target_table: None, target_column: None },
                ColumnSpec { name: "v".into(), kind: "text".into(), target_table: None, target_column: None },
            ], "none").unwrap();
            src.apply_bundle(b).unwrap();
        }
        let mut first_id = String::new();
        for i in 0..200 {
            let rid = src.insert_row("t042", &[("nat_id".into(), Value::Int(i)), ("v".into(), Value::Text(format!("v{i}")))]).unwrap();
            if i == 1 { first_id = rid; }
        }
        let dst = clone_db(&src, &dir, "dst.db", "n1");
        src.update_cells("t042", &first_id, &[("v".into(), Value::Text("changed".into()))]).unwrap();
        let mut nodes = vec![src, dst];
        let mut rng = SimpleRng::new(41);
        gossip_pair(&mut nodes, 0, 1, &mut rng);
        assert_eq!(vis(&nodes[1], "t042", &first_id).unwrap().get("v"), Some(&Value::Text("changed".into())));
    }
    // ---- virtual SQL (P2) ------------------------------------------------------

    fn titles(res: &QueryResult) -> Vec<String> {
        res.rows.iter().filter_map(|r| r.first().and_then(|v| v.as_str()).map(|s| s.to_string())).collect()
    }

    #[test]
    fn sql_select_where_order_limit() {
        let dir = TestDir::new("sqlsel");
        let nodes = seed_cluster(&dir, 1, None, false);
        let res = nodes[0].query(
            "SELECT title FROM tasks WHERE priority >= 4 ORDER BY priority DESC", &[]).unwrap();
        assert_eq!(titles(&res), vec!["T5".to_string(), "T4".to_string()]);
        assert!(!res.truncated);
    }

    #[test]
    fn sql_join_fk_display() {
        let dir = TestDir::new("sqljoin");
        let nodes = seed_cluster(&dir, 1, None, false);
        let res = nodes[0].query(
            "SELECT t.title, p.name FROM tasks t JOIN projects p ON t.project_ref = p.nat_id WHERE t.nat_id = 100",
            &[]).unwrap();
        assert_eq!(res.rows.len(), 1);
        assert_eq!(res.rows[0][0], json!("T0"));
        assert_eq!(res.rows[0][1], json!("P0"));
    }

    #[test]
    fn sql_aggregate_and_cte_with_params() {
        let dir = TestDir::new("sqlagg");
        let nodes = seed_cluster(&dir, 1, None, false);
        let res = nodes[0].query(
            "WITH x AS (SELECT nat_id, amount FROM tasks WHERE amount >= ?) \
             SELECT COUNT(*) AS n, SUM(amount) AS s FROM x",
            &[json!(20)]).unwrap();
        assert_eq!(res.rows[0][0], json!(4));
        assert_eq!(res.rows[0][1], json!(140));
    }

    #[test]
    fn sql_rejects_writes_and_multi_statement() {
        let dir = TestDir::new("sqlrej");
        let nodes = seed_cluster(&dir, 1, None, false);
        assert!(nodes[0].query("DELETE FROM tasks", &[]).is_err());
        assert!(nodes[0].query("SELECT 1; SELECT 2", &[]).is_err());
        assert!(nodes[0].query("SELECT * FROM nope_missing", &[]).is_err());
        assert!(nodes[0].query("DROP TABLE tasks", &[]).is_err());
    }

    #[test]
    fn sql_limit_truncation_flag() {
        let dir = TestDir::new("sqltrunc");
        let nodes = seed_cluster(&dir, 1, None, false);
        let res = nodes[0].query_with_limit("SELECT title FROM tasks", &[], 3).unwrap();
        assert_eq!(res.rows.len(), 3);
        assert!(res.truncated);
    }

    #[test]
    fn exec_insert_values_multi_and_fk() {
        let dir = TestDir::new("execins");
        let mut nodes = seed_cluster(&dir, 1, None, false);
        let res = nodes[0].exec(
            "INSERT INTO tasks (nat_id, title, status, priority, amount, project_ref) \
             VALUES (901, 'one', 'open', 1, 10, 2), (902, 'two', 'open', 2, 20, ?)",
            &[json!(3)]).unwrap();
        assert_eq!(res.affected, 2);
        let r1 = vis(&nodes[0], "tasks", &res.row_ids[0]).unwrap();
        assert_eq!(r1.get("title"), Some(&Value::Text("one".into())));
        assert_eq!(dump_ref_uuid(&nodes[0], "tasks", &res.row_ids[0], "project_ref").as_deref(), Some("p1"));
        assert_eq!(dump_ref_uuid(&nodes[0], "tasks", &res.row_ids[1], "project_ref").as_deref(), Some("p2"));
    }

    #[test]
    fn exec_update_where_and_set_expr() {
        let dir = TestDir::new("execupd");
        let mut nodes = seed_cluster(&dir, 2, None, false);
        let res = nodes[0].exec(
            "UPDATE tasks SET status = 'done', amount = amount + ? WHERE priority >= 4",
            &[json!(5)]).unwrap();
        assert_eq!(res.affected, 2);
        assert_eq!(vis(&nodes[0], "tasks", "t4").unwrap().get("status"), Some(&Value::Text("done".into())));
        assert_eq!(vis(&nodes[0], "tasks", "t4").unwrap().get("amount"), Some(&Value::Int(45)));
        assert_eq!(vis(&nodes[0], "tasks", "t0").unwrap().get("status"), Some(&Value::Text("open".into())));
        // resolved ops sync: node1 must not re-run the predicate
        let mut rng = SimpleRng::new(51);
        gossip_pair(&mut nodes, 0, 1, &mut rng);
        assert_converged(&nodes);
    }

    #[test]
    fn exec_update_case_concat_and_fk_assign() {
        let dir = TestDir::new("execupd2");
        let mut nodes = seed_cluster(&dir, 1, None, false);
        let res = nodes[0].exec(
            "UPDATE tasks SET title = CASE WHEN priority >= 3 THEN title || '!' ELSE title END, project_ref = 2 WHERE nat_id = 100",
            &[]).unwrap();
        assert_eq!(res.affected, 1);
        let r = vis(&nodes[0], "tasks", "t0").unwrap();
        assert_eq!(r.get("title"), Some(&Value::Text("T0".into())));
        assert_eq!(dump_ref_uuid(&nodes[0], "tasks", "t0", "project_ref").as_deref(), Some("p1"));
        nodes[0].exec("UPDATE tasks SET title = CASE WHEN priority >= 0 THEN title || '!' ELSE title END WHERE nat_id = 100", &[]).unwrap();
        assert_eq!(vis(&nodes[0], "tasks", "t0").unwrap().get("title"), Some(&Value::Text("T0!".into())));
    }

    #[test]
    fn exec_delete_where_tombstones_and_restores() {
        let dir = TestDir::new("execdel");
        let mut nodes = seed_cluster(&dir, 1, None, false);
        let res = nodes[0].exec("DELETE FROM tasks WHERE nat_id = 103", &[]).unwrap();
        assert_eq!(res.affected, 1);
        assert!(vis(&nodes[0], "tasks", "t3").is_none());
        let full = nodes[0].canonical_dump(false).unwrap();
        let tt = tid(&nodes[0], "tasks");
        assert!(full[&tt].get("t3").is_some(), "tombstone retained in full state");
        nodes[0].set_deleted("tasks", "t3", false).unwrap();
        assert!(vis(&nodes[0], "tasks", "t3").is_some());
    }

    #[test]
    fn exec_banned_shapes_leave_state_unchanged() {
        let dir = TestDir::new("execban");
        let mut nodes = seed_cluster(&dir, 1, None, false);
        let before = nodes[0].dump_hash(true).unwrap();
        for sql in [
            "INSERT INTO tasks (nat_id) SELECT nat_id FROM tasks",
            "INSERT OR REPLACE INTO tasks (nat_id) VALUES (1)",
            "UPDATE tasks SET status = 'x' FROM tasks t2 WHERE tasks.nat_id = t2.nat_id",
            "DELETE FROM tasks WHERE nat_id = 100 RETURNING nat_id",
            "CREATE TABLE evil (x INT)",
            "UPDATE tasks SET status = random() WHERE nat_id = 100",
            "UPDATE tasks SET nope_col = 1 WHERE nat_id = 100",
        ] {
            assert!(nodes[0].exec(sql, &[]).is_err(), "expected rejection: {sql}");
        }
        assert_eq!(nodes[0].dump_hash(true).unwrap(), before);
    }

    #[test]
    fn list_rows_pagination() {
        let dir = TestDir::new("listrows");
        let nodes = seed_cluster(&dir, 1, None, false);
        let p1 = nodes[0].list_rows("tasks", 4, None).unwrap();
        assert_eq!(p1.rows.len(), 4);
        assert!(p1.next_cursor.is_some());
        let p2 = nodes[0].list_rows("tasks", 4, p1.next_cursor.as_deref()).unwrap();
        assert_eq!(p2.rows.len(), 2);
        assert!(p2.next_cursor.is_none());
        let ids: Vec<String> = p1.rows.iter().chain(p2.rows.iter())
            .map(|r| r["rowId"].as_str().unwrap().to_string()).collect();
        let mut sorted = ids.clone();
        sorted.sort();
        assert_eq!(ids, sorted);
        assert_eq!(ids.len(), 6);
    }

    #[test]
    fn vault_query_payload_tables() {
        let tables = vec![
            TempTableInput { name: "notes".into(), columns: vec!["path".into(), "title".into()],
                rows: vec![
                    BTreeMap::from([("path".to_string(), json!("a.md")), ("title".to_string(), json!("A"))]),
                    BTreeMap::from([("path".to_string(), json!("b.md")), ("title".to_string(), json!("B"))]),
                ]},
            TempTableInput { name: "properties".into(), columns: vec!["path".into(), "key".into(), "value".into()],
                rows: vec![
                    BTreeMap::from([("path".to_string(), json!("a.md")), ("key".to_string(), json!("status")), ("value".to_string(), json!("done"))]),
                ]},
        ];
        let res = vault_query_tables(&tables,
            "SELECT n.title FROM notes n JOIN properties p ON p.path = n.path WHERE p.value = ?", &[json!("done")]).unwrap();
        assert_eq!(res.rows.len(), 1);
        assert_eq!(res.rows[0][0], json!("A"));
    }

}

