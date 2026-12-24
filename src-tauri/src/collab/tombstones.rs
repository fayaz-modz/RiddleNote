use super::types::{
    DeleteTombstoneStatus, DocDeleteAck, DocsSyncLocalState, LocalDeleteTombstone,
};

pub(super) fn path_matches_delete(rel_path: &str, del_path: &str, is_dir: bool) -> bool {
    rel_path == del_path || (is_dir && rel_path.starts_with(&format!("{del_path}/")))
}

fn rel_matches_key(key: &str, share_id: &str, rel_path: &str, is_dir: bool) -> bool {
    let Some((sid, rel)) = key.split_once('|') else {
        return false;
    };
    sid == share_id && path_matches_delete(rel, rel_path, is_dir)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DeleteAckOutcome {
    GcDeleted,
    MarkedRejected,
    Updated,
    NotFound,
}

pub(crate) fn add_local_delete_tombstone(
    sync_state: &mut DocsSyncLocalState,
    share_id: &str,
    rel_path: &str,
    is_dir: bool,
    created_at: u64,
) {
    add_local_delete_tombstone_tracked(
        sync_state,
        "",
        share_id,
        rel_path,
        is_dir,
        created_at,
        Vec::new(),
    );
}

pub(crate) fn add_local_delete_tombstone_tracked(
    sync_state: &mut DocsSyncLocalState,
    op_id: &str,
    share_id: &str,
    rel_path: &str,
    is_dir: bool,
    created_at: u64,
    pending_peers: Vec<String>,
) {
    sync_state
        .local_delete_tombstones
        .retain(|t| !(t.share_id == share_id && t.rel_path == rel_path));
    sync_state.local_delete_tombstones.push(LocalDeleteTombstone {
        op_id: op_id.to_string(),
        share_id: share_id.to_string(),
        rel_path: rel_path.to_string(),
        is_dir,
        created_at,
        pending_peers,
        accepted_peers: Vec::new(),
        rejected_peers: Vec::new(),
        status: DeleteTombstoneStatus::Pending,
    });
    let keys_to_drop: Vec<String> = sync_state
        .published_crdt_hashes
        .keys()
        .chain(sync_state.published_blob_hashes.keys())
        .filter(|k| rel_matches_key(k, share_id, rel_path, is_dir))
        .cloned()
        .collect();
    for k in keys_to_drop {
        sync_state.published_crdt_hashes.remove(&k);
        sync_state.published_blob_hashes.remove(&k);
    }
}

pub(crate) fn add_local_delete_tombstone_acked(
    sync_state: &mut DocsSyncLocalState,
    op_id: &str,
    share_id: &str,
    rel_path: &str,
    is_dir: bool,
    created_at: u64,
) {
    add_local_delete_tombstone_tracked(
        sync_state,
        op_id,
        share_id,
        rel_path,
        is_dir,
        created_at,
        Vec::new(),
    );
    if let Some(t) = sync_state
        .local_delete_tombstones
        .iter_mut()
        .find(|t| t.share_id == share_id && t.rel_path == rel_path)
    {
        t.status = DeleteTombstoneStatus::Acked;
    }
}

pub(crate) fn apply_delete_ack_to_tombstones(
    sync_state: &mut DocsSyncLocalState,
    ack: &DocDeleteAck,
) -> DeleteAckOutcome {
    let idx = sync_state.local_delete_tombstones.iter().position(|t| {
        t.share_id == ack.share_id
            && ((!ack.op_id.is_empty() && t.op_id == ack.op_id) || t.rel_path == ack.rel_path)
    });
    let Some(idx) = idx else {
        return DeleteAckOutcome::NotFound;
    };

    let mut changed = false;
    let outcome = {
        let t = &mut sync_state.local_delete_tombstones[idx];
        let had_pending = t.pending_peers.iter().position(|p| p == &ack.peer_node_id);
        if let Some(pos) = had_pending {
            t.pending_peers.remove(pos);
            changed = true;
        }
        if ack.accepted {
            if !t.accepted_peers.contains(&ack.peer_node_id) {
                t.accepted_peers.push(ack.peer_node_id.clone());
                changed = true;
            }
            t.rejected_peers.retain(|p| p != &ack.peer_node_id);
            if t.pending_peers.is_empty() && t.rejected_peers.is_empty() {
                t.status = DeleteTombstoneStatus::Acked;
                DeleteAckOutcome::GcDeleted
            } else if changed {
                DeleteAckOutcome::Updated
            } else {
                DeleteAckOutcome::NotFound
            }
        } else {
            if !t.rejected_peers.contains(&ack.peer_node_id) {
                t.rejected_peers.push(ack.peer_node_id.clone());
                changed = true;
            }
            t.accepted_peers.retain(|p| p != &ack.peer_node_id);
            if t.status != DeleteTombstoneStatus::Rejected {
                t.status = DeleteTombstoneStatus::Rejected;
                changed = true;
            }
            if changed {
                DeleteAckOutcome::MarkedRejected
            } else {
                DeleteAckOutcome::NotFound
            }
        }
    };

    outcome
}

pub(crate) fn gc_acked_tombstones_when_clean(
    sync_state: &mut DocsSyncLocalState,
    share_id: &str,
    existing_rels: &std::collections::HashSet<String>,
) -> Vec<(String, String)> {
    let mut removed_keys = Vec::new();
    let mut i = 0;
    while i < sync_state.local_delete_tombstones.len() {
        let should_gc = {
            let t = &sync_state.local_delete_tombstones[i];
            t.share_id == share_id
                && t.status == DeleteTombstoneStatus::Acked
                && !existing_rels
                    .iter()
                    .any(|rel| path_matches_delete(rel, &t.rel_path, t.is_dir))
        };
        if should_gc {
            let removed = sync_state.local_delete_tombstones.remove(i);
            if !removed.op_id.is_empty() {
                sync_state.seen_delete_ids.retain(|id| id != &removed.op_id);
            }
            removed_keys.push((removed.share_id, removed.rel_path));
        } else {
            i += 1;
        }
    }
    removed_keys
}

pub(crate) fn gc_tombstones_for_removed_peers(
    sync_state: &mut DocsSyncLocalState,
    share_id: &str,
    valid_peers: &[String],
) -> Vec<(String, String)> {
    let mut removed_keys = Vec::new();
    let mut i = 0;
    while i < sync_state.local_delete_tombstones.len() {
        let t = &mut sync_state.local_delete_tombstones[i];
        if t.share_id != share_id || t.status != DeleteTombstoneStatus::Pending || t.op_id.is_empty() {
            i += 1;
            continue;
        }
        t.pending_peers.retain(|p| valid_peers.contains(p));
        if t.pending_peers.is_empty() && t.rejected_peers.is_empty() {
            let removed = sync_state.local_delete_tombstones.remove(i);
            if !removed.op_id.is_empty() {
                sync_state.seen_delete_ids.retain(|id| id != &removed.op_id);
            }
            removed_keys.push((removed.share_id, removed.rel_path));
        } else {
            i += 1;
        }
    }
    removed_keys
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delete_ack_gc_when_all_peers_accept() {
        let mut st = DocsSyncLocalState::default();
        st.seen_delete_ids.push("del-1".to_string());
        add_local_delete_tombstone_tracked(
            &mut st,
            "del-1",
            "s1",
            "note.md",
            false,
            100,
            vec!["peer-b".to_string(), "peer-c".to_string()],
        );

        let ack_b = DocDeleteAck {
            op_id: "del-1".to_string(),
            share_id: "s1".to_string(),
            rel_path: "note.md".to_string(),
            is_dir: false,
            peer_node_id: "peer-b".to_string(),
            peer_name: "B".to_string(),
            peer_avatar_id: String::new(),
            accepted: true,
            created_at: 101,
        };
        assert_eq!(apply_delete_ack_to_tombstones(&mut st, &ack_b), DeleteAckOutcome::Updated);
        assert_eq!(st.local_delete_tombstones.len(), 1);
        assert_eq!(st.local_delete_tombstones[0].pending_peers, vec!["peer-c".to_string()]);

        let ack_c = DocDeleteAck {
            peer_node_id: "peer-c".to_string(),
            ..ack_b
        };
        assert_eq!(apply_delete_ack_to_tombstones(&mut st, &ack_c), DeleteAckOutcome::GcDeleted);
        assert_eq!(st.local_delete_tombstones.len(), 1);
        assert_eq!(st.local_delete_tombstones[0].status, DeleteTombstoneStatus::Acked);
        assert!(st.seen_delete_ids.contains(&"del-1".to_string()));

        // While stale entries remain in the replica, tombstone must stay alive.
        let mut remaining = std::collections::HashSet::new();
        remaining.insert("note.md".to_string());
        assert!(gc_acked_tombstones_when_clean(&mut st, "s1", &remaining).is_empty());
        assert_eq!(st.local_delete_tombstones.len(), 1);

        // Once all entries for the path are gone, GC removes tombstone and seen id.
        remaining.clear();
        let removed = gc_acked_tombstones_when_clean(&mut st, "s1", &remaining);
        assert_eq!(removed, vec![("s1".to_string(), "note.md".to_string())]);
        assert!(st.local_delete_tombstones.is_empty());
        assert!(!st.seen_delete_ids.contains(&"del-1".to_string()));
    }

    #[test]
    fn delete_ack_reject_marks_tombstone_rejected() {
        let mut st = DocsSyncLocalState::default();
        add_local_delete_tombstone_tracked(
            &mut st,
            "del-2",
            "s1",
            "keep.md",
            false,
            100,
            vec!["peer-b".to_string()],
        );
        let ack_b = DocDeleteAck {
            op_id: "del-2".to_string(),
            share_id: "s1".to_string(),
            rel_path: "keep.md".to_string(),
            is_dir: false,
            peer_node_id: "peer-b".to_string(),
            peer_name: "B".to_string(),
            peer_avatar_id: String::new(),
            accepted: false,
            created_at: 102,
        };
        assert_eq!(
            apply_delete_ack_to_tombstones(&mut st, &ack_b),
            DeleteAckOutcome::MarkedRejected
        );
        assert_eq!(st.local_delete_tombstones.len(), 1);
        assert_eq!(st.local_delete_tombstones[0].status, DeleteTombstoneStatus::Rejected);
        assert_eq!(st.local_delete_tombstones[0].rejected_peers, vec!["peer-b".to_string()]);
    }

    #[test]
    fn removed_peer_gcs_pending_tombstone() {
        let mut st = DocsSyncLocalState::default();
        add_local_delete_tombstone_tracked(
            &mut st,
            "del-3",
            "s1",
            "old.md",
            false,
            100,
            vec!["peer-gone".to_string()],
        );
        let removed = gc_tombstones_for_removed_peers(&mut st, "s1", &[]);
        assert_eq!(removed, vec![("s1".to_string(), "old.md".to_string())]);
        assert!(st.local_delete_tombstones.is_empty());
    }
}
