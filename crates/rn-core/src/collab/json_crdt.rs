use serde_json::{Map, Value};
use yrs::{Any, Doc, Map as _, ReadTxn, Transact};

use super::crdt::{apply_updates, doc_full_state, doc_is_empty_sv, seed_client_id};

pub fn is_json_rel_path(rel_path: &str) -> bool {
    let ext = std::path::Path::new(rel_path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase();
    matches!(ext.as_str(), "json" | "excalidraw")
}

fn is_id_object_array(arr: &[Value]) -> bool {
    !arr.is_empty()
        && arr
            .iter()
            .all(|v| v.as_object().and_then(|o| o.get("id")).and_then(|id| id.as_str()).is_some())
}

fn write_json_object_into_map(
    txn: &mut yrs::TransactionMut<'_>,
    map: &yrs::MapRef,
    obj: &Map<String, Value>,
) {
    for (k, v) in obj {
        match v {
            Value::Object(child_obj) => {
                let child_map = if let Some(yrs::Out::YMap(existing)) = map.get(txn, k) {
                    existing
                } else {
                    map.insert(txn, k.as_str(), yrs::MapPrelim::default())
                };
                write_json_object_into_map(txn, &child_map, child_obj);
            }
            Value::Array(arr) if is_id_object_array(arr) => {
                let arr_map = if let Some(yrs::Out::YMap(existing)) = map.get(txn, k) {
                    existing
                } else {
                    map.insert(txn, k.as_str(), yrs::MapPrelim::default())
                };
                // Tag as id-keyed array so serialization reconstructs a JSON array.
                arr_map.insert(txn, "__rn_id_array__", Any::Bool(true));
                for item in arr {
                    if let Some(item_obj) = item.as_object() {
                        if let Some(id) = item_obj.get("id").and_then(|v| v.as_str()) {
                            let item_map = if let Some(yrs::Out::YMap(existing)) =
                                arr_map.get(txn, id)
                            {
                                existing
                            } else {
                                arr_map.insert(txn, id, yrs::MapPrelim::default())
                            };
                            write_json_object_into_map(txn, &item_map, item_obj);
                        }
                    }
                }
            }
            other => {
                let encoded = serde_json::to_string(other).unwrap_or_else(|_| "null".to_string());
                let cur = map.get(txn, k).and_then(|out| match out {
                    yrs::Out::Any(Any::String(s)) => Some(s.to_string()),
                    _ => None,
                });
                if cur.as_deref() != Some(encoded.as_str()) {
                    map.insert(txn, k.as_str(), encoded);
                }
            }
        }
    }
}

fn read_map_to_json(txn: &impl ReadTxn, map: &yrs::MapRef) -> Value {
    let is_id_array = matches!(
        map.get(txn, "__rn_id_array__"),
        Some(yrs::Out::Any(Any::Bool(true)))
    );
    if is_id_array {
        let mut items: Vec<(String, Value)> = Vec::new();
        for (k, out) in map.iter(txn) {
            if k == "__rn_id_array__" {
                continue;
            }
            let val = match out {
                yrs::Out::YMap(sub) => read_map_to_json(txn, &sub),
                yrs::Out::Any(Any::String(s)) => {
                    serde_json::from_str::<Value>(&s).unwrap_or(Value::Null)
                }
                _ => Value::Null,
            };
            items.push((k.to_string(), val));
        }
        // Deterministic ordering by fractional `index` if present, else `id`.
        items.sort_by(|(ka, va), (kb, vb)| {
            let ia = va.get("index").and_then(|v| v.as_str()).unwrap_or("");
            let ib = vb.get("index").and_then(|v| v.as_str()).unwrap_or("");
            ia.cmp(ib).then_with(|| ka.cmp(kb))
        });
        return Value::Array(items.into_iter().map(|(_, v)| v).collect());
    }

    let mut obj = Map::new();
    for (k, out) in map.iter(txn) {
        let val = match out {
            yrs::Out::YMap(sub) => read_map_to_json(txn, &sub),
            yrs::Out::Any(Any::String(s)) => {
                serde_json::from_str::<Value>(&s).unwrap_or(Value::Null)
            }
            yrs::Out::Any(Any::Bool(b)) => Value::Bool(b),
            _ => Value::Null,
        };
        obj.insert(k.to_string(), val);
    }
    Value::Object(obj)
}

/// Seed an empty `yrs::Doc` from a JSON object using deterministic `seed_client_id`.
pub fn seed_json_doc_if_empty(
    doc: &Doc,
    share_id: &str,
    share_rel_path: &str,
    json_str: &str,
) -> bool {
    if !doc_is_empty_sv(doc) {
        return false;
    }
    let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(json_str) else {
        return false;
    };
    let seed = Doc::with_client_id(seed_client_id(share_id, share_rel_path));
    {
        let root = seed.get_or_insert_map("root");
        let mut txn = seed.transact_mut();
        write_json_object_into_map(&mut txn, &root, &obj);
    }
    let update = doc_full_state(&seed);
    apply_updates(doc, &[update]).0
}

/// Apply a JSON object diff onto `doc`'s structured `Y.Map("root")`.
/// Always preserves unrelated keys and unrelated fields inside `{ id }` array items.
pub fn apply_json_diff(doc: &Doc, next_json: &str) -> bool {
    let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(next_json) else {
        return false;
    };
    let before = {
        let txn = doc.transact();
        txn.state_vector()
    };
    let root = doc.get_or_insert_map("root");
    {
        let mut txn = doc.transact_mut();
        write_json_object_into_map(&mut txn, &root, &obj);
    }
    let after = {
        let txn = doc.transact();
        txn.state_vector()
    };
    after != before
}

/// Serialize `doc`'s `Y.Map("root")` back into valid pretty-printed JSON.
pub fn json_doc_to_string(doc: &Doc) -> Option<String> {
    let txn = doc.transact();
    let root = txn.get_map("root")?;
    let val = read_map_to_json(&txn, &root);
    serde_json::to_string_pretty(&val).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collab::crdt::new_device_doc;

    #[test]
    fn offline_json_merge_preserves_disjoint_items_and_disjoint_fields() {
        let share = "s1";
        let path = "drawing.excalidraw";
        let initial = r##"{
            "type": "excalidraw",
            "version": 2,
            "appState": { "viewBackgroundColor": "#ffffff", "gridSize": 20 },
            "elements": [
                { "id": "rect-1", "x": 10, "y": 20, "backgroundColor": "transparent" }
            ]
        }"##;

        let doc_a = new_device_doc("node-A", share, path);
        let doc_b = new_device_doc("node-B", share, path);

        assert!(seed_json_doc_if_empty(&doc_a, share, path, initial));
        let seed_state = doc_full_state(&doc_a);
        apply_updates(&doc_b, &[seed_state]);

        // Device A moves rect-1 and adds ellipse-a while offline.
        let edit_a = r##"{
            "type": "excalidraw",
            "version": 2,
            "appState": { "viewBackgroundColor": "#f4f4f5", "gridSize": 20 },
            "elements": [
                { "id": "rect-1", "x": 99, "y": 20, "backgroundColor": "transparent" },
                { "id": "ellipse-a", "x": 5, "y": 5, "index": "a1" }
            ]
        }"##;
        // Device B recolors rect-1 and adds arrow-b while offline.
        let edit_b = r##"{
            "type": "excalidraw",
            "version": 2,
            "appState": { "viewBackgroundColor": "#ffffff", "gridSize": 40 },
            "elements": [
                { "id": "rect-1", "x": 10, "y": 20, "backgroundColor": "#2563eb" },
                { "id": "arrow-b", "x": 50, "y": 60, "index": "a2" }
            ]
        }"##;

        assert!(apply_json_diff(&doc_a, edit_a));
        assert!(apply_json_diff(&doc_b, edit_b));

        // Sync both ways (random order convergence).
        let state_a = doc_full_state(&doc_a);
        let state_b = doc_full_state(&doc_b);
        apply_updates(&doc_a, &[state_b]);
        apply_updates(&doc_b, &[state_a]);

        let merged_a = json_doc_to_string(&doc_a).unwrap();
        let merged_b = json_doc_to_string(&doc_b).unwrap();
        assert_eq!(merged_a, merged_b);

        let parsed: Value = serde_json::from_str(&merged_a).unwrap();
        let elements = parsed["elements"].as_array().unwrap();
        assert_eq!(elements.len(), 3);

        let rect = elements.iter().find(|e| e["id"] == "rect-1").unwrap();
        assert_eq!(rect["x"], 99);
        assert_eq!(rect["backgroundColor"], "#2563eb");
        assert!(elements.iter().any(|e| e["id"] == "ellipse-a"));
        assert!(elements.iter().any(|e| e["id"] == "arrow-b"));
    }
}
