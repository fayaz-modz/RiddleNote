use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::paths::{is_ignored_temp_or_backup, validate_rel_path};
use crate::types::{Entry, FileId, FileKind, RemoteEntry, ReplicaId, VersionVector};
use crate::{SyncError, SyncResult};

/// Custom ALPN for RiddleNote v2 direct QUIC sync (replaces `iroh-docs`).
pub const SYNC_V2_ALPN: &[u8] = b"riddlenote/sync/2";
pub const SYNC_V2_PROTOCOL_VERSION: u32 = 2;

/// Deterministic single-connection tie-break per peer pair:
/// only the peer with the lexicographically smaller endpoint ID dials.
pub fn should_initiate_connection(local_endpoint_id: &str, remote_endpoint_id: &str) -> bool {
    local_endpoint_id < remote_endpoint_id
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PeerRole {
    Owner,
    Editor,
    ReadOnly,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexAnnouncement {
    pub file_id: FileId,
    pub parent_id: FileId,
    pub name: String,
    pub rel_path: String,
    pub kind: FileKind,
    pub hash: String,
    pub size: u64,
    pub mtime_ns: i64,
    pub loc_vv: VersionVector,
    pub content_vv: VersionVector,
    pub deleted: bool,
    pub seq: u64,
    pub last_writer: ReplicaId,
    /// Optional inline CRDT state bytes for small CRDT updates.
    #[serde(default)]
    pub crdt_state: Option<Vec<u8>>,
}

impl IndexAnnouncement {
    pub fn from_entry(e: &Entry, crdt_state: Option<Vec<u8>>) -> Self {
        Self {
            file_id: e.file_id.clone(),
            parent_id: e.parent_id.clone(),
            name: e.name.clone(),
            rel_path: e.rel_path.clone(),
            kind: e.kind,
            hash: e.hash.clone(),
            size: e.size,
            mtime_ns: e.mtime_ns,
            loc_vv: e.loc_vv.clone(),
            content_vv: e.content_vv.clone(),
            deleted: e.deleted,
            seq: e.local_seq,
            last_writer: e.last_writer.clone(),
            crdt_state,
        }
    }

    pub fn to_remote_entry(&self, peer_id: &str) -> RemoteEntry {
        RemoteEntry {
            peer_id: peer_id.to_string(),
            file_id: self.file_id.clone(),
            parent_id: self.parent_id.clone(),
            name: self.name.clone(),
            rel_path: self.rel_path.clone(),
            kind: self.kind,
            hash: self.hash.clone(),
            size: self.size,
            mtime_ns: self.mtime_ns,
            loc_vv: self.loc_vv.clone(),
            content_vv: self.content_vv.clone(),
            deleted: self.deleted,
            peer_seq: self.seq,
            last_writer: self.last_writer.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum DbDeltaPayload {
    /// Incremental op bundles exported by `Database::export_delta()`.
    Ops { ops_json: Vec<String> },
    /// Targeted changed rows fallback (`DeltaExport::ChangedRows`).
    ChangedRows {
        vector: BTreeMap<String, i64>,
        from: BTreeMap<String, i64>,
        rows_json: String,
    },
    /// Consistent SQLite snapshot fallback (`DeltaExport::SnapshotRequired`).
    Snapshot {
        frontier: BTreeMap<String, i64>,
        snapshot_bytes: Vec<u8>,
    },
}

/// Idempotent, replay-safe wire messages for `riddlenote/sync/2`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SyncMessage {
    Handshake {
        protocol_version: u32,
        share_id: String,
        replica_id: ReplicaId,
        index_epoch: u64,
        last_recv_seq: u64,
    },
    IndexDelta {
        from_replica: ReplicaId,
        index_epoch: u64,
        entries: Vec<IndexAnnouncement>,
    },
    /// Sent ONLY after the receiver commits the received entries to `index.db`.
    IndexAck {
        from_replica: ReplicaId,
        acked_up_to_seq: u64,
        /// True when applying the peer's delta produced new local entries (e.g. `MergeCrdt`,
        /// conflict copies, or `join_mode` promotions) that the peer should pull immediately.
        #[serde(default)]
        has_more_deltas: bool,
    },
    BlobRequest {
        hash: String,
    },
    BlobResponse {
        hash: String,
        bytes: Vec<u8>,
    },
    CrdtStateVector {
        file_id: FileId,
        state_vector: Vec<u8>,
    },
    CrdtUpdate {
        file_id: FileId,
        update: Vec<u8>,
    },
    DbFrontier {
        file_id: FileId,
        db_id: String,
        frontier: BTreeMap<String, i64>,
    },
    DbDeltaResponse {
        file_id: FileId,
        db_id: String,
        payload: DbDeltaPayload,
    },
    DeleteDecision {
        file_id: FileId,
        accepted: bool,
        restored_content_vv: Option<VersionVector>,
    },
}

/// Returns true if `rel_path` falls within `allowed_prefixes` (empty list means full vault scope).
/// Supports both folder prefixes (`"Shared"` -> `"Shared/a.md"`) and single shared file paths
/// (`"Docs/public.md"` -> exact match `"Docs/public.md"`).
pub fn is_path_in_scope(rel_path: &str, allowed_prefixes: &[String]) -> bool {
    if allowed_prefixes.is_empty() {
        return true;
    }
    let clean = rel_path.trim_matches('/');
    allowed_prefixes.iter().any(|prefix| {
        let p = prefix.trim_matches('/');
        p.is_empty() || clean == p || clean.starts_with(&format!("{p}/"))
    })
}

/// Validate permissions and cross-platform path safety on every incoming change.
pub fn validate_incoming_announcement(
    ann: &IndexAnnouncement,
    sender_role: PeerRole,
    allowed_prefixes: &[String],
) -> SyncResult<String> {
    if sender_role == PeerRole::ReadOnly {
        return Err(SyncError::InvalidPath(format!(
            "read-only peer cannot mutate {}",
            ann.rel_path
        )));
    }
    if is_ignored_temp_or_backup(&ann.rel_path) {
        return Err(SyncError::InvalidPath(format!(
            "ignored temp/internal path rejected: {}",
            ann.rel_path
        )));
    }
    let clean = validate_rel_path(&ann.rel_path)?;
    if !is_path_in_scope(&clean, allowed_prefixes) {
        return Err(SyncError::InvalidPath(format!(
            "path outside peer allowed scope: {clean}"
        )));
    }
    Ok(clean)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_connection_tie_break_is_asymmetric() {
        assert!(should_initiate_connection("node-a", "node-b"));
        assert!(!should_initiate_connection("node-b", "node-a"));
        assert!(!should_initiate_connection("node-a", "node-a"));
    }

    #[test]
    fn incoming_announcement_enforces_role_scope_and_path_safety() {
        let mut ann = IndexAnnouncement {
            file_id: "f1".to_string(),
            parent_id: String::new(),
            name: "doc.md".to_string(),
            rel_path: "shared/doc.md".to_string(),
            kind: FileKind::CrdtText,
            hash: "abc".to_string(),
            size: 3,
            mtime_ns: 1,
            loc_vv: VersionVector::new(),
            content_vv: VersionVector::new(),
            deleted: false,
            seq: 1,
            last_writer: "peer-1".to_string(),
            crdt_state: None,
        };
        let scope = vec!["shared".to_string()];

        assert!(validate_incoming_announcement(&ann, PeerRole::Editor, &scope).is_ok());
        assert!(validate_incoming_announcement(&ann, PeerRole::ReadOnly, &scope).is_err());

        ann.rel_path = "private/secret.md".to_string();
        assert!(validate_incoming_announcement(&ann, PeerRole::Editor, &scope).is_err());

        ann.rel_path = "shared/../escape.md".to_string();
        assert!(validate_incoming_announcement(&ann, PeerRole::Editor, &scope).is_err());
    }
}
