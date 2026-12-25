use std::collections::{HashMap, HashSet};

use crate::paths::{casefold_key, deterministic_conflict_file_id, deterministic_conflict_name};
use crate::types::{CausalOrder, Entry, FileId, RemoteEntry, VersionVector};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Side {
    Local,
    Remote,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContentResolution {
    NoChange,
    TakeRemote,
    KeepLocal,
    MergeCrdt,
    /// Binary concurrent edit: winner stays at canonical path; loser becomes one
    /// deterministic `.sync-conflict-...` copy with a deterministic `file_id`.
    BinaryConflict {
        winner: Side,
        conflict_file_id: FileId,
        conflict_name: String,
    },
    /// Concurrent edit vs delete: edit always wins and is flagged for user visibility.
    EditBeatsDelete {
        winner: Side,
    },
    /// Remote delete arrived and requires user approval before applying locally.
    DeleteNeedsApproval,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocationResolution {
    NoChange,
    TakeRemote,
    KeepLocal,
    /// Concurrent rename: deterministic tie-break picks the same winner on every device.
    ConcurrentRenameWinner {
        winner: Side,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairResolution {
    pub location: LocationResolution,
    pub content: ContentResolution,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathClashResolution {
    /// Two newly created files at the same path have identical content -> unify under smaller `file_id`.
    UnifyIdentical {
        canonical_file_id: FileId,
        dropped_file_id: FileId,
    },
    /// Different content (or case/Unicode clash) -> deterministically suffix the loser.
    SuffixLoser {
        winner_file_id: FileId,
        loser_file_id: FileId,
        loser_new_name: String,
    },
}

/// Resolve a local `Entry` against a `RemoteEntry` with the same `file_id`.
/// Pure and deterministic: every replica given the same pair produces the exact same decision.
pub fn resolve_entry_pair(
    local: &Entry,
    remote: &RemoteEntry,
    require_delete_approval: bool,
) -> PairResolution {
    // 1. Location vector resolution (independent from content vector -> rename + edit both apply!).
    let location = match local.loc_vv.compare(&remote.loc_vv) {
        CausalOrder::Equal | CausalOrder::After => LocationResolution::KeepLocal,
        CausalOrder::Before => LocationResolution::TakeRemote,
        CausalOrder::Concurrent => {
            if local.parent_id == remote.parent_id && local.name == remote.name {
                LocationResolution::NoChange
            } else {
                // Deterministic tie-break: newer mtime, then higher last_writer, then rel_path.
                let local_key = (local.mtime_ns, local.last_writer.as_str(), local.rel_path.as_str());
                let remote_key = (
                    remote.mtime_ns,
                    remote.last_writer.as_str(),
                    remote.rel_path.as_str(),
                );
                let winner = if local_key >= remote_key {
                    Side::Local
                } else {
                    Side::Remote
                };
                LocationResolution::ConcurrentRenameWinner { winner }
            }
        }
    };

    // 2. Content vector resolution.
    let content = match local.content_vv.compare(&remote.content_vv) {
        CausalOrder::Equal => ContentResolution::NoChange,
        CausalOrder::After => ContentResolution::KeepLocal,
        CausalOrder::Before => {
            if remote.deleted && !local.deleted && require_delete_approval {
                ContentResolution::DeleteNeedsApproval
            } else {
                ContentResolution::TakeRemote
            }
        }
        CausalOrder::Concurrent => {
            match (local.deleted, remote.deleted) {
                (true, true) => ContentResolution::NoChange,
                (false, true) => ContentResolution::EditBeatsDelete { winner: Side::Local },
                (true, false) => ContentResolution::EditBeatsDelete {
                    winner: Side::Remote,
                },
                (false, false) => {
                    if local.hash == remote.hash {
                        ContentResolution::NoChange
                    } else if local.kind.is_crdt() && remote.kind.is_crdt() {
                        ContentResolution::MergeCrdt
                    } else {
                        // Binary concurrent edit: newer mtime wins, tie-break by last_writer replica ID.
                        let local_wins =
                            (local.mtime_ns, local.last_writer.as_str())
                                >= (remote.mtime_ns, remote.last_writer.as_str());
                        if local_wins {
                            ContentResolution::BinaryConflict {
                                winner: Side::Local,
                                conflict_file_id: deterministic_conflict_file_id(
                                    &local.file_id,
                                    &remote.last_writer,
                                    &remote.hash,
                                ),
                                conflict_name: deterministic_conflict_name(
                                    &remote.name,
                                    &remote.last_writer,
                                    remote.mtime_ns / 1_000_000_000,
                                ),
                            }
                        } else {
                            ContentResolution::BinaryConflict {
                                winner: Side::Remote,
                                conflict_file_id: deterministic_conflict_file_id(
                                    &local.file_id,
                                    &local.last_writer,
                                    &local.hash,
                                ),
                                conflict_name: deterministic_conflict_name(
                                    &local.name,
                                    &local.last_writer,
                                    local.mtime_ns / 1_000_000_000,
                                ),
                            }
                        }
                    }
                }
            }
        }
    };

    PairResolution { location, content }
}

/// Resolve two distinct `file_id`s competing for the same path (exact, case-insensitive,
/// or Unicode NFC/NFD clash).
pub fn resolve_path_clash(a: &Entry, b: &Entry) -> Option<PathClashResolution> {
    if casefold_key(&a.rel_path) != casefold_key(&b.rel_path) {
        return None;
    }
    if a.rel_path == b.rel_path && a.hash == b.hash && !a.hash.is_empty() {
        let (canonical, dropped) = if a.file_id <= b.file_id {
            (a.file_id.clone(), b.file_id.clone())
        } else {
            (b.file_id.clone(), a.file_id.clone())
        };
        return Some(PathClashResolution::UnifyIdentical {
            canonical_file_id: canonical,
            dropped_file_id: dropped,
        });
    }

    let a_wins = (a.mtime_ns, a.last_writer.as_str(), a.file_id.as_str())
        >= (b.mtime_ns, b.last_writer.as_str(), b.file_id.as_str());
    let (winner, loser) = if a_wins { (a, b) } else { (b, a) };
    let loser_new_name = deterministic_conflict_name(
        &loser.name,
        &loser.last_writer,
        loser.mtime_ns / 1_000_000_000,
    );
    Some(PathClashResolution::SuffixLoser {
        winner_file_id: winner.file_id.clone(),
        loser_file_id: loser.file_id.clone(),
        loser_new_name,
    })
}

/// Detect folder-move cycles (`parent_id` graph cycles) and return the deterministic
/// losing folder `file_id` whose move must be reverted to break each cycle.
pub fn find_cycle_losers(folders: &[Entry]) -> Vec<FileId> {
    let by_id: HashMap<&str, &Entry> = folders.iter().map(|e| (e.file_id.as_str(), e)).collect();
    let mut visited_global: HashSet<&str> = HashSet::new();
    let mut losers: Vec<FileId> = Vec::new();

    for f in folders {
        if visited_global.contains(f.file_id.as_str()) {
            continue;
        }
        let mut path_idx: HashMap<&str, usize> = HashMap::new();
        let mut chain: Vec<&Entry> = Vec::new();
        let mut cur: Option<&Entry> = Some(f);

        while let Some(node) = cur {
            if let Some(&start) = path_idx.get(node.file_id.as_str()) {
                // Found a cycle in `chain[start..]`.
                // Deterministically revert the node with the smallest `(mtime_ns, last_writer, file_id)`.
                if let Some(loser) = chain[start..].iter().min_by(|a, b| {
                    (a.mtime_ns, a.last_writer.as_str(), a.file_id.as_str())
                        .cmp(&(b.mtime_ns, b.last_writer.as_str(), b.file_id.as_str()))
                }) {
                    if !losers.contains(&loser.file_id) {
                        losers.push(loser.file_id.clone());
                    }
                }
                break;
            }
            if visited_global.contains(node.file_id.as_str()) {
                break;
            }
            path_idx.insert(node.file_id.as_str(), chain.len());
            chain.push(node);
            cur = if node.parent_id.is_empty() {
                None
            } else {
                by_id.get(node.parent_id.as_str()).copied()
            };
        }

        for node in chain {
            visited_global.insert(node.file_id.as_str());
        }
    }

    losers.sort();
    losers
}

/// Build the restored `content_vv` when a receiver rejects an incoming delete:
/// merges remote's delete vector and increments `local_replica_id` so every peer
/// observes a strictly newer live version and stops re-proposing the delete.
pub fn reject_delete_version(
    local_content_vv: &VersionVector,
    remote_delete_vv: &VersionVector,
    local_replica_id: &str,
) -> VersionVector {
    let mut next = local_content_vv.clone();
    next.merge(remote_delete_vv);
    next.increment(local_replica_id);
    next
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::FileKind;

    fn mk_local(
        id: &str,
        parent: &str,
        name: &str,
        kind: FileKind,
        hash: &str,
        mtime: i64,
        writer: &str,
        loc: &[(&str, u64)],
        content: &[(&str, u64)],
        deleted: bool,
    ) -> Entry {
        let mut loc_vv = VersionVector::new();
        for &(k, v) in loc {
            loc_vv.0.insert(k.to_string(), v);
        }
        let mut content_vv = VersionVector::new();
        for &(k, v) in content {
            content_vv.0.insert(k.to_string(), v);
        }
        Entry {
            file_id: id.to_string(),
            parent_id: parent.to_string(),
            name: name.to_string(),
            rel_path: if parent.is_empty() {
                name.to_string()
            } else {
                format!("{parent}/{name}")
            },
            kind,
            hash: hash.to_string(),
            size: 10,
            mtime_ns: mtime,
            inode: Some(1),
            loc_vv,
            content_vv,
            deleted,
            local_seq: 1,
            generation: 1,
            last_writer: writer.to_string(),
        }
    }

    fn mk_remote(e: Entry, peer: &str) -> RemoteEntry {
        RemoteEntry {
            peer_id: peer.to_string(),
            file_id: e.file_id,
            parent_id: e.parent_id,
            name: e.name,
            rel_path: e.rel_path,
            kind: e.kind,
            hash: e.hash,
            size: e.size,
            mtime_ns: e.mtime_ns,
            loc_vv: e.loc_vv,
            content_vv: e.content_vv,
            deleted: e.deleted,
            peer_seq: 1,
            last_writer: e.last_writer,
        }
    }

    #[test]
    fn convergence_matrix_all_9_conflict_cases() {
        // 1. Rename + Edit -> both apply independently.
        let loc_edited = mk_local(
            "f1", "", "old.md", FileKind::CrdtText, "h2", 200, "A",
            &[("A", 1)], &[("A", 2)], false,
        );
        let rem_renamed = mk_remote(
            mk_local(
                "f1", "", "new.md", FileKind::CrdtText, "h1", 200, "B",
                &[("A", 1), ("B", 1)], &[("A", 1)], false,
            ),
            "B",
        );
        let r1 = resolve_entry_pair(&loc_edited, &rem_renamed, true);
        assert_eq!(r1.location, LocationResolution::TakeRemote);
        assert_eq!(r1.content, ContentResolution::KeepLocal);

        // 2. Two concurrent CRDT edits -> MergeCrdt.
        let c_a = mk_local("f2", "", "n.md", FileKind::CrdtText, "ha", 100, "A", &[("A", 1)], &[("A", 2)], false);
        let c_b = mk_remote(mk_local("f2", "", "n.md", FileKind::CrdtText, "hb", 120, "B", &[("A", 1)], &[("A", 1), ("B", 1)], false), "B");
        assert_eq!(resolve_entry_pair(&c_a, &c_b, true).content, ContentResolution::MergeCrdt);

        // 3. Two concurrent binary edits -> newer mtime wins, deterministic conflict FileId.
        let bin_a = mk_local("f3", "", "img.png", FileKind::File, "ha", 100_000_000_000, "A", &[("A", 1)], &[("A", 2)], false);
        let bin_b = mk_remote(mk_local("f3", "", "img.png", FileKind::File, "hb", 200_000_000_000, "B", &[("A", 1)], &[("A", 1), ("B", 1)], false), "B");
        let r3 = resolve_entry_pair(&bin_a, &bin_b, true);
        assert!(matches!(
            r3.content,
            ContentResolution::BinaryConflict { winner: Side::Remote, .. }
        ));

        // 4. Delete vs Edit -> Edit wins.
        let del_a = mk_local("f4", "", "n.md", FileKind::CrdtText, "", 300, "A", &[("A", 1)], &[("A", 2)], true);
        let ed_b = mk_remote(mk_local("f4", "", "n.md", FileKind::CrdtText, "hb", 250, "B", &[("A", 1)], &[("A", 1), ("B", 1)], false), "B");
        assert_eq!(
            resolve_entry_pair(&del_a, &ed_b, true).content,
            ContentResolution::EditBeatsDelete { winner: Side::Remote }
        );

        // 5. Two concurrent renames -> deterministic winner.
        let rn_a = mk_local("f5", "", "a.md", FileKind::CrdtText, "h1", 100, "A", &[("A", 2)], &[("A", 1)], false);
        let rn_b = mk_remote(mk_local("f5", "", "b.md", FileKind::CrdtText, "h1", 200, "B", &[("A", 1), ("B", 1)], &[("A", 1)], false), "B");
        assert_eq!(
            resolve_entry_pair(&rn_a, &rn_b, true).location,
            LocationResolution::ConcurrentRenameWinner { winner: Side::Remote }
        );

        // 6. Two new files at same path -> identical content unifies; differing content suffixes loser.
        let n_a = mk_local("id-1", "", "same.md", FileKind::CrdtText, "samehash", 100, "A", &[("A", 1)], &[("A", 1)], false);
        let n_b = mk_local("id-2", "", "same.md", FileKind::CrdtText, "samehash", 200, "B", &[("B", 1)], &[("B", 1)], false);
        assert_eq!(
            resolve_path_clash(&n_a, &n_b),
            Some(PathClashResolution::UnifyIdentical {
                canonical_file_id: "id-1".to_string(),
                dropped_file_id: "id-2".to_string(),
            })
        );

        // 7. Folder move cycle -> deterministic loser reverted.
        let dir_a = mk_local("dir-a", "dir-b", "A", FileKind::Dir, "", 100, "A", &[("A", 2)], &[("A", 1)], false);
        let dir_b = mk_local("dir-b", "dir-a", "B", FileKind::Dir, "", 200, "B", &[("B", 2)], &[("B", 1)], false);
        assert_eq!(find_cycle_losers(&[dir_a, dir_b]), vec!["dir-a".to_string()]);

        // 8. Case / Unicode clash -> suffix loser.
        let u_a = mk_local("u1", "", "Caf\u{00e9}.md", FileKind::CrdtText, "h1", 100_000_000_000, "A", &[("A", 1)], &[("A", 1)], false);
        let u_b = mk_local("u2", "", "cafe\u{0301}.md", FileKind::CrdtText, "h2", 200_000_000_000, "B", &[("B", 1)], &[("B", 1)], false);
        assert!(matches!(
            resolve_path_clash(&u_a, &u_b),
            Some(PathClashResolution::SuffixLoser { winner_file_id, loser_file_id, .. })
            if winner_file_id == "u2" && loser_file_id == "u1"
        ));

        // 9. Delete needing approval + reject publishes strictly newer version.
        let live_local = mk_local("f9", "", "keep.md", FileKind::CrdtText, "h1", 100, "A", &[("A", 1)], &[("A", 1)], false);
        let del_remote = mk_remote(mk_local("f9", "", "keep.md", FileKind::CrdtText, "", 200, "B", &[("A", 1)], &[("A", 1), ("B", 1)], true), "B");
        assert_eq!(
            resolve_entry_pair(&live_local, &del_remote, true).content,
            ContentResolution::DeleteNeedsApproval
        );
        let restored_vv = reject_delete_version(&live_local.content_vv, &del_remote.content_vv, "A");
        assert_eq!(restored_vv.compare(&del_remote.content_vv), CausalOrder::After);
    }
}
