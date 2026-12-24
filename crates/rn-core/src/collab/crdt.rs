use yrs::updates::decoder::Decode;
use yrs::{Doc, GetString, ReadTxn, StateVector, Text, Transact, Update};

pub fn seed_client_id(share_id: &str, share_rel_path: &str) -> u64 {
    let hash = blake3::hash(format!("riddlenote-seed|{share_id}|{share_rel_path}").as_bytes());
    let mut bytes = [0u8; 8];
    bytes.copy_from_slice(&hash.as_bytes()[..8]);
    let raw = u64::from_le_bytes(bytes) & ((1u64 << 53) - 1);
    if raw == 0 { 1 } else { raw }
}

pub fn device_client_id(node_id: &str, share_id: &str, share_rel_path: &str) -> u64 {
    let hash = blake3::hash(format!("riddlenote-dev|{node_id}|{share_id}|{share_rel_path}").as_bytes());
    let mut bytes = [0u8; 8];
    bytes.copy_from_slice(&hash.as_bytes()[..8]);
    let raw = u64::from_le_bytes(bytes) & ((1u64 << 53) - 1);
    if raw <= 1 { 2 } else { raw }
}

pub fn new_device_doc(node_id: &str, share_id: &str, share_rel_path: &str) -> Doc {
    Doc::with_client_id(device_client_id(node_id, share_id, share_rel_path))
}

pub fn doc_text(doc: &Doc) -> String {
    let txt = doc.get_or_insert_text("content");
    let txn = doc.transact();
    txt.get_string(&txn)
}

pub fn doc_full_state(doc: &Doc) -> Vec<u8> {
    let txn = doc.transact();
    txn.encode_state_as_update_v1(&StateVector::default())
}

pub fn doc_is_empty_sv(doc: &Doc) -> bool {
    let txn = doc.transact();
    txn.state_vector().is_empty()
}

/// Seed an empty `doc` with initial common content using `seed_client_id` so peers starting from
/// identical files share the same origin CRDT IDs without duplicating content.
pub fn seed_doc_if_empty(doc: &Doc, share_id: &str, share_rel_path: &str, initial_text: &str) -> bool {
    if initial_text.is_empty() || !doc_is_empty_sv(doc) {
        return false;
    }
    let seed_doc = Doc::with_client_id(seed_client_id(share_id, share_rel_path));
    {
        let txt = seed_doc.get_or_insert_text("content");
        let mut txn = seed_doc.transact_mut();
        txt.insert(&mut txn, 0, initial_text);
    }
    let update = doc_full_state(&seed_doc);
    apply_updates(doc, &[update]).0
}

/// Apply raw Yrs v1 updates to `doc`, returning `(state_changed, delta_since_before, merged_text)`.
pub fn apply_updates(doc: &Doc, updates: &[Vec<u8>]) -> (bool, Vec<u8>, String) {
    let before_sv = {
        let txn = doc.transact();
        txn.state_vector()
    };
    let (had_deletes, had_inserts) = {
        let mut txn = doc.transact_mut();
        for bytes in updates {
            if let Ok(u) = Update::decode_v1(bytes) {
                let _ = txn.apply_update(u);
            }
        }
        (!txn.delete_set().is_empty(), !txn.insert_set().is_empty())
    };
    let (changed, delta, text) = {
        let txn = doc.transact();
        let after_sv = txn.state_vector();
        // Deletes (e.g. Backspace) do not advance the state vector, only the delete set.
        let changed = after_sv != before_sv || had_deletes || had_inserts;
        let delta = if changed {
            txn.encode_state_as_update_v1(&before_sv)
        } else {
            Vec::new()
        };
        let text = txn
            .get_text("content")
            .map(|t| t.get_string(&txn))
            .unwrap_or_default();
        (changed, delta, text)
    };
    (changed, delta, text)
}

/// Apply a UTF-8 minimal diff between `doc`'s current text and `next_text` using `doc`'s unique
/// device client ID. Returns `true` if the document changed.
pub fn apply_text_diff(doc: &Doc, next_text: &str) -> bool {
    let cur = doc_text(doc);
    if cur == next_text {
        return false;
    }
    let (from, to, insert) = minimal_utf8_diff(&cur, next_text);
    let txt = doc.get_or_insert_text("content");
    let mut txn = doc.transact_mut();
    if to > from {
        txt.remove_range(&mut txn, from as u32, (to - from) as u32);
    }
    if !insert.is_empty() {
        txt.insert(&mut txn, from as u32, insert);
    }
    true
}

fn minimal_utf8_diff<'a>(prev: &str, next: &'a str) -> (usize, usize, &'a str) {
    let p_bytes = prev.as_bytes();
    let n_bytes = next.as_bytes();
    let min_len = p_bytes.len().min(n_bytes.len());
    let mut prefix = 0usize;
    while prefix < min_len && p_bytes[prefix] == n_bytes[prefix] {
        prefix += 1;
    }
    while prefix > 0 && (!prev.is_char_boundary(prefix) || !next.is_char_boundary(prefix)) {
        prefix -= 1;
    }

    let mut suffix = 0usize;
    let max_suffix = min_len.saturating_sub(prefix);
    while suffix < max_suffix
        && p_bytes[p_bytes.len() - 1 - suffix] == n_bytes[n_bytes.len() - 1 - suffix]
    {
        suffix += 1;
    }
    while suffix > 0
        && (!prev.is_char_boundary(prev.len() - suffix)
            || !next.is_char_boundary(next.len() - suffix))
    {
        suffix -= 1;
    }

    let to = prev.len() - suffix;
    let insert = &next[prefix..(next.len() - suffix)];
    (prefix, to, insert)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multi_peer_abc_topology_converges_without_direct_bc_link() {
        let share = "share-1";
        let path = "note.md";

        let doc_a = new_device_doc("node-A", share, path);
        let doc_b = new_device_doc("node-B", share, path);
        let doc_c = new_device_doc("node-C", share, path);

        // Owner A seeds initial text, relays via A -> B and A -> C
        assert!(seed_doc_if_empty(&doc_a, share, path, "line 1\nline 2\nline 3"));
        let seed_state = doc_full_state(&doc_a);
        apply_updates(&doc_b, &[seed_state.clone()]);
        apply_updates(&doc_c, &[seed_state]);

        // B and C both edit concurrently offline with no direct C <-> B link
        assert!(apply_text_diff(&doc_b, "line 1 (B)\nline 2\nline 3"));
        assert!(apply_text_diff(&doc_c, "line 1\nline 2\nline 3 (C)"));
        assert!(apply_text_diff(&doc_a, "line 1\nline 2 (A)\nline 3"));

        // C syncs to A; A relays combined state to B; B syncs back to A; A relays to C
        let state_c = doc_full_state(&doc_c);
        let (changed_a, _, _) = apply_updates(&doc_a, &[state_c]);
        assert!(changed_a);

        let state_a = doc_full_state(&doc_a);
        let (changed_b, _, text_b) = apply_updates(&doc_b, &[state_a]);
        assert!(changed_b);
        assert!(text_b.contains("(A)") && text_b.contains("(B)") && text_b.contains("(C)"), "{text_b}");

        let state_b = doc_full_state(&doc_b);
        apply_updates(&doc_a, &[state_b]);
        let final_a = doc_full_state(&doc_a);
        apply_updates(&doc_c, &[final_a]);

        assert_eq!(doc_text(&doc_a), doc_text(&doc_b));
        assert_eq!(doc_text(&doc_b), doc_text(&doc_c));
    }

    #[test]
    fn utf8_emoji_minimal_diff_roundtrips() {
        let doc = new_device_doc("node-A", "s", "emoji.md");
        assert!(apply_text_diff(&doc, "hello 🌍 world"));
        assert_eq!(doc_text(&doc), "hello 🌍 world");
        assert!(apply_text_diff(&doc, "hello 🚀✨ world!"));
        assert_eq!(doc_text(&doc), "hello 🚀✨ world!");
    }

    #[test]
    fn client_ids_fit_53_bits_and_differ_across_devices() {
        let seed = seed_client_id("s", "a.md");
        let a = device_client_id("node-A", "s", "a.md");
        let b = device_client_id("node-B", "s", "a.md");
        let c = device_client_id("node-C", "s", "a.md");
        assert_eq!(seed & (u64::MAX << 53), 0);
        assert_eq!(a & (u64::MAX << 53), 0);
        assert_ne!(a, b);
        assert_ne!(b, c);
        assert_ne!(a, c);
    }

    #[test]
    fn delete_only_update_reports_changed_and_propagates_delta() {
        let share = "share-del";
        let path = "note.md";
        let doc_a = new_device_doc("node-A", share, path);
        let doc_b = new_device_doc("node-B", share, path);
        let doc_c = new_device_doc("node-C", share, path);

        assert!(seed_doc_if_empty(&doc_a, share, path, "hello world"));
        let seed_state = doc_full_state(&doc_a);
        apply_updates(&doc_b, &[seed_state.clone()]);
        apply_updates(&doc_c, &[seed_state]);

        let before_sv = doc_a.transact().state_vector();
        assert!(apply_text_diff(&doc_a, "hello"));
        let del_update = doc_a.transact().encode_state_as_update_v1(&before_sv);

        let (changed_b, delta_b, text_b) = apply_updates(&doc_b, &[del_update.clone()]);
        assert!(changed_b, "delete-only update must report changed");
        assert_eq!(text_b, "hello");
        assert!(!delta_b.is_empty());

        let (changed_c, _, text_c) = apply_updates(&doc_c, &[delta_b]);
        assert!(changed_c, "delete delta must propagate to third peer");
        assert_eq!(text_c, "hello");

        let (changed_again, _, _) = apply_updates(&doc_b, &[del_update]);
        assert!(!changed_again, "re-applying same delete must be a no-op");
    }

    #[test]
    fn concurrent_seed_does_not_duplicate_content() {
        let share = "share-dup";
        let path = "note.md";
        let initial = "# Title\n\nParagraph 1\nParagraph 2\n";

        let doc_a = new_device_doc("node-A", share, path);
        let doc_b = new_device_doc("node-B", share, path);
        assert!(seed_doc_if_empty(&doc_a, share, path, initial));
        assert!(seed_doc_if_empty(&doc_b, share, path, initial));

        let state_a = doc_full_state(&doc_a);
        let state_b = doc_full_state(&doc_b);
        apply_updates(&doc_a, &[state_b]);
        apply_updates(&doc_b, &[state_a]);

        assert_eq!(doc_text(&doc_a), initial);
        assert_eq!(doc_text(&doc_b), initial);
    }
}
