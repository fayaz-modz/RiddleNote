//! Two-engine integration tests: real iroh endpoints, real iroh-docs
//! replication, real disk materialization — the same service calls the
//! Tauri commands and the headless daemon use (`collab_get_state`,
//! `collab_save_share`, `collab_sync_now`, `collab_open_doc`,
//! `collab_send_doc_update`, `notify_local_deletes`).
//!
//! Covered edge cases:
//! - files created on the owner *before* a peer ever joined sync to it;
//! - live-collab (Yjs) edits propagate in both directions;
//! - simultaneous divergent disk edits on both peers converge without
//!   silent data loss (merged content or a preserved copy);
//! - deletes propagate via tombstones and do not respawn.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use yrs::updates::decoder::Decode as _;
use yrs::updates::encoder::Encode as _;
use yrs::{ReadTxn, StateVector, Transact as _};

use super::crdt::{apply_text_diff, doc_text};
use super::host::{CollabHost, MemoryCollabHost};
use super::*;

const SHARE_ID: &str = "share-integration-1";
const SYNC_TIMEOUT: Duration = Duration::from_secs(120);

/// Heavy two-endpoint tests serialize against each other: creating many
/// iroh endpoints at once makes relay discovery flaky (observed timeouts
/// at 2-way parallelism while serial runs pass in seconds).
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct Peer {
    #[allow(dead_code)]
    base: PathBuf,
    vault: String,
    host: Arc<dyn CollabHost>,
    engine: CollabEngine,
    node_id: String,
    name: String,
}

async fn make_peer(base: &Path, name: &str) -> Peer {
    let dir = base.join(name);
    let data_dir = dir.join("data");
    let vault_dir = dir.join("vault");
    std::fs::create_dir_all(&data_dir).unwrap();
    std::fs::create_dir_all(&vault_dir).unwrap();
    let mut mem = MemoryCollabHost::new(data_dir);
    mem.device_name = name.to_string();
    let host: Arc<dyn CollabHost> = Arc::new(mem);
    let engine = CollabEngine::default();
    let vault = vault_dir.to_string_lossy().to_string();
    let resp = collab_get_state(host.clone(), &engine, vault.clone(), Some(name.to_string()), Some("orbit-01".to_string()))
        .await
        .expect("collab_get_state");
    Peer {
        base: dir,
        vault,
        host,
        engine,
        node_id: resp.local_node_id,
        name: name.to_string(),
    }
}

fn perm(node_id: &str, name: &str) -> SharePeerPermission {
    SharePeerPermission {
        node_id: node_id.to_string(),
        name: name.to_string(),
        role: "editor".to_string(),
        allowed_paths: Vec::new(),
    }
}

fn share_entry(owner_id: &str, owner_name: &str, peers: Vec<SharePeerPermission>) -> ShareEntry {
    ShareEntry {
        id: SHARE_ID.to_string(),
        name: "Vault".to_string(),
        scope: ShareScope::Vault,
        target_path: String::new(),
        topic_id: "ab".repeat(32),
        owner_node_id: owner_id.to_string(),
        owner_name: owner_name.to_string(),
        share_media: false,
        peers,
        local_root: String::new(),
        created_at: now_unix_secs(),
        namespace_id: String::new(),
        doc_ticket: String::new(),
        owner_author_id: String::new(),
    }
}

fn write_vault_file(peer: &Peer, rel: &str, content: &str) {
    let path = Path::new(&peer.vault).join(rel);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(&path, content).unwrap();
}

fn read_vault_file(peer: &Peer, rel: &str) -> Option<String> {
    std::fs::read_to_string(Path::new(&peer.vault).join(rel)).ok()
}

async fn sync_round(a: &Peer, b: &Peer) {
    let _ = collab_sync_now(a.host.clone(), &a.engine, a.vault.clone(), SHARE_ID.to_string()).await;
    let _ = collab_sync_now(b.host.clone(), &b.engine, b.vault.clone(), SHARE_ID.to_string()).await;
}

/// Poll sync rounds on both peers until `check` returns true or we time out.
async fn wait_until<F, Fut>(a: &Peer, b: &Peer, what: &str, mut check: F)
where
    F: FnMut() -> Fut,
    Fut: Future<Output = bool>,
{
    let deadline = std::time::Instant::now() + SYNC_TIMEOUT;
    loop {
        sync_round(a, b).await;
        if check().await {
            return;
        }
        if std::time::Instant::now() > deadline {
            panic!("timed out after {SYNC_TIMEOUT:?} waiting for: {what}");
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

/// Create A (owner) and B, share A's whole vault to B, and wait until
/// B's vault mirrors the files A had *before* B joined.
async fn setup_synced_pair(test_name: &str) -> (Peer, Peer, PathBuf) {
    let base = std::env::temp_dir().join(format!(
        "rn-it-{test_name}-{}-{}",
        std::process::id(),
        now_unix_secs()
    ));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();

    let a = make_peer(&base, "device-a").await;
    // Files introduced on the owner before the peer joins («offline» from B's view).
    write_vault_file(&a, "note.md", "# Hello\nfrom A\n");
    write_vault_file(&a, "offline.md", "created before B joined\n");
    write_vault_file(&a, "sub/deep.md", "nested\n");

    let b = make_peer(&base, "device-b").await;

    let share_a = share_entry(&a.node_id, &a.name, vec![perm(&b.node_id, &b.name)]);
    let resp_a = collab_save_share(a.host.clone(), &a.engine, a.vault.clone(), share_a)
        .await
        .expect("A save_share");
    let full_share = resp_a
        .shares
        .iter()
        .find(|s| s.id == SHARE_ID)
        .expect("share in A state response")
        .clone();
    assert!(!full_share.doc_ticket.is_empty(), "owner share must carry a doc ticket");
    assert!(!full_share.namespace_id.is_empty());

    // B mounts the same share (peers list now contains the owner).
    let mut share_b = full_share.clone();
    share_b.peers = vec![perm(&a.node_id, &a.name)];
    collab_save_share(b.host.clone(), &b.engine, b.vault.clone(), share_b)
        .await
        .expect("B save_share");

    wait_until(&a, &b, "initial file sync A->B", || async {
        read_vault_file(&b, "note.md").as_deref() == Some("# Hello\nfrom A\n")
            && read_vault_file(&b, "offline.md").as_deref() == Some("created before B joined\n")
            && read_vault_file(&b, "sub/deep.md").as_deref() == Some("nested\n")
    })
    .await;

    (a, b, base)
}

fn cleanup(base: &Path) {
    let _ = std::fs::remove_dir_all(base);
}

fn text_of(init: &CollabDocInit) -> String {
    let doc = yrs::Doc::new();
    if let Ok(bytes) = BASE64.decode(&init.update_b64) {
        if let Ok(update) = yrs::Update::decode_v1(&bytes) {
            let _ = doc.transact_mut().apply_update(update);
        }
    }
    doc_text(&doc)
}

/// Build a Yjs update that transforms the documented state into `next_text`.
fn craft_update(init: &CollabDocInit, next_text: &str) -> String {
    let doc = yrs::Doc::new();
    let bytes = BASE64.decode(&init.update_b64).expect("decode update");
    let update = yrs::Update::decode_v1(&bytes).expect("decode yrs update");
    doc.transact_mut().apply_update(update).expect("apply update");
    assert!(apply_text_diff(&doc, next_text), "text should change");
    let sv_bytes = BASE64.decode(&init.state_vector_b64).expect("decode sv");
    let sv = StateVector::decode_v1(&sv_bytes).expect("decode state vector");
    let delta = doc.transact().encode_state_as_update_v1(&sv);
    BASE64.encode(delta)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn files_created_before_peer_joined_sync_after_join() {
    let _serial = SERIAL.lock().await;
    // setup_synced_pair already asserts the pre-join files arrived on B;
    // additionally verify a file created on B propagates back to A.
    let (a, b, base) = setup_synced_pair("prejoin").await;
    write_vault_file(&b, "from-b.md", "written on B\n");
    wait_until(&a, &b, "file sync B->A", || async {
        read_vault_file(&a, "from-b.md").as_deref() == Some("written on B\n")
    })
    .await;
    cleanup(&base);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn live_collab_doc_updates_propagate_both_ways() {
    let _serial = SERIAL.lock().await;
    let (a, b, base) = setup_synced_pair("livedoc").await;

    // A opens/seed-creates the live doc.
    let init_a = collab_open_doc(
        a.host.clone(),
        &a.engine,
        a.vault.clone(),
        SHARE_ID.to_string(),
        "live.md".to_string(),
        "hello".to_string(),
    )
    .await
    .expect("A open_doc");
    assert_eq!(text_of(&init_a), "hello");

    // B eventually sees the seeded content. (Manual loop so we can keep
    // the latest CollabDocInit for crafting B's update below.)
    let mut init_b = collab_open_doc(
        b.host.clone(),
        &b.engine,
        b.vault.clone(),
        SHARE_ID.to_string(),
        "live.md".to_string(),
        String::new(),
    )
    .await
    .expect("B open_doc");
    {
        let deadline = std::time::Instant::now() + SYNC_TIMEOUT;
        loop {
            if text_of(&init_b).contains("hello") {
                break;
            }
            if std::time::Instant::now() > deadline {
                panic!("timed out waiting for seeded live doc to reach B");
            }
            sync_round(&a, &b).await;
            if let Ok(init) = collab_open_doc(
                b.host.clone(),
                &b.engine,
                b.vault.clone(),
                SHARE_ID.to_string(),
                "live.md".to_string(),
                String::new(),
            )
            .await
            {
                init_b = init;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }

    // B edits (append) and publishes via the doc-update path.
    let update_b = craft_update(&init_b, "hello world");
    collab_send_doc_update(
        b.host.clone(),
        &b.engine,
        b.vault.clone(),
        "live.md".to_string(),
        SHARE_ID.to_string(),
        update_b,
    )
    .await
    .expect("B send_doc_update");

    wait_until(&a, &b, "B edit reaches A", || async {
        match collab_open_doc(
            a.host.clone(),
            &a.engine,
            a.vault.clone(),
            SHARE_ID.to_string(),
            "live.md".to_string(),
            String::new(),
        )
        .await
        {
            Ok(init) => text_of(&init).contains("hello world"),
            Err(_) => false,
        }
    })
    .await;

    // A edits in the other direction; B must observe it too.
    let init_a2 = collab_open_doc(
        a.host.clone(),
        &a.engine,
        a.vault.clone(),
        SHARE_ID.to_string(),
        "live.md".to_string(),
        String::new(),
    )
    .await
    .expect("A reopen");
    let update_a = craft_update(&init_a2, "hello world!");
    collab_send_doc_update(
        a.host.clone(),
        &a.engine,
        a.vault.clone(),
        "live.md".to_string(),
        SHARE_ID.to_string(),
        update_a,
    )
    .await
    .expect("A send_doc_update");

    wait_until(&a, &b, "A edit reaches B", || async {
        match collab_open_doc(
            b.host.clone(),
            &b.engine,
            b.vault.clone(),
            SHARE_ID.to_string(),
            "live.md".to_string(),
            String::new(),
        )
        .await
        {
            Ok(init) => text_of(&init).contains("hello world!"),
            Err(_) => false,
        }
    })
    .await;

    cleanup(&base);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn simultaneous_offline_edits_converge_without_silent_loss() {
    let _serial = SERIAL.lock().await;
    let (a, b, base) = setup_synced_pair("conflict").await;

    write_vault_file(&a, "shared.md", "base\n");
    wait_until(&a, &b, "shared.md initial sync", || async {
        read_vault_file(&b, "shared.md").as_deref() == Some("base\n")
    })
    .await;

    // Both sides edit the same file divergently before syncing again.
    write_vault_file(&a, "shared.md", "base\nfrom A\n");
    write_vault_file(&b, "shared.md", "base\nfrom B\n");

    wait_until(&a, &b, "divergent edits converge", || async {
        let ca = read_vault_file(&a, "shared.md");
        let cb = read_vault_file(&b, "shared.md");
        ca.is_some() && ca == cb
    })
    .await;

    let converged = read_vault_file(&a, "shared.md").expect("converged content");
    assert!(converged.contains("base"), "base content preserved: {converged:?}");

    let has_both = converged.contains("from A") && converged.contains("from B");
    if !has_both {
        // Acceptable alternative: the losing side is preserved verbatim in
        // some other file in one of the vaults (conflict copy).
        let missing = if converged.contains("from A") { "from B" } else { "from A" };
        fn any_file_contains(vault: &str, needle: &str) -> bool {
            fn walk(dir: &Path, needle: &str) -> bool {
                let Ok(entries) = std::fs::read_dir(dir) else { return false };
                for e in entries.flatten() {
                    let p = e.path();
                    if p.is_dir() {
                        if walk(&p, needle) {
                            return true;
                        }
                    } else if std::fs::read_to_string(&p).map(|c| c.contains(needle)).unwrap_or(false) {
                        return true;
                    }
                }
                false
            }
            walk(Path::new(vault), needle)
        }
        assert!(
            any_file_contains(&a.vault, missing) || any_file_contains(&b.vault, missing),
            "divergent edit '{missing}' must be merged or preserved in a copy; converged={converged:?}"
        );
    }

    cleanup(&base);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn delete_propagates_and_does_not_respawn() {
    let _serial = SERIAL.lock().await;
    let (a, b, base) = setup_synced_pair("delete").await;

    write_vault_file(&a, "del.md", "to be deleted\n");
    wait_until(&a, &b, "del.md initial sync", || async {
        read_vault_file(&b, "del.md").as_deref() == Some("to be deleted\n")
    })
    .await;

    // Delete on A the same way the vault commands do it.
    std::fs::remove_file(Path::new(&a.vault).join("del.md")).unwrap();
    notify_local_deletes(&a.engine, &a.host, &a.vault, &[("del.md".to_string(), false)])
        .await;

    // Remote deletes do not auto-apply: B receives a pending
    // incoming_deletes notice and must explicitly accept it.
    wait_until(&a, &b, "delete notice reaches B", || async {
        let state = load_collab_file(&b.vault).unwrap_or_default();
        state
            .incoming_deletes
            .iter()
            .any(|d| d.rel_path == "del.md" && d.status == "pending")
    })
    .await;
    assert!(read_vault_file(&b, "del.md").is_some(), "file must survive until B accepts the delete");
    let notice_id = {
        let state = load_collab_file(&b.vault).unwrap();
        state.incoming_deletes.iter().find(|d| d.rel_path == "del.md").unwrap().id.clone()
    };
    collab_respond_delete_notice(b.host.clone(), &b.engine, b.vault.clone(), notice_id, true)
        .await
        .expect("B accepts delete notice");

    wait_until(&a, &b, "accepted delete applies on B", || async {
        read_vault_file(&b, "del.md").is_none()
    })
    .await;

    // Extra rounds: the tombstone must keep the file gone on both sides.
    for _ in 0..3 {
        sync_round(&a, &b).await;
        tokio::time::sleep(Duration::from_millis(400)).await;
    }
    assert!(read_vault_file(&a, "del.md").is_none(), "del.md respawned on A");
    assert!(read_vault_file(&b, "del.md").is_none(), "del.md respawned on B");

    cleanup(&base);
}
