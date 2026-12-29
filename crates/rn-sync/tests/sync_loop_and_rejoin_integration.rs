//! Integration tests for:
//! 1. No-op identical `client_write` short-circuit (prevents save -> sync -> save ping-pong).
//! 2. `MergeCrdt` zero-duplication with identical text or missing baseline (prevents T + T).
//! 3. Stop-sync -> re-enable (`enter_join_mode`) CRDT & VV preservation (prevents overrides & conflicts).

use std::fs;
use std::sync::{Arc, Mutex};

use rn_sync::actor::{ClientWriteCmd, VaultEngine};
use rn_sync::index::IndexDb;
use rn_sync::net::{load_or_create_sync_secret_key, IrohSyncNode, PeerAccess};
use rn_sync::traits::{RealClock, RealFs};

#[test]
fn client_write_identical_bytes_is_noop_and_does_not_bump_vv() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let vault = tmp.path().join("vault");
    fs::create_dir_all(vault.join(".riddlenote")).unwrap();
    fs::write(vault.join(".riddlenote/vault.id"), b"vault-test-noop").unwrap();
    let db = IndexDb::open(&tmp.path().join("index.db")).unwrap();
    db.init_meta("dev-a", false).unwrap();

    let mut eng = VaultEngine::new(RealFs::new(vault.clone()), RealClock, db);
    eng.startup().unwrap();

    let body = b"# 2026-12-24\n- [x] task 1\n- [x] task 2\n- [ ] task 3\n".to_vec();
    let first = eng
        .client_write(ClientWriteCmd {
            request_id: "w-1".to_string(),
            rel_path: "daily.md".to_string(),
            base_generation: 0,
            bytes: body.clone(),
        })
        .expect("first write");
    assert!(!first.deduplicated);

    let entry_after_first = eng.db.get_live_entry_by_path("daily.md").unwrap().unwrap();
    let vv_after_first = entry_after_first.content_vv.clone();
    let seq_after_first = entry_after_first.local_seq;

    // Writing the exact same bytes with a brand-new request_id must be a complete no-op:
    // deduplicated=true, no VV increment, no local_seq bump, no generation bump.
    let second = eng
        .client_write(ClientWriteCmd {
            request_id: "w-2".to_string(),
            rel_path: "daily.md".to_string(),
            base_generation: first.generation,
            bytes: body,
        })
        .expect("second identical write");
    assert!(second.deduplicated);
    assert_eq!(second.generation, first.generation);

    let entry_after_second = eng.db.get_live_entry_by_path("daily.md").unwrap().unwrap();
    assert_eq!(entry_after_second.content_vv, vv_after_first);
    assert_eq!(entry_after_second.local_seq, seq_after_first);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn merge_crdt_identical_and_no_baseline_never_duplicates_text() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let dir_a = tmp.path().join("dev_a");
    let dir_b = tmp.path().join("dev_b");
    let vault_a = dir_a.join("vault");
    let vault_b = dir_b.join("vault");
    fs::create_dir_all(vault_a.join(".riddlenote")).unwrap();
    fs::create_dir_all(vault_b.join(".riddlenote")).unwrap();
    fs::write(vault_a.join(".riddlenote/vault.id"), b"vault-test-dup").unwrap();
    fs::write(vault_b.join(".riddlenote/vault.id"), b"vault-test-dup").unwrap();

    let key_a = load_or_create_sync_secret_key(&dir_a, "sync_v2.key").unwrap();
    let key_b = load_or_create_sync_secret_key(&dir_b, "sync_v2.key").unwrap();
    let id_a = key_a.public().to_string();
    let id_b = key_b.public().to_string();

    let db_a = IndexDb::open(&dir_a.join("index.db")).unwrap();
    db_a.init_meta(&id_a, false).unwrap();
    let db_b = IndexDb::open(&dir_b.join("index.db")).unwrap();
    db_b.init_meta(&id_b, false).unwrap();

    let eng_a = Arc::new(Mutex::new(VaultEngine::new(
        RealFs::new(vault_a.clone()),
        RealClock,
        db_a,
    )));
    let eng_b = Arc::new(Mutex::new(VaultEngine::new(
        RealFs::new(vault_b.clone()),
        RealClock,
        db_b,
    )));

    let initial = "# 2026-12-24\n- [x] back navigation on mobile\n- [x] excalidraw plugin\n- [ ] create table\n";
    fs::write(vault_a.join("daily.md"), initial).unwrap();
    eng_a.lock().unwrap().startup().unwrap();
    eng_b.lock().unwrap().startup().unwrap();

    let node_a = IrohSyncNode::bind(key_a, eng_a.clone(), None, PeerAccess::default())
        .await
        .unwrap();
    let node_b = IrohSyncNode::bind(key_b, eng_b.clone(), None, PeerAccess::default())
        .await
        .unwrap();

    // Initial sync A -> B so both share the exact same file_id.
    let addr_a = node_a.endpoint().addr();
    let addr_b = node_b.endpoint().addr();
    node_b.sync_with_peer(addr_a.clone(), "share-dup").await.unwrap();
    assert_eq!(fs::read_to_string(vault_b.join("daily.md")).unwrap(), initial);

    // Delete `.riddlenote/baselines/` on both sides to simulate a missing baseline,
    // then make concurrent edits on both A and B (same header/tasks + 1 extra line each).
    let _ = fs::remove_dir_all(vault_a.join(".riddlenote/baselines"));
    let _ = fs::remove_dir_all(vault_b.join(".riddlenote/baselines"));

    let edit_a = format!("{initial}- [ ] task from A\n");
    let edit_b = format!("{initial}- [ ] task from B\n");
    fs::write(vault_a.join("daily.md"), &edit_a).unwrap();
    fs::write(vault_b.join("daily.md"), &edit_b).unwrap();
    eng_a.lock().unwrap().rescan().unwrap();
    eng_b.lock().unwrap().rescan().unwrap();

    // Sync multiple rounds both directions: must converge with ZERO duplication of the header/tasks.
    node_b.sync_with_peer(addr_a.clone(), "share-dup").await.unwrap();
    node_a.sync_with_peer(addr_b.clone(), "share-dup").await.unwrap();
    node_b.sync_with_peer(addr_a, "share-dup").await.unwrap();

    let final_a = fs::read_to_string(vault_a.join("daily.md")).unwrap();
    let final_b = fs::read_to_string(vault_b.join("daily.md")).unwrap();
    assert_eq!(final_a, final_b, "A and B must converge to identical text");
    assert_eq!(
        final_a.matches("# 2026-12-24").count(),
        1,
        "header must appear exactly once (no T+T duplication): {final_a:?}"
    );
    assert!(final_a.contains("- [ ] task from A"));
    assert!(final_a.contains("- [ ] task from B"));

    node_a.shutdown().await;
    node_b.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_and_reenable_enter_join_mode_preserves_crdt_and_local_edits() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let dir_a = tmp.path().join("dev_a");
    let dir_b = tmp.path().join("dev_b");
    let vault_a = dir_a.join("vault");
    let vault_b = dir_b.join("vault");
    fs::create_dir_all(vault_a.join(".riddlenote")).unwrap();
    fs::create_dir_all(vault_b.join(".riddlenote")).unwrap();
    fs::write(vault_a.join(".riddlenote/vault.id"), b"vault-test-stop").unwrap();
    fs::write(vault_b.join(".riddlenote/vault.id"), b"vault-test-stop").unwrap();

    let key_a = load_or_create_sync_secret_key(&dir_a, "sync_v2.key").unwrap();
    let key_b = load_or_create_sync_secret_key(&dir_b, "sync_v2.key").unwrap();
    let id_a = key_a.public().to_string();
    let id_b = key_b.public().to_string();

    let db_a = IndexDb::open(&dir_a.join("index.db")).unwrap();
    db_a.init_meta(&id_a, false).unwrap();
    let db_b = IndexDb::open(&dir_b.join("index.db")).unwrap();
    db_b.init_meta(&id_b, false).unwrap();

    let eng_a = Arc::new(Mutex::new(VaultEngine::new(
        RealFs::new(vault_a.clone()),
        RealClock,
        db_a,
    )));
    let eng_b = Arc::new(Mutex::new(VaultEngine::new(
        RealFs::new(vault_b.clone()),
        RealClock,
        db_b,
    )));

    fs::write(vault_a.join("note.md"), "v1 shared\n").unwrap();
    eng_a.lock().unwrap().startup().unwrap();
    eng_b.lock().unwrap().startup().unwrap();

    let node_a = IrohSyncNode::bind(key_a, eng_a.clone(), None, PeerAccess::default())
        .await
        .unwrap();
    let node_b = IrohSyncNode::bind(key_b, eng_b.clone(), None, PeerAccess::default())
        .await
        .unwrap();

    // Initial sync: both A and B have `note.md` with shared file_id & VV.
    let addr_a = node_a.endpoint().addr();
    let addr_b = node_b.endpoint().addr();
    node_b.sync_with_peer(addr_a.clone(), "share-stop").await.unwrap();
    assert_eq!(fs::read_to_string(vault_b.join("note.md")).unwrap(), "v1 shared\n");

    // Simulate B stopping sync, editing `note.md` locally while stopped, then re-enabling
    // sync via `enter_join_mode()` (which `collab_mount_share` invokes on re-scan/merge).
    let b_local_edit = "v1 shared\nv2 edited on B while sync was stopped\n";
    fs::write(vault_b.join("note.md"), b_local_edit).unwrap();
    eng_b.lock().unwrap().enter_join_mode().unwrap();

    // Sync B <-> A: B's local edit MUST win (NOT be overwritten by A's stale v1)
    // and ZERO `.sync-conflict-` files may be created!
    node_b.sync_with_peer(addr_a, "share-stop").await.unwrap();
    node_a.sync_with_peer(addr_b, "share-stop").await.unwrap();

    assert_eq!(
        fs::read_to_string(vault_b.join("note.md")).unwrap(),
        b_local_edit,
        "B's edit made while sync was stopped must not be overwritten"
    );
    assert_eq!(
        fs::read_to_string(vault_a.join("note.md")).unwrap(),
        b_local_edit,
        "A must receive B's edit cleanly after re-enabling sync"
    );
    let conflict_files: Vec<_> = fs::read_dir(&vault_b)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().contains("sync-conflict"))
        .collect();
    assert!(
        conflict_files.is_empty(),
        "must not create conflict files on stop->re-enable: {conflict_files:?}"
    );

    node_a.shutdown().await;
    node_b.shutdown().await;
}
