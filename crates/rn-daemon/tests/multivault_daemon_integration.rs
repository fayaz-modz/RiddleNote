use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rn_core::collab::host::{CollabHost, LocalCollabHost};
use rn_core::collab::store::save_collab_file;
use rn_core::collab::{
    CollabEngine, CollabFileState, ShareEntry, SharePeerPermission, ShareScope,
};
use rn_core::database::DatabasePool;
use rn_core::plugin_db::PluginDbPool;
use rn_core::vault::config::AppPaths;
use rn_core::vault::{VaultEventSink, VaultWatcher};
use rn_core::SyncHooks;
use rn_daemon::{
    build_router, now_ms, AuthStore, DaemonState, LogStore, Metrics, RateLimiter, SyncV2Registry,
    DEFAULT_CAPACITY,
};
use serde_json::{json, Value as JsonValue};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::broadcast;

struct NoopSink;
impl VaultEventSink for NoopSink {
    fn emit(&self, _event: &str, _payload: JsonValue) {}
    fn on_external_change(&self, _vault_path: &str, _paths: &[String]) {}
}

fn unique_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "rn_mv_daemon_{label}_{}_{nanos}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

struct TestDaemon {
    state: DaemonState,
    node_id: String,
    _root: PathBuf,
}

impl TestDaemon {
    async fn start(label: &str) -> Self {
        let root = unique_dir(label);
        let data_dir = root.join("data");
        std::fs::create_dir_all(&data_dir).unwrap();

        let paths = AppPaths::new(data_dir.clone());
        let db_pool = DatabasePool::default();
        let (events_tx, _) = broadcast::channel::<(String, JsonValue)>(256);
        let host: Arc<dyn CollabHost> = Arc::new(LocalCollabHost::new(
            data_dir.clone(),
            Arc::new(|_, _| {}),
            Some(db_pool.clone()),
        ));
        let engine = CollabEngine::default();
        engine.set_background_mode(true);

        let sync_v2 = SyncV2Registry::default();
        let ep = engine
            .shared_endpoint(&host)
            .await
            .expect("shared_endpoint");
        let node_id = ep.id().to_string();
        sync_v2.set_shared_endpoint(ep).await;
        engine.register_sync_v2_handler(sync_v2.accept_connection_fn());

        let hooks = SyncHooks::new(engine.clone(), host);
        let auth = Arc::new(AuthStore::load(&data_dir).expect("AuthStore::load"));
        let state = DaemonState {
            paths,
            hooks,
            db_pool,
            plugin_pool: Arc::new(PluginDbPool::default()),
            engine,
            sync_v2,
            watcher: Arc::new(VaultWatcher::default()),
            sink: Arc::new(NoopSink),
            index_sink: None,
            auth,
            events: events_tx,
            limiter: Arc::new(RateLimiter::default()),
            logs: Arc::new(LogStore::new(DEFAULT_CAPACITY)),
            metrics: Arc::new(Metrics::default()),
            started_at_ms: now_ms(),
            bind: "127.0.0.1:0".to_string(),
        };

        Self {
            state,
            node_id,
            _root: root,
        }
    }

    async fn shutdown(self) {
        for h in self.state.sync_v2.list_open_vaults().await {
            self.state.sync_v2.close(&h.vault_root).await;
        }
        self.state.engine.shutdown().await;
        let _ = std::fs::remove_dir_all(&self._root);
    }
}

fn make_share(
    id: &str,
    name: &str,
    scope: ShareScope,
    target_path: &str,
    owner: &str,
    peer: &str,
) -> ShareEntry {
    ShareEntry {
        id: id.to_string(),
        name: name.to_string(),
        scope,
        target_path: target_path.to_string(),
        topic_id: format!("topic-{id}"),
        owner_node_id: owner.to_string(),
        owner_name: "Owner".to_string(),
        share_media: true,
        peers: vec![SharePeerPermission {
            node_id: peer.to_string(),
            name: "Peer".to_string(),
            role: "editor".to_string(),
            allowed_paths: Vec::new(),
            added_by: owner.to_string(),
            updated_at: 1,
        }],
        local_root: target_path.to_string(),
        created_at: 1,
        namespace_id: String::new(),
        doc_ticket: String::new(),
        owner_author_id: String::new(),
        removed_peers: Vec::new(),
    }
}

fn write_collab(vault_dir: &Path, shares: Vec<ShareEntry>) {
    let state = CollabFileState {
        shares,
        ..Default::default()
    };
    save_collab_file(&vault_dir.to_string_lossy(), &state).expect("save_collab_file");
}

#[tokio::test]
async fn multivault_single_endpoint_sync_isolates_vaults_cleanly() {
    rn_core::init_runtime(tokio::runtime::Handle::current());
    let daemon_a = TestDaemon::start("mv_a").await;
    let daemon_b = TestDaemon::start("mv_b").await;

    let a_v1 = daemon_a._root.join("vault_work");
    let a_v2 = daemon_a._root.join("vault_personal");
    let b_v1 = daemon_b._root.join("vault_work");
    let b_v2 = daemon_b._root.join("vault_personal");
    for d in [&a_v1, &a_v2, &b_v1, &b_v2] {
        std::fs::create_dir_all(d).unwrap();
    }

    // Configure distinct shares for Vault 1 and Vault 2 on both daemons.
    let share_v1 = make_share(
        "share-work-1",
        "Work",
        ShareScope::Vault,
        "",
        &daemon_a.node_id,
        &daemon_b.node_id,
    );
    let share_v2 = make_share(
        "share-personal-2",
        "Personal",
        ShareScope::Vault,
        "",
        &daemon_a.node_id,
        &daemon_b.node_id,
    );
    write_collab(&a_v1, vec![share_v1.clone()]);
    write_collab(&b_v1, vec![share_v1]);
    write_collab(&a_v2, vec![share_v2.clone()]);
    write_collab(&b_v2, vec![share_v2]);

    std::fs::write(a_v1.join("work.md"), b"quarterly roadmap").unwrap();
    std::fs::write(a_v2.join("personal.md"), b"grocery list").unwrap();

    // Open BOTH vaults on Daemon A and BOTH vaults on Daemon B.
    let ha1 = daemon_a
        .state
        .open_vault_v2(&a_v1.to_string_lossy())
        .await
        .expect("open a_v1");
    let ha2 = daemon_a
        .state
        .open_vault_v2(&a_v2.to_string_lossy())
        .await
        .expect("open a_v2");
    let hb1 = daemon_b
        .state
        .open_vault_v2(&b_v1.to_string_lossy())
        .await
        .expect("open b_v1");
    let hb2 = daemon_b
        .state
        .open_vault_v2(&b_v2.to_string_lossy())
        .await
        .expect("open b_v2");

    // Both vaults on each daemon MUST share the single iroh::Endpoint ID.
    assert_eq!(ha1.node_id, daemon_a.node_id);
    assert_eq!(ha2.node_id, daemon_a.node_id);
    assert_eq!(hb1.node_id, daemon_b.node_id);
    assert_eq!(hb2.node_id, daemon_b.node_id);

    // Sync Vault 1 and Vault 2 from A to B over the single shared QUIC endpoint.
    let res1 = daemon_a
        .state
        .sync_vault_v2(&a_v1.to_string_lossy(), Some("share-work-1"))
        .await
        .expect("sync v1");
    assert_eq!(res1["protocol"], "riddlenote/sync/2");

    let res2 = daemon_a
        .state
        .sync_vault_v2(&a_v2.to_string_lossy(), Some("share-personal-2"))
        .await
        .expect("sync v2");
    assert_eq!(res2["protocol"], "riddlenote/sync/2");

    // Verify strict multi-vault isolation: zero cross-vault leakage.
    assert_eq!(
        std::fs::read_to_string(b_v1.join("work.md")).expect("b_v1 work.md"),
        "quarterly roadmap"
    );
    assert!(
        !b_v1.join("personal.md").exists(),
        "Vault 2 file must NOT leak into Vault 1"
    );

    assert_eq!(
        std::fs::read_to_string(b_v2.join("personal.md")).expect("b_v2 personal.md"),
        "grocery list"
    );
    assert!(
        !b_v2.join("work.md").exists(),
        "Vault 1 file must NOT leak into Vault 2"
    );

    daemon_a.shutdown().await;
    daemon_b.shutdown().await;
}

#[tokio::test]
async fn shared_folder_and_shared_file_scopes_enforced_bidirectionally() {
    rn_core::init_runtime(tokio::runtime::Handle::current());
    let daemon_a = TestDaemon::start("scope_a").await;
    let daemon_b = TestDaemon::start("scope_b").await;

    let va = daemon_a._root.join("vault_a");
    let vb = daemon_b._root.join("vault_b");
    std::fs::create_dir_all(va.join("SharedFolder")).unwrap();
    std::fs::create_dir_all(va.join("Docs")).unwrap();
    std::fs::create_dir_all(va.join("Private")).unwrap();
    std::fs::create_dir_all(&vb).unwrap();

    // Owner A has shared folder, shared single file, and private files in the same vault.
    std::fs::write(va.join("SharedFolder/team.md"), b"shared folder content").unwrap();
    std::fs::write(va.join("Docs/public.md"), b"shared single file content").unwrap();
    std::fs::write(va.join("Docs/private.md"), b"private doc in same folder").unwrap();
    std::fs::write(va.join("Private/secret.md"), b"top secret").unwrap();

    let folder_share = make_share(
        "share-folder-1",
        "Team Folder",
        ShareScope::Folder,
        "SharedFolder",
        &daemon_a.node_id,
        &daemon_b.node_id,
    );
    let file_share = make_share(
        "share-file-1",
        "Public Spec",
        ShareScope::File,
        "Docs/public.md",
        &daemon_a.node_id,
        &daemon_b.node_id,
    );
    write_collab(&va, vec![folder_share.clone(), file_share.clone()]);
    write_collab(&vb, vec![folder_share, file_share]);

    daemon_a
        .state
        .open_vault_v2(&va.to_string_lossy())
        .await
        .expect("open va");
    daemon_b
        .state
        .open_vault_v2(&vb.to_string_lossy())
        .await
        .expect("open vb");

    // A -> B sync: only SharedFolder/** and Docs/public.md may cross to B.
    daemon_a
        .state
        .sync_vault_v2(&va.to_string_lossy(), None)
        .await
        .expect("sync A->B");

    assert_eq!(
        std::fs::read_to_string(vb.join("SharedFolder/team.md")).expect("team.md"),
        "shared folder content"
    );
    assert_eq!(
        std::fs::read_to_string(vb.join("Docs/public.md")).expect("public.md"),
        "shared single file content"
    );
    assert!(
        !vb.join("Private/secret.md").exists(),
        "Private/secret.md must NOT sync to scoped peer B"
    );
    assert!(
        !vb.join("Docs/private.md").exists(),
        "Docs/private.md must NOT sync when only Docs/public.md is shared"
    );

    // B -> A sync: B edits inside SharedFolder AND creates an out-of-scope Private file.
    std::fs::write(vb.join("SharedFolder/from_b.md"), b"reply from B").unwrap();
    std::fs::create_dir_all(vb.join("Private")).unwrap();
    std::fs::write(vb.join("Private/injected.md"), b"out of scope").unwrap();

    daemon_b
        .state
        .sync_vault_v2(&vb.to_string_lossy(), None)
        .await
        .expect("sync B->A");

    assert_eq!(
        std::fs::read_to_string(va.join("SharedFolder/from_b.md")).expect("from_b.md"),
        "reply from B"
    );
    assert!(
        !va.join("Private/injected.md").exists(),
        "Out-of-scope write from B must NOT propagate to A"
    );

    daemon_a.shutdown().await;
    daemon_b.shutdown().await;
}

async fn http_json_request(
    addr: std::net::SocketAddr,
    method: &str,
    path: &str,
    token: &str,
    body: Option<&JsonValue>,
) -> (u16, JsonValue) {
    let mut stream = tokio::net::TcpStream::connect(addr)
        .await
        .expect("connect test http server");
    let body_bytes = body
        .map(|v| serde_json::to_vec(v).unwrap())
        .unwrap_or_default();
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body_bytes.len()
    );
    stream.write_all(req.as_bytes()).await.unwrap();
    if !body_bytes.is_empty() {
        stream.write_all(&body_bytes).await.unwrap();
    }
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await.unwrap();
    let text = String::from_utf8_lossy(&raw);
    let (head, resp_body) = text.split_once("\r\n\r\n").expect("valid HTTP response");
    let status: u16 = head
        .lines()
        .next()
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    let json_val: JsonValue = serde_json::from_str(resp_body.trim())
        .unwrap_or_else(|e| panic!("invalid JSON ({status}): {e} body={resp_body}"));
    (status, json_val)
}

#[tokio::test]
async fn http_api_and_mcp_v2_routes_work_end_to_end() {
    rn_core::init_runtime(tokio::runtime::Handle::current());
    let daemon = TestDaemon::start("http_mcp").await;

    let v1 = daemon._root.join("vault_one");
    let v2 = daemon._root.join("vault_two");
    std::fs::create_dir_all(&v1).unwrap();
    std::fs::create_dir_all(&v2).unwrap();

    daemon
        .state
        .open_vault_v2(&v1.to_string_lossy())
        .await
        .expect("open v1");
    daemon
        .state
        .open_vault_v2(&v2.to_string_lossy())
        .await
        .expect("open v2");

    let (_rec, token) = daemon
        .state
        .auth
        .create_token(
            "test-all",
            vec![
                "admin".to_string(),
                "mcp".to_string(),
                "mcp-write".to_string(),
            ],
            None,
        )
        .expect("create_token");

    let app = build_router(daemon.state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });
    tokio::time::sleep(Duration::from_millis(50)).await;

    // 1. GET /v2/sync/vaults lists both active vaults.
    let (status, body) = http_json_request(addr, "GET", "/v2/sync/vaults", &token, None).await;
    assert_eq!(status, 200);
    assert_eq!(body["protocol"], "riddlenote/sync/2");
    assert_eq!(body["count"], 2);

    // 2. MCP vault_list_vaults returns both active vaults.
    let (status, body) = http_json_request(
        addr,
        "POST",
        "/mcp",
        &token,
        Some(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "vault_list_vaults", "arguments": {} }
        })),
    )
    .await;
    assert_eq!(status, 200);
    let content_text = body["result"]["content"][0]["text"].as_str().unwrap();
    let parsed: JsonValue = serde_json::from_str(content_text).unwrap();
    assert_eq!(parsed["vaults"].as_array().unwrap().len(), 2);

    // 3. MCP vault_write_file routes through sync_v2 client_write.
    let (status, _body) = http_json_request(
        addr,
        "POST",
        "/mcp",
        &token,
        Some(&json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "vault_write_file",
                "arguments": {
                    "vaultPath": v1.to_string_lossy(),
                    "relPath": "mcp_note.md",
                    "content": "written via MCP v2"
                }
            }
        })),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(
        std::fs::read_to_string(v1.join("mcp_note.md")).unwrap(),
        "written via MCP v2"
    );

    // 4. HTTP POST /v1/sync/now uses riddlenote/sync/2 (not legacy v1).
    let (status, body) = http_json_request(
        addr,
        "POST",
        "/v1/sync/now",
        &token,
        Some(&json!({ "vaultPath": v1.to_string_lossy() })),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(body["protocol"], "riddlenote/sync/2");

    // 5. MCP sync_now uses riddlenote/sync/2 with optional shareId.
    let (status, body) = http_json_request(
        addr,
        "POST",
        "/mcp",
        &token,
        Some(&json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "sync_now",
                "arguments": { "vaultPath": v1.to_string_lossy() }
            }
        })),
    )
    .await;
    assert_eq!(status, 200);
    let sync_text = body["result"]["content"][0]["text"].as_str().unwrap();
    let sync_parsed: JsonValue = serde_json::from_str(sync_text).unwrap();
    assert_eq!(sync_parsed["protocol"], "riddlenote/sync/2");

    server.abort();
    daemon.shutdown().await;
}
