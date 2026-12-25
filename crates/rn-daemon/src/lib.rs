mod auth;
mod dashboard;
mod http;
mod logstore;
mod mcp;
pub mod service;
mod state;
pub mod sync_ipc;

pub use auth::{AuthStore, AuthUser};
pub use logstore::{record_event, LogStore, DEFAULT_CAPACITY};
pub use state::{now_ms, DaemonState, EventBus, Metrics, RateLimiter};
pub use sync_ipc::{LiveVaultHost, SyncV2Registry};

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use axum::middleware;
use axum::routing::post;
use axum::Router;
use serde_json::Value as JsonValue;
use tokio::sync::broadcast;

use rn_core::collab::host::{CollabHost, LocalCollabHost};
use rn_core::collab::CollabEngine;
use rn_core::database::DatabasePool;
use rn_core::plugin_db::PluginDbPool;
use rn_core::tag_index::IndexEventSink;
use rn_core::vault::config::{load_config, AppPaths};
use rn_core::vault::{VaultEventSink, VaultWatcher};
use rn_core::SyncHooks;


const HELP: &str = r#"riddlenote — headless RiddleNote sync engine + API + MCP

USAGE:
  riddlenote serve [--data-dir DIR] [--bind ADDR:PORT] [--vault PATH ...]
                         [--tls-cert FILE --tls-key FILE]
  riddlenote token create --data-dir DIR [--name NAME] --scope read|write|admin|mcp|mcp-write[,…]
  riddlenote token list   --data-dir DIR
  riddlenote token revoke --data-dir DIR --id ID
  riddlenote password set --data-dir DIR     (password from RN_DAEMON_PASSWORD env)
  riddlenote service install|uninstall|status|render [--data-dir DIR] [--bind ADDR:PORT] [--vault PATH ...]

Defaults: data-dir $XDG_DATA_HOME/com.snauts.riddlenote (matches the Tauri app),
bind 0.0.0.0:7432. Env overrides: RN_DAEMON_DATA_DIR, RN_DAEMON_BIND, RN_DAEMON_TOKEN.
"#;

fn default_data_dir() -> PathBuf {
    if let Ok(d) = std::env::var("RN_DAEMON_DATA_DIR") {
        if !d.trim().is_empty() {
            return PathBuf::from(d);
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Ok(home) = std::env::var("HOME") {
            return PathBuf::from(home).join("Library/Application Support/com.snauts.riddlenote");
        }
    }
    #[cfg(target_os = "windows")]
    {
        if let Ok(appdata) = std::env::var("APPDATA") {
            return PathBuf::from(appdata).join("com.snauts.riddlenote");
        }
    }
    if let Ok(xdg) = std::env::var("XDG_DATA_HOME") {
        if !xdg.trim().is_empty() {
            return PathBuf::from(xdg).join("com.snauts.riddlenote");
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home).join(".local/share/com.snauts.riddlenote");
    }
    PathBuf::from(".riddlenote-data")
}

fn parse_flag(args: &[String], name: &str) -> Option<String> {
    args.windows(2)
        .find(|w| w[0] == name)
        .map(|w| w[1].clone())
}

fn parse_all_flags(args: &[String], name: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0;
    while i + 1 < args.len() {
        if args[i] == name {
            out.push(args[i + 1].clone());
            i += 2;
        } else {
            i += 1;
        }
    }
    out
}

fn flag_present(args: &[String], name: &str) -> bool {
    args.iter().any(|a| a == name)
}

/// Broadcast-backed sink: collab/tag/watcher events fan out to WS clients
/// and external fs changes forward into sync reconciliation.
struct DaemonVaultSink {
    events: broadcast::Sender<(String, JsonValue)>,
    hooks: SyncHooks,
    sync_v2: SyncV2Registry,
    logs: Arc<LogStore>,
}

impl VaultEventSink for DaemonVaultSink {
    fn emit(&self, event: &str, payload: JsonValue) {
        record_event(&self.logs, event, &payload);
        let _ = self.events.send((event.to_string(), payload));
    }

    fn on_external_change(&self, vault_path: &str, _paths: &[String]) {
        self.sync_v2.notify_fs_change(std::path::Path::new(vault_path));
    }
}

pub struct DataDirLock {
    _file: std::fs::File,
}

impl DataDirLock {
    /// Acquire an OS-level advisory exclusive lock on `data_dir/daemon.lock`.
    /// The kernel releases the lock automatically on process crash or SIGKILL,
    /// so stale lock files can never wedge startup.
    pub fn acquire(data_dir: &PathBuf) -> Result<DataDirLock, String> {
        use std::io::Write as _;
        std::fs::create_dir_all(data_dir).map_err(|e| e.to_string())?;
        let path = data_dir.join("daemon.lock");
        let mut file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(|e| e.to_string())?;
        match file.try_lock() {
            Ok(()) => {
                let _ = file.set_len(0);
                let _ = writeln!(file, "{}", std::process::id());
                let _ = file.flush();
                Ok(DataDirLock { _file: file })
            }
            Err(std::fs::TryLockError::WouldBlock) => Err(format!(
                "another riddlenote-daemon is already running (lock: {})",
                path.display()
            )),
            Err(std::fs::TryLockError::Error(e)) => Err(e.to_string()),
        }
    }
}

async fn serve(args: &[String]) -> Result<(), String> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        rn_core::init_runtime(handle);
    }
    let data_dir = parse_flag(args, "--data-dir")
        .map(PathBuf::from)
        .unwrap_or_else(default_data_dir);
    let bind: SocketAddr = parse_flag(args, "--bind")
        .or_else(|| std::env::var("RN_DAEMON_BIND").ok())
        .unwrap_or_else(|| "0.0.0.0:7432".to_string())
        .parse()
        .map_err(|e| format!("invalid --bind address: {e}"))?;
    let vault_args = parse_all_flags(args, "--vault");
    let tls_cert = parse_flag(args, "--tls-cert");
    let tls_key = parse_flag(args, "--tls-key");
    if tls_cert.is_some() != tls_key.is_some() {
        return Err("--tls-cert and --tls-key must be given together".to_string());
    }

    let _lock = DataDirLock::acquire(&data_dir)?;
    let paths = AppPaths::new(data_dir.clone());
    let log_capacity: usize = std::env::var("RN_DAEMON_LOG_CAPACITY")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(DEFAULT_CAPACITY);
    let logs = Arc::new(LogStore::new(log_capacity));

    let (events_tx, _) = broadcast::channel::<(String, JsonValue)>(1024);
    let db_pool = DatabasePool::default();
    let host: Arc<dyn CollabHost> = Arc::new(LocalCollabHost::new(
        data_dir.clone(),
        Arc::new({
            let tx = events_tx.clone();
            let logs_c = logs.clone();
            move |event: &str, payload: JsonValue| {
                record_event(&logs_c, event, &payload);
                let _ = tx.send((event.to_string(), payload));
            }
        }),
        Some(db_pool.clone()),
    ));
    let engine = CollabEngine::default();
    if let Ok(cfg) = load_config(&paths) {
        engine
            .set_sync_schedule(rn_core::collab::scheduler::SyncSchedule::from_developer_config(&cfg.developer))
            .await;
    }
    let sync_v2 = SyncV2Registry::default();
    let hooks = SyncHooks::new(engine.clone(), host);
    let sink: Arc<dyn VaultEventSink> = Arc::new(DaemonVaultSink {
        events: events_tx.clone(),
        hooks: hooks.clone(),
        sync_v2: sync_v2.clone(),
        logs: logs.clone(),
    });
    let watcher = Arc::new(VaultWatcher::default());
    let index_sink: Option<IndexEventSink> = {
        let tx = events_tx.clone();
        let logs_c = logs.clone();
        Some(Arc::new(move |event: &str, status| {
            let payload = serde_json::to_value(&status).unwrap_or(JsonValue::Null);
            record_event(&logs_c, event, &payload);
            let _ = tx.send((event.to_string(), payload));
        }))
    };
    let auth = Arc::new(AuthStore::load(&data_dir)?);
    if !auth.has_password() && std::env::var("RN_DAEMON_TOKEN").unwrap_or_default().is_empty() {
        eprintln!(
            "warning: no login password set and RN_DAEMON_TOKEN is empty — \
             run `riddlenote-daemon password set` or create a token \
             (`riddlenote-daemon token create …`) before clients can log in"
        );
    }

    // Battery-optimized daemon mode: zero periodic keepalive pings; wake only on OS watcher events
    // or incoming QUIC connections.
    engine.set_background_mode(true);

    // Bind ONE shared iroh::Endpoint across all open vaults and mount the multi-vault
    // `riddlenote/sync/2` router on CollabEngine's Router.
    match engine.shared_endpoint(&hooks.host).await {
        Ok(ep) => {
            sync_v2.set_shared_endpoint(ep).await;
            engine.register_sync_v2_handler(sync_v2.accept_connection_fn());
        }
        Err(e) => {
            eprintln!("riddlenote-daemon: shared iroh endpoint init failed (continuing): {e}");
            logs.error("collab", format!("shared iroh endpoint init failed: {e}"));
        }
    }

    // Collect all vaults to serve: every repeatable `--vault PATH` CLI flag + configured
    // `active_vault_path` + existing `recent_vaults` (deduplicated by canonical path).
    let mut vaults_to_open: Vec<String> = Vec::new();
    let mut seen_canon: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
    let mut push_vault = |raw: &str| {
        let p = PathBuf::from(raw);
        if !p.exists() {
            return;
        }
        let canon = std::fs::canonicalize(&p).unwrap_or(p);
        if seen_canon.insert(canon.clone()) {
            vaults_to_open.push(canon.to_string_lossy().to_string());
        }
    };

    for v in &vault_args {
        if let Ok(cfg) = rn_core::vault::open_vault(&paths, &watcher, &sink, v.clone()) {
            if let Some(ap) = cfg.active_vault_path {
                push_vault(&ap);
            }
        } else {
            push_vault(v);
        }
    }
    if let Ok(cfg) = load_config(&paths) {
        if let Some(ap) = &cfg.active_vault_path {
            push_vault(ap);
        }
        for rv in &cfg.recent_vaults {
            push_vault(&rv.path);
        }
    }

    let app_state = DaemonState {
        paths: paths.clone(),
        hooks: hooks.clone(),
        db_pool,
        plugin_pool: Arc::new(PluginDbPool::default()),
        engine,
        sync_v2,
        watcher: watcher.clone(),
        sink: sink.clone(),
        index_sink: index_sink.clone(),
        auth,
        events: events_tx,
        limiter: Arc::new(RateLimiter::default()),
        logs: logs.clone(),
        metrics: Arc::new(Metrics::default()),
        started_at_ms: state::now_ms(),
        bind: bind.to_string(),
    };

    // Open every vault on the single shared iroh endpoint with watcher-only v2 sync push.
    for vp in &vaults_to_open {
        let _ = rn_core::vault::watch_vault(&watcher, vp, sink.clone());
        match app_state.open_vault_v2(vp).await {
            Ok(live) => {
                eprintln!(
                    "riddlenote-daemon: sync v2 node {} active for vault {vp} (ipc: {})",
                    live.node_id,
                    live.ipc_socket_path.display()
                );
                logs.info("vault", format!("active vault: {vp}"));
                let sink2 = index_sink.clone();
                let vp2 = vp.clone();
                tokio::spawn(async move {
                    let _ = rn_core::tag_index::vault_index_rebuild(sink2, vp2).await;
                });
            }
            Err(e) => {
                eprintln!("riddlenote-daemon: sync v2 startup failed for {vp} (continuing): {e}");
                logs.error("collab", format!("sync v2 startup failed for {vp}: {e}"));
            }
        }
    }

    let app = build_router(app_state.clone());

    logs.info(
        "daemon",
        format!(
            "riddlenote-daemon {} listening on {bind} (data-dir {}, {} vault(s) active)",
            http::VERSION,
            data_dir.display(),
            vaults_to_open.len()
        ),
    );
    eprintln!("riddlenote-daemon listening on {bind} (data-dir {})", data_dir.display());

    let shutdown = async {
        let ctrl_c = async {
            let _ = tokio::signal::ctrl_c().await;
        };
        #[cfg(unix)]
        let term = async {
            if let Ok(mut sig) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
                let _ = sig.recv().await;
            }
        };
        #[cfg(not(unix))]
        let term = std::future::pending::<()>();
        tokio::select! {
            _ = ctrl_c => {}
            _ = term => {}
        }
        eprintln!("riddlenote-daemon shutting down…");
    };

    match (tls_cert, tls_key) {
        (Some(cert), Some(key)) => {
            let tls = axum_server::tls_rustls::RustlsConfig::from_pem_file(cert, key)
                .await
                .map_err(|e| format!("invalid TLS config: {e}"))?;
            let handle = axum_server::Handle::new();
            let server = axum_server::bind_rustls(bind, tls).handle(handle.clone());
            tokio::spawn(async move {
                shutdown.await;
                handle.graceful_shutdown(Some(std::time::Duration::from_secs(10)));
            });
            server
                .serve(app.into_make_service_with_connect_info::<SocketAddr>())
                .await
                .map_err(|e| e.to_string())?;
        }
        _ => {
            let listener = tokio::net::TcpListener::bind(bind)
                .await
                .map_err(|e| format!("bind {bind} failed: {e}"))?;
            axum::serve(
                listener,
                app.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .with_graceful_shutdown(shutdown)
            .await
            .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// Build the full HTTP router (public health/dashboard/login, MCP, and
/// all authenticated `/v1` routes behind auth + rate-limit + logging
/// middleware). Shared by CLI `serve` and the in-app embedded server.
pub fn build_router(state: DaemonState) -> Router {
    Router::new()
        .merge(http::public_routes())
        .route("/mcp", post(mcp::handle_mcp))
        .route("/v1/mcp", post(mcp::handle_mcp))
        .merge(http::protected_routes())
        .layer(middleware::from_fn_with_state(
            state.clone(),
            http::auth_middleware,
        ))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            http::rate_limit_middleware,
        ))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            http::log_middleware,
        ))
        .layer(axum::extract::DefaultBodyLimit::max(64 * 1024 * 1024))
        .with_state(state)
}

/// Running embedded HTTP server (used by the Tauri app's Developer
/// options toggle). Dropping without `shutdown()` detaches the task;
/// the socket closes when the process exits.
pub struct EmbeddedHandle {
    addr: SocketAddr,
    shutdown: Option<tokio::sync::oneshot::Sender<()>>,
    join: tokio::task::JoinHandle<Result<(), String>>,
}

impl EmbeddedHandle {
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn is_running(&self) -> bool {
        !self.join.is_finished()
    }

    pub async fn shutdown(mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
        let _ = self.join.await;
    }
}

/// Start the API/MCP/dashboard server on `bind` (plain HTTP; the CLI
/// `serve` path additionally supports TLS via axum-server). The bind is
/// performed eagerly so address errors are reported synchronously.
pub async fn start_embedded(state: DaemonState, bind: SocketAddr) -> Result<EmbeddedHandle, String> {
    let listener = tokio::net::TcpListener::bind(bind)
        .await
        .map_err(|e| format!("bind {bind} failed: {e}"))?;
    let addr = listener.local_addr().map_err(|e| e.to_string())?;
    let app = build_router(state);
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    let join = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .with_graceful_shutdown(async move {
            let _ = rx.await;
        })
        .await
        .map_err(|e| e.to_string())
    });
    Ok(EmbeddedHandle {
        addr,
        shutdown: Some(tx),
        join,
    })
}

fn token_subcommand(args: &[String]) -> Result<(), String> {
    let data_dir = parse_flag(args, "--data-dir").map(PathBuf::from).unwrap_or_else(default_data_dir);
    let store = AuthStore::load(&data_dir)?;
    match args.get(2).map(|s| s.as_str()) {
        Some("create") => {
            let name = parse_flag(args, "--name").unwrap_or_else(|| "daemon-token".to_string());
            let scopes = parse_flag(args, "--scope")
                .map(|s| auth::parse_scopes(&s))
                .unwrap_or_else(|| vec!["read".to_string()]);
            let expires_at = parse_flag(args, "--expires-in-secs")
                .and_then(|v| v.parse::<u64>().ok())
                .map(|secs| {
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs() + secs)
                        .unwrap_or(0)
                });
            let (record, token) = store.create_token(&name, scopes, expires_at)?;
            println!("token id: {}", record.id);
            println!("token (shown once): {token}");
            Ok(())
        }
        Some("list") => {
            for t in store.list_tokens() {
                println!(
                    "{}\t{}\t{}\tcreated {}{}",
                    t.id,
                    t.name,
                    t.scopes.join(","),
                    t.created_at,
                    t.expires_at
                        .map(|e| format!("\texpires {e}"))
                        .unwrap_or_default()
                );
            }
            Ok(())
        }
        Some("revoke") => {
            let id = parse_flag(args, "--id").ok_or("--id is required")?;
            if store.revoke_token(&id)? {
                println!("revoked {id}");
            } else {
                println!("no token with id {id}");
            }
            Ok(())
        }
        _ => Err("usage: token create|list|revoke --data-dir DIR …".to_string()),
    }
}

fn password_subcommand(args: &[String]) -> Result<(), String> {
    let data_dir = parse_flag(args, "--data-dir").map(PathBuf::from).unwrap_or_else(default_data_dir);
    match args.get(2).map(|s| s.as_str()) {
        Some("set") => {
            let password = std::env::var("RN_DAEMON_PASSWORD")
                .map_err(|_| "RN_DAEMON_PASSWORD env var is required".to_string())?;
            if password.len() < 8 {
                return Err("password must be at least 8 characters".to_string());
            }
            let store = AuthStore::load(&data_dir)?;
            store.set_password(&password)?;
            println!("login password updated");
            Ok(())
        }
        _ => Err("usage: password set --data-dir DIR (RN_DAEMON_PASSWORD env)".to_string()),
    }
}

fn service_subcommand(args: &[String]) -> Result<(), String> {
    let data_dir = parse_flag(args, "--data-dir")
        .map(PathBuf::from)
        .unwrap_or_else(default_data_dir);
    let bind = parse_flag(args, "--bind")
        .or_else(|| std::env::var("RN_DAEMON_BIND").ok())
        .unwrap_or_else(|| "0.0.0.0:7432".to_string());
    let vaults: Vec<PathBuf> = parse_all_flags(args, "--vault")
        .into_iter()
        .map(PathBuf::from)
        .collect();
    let binary_path = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("riddlenote"));
    let cfg = service::ServiceConfig {
        binary_path,
        data_dir: data_dir.clone(),
        bind,
        vaults,
    };
    match args.get(2).map(|s| s.as_str()) {
        Some("install") => {
            let msg = service::install_service(&cfg)?;
            println!("{msg}");
            Ok(())
        }
        Some("uninstall") => {
            let msg = service::uninstall_service(&data_dir)?;
            println!("{msg}");
            Ok(())
        }
        Some("status") => {
            let msg = service::service_status()?;
            println!("{msg}");
            Ok(())
        }
        Some("render") => {
            let platform = parse_flag(args, "--platform").unwrap_or_else(|| {
                if cfg!(target_os = "windows") {
                    "windows".to_string()
                } else {
                    "linux".to_string()
                }
            });
            match platform.as_str() {
                "linux" => println!("{}", service::render_systemd_unit(&cfg)),
                "windows" => println!("{}", service::render_windows_task_xml(&cfg)),
                other => return Err(format!("unsupported --platform '{other}' (use linux or windows)")),
            }
            Ok(())
        }
        _ => Err("usage: service install|uninstall|status|render [--data-dir DIR] [--bind ADDR:PORT] [--vault PATH ...]".to_string()),
    }
}

/// Headless CLI entry point, dispatched from the unified `riddlenote`
/// binary (`riddlenote serve|token|password …`).
/// `args` includes argv[0]; the subcommand is read from args[1..].
pub async fn cli(args: Vec<String>) -> Result<(), String> {
    let cmd = args.get(1).map(|s| s.as_str()).unwrap_or("serve");
    let result: Result<(), String> = match cmd {
        "serve" | "--help" | "-h" | "help" => {
            if flag_present(&args, "--help") || flag_present(&args, "-h") || cmd != "serve" {
                println!("{HELP}");
                Ok(())
            } else {
                serve(&args).await
            }
        }
        "token" => token_subcommand(&args),
        "password" => password_subcommand(&args),
        "service" => service_subcommand(&args),
        other => Err(format!("unknown subcommand '{other}'\n\n{HELP}")),
    };
    result
}


#[cfg(test)]
mod lock_tests {
    use super::DataDirLock;

    #[test]
    fn data_dir_lock_blocks_second_holder_and_releases_on_drop() {
        let dir = std::env::temp_dir().join(format!("rn_daemon_lock_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let first = DataDirLock::acquire(&dir).expect("first lock");
        let second = DataDirLock::acquire(&dir);
        assert!(second.is_err(), "second lock must fail while first is held");
        drop(first);
        let third = DataDirLock::acquire(&dir).expect("lock must succeed after drop");
        drop(third);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
