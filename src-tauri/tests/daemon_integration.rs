//! Process-level integration tests for the unified `riddlenote` binary
//! in daemon mode (`riddlenote serve …`).
//!
//! - `offline_peer_catches_up_on_restart`: two real daemon processes sync
//!   a file; peer B is stopped; A creates/edits files "while B is offline";
//!   B restarts and must converge to A's state.
//! - `dashboard_and_bounded_logs`: `/dashboard` serves, admin APIs enforce
//!   auth, and the log ring buffer stays within its configured capacity.

#![cfg(unix)]

use std::fs::File;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value as JsonValue};

const TOKEN: &str = "rn-test-token-for-integration";
const SHARE_ID: &str = "share-daemon-it-1";

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .expect("bind ephemeral")
        .local_addr()
        .expect("local addr")
        .port()
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn temp_base(tag: &str) -> PathBuf {
    let base = std::env::temp_dir().join(format!(
        "rn-daemon-it-{tag}-{}-{}",
        std::process::id(),
        now_secs()
    ));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).expect("create temp base");
    base
}

struct DaemonProc {
    child: Child,
    port: u16,
    pid: u32,
}

impl DaemonProc {
    fn spawn(base: &Path, name: &str, vault: &Path, extra_env: &[(&str, &str)]) -> DaemonProc {
        let port = free_port();
        let data_dir = base.join(name).join("data");
        std::fs::create_dir_all(&data_dir).expect("data dir");
        let log = File::create(base.join(name).join("daemon.log")).expect("log file");
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_riddlenote"));
        cmd.arg("serve")
            .arg("--data-dir")
            .arg(&data_dir)
            .arg("--bind")
            .arg(format!("127.0.0.1:{port}"))
            .arg("--vault")
            .arg(vault)
            .env("RN_DAEMON_TOKEN", TOKEN)
            .stdin(Stdio::null())
            .stdout(Stdio::from(log.try_clone().expect("clone log")))
            .stderr(Stdio::from(log));
        for (k, v) in extra_env {
            cmd.env(k, v);
        }
        let child = cmd.spawn().expect("spawn daemon");
        let pid = child.id();
        DaemonProc { child, port, pid }
    }

    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    fn stop(&mut self) {
        if self.child.try_wait().expect("try_wait").is_none() {
            let _ = Command::new("kill")
                .arg("-TERM")
                .arg(self.pid.to_string())
                .status();
            let deadline = Instant::now() + Duration::from_secs(15);
            loop {
                match self.child.try_wait() {
                    Ok(Some(_)) => break,
                    Ok(None) if Instant::now() < deadline => {
                        std::thread::sleep(Duration::from_millis(200));
                    }
                    Ok(None) => {
                        let _ = self.child.kill();
                        let _ = self.child.wait();
                        break;
                    }
                    Err(_) => break,
                }
            }
        }
    }
}

impl Drop for DaemonProc {
    fn drop(&mut self) {
        self.stop();
    }
}

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .expect("client")
}

async fn wait_health(client: &reqwest::Client, daemon: &DaemonProc, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        if let Ok(resp) = client.get(daemon.url("/health")).send().await {
            if resp.status().is_success() {
                return;
            }
        }
        if Instant::now() > deadline {
            panic!("daemon {what} did not become healthy on port {}", daemon.port);
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
}

async fn sync_state(client: &reqwest::Client, daemon: &DaemonProc, vault: &Path) -> JsonValue {
    let resp = client
        .get(daemon.url("/v1/sync/state"))
        .query(&[("vaultPath", vault.to_string_lossy().as_ref())])
        .bearer_auth(TOKEN)
        .send()
        .await
        .expect("sync state request");
    assert!(resp.status().is_success(), "sync state failed: {}", resp.status());
    resp.json().await.expect("sync state json")
}

async fn put_content(client: &reqwest::Client, daemon: &DaemonProc, vault: &Path, rel: &str, content: &str) {
    let resp = client
        .put(daemon.url("/v1/files/content"))
        .bearer_auth(TOKEN)
        .json(&json!({
            "vaultPath": vault.to_string_lossy(),
            "relPath": rel,
            "content": content,
        }))
        .send()
        .await
        .expect("put content");
    assert!(resp.status().is_success(), "put {rel} failed: {}", resp.status());
}

async fn get_content(client: &reqwest::Client, daemon: &DaemonProc, vault: &Path, rel: &str) -> Option<String> {
    let resp = client
        .get(daemon.url("/v1/files/content"))
        .query(&[
            ("vaultPath", vault.to_string_lossy().as_ref()),
            ("relPath", rel),
        ])
        .bearer_auth(TOKEN)
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let body: JsonValue = resp.json().await.ok()?;
    body.get("content").and_then(|c| c.as_str()).map(|s| s.to_string())
}

async fn sync_now(client: &reqwest::Client, daemon: &DaemonProc, vault: &Path) {
    let _ = client
        .post(daemon.url("/v1/sync/now"))
        .bearer_auth(TOKEN)
        .json(&json!({
            "vaultPath": vault.to_string_lossy(),
            "shareId": SHARE_ID,
        }))
        .send()
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn offline_peer_catches_up_on_restart() {
    let base = temp_base("offline");
    let vault_a = base.join("a").join("vault");
    let vault_b = base.join("b").join("vault");
    std::fs::create_dir_all(&vault_a).unwrap();
    std::fs::create_dir_all(&vault_b).unwrap();
    std::fs::write(vault_a.join("note.md"), "v1\n").unwrap();

    let client = client();
    let mut daemon_a = DaemonProc::spawn(&base, "a", &vault_a, &[]);
    let mut daemon_b = DaemonProc::spawn(&base, "b", &vault_b, &[]);
    wait_health(&client, &daemon_a, "A").await;
    wait_health(&client, &daemon_b, "B").await;

    let state_a = sync_state(&client, &daemon_a, &vault_a).await;
    let state_b = sync_state(&client, &daemon_b, &vault_b).await;
    let node_a = state_a["localNodeId"].as_str().expect("A node id").to_string();
    let node_b = state_b["localNodeId"].as_str().expect("B node id").to_string();

    let peer_perm = |node: &str, name: &str| {
        json!({ "nodeId": node, "name": name, "role": "editor", "allowedPaths": [] })
    };
    let share = json!({
        "id": SHARE_ID,
        "name": "Vault",
        "scope": "vault",
        "targetPath": "",
        "topicId": "cd".repeat(32),
        "ownerNodeId": node_a,
        "ownerName": "device-a",
        "shareMedia": false,
        "peers": [peer_perm(&node_b, "device-b")],
        "localRoot": "",
        "createdAt": now_secs(),
        "namespaceId": "",
        "docTicket": "",
        "ownerAuthorId": "",
    });
    let resp = client
        .post(daemon_a.url("/v1/sync/shares"))
        .bearer_auth(TOKEN)
        .json(&json!({ "vaultPath": vault_a.to_string_lossy(), "share": share }))
        .send()
        .await
        .expect("A save share");
    assert!(resp.status().is_success(), "A save share: {}", resp.status());
    let full_share = resp.json::<JsonValue>().await.expect("A share resp");
    let full_share = full_share["shares"]
        .as_array()
        .expect("shares array")
        .iter()
        .find(|s| s["id"] == SHARE_ID)
        .expect("share present")
        .clone();
    assert!(
        full_share["docTicket"].as_str().map(|t| !t.is_empty()).unwrap_or(false),
        "owner share must carry doc ticket: {full_share}"
    );

    let mut share_b = full_share.clone();
    share_b["peers"] = json!([peer_perm(&node_a, "device-a")]);
    let resp = client
        .post(daemon_b.url("/v1/sync/shares"))
        .bearer_auth(TOKEN)
        .json(&json!({ "vaultPath": vault_b.to_string_lossy(), "share": share_b }))
        .send()
        .await
        .expect("B save share");
    assert!(resp.status().is_success(), "B save share: {}", resp.status());

    // Initial sync: B receives note.md v1.
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        sync_now(&client, &daemon_a, &vault_a).await;
        sync_now(&client, &daemon_b, &vault_b).await;
        if get_content(&client, &daemon_b, &vault_b, "note.md").await.as_deref() == Some("v1\n") {
            break;
        }
        if Instant::now() > deadline {
            panic!("initial sync A->B timed out");
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }

    // B goes offline.
    daemon_b.stop();

    // While B is offline: A introduces a new file and edits an existing one.
    put_content(&client, &daemon_a, &vault_a, "offline.md", "created while B offline\n").await;
    put_content(&client, &daemon_a, &vault_a, "note.md", "v2-offline-edit\n").await;
    sync_now(&client, &daemon_a, &vault_a).await;

    // B restarts with the same data dir/vault.
    let mut daemon_b = DaemonProc::spawn(&base, "b", &vault_b, &[]);
    wait_health(&client, &daemon_b, "B(restarted)").await;

    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        sync_now(&client, &daemon_a, &vault_a).await;
        sync_now(&client, &daemon_b, &vault_b).await;
        let new_file_ok =
            get_content(&client, &daemon_b, &vault_b, "offline.md").await.as_deref() == Some("created while B offline\n");
        let edit_ok =
            get_content(&client, &daemon_b, &vault_b, "note.md").await.as_deref() == Some("v2-offline-edit\n");
        if new_file_ok && edit_ok {
            break;
        }
        if Instant::now() > deadline {
            panic!(
                "offline catch-up timed out: offline.md ok={new_file_ok}, note.md v2 ok={edit_ok}; \
                 see {}",
                base.join("b").join("daemon.log").display()
            );
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }

    daemon_b.stop();
    daemon_a.stop();
    let _ = std::fs::remove_dir_all(&base);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dashboard_and_bounded_logs() {
    let base = temp_base("dash");
    let vault = base.join("vault");
    std::fs::create_dir_all(&vault).unwrap();

    let client = client();
    let mut daemon = DaemonProc::spawn(&base, "dash", &vault, &[("RN_DAEMON_LOG_CAPACITY", "50")]);
    wait_health(&client, &daemon, "dash").await;

    // Dashboard page is public shell HTML.
    let resp = client.get(daemon.url("/dashboard")).send().await.expect("dashboard");
    assert!(resp.status().is_success(), "dashboard status {}", resp.status());
    let html = resp.text().await.expect("dashboard body");
    assert!(html.contains("RiddleNote Daemon"), "dashboard html markers");

    // Admin APIs require auth.
    let resp = client.get(daemon.url("/v1/admin/status")).send().await.expect("status unauth");
    assert_eq!(resp.status(), reqwest::StatusCode::UNAUTHORIZED);

    // Generate failures: bad-token requests (401 each, logged) + bad logins.
    for _ in 0..30 {
        let _ = client
            .get(daemon.url("/v1/config"))
            .bearer_auth("rn-wrong-token")
            .send()
            .await;
    }
    for _ in 0..3 {
        let _ = client
            .post(daemon.url("/v1/auth/login"))
            .json(&json!({ "password": "wrong-password" }))
            .send()
            .await;
    }

    // Status reports the bounded log store, never exceeding capacity.
    let resp = client
        .get(daemon.url("/v1/admin/status"))
        .bearer_auth(TOKEN)
        .send()
        .await
        .expect("status auth");
    assert!(resp.status().is_success());
    let status: JsonValue = resp.json().await.expect("status json");
    let logs = &status["logs"];
    assert_eq!(logs["capacity"], 50, "capacity clamped/configured: {status}");
    let stored = logs["stored"].as_u64().expect("stored");
    assert!(stored <= 50, "stored {stored} exceeds capacity");
    assert!(stored > 0, "failures should have been logged: {status}");

    // Logs endpoint returns newest-first entries with seq ids.
    let resp = client
        .get(daemon.url("/v1/admin/logs?limit=5"))
        .bearer_auth(TOKEN)
        .send()
        .await
        .expect("logs");
    assert!(resp.status().is_success());
    let body: JsonValue = resp.json().await.expect("logs json");
    let entries = body["entries"].as_array().expect("entries");
    assert!(!entries.is_empty());
    let seqs: Vec<u64> = entries.iter().filter_map(|e| e["seq"].as_u64()).collect();
    assert!(seqs.windows(2).all(|w| w[0] > w[1]), "newest-first seq order: {seqs:?}");

    // Clear works and records itself.
    let resp = client
        .delete(daemon.url("/v1/admin/logs"))
        .bearer_auth(TOKEN)
        .send()
        .await
        .expect("clear logs");
    assert!(resp.status().is_success());
    let resp = client
        .get(daemon.url("/v1/admin/logs?limit=5"))
        .bearer_auth(TOKEN)
        .send()
        .await
        .expect("logs after clear");
    let body: JsonValue = resp.json().await.expect("logs json");
    let entries = body["entries"].as_array().expect("entries");
    assert_eq!(entries.len(), 1, "clear should leave only its own audit entry: {entries:?}");
    assert_eq!(entries[0]["source"], "daemon");

    daemon.stop();
    let _ = std::fs::remove_dir_all(&base);
}
