use std::collections::HashMap;

use serde::{Deserialize, Serialize};


pub const SYNC_ALPN: &[u8] = b"riddlenote/sync/1";
pub(crate) const PAIRING_ALPHABET: &[u8] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ShareScope {
    Vault,
    Folder,
    File,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SharePeerPermission {
    pub node_id: String,
    pub name: String,
    pub role: String,
    #[serde(default)]
    pub allowed_paths: Vec<String>,
    #[serde(default)]
    pub added_by: String,
    #[serde(default)]
    pub updated_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RemovedPeerTombstone {
    pub node_id: String,
    #[serde(default)]
    pub removed_by: String,
    #[serde(default)]
    pub removed_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShareEntry {
    pub id: String,
    pub name: String,
    pub scope: ShareScope,
    #[serde(default)]
    pub target_path: String,
    pub topic_id: String,
    pub owner_node_id: String,
    #[serde(default)]
    pub owner_name: String,
    #[serde(default)]
    pub share_media: bool,
    #[serde(default)]
    pub peers: Vec<SharePeerPermission>,
    /// Local folder this share is mounted into on the receiving device.
    #[serde(default)]
    pub local_root: String,
    pub created_at: u64,
    #[serde(default)]
    pub namespace_id: String,
    #[serde(default)]
    pub doc_ticket: String,
    #[serde(default)]
    pub owner_author_id: String,
    #[serde(default)]
    pub removed_peers: Vec<RemovedPeerTombstone>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairingRequest {
    pub id: String,
    pub share_id: String,
    pub share_name: String,
    pub requester_node_id: String,
    pub requester_name: String,
    pub pairing_code: String,
    #[serde(default)]
    pub status: String,
    pub created_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutgoingJoin {
    pub share_id: String,
    pub share_name: String,
    pub scope: ShareScope,
    pub target_path: String,
    pub topic_id: String,
    pub owner_node_id: String,
    pub owner_name: String,
    #[serde(default)]
    pub inviter_node_id: String,
    #[serde(default)]
    pub inviter_name: String,
    pub pairing_code: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub local_path: String,
    #[serde(default)]
    pub last_error: String,
    pub created_at: u64,
    #[serde(default)]
    pub namespace_id: String,
    #[serde(default)]
    pub doc_ticket: String,
    #[serde(default)]
    pub owner_author_id: String,
    #[serde(default)]
    pub peers: Vec<SharePeerPermission>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrustedDevice {
    pub node_id: String,
    pub name: String,
    #[serde(default)]
    pub avatar_id: String,
    pub trusted_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectShareOffer {
    pub id: String,
    pub share_id: String,
    pub share_name: String,
    pub scope: ShareScope,
    pub target_path: String,
    pub topic_id: String,
    pub owner_node_id: String,
    pub owner_name: String,
    #[serde(default)]
    pub owner_avatar_id: String,
    pub share_media: bool,
    #[serde(default)]
    pub status: String,
    pub created_at: u64,
    #[serde(default)]
    pub namespace_id: String,
    #[serde(default)]
    pub doc_ticket: String,
    #[serde(default)]
    pub owner_author_id: String,
    #[serde(default)]
    pub peers: Vec<SharePeerPermission>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PeerStatus {
    pub node_id: String,
    pub name: String,
    #[serde(default)]
    pub avatar_id: String,
    pub online: bool,
    pub last_seen: u64,
    #[serde(default)]
    pub open_files: HashMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IncomingDeleteNotice {
    pub id: String,
    pub share_id: String,
    pub share_name: String,
    pub rel_path: String,
    pub is_dir: bool,
    pub sender_node_id: String,
    pub sender_name: String,
    #[serde(default)]
    pub sender_avatar_id: String,
    #[serde(default)]
    pub status: String,
    pub created_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RejectedDeleteNotice {
    pub op_id: String,
    pub share_id: String,
    pub share_name: String,
    pub rel_path: String,
    pub is_dir: bool,
    pub rejected_by: Vec<String>,
    pub created_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct CollabFileState {
    #[serde(default)]
    pub shares: Vec<ShareEntry>,
    #[serde(default)]
    pub pending_requests: Vec<PairingRequest>,
    #[serde(default)]
    pub outgoing_joins: Vec<OutgoingJoin>,
    #[serde(default)]
    pub trusted_devices: Vec<TrustedDevice>,
    /// Node IDs explicitly untrusted by the user. Automatic paths
    /// (author-claim resolution, share offers, pings) must not resurrect
    /// these; only explicit re-approval/re-add clears the tombstone.
    #[serde(default)]
    pub removed_trusted_devices: Vec<String>,
    #[serde(default)]
    pub incoming_offers: Vec<DirectShareOffer>,
    #[serde(default)]
    pub incoming_deletes: Vec<IncomingDeleteNotice>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SyncStatusPayload {
    pub state: String,
    pub bytes_per_sec: u64,
    pub completed_files: usize,
    pub total_files: usize,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CollabStateResponse {
    pub local_node_id: String,
    pub shares: Vec<ShareEntry>,
    pub pending_requests: Vec<PairingRequest>,
    pub outgoing_joins: Vec<OutgoingJoin>,
    pub trusted_devices: Vec<TrustedDevice>,
    pub incoming_offers: Vec<DirectShareOffer>,
    pub incoming_deletes: Vec<IncomingDeleteNotice>,
    #[serde(default)]
    pub rejected_deletes: Vec<RejectedDeleteNotice>,
    pub peer_statuses: Vec<PeerStatus>,
    #[serde(default)]
    pub sync_status: SyncStatusPayload,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CollabDocInit {
    pub state_vector_b64: String,
    pub update_b64: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CollabSyncResult {
    pub updated_files: Vec<String>,
    pub merged_files: Vec<String>,
    pub pushed_files: Vec<String>,
    pub conflict_files: Vec<String>,
    pub peers_contacted: usize,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum GossipMessage {
    DocUpdate {
        share_id: String,
        rel_path: String,
        sender_id: String,
        update_b64: String,
    },
    Awareness {
        share_id: String,
        rel_path: String,
        sender_id: String,
        update_b64: String,
    },
    LivePreview {
        share_id: String,
        rel_path: String,
        sender_id: String,
        payload_json: String,
    },
    Presence {
        share_id: String,
        rel_path: String,
        sender_id: String,
        sender_name: String,
    },
    DbOps {
        share_id: String,
        rel_path: String,
        sender_id: String,
        ops_json: String,
    },
    DbCursor {
        share_id: String,
        rel_path: String,
        sender_id: String,
        sender_name: String,
        table_id: String,
        row_id: Option<String>,
        column_id: Option<String>,
        #[serde(default)]
        seq: u64,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct InvitePayload {
    pub id: String,
    pub name: String,
    pub scope: ShareScope,
    pub target_path: String,
    pub topic_id: String,
    pub owner_node_id: String,
    #[serde(default)]
    pub owner_name: String,
    #[serde(default)]
    pub inviter_node_id: String,
    #[serde(default)]
    pub inviter_name: String,
    pub share_media: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ShareTicketSync {
    pub namespace_id: String,
    pub doc_ticket: String,
    pub owner_author_id: String,
    #[serde(default)]
    pub owner_name: String,
    #[serde(default)]
    pub peers: Vec<SharePeerPermission>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub(crate) enum SyncWireRequest {
    CollabDocSync {
        share_id: String,
        rel_path: String,
        state_vector_b64: String,
    },
    LiveMsg {
        msg: GossipMessage,
    },
    JoinRequest {
        share_id: String,
        requester_node_id: String,
        requester_name: String,
    },
    JoinStatus {
        share_id: String,
        requester_node_id: String,
    },
    JoinNotify {
        share_id: String,
        share_name: String,
        scope: ShareScope,
        target_path: String,
        topic_id: String,
        owner_node_id: String,
        owner_name: String,
        #[serde(default)]
        sender_node_id: String,
        #[serde(default)]
        namespace_id: String,
        #[serde(default)]
        doc_ticket: String,
        #[serde(default)]
        owner_author_id: String,
        #[serde(default)]
        peers: Vec<SharePeerPermission>,
    },
    ShareOffer {
        offer: DirectShareOffer,
    },
    ShareRevoked {
        share_id: String,
        owner_node_id: String,
    },
    Ping {
        requester_node_id: String,
        requester_name: String,
        #[serde(default)]
        requester_avatar_id: String,
        scoped_open_files: HashMap<String, String>,
        #[serde(default)]
        share_tickets: HashMap<String, ShareTicketSync>,
    },
    DeleteAck {
        ack: DocDeleteAck,
    },
    SyncTrigger {
        share_id: String,
    },
    SyncMembership {
        share_id: String,
        sender_node_id: String,
        owner_node_id: String,
        #[serde(default)]
        owner_name: String,
        #[serde(default)]
        peers: Vec<SharePeerPermission>,
        #[serde(default)]
        removed_peers: Vec<RemovedPeerTombstone>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub(crate) enum SyncWireResponse {
    CollabDocState {
        has_doc: bool,
        update_b64: String,
        state_vector_b64: String,
    },
    LiveAck,
    JoinPending {
        pairing_code: String,
    },
    JoinAccepted {
        share_id: String,
        share_name: String,
        scope: ShareScope,
        target_path: String,
        topic_id: String,
        owner_node_id: String,
        owner_name: String,
        #[serde(default)]
        namespace_id: String,
        #[serde(default)]
        doc_ticket: String,
        #[serde(default)]
        owner_author_id: String,
        #[serde(default)]
        peers: Vec<SharePeerPermission>,
    },
    JoinRejected,
    Pong {
        node_name: String,
        #[serde(default)]
        node_avatar_id: String,
        scoped_open_files: HashMap<String, String>,
        #[serde(default)]
        share_tickets: HashMap<String, ShareTicketSync>,
    },
    DeleteAckOk,
    SyncAck {
        ok: bool,
        #[serde(default)]
        errors: Vec<String>,
    },
    MembershipState {
        share_id: String,
        owner_node_id: String,
        #[serde(default)]
        owner_name: String,
        #[serde(default)]
        peers: Vec<SharePeerPermission>,
        #[serde(default)]
        removed_peers: Vec<RemovedPeerTombstone>,
    },
    Error {
        message: String,
    },
}

/// Authoritative share membership manifest published into `iroh-docs` by the owner.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DocMembersManifest {
    pub owner_node_id: String,
    pub owner_author_id: String,
    #[serde(default)]
    pub owner_name: String,
    pub share_media: bool,
    #[serde(default)]
    pub peers: Vec<SharePeerPermission>,
    pub updated_at: u64,
}

/// Editor-published member addition so non-owner peers (e.g. B when owner A is offline)
/// can approve a new device D and propagate it to A and C once they come online.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DocMemberAddOp {
    pub share_id: String,
    pub node_id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub allowed_paths: Vec<String>,
    pub added_by_node_id: String,
    pub added_at: u64,
}

/// Cryptographically signed binding between an EndpointId (`node_id`) and an `iroh-docs` `AuthorId`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SignedAuthorClaim {
    pub node_id: String,
    pub author_id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub avatar_id: String,
    pub sig_b64: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DocDeleteOp {
    pub id: String,
    pub rel_path: String,
    pub is_dir: bool,
    pub sender_node_id: String,
    pub sender_name: String,
    #[serde(default)]
    pub sender_avatar_id: String,
    pub created_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DocRenameOp {
    pub id: String,
    pub old_path: String,
    pub new_path: String,
    pub is_dir: bool,
    pub sender_node_id: String,
    pub created_at: u64,
    #[serde(default)]
    pub update_links: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DocDeleteAck {
    pub op_id: String,
    pub share_id: String,
    pub rel_path: String,
    pub is_dir: bool,
    pub peer_node_id: String,
    #[serde(default)]
    pub peer_name: String,
    #[serde(default)]
    pub peer_avatar_id: String,
    pub accepted: bool,
    pub created_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub(crate) enum DeleteTombstoneStatus {
    #[default]
    Pending,
    Acked,
    Rejected,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LocalDeleteTombstone {
    #[serde(default)]
    pub op_id: String,
    pub share_id: String,
    pub rel_path: String,
    pub is_dir: bool,
    pub created_at: u64,
    #[serde(default)]
    pub pending_peers: Vec<String>,
    #[serde(default)]
    pub accepted_peers: Vec<String>,
    #[serde(default)]
    pub rejected_peers: Vec<String>,
    #[serde(default)]
    pub status: DeleteTombstoneStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DocsSyncLocalState {
    #[serde(default)]
    pub seen_delete_ids: Vec<String>,
    #[serde(default)]
    pub seen_rename_ids: Vec<String>,
    /// Locally applied deletions. While a path is tombstoned, remote CRDT/blob
    /// entries for it must not be restored to disk.
    #[serde(default)]
    pub local_delete_tombstones: Vec<LocalDeleteTombstone>,
    /// Keyed by `"{share_id}|{author_id}|{rel_path}"` -> applied blob hash hex
    #[serde(default)]
    pub applied_crdt_hashes: HashMap<String, String>,
    /// Keyed by `"{share_id}|{rel_path}"` -> applied local blob hash hex
    #[serde(default)]
    pub applied_blob_hashes: HashMap<String, String>,
    /// Keyed by `"{share_id}|{rel_path}"` -> last published `yrs` state blake3 hex
    #[serde(default)]
    pub published_crdt_hashes: HashMap<String, String>,
    /// Keyed by `"{share_id}|{rel_path}"` -> last published asset blake3 hex
    #[serde(default)]
    pub published_blob_hashes: HashMap<String, String>,
    /// Cryptographically verified `"{share_id}|{author_id}"` -> `node_id` mappings
    /// so a missing/in-flight name-update blob never un-verifies a peer.
    #[serde(default)]
    pub verified_authors: HashMap<String, String>,
}
