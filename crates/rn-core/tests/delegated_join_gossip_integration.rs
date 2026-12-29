//! Real 3-node (A/B/C) integration tests for delegated join while owner A is offline
//! and transitive v2 membership gossip when C is offline and A & B sync.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;

use rn_core::collab::host::{CollabHost, MemoryCollabHost};
use rn_core::collab::{
    collab_get_state, collab_join_status, collab_mount_share, collab_request_join,
    collab_respond_join, collab_save_share, load_collab_file, merge_share_membership,
    now_unix_secs, CollabEngine, CollabFileState, RemovedPeerTombstone, ShareEntry,
    SharePeerPermission, ShareScope,
};

const SHARE_ID: &str = "share-delegated-abc-1";

struct TestPeer {
    data_dir: PathBuf,
    vault: String,
    host: Arc<dyn CollabHost>,
    engine: CollabEngine,
    node_id: String,
    name: String,
}

async fn boot_peer(base: &Path, name: &str) -> TestPeer {
    let dir = base.join(name);
    let data_dir = dir.join("data");
    let vault_dir = dir.join("vault");
    std::fs::create_dir_all(&data_dir).unwrap();
    std::fs::create_dir_all(&vault_dir).unwrap();
    boot_peer_existing(data_dir, vault_dir, name).await
}

async fn boot_peer_existing(data_dir: PathBuf, vault_dir: PathBuf, name: &str) -> TestPeer {
    let mut mem = MemoryCollabHost::new(data_dir.clone());
    mem.device_name = name.to_string();
    let host: Arc<dyn CollabHost> = Arc::new(mem);
    let engine = CollabEngine::default();
    let vault = vault_dir.to_string_lossy().to_string();
    let resp = collab_get_state(
        host.clone(),
        &engine,
        vault.clone(),
        Some(name.to_string()),
        Some("orbit-01".to_string()),
    )
    .await
    .expect("collab_get_state");
    if let Ok(ep) = engine.shared_endpoint(&host).await {
        let _ = tokio::time::timeout(Duration::from_secs(10), ep.online()).await;
    }
    TestPeer {
        data_dir,
        vault,
        host,
        engine,
        node_id: resp.local_node_id,
        name: name.to_string(),
    }
}

fn build_invite_uri(
    share_id: &str,
    share_name: &str,
    owner_node_id: &str,
    owner_name: &str,
    inviter_node_id: &str,
    inviter_name: &str,
) -> String {
    let payload = serde_json::json!({
        "id": share_id,
        "name": share_name,
        "scope": "vault",
        "targetPath": "",
        "topicId": "cd".repeat(32),
        "ownerNodeId": owner_node_id,
        "ownerName": owner_name,
        "inviterNodeId": inviter_node_id,
        "inviterName": inviter_name,
        "shareMedia": true,
    });
    let encoded = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&payload).unwrap());
    format!("riddlenote://share/{encoded}")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn delegated_join_while_owner_offline_and_transitive_membership_gossip() {
    let base = std::env::temp_dir().join(format!(
        "rn-delegated-join-abc-{}-{}",
        std::process::id(),
        now_unix_secs()
    ));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();

    // 1. Boot A (Owner) and B (Editor).
    let a = boot_peer(&base, "Device-A-Owner").await;
    let b = boot_peer(&base, "Device-B-Editor").await;
    let a_node_id = a.node_id.clone();
    let a_data_dir = a.data_dir.clone();
    let a_vault_dir = PathBuf::from(&a.vault);

    // 2. A creates a vault share.
    let share = ShareEntry {
        id: SHARE_ID.to_string(),
        name: "Team Vault".to_string(),
        scope: ShareScope::Vault,
        target_path: String::new(),
        topic_id: "cd".repeat(32),
        owner_node_id: a.node_id.clone(),
        owner_name: a.name.clone(),
        share_media: true,
        peers: Vec::new(),
        local_root: String::new(),
        created_at: now_unix_secs(),
        namespace_id: String::new(),
        doc_ticket: String::new(),
        owner_author_id: String::new(),
        removed_peers: Vec::new(),
    };
    collab_save_share(a.host.clone(), &a.engine, a.vault.clone(), share)
        .await
        .expect("A creates share");

    // 3. B scans A's invite and joins A.
    let invite_from_a = build_invite_uri(
        SHARE_ID,
        "Team Vault",
        &a.node_id,
        &a.name,
        &a.node_id,
        &a.name,
    );
    collab_request_join(
        b.host.clone(),
        &b.engine,
        b.vault.clone(),
        invite_from_a,
        b.name.clone(),
    )
    .await
    .expect("B requests join from A");

    let req_b_id = {
        let st_a = load_collab_file(&a.vault).unwrap();
        st_a.pending_requests
            .iter()
            .find(|r| r.share_id == SHARE_ID && r.requester_node_id == b.node_id)
            .expect("A should have pending join request from B")
            .id
            .clone()
    };
    collab_respond_join(a.host.clone(), &a.engine, a.vault.clone(), req_b_id, true)
        .await
        .expect("A approves B");

    // Wait for B to receive JoinNotify or poll JoinStatus -> accepted.
    for _ in 0..20 {
        let st_b = collab_join_status(b.host.clone(), &b.engine, b.vault.clone(), b.name.clone())
            .await
            .unwrap();
        if st_b.shares.iter().any(|s| s.id == SHARE_ID) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    collab_mount_share(
        b.host.clone(),
        &b.engine,
        b.vault.clone(),
        SHARE_ID.to_string(),
        String::new(),
        None,
        None,
    )
    .await
    .expect("B mounts share");

    eprintln!("[test] step 4: shutting down owner A");
    // 4. OWNER A GOES COMPLETELY OFFLINE.
    a.engine.shutdown().await;
    drop(a);

    // 5. Boot C (New Device). C scans B's invite (inviter = B, owner = A) while A is offline!
    let c = boot_peer(&base, "Device-C-New").await;
    let c_node_id = c.node_id.clone();

    let invite_from_b = build_invite_uri(
        SHARE_ID,
        "Team Vault",
        &a_node_id,
        "Device-A-Owner",
        &b.node_id,
        &b.name,
    );
    collab_request_join(
        c.host.clone(),
        &c.engine,
        c.vault.clone(),
        invite_from_b,
        c.name.clone(),
    )
    .await
    .expect("C requests join from B while A is offline");

    let req_c_id = {
        let st_b = load_collab_file(&b.vault).unwrap();
        st_b.pending_requests
            .iter()
            .find(|r| r.share_id == SHARE_ID && r.requester_node_id == c.node_id)
            .expect("B should receive pending join request from C while owner A is offline")
            .id
            .clone()
    };

    eprintln!("[test] step 6: B approving C while A is offline");
    // 6. B approves C directly while A is offline.
    collab_respond_join(b.host.clone(), &b.engine, b.vault.clone(), req_c_id, true)
        .await
        .expect("B approves C while A is offline");

    // Verify C receives JoinNotify / JoinStatus acceptance from B without A being online.
    let mut c_got_share = false;
    for _ in 0..25 {
        let st_c = collab_join_status(c.host.clone(), &c.engine, c.vault.clone(), c.name.clone())
            .await
            .unwrap();
        if st_c.shares.iter().any(|s| s.id == SHARE_ID) {
            c_got_share = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    assert!(c_got_share, "C must be accepted into the share by B while owner A is offline");

    collab_mount_share(
        c.host.clone(),
        &c.engine,
        c.vault.clone(),
        SHARE_ID.to_string(),
        String::new(),
        None,
        None,
    )
    .await
    .expect("C mounts share");

    let st_c_after = load_collab_file(&c.vault).unwrap();
    let share_c = st_c_after
        .shares
        .iter()
        .find(|s| s.id == SHARE_ID)
        .expect("share on C");
    assert_eq!(share_c.owner_node_id, a_node_id, "C must retain A as true owner");
    assert!(share_c.peers.iter().any(|p| p.node_id == a_node_id), "C must know about A");
    assert!(share_c.peers.iter().any(|p| p.node_id == b.node_id), "C must know about B");
    assert!(share_c.peers.iter().any(|p| p.node_id == c_node_id), "C must know about C");

    eprintln!("[test] step 7: shutting down C");
    // 7. C GOES COMPLETELY OFFLINE.
    c.engine.shutdown().await;
    drop(c);

    eprintln!("[test] step 8: restarting A");
    // 8. A COMES BACK ONLINE (same data_dir -> same SecretKey / node_id).
    let a_restarted = boot_peer_existing(a_data_dir, a_vault_dir, "Device-A-Owner").await;
    assert_eq!(a_restarted.node_id, a_node_id);

    // Before gossip, A does NOT yet know about C.
    let st_a_before = load_collab_file(&a_restarted.vault).unwrap();
    assert!(
        !st_a_before
            .shares
            .iter()
            .find(|s| s.id == SHARE_ID)
            .unwrap()
            .peers
            .iter()
            .any(|p| p.node_id == c_node_id),
        "A should not know about C before syncing with B"
    );

    eprintln!("[test] step 9: A & B exchanging membership gossip");
    // 9. A & B exchange membership gossip while C is offline.
    let mut updated = false;
    let mut last_err = String::new();
    for attempt in 1..=5 {
        match a_restarted
            .engine
            .sync_membership_with_peer(&a_restarted.host, &a_restarted.vault, SHARE_ID, &b.node_id)
            .await
        {
            Ok(true) => {
                updated = true;
                break;
            }
            Ok(false) => {
                // Background gossip may have already converged A's collab.json before this call.
                let already_has_c = load_collab_file(&a_restarted.vault)
                    .ok()
                    .and_then(|st| st.shares.into_iter().find(|s| s.id == SHARE_ID))
                    .map(|sh| sh.peers.iter().any(|p| p.node_id == c_node_id))
                    .unwrap_or(false);
                if already_has_c {
                    updated = true;
                    break;
                }
                last_err = format!("attempt {attempt}: sync_membership_with_peer returned Ok(false)");
            }
            Err(e) => {
                last_err = format!("attempt {attempt}: {e}");
                eprintln!("[test] step 9 retry: {last_err}");
            }
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert!(updated, "A must receive updated membership from B (last_err={last_err})");

    // 10. Verify A now has C in `share.peers` AND `trusted_devices` even though C is offline!
    let st_a_after = load_collab_file(&a_restarted.vault).unwrap();
    let share_a_after = st_a_after
        .shares
        .iter()
        .find(|s| s.id == SHARE_ID)
        .expect("share on A");
    assert!(
        share_a_after.peers.iter().any(|p| p.node_id == c_node_id),
        "A must learn about C via B's membership gossip while C is offline"
    );
    assert!(
        st_a_after
            .trusted_devices
            .iter()
            .any(|d| d.node_id == c_node_id),
        "A must also trust C after membership gossip"
    );

    a_restarted.engine.shutdown().await;
    b.engine.shutdown().await;
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn owner_peer_removal_tombstone_prevents_gossip_resurrection() {
    let mut state_a = CollabFileState::default();
    state_a.shares.push(ShareEntry {
        id: SHARE_ID.to_string(),
        name: "Vault".to_string(),
        scope: ShareScope::Vault,
        target_path: String::new(),
        topic_id: "aa".repeat(32),
        owner_node_id: "node-A".to_string(),
        owner_name: "Owner A".to_string(),
        share_media: false,
        peers: vec![SharePeerPermission {
            node_id: "node-B".to_string(),
            name: "Editor B".to_string(),
            role: "editor".to_string(),
            allowed_paths: Vec::new(),
            added_by: "node-A".to_string(),
            updated_at: 100,
        }],
        local_root: String::new(),
        created_at: 50,
        namespace_id: String::new(),
        doc_ticket: String::new(),
        owner_author_id: String::new(),
        removed_peers: vec![RemovedPeerTombstone {
            node_id: "node-C".to_string(),
            removed_by: "node-A".to_string(),
            removed_at: 200,
        }],
    });

    // Stale gossip from B still lists C (added at t=150 < removed_at=200): must NOT resurrect C on A.
    let stale_peers_from_b = vec![
        SharePeerPermission {
            node_id: "node-B".to_string(),
            name: "Editor B".to_string(),
            role: "editor".to_string(),
            allowed_paths: Vec::new(),
            added_by: "node-A".to_string(),
            updated_at: 100,
        },
        SharePeerPermission {
            node_id: "node-C".to_string(),
            name: "Revoked C".to_string(),
            role: "editor".to_string(),
            allowed_paths: Vec::new(),
            added_by: "node-B".to_string(),
            updated_at: 150,
        },
    ];
    let changed_a = merge_share_membership(
        &mut state_a,
        SHARE_ID,
        "node-B",
        "node-A",
        "Owner A",
        &stale_peers_from_b,
        &[],
    );
    assert!(
        !state_a.shares[0].peers.iter().any(|p| p.node_id == "node-C"),
        "owner removal tombstone must block stale gossip resurrection"
    );
    let _ = changed_a;

    // Conversely, when A gossips its tombstone to B, B must drop C.
    let mut state_b = CollabFileState::default();
    state_b.shares.push(ShareEntry {
        id: SHARE_ID.to_string(),
        name: "Vault".to_string(),
        scope: ShareScope::Vault,
        target_path: String::new(),
        topic_id: "aa".repeat(32),
        owner_node_id: "node-A".to_string(),
        owner_name: "Owner A".to_string(),
        share_media: false,
        peers: stale_peers_from_b,
        local_root: String::new(),
        created_at: 50,
        namespace_id: String::new(),
        doc_ticket: String::new(),
        owner_author_id: String::new(),
        removed_peers: Vec::new(),
    });
    let changed_b = merge_share_membership(
        &mut state_b,
        SHARE_ID,
        "node-A",
        "node-B",
        "Owner A",
        &state_a.shares[0].peers,
        &state_a.shares[0].removed_peers,
    );
    assert!(changed_b);
    assert!(
        !state_b.shares[0].peers.iter().any(|p| p.node_id == "node-C"),
        "B must remove C when receiving owner A's removal tombstone"
    );
}
