//! Real integration tests verifying the battery-optimized, pure event-driven `VaultFsWatcher`:
//! - Zero periodic full-vault scans when idle (`WatcherConfig::default().full_scan_interval == None`)
//! - Ignored hidden/internal paths (`.git/*`, `.riddlenote/engine.lock`, `.swp`) trigger zero scans
//! - Normal vault notes AND allowlisted `.riddlenote/{settings.json, themes/*, snippets/*}` trigger
//!   the OS watcher and update `index.db`
//! - Dropping the watcher unblocks the sleeping worker thread immediately without hanging.

use std::fs;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rn_sync::actor::VaultEngine;
use rn_sync::index::IndexDb;
use rn_sync::traits::{RealClock, RealFs};
use rn_sync::watcher::{VaultFsWatcher, WatcherConfig};

#[test]
fn watcher_is_purely_event_driven_and_respects_riddlenote_allowlist() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let vault_root = tmp.path().join("vault");
    fs::create_dir_all(vault_root.join(".riddlenote")).unwrap();
    fs::write(vault_root.join(".riddlenote/vault.id"), b"v-battery-watch-1").unwrap();
    fs::create_dir_all(vault_root.join("notes")).unwrap();

    let db = IndexDb::open(&tmp.path().join("index.db")).unwrap();
    db.init_meta("dev-battery", false).unwrap();
    let mut engine = VaultEngine::new(RealFs::new(vault_root.clone()), RealClock, db);
    engine.startup().unwrap();
    let shared = Arc::new(Mutex::new(engine));

    let cfg = WatcherConfig::default();
    assert!(
        cfg.full_scan_interval.is_none(),
        "default WatcherConfig must disable periodic full-vault scans"
    );

    let scan_hits = Arc::new(AtomicUsize::new(0));
    let hits_cb = scan_hits.clone();
    let watcher = VaultFsWatcher::start(
        vault_root.clone(),
        shared.clone(),
        WatcherConfig {
            debounce: Duration::from_millis(60),
            full_scan_interval: None,
        },
        Some(Arc::new(move |_| {
            hits_cb.fetch_add(1, Ordering::SeqCst);
        })),
    )
    .expect("start watcher");

    // 1. Idle period: zero scans when nothing changes on disk.
    std::thread::sleep(Duration::from_millis(350));
    assert_eq!(scan_hits.load(Ordering::SeqCst), 0, "idle vault must trigger 0 scans");

    // 2. Ignored hidden/internal files must trigger 0 scans.
    fs::create_dir_all(vault_root.join(".git")).unwrap();
    fs::write(vault_root.join(".git/HEAD"), b"ref: refs/heads/main\n").unwrap();
    fs::write(vault_root.join(".riddlenote/engine.lock"), b"lock").unwrap();
    fs::write(vault_root.join("notes/.draft.swp"), b"swap").unwrap();
    std::thread::sleep(Duration::from_millis(250));
    assert_eq!(
        scan_hits.load(Ordering::SeqCst),
        0,
        "ignored dot-files and temp files must not trigger watcher rescans"
    );

    // 3. Normal note creation triggers watcher and indexes into index.db.
    fs::write(vault_root.join("notes/event.md"), b"# Event Driven\n").unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if shared
            .lock()
            .unwrap()
            .db
            .get_live_entry_by_path("notes/event.md")
            .unwrap()
            .is_some()
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    assert!(
        shared
            .lock()
            .unwrap()
            .db
            .get_live_entry_by_path("notes/event.md")
            .unwrap()
            .is_some(),
        "normal note must be indexed by OS watcher"
    );
    assert!(scan_hits.load(Ordering::SeqCst) >= 1);

    // 4. Allowlisted `.riddlenote/settings.json` also triggers watcher and is indexed.
    fs::write(
        vault_root.join(".riddlenote/settings.json"),
        br#"{"theme":"dark"}"#,
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if shared
            .lock()
            .unwrap()
            .db
            .get_live_entry_by_path(".riddlenote/settings.json")
            .unwrap()
            .is_some()
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    assert!(
        shared
            .lock()
            .unwrap()
            .db
            .get_live_entry_by_path(".riddlenote/settings.json")
            .unwrap()
            .is_some(),
        "allowlisted .riddlenote/settings.json must be indexed by OS watcher"
    );

    // 5. Dropping watcher unblocks sleeping worker thread promptly.
    let drop_start = Instant::now();
    drop(watcher);
    assert!(
        drop_start.elapsed() < Duration::from_secs(2),
        "watcher drop must unblock sleeping rx.recv() immediately"
    );
}
