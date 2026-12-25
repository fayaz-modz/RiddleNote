use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

pub type FileId = String;
pub type ReplicaId = String;

/// Causal version vector mapping `ReplicaId -> monotonic counter`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionVector(pub BTreeMap<ReplicaId, u64>);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CausalOrder {
    Equal,
    Before,
    After,
    Concurrent,
}

impl VersionVector {
    pub fn new() -> Self {
        Self(BTreeMap::new())
    }

    pub fn get(&self, replica: &str) -> u64 {
        self.0.get(replica).copied().unwrap_or(0)
    }

    pub fn increment(&mut self, replica: &str) -> u64 {
        let next = self.get(replica) + 1;
        self.0.insert(replica.to_string(), next);
        next
    }

    pub fn merge(&mut self, other: &VersionVector) {
        for (k, &v) in &other.0 {
            let entry = self.0.entry(k.clone()).or_insert(0);
            if v > *entry {
                *entry = v;
            }
        }
    }

    pub fn compare(&self, other: &VersionVector) -> CausalOrder {
        let mut self_greater = false;
        let mut other_greater = false;

        for (k, &v) in &self.0 {
            let ov = other.get(k);
            if v > ov {
                self_greater = true;
            } else if v < ov {
                other_greater = true;
            }
        }
        for (k, &ov) in &other.0 {
            if !self.0.contains_key(k) && ov > 0 {
                other_greater = true;
            }
        }

        match (self_greater, other_greater) {
            (false, false) => CausalOrder::Equal,
            (false, true) => CausalOrder::Before,
            (true, false) => CausalOrder::After,
            (true, true) => CausalOrder::Concurrent,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.0.values().all(|&v| v == 0)
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(&self.0).unwrap_or_else(|_| "{}".to_string())
    }

    pub fn from_json(raw: &str) -> Self {
        serde_json::from_str::<BTreeMap<ReplicaId, u64>>(raw)
            .map(Self)
            .unwrap_or_default()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileKind {
    File,
    Dir,
    CrdtText,
    CrdtJson,
    Database,
}

impl FileKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::File => "file",
            Self::Dir => "dir",
            Self::CrdtText => "crdt_text",
            Self::CrdtJson => "crdt_json",
            Self::Database => "database",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "dir" => Self::Dir,
            "crdt_text" => Self::CrdtText,
            "crdt_json" => Self::CrdtJson,
            "database" => Self::Database,
            _ => Self::File,
        }
    }

    pub fn is_crdt(&self) -> bool {
        matches!(self, Self::CrdtText | Self::CrdtJson)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub file_id: FileId,
    /// Empty string `""` for vault root children; otherwise parent's `file_id`.
    pub parent_id: FileId,
    /// Single path segment (NFC normalized).
    pub name: String,
    /// Cached vault-relative POSIX path for fast lookup.
    pub rel_path: String,
    pub kind: FileKind,
    /// BLAKE3 hex digest (empty for directories or tombstones).
    pub hash: String,
    pub size: u64,
    pub mtime_ns: i64,
    pub inode: Option<u64>,
    pub loc_vv: VersionVector,
    pub content_vv: VersionVector,
    pub deleted: bool,
    pub local_seq: u64,
    pub generation: u64,
    /// Replica that last authored location/content (for deterministic tie-breaking).
    pub last_writer: ReplicaId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteEntry {
    pub peer_id: ReplicaId,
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
    pub peer_seq: u64,
    pub last_writer: ReplicaId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerCursor {
    pub peer_id: ReplicaId,
    pub peer_epoch: u64,
    pub last_sent_seq: u64,
    pub last_recv_seq: u64,
    pub last_acked_seq: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JournalPhase {
    Prepared,
    BackedUp,
    Swapped,
}

impl JournalPhase {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Prepared => "prepared",
            Self::BackedUp => "backed_up",
            Self::Swapped => "swapped",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "backed_up" => Self::BackedUp,
            "swapped" => Self::Swapped,
            _ => Self::Prepared,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JournalOp {
    pub op_id: String,
    pub phase: JournalPhase,
    pub file_id: FileId,
    pub target_rel_path: String,
    pub tmp_rel_path: String,
    pub version_id: Option<String>,
    pub expected_old_hash: Option<String>,
    pub new_hash: String,
    pub new_size: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PendingKind {
    DeleteApproval,
    Conflict,
    MassDelete,
    Transfer,
    Error,
}

impl PendingKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::DeleteApproval => "delete_approval",
            Self::Conflict => "conflict",
            Self::MassDelete => "mass_delete",
            Self::Transfer => "transfer",
            Self::Error => "error",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "delete_approval" => Self::DeleteApproval,
            "conflict" => Self::Conflict,
            "mass_delete" => Self::MassDelete,
            "transfer" => Self::Transfer,
            _ => Self::Error,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingItem {
    pub id: String,
    pub kind: PendingKind,
    pub file_id: FileId,
    pub peer_id: Option<ReplicaId>,
    pub payload_json: String,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionRecord {
    pub version_id: String,
    pub file_id: FileId,
    pub orig_path: String,
    pub hash: String,
    pub size: u64,
    pub created_at_ms: i64,
    pub expires_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrdtDocRecord {
    pub file_id: FileId,
    pub adapter_kind: String,
    pub live_state: Vec<u8>,
    pub last_written_state: Vec<u8>,
    pub last_written_hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DbSyncRecord {
    pub file_id: FileId,
    pub db_id: String,
    pub last_frontier_json: String,
}

/// Derived per-(file, peer) sync state computed directly from `index.db` tables.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncState {
    Synced,
    Waiting,
    Transferring,
    Conflict,
    NeedsApproval,
    Error,
    Ignored,
}
