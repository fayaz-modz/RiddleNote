use super::codec::{pack_token, Token, Value};
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;
use std::collections::BTreeMap;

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

#[derive(Debug, Clone)]
pub struct RawRow {
    pub deleted: bool,
    pub dup_of: Option<String>,
    pub values: BTreeMap<i64, Value>, // ordinal -> value
}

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
