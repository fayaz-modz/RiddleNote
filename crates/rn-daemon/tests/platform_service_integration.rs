use std::path::PathBuf;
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
use rn_daemon::service::{render_systemd_unit, render_windows_task_xml, ServiceConfig};
use rn_daemon::{
    now_ms, AuthStore, DaemonState, LogStore, Metrics, RateLimiter, SyncV2Registry,
    DEFAULT_CAPACITY,
};
use serde_json::Value as JsonValue;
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
        "rn_plat_svc_{label}_{}_{nanos}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn linux_systemd_unit_generation_supports_multivault_and_low_power_options() {
    let cfg = ServiceConfig {
        binary_path: PathBuf::from("/usr/local/bin/riddlenote"),
        data_dir: PathBuf::from("/home/alice/.local/share/com.snauts.riddlenote"),
        bind: "127.0.0.1:7432".to_string(),
        vaults: vec![
            PathBuf::from("/home/alice/Vaults/Work"),
            PathBuf::from("/home/alice/Vaults/My Personal Notes"),
        ],
    };

    let unit = render_systemd_unit(&cfg);
    assert!(unit.contains("[Unit]"));
    assert!(unit.contains("[Service]"));
    assert!(unit.contains("[Install]"));
    assert!(unit.contains("ExecStart=\"/usr/local/bin/riddlenote\" serve"));
    assert!(unit.contains("--data-dir \"/home/alice/.local/share/com.snauts.riddlenote\""));
    assert!(unit.contains("--bind \"127.0.0.1:7432\""));
    assert!(unit.contains("--vault \"/home/alice/Vaults/Work\""));
    assert!(unit.contains("--vault \"/home/alice/Vaults/My Personal Notes\""));
    assert!(unit.contains("Restart=on-failure"));
    assert!(unit.contains("Nice=10"));
    assert!(unit.contains("IOSchedulingClass=idle"));
    assert!(unit.contains("WantedBy=default.target"));
}

#[test]
fn windows_task_xml_generation_supports_multivault_escaping_and_battery_mode() {
    let cfg = ServiceConfig {
        binary_path: PathBuf::from(r"C:\Program Files\RiddleNote\riddlenote.exe"),
        data_dir: PathBuf::from(r"C:\Users\Alice\AppData\Roaming\com.snauts.riddlenote"),
        bind: "127.0.0.1:7432".to_string(),
        vaults: vec![
            PathBuf::from(r"C:\Users\Alice\Notes\Work & Projects"),
            PathBuf::from(r"C:\Users\Alice\Notes\Personal"),
        ],
    };

    let xml = render_windows_task_xml(&cfg);
    assert!(xml.contains("<LogonTrigger>"));
    assert!(xml.contains("<DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>"));
    assert!(xml.contains("<StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>"));
    assert!(xml.contains("<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>"));
    assert!(xml.contains("<Hidden>true</Hidden>"));
    assert!(xml.contains(r"<Command>C:\Program Files\RiddleNote\riddlenote.exe</Command>"));
    assert!(
        xml.contains("Work &amp; Projects"),
        "XML special characters in vault path must be escaped"
    );
    assert!(xml.contains("--vault"));
}

async fn boot_bg_daemon(label: &str) -> (DaemonState, String, PathBuf) {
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
    (state, node_id, root)
}

#[tokio::test]
async fn watcher_only_background_daemon_syncs_on_fs_change_without_manual_sync() {
    rn_core::init_runtime(tokio::runtime::Handle::current());
    let (state_a, node_a, root_a) = boot_bg_daemon("watch_a").await;
    let (state_b, node_b, root_b) = boot_bg_daemon("watch_b").await;

    let va = root_a.join("vault");
    let vb = root_b.join("vault");
    std::fs::create_dir_all(&va).unwrap();
    std::fs::create_dir_all(&vb).unwrap();

    let share = ShareEntry {
        id: "share-watcher-bg".to_string(),
        name: "Watcher Vault".to_string(),
        scope: ShareScope::Vault,
        target_path: String::new(),
        topic_id: "topic-watcher-bg".to_string(),
        owner_node_id: node_a.clone(),
        owner_name: "A".to_string(),
        share_media: true,
        peers: vec![SharePeerPermission {
            node_id: node_b.clone(),
            name: "B".to_string(),
            role: "editor".to_string(),
            allowed_paths: Vec::new(),
            added_by: node_a.clone(),
            updated_at: 1,
        }],
        local_root: String::new(),
        created_at: 1,
        namespace_id: String::new(),
        doc_ticket: String::new(),
        owner_author_id: String::new(),
        removed_peers: Vec::new(),
    };
    let collab = CollabFileState {
        shares: vec![share],
        ..Default::default()
    };
    save_collab_file(&va.to_string_lossy(), &collab).unwrap();
    save_collab_file(&vb.to_string_lossy(), &collab).unwrap();

    // Open both vaults in watcher-only background mode (zero manual sync_vault_v2 calls!).
    state_a
        .open_vault_v2(&va.to_string_lossy())
        .await
        .expect("open va");
    state_b
        .open_vault_v2(&vb.to_string_lossy())
        .await
        .expect("open vb");

    // Let OS notify watcher settle, then write a file directly to disk on A.
    tokio::time::sleep(Duration::from_millis(250)).await;
    std::fs::write(va.join("watcher_pushed.md"), b"pushed automatically by OS watcher").unwrap();

    // Wait up to 10s for Daemon A's watcher callback to debounce-push over QUIC to Daemon B.
    let target = vb.join("watcher_pushed.md");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while tokio::time::Instant::now() < deadline {
        if let Ok(content) = std::fs::read_to_string(&target) {
            if content == "pushed automatically by OS watcher" {
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }

    assert_eq!(
        std::fs::read_to_string(&target)
            .expect("watcher_pushed.md must arrive on B automatically via OS watcher"),
        "pushed automatically by OS watcher"
    );

    state_a.sync_v2.close(&va).await;
    state_b.sync_v2.close(&vb).await;
    state_a.engine.shutdown().await;
    state_b.engine.shutdown().await;
    let _ = std::fs::remove_dir_all(&root_a);
    let _ = std::fs::remove_dir_all(&root_b);
}
