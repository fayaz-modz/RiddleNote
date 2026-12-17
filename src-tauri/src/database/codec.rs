use serde_json::{json, Value as JsonValue};
use std::collections::BTreeMap;
use std::fmt;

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
pub(crate) fn err<T>(msg: impl Into<String>) -> DbResult<T> {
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

