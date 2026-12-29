//! Lightweight, thread-safe, auto-rotating diagnostic log file written to
//! `<vault>/.riddlenote/sync-debug.log` (ignored by sync & VaultFsWatcher).
//!
//! Designed to make diagnosing sync loops, watcher triggers, and `.rdb` delta
//! exchanges trivial on both Linux desktop and Android without needing logcat.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_LOG_BYTES: u64 = 5 * 1024 * 1024; // 5 MiB before rotating to .prev

static LOG_STATE: OnceLock<Mutex<Option<PathBuf>>> = OnceLock::new();

fn state() -> &'static Mutex<Option<PathBuf>> {
    LOG_STATE.get_or_init(|| Mutex::new(None))
}

fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

/// Point the debug logger at `<vault_root>/.riddlenote/sync-debug.log`.
pub fn init_for_vault(vault_root: &Path) {
    let dir = vault_root.join(".riddlenote");
    let _ = fs::create_dir_all(&dir);
    let path = dir.join("sync-debug.log");
    if let Ok(mut guard) = state().lock() {
        *guard = Some(path);
    }
    log("init", format!("=== sync-debug session started for {} ===", vault_root.display()));
}

/// Append a single timestamped line to `sync-debug.log` (no-op if uninitialized).
pub fn log(tag: &str, msg: impl AsRef<str>) {
    let Ok(guard) = state().lock() else { return };
    let Some(path) = guard.as_ref() else { return };

    if let Ok(meta) = fs::metadata(path) {
        if meta.len() >= MAX_LOG_BYTES {
            let prev = path.with_extension("log.prev");
            let _ = fs::rename(path, prev);
        }
    }

    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "[{}][{}] {}", now_ms(), tag, msg.as_ref());
    }
}
