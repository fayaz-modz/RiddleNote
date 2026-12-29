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
