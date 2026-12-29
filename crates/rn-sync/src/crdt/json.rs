use std::collections::HashSet;

use serde_json::{Map, Value};
use yrs::updates::decoder::Decode;
use yrs::{Any, Doc, Map as _, Out, ReadTxn, StateVector, Transact, Update};

use super::{deterministic_seed_client_id, CrdtAdapter};
use crate::{SyncError, SyncResult};

/// Canonical keyed-JSON CRDT adapter (for Excalidraw and custom JS plugin JSON files).
/// Fixes every edge case from the legacy `json_crdt.rs`:
/// 1. Deletes removed object keys and removed `{ id }` array items.
/// 2. Handles empty `[]` arrays cleanly without leaving stale items in the Y.Map.
/// 3. Stores array-kind metadata out-of-band in `Y.Map("meta")` keyed by JSON pointer
///    (zero `__rn_id_array__` sentinel collision with user JSON keys).
/// 4. Diffs external disk edits against `last_written_state` under a fresh client ID.
/// 5. Preserves unknown plugin fields verbatim and exports canonical byte-identical JSON.
pub struct KeyedJsonAdapter;

fn decode_doc(client_id: u64, state: &[u8]) -> SyncResult<Doc> {
    let doc = Doc::with_client_id(client_id);
    if !state.is_empty() {
        let u = Update::decode_v1(state).map_err(|e| SyncError::Crdt(e.to_string()))?;
        let mut txn = doc.transact_mut();
        txn.apply_update(u)
            .map_err(|e| SyncError::Crdt(e.to_string()))?;
    }
    Ok(doc)
}

fn encode_full(doc: &Doc) -> Vec<u8> {
    let txn = doc.transact();
    txn.encode_state_as_update_v1(&StateVector::default())
}

fn is_id_object_array(arr: &[Value]) -> bool {
    !arr.is_empty()
        && arr.iter().all(|v| {
            v.as_object()
                .and_then(|o| o.get("id"))
                .and_then(|id| id.as_str())
                .is_some()
        })
}

fn pointer_join(base: &str, key: &str) -> String {
    let escaped = key.replace('~', "~0").replace('/', "~1");
    format!("{base}/{escaped}")
}

fn is_marked_id_array(txn: &impl ReadTxn, meta: &yrs::MapRef, ptr: &str) -> bool {
    matches!(meta.get(txn, ptr), Some(Out::Any(Any::Bool(true))))
}

fn write_object_diff(
    txn: &mut yrs::TransactionMut<'_>,
    meta: &yrs::MapRef,
    map: &yrs::MapRef,
    ptr: &str,
    obj: &Map<String, Value>,
) {
    // 1. Delete keys that were removed in `obj`.
    let existing_keys: Vec<String> = map.iter(txn).map(|(k, _)| k.to_string()).collect();
    for k in existing_keys {
        if !obj.contains_key(&k) {
            map.remove(txn, &k);
        }
    }

    // 2. Insert or update present keys.
    for (k, v) in obj {
        let child_ptr = pointer_join(ptr, k);
        match v {
            Value::Object(child_obj) => {
                // Ensure not marked as id-array if type changed from array -> object.
                if is_marked_id_array(txn, meta, &child_ptr) {
                    meta.remove(txn, &child_ptr);
                }
                let child_map = match map.get(txn, k) {
                    Some(Out::YMap(existing)) => existing,
                    _ => map.insert(txn, k.as_str(), yrs::MapPrelim::default()),
                };
                write_object_diff(txn, meta, &child_map, &child_ptr, child_obj);
            }
            Value::Array(arr)
                if is_id_object_array(arr)
                    || (arr.is_empty() && is_marked_id_array(txn, meta, &child_ptr)) =>
            {
                meta.insert(txn, child_ptr.as_str(), Any::Bool(true));
                let arr_map = match map.get(txn, k) {
                    Some(Out::YMap(existing)) => existing,
                    _ => map.insert(txn, k.as_str(), yrs::MapPrelim::default()),
                };

                // Collect incoming IDs and remove deleted items.
                let mut incoming_ids: HashSet<&str> = HashSet::new();
                for item in arr {
                    if let Some(id) = item
                        .as_object()
                        .and_then(|o| o.get("id"))
                        .and_then(|v| v.as_str())
                    {
                        incoming_ids.insert(id);
                    }
                }
                let existing_ids: Vec<String> =
                    arr_map.iter(txn).map(|(id, _)| id.to_string()).collect();
                for old_id in existing_ids {
                    if !incoming_ids.contains(old_id.as_str()) {
                        arr_map.remove(txn, &old_id);
                    }
                }

                // Upsert each item keyed by its `id`.
                for item in arr {
                    if let Some(item_obj) = item.as_object() {
                        if let Some(id) = item_obj.get("id").and_then(|v| v.as_str()) {
                            let item_ptr = pointer_join(&child_ptr, id);
                            let item_map = match arr_map.get(txn, id) {
                                Some(Out::YMap(existing)) => existing,
                                _ => arr_map.insert(txn, id, yrs::MapPrelim::default()),
                            };
                            write_object_diff(txn, meta, &item_map, &item_ptr, item_obj);
                        }
                    }
                }
            }
            other => {
                if is_marked_id_array(txn, meta, &child_ptr) {
                    meta.remove(txn, &child_ptr);
                }
                let encoded = serde_json::to_string(other).unwrap_or_else(|_| "null".to_string());
                let cur = map.get(txn, k).and_then(|out| match out {
                    Out::Any(Any::String(s)) => Some(s.to_string()),
                    _ => None,
                });
                if cur.as_deref() != Some(encoded.as_str()) {
                    map.insert(txn, k.as_str(), encoded);
                }
            }
        }
    }
}

fn read_map_to_json(
    txn: &impl ReadTxn,
    meta: Option<&yrs::MapRef>,
    map: &yrs::MapRef,
    ptr: &str,
) -> Value {
    let is_id_arr = meta.is_some_and(|m| is_marked_id_array(txn, m, ptr));
    if is_id_arr {
        let mut items: Vec<(String, Value)> = Vec::new();
        for (id, out) in map.iter(txn) {
            let item_ptr = pointer_join(ptr, id);
            let val = match out {
                Out::YMap(sub) => read_map_to_json(txn, meta, &sub, &item_ptr),
                Out::Any(Any::String(s)) => {
                    serde_json::from_str::<Value>(&s).unwrap_or(Value::Null)
                }
                _ => Value::Null,
            };
            items.push((id.to_string(), val));
        }
        items.sort_by(|(ka, va), (kb, vb)| {
            let ia = va.get("index").and_then(|v| v.as_str()).unwrap_or("");
            let ib = vb.get("index").and_then(|v| v.as_str()).unwrap_or("");
            ia.cmp(ib).then_with(|| ka.cmp(kb))
        });
        return Value::Array(items.into_iter().map(|(_, v)| v).collect());
    }

    let mut obj = Map::new();
    for (k, out) in map.iter(txn) {
        let child_ptr = pointer_join(ptr, k);
        let val = match out {
            Out::YMap(sub) => read_map_to_json(txn, meta, &sub, &child_ptr),
            Out::Any(Any::String(s)) => serde_json::from_str::<Value>(&s).unwrap_or(Value::Null),
            Out::Any(Any::Bool(b)) => Value::Bool(b),
            _ => Value::Null,
        };
        obj.insert(k.to_string(), val);
    }
    Value::Object(obj)
}

impl CrdtAdapter for KeyedJsonAdapter {
    fn kind(&self) -> &'static str {
        "keyed_json"
    }

    fn seed_empty(&self, file_id: &str, bytes: &[u8]) -> SyncResult<Vec<u8>> {
        self.validate(bytes)?;
        let Value::Object(obj) =
            serde_json::from_slice::<Value>(bytes).map_err(|e| SyncError::Crdt(e.to_string()))?
        else {
            return Err(SyncError::Crdt("root JSON value must be an object".to_string()));
        };
        let doc = Doc::with_client_id(deterministic_seed_client_id(file_id));
        {
            let root = doc.get_or_insert_map("root");
            let meta = doc.get_or_insert_map("meta");
            let mut txn = doc.transact_mut();
            write_object_diff(&mut txn, &meta, &root, "", &obj);
        }
        Ok(encode_full(&doc))
    }

    fn apply_external_edit(
        &self,
        live_state: &[u8],
        last_written_state: &[u8],
        external_client_id: u64,
        new_disk_bytes: &[u8],
    ) -> SyncResult<Vec<u8>> {
        self.validate(new_disk_bytes)?;
        let Value::Object(obj) = serde_json::from_slice::<Value>(new_disk_bytes)
            .map_err(|e| SyncError::Crdt(e.to_string()))?
        else {
            return Err(SyncError::Crdt("root JSON value must be an object".to_string()));
        };

        let base_doc = decode_doc(external_client_id, last_written_state)?;
        {
            let root = base_doc.get_or_insert_map("root");
            let meta = base_doc.get_or_insert_map("meta");
            let mut txn = base_doc.transact_mut();
            write_object_diff(&mut txn, &meta, &root, "", &obj);
        }
        let delta = encode_full(&base_doc);
        self.merge_states(live_state, &delta)
    }

    fn merge_states(&self, state_a: &[u8], state_b: &[u8]) -> SyncResult<Vec<u8>> {
        let doc = decode_doc(1, state_a)?;
        if !state_b.is_empty() {
            let u = Update::decode_v1(state_b).map_err(|e| SyncError::Crdt(e.to_string()))?;
            let mut txn = doc.transact_mut();
            txn.apply_update(u)
                .map_err(|e| SyncError::Crdt(e.to_string()))?;
        }
        Ok(encode_full(&doc))
    }

    fn export_canonical_bytes(&self, state: &[u8]) -> SyncResult<Vec<u8>> {
        let doc = decode_doc(1, state)?;
        let txn = doc.transact();
        let root = txn
            .get_map("root")
            .ok_or_else(|| SyncError::Crdt("missing root map".to_string()))?;
        let meta = txn.get_map("meta");
        let val = read_map_to_json(&txn, meta.as_ref(), &root, "");
        let pretty =
            serde_json::to_string_pretty(&val).map_err(|e| SyncError::Crdt(e.to_string()))?;
        Ok(pretty.into_bytes())
    }

    fn validate(&self, bytes: &[u8]) -> SyncResult<()> {
        let val: Value =
            serde_json::from_slice(bytes).map_err(|e| SyncError::Crdt(format!("invalid JSON: {e}")))?;
        if !val.is_object() {
            return Err(SyncError::Crdt(
                "KeyedJsonAdapter requires a JSON object root".to_string(),
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_adapter_deletes_removed_keys_and_empties_id_arrays_cleanly() {
        let adapter = KeyedJsonAdapter;
        let initial = br#"{
            "type": "excalidraw",
            "obsoleteKey": "remove-me",
            "elements": [
                { "id": "e1", "x": 10, "index": "a1" },
                { "id": "e2", "x": 20, "index": "a2" }
            ]
        }"#;
        let s0 = adapter.seed_empty("draw-1", initial).unwrap();

        // Remove `obsoleteKey` and delete `e1`.
        let step1 = br#"{
            "type": "excalidraw",
            "elements": [
                { "id": "e2", "x": 25, "index": "a2" }
            ]
        }"#;
        let s1 = adapter.apply_external_edit(&s0, &s0, 101, step1).unwrap();
        let out1: Value =
            serde_json::from_slice(&adapter.export_canonical_bytes(&s1).unwrap()).unwrap();
        assert!(out1.get("obsoleteKey").is_none());
        assert_eq!(out1["elements"].as_array().unwrap().len(), 1);
        assert_eq!(out1["elements"][0]["id"], "e2");

        // Now delete the LAST element `e2` -> must serialize as `[]`, NOT leave `e2` behind.
        let step2 = br#"{
            "type": "excalidraw",
            "elements": []
        }"#;
        let s2 = adapter.apply_external_edit(&s1, &s1, 102, step2).unwrap();
        let out2: Value =
            serde_json::from_slice(&adapter.export_canonical_bytes(&s2).unwrap()).unwrap();
        assert_eq!(out2["elements"], Value::Array(vec![]));
    }

    #[test]
    fn json_adapter_preserves_unknown_plugin_fields_and_avoids_sentinel_collision() {
        let adapter = KeyedJsonAdapter;
        let initial = br#"{
            "__rn_id_array__": "user-literal-value",
            "pluginFutureField": { "v": 99, "nested": true },
            "elements": [
                { "id": "r1", "x": 1, "y": 2, "unknownProp": "keep" }
            ]
        }"#;
        let s0 = adapter.seed_empty("draw-2", initial).unwrap();

        // Replica A edits `x`, Replica B edits `y` offline.
        let edit_a = br#"{
            "__rn_id_array__": "user-literal-value",
            "pluginFutureField": { "v": 99, "nested": true },
            "elements": [
                { "id": "r1", "x": 42, "y": 2, "unknownProp": "keep" }
            ]
        }"#;
        let edit_b = br#"{
            "__rn_id_array__": "user-literal-value",
            "pluginFutureField": { "v": 99, "nested": true },
            "elements": [
                { "id": "r1", "x": 1, "y": 88, "unknownProp": "keep" }
            ]
        }"#;

        let sa = adapter.apply_external_edit(&s0, &s0, 201, edit_a).unwrap();
        let sb = adapter.apply_external_edit(&s0, &s0, 202, edit_b).unwrap();

        let mab = adapter.merge_states(&sa, &sb).unwrap();
        let mba = adapter.merge_states(&sb, &sa).unwrap();
        let bytes_ab = adapter.export_canonical_bytes(&mab).unwrap();
        let bytes_ba = adapter.export_canonical_bytes(&mba).unwrap();
        assert_eq!(bytes_ab, bytes_ba);

        let v: Value = serde_json::from_slice(&bytes_ab).unwrap();
        assert_eq!(v["__rn_id_array__"], "user-literal-value");
        assert_eq!(v["pluginFutureField"]["v"], 99);
        assert_eq!(v["elements"][0]["x"], 42);
        assert_eq!(v["elements"][0]["y"], 88);
        assert_eq!(v["elements"][0]["unknownProp"], "keep");

        // Canonical round-trip must produce zero diff.
        let s_rt = adapter.apply_external_edit(&mab, &mab, 203, &bytes_ab).unwrap();
        assert_eq!(adapter.export_canonical_bytes(&s_rt).unwrap(), bytes_ab);
    }
}
