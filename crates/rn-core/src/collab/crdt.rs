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
pub fn seed_client_id_for_content(share_id: &str, share_rel_path: &str, initial_text: &str) -> u64 {
    let content_hash = blake3::hash(initial_text.as_bytes()).to_hex();
    let hash = blake3::hash(
        format!("riddlenote-seed|{share_id}|{share_rel_path}|{content_hash}").as_bytes(),
    );
    let mut bytes = [0u8; 8];
    bytes.copy_from_slice(&hash.as_bytes()[..8]);
    let raw = u64::from_le_bytes(bytes) & ((1u64 << 53) - 1);
    if raw == 0 { 1 } else { raw }
}

pub fn seed_doc_if_empty(doc: &Doc, share_id: &str, share_rel_path: &str, initial_text: &str) -> bool {
    if initial_text.is_empty() || !doc_is_empty_sv(doc) {
        return false;
    }
    let seed_doc = Doc::with_client_id(seed_client_id_for_content(share_id, share_rel_path, initial_text));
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

/// Line-based diff of `other` against `base` as hunks `(base_start, base_end, replacement)`.
fn line_diff_hunks(base: &[&str], other: &[&str]) -> Vec<(usize, usize, Vec<String>)> {
    // Fallback for very large inputs: one whole-file replace hunk.
    if (base.len() as u64) * (other.len() as u64) > 4_000_000 {
        return vec![(0, base.len(), other.iter().map(|s| s.to_string()).collect())];
    }
    let (n, m) = (base.len(), other.len());
    // LCS lengths table.
    let mut dp = vec![vec![0usize; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            dp[i][j] = if base[i] == other[j] {
                dp[i + 1][j + 1] + 1
            } else {
                dp[i + 1][j].max(dp[i][j + 1])
            };
        }
    }
    // Backtrack into a forward op list: (base_index or insert position, replacement lines).
    let mut hunks: Vec<(usize, usize, Vec<String>)> = Vec::new();
    let (mut i, mut j) = (0usize, 0usize);
    while i < n || j < m {
        if i < n && j < m && base[i] == other[j] {
            i += 1;
            j += 1;
        } else {
            let start = i;
            let mut replacement: Vec<String> = Vec::new();
            while i < n || j < m {
                if i < n && j < m && base[i] == other[j] {
                    break;
                }
                if j < m && (i >= n || dp[i][j + 1] >= dp[i + 1][j]) {
                    replacement.push(other[j].to_string());
                    j += 1;
                } else if i < n {
                    i += 1;
                } else {
                    break;
                }
            }
            hunks.push((start, i, replacement));
        }
    }
    hunks
}

/// Three-way line merge of simultaneously edited text.
/// `base` is the last commonly synced text, `local` is the disk text and
/// `remote` is the CRDT-merged text. Disjoint edits merge cleanly; edits
/// at the same position are unioned (remote first, then local lines not
/// already present) so neither side's lines are silently lost.
pub fn merge_text_three_way(base: &str, local: &str, remote: &str) -> String {
    if local == remote {
        return local.to_string();
    }
    if base == local {
        return remote.to_string();
    }
    if base == remote {
        return local.to_string();
    }
    fn split_lines(s: &str) -> Vec<&str> {
        s.split_inclusive('\n').collect()
    }
    let b = split_lines(base);
    let l = split_lines(local);
    let r = split_lines(remote);
    let lh = line_diff_hunks(&b, &l);
    let rh = line_diff_hunks(&b, &r);

    let mut out: Vec<String> = Vec::new();
    let (mut i, mut li, mut ri) = (0usize, 0usize, 0usize);
    loop {
        let l_only = lh.get(li);
        let r_only = rh.get(ri);
        match (l_only, r_only) {
            (None, None) => {
                out.extend(b[i..].iter().map(|s| s.to_string()));
                break;
            }
            (Some(lh_), Some(rh_)) if lh_.0 <= i && rh_.0 <= i => {
                // Overlapping/conflicting region: emit remote replacement,
                // then local lines not already in it (no silent loss).
                out.extend(rh_.2.iter().cloned());
                let mut remote_counts: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
                for line in &rh_.2 {
                    *remote_counts.entry(line.as_str()).or_insert(0) += 1;
                }
                for line in &lh_.2 {
                    match remote_counts.get_mut(line.as_str()) {
                        Some(count) if *count > 0 => *count -= 1,
                        _ => out.push(line.clone()),
                    }
                }
                i = lh_.1.max(rh_.1);
                li += 1;
                ri += 1;
            }
            (Some(lh_), _) if lh_.0 <= i => {
                out.extend(lh_.2.iter().cloned());
                i = lh_.1;
                li += 1;
            }
            (_, Some(rh_)) if rh_.0 <= i => {
                out.extend(rh_.2.iter().cloned());
                i = rh_.1;
                ri += 1;
            }
            _ => {
                let next = [lh.get(li).map(|h| h.0), rh.get(ri).map(|h| h.0)]
                    .into_iter()
                    .flatten()
                    .min()
                    .unwrap_or(b.len());
                let next = next.max(i);
                out.extend(b[i..next].iter().map(|s| s.to_string()));
                i = next;
            }
        }
    }
    out.concat()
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
    fn three_way_merge_disjoint_and_conflicting_appends() {
        let base = "base\n";
        // Disjoint edits merge cleanly.
        assert_eq!(
            merge_text_three_way("a\nb\nc\n", "a\nB\nc\n", "a\nb\nC\n"),
            "a\nB\nC\n"
        );
        // Both append different lines at the same spot: union, no loss.
        let merged = merge_text_three_way(base, "base\nfrom B\n", "base\nfrom A\n");
        assert!(merged.contains("from A") && merged.contains("from B"), "{merged:?}");
        // One side already contains the other's addition: no duplication.
        assert_eq!(
            merge_text_three_way(base, "base\nfrom B\n", "base\nfrom A\nfrom B\n"),
            "base\nfrom A\nfrom B\n"
        );
        // Unchanged shortcuts.
        assert_eq!(merge_text_three_way(base, base, "base\nx\n"), "base\nx\n");
        assert_eq!(merge_text_three_way(base, "base\nx\n", base), "base\nx\n");
        // Same line edited differently: both versions survive.
        let merged = merge_text_three_way("v1\n", "local\n", "remote\n");
        assert!(merged.contains("local") && merged.contains("remote"), "{merged:?}");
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

#[cfg(test)]
mod phase2_collab_tests {
    use super::*;
    use crate::collab::commands::merge_offline_with_live;

    #[test]
    fn seed_client_id_shares_id_for_identical_text_and_separates_divergent_text() {
        let id_same_1 = seed_client_id_for_content("share-1", "note.md", "hello base");
        let id_same_2 = seed_client_id_for_content("share-1", "note.md", "hello base");
        assert_eq!(id_same_1, id_same_2);

        let id_a = seed_client_id_for_content("share-1", "note.md", "hello from A");
        let id_b = seed_client_id_for_content("share-1", "note.md", "hello base");
        assert_ne!(
            id_a, id_b,
            "divergent initial texts must never collide on the same Yrs seed clientID"
        );

        // Identical seeds merge with zero duplication
        let d1 = new_device_doc("dev-a", "share-1", "note.md");
        let d2 = new_device_doc("dev-b", "share-1", "note.md");
        assert!(seed_doc_if_empty(&d1, "share-1", "note.md", "shared base"));
        assert!(seed_doc_if_empty(&d2, "share-1", "note.md", "shared base"));
        apply_updates(&d1, &[doc_full_state(&d2)]);
        assert_eq!(doc_text(&d1), "shared base");
    }

    #[test]
    fn baseline_merge_handles_bug1_and_bug2_scenarios_without_reverting() {
        let base = "line 1\nline 2\n";
        let a_edit = "line 1 edited by A\nline 2\n";
        let b_old = base;

        // Scenario 1: B has untouched base on disk, A has live edit -> A's edit wins
        assert_eq!(merge_offline_with_live(base, a_edit, b_old), a_edit);

        // Scenario 2: B's live doc is still at old base, A reopens with newer local edit -> A's edit wins
        assert_eq!(merge_offline_with_live(base, b_old, a_edit), a_edit);

        // Concurrent edits on both A and B -> both preserved
        let b_edit = "line 1\nline 2 edited by B\n";
        let merged = merge_offline_with_live(base, b_edit, a_edit);
        assert!(merged.contains("line 1 edited by A") && merged.contains("line 2 edited by B"));
    }
}
