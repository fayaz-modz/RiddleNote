use crate::index::IndexDb;
use crate::traits::{Clock, Fs};
use crate::types::VersionRecord;
use crate::SyncResult;

pub const DEFAULT_RETENTION_MS: i64 = 30 * 24 * 60 * 60 * 1000;

/// Content-backed version store living under `.riddlenote/versions/`.
/// Every replaced or deleted file is moved or written here before removal.
pub struct VersionStore;

impl VersionStore {
    pub fn blob_rel_path(version_id: &str) -> String {
        format!(".riddlenote/versions/{version_id}.blob")
    }

    /// Move an existing vault file into the version store, returning its `VersionRecord`
    /// and the exact BLAKE3 hash of the backed-up bytes.
    pub fn backup_existing_file(
        fs: &dyn Fs,
        db: &IndexDb,
        clock: &dyn Clock,
        file_id: &str,
        orig_rel_path: &str,
        version_id: &str,
        retention_ms: i64,
    ) -> SyncResult<VersionRecord> {
        let dest = Self::blob_rel_path(version_id);
        fs.mkdir_all(".riddlenote/versions")?;
        fs.rename_replace(orig_rel_path, &dest)?;
        let bytes = fs.read(&dest)?;
        let hash = hex::encode(blake3::hash(&bytes).as_bytes());
        let now_ms = clock.now_ms();
        let rec = VersionRecord {
            version_id: version_id.to_string(),
            file_id: file_id.to_string(),
            orig_path: orig_rel_path.to_string(),
            hash,
            size: bytes.len() as u64,
            created_at_ms: now_ms,
            expires_at_ms: now_ms + retention_ms,
        };
        db.insert_version(&rec)?;
        Ok(rec)
    }

    pub fn read_version_bytes(fs: &dyn Fs, version_id: &str) -> SyncResult<Vec<u8>> {
        fs.read(&Self::blob_rel_path(version_id))
    }

    pub fn prune_expired(fs: &dyn Fs, db: &IndexDb, clock: &dyn Clock) -> SyncResult<usize> {
        let expired = db.delete_expired_versions(clock.now_ms())?;
        let count = expired.len();
        for rec in expired {
            let _ = fs.remove_file(&Self::blob_rel_path(&rec.version_id));
        }
        Ok(count)
    }
}
