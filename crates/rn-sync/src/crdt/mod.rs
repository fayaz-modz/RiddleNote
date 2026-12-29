pub mod json;
pub mod text;

use std::collections::HashMap;
use std::path::Path;

use crate::types::FileKind;
use crate::SyncResult;

/// Deterministic CRDT adapter contract for headless sync.
/// Every adapter MUST:
/// - export byte-identical output on every replica for the same CRDT state,
/// - round-trip its own exported bytes with zero diff,
/// - validate bytes before accepting an external edit.
pub trait CrdtAdapter: Send + Sync {
    fn kind(&self) -> &'static str;

    /// Seed an empty CRDT document from initial bytes using a deterministic seed client ID.
    fn seed_empty(&self, file_id: &str, bytes: &[u8]) -> SyncResult<Vec<u8>>;

    /// Compute a CRDT update representing an external disk edit by loading
    /// `last_written_state` under a fresh `external_client_id`, applying the diff
    /// to `new_disk_bytes`, and returning the merged `live_state` bytes.
    fn apply_external_edit(
        &self,
        live_state: &[u8],
        last_written_state: &[u8],
        external_client_id: u64,
        new_disk_bytes: &[u8],
    ) -> SyncResult<Vec<u8>>;

    /// Merge two CRDT document states (commutative, associative, idempotent).
    fn merge_states(&self, state_a: &[u8], state_b: &[u8]) -> SyncResult<Vec<u8>>;

    /// Export canonical, deterministic bytes for writing to disk.
    fn export_canonical_bytes(&self, state: &[u8]) -> SyncResult<Vec<u8>>;

    /// Validate that bytes are well-formed for this adapter.
    fn validate(&self, bytes: &[u8]) -> SyncResult<()>;
}

/// Maps file extensions (built-in + plugin manifests) to `FileKind`.
/// Files with no registered adapter default to `FileKind::File` (binary).
#[derive(Debug, Clone)]
pub struct AdapterRegistry {
    ext_map: HashMap<String, FileKind>,
}

impl Default for AdapterRegistry {
    fn default() -> Self {
        let mut ext_map = HashMap::new();
        for ext in ["md", "markdown", "txt", "typ", "typst"] {
            ext_map.insert(ext.to_string(), FileKind::CrdtText);
        }
        for ext in ["json", "excalidraw"] {
            ext_map.insert(ext.to_string(), FileKind::CrdtJson);
        }
        ext_map.insert("rdb".to_string(), FileKind::Database);
        Self { ext_map }
    }
}

impl AdapterRegistry {
    /// Register a plugin-declared file extension (e.g. from plugin manifest)
    /// to use one of the built-in Rust CRDT adapters (`CrdtText` or `CrdtJson`).
    pub fn register_extension(&mut self, ext: &str, kind: FileKind) {
        let clean = ext.trim().trim_start_matches('.').to_ascii_lowercase();
        if !clean.is_empty() {
            self.ext_map.insert(clean, kind);
        }
    }

    pub fn classify_path(&self, rel_path: &str) -> FileKind {
        let ext = Path::new(rel_path)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        self.ext_map.get(&ext).copied().unwrap_or(FileKind::File)
    }

    pub fn adapter_for(&self, kind: FileKind) -> Option<Box<dyn CrdtAdapter>> {
        match kind {
            FileKind::CrdtText => Some(Box::new(text::TextAdapter)),
            FileKind::CrdtJson => Some(Box::new(json::KeyedJsonAdapter)),
            _ => None,
        }
    }
}

pub fn deterministic_seed_client_id(file_id: &str) -> u64 {
    let h = blake3::hash(format!("rn-sync-seed|{file_id}").as_bytes());
    let mut bytes = [0u8; 8];
    bytes.copy_from_slice(&h.as_bytes()[..8]);
    let raw = u64::from_le_bytes(bytes) & ((1u64 << 53) - 1);
    if raw == 0 { 1 } else { raw }
}

pub fn fresh_external_client_id() -> u64 {
    let mut buf = [0u8; 8];
    let _ = getrandom::getrandom(&mut buf);
    let raw = u64::from_le_bytes(buf) & ((1u64 << 53) - 1);
    if raw <= 1 { 2 } else { raw }
}
