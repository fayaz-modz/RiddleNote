//! Recursive filesystem watcher + periodic full-scan fallback feeding `VaultEngine::rescan()`.
//!
//! Matches Syncthing's hybrid model:
//! - OS watcher (`notify::RecommendedWatcher`) catches edits quickly with debouncing.
//! - Periodic full scan catches anything the OS watcher missed (dropped inotify events,
//!   network mounts, sleep/wake gaps).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use notify::{RecommendedWatcher, RecursiveMode, Watcher};

use crate::actor::VaultEngine;
use crate::paths::is_ignored_temp_or_backup;
use crate::scanner::ScanSummary;
use crate::traits::{Clock, Fs};
use crate::{SyncError, SyncResult};

#[derive(Debug, Clone)]
pub struct WatcherConfig {
    /// Quiet period after the last fs event before triggering `rescan()`.
    pub debounce: Duration,
    /// Optional periodic full-scan fallback. `None` (default) = pure OS watcher with
    /// zero periodic full-vault scans and zero idle CPU wakeups (battery-optimal).
    pub full_scan_interval: Option<Duration>,
}

impl Default for WatcherConfig {
    fn default() -> Self {
        Self {
            debounce: Duration::from_millis(150),
            full_scan_interval: None,
        }
    }
}

pub struct VaultFsWatcher {
    stop: Arc<AtomicBool>,
    notify_tx: mpsc::Sender<WatcherSignal>,
    watcher: Option<RecommendedWatcher>,
    worker: Option<JoinHandle<()>>,
}

enum WatcherSignal {
    Dirty,
    Stop,
}

impl VaultFsWatcher {
    pub fn start<F, C>(
        vault_root: PathBuf,
        engine: Arc<Mutex<VaultEngine<F, C>>>,
        config: WatcherConfig,
        on_scan: Option<Arc<dyn Fn(&ScanSummary) + Send + Sync>>,
    ) -> SyncResult<Self>
    where
        F: Fs + Send + 'static,
        C: Clock + Send + 'static,
    {
        let (tx, rx) = mpsc::channel::<WatcherSignal>();
        let stop = Arc::new(AtomicBool::new(false));

        let root_for_cb = vault_root.clone();
        let tx_for_cb = tx.clone();
        let mut watcher = notify::recommended_watcher(
            move |res: Result<notify::Event, notify::Error>| {
                let Ok(event) = res else { return };
                if !matches!(
                    event.kind,
                    notify::EventKind::Create(_)
                        | notify::EventKind::Modify(_)
                        | notify::EventKind::Remove(_)
                ) {
                    return;
                }
                let relevant = event.paths.iter().any(|p| is_relevant_event_path(&root_for_cb, p));
                if relevant {
                    crate::debug_log::log(
                        "watcher",
                        format!("fs_event kind={:?} paths={:?}", event.kind, event.paths),
                    );
                    let _ = tx_for_cb.send(WatcherSignal::Dirty);
                }
            },
        )
        .map_err(|e| SyncError::Io(format!("notify watcher init failed: {e}")))?;

        watcher
            .watch(&vault_root, RecursiveMode::Recursive)
            .map_err(|e| SyncError::Io(format!("notify watch failed: {e}")))?;

        let stop_worker = stop.clone();
        let worker = std::thread::Builder::new()
            .name("rn-sync-watcher".to_string())
            .spawn(move || {
                let mut dirty_since: Option<Instant> = None;
                let mut last_full_scan = Instant::now();

                loop {
                    if stop_worker.load(Ordering::Relaxed) {
                        break;
                    }
                    let recv_result = if let Some(since) = dirty_since {
                        let timeout = config.debounce.saturating_sub(since.elapsed());
                        rx.recv_timeout(timeout)
                    } else if let Some(interval) = config.full_scan_interval {
                        let timeout = interval.saturating_sub(last_full_scan.elapsed());
                        rx.recv_timeout(timeout)
                    } else {
                        // Pure event-driven sleep: block in kernel with zero CPU wakeups until
                        // notify reports a real file event or Drop sends WatcherSignal::Stop.
                        match rx.recv() {
                            Ok(sig) => Ok(sig),
                            Err(_) => Err(mpsc::RecvTimeoutError::Disconnected),
                        }
                    };

                    match recv_result {
                        Ok(WatcherSignal::Dirty) => {
                            dirty_since = Some(Instant::now());
                            continue;
                        }
                        Ok(WatcherSignal::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                            break;
                        }
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                    }

                    let periodic_due = config
                        .full_scan_interval
                        .map(|interval| last_full_scan.elapsed() >= interval)
                        .unwrap_or(false);
                    let should_scan = dirty_since
                        .map(|since| since.elapsed() >= config.debounce)
                        .unwrap_or(false)
                        || periodic_due;

                    if should_scan {
                        dirty_since = None;
                        last_full_scan = Instant::now();
                        let res = {
                            match engine.lock() {
                                Ok(mut eng) => eng.rescan(),
                                Err(_) => break,
                            }
                        };
                        if let (Ok(summary), Some(cb)) = (res, on_scan.as_ref()) {
                            if summary.created > 0
                                || summary.edited > 0
                                || summary.atomic_saved > 0
                                || summary.moved_by_inode > 0
                                || summary.moved_by_hash > 0
                                || summary.deleted > 0
                            {
                                crate::debug_log::log(
                                    "watcher",
                                    format!(
                                        "rescan changed created={} edited={} atomic={} moved_ino={} moved_hash={} deleted={}",
                                        summary.created,
                                        summary.edited,
                                        summary.atomic_saved,
                                        summary.moved_by_inode,
                                        summary.moved_by_hash,
                                        summary.deleted,
                                    ),
                                );
                                cb(&summary);
                            }
                        }
                    }
                }
            })
            .map_err(|e| SyncError::Io(format!("watcher worker spawn failed: {e}")))?;

        Ok(Self {
            stop,
            notify_tx: tx,
            watcher: Some(watcher),
            worker: Some(worker),
        })
    }

    /// Manually nudge the watcher to run a debounced rescan.
    pub fn trigger_rescan(&self) {
        let _ = self.notify_tx.send(WatcherSignal::Dirty);
    }
}

impl Drop for VaultFsWatcher {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.notify_tx.send(WatcherSignal::Stop);
        if let Some(w) = self.watcher.take() {
            // On Android, notify's inotify thread can race with watcher drop
            // (FORTIFY pthread_mutex_lock on destroyed mutex).
            #[cfg(target_os = "android")]
            std::mem::forget(w);
            #[cfg(not(target_os = "android"))]
            drop(w);
        }
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

fn is_relevant_event_path(vault_root: &Path, path: &Path) -> bool {
    let Ok(rel) = path.strip_prefix(vault_root) else {
        return false;
    };
    let rel_str = rel.to_string_lossy().replace('\\', "/");
    if rel_str.is_empty() {
        return false;
    }
    if (rel_str == ".riddlenote" || rel_str.starts_with(".riddlenote/"))
        && !crate::paths::is_allowed_riddlenote_sync_path(&rel_str)
    {
        return false;
    }
    !is_ignored_temp_or_backup(&rel_str)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::IndexDb;
    use crate::traits::{RealClock, RealFs};

    #[test]
    fn watcher_triggers_rescan_on_file_create_and_edit() {
        let tmp = tempfile::tempdir().unwrap();
        let vault_root = tmp.path().join("vault");
        std::fs::create_dir_all(vault_root.join(".riddlenote")).unwrap();
        std::fs::write(vault_root.join(".riddlenote/vault.id"), b"v-watch-1").unwrap();

        let db = IndexDb::open(&tmp.path().join("index.db")).unwrap();
        db.init_meta("dev-watch", false).unwrap();
        let mut engine = VaultEngine::new(RealFs::new(vault_root.clone()), RealClock, db);
        engine.startup().unwrap();
        let shared = Arc::new(Mutex::new(engine));

        let watcher = VaultFsWatcher::start(
            vault_root.clone(),
            shared.clone(),
            WatcherConfig {
                debounce: Duration::from_millis(50),
                full_scan_interval: None,
            },
            None,
        )
        .unwrap();

        std::fs::create_dir_all(vault_root.join("notes")).unwrap();
        std::fs::write(vault_root.join("notes/live.md"), b"hello watcher").unwrap();

        let deadline = Instant::now() + Duration::from_secs(3);
        let mut seen = false;
        while Instant::now() < deadline {
            if let Ok(eng) = shared.lock() {
                if eng.db.get_live_entry_by_path("notes/live.md").unwrap().is_some() {
                    seen = true;
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(40));
        }
        assert!(seen, "watcher should index newly created file");
        let hash1 = shared
            .lock()
            .unwrap()
            .db
            .get_live_entry_by_path("notes/live.md")
            .unwrap()
            .unwrap()
            .hash;

        std::fs::write(vault_root.join("notes/live.md"), b"hello watcher v2").unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut updated = false;
        while Instant::now() < deadline {
            if let Ok(eng) = shared.lock() {
                if let Some(e) = eng.db.get_live_entry_by_path("notes/live.md").unwrap() {
                    if e.hash != hash1 {
                        updated = true;
                        break;
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(40));
        }
        assert!(updated, "watcher should re-hash modified file");
        drop(watcher);
    }
}
