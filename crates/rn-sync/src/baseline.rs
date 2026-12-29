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
/// Preserves non-overlapping edits from both sides without resurrecting remote deletions
/// and without silently dropping conflicting edits.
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

    let base_lines = split_lines_keep_ending(base);
    let local_lines = split_lines_keep_ending(local);
    let remote_lines = split_lines_keep_ending(remote);

    let local_hunks = diff_hunks(&base_lines, &local_lines);
    let remote_hunks = diff_hunks(&base_lines, &remote_lines);

    let mut out = String::new();
    let mut b_idx = 0usize;
    let mut li = 0usize;
    let mut ri = 0usize;

    while b_idx < base_lines.len() || li < local_hunks.len() || ri < remote_hunks.len() {
        let next_l = local_hunks.get(li);
        let next_r = remote_hunks.get(ri);

        match (next_l, next_r) {
            (Some(lh), Some(rh)) => {
                // Check if the two hunks overlap in base coordinates.
                let overlap = lh.base_start <= rh.base_end && rh.base_start <= lh.base_end;
                if overlap {
                    let start = lh.base_start.min(rh.base_start);
                    let end = lh.base_end.max(rh.base_end);
                    while b_idx < start {
                        out.push_str(base_lines[b_idx]);
                        b_idx += 1;
                    }
                    // If one overlapping hunk is a prefix/superset of the other (common when
                    // two devices in live collab autosave slightly staggered snapshots), keep
                    // the superset cleanly instead of duplicating shared lines.
                    let rh_contains_lh = lh.replacement.len() <= rh.replacement.len()
                        && rh.replacement.starts_with(&lh.replacement);
                    let lh_contains_rh = rh.replacement.len() <= lh.replacement.len()
                        && lh.replacement.starts_with(&rh.replacement);
                    if rh_contains_lh {
                        for line in &rh.replacement {
                            out.push_str(line);
                        }
                    } else if lh_contains_rh {
                        for line in &lh.replacement {
                            out.push_str(line);
                        }
                    } else {
                        for line in &rh.replacement {
                            out.push_str(line);
                        }
                        if lh.replacement != rh.replacement {
                            for line in &lh.replacement {
                                out.push_str(line);
                            }
                        }
                    }
                    b_idx = end;
                    li += 1;
                    ri += 1;
                } else if lh.base_start < rh.base_start {
                    while b_idx < lh.base_start {
                        out.push_str(base_lines[b_idx]);
                        b_idx += 1;
                    }
                    for line in &lh.replacement {
                        out.push_str(line);
                    }
                    b_idx = lh.base_end;
                    li += 1;
                } else {
                    while b_idx < rh.base_start {
                        out.push_str(base_lines[b_idx]);
                        b_idx += 1;
                    }
                    for line in &rh.replacement {
                        out.push_str(line);
                    }
                    b_idx = rh.base_end;
                    ri += 1;
                }
            }
            (Some(lh), None) => {
                while b_idx < lh.base_start {
                    out.push_str(base_lines[b_idx]);
                    b_idx += 1;
                }
                for line in &lh.replacement {
                    out.push_str(line);
                }
                b_idx = lh.base_end;
                li += 1;
            }
            (None, Some(rh)) => {
                while b_idx < rh.base_start {
                    out.push_str(base_lines[b_idx]);
                    b_idx += 1;
                }
                for line in &rh.replacement {
                    out.push_str(line);
                }
                b_idx = rh.base_end;
                ri += 1;
            }
            (None, None) => {
                while b_idx < base_lines.len() {
                    out.push_str(base_lines[b_idx]);
                    b_idx += 1;
                }
            }
        }
    }

    out
}

/// Deterministic line-level merge when no common baseline is available.
/// Uses the line-level LCS so identical/shared lines appear once instead of
/// concatenating both full documents (`T + T`).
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
    let a = split_lines_keep_ending(first);
    let b = split_lines_keep_ending(second);
    // Guard against huge O(N*M) DP tables: strip common prefix/suffix first.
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

    let mut out = String::with_capacity(first.len().max(second.len()));
    for line in &a[..prefix] {
        out.push_str(line);
    }

    let mid_a = &a[prefix..a.len() - suffix];
    let mid_b = &b[prefix..b.len() - suffix];

    if mid_a.is_empty() {
        for line in mid_b {
            out.push_str(line);
        }
    } else if mid_b.is_empty() {
        for line in mid_a {
            out.push_str(line);
        }
    } else if mid_a.len().saturating_mul(mid_b.len()) <= 400_000 {
        let n = mid_a.len();
        let m = mid_b.len();
        let mut dp = vec![vec![0usize; m + 1]; n + 1];
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                if mid_a[i] == mid_b[j] {
                    dp[i][j] = dp[i + 1][j + 1] + 1;
                } else {
                    dp[i][j] = dp[i + 1][j].max(dp[i][j + 1]);
                }
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < n && j < m {
            if mid_a[i] == mid_b[j] {
                out.push_str(mid_a[i]);
                i += 1;
                j += 1;
            } else if dp[i + 1][j] >= dp[i][j + 1] {
                out.push_str(mid_a[i]);
                i += 1;
            } else {
                out.push_str(mid_b[j]);
                j += 1;
            }
        }
        while i < n {
            out.push_str(mid_a[i]);
            i += 1;
        }
        while j < m {
            out.push_str(mid_b[j]);
            j += 1;
        }
    } else {
        for line in mid_a {
            out.push_str(line);
        }
        for line in mid_b {
            out.push_str(line);
        }
    }

    for line in &a[a.len() - suffix..] {
        out.push_str(line);
    }
    out
}

#[derive(Debug, Clone)]
struct LineHunk<'a> {
    base_start: usize,
    base_end: usize,
    replacement: Vec<&'a str>,
}

fn split_lines_keep_ending(s: &str) -> Vec<&str> {
    if s.is_empty() {
        return Vec::new();
    }
    s.split_inclusive('\n').collect()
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
