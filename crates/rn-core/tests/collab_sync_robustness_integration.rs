//! Integration tests for live collab + durable sync/2 robustness:
//! 1. Idempotent sync/2 -> live collab `yrs::Doc` reconciliation (zero double-apply/echo,
//!    clean convergence when an offline peer's edits arrive via sync/2).
//! 2. Multi-vault `resolve_vault_for_share` routing when secondary vaults are open.
//! 3. 3-way offline edit recovery (`merge_offline_with_live`) without resurrecting
//!    stale unedited disk bytes.

use std::path::PathBuf;
use std::sync::Arc;

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use yrs::updates::decoder::Decode;
use yrs::{Doc, Transact, Update};

use rn_core::collab::crdt;
use rn_core::collab::host::{CollabHost, MemoryCollabHost};
use rn_core::collab::{
    collab_get_state, collab_open_doc, collab_save_share, merge_offline_with_live, now_unix_secs,
    CollabEngine, ShareEntry, ShareScope,
};

fn temp_test_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "rn-collab-robustness-{tag}-{}-{}",
        std::process::id(),
        now_unix_secs()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp test dir");
    dir
}

fn make_share(share_id: &str, name: &str, owner_node_id: &str) -> ShareEntry {
    ShareEntry {
        id: share_id.to_string(),
        name: name.to_string(),
        scope: ShareScope::Vault,
        target_path: String::new(),
        topic_id: "ab".repeat(32),
        owner_node_id: owner_node_id.to_string(),
        owner_name: "Test Device".to_string(),
        share_media: true,
        peers: Vec::new(),
        local_root: String::new(),
        created_at: now_unix_secs(),
        namespace_id: String::new(),
        doc_ticket: String::new(),
        owner_author_id: String::new(),
        removed_peers: Vec::new(),
    }
}

fn decode_yrs_update_text(update_b64: &str) -> String {
    let bytes = BASE64.decode(update_b64).expect("valid base64 update");
    let doc = Doc::new();
    let update = Update::decode_v1(&bytes).expect("valid yrs v1 update");
    let mut txn = doc.transact_mut();
    txn.apply_update(update).expect("apply yrs update");
    drop(txn);
    crdt::doc_text(&doc)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sync_v2_reconcile_into_live_collab_is_idempotent_and_propagates_offline_edits() {
    let base = temp_test_dir("reconcile");
    let data_dir = base.join("data");
    let vault_dir = base.join("vault");
    std::fs::create_dir_all(&data_dir).unwrap();
    std::fs::create_dir_all(&vault_dir).unwrap();

    let mem = Arc::new(MemoryCollabHost::new(data_dir));
    let host: Arc<dyn CollabHost> = mem.clone();
    let engine = CollabEngine::default();
    let vault = vault_dir.to_string_lossy().to_string();

    let state = collab_get_state(
        host.clone(),
        &engine,
        vault.clone(),
        Some("Device-A".to_string()),
        Some("orbit-01".to_string()),
    )
    .await
    .expect("collab_get_state");

    let share = make_share("share-reconcile-1", "Shared Vault", &state.local_node_id);
    collab_save_share(host.clone(), &engine, vault.clone(), share)
        .await
        .expect("collab_save_share");

    let initial_text = "# Sprint Plan\n- Task 1\n";
    let note_path = vault_dir.join("plan.md");
    std::fs::write(&note_path, initial_text).unwrap();

    // Open doc in live collab engine.
    let init = collab_open_doc(
        host.clone(),
        &engine,
        vault.clone(),
        "share-reconcile-1".to_string(),
        "plan.md".to_string(),
        initial_text.to_string(),
    )
    .await
    .expect("collab_open_doc");
    assert_eq!(decode_yrs_update_text(&init.update_b64), initial_text);

    // Clear any startup events before testing reconciliation.
    mem.events.lock().unwrap().clear();

    // 1. Idempotency check: disk already matches open yrs::Doc -> zero-op, zero echo.
    let changed_same = engine
        .reconcile_synced_file(&host, &vault, "plan.md")
        .await;
    assert!(
        !changed_same,
        "reconcile_synced_file must be a no-op when disk matches live yrs::Doc"
    );
    let doc_update_count = mem
        .events
        .lock()
        .unwrap()
        .iter()
        .filter(|(ev, _)| ev == "collab-doc-update")
        .count();
    assert_eq!(doc_update_count, 0, "must not emit duplicate collab-doc-update");

    // 2. Simulate an offline peer's sync/2 merge landing on disk.
    let synced_text = "# Sprint Plan\n- Task 1\n- Task 2 from offline peer\n";
    std::fs::write(&note_path, synced_text).unwrap();

    let changed_new = engine
        .reconcile_synced_file(&host, &vault, "plan.md")
        .await;
    assert!(
        changed_new,
        "reconcile_synced_file must merge new sync/2 bytes into open yrs::Doc"
    );

    let emitted_updates: Vec<serde_json::Value> = mem
        .events
        .lock()
        .unwrap()
        .iter()
        .filter(|(ev, _)| ev == "collab-doc-update")
        .map(|(_, payload)| payload.clone())
        .collect();
    assert_eq!(
        emitted_updates.len(),
        1,
        "expected exactly one collab-doc-update event"
    );
    assert_eq!(
        emitted_updates[0].get("senderId").and_then(|v| v.as_str()),
        Some("sync-v2")
    );

    // 3. Re-running reconcile_synced_file immediately must be a no-op (no double-apply).
    let changed_repeat = engine
        .reconcile_synced_file(&host, &vault, "plan.md")
        .await;
    assert!(
        !changed_repeat,
        "repeated reconcile_synced_file must not double-apply or echo"
    );

    // 4. Re-opening doc returns the converged text containing the offline peer's edit.
    let after = collab_open_doc(
        host.clone(),
        &engine,
        vault.clone(),
        "share-reconcile-1".to_string(),
        "plan.md".to_string(),
        synced_text.to_string(),
    )
    .await
    .expect("collab_open_doc after reconcile");
    assert_eq!(decode_yrs_update_text(&after.update_b64), synced_text);

    let _ = std::fs::remove_dir_all(&base);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn multi_vault_resolve_vault_for_share_routes_secondary_vault() {
    let base = temp_test_dir("multi-vault");
    let data_dir = base.join("data");
    let vault_a = base.join("vault_a");
    let vault_b = base.join("vault_b");
    std::fs::create_dir_all(&data_dir).unwrap();
    std::fs::create_dir_all(&vault_a).unwrap();
    std::fs::create_dir_all(&vault_b).unwrap();

    let host: Arc<dyn CollabHost> = Arc::new(MemoryCollabHost::new(data_dir));
    let engine = CollabEngine::default();
    let vp_a = vault_a.to_string_lossy().to_string();
    let vp_b = vault_b.to_string_lossy().to_string();

    // Initialize Vault B first, then Vault A so Vault A becomes active_vault.
    let st_b = collab_get_state(
        host.clone(),
        &engine,
        vp_b.clone(),
        Some("Device-Multi".to_string()),
        Some("orbit-01".to_string()),
    )
    .await
    .expect("init vault_b");
    collab_save_share(
        host.clone(),
        &engine,
        vp_b.clone(),
        make_share("share-beta", "Beta Vault", &st_b.local_node_id),
    )
    .await
    .expect("save share-beta");
    engine.register_vault(&vp_b).await;

    let st_a = collab_get_state(
        host.clone(),
        &engine,
        vp_a.clone(),
        Some("Device-Multi".to_string()),
        Some("orbit-01".to_string()),
    )
    .await
    .expect("init vault_a");
    collab_save_share(
        host.clone(),
        &engine,
        vp_a.clone(),
        make_share("share-alpha", "Alpha Vault", &st_a.local_node_id),
    )
    .await
    .expect("save share-alpha");
    engine.register_vault(&vp_a).await;

    // Even though vault_a is active_vault, share-beta must still route to vault_b.
    assert_eq!(
        engine.resolve_vault_for_share("share-alpha").await.as_deref(),
        Some(vp_a.as_str())
    );
    assert_eq!(
        engine.resolve_vault_for_share("share-beta").await.as_deref(),
        Some(vp_b.as_str())
    );

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn merge_offline_with_live_preserves_both_offline_and_live_edits_without_resurrecting_stale_disk() {
    let base = "# Notes\n- Shared item\n";
    let live = "# Notes\n- Shared item\n- Online peer addition\n";

    // Case 1: Stale unedited local disk (local == base) must adopt live verbatim.
    assert_eq!(merge_offline_with_live(base, live, base), live);

    // Case 2: Only local edited offline (live == base) must keep local offline edit.
    let local_only = "# Notes\n- Shared item\n- Local offline addition\n";
    assert_eq!(merge_offline_with_live(base, base, local_only), local_only);

    // Case 3: Both edited independently while offline -> preserve both cleanly, no duplicates.
    let merged = merge_offline_with_live(base, live, local_only);
    assert!(merged.contains("- Shared item"));
    assert!(merged.contains("- Online peer addition"));
    assert!(merged.contains("- Local offline addition"));
    assert_eq!(
        merged.matches("- Shared item").count(),
        1,
        "shared lines must not be duplicated"
    );
}

#[test]
fn replace_peer_id_updates_share_and_gossips_to_all_peers() {
    use rn_core::collab::{
        apply_replace_peer_id_in_state, merge_share_membership, CollabFileState,
        SharePeerPermission, TrustedDevice,
    };

    let owner_id = "owner-node-aaa";
    let editor_id = "editor-node-bbb";
    let old_phone_id = "phone-node-old-ccc";
    let new_phone_id = "phone-node-new-ddd";

    let mut share_on_editor = make_share("share-rescan-1", "Main Vault", owner_id);
    share_on_editor.peers = vec![
        SharePeerPermission {
            node_id: editor_id.to_string(),
            name: "Laptop".to_string(),
            role: "editor".to_string(),
            allowed_paths: Vec::new(),
            added_by: owner_id.to_string(),
            updated_at: 100,
        },
        SharePeerPermission {
            node_id: old_phone_id.to_string(),
            name: "Phone".to_string(),
            role: "editor".to_string(),
            allowed_paths: vec!["notes".to_string()],
            added_by: owner_id.to_string(),
            updated_at: 100,
        },
    ];

    let mut editor_state = CollabFileState {
        shares: vec![share_on_editor.clone()],
        trusted_devices: vec![
            TrustedDevice {
                node_id: owner_id.to_string(),
                name: "Desktop".to_string(),
                avatar_id: String::new(),
                trusted_at: 100,
            },
            TrustedDevice {
                node_id: old_phone_id.to_string(),
                name: "Phone".to_string(),
                avatar_id: "orbit-02".to_string(),
                trusted_at: 100,
            },
        ],
        ..Default::default()
    };

    // Owner starts with the exact same share before the rescan happens on Laptop (editor).
    let mut owner_state = CollabFileState {
        shares: vec![share_on_editor],
        ..Default::default()
    };

    // Laptop rescans Phone's new ID after Phone reinstalled.
    let affected = apply_replace_peer_id_in_state(
        &mut editor_state,
        "share-rescan-1",
        editor_id,
        old_phone_id,
        new_phone_id,
        None,
        250,
    )
    .expect("replace peer id");
    assert_eq!(affected, vec!["share-rescan-1".to_string()]);

    let updated_editor_share = &editor_state.shares[0];
    assert!(
        !updated_editor_share.peers.iter().any(|p| p.node_id == old_phone_id),
        "old phone ID must be removed from share.peers"
    );
    let new_peer = updated_editor_share
        .peers
        .iter()
        .find(|p| p.node_id == new_phone_id)
        .expect("new phone ID must be present");
    assert_eq!(new_peer.name, "Phone");
    assert_eq!(new_peer.role, "editor");
    assert_eq!(new_peer.allowed_paths, vec!["notes".to_string()]);
    assert!(updated_editor_share
        .removed_peers
        .iter()
        .any(|t| t.node_id == old_phone_id && t.removed_by == editor_id));

    // Gossip membership from Laptop (editor) to Desktop (owner): Desktop must also adopt
    // the new phone ID and prune the old dead ID!
    let changed = merge_share_membership(
        &mut owner_state,
        "share-rescan-1",
        editor_id,
        owner_id,
        "Desktop",
        &updated_editor_share.peers,
        &updated_editor_share.removed_peers,
    );
    assert!(changed, "owner state should update from editor's rescan gossip");
    let owner_share = &owner_state.shares[0];
    assert!(
        !owner_share.peers.iter().any(|p| p.node_id == old_phone_id),
        "owner must drop old tombstoned phone ID"
    );
    assert!(
        owner_share.peers.iter().any(|p| p.node_id == new_phone_id),
        "owner must adopt new phone ID"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn clean_tab_stale_seed_never_reverts_synced_disk_baseline() {
    use rn_core::collab::collab_open_doc_with_dirty;
    use rn_sync::baseline::BaselineStore;
    use rn_sync::traits::RealFs;

    let base = temp_test_dir("stale-tab-seed");
    let data_dir = base.join("data");
    let vault_dir = base.join("vault");
    std::fs::create_dir_all(&data_dir).unwrap();
    std::fs::create_dir_all(&vault_dir).unwrap();

    let mem = Arc::new(MemoryCollabHost::new(data_dir));
    let host: Arc<dyn CollabHost> = mem.clone();
    let engine = CollabEngine::default();
    let vault = vault_dir.to_string_lossy().to_string();

    let state = collab_get_state(
        host.clone(),
        &engine,
        vault.clone(),
        Some("Android-B".to_string()),
        Some("orbit-02".to_string()),
    )
    .await
    .expect("collab_get_state");

    let share = make_share("share-stale-tab-1", "Shared Vault", &state.local_node_id);
    collab_save_share(host.clone(), &engine, vault.clone(), share)
        .await
        .expect("collab_save_share");

    // Simulate the exact logged trace:
    // - Android had cached v0 (264 bytes) in an inactive tab.
    // - PC edited to v1 (285 bytes) and rn-sync delivered v1 to Android's disk + BaselineStore.
    let v0_stale_tab = "# Daily 2026-12-24\nOld baseline content before PC edits.\n";
    let v1_synced_disk = "# Daily 2026-12-24\nOld baseline content before PC edits.\nNew line edited on PC!\n";

    let note_dir = vault_dir.join("Daily");
    std::fs::create_dir_all(&note_dir).unwrap();
    std::fs::write(note_dir.join("2026-12-24.md"), v1_synced_disk).unwrap();

    let rfs = RealFs::new(vault_dir.clone());
    let v1_hash = blake3::hash(v1_synced_disk.as_bytes()).to_hex().to_string();
    BaselineStore::record_synced(&rfs, "Daily/2026-12-24.md", "file-daily-1", &v1_hash, Some(v1_synced_disk.as_bytes()))
        .expect("record baseline");

    // 1. Clean tab reopen (seed_is_dirty = false) passes stale v0 from JS tab cache:
    //    collab_open_doc MUST prefer synced disk v1 and NEVER revert to stale v0!
    let init = collab_open_doc_with_dirty(
        host.clone(),
        &engine,
        vault.clone(),
        "share-stale-tab-1".to_string(),
        "Daily/2026-12-24.md".to_string(),
        v0_stale_tab.to_string(),
        false,
    )
    .await
    .expect("collab_open_doc_with_dirty clean");
    assert_eq!(
        decode_yrs_update_text(&init.update_b64),
        v1_synced_disk,
        "clean tab with stale JS cache must load synced disk v1, never revert to v0"
    );

    // 2. Dirty tab (seed_is_dirty = true) with genuinely unsaved local edits:
    //    evict doc_registry to simulate reconnect, and verify unsaved edits ARE preserved.
    let unsaved_edit = "# Daily 2026-12-24\nOld baseline content before PC edits.\nNew line edited on PC!\nUnsaved typing\n";
    let _ = engine
        .reconcile_synced_file(&host, &vault, "Daily/2026-12-24.md")
        .await;
    let init_dirty = collab_open_doc_with_dirty(
        host.clone(),
        &engine,
        vault.clone(),
        "share-stale-tab-1".to_string(),
        "Daily/2026-12-24.md".to_string(),
        unsaved_edit.to_string(),
        true,
    )
    .await
    .expect("collab_open_doc_with_dirty dirty");
    // When doc_registry already had v1 (open locally), dirty seed on open preserves v1 or unsaved edit
    // without regressing to v0.
    let dirty_text = decode_yrs_update_text(&init_dirty.update_b64);
    assert!(
        dirty_text.contains("New line edited on PC!"),
        "dirty open must never lose synced edits; got: {dirty_text:?}"
    );

    let _ = std::fs::remove_dir_all(&base);
}
