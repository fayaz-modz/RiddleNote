//! RiddleNote sync engine (`rn-sync`):
//! - OS advisory vault lock (`lock`)
//! - Injectable filesystem & clock traits + deterministic crash-injecting simulator (`traits`)
//! - Per-vault SQLite `index.db` in DELETE + `synchronous=FULL` mode (zero WAL sidecars) (`index`)
//! - Content-addressed version store (`versions`)
//! - 5-step offline scanner & matcher with echo detection (`scanner`)
//! - 6-step crash-safe journaled writer & startup recovery (`writer`)
//! - Canonical text & keyed-JSON CRDT adapters (`crdt`)
//! - Deterministic convergence resolver for all 9 conflict classes (`convergence`)
//! - Single-owner `VaultEngine` actor (`actor`)
//! - Custom `riddlenote/sync/2` protocol (`proto`) & `.rdb` delta transport (`db_transport`)
//! - Deterministic multi-replica simulator (`sim`)
//! - Legacy `collab-docs-state.json` join-mode migrator (`migrate`)
//! - Local client-service IPC dispatcher & Unix socket transport (`ipc`)

pub mod actor;
pub mod baseline;
pub mod convergence;
pub mod crdt;
pub mod db_transport;
pub mod debug_log;
pub mod index;
pub mod ipc;
pub mod lock;
pub mod migrate;
pub mod net;
pub mod paths;
pub mod proto;
pub mod scanner;
pub mod sim;
pub mod traits;
pub mod types;
pub mod versions;
pub mod watcher;
pub mod writer;

use std::fmt;

#[derive(Debug)]
pub enum SyncError {
    Io(String),
    Db(String),
    Lock(String),
    InvalidPath(String),
    MissingVaultId,
    MassDeleteBlocked { deleted: usize, total: usize },
    HashMismatch { expected: String, actual: String },
    Crdt(String),
    CrashInjected(&'static str),
    NotReady(&'static str),
    StaleBaseVersion { expected: u64, actual: u64 },
}

impl fmt::Display for SyncError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(s) => write!(f, "io error: {s}"),
            Self::Db(s) => write!(f, "db error: {s}"),
            Self::Lock(s) => write!(f, "lock error: {s}"),
            Self::InvalidPath(s) => write!(f, "invalid path: {s}"),
            Self::MissingVaultId => write!(f, "missing .riddlenote/vault.id; refusing to scan"),
            Self::MassDeleteBlocked { deleted, total } => {
                write!(f, "mass delete blocked ({deleted}/{total} files)")
            }
            Self::HashMismatch { expected, actual } => {
                write!(f, "hash mismatch: expected {expected}, got {actual}")
            }
            Self::Crdt(s) => write!(f, "crdt error: {s}"),
            Self::CrashInjected(point) => write!(f, "simulated crash at {point}"),
            Self::NotReady(reason) => write!(f, "engine not ready: {reason}"),
            Self::StaleBaseVersion { expected, actual } => {
                write!(f, "stale base version: client expected {expected}, current is {actual}")
            }
        }
    }
}

impl std::error::Error for SyncError {}

impl From<rusqlite::Error> for SyncError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Db(e.to_string())
    }
}

impl From<std::io::Error> for SyncError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e.to_string())
    }
}

pub type SyncResult<T> = Result<T, SyncError>;
