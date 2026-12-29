//! Real two-node QUIC integration tests for Merge Vault (`join_mode`) after reinstall / node_id change.
//!
//! Exercises real `TempDir` vaults, `RealFs`, `IndexDb` (DELETE + synchronous=FULL), `BaselineStore`,
//! `VaultEngine`, and `IrohSyncNode` over live `riddlenote/sync/2` QUIC connections.

use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};

use rn_sync::actor::VaultEngine;
use rn_sync::baseline::BaselineStore;
use rn_sync::index::IndexDb;
use rn_sync::net::{load_or_create_sync_secret_key, IrohSyncNode, PeerAccess};
use rn_sync::traits::{RealClock, RealFs};

fn list_rel_files(root: &Path) -> Vec<String> {
    fn walk(dir: &Path, base: &Path, out: &mut Vec<String>) {
        let Ok(rd) = fs::read_dir(dir) else { return };
        for entry in rd.flatten() {
            let p = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            if p.is_dir() {
                walk(&p, base, out);
            } else if p.is_file() {
                if let Ok(rel) = p.strip_prefix(base) {
                    out.push(rel.to_string_lossy().replace('\\', "/"));
                }
            }
        }
    }
    let mut out = Vec::new();
    walk(root, root, &mut out);
    out.sort();
    out
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reinstall_merge_vault_converges_both_ways_with_real_conflicts_only() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let dir_a = tmp.path().join("device_a");
    let dir_b = tmp.path().join("device_b_reinstalled");
    let vault_a = dir_a.join("vault");
    let vault_b = dir_b.join("vault");

    fs::create_dir_all(vault_a.join(".riddlenote")).unwrap();
    fs::create_dir_all(vault_b.join(".riddlenote")).unwrap();
    fs::write(vault_a.join(".riddlenote/vault.id"), b"vault-merge-test-1").unwrap();
    fs::write(vault_b.join(".riddlenote/vault.id"), b"vault-merge-test-1").unwrap();

    // 1. Identical files on both A and B -> must adopt silently with ZERO conflict copies.
    fs::create_dir_all(vault_a.join("shared")).unwrap();
    fs::create_dir_all(vault_b.join("shared")).unwrap();
    fs::write(vault_a.join("shared/identical.md"), b"# Identical\nSame content on both.\n").unwrap();
    fs::write(vault_b.join("shared/identical.md"), b"# Identical\nSame content on both.\n").unwrap();

    fs::create_dir_all(vault_a.join("assets")).unwrap();
    fs::create_dir_all(vault_b.join("assets")).unwrap();
    let same_bin = b"\x89PNG\r\n\x1a\nIDENTICAL_BYTES_1234";
    fs::write(vault_a.join("assets/same.bin"), same_bin).unwrap();
    fs::write(vault_b.join("assets/same.bin"), same_bin).unwrap();

    // 2. Unique files on either side -> both must survive and replicate to the other side.
    fs::create_dir_all(vault_a.join("notes")).unwrap();
    fs::create_dir_all(vault_b.join("notes")).unwrap();
    fs::write(vault_a.join("notes/only-on-a.md"), b"Created on A while B was reinstalled\n").unwrap();
    fs::write(vault_b.join("notes/only-on-b.md"), b"Created locally on B before merging\n").unwrap();

    // 3. Real text conflict (no shared baseline) -> must produce a `.sync-conflict-...` copy
    //    preserving B's version while canonical path takes A's version, synced to BOTH sides.
    fs::write(vault_a.join("notes/diverged.md"), b"Version from device A\n").unwrap();
    fs::write(vault_b.join("notes/diverged.md"), b"Version from device B\n").unwrap();

    // 4. Real binary conflict -> must produce a `.sync-conflict-...` copy preserving B's bytes.
    fs::write(vault_a.join("assets/logo.bin"), b"\x89PNG_VERSION_A").unwrap();
    fs::write(vault_b.join("assets/logo.bin"), b"\x89PNG_VERSION_B").unwrap();

    // 5. 3-way mergeable text file WITH a saved baseline in B's `.riddlenote/baselines/` ->
    //    non-overlapping edits on A (top) and B (bottom) must 3-way merge with ZERO conflict copies.
    let base_text = b"header\nmiddle line 1\nmiddle line 2\nfooter\n";
    let base_hash = hex::encode(blake3::hash(base_text).as_bytes());
    let fs_b_setup = RealFs::new(vault_b.clone());
    BaselineStore::record_synced(
        &fs_b_setup,
        "notes/with-baseline.md",
        "prior-file-id",
        &base_hash,
        Some(base_text),
    )
    .expect("record baseline");
    fs::write(
        vault_a.join("notes/with-baseline.md"),
        b"header-edited-on-A\nmiddle line 1\nmiddle line 2\nfooter\n",
    )
    .unwrap();
    fs::write(
        vault_b.join("notes/with-baseline.md"),
        b"header\nmiddle line 1\nmiddle line 2\nfooter-edited-on-B\n",
    )
    .unwrap();

    // Boot Node A (original device).
    let key_a = load_or_create_sync_secret_key(&dir_a, "sync_v2.key").unwrap();
    let db_a = IndexDb::open(&dir_a.join("index.db")).unwrap();
    db_a.init_meta(&key_a.public().to_string(), false).unwrap();
    let mut eng_a = VaultEngine::new(RealFs::new(vault_a.clone()), RealClock, db_a);
    eng_a.startup().unwrap();
    let id_identical_a = eng_a
        .db
        .get_live_entry_by_path("shared/identical.md")
        .unwrap()
        .expect("identical on A")
        .file_id;
    let id_same_bin_a = eng_a
        .db
        .get_live_entry_by_path("assets/same.bin")
        .unwrap()
        .expect("same.bin on A")
        .file_id;
    let shared_a = Arc::new(Mutex::new(eng_a));

    // Boot Node B (reinstalled device with brand-new SecretKey/node_id).
    // Simulate user opening the existing vault locally BEFORE scanning QR & choosing Merge:
    // index.db starts with join_mode=false so local entries have non-empty VVs and random file_ids.
    let key_b = load_or_create_sync_secret_key(&dir_b, "sync_v2.key").unwrap();
    let db_b = IndexDb::open(&dir_b.join("index.db")).unwrap();
    db_b.init_meta(&key_b.public().to_string(), false).unwrap();
    let mut eng_b = VaultEngine::new(RealFs::new(vault_b.clone()), RealClock, db_b);
    eng_b.startup().unwrap();
    assert_ne!(
        eng_b
            .db
            .get_live_entry_by_path("shared/identical.md")
            .unwrap()
            .unwrap()
            .file_id,
        id_identical_a,
        "before merge, B should have an independent local file_id"
    );

    // User scans A's QR and chooses Merge -> `enter_join_mode()` prepares B's index.
    let prepared = eng_b.enter_join_mode().expect("enter_join_mode");
    assert!(prepared >= 6);
    assert!(eng_b.db.get_meta().unwrap().join_mode);
    let shared_b = Arc::new(Mutex::new(eng_b));

    let node_a = IrohSyncNode::bind(key_a, shared_a.clone(), None, PeerAccess::default())
        .await
        .expect("bind A");
    let node_b = IrohSyncNode::bind(key_b, shared_b.clone(), None, PeerAccess::default())
        .await
        .expect("bind B");

    // B initiates Merge Vault sync against A over live QUIC `riddlenote/sync/2`.
    let addr_a = node_a.endpoint().addr();
    node_b
        .sync_with_peer(addr_a.clone(), "share-merge-1")
        .await
        .expect("B->A merge sync");

    // Follow-up sync to ensure full bidirectional convergence.
    node_b
        .sync_with_peer(addr_a, "share-merge-1")
        .await
        .expect("B->A follow-up sync");

    let files_a = list_rel_files(&vault_a);
    let files_b = list_rel_files(&vault_b);
    assert_eq!(files_a, files_b, "both vaults must converge to the exact same file set");

    // 1. Identical files: adopted A's file_id silently, ZERO conflict copies.
    assert!(!files_a.iter().any(|f| f.contains("identical.sync-conflict-")));
    assert!(!files_a.iter().any(|f| f.contains("same.sync-conflict-")));
    assert_eq!(
        shared_b
            .lock()
            .unwrap()
            .db
            .get_live_entry_by_path("shared/identical.md")
            .unwrap()
            .unwrap()
            .file_id,
        id_identical_a
    );
    assert_eq!(
        shared_b
            .lock()
            .unwrap()
            .db
            .get_live_entry_by_path("assets/same.bin")
            .unwrap()
            .unwrap()
            .file_id,
        id_same_bin_a
    );

    // 2. Unique files from both sides exist on both A and B.
    assert_eq!(
        fs::read_to_string(vault_b.join("notes/only-on-a.md")).unwrap(),
        "Created on A while B was reinstalled\n"
    );
    assert_eq!(
        fs::read_to_string(vault_a.join("notes/only-on-b.md")).unwrap(),
        "Created locally on B before merging\n"
    );

    // 3. Real text conflict: canonical path has A's version, and a `.sync-conflict-...` copy has B's version on BOTH vaults.
    assert_eq!(
        fs::read_to_string(vault_a.join("notes/diverged.md")).unwrap(),
        "Version from device A\n"
    );
    assert_eq!(
        fs::read_to_string(vault_b.join("notes/diverged.md")).unwrap(),
        "Version from device A\n"
    );
    let text_conflicts: Vec<&String> = files_a
        .iter()
        .filter(|f| f.starts_with("notes/diverged.sync-conflict-") && f.ends_with(".md"))
        .collect();
    assert_eq!(text_conflicts.len(), 1, "expected exactly 1 text conflict copy, got {text_conflicts:?}");
    assert_eq!(
        fs::read_to_string(vault_a.join(text_conflicts[0])).unwrap(),
        "Version from device B\n"
    );
    assert_eq!(
        fs::read_to_string(vault_b.join(text_conflicts[0])).unwrap(),
        "Version from device B\n"
    );

    // 4. Real binary conflict: canonical path has A's bytes, and a `.sync-conflict-...` copy has B's bytes on BOTH vaults.
    assert_eq!(fs::read(vault_a.join("assets/logo.bin")).unwrap(), b"\x89PNG_VERSION_A");
    assert_eq!(fs::read(vault_b.join("assets/logo.bin")).unwrap(), b"\x89PNG_VERSION_A");
    let bin_conflicts: Vec<&String> = files_a
        .iter()
        .filter(|f| f.starts_with("assets/logo.sync-conflict-") && f.ends_with(".bin"))
        .collect();
    assert_eq!(bin_conflicts.len(), 1, "expected exactly 1 binary conflict copy, got {bin_conflicts:?}");
    assert_eq!(fs::read(vault_a.join(bin_conflicts[0])).unwrap(), b"\x89PNG_VERSION_B");
    assert_eq!(fs::read(vault_b.join(bin_conflicts[0])).unwrap(), b"\x89PNG_VERSION_B");

    // 5. 3-way merge with baseline: merged cleanly on BOTH sides with ZERO conflict copies.
    assert!(!files_a.iter().any(|f| f.contains("with-baseline.sync-conflict-")));
    let expected_merged = "header-edited-on-A\nmiddle line 1\nmiddle line 2\nfooter-edited-on-B\n";
    assert_eq!(
        fs::read_to_string(vault_a.join("notes/with-baseline.md")).unwrap(),
        expected_merged
    );
    assert_eq!(
        fs::read_to_string(vault_b.join("notes/with-baseline.md")).unwrap(),
        expected_merged
    );

    // 6. Zero WAL/SHM sidecars on either index.db.
    assert!(!dir_a.join("index.db-wal").exists());
    assert!(!dir_a.join("index.db-shm").exists());
    assert!(!dir_b.join("index.db-wal").exists());
    assert!(!dir_b.join("index.db-shm").exists());

    node_a.shutdown().await;
    node_b.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reinstall_merge_when_existing_peer_initiates_sync_still_converges_cleanly() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let dir_a = tmp.path().join("a");
    let dir_b = tmp.path().join("b");
    let vault_a = dir_a.join("vault");
    let vault_b = dir_b.join("vault");

    fs::create_dir_all(vault_a.join(".riddlenote")).unwrap();
    fs::create_dir_all(vault_b.join(".riddlenote")).unwrap();
    fs::write(vault_a.join(".riddlenote/vault.id"), b"vault-merge-rev-1").unwrap();
    fs::write(vault_b.join(".riddlenote/vault.id"), b"vault-merge-rev-1").unwrap();
    fs::write(vault_a.join("same.md"), b"identical\n").unwrap();
    fs::write(vault_b.join("same.md"), b"identical\n").unwrap();
    fs::write(vault_a.join("from-a.md"), b"hello from A\n").unwrap();
    fs::write(vault_b.join("from-b.md"), b"hello from B\n").unwrap();

    let key_a = load_or_create_sync_secret_key(&dir_a, "sync_v2.key").unwrap();
    let db_a = IndexDb::open(&dir_a.join("index.db")).unwrap();
    db_a.init_meta(&key_a.public().to_string(), false).unwrap();
    let mut eng_a = VaultEngine::new(RealFs::new(vault_a.clone()), RealClock, db_a);
    eng_a.startup().unwrap();
    let shared_a = Arc::new(Mutex::new(eng_a));

    let key_b = load_or_create_sync_secret_key(&dir_b, "sync_v2.key").unwrap();
    let db_b = IndexDb::open(&dir_b.join("index.db")).unwrap();
    db_b.init_meta(&key_b.public().to_string(), false).unwrap();
    let mut eng_b = VaultEngine::new(RealFs::new(vault_b.clone()), RealClock, db_b);
    eng_b.startup().unwrap();
    eng_b.enter_join_mode().unwrap();
    let shared_b = Arc::new(Mutex::new(eng_b));

    let node_a = IrohSyncNode::bind(key_a, shared_a.clone(), None, PeerAccess::default())
        .await
        .expect("bind A");
    let node_b = IrohSyncNode::bind(key_b, shared_b.clone(), None, PeerAccess::default())
        .await
        .expect("bind B");

    // Existing peer A initiates sync while B is in join_mode:
    // Round 1: B sends empty delta (join_mode guard), receives A's delta, adopts `same.md`, exits join_mode.
    // Round 2: B pushes `from-b.md` to A.
    let addr_b = node_b.endpoint().addr();
    node_a.sync_with_peer(addr_b.clone(), "share-rev-1").await.unwrap();
    node_a.sync_with_peer(addr_b, "share-rev-1").await.unwrap();

    let files_a = list_rel_files(&vault_a);
    let files_b = list_rel_files(&vault_b);
    assert_eq!(files_a, vec!["from-a.md", "from-b.md", "same.md"]);
    assert_eq!(files_b, vec!["from-a.md", "from-b.md", "same.md"]);

    node_a.shutdown().await;
    node_b.shutdown().await;
}
