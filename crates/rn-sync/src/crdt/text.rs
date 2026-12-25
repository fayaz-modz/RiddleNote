use yrs::updates::decoder::Decode;
use yrs::{Doc, GetString, ReadTxn, StateVector, Text, Transact, Update};

use super::{deterministic_seed_client_id, CrdtAdapter};
use crate::{SyncError, SyncResult};

/// Canonical UTF-8 text CRDT adapter (`yrs::Text("content")`).
/// Uses multi-hunk LCS line diff against `last_written_state` so editing
/// disjoint regions of a document offline merges cleanly without clobbering
/// the middle of the file.
pub struct TextAdapter;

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

fn read_text(doc: &Doc) -> String {
    let txt = doc.get_or_insert_text("content");
    let txn = doc.transact();
    txt.get_string(&txn)
}

/// Split string into lines preserving trailing `\n` on each line so
/// concatenating slices reproduces the exact original UTF-8 bytes.
fn split_lines_inclusive(s: &str) -> Vec<&str> {
    if s.is_empty() {
        return Vec::new();
    }
    s.split_inclusive('\n').collect()
}

/// Compute multi-hunk replacements `(base_byte_start, base_byte_end, replacement_string)`.
fn compute_multi_hunk_byte_diffs(base: &str, next: &str) -> Vec<(usize, usize, String)> {
    if base == next {
        return Vec::new();
    }
    let a = split_lines_inclusive(base);
    let b = split_lines_inclusive(next);

    // Fallback to single prefix/suffix span for huge files to keep O(N*M) bounded.
    if (a.len() as u64) * (b.len() as u64) > 2_500_000 {
        let (from, to, ins) = minimal_utf8_span(base, next);
        return vec![(from, to, ins.to_string())];
    }

    // Precompute byte start offsets for each line in `base`.
    let mut a_offsets = Vec::with_capacity(a.len() + 1);
    let mut off = 0usize;
    for line in &a {
        a_offsets.push(off);
        off += line.len();
    }
    a_offsets.push(off);

    let (n, m) = (a.len(), b.len());
    let mut dp = vec![vec![0usize; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            dp[i][j] = if a[i] == b[j] {
                dp[i + 1][j + 1] + 1
            } else {
                dp[i + 1][j].max(dp[i][j + 1])
            };
        }
    }

    let mut hunks = Vec::new();
    let (mut i, mut j) = (0usize, 0usize);
    while i < n || j < m {
        if i < n && j < m && a[i] == b[j] {
            i += 1;
            j += 1;
            continue;
        }
        let start_i = i;
        let mut ins = String::new();
        while i < n || j < m {
            if i < n && j < m && a[i] == b[j] {
                break;
            }
            if i < n && (j == m || dp[i + 1][j] >= dp[i][j + 1]) {
                i += 1;
            } else {
                ins.push_str(b[j]);
                j += 1;
            }
        }
        let byte_start = a_offsets[start_i];
        let byte_end = a_offsets[i];
        // Refine single-hunk byte span to avoid deleting unchanged prefix/suffix within the hunk.
        let base_slice = &base[byte_start..byte_end];
        let (sub_from, sub_to, sub_ins) = minimal_utf8_span(base_slice, &ins);
        hunks.push((byte_start + sub_from, byte_start + sub_to, sub_ins.to_string()));
    }

    hunks
}

fn minimal_utf8_span<'a>(prev: &str, next: &'a str) -> (usize, usize, &'a str) {
    let pb = prev.as_bytes();
    let nb = next.as_bytes();
    let min_len = pb.len().min(nb.len());
    let mut prefix = 0;
    while prefix < min_len && pb[prefix] == nb[prefix] {
        prefix += 1;
    }
    while prefix > 0 && (!prev.is_char_boundary(prefix) || !next.is_char_boundary(prefix)) {
        prefix -= 1;
    }
    let mut suffix = 0;
    let max_suffix = min_len.saturating_sub(prefix);
    while suffix < max_suffix && pb[pb.len() - 1 - suffix] == nb[nb.len() - 1 - suffix] {
        suffix += 1;
    }
    while suffix > 0
        && (!prev.is_char_boundary(prev.len() - suffix)
            || !next.is_char_boundary(next.len() - suffix))
    {
        suffix -= 1;
    }
    (prefix, prev.len() - suffix, &next[prefix..(next.len() - suffix)])
}

impl CrdtAdapter for TextAdapter {
    fn kind(&self) -> &'static str {
        "text"
    }

    fn seed_empty(&self, file_id: &str, bytes: &[u8]) -> SyncResult<Vec<u8>> {
        self.validate(bytes)?;
        let text = std::str::from_utf8(bytes).map_err(|e| SyncError::Crdt(e.to_string()))?;
        let doc = Doc::with_client_id(deterministic_seed_client_id(file_id));
        if !text.is_empty() {
            let txt = doc.get_or_insert_text("content");
            let mut txn = doc.transact_mut();
            txt.insert(&mut txn, 0, text);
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
        let next_text =
            std::str::from_utf8(new_disk_bytes).map_err(|e| SyncError::Crdt(e.to_string()))?;

        // Load the exact state at last file write under a fresh client ID.
        let base_doc = decode_doc(external_client_id, last_written_state)?;
        let base_text = read_text(&base_doc);
        let hunks = compute_multi_hunk_byte_diffs(&base_text, next_text);

        if !hunks.is_empty() {
            let txt = base_doc.get_or_insert_text("content");
            let mut txn = base_doc.transact_mut();
            // Apply in reverse byte-offset order so earlier offsets stay valid.
            for (from, to, ins) in hunks.into_iter().rev() {
                if to > from {
                    txt.remove_range(&mut txn, from as u32, (to - from) as u32);
                }
                if !ins.is_empty() {
                    txt.insert(&mut txn, from as u32, &ins);
                }
            }
        }

        let delta_from_base = encode_full(&base_doc);
        self.merge_states(live_state, &delta_from_base)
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
        Ok(read_text(&doc).into_bytes())
    }

    fn validate(&self, bytes: &[u8]) -> SyncResult<()> {
        std::str::from_utf8(bytes)
            .map(|_| ())
            .map_err(|e| SyncError::Crdt(format!("invalid UTF-8: {e}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_adapter_offline_multi_hunk_edit_merges_without_clobbering_middle() {
        let adapter = TextAdapter;
        let base = "line 1\nline 2\nmiddle intact\nline 4\nline 5\n";
        let seed = adapter.seed_empty("f1", base.as_bytes()).unwrap();

        // Replica A edits top (line 1) and bottom (line 5) offline.
        let edit_a = "LINE ONE\nline 2\nmiddle intact\nline 4\nLINE FIVE\n";
        let state_a = adapter
            .apply_external_edit(&seed, &seed, 1001, edit_a.as_bytes())
            .unwrap();

        // Replica B edits the middle line offline.
        let edit_b = "line 1\nline 2\nMIDDLE EDITED BY B\nline 4\nline 5\n";
        let state_b = adapter
            .apply_external_edit(&seed, &seed, 2002, edit_b.as_bytes())
            .unwrap();

        let merged_ab = adapter.merge_states(&state_a, &state_b).unwrap();
        let merged_ba = adapter.merge_states(&state_b, &state_a).unwrap();

        let out_ab = String::from_utf8(adapter.export_canonical_bytes(&merged_ab).unwrap()).unwrap();
        let out_ba = String::from_utf8(adapter.export_canonical_bytes(&merged_ba).unwrap()).unwrap();
        assert_eq!(out_ab, out_ba);
        assert_eq!(
            out_ab,
            "LINE ONE\nline 2\nMIDDLE EDITED BY B\nline 4\nLINE FIVE\n"
        );
    }

    #[test]
    fn text_adapter_external_edit_diffs_against_last_written_state_not_live_doc() {
        let adapter = TextAdapter;
        let base = "header\nbody\nfooter\n";
        let last_written = adapter.seed_empty("f2", base.as_bytes()).unwrap();

        // Meanwhile live_state already received a remote edit to `footer` not yet flushed to disk.
        let live_state = adapter
            .apply_external_edit(
                &last_written,
                &last_written,
                3003,
                b"header\nbody\nfooter-from-remote\n",
            )
            .unwrap();

        // An external editor (seeing `base` on disk) edits `header` only.
        let external_disk = b"header-from-vim\nbody\nfooter\n";
        let merged = adapter
            .apply_external_edit(&live_state, &last_written, 4004, external_disk)
            .unwrap();

        let out = String::from_utf8(adapter.export_canonical_bytes(&merged).unwrap()).unwrap();
        assert_eq!(out, "header-from-vim\nbody\nfooter-from-remote\n");
    }
}
