use std::collections::HashSet;
use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use crate::{SyncError, SyncResult};

static IN_PROCESS_LOCKS: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();

fn in_process_locks() -> &'static Mutex<HashSet<PathBuf>> {
    IN_PROCESS_LOCKS.get_or_init(|| Mutex::new(HashSet::new()))
}

fn is_unsupported_lock_error(err: &std::io::Error) -> bool {
    err.kind() == ErrorKind::Unsupported
        || matches!(err.raw_os_error(), Some(38 | 95 | 22)) // ENOSYS, EOPNOTSUPP, EINVAL (Android FUSE/sdcardfs/FAT)
}

/// OS advisory exclusive lock on `<vault>/.riddlenote/engine.lock` with an
/// in-process guard and graceful fallback on filesystems that do not implement
/// `flock(2)` (such as Android shared storage FUSE / sdcardfs).
pub struct VaultLock {
    key: PathBuf,
    _file: File,
}

impl Drop for VaultLock {
    fn drop(&mut self) {
        if let Ok(mut guard) = in_process_locks().lock() {
            guard.remove(&self.key);
        }
    }
}

impl VaultLock {
    pub fn acquire(vault_root: &Path) -> SyncResult<Self> {
        let meta_dir = vault_root.join(".riddlenote");
        std::fs::create_dir_all(&meta_dir)?;
        let lock_path = meta_dir.join("engine.lock");
        let key = std::fs::canonicalize(&meta_dir)
            .unwrap_or_else(|_| meta_dir.clone())
            .join("engine.lock");

        {
            let mut guard = in_process_locks()
                .lock()
                .map_err(|_| SyncError::Lock("in-process vault lock poisoned".to_string()))?;
            if !guard.insert(key.clone()) {
                return Err(SyncError::Lock(format!(
                    "vault is already locked by another engine ({})",
                    lock_path.display()
                )));
            }
        }

        let file_res = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path);
        let mut file = match file_res {
            Ok(f) => f,
            Err(e) => {
                if let Ok(mut guard) = in_process_locks().lock() {
                    guard.remove(&key);
                }
                return Err(e.into());
            }
        };

        match file.try_lock() {
            Ok(()) => {
                let _ = file.set_len(0);
                let _ = writeln!(file, "{}", std::process::id());
                let _ = file.flush();
                Ok(Self { key, _file: file })
            }
            Err(std::fs::TryLockError::WouldBlock) => {
                if let Ok(mut guard) = in_process_locks().lock() {
                    guard.remove(&key);
                }
                Err(SyncError::Lock(format!(
                    "vault is already locked by another engine ({})",
                    lock_path.display()
                )))
            }
            Err(std::fs::TryLockError::Error(e)) if is_unsupported_lock_error(&e) => {
                // Android shared storage (FUSE / sdcardfs) and some FAT/exFAT mounts
                // return ENOSYS/EOPNOTSUPP for flock(2). Fall back to the in-process lock.
                let _ = file.set_len(0);
                let _ = writeln!(file, "{}", std::process::id());
                let _ = file.flush();
                Ok(Self { key, _file: file })
            }
            Err(std::fs::TryLockError::Error(e)) => {
                if let Ok(mut guard) = in_process_locks().lock() {
                    guard.remove(&key);
                }
                Err(SyncError::Lock(e.to_string()))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_lock_blocks_second_holder_and_releases_on_drop() {
        let dir = tempfile::tempdir().expect("tempdir");
        let l1 = VaultLock::acquire(dir.path()).expect("acquire first");
        assert!(VaultLock::acquire(dir.path()).is_err());
        drop(l1);
        let l2 = VaultLock::acquire(dir.path()).expect("acquire after drop");
        drop(l2);
    }
}
