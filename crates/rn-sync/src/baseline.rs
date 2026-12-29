//! Local synced-baseline store inside `<vault>/.riddlenote/baselines/` and
//! deterministic 3-way text & keyed-JSON merge helpers for reinstall / re-join.
//!
//! Because `.riddlenote/` lives inside the vault folder, it survives app uninstall/reinstall
//! (which wipes `<data_dir>/sync/<vault_id>/index.db`). On re-join, comparing current disk
//! bytes against the saved baseline lets `VaultEngine` distinguish:
//! - Stale unchanged files (`disk == baseline`) -> adopt remote cleanly without reverting remote edits
//! - Offline local edits (`disk != baseline`) -> 3-way CRDT merge preserving both sides' edits

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;

use crate::traits::Fs;
use crate::SyncResult;

const BASELINE_DIR: &str = ".riddlenote/baselines";
const MANIFEST_PATH: &str = ".riddlenote/baselines/manifest.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BaselineEntry {
    pub file_id: String,
    pub hash: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct BaselineManifest {
    entries: BTreeMap<String, BaselineEntry>,
}

pub struct BaselineStore;

impl BaselineStore {
    fn blob_path(file_id: &str) -> String {
        format!("{BASELINE_DIR}/{file_id}.base")
    }

    fn load_manifest(fs: &dyn Fs) -> BaselineManifest {
        fs.read(MANIFEST_PATH)
            .ok()
            .and_then(|b| serde_json::from_slice::<BaselineManifest>(&b).ok())
            .unwrap_or_default()
    }

    fn save_manifest(fs: &dyn Fs, manifest: &BaselineManifest) -> SyncResult<()> {
        fs.mkdir_all(BASELINE_DIR)?;
        if let Ok(bytes) = serde_json::to_vec(manifest) {
            fs.write_bytes(MANIFEST_PATH, &bytes)?;
        }
        Ok(())
    }

    /// Record the last synced hash (and optional CRDT content bytes) for `rel_path`.
    pub fn record_synced(
        fs: &dyn Fs,
        rel_path: &str,
        file_id: &str,
        hash: &str,
        crdt_bytes: Option<&[u8]>,
    ) -> SyncResult<()> {
        if hash.is_empty() {
            return Ok(());
        }
        let mut manifest = Self::load_manifest(fs);
        manifest.entries.insert(
            rel_path.to_string(),
            BaselineEntry {
                file_id: file_id.to_string(),
                hash: hash.to_string(),
            },
        );
        Self::save_manifest(fs, &manifest)?;
        if let Some(bytes) = crdt_bytes {
            fs.write_bytes(&Self::blob_path(file_id), bytes)?;
        }
        Ok(())
    }

    pub fn remove(fs: &dyn Fs, rel_path: &str) -> SyncResult<()> {
        let mut manifest = Self::load_manifest(fs);
        if let Some(prev) = manifest.entries.remove(rel_path) {
            let _ = fs.remove_file(&Self::blob_path(&prev.file_id));
            Self::save_manifest(fs, &manifest)?;
        }
        Ok(())
    }

    pub fn lookup(fs: &dyn Fs, rel_path: &str) -> Option<(BaselineEntry, Option<Vec<u8>>)> {
        let manifest = Self::load_manifest(fs);
        let entry = manifest.entries.get(rel_path)?.clone();
        let bytes = fs.read(&Self::blob_path(&entry.file_id)).ok();
        Some((entry, bytes))
    }
}

/// Deterministic line-level 3-way merge (`base` -> `local` and `base` -> `remote`).
/// Compares logical lines (without trailing `\n`) so adding a newline to the final
/// line never causes `"line"` vs `"line\n"` to duplicate the line.
pub fn merge_text_three_way(base: &str, local: &str, remote: &str) -> String {
    if local == base {
        return remote.to_string();
    }
    if remote == base {
        return local.to_string();
    }
    if local == remote {
        return remote.to_string();
    }

    let (base_lines, base_nl) = split_logical_lines(base);
    let (local_lines, local_nl) = split_logical_lines(local);
    let (remote_lines, remote_nl) = split_logical_lines(remote);

    let local_hunks = diff_hunks(&base_lines, &local_lines);
    let remote_hunks = diff_hunks(&base_lines, &remote_lines);

    let mut out_lines: Vec<&str> = Vec::with_capacity(local_lines.len().max(remote_lines.len()));
    let mut b_idx = 0usize;
    let mut li = 0usize;
    let mut ri = 0usize;

    while b_idx < base_lines.len() || li < local_hunks.len() || ri < remote_hunks.len() {
        let next_l = local_hunks.get(li);
        let next_r = remote_hunks.get(ri);

        match (next_l, next_r) {
            (Some(lh), Some(rh)) => {
                let overlap = lh.base_start <= rh.base_end && rh.base_start <= lh.base_end;
                if overlap {
                    let start = lh.base_start.min(rh.base_start);
                    let end = lh.base_end.max(rh.base_end);
                    while b_idx < start {
                        out_lines.push(base_lines[b_idx]);
                        b_idx += 1;
                    }
                    let merged_hunk = merge_logical_line_slices(&rh.replacement, &lh.replacement);
                    out_lines.extend_from_slice(&merged_hunk);
                    b_idx = end;
                    li += 1;
                    ri += 1;
                } else if lh.base_start < rh.base_start {
                    while b_idx < lh.base_start {
                        out_lines.push(base_lines[b_idx]);
                        b_idx += 1;
                    }
                    out_lines.extend_from_slice(&lh.replacement);
                    b_idx = lh.base_end;
                    li += 1;
                } else {
                    while b_idx < rh.base_start {
                        out_lines.push(base_lines[b_idx]);
                        b_idx += 1;
                    }
                    out_lines.extend_from_slice(&rh.replacement);
                    b_idx = rh.base_end;
                    ri += 1;
                }
            }
            (Some(lh), None) => {
                while b_idx < lh.base_start {
                    out_lines.push(base_lines[b_idx]);
                    b_idx += 1;
                }
                out_lines.extend_from_slice(&lh.replacement);
                b_idx = lh.base_end;
                li += 1;
            }
            (None, Some(rh)) => {
                while b_idx < rh.base_start {
                    out_lines.push(base_lines[b_idx]);
                    b_idx += 1;
                }
                out_lines.extend_from_slice(&rh.replacement);
                b_idx = rh.base_end;
                ri += 1;
            }
            (None, None) => {
                while b_idx < base_lines.len() {
                    out_lines.push(base_lines[b_idx]);
                    b_idx += 1;
                }
            }
        }
    }

    let out_nl = if local_nl != base_nl && remote_nl == base_nl {
        local_nl
    } else if remote_nl != base_nl && local_nl == base_nl {
        remote_nl
    } else {
        local_nl || remote_nl
    };
    join_logical_lines(&out_lines, out_nl)
}

/// Deterministic line-level merge when no common baseline is available.
/// Uses logical-line LCS and prefix-extension detection so staggered autosaves
/// (e.g. `"line1\nline2"` vs `"line1\nline2\nline3"`, or `"hello"` vs `"hello world"`)
/// never duplicate lines or text.
pub fn merge_text_without_baseline(first: &str, second: &str) -> String {
    if first == second {
        return first.to_string();
    }
    if first.is_empty() {
        return second.to_string();
    }
    if second.is_empty() {
        return first.to_string();
    }
    if second.starts_with(first) {
        return second.to_string();
    }
    if first.starts_with(second) {
        return first.to_string();
    }
    let (a, a_nl) = split_logical_lines(first);
    let (b, b_nl) = split_logical_lines(second);
    let mut prefix = 0usize;
    while prefix < a.len() && prefix < b.len() && a[prefix] == b[prefix] {
        prefix += 1;
    }
    let mut suffix = 0usize;
    while suffix < (a.len() - prefix)
        && suffix < (b.len() - prefix)
        && a[a.len() - 1 - suffix] == b[b.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let mut out_lines: Vec<&str> = Vec::with_capacity(a.len().max(b.len()));
    out_lines.extend_from_slice(&a[..prefix]);

    let mid_a = &a[prefix..a.len() - suffix];
    let mid_b = &b[prefix..b.len() - suffix];

    let merged_mid = merge_logical_line_slices(mid_a, mid_b);
    out_lines.extend_from_slice(&merged_mid);

    out_lines.extend_from_slice(&a[a.len() - suffix..]);
    join_logical_lines(&out_lines, a_nl || b_nl)
}

/// True when `sup` is a logical prefix-superset of `sub` (either `sup` starts with all lines
/// of `sub`, or the final line of `sub` is a string prefix of the corresponding line in `sup`).
/// Merge two logical-line slices using prefix/superset detection and LCS so shared
/// lines inside overlapping hunks are NEVER duplicated.
fn merge_logical_line_slices<'a>(a: &[&'a str], b: &[&'a str]) -> Vec<&'a str> {
    if a.is_empty() {
        return b.to_vec();
    }
    if b.is_empty() {
        return a.to_vec();
    }
    if a == b || lines_prefix_superset(a, b) {
        return a.to_vec();
    }
    if lines_prefix_superset(b, a) {
        return b.to_vec();
    }
    let mut out = Vec::with_capacity(a.len() + b.len());
    if a.len().saturating_mul(b.len()) <= 400_000 {
        let n = a.len();
        let m = b.len();
        let mut dp = vec![vec![0usize; m + 1]; n + 1];
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                if a[i] == b[j] {
                    dp[i][j] = dp[i + 1][j + 1] + 1;
                } else {
                    dp[i][j] = dp[i + 1][j].max(dp[i][j + 1]);
                }
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < n && j < m {
            if a[i] == b[j] {
                out.push(a[i]);
                i += 1;
                j += 1;
            } else if dp[i + 1][j] >= dp[i][j + 1] {
                out.push(a[i]);
                i += 1;
            } else {
                out.push(b[j]);
                j += 1;
            }
        }
        while i < n {
            out.push(a[i]);
            i += 1;
        }
        while j < m {
            out.push(b[j]);
            j += 1;
        }
    } else {
        out.extend_from_slice(a);
        out.extend_from_slice(b);
    }
    out
}

fn lines_prefix_superset(sup: &[&str], sub: &[&str]) -> bool {
    if sub.is_empty() {
        return true;
    }
    if sup.len() < sub.len() {
        return false;
    }
    let last = sub.len() - 1;
    sup[..last] == sub[..last] && sup[last].starts_with(sub[last])
}

#[derive(Debug, Clone)]
struct LineHunk<'a> {
    base_start: usize,
    base_end: usize,
    replacement: Vec<&'a str>,
}

fn split_logical_lines(s: &str) -> (Vec<&str>, bool) {
    if s.is_empty() {
        return (Vec::new(), false);
    }
    let trailing_nl = s.ends_with('\n');
    let body = if trailing_nl { &s[..s.len() - 1] } else { s };
    (body.split('\n').collect(), trailing_nl)
}

fn join_logical_lines(lines: &[&str], trailing_nl: bool) -> String {
    if lines.is_empty() {
        return String::new();
    }
    let mut out = lines.join("\n");
    if trailing_nl {
        out.push('\n');
    }
    out
}

fn diff_hunks<'a>(base: &[&'a str], target: &[&'a str]) -> Vec<LineHunk<'a>> {
    let n = base.len();
    let m = target.len();
    let mut dp = vec![vec![0usize; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            if base[i] == target[j] {
                dp[i][j] = dp[i + 1][j + 1] + 1;
            } else {
                dp[i][j] = dp[i + 1][j].max(dp[i][j + 1]);
            }
        }
    }

    // Collect matched (base_idx, target_idx) anchors.
    let mut anchors = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < n && j < m {
        if base[i] == target[j] {
            anchors.push((i, j));
            i += 1;
            j += 1;
        } else if dp[i + 1][j] >= dp[i][j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    anchors.push((n, m));

    let mut hunks = Vec::new();
    let (mut prev_b, mut prev_t) = (0, 0);
    for (ab, at) in anchors {
        if ab > prev_b || at > prev_t {
            hunks.push(LineHunk {
                base_start: prev_b,
                base_end: ab,
                replacement: target[prev_t..at].to_vec(),
            });
        }
        prev_b = ab + 1;
        prev_t = at + 1;
    }
    hunks
}

fn is_id_keyed_array(arr: &[JsonValue]) -> bool {
    !arr.is_empty()
        && arr
            .iter()
            .all(|v| v.as_object().and_then(|o| o.get("id")).and_then(|id| id.as_str()).is_some())
}

/// Deterministic 3-way merge for structured JSON documents (e.g. `.excalidraw`, plugin JSON).
/// Preserves keys and `id`-keyed array elements added or edited on either side.
pub fn merge_json_three_way(
    base: Option<&JsonValue>,
    local: &JsonValue,
    remote: &JsonValue,
) -> JsonValue {
    if let Some(b) = base {
        if local == b {
            return remote.clone();
        }
        if remote == b {
            return local.clone();
        }
    }
    if local == remote {
        return remote.clone();
    }

    match (local, remote) {
        (JsonValue::Object(lo), JsonValue::Object(ro)) => {
            let bo = base.and_then(|v| v.as_object());
            let mut keys: BTreeSet<&String> = BTreeSet::new();
            keys.extend(lo.keys());
            keys.extend(ro.keys());
            if let Some(bmap) = bo {
                keys.extend(bmap.keys());
            }
            let mut out = serde_json::Map::new();
            for k in keys {
                let bv = bo.and_then(|m| m.get(k));
                let lv = lo.get(k);
                let rv = ro.get(k);
                match (bv, lv, rv) {
                    (Some(b), Some(l), Some(r)) => {
                        out.insert(k.clone(), merge_json_three_way(Some(b), l, r));
                    }
                    (None, Some(l), Some(r)) => {
                        out.insert(k.clone(), merge_json_three_way(None, l, r));
                    }
                    (Some(b), Some(l), None) => {
                        // Remote deleted key; keep local only if local modified it.
                        if l != b {
                            out.insert(k.clone(), l.clone());
                        }
                    }
                    (Some(b), None, Some(r)) => {
                        // Local deleted key; keep remote only if remote modified it.
                        if r != b {
                            out.insert(k.clone(), r.clone());
                        }
                    }
                    (None, Some(l), None) => {
                        out.insert(k.clone(), l.clone());
                    }
                    (None, None, Some(r)) => {
                        out.insert(k.clone(), r.clone());
                    }
                    _ => {}
                }
            }
            JsonValue::Object(out)
        }
        (JsonValue::Array(la), JsonValue::Array(ra))
            if (is_id_keyed_array(la) || la.is_empty())
                && (is_id_keyed_array(ra) || ra.is_empty()) =>
        {
            let ba = base.and_then(|v| v.as_array());
            let index_by_id = |arr: &[JsonValue]| -> BTreeMap<String, JsonValue> {
                let mut map = BTreeMap::new();
                for item in arr {
                    if let Some(id) = item
                        .as_object()
                        .and_then(|o| o.get("id"))
                        .and_then(|v| v.as_str())
                    {
                        map.insert(id.to_string(), item.clone());
                    }
                }
                map
            };
            let bmap = ba.map(|a| index_by_id(a)).unwrap_or_default();
            let lmap = index_by_id(la);
            let rmap = index_by_id(ra);

            let mut all_ids: BTreeSet<String> = BTreeSet::new();
            all_ids.extend(bmap.keys().cloned());
            all_ids.extend(lmap.keys().cloned());
            all_ids.extend(rmap.keys().cloned());

            let mut out = Vec::new();
            for id in all_ids {
                match (bmap.get(&id), lmap.get(&id), rmap.get(&id)) {
                    (Some(b), Some(l), Some(r)) => {
                        out.push(merge_json_three_way(Some(b), l, r));
                    }
                    (None, Some(l), Some(r)) => {
                        out.push(merge_json_three_way(None, l, r));
                    }
                    (Some(b), Some(l), None) => {
                        if l != b {
                            out.push(l.clone());
                        }
                    }
                    (Some(b), None, Some(r)) => {
                        if r != b {
                            out.push(r.clone());
                        }
                    }
                    (None, Some(l), None) => out.push(l.clone()),
                    (None, None, Some(r)) => out.push(r.clone()),
                    _ => {}
                }
            }
            JsonValue::Array(out)
        }
        _ => remote.clone(),
    }
}

#[cfg(test)]
mod baseline_merge_tests {
    use super::*;

    #[test]
    fn adding_newline_after_final_line_never_duplicates_line() {
        assert_eq!(
            merge_text_without_baseline("line1\nline2", "line1\nline2\nline3"),
            "line1\nline2\nline3"
        );
        assert_eq!(
            merge_text_three_way("line1", "line1\nline2", "line1\nline2\nline3"),
            "line1\nline2\nline3"
        );
        assert_eq!(
            merge_text_three_way("line1", "line1\nline2", "line1\nline2 edited\nline3"),
            "line1\nline2 edited\nline3"
        );
    }

    #[test]
    fn staggered_single_line_typing_never_duplicates_prefix() {
        assert_eq!(
            merge_text_without_baseline("hello", "hello world"),
            "hello world"
        );
        assert_eq!(
            merge_text_three_way("", "hello", "hello world"),
            "hello world"
        );
    }

    #[test]
    fn disjoint_edits_still_merge_cleanly() {
        let base = "top\nmiddle\nbottom\n";
        let local = "TOP\nmiddle\nbottom\n";
        let remote = "top\nmiddle\nBOTTOM\n";
        assert_eq!(merge_text_three_way(base, local, remote), "TOP\nmiddle\nBOTTOM\n");
    }

    #[test]
    fn three_way_merge_overlapping_hunks_never_duplicate_shared_lines() {
        let base = "line1\n";
        let local = "line1\nfrom A\nfrom B\n";
        let remote = "line1\nfrom A\nfrom A2\n";
        let merged = merge_text_three_way(base, local, remote);
        assert_eq!(merged.matches("from A\n").count(), 1, "from A must not duplicate: {merged:?}");
        assert_eq!(merged.matches("from B\n").count(), 1, "from B must not duplicate: {merged:?}");
        assert_eq!(merged.matches("from A2\n").count(), 1, "from A2 must not duplicate: {merged:?}");

        // Repeated re-merge with stale base must remain idempotent (never re-append B's line).
        let merged_again = merge_text_three_way(base, local, &merged);
        assert_eq!(merged_again, merged, "re-merging with stale base must be idempotent");
    }
}
