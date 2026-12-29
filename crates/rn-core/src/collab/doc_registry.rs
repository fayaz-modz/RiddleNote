use std::collections::HashMap;

use super::crdt::{apply_text_diff, apply_updates, doc_full_state, doc_text, new_device_doc};
use yrs::{ReadTxn, Transact};
use super::paths::path_matches_delete;

pub type DocKey = (String, String, String);

struct DocEntry {
    doc: yrs::Doc,
    dirty: bool,
    remote_only: bool,
    last_disk_hash: Option<String>,
    last_disk_text: Option<String>,
    last_flush_at: u64,
}

#[derive(Default)]
pub(crate) struct CrdtDocRegistry {
    entries: HashMap<DocKey, DocEntry>,
}

impl CrdtDocRegistry {
    fn entry_mut(&mut self, key: &DocKey, local_node_id: &str) -> &mut DocEntry {
        self.entries.entry(key.clone()).or_insert_with(|| DocEntry {
            doc: new_device_doc(local_node_id, &key.1, &key.2),
            dirty: false,
            remote_only: false,
            last_disk_hash: None,
            last_disk_text: None,
            last_flush_at: 0,
        })
    }

    pub fn open_or_create(&mut self, key: &DocKey, local_node_id: &str) -> yrs::Doc {
        self.entry_mut(key, local_node_id).doc.clone()
    }

    pub fn get(&self, key: &DocKey) -> Option<yrs::Doc> {
        self.entries.get(key).map(|e| e.doc.clone())
    }

    pub fn has(&self, key: &DocKey) -> bool {
        self.entries.contains_key(key)
    }

    pub fn remove(&mut self, key: &DocKey) -> bool {
        self.entries.remove(key).is_some()
    }

    pub fn replace_doc(&mut self, key: &DocKey, local_node_id: &str, new_doc: yrs::Doc) {
        let entry = self.entry_mut(key, local_node_id);
        entry.doc = new_doc;
        entry.dirty = false;
        entry.remote_only = false;
    }

    pub fn is_dirty(&self, key: &DocKey) -> bool {
        self.entries.get(key).map(|e| e.dirty).unwrap_or(false)
    }

    pub fn is_remote_only(&self, key: &DocKey) -> bool {
        self.entries.get(key).map(|e| e.remote_only).unwrap_or(false)
    }

    pub fn mark_dirty(&mut self, key: &DocKey, local_node_id: &str) {
        let entry = self.entry_mut(key, local_node_id);
        entry.dirty = true;
        entry.remote_only = false;
    }

    pub fn apply_local_updates(
        &mut self,
        key: &DocKey,
        local_node_id: &str,
        updates: &[Vec<u8>],
    ) -> (bool, Vec<u8>, String) {
        let entry = self.entry_mut(key, local_node_id);
        let res = apply_updates(&entry.doc, updates);
        // Only mark dirty when the update actually introduces new state so
        // reconnect resyncs and no-op echoes never trigger "1 up" pushes.
        if res.0 {
            entry.dirty = true;
            entry.remote_only = false;
        }
        res
    }

    /// Apply remote peer updates without marking `dirty`: the authoring peer
    /// publishes its own checkpoint to `iroh-docs`, preventing `"1 up"` echo loops.
    pub fn apply_remote_updates(
        &mut self,
        key: &DocKey,
        local_node_id: &str,
        updates: &[Vec<u8>],
    ) -> (bool, Vec<u8>, String) {
        let is_new = !self.entries.contains_key(key);
        let entry = self.entry_mut(key, local_node_id);

        // Guard against disjoint full-state seed collisions (e.g. a peer restarted,
        // re-seeded from disk with a new content-hashed clientID, and broadcast its
        // full Yjs state). Blindly applying disjoint Yrs origins concatenates both
        // documents into duplicated text; instead merge at the logical-line level
        // and emit a clean minimal delta on the canonical doc.
        let before_sv = entry.doc.transact().state_vector();
        if !before_sv.is_empty() && !updates.is_empty() {
            let before_text = doc_text(&entry.doc);
            if !before_text.is_empty() {
                let probe = yrs::Doc::new();
                apply_updates(&probe, updates);
                let probe_sv = probe.transact().state_vector();
                let shares_origin = probe_sv.iter().any(|(cid, _)| before_sv.get(cid) > 0);
                if !shares_origin {
                    let probe_text = doc_text(&probe);
                    let looks_like_full_seed = !probe_text.is_empty()
                        && (probe_text == before_text
                            || probe_text.contains(&before_text)
                            || before_text.contains(&probe_text)
                            || (probe_text.len() >= 4
                                && probe_text
                                    .lines()
                                    .any(|l| !l.trim().is_empty() && before_text.lines().any(|bl| bl == l))));
                    if looks_like_full_seed {
                        let merged =
                            rn_sync::baseline::merge_text_without_baseline(&before_text, &probe_text);
                        if merged == before_text {
                            return (false, Vec::new(), before_text);
                        }
                        let changed = apply_text_diff(&entry.doc, &merged);
                        let delta = if changed {
                            entry.doc.transact().encode_state_as_update_v1(&before_sv)
                        } else {
                            Vec::new()
                        };
                        return (changed, delta, merged);
                    }
                }
            }
        }

        let res = apply_updates(&entry.doc, updates);
        if is_new && res.0 {
            entry.remote_only = true;
        }
        res
    }

    pub fn last_disk_hash(&self, key: &DocKey) -> Option<String> {
        self.entries.get(key).and_then(|e| e.last_disk_hash.clone())
    }

    pub fn ack_disk_hash(&mut self, key: &DocKey, local_node_id: &str, hash: String) {
        self.entry_mut(key, local_node_id).last_disk_hash = Some(hash);
    }

    /// Last synced disk text snapshot (three-way merge base). Kept in sync
    /// with `last_disk_hash` by `ack_disk_snapshot`.
    pub fn last_disk_text(&self, key: &DocKey) -> Option<String> {
        self.entries.get(key).and_then(|e| e.last_disk_text.clone())
    }

    pub fn ack_disk_snapshot(&mut self, key: &DocKey, local_node_id: &str, text: &str) {
        let entry = self.entry_mut(key, local_node_id);
        entry.last_disk_hash = Some(blake3::hash(text.as_bytes()).to_hex().to_string());
        entry.last_disk_text = Some(text.to_string());
    }

    pub fn clear_share_hashes(&mut self, vault_path: &str, share_id: &str) {
        for (k, entry) in self.entries.iter_mut() {
            if k.0 == vault_path && k.1 == share_id {
                entry.last_disk_hash = None;
                entry.last_disk_text = None;
            }
        }
    }

    pub fn claim_due_flushes<F>(&mut self, now: u64, interval_for: F) -> Vec<(DocKey, yrs::Doc)>
    where
        F: Fn(&DocKey) -> u64,
    {
        let mut ready = Vec::new();
        for (key, entry) in self.entries.iter_mut() {
            if !entry.dirty {
                continue;
            }
            let interval = interval_for(key);
            if now.saturating_sub(entry.last_flush_at) < interval {
                continue;
            }
            entry.dirty = false;
            entry.last_flush_at = now;
            ready.push((key.clone(), entry.doc.clone()));
        }
        ready
    }

    pub fn move_paths(
        &mut self,
        vault_path: &str,
        share_id: &str,
        old_rel: &str,
        new_rel: &str,
        is_dir: bool,
    ) {
        let prefix = format!("{old_rel}/");
        let map_rel = |rel: &str| -> Option<String> {
            if rel == old_rel {
                Some(new_rel.to_string())
            } else if is_dir {
                rel.strip_prefix(&prefix)
                    .map(|rest| format!("{new_rel}/{rest}"))
            } else {
                None
            }
        };
        let keys: Vec<DocKey> = self
            .entries
            .keys()
            .filter(|k| k.0 == vault_path && k.1 == share_id && map_rel(&k.2).is_some())
            .cloned()
            .collect();
        for key in keys {
            if let Some(new_r) = map_rel(&key.2) {
                if let Some(entry) = self.entries.remove(&key) {
                    self.entries.insert((key.0, key.1, new_r), entry);
                }
            }
        }
    }

    pub fn forget_paths(&mut self, vault_path: &str, share_id: &str, rel_path: &str, is_dir: bool) {
        self.entries.retain(|k, _| {
            !(k.0 == vault_path && k.1 == share_id && path_matches_delete(&k.2, rel_path, is_dir))
        });
    }

    pub fn stats(&self) -> (usize, usize, usize, usize, String) {
        let docs_count = self.entries.len();
        let mut dirty_count = 0usize;
        let mut total_bytes = 0usize;
        let mut largest_bytes = 0usize;
        let mut largest_key = String::new();
        for (k, entry) in &self.entries {
            if entry.dirty {
                dirty_count += 1;
            }
            let sz = doc_full_state(&entry.doc).len();
            total_bytes += sz;
            if sz > largest_bytes {
                largest_bytes = sz;
                largest_key = k.2.clone();
            }
        }
        (dirty_count, docs_count, total_bytes, largest_bytes, largest_key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collab::crdt::{apply_text_diff, doc_full_state, seed_doc_if_empty};

    #[test]
    fn remote_updates_never_mark_dirty_and_rename_moves_all_state() {
        let mut reg = CrdtDocRegistry::default();
        let key = ("v".to_string(), "s".to_string(), "old.md".to_string());

        let peer = new_device_doc("peer-1", "s", "old.md");
        assert!(seed_doc_if_empty(&peer, "s", "old.md", "hello"));
        let (changed, _, _) = reg.apply_remote_updates(&key, "me", &[doc_full_state(&peer)]);
        assert!(changed);
        assert!(!reg.is_dirty(&key), "remote update must never mark dirty");
        assert!(reg.is_remote_only(&key), "first remote update must mark remote_only");

        reg.ack_disk_hash(&key, "me", "h1".to_string());
        assert_eq!(reg.last_disk_hash(&key).as_deref(), Some("h1"));

        // Re-applying an already-known state (e.g. reconnect resync) must NOT mark dirty.
        let (noop_changed, _, _) =
            reg.apply_local_updates(&key, "me", &[doc_full_state(&peer)]);
        assert!(!noop_changed);
        assert!(!reg.is_dirty(&key), "no-op local resync must not mark dirty");

        let local_author = new_device_doc("me-js", "s", "old.md");
        apply_updates(&local_author, &[doc_full_state(&peer)]);
        assert!(apply_text_diff(&local_author, "hello world"));
        let (local_changed, _, _) =
            reg.apply_local_updates(&key, "me", &[doc_full_state(&local_author)]);
        assert!(local_changed);
        assert!(reg.is_dirty(&key));
        assert!(!reg.is_remote_only(&key));
        let due = reg.claim_due_flushes(100, |_| 15);
        assert_eq!(due.len(), 1);
        assert!(!reg.is_dirty(&key));

        // Renaming preserves doc, disk hash, and flush timestamp together.
        reg.move_paths("v", "s", "old.md", "new.md", false);
        let new_key = ("v".to_string(), "s".to_string(), "new.md".to_string());
        assert!(!reg.has(&key));
        assert!(reg.has(&new_key));
        assert_eq!(reg.last_disk_hash(&new_key).as_deref(), Some("h1"));

        reg.mark_dirty(&new_key, "me");
        assert!(
            reg.claim_due_flushes(105, |_| 15).is_empty(),
            "last_flush_at must survive rename"
        );
        assert_eq!(reg.claim_due_flushes(120, |_| 15).len(), 1);

        reg.forget_paths("v", "s", "new.md", false);
        assert!(!reg.has(&new_key));
    }

    #[test]
    fn disjoint_seed_resync_after_peer_restart_never_duplicates_lines() {
        let mut reg_a = CrdtDocRegistry::default();
        let key = ("v".to_string(), "s".to_string(), "note.md".to_string());

        // Peer A starts with "line1", edits to add "from A", then gets B's "from B".
        let doc_a = reg_a.open_or_create(&key, "peer-a");
        assert!(seed_doc_if_empty(&doc_a, "s", "note.md", "line1"));
        assert!(apply_text_diff(&doc_a, "line1\nfrom A\nfrom B"));
        assert_eq!(doc_text(&doc_a), "line1\nfrom A\nfrom B");

        // Simulate Peer B restarting 3 times: each restart loses in-memory Yrs history,
        // re-seeds a fresh Doc from disk with a new content-hashed clientID, and broadcasts
        // its full state to Peer A.
        for restart_round in 0..3 {
            let b_disk = if restart_round < 2 {
                "line1\nfrom A\nfrom B"
            } else {
                "line1\nfrom A\nfrom B\nfrom B2"
            };
            let b_fresh = new_device_doc(&format!("peer-b-boot-{restart_round}"), "s", "note.md");
            assert!(seed_doc_if_empty(&b_fresh, "s", "note.md", b_disk));
            let (_, _, merged_text) =
                reg_a.apply_remote_updates(&key, "peer-a", &[doc_full_state(&b_fresh)]);
            assert_eq!(
                merged_text.matches("from B").count(),
                if restart_round < 2 { 1 } else { 2 }, // "from B" + "from B2"
                "restart round {restart_round} must not duplicate B's line: {merged_text:?}"
            );
            assert_eq!(merged_text.matches("line1").count(), 1);
            assert_eq!(merged_text.matches("from A").count(), 1);
        }
        assert_eq!(doc_text(&reg_a.get(&key).unwrap()), "line1\nfrom A\nfrom B\nfrom B2");
    }
}
