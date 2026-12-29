//! Per-vault `rn-sync` v2 host wired into `rn-daemon` and `src-tauri` for local IPC clients
//! (Tauri desktop, CLI, HTTP API, and `rn-mcp`) and live `riddlenote/sync/2` QUIC peers.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use rn_core::database::{DatabasePool, RealDbSyncBackend};
use rn_sync::actor::{ClientWriteCmd, VaultEngine};
use rn_sync::db_transport::DbSyncCoordinator;
use rn_sync::index::IndexDb;
use rn_sync::ipc::{IpcDispatcher, IpcRequest, IpcResponse};
use rn_sync::lock::VaultLock;
use rn_sync::migrate::{migrate_from_legacy_docs_state, MigrationReport};
use rn_sync::net::{
    load_or_create_sync_secret_key, route_incoming_connection, Endpoint, EndpointAddr, EndpointId,
    IrohSyncNode, PeerAccess, SyncRoundStats, SyncV2AcceptFn,
};
use rn_sync::proto::PeerRole;
use rn_sync::scanner::ScanSummary;
use rn_sync::traits::{RealClock, RealFs};
use rn_sync::types::FileKind;
use rn_sync::watcher::{VaultFsWatcher, WatcherConfig};
use serde_json::{json, Value as JsonValue};

pub struct DaemonVaultHost {
    pub vault_id: String,
    pub index_path: PathBuf,
    pub ipc_socket_path: PathBuf,
    pub migration: MigrationReport,
    pub initial_scan: ScanSummary,
    pub dispatcher: IpcDispatcher<RealFs, RealClock>,
    _vault_lock: VaultLock,
}

impl DaemonVaultHost {
    /// Open a synchronous vault host under the single-owner `rn-sync` engine:
    /// 1. Acquire OS advisory lock on `<vault>/.riddlenote/engine.lock`
    /// 2. Ensure `<vault>/.riddlenote/vault.id` exists
    /// 3. Open `<data_dir>/sync/<vault_id>/index.db` (DELETE + synchronous=FULL, zero WAL)
    /// 4. Run one-time join-mode migration from `collab-docs-state.json` if present
    /// 5. Recover journal + run startup scan + expose `IpcDispatcher`
    pub fn open(data_dir: &Path, vault_root: &Path, replica_id: &str) -> Result<Self, String> {
        let vault_lock = VaultLock::acquire(vault_root).map_err(|e| e.to_string())?;
        let vault_id = ensure_vault_id(vault_root)?;

        let index_path = data_dir.join("sync").join(&vault_id).join("index.db");
        let ipc_socket_path = data_dir.join("ipc").join(format!("{vault_id}.sock"));

        let db = IndexDb::open(&index_path).map_err(|e| e.to_string())?;
        db.init_meta(replica_id, false).map_err(|e| e.to_string())?;

        let fs = RealFs::new(vault_root.to_path_buf());
        let clock = RealClock;
        let migration =
            migrate_from_legacy_docs_state(&fs, &db, &clock).map_err(|e| e.to_string())?;

        let mut engine = VaultEngine::new(fs, clock, db);
        let initial_scan = engine.startup().map_err(|e| e.to_string())?;
        let dispatcher = IpcDispatcher::new(Arc::new(Mutex::new(engine)));

        Ok(Self {
            vault_id,
            index_path,
            ipc_socket_path,
            migration,
            initial_scan,
            dispatcher,
            _vault_lock: vault_lock,
        })
    }
}

/// Full live per-vault `rn-sync` v2 host combining:
/// - OS advisory `.riddlenote/engine.lock`
/// - Single-owner `VaultEngine<RealFs, RealClock>` + `index.db` (DELETE + synchronous=FULL)
/// - `RealDbSyncBackend` over `DatabasePool` (DELETE + synchronous=FULL, `VACUUM INTO` snapshots)
/// - `VaultFsWatcher` (`notify` recursive watcher + periodic full-scan fallback)
/// - Live `IrohSyncNode` serving `riddlenote/sync/2` over QUIC (zero `iroh-docs`)
/// - Unix domain socket JSON-lines IPC server (`<data_dir>/ipc/<vault_id>.sock`)
pub struct LiveVaultHost {
    pub vault_id: String,
    pub vault_root: PathBuf,
    pub node_id: String,
    pub index_path: PathBuf,
    pub ipc_socket_path: PathBuf,
    pub migration: MigrationReport,
    pub initial_scan: ScanSummary,
    pub engine: Arc<Mutex<VaultEngine<RealFs, RealClock>>>,
    pub dispatcher: IpcDispatcher<RealFs, RealClock>,
    pub node: IrohSyncNode<RealFs, RealClock>,
    pub watcher: VaultFsWatcher,
    db_backend: Arc<Mutex<dyn rn_sync::db_transport::DbSyncBackend>>,
    _vault_lock: VaultLock,
    on_local_scan_changed: Arc<Mutex<Option<Arc<dyn Fn() + Send + Sync>>>>,
    ipc_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl LiveVaultHost {
    pub async fn open(
        data_dir: &Path,
        vault_root: &Path,
        db_pool: DatabasePool,
    ) -> Result<Arc<Self>, String> {
        Self::open_with_endpoint(data_dir, vault_root, db_pool, None).await
    }

    /// Open a live `rn-sync` v2 host. When `shared_endpoint` is provided (from `CollabEngine`'s
    /// `iroh_secret.key` endpoint), `riddlenote/sync/2` attaches to that single QUIC endpoint so
    /// all paired peers in `collab.json` share one EndpointId with zero duplicate sockets.
    pub async fn open_with_endpoint(
        data_dir: &Path,
        vault_root: &Path,
        db_pool: DatabasePool,
        shared_endpoint: Option<Endpoint>,
    ) -> Result<Arc<Self>, String> {
        let vault_lock = VaultLock::acquire(vault_root).map_err(|e| e.to_string())?;
        let had_vault_id = vault_root.join(".riddlenote").join("vault.id").exists();
        let vault_id = ensure_vault_id(vault_root)?;

        let (node_id, standalone_key) = match &shared_endpoint {
            Some(ep) => (ep.id().to_string(), None),
            None => {
                let key = load_or_create_sync_secret_key(data_dir, "iroh_secret.key")
                    .map_err(|e| e.to_string())?;
                (key.public().to_string(), Some(key))
            }
        };

        let index_path = data_dir.join("sync").join(&vault_id).join("index.db");
        let is_fresh_index = !index_path.exists();
        let ipc_socket_path = data_dir.join("ipc").join(format!("{vault_id}.sock"));

        let db = IndexDb::open(&index_path).map_err(|e| e.to_string())?;
        // If this vault folder already had a vault.id on disk while index.db is brand new
        // (e.g. app reinstall / key reset), start in join_mode so the first peer sync adopts
        // existing files and 3-way CRDT-merges offline edits cleanly.
        let join_mode = had_vault_id && is_fresh_index;
        db.init_meta(&node_id, join_mode).map_err(|e| e.to_string())?;

        let fs = RealFs::new(vault_root.to_path_buf());
        let clock = RealClock;
        let migration =
            migrate_from_legacy_docs_state(&fs, &db, &clock).map_err(|e| e.to_string())?;

        let mut engine = VaultEngine::new(fs, clock, db);
        let initial_scan = engine.startup().map_err(|e| e.to_string())?;
        let engine_arc = Arc::new(Mutex::new(engine));

        // Build RealDbSyncBackend resolving file_id -> rel_path directly from index.db
        // without locking `engine_arc` (prevents recursive/AB-BA mutex deadlocks during
        // startup `.rdb` reconciliation and concurrent QUIC DB sync).
        let index_path_for_resolver = index_path.clone();
        let db_backend_raw = RealDbSyncBackend::with_resolver(
            vault_root.to_path_buf(),
            db_pool,
            node_id.clone(),
            Arc::new(move |file_id: &str| {
                let idx = IndexDb::open(&index_path_for_resolver).ok()?;
                idx.get_entry(file_id)
                    .ok()
                    .flatten()
                    .filter(|e| !e.deleted)
                    .map(|e| e.rel_path)
            }),
        );
        let mut db_backend_box: Box<dyn rn_sync::db_transport::DbSyncBackend> =
            Box::new(db_backend_raw);

        // Reconcile startup state for every live `.rdb` database in the vault.
        // Never hold `engine_arc` while calling into `db_backend_box`.
        {
            let rdb_ids: Vec<String> = engine_arc
                .lock()
                .map_err(|_| "engine mutex poisoned".to_string())?
                .db
                .list_entries()
                .map_err(|e| e.to_string())?
                .into_iter()
                .filter(|e| !e.deleted && e.kind == FileKind::Database)
                .map(|e| e.file_id)
                .collect();
            if !rdb_ids.is_empty() {
                let reconcile_db = IndexDb::open(&index_path).map_err(|e| e.to_string())?;
                for fid in rdb_ids {
                    let _ = DbSyncCoordinator::reconcile_startup(
                        &reconcile_db,
                        &mut *db_backend_box,
                        &fid,
                        false,
                    );
                }
            }
        }

        let db_backend: Arc<Mutex<dyn rn_sync::db_transport::DbSyncBackend>> =
            Arc::from(Mutex::new(BoxedDbBackend(db_backend_box)));

        let on_local_scan_changed: Arc<Mutex<Option<Arc<dyn Fn() + Send + Sync>>>> =
            Arc::new(Mutex::new(None));
        let scan_cb_slot = on_local_scan_changed.clone();
        rn_sync::debug_log::init_for_vault(vault_root);
        let watcher = VaultFsWatcher::start(
            vault_root.to_path_buf(),
            engine_arc.clone(),
            WatcherConfig::default(),
            Some(Arc::new(move |summary: &ScanSummary| {
                let changed = summary.created
                    + summary.edited
                    + summary.atomic_saved
                    + summary.moved_by_inode
                    + summary.moved_by_hash
                    + summary.deleted;
                if changed > 0 {
                    if let Ok(guard) = scan_cb_slot.lock() {
                        if let Some(cb) = guard.as_ref() {
                            cb();
                        }
                    }
                }
            })),
        )
        .map_err(|e| e.to_string())?;

        let node = match shared_endpoint {
            Some(ep) => IrohSyncNode::attach_to_endpoint(
                ep,
                engine_arc.clone(),
                Some(db_backend.clone()),
                PeerAccess::default(),
            ),
            None => IrohSyncNode::bind(
                standalone_key.expect("standalone key present"),
                engine_arc.clone(),
                Some(db_backend.clone()),
                PeerAccess::default(),
            )
            .await
            .map_err(|e| e.to_string())?,
        };

        let dispatcher = IpcDispatcher::new(engine_arc.clone());
        let ipc_task = spawn_unix_ipc_server(&ipc_socket_path, dispatcher.clone());

        let host = Arc::new(Self {
            vault_id,
            vault_root: vault_root.to_path_buf(),
            node_id,
            index_path,
            ipc_socket_path,
            migration,
            initial_scan,
            engine: engine_arc,
            dispatcher,
            node,
            watcher,
            db_backend,
            _vault_lock: vault_lock,
            on_local_scan_changed,
            ipc_task: Mutex::new(ipc_task),
        });
        host.refresh_peer_access_from_collab();
        Ok(host)
    }

    pub fn set_on_local_scan_changed(&self, cb: Arc<dyn Fn() + Send + Sync>) {
        if let Ok(mut guard) = self.on_local_scan_changed.lock() {
            *guard = Some(cb);
        }
    }

    /// Synchronize `PeerAccess` rules (roles + allowed path prefixes) on the `riddlenote/sync/2`
    /// boundary directly from `<vault>/.riddlenote/collab.json`.
    pub fn refresh_peer_access_from_collab(&self) {
        let Ok(collab) = rn_core::collab::store::load_collab_file(&self.vault_root.to_string_lossy())
        else {
            return;
        };
        if collab.shares.is_empty() && collab.trusted_devices.is_empty() {
            return;
        }
        let mut map: HashMap<String, PeerAccess> = HashMap::new();
        let mut full_vault_peers: std::collections::HashSet<String> = std::collections::HashSet::new();
        for share in &collab.shares {
            let is_vault_scope = matches!(share.scope, rn_core::collab::ShareScope::Vault);
            let scope_prefix = match share.scope {
                rn_core::collab::ShareScope::Vault => String::new(),
                rn_core::collab::ShareScope::Folder | rn_core::collab::ShareScope::File => {
                    let raw = if !share.local_root.trim().is_empty() {
                        share.local_root.trim()
                    } else {
                        share.target_path.trim()
                    };
                    raw.trim_matches('/').to_string()
                }
            };
            if !share.owner_node_id.is_empty() && share.owner_node_id != self.node_id {
                let entry = map
                    .entry(share.owner_node_id.clone())
                    .or_insert_with(|| PeerAccess {
                        role: PeerRole::Owner,
                        allowed_prefixes: Vec::new(),
                    });
                entry.role = PeerRole::Owner;
                if is_vault_scope {
                    full_vault_peers.insert(share.owner_node_id.clone());
                    entry.allowed_prefixes.clear();
                } else if !full_vault_peers.contains(&share.owner_node_id)
                    && !scope_prefix.is_empty()
                    && !entry.allowed_prefixes.contains(&scope_prefix)
                {
                    entry.allowed_prefixes.push(scope_prefix.clone());
                }
            }
            for peer in &share.peers {
                if peer.node_id.is_empty() || peer.node_id == self.node_id {
                    continue;
                }
                let role = if peer.role.eq_ignore_ascii_case("viewer")
                    || peer.role.eq_ignore_ascii_case("readonly")
                    || peer.role.eq_ignore_ascii_case("read_only")
                {
                    PeerRole::ReadOnly
                } else {
                    PeerRole::Editor
                };
                let entry = map
                    .entry(peer.node_id.clone())
                    .or_insert_with(|| PeerAccess {
                        role,
                        allowed_prefixes: Vec::new(),
                    });
                if matches!(role, PeerRole::Editor) && matches!(entry.role, PeerRole::ReadOnly) {
                    entry.role = PeerRole::Editor;
                }
                if is_vault_scope && peer.allowed_paths.is_empty() {
                    full_vault_peers.insert(peer.node_id.clone());
                    entry.allowed_prefixes.clear();
                } else if !full_vault_peers.contains(&peer.node_id) {
                    if !peer.allowed_paths.is_empty() {
                        for ap in &peer.allowed_paths {
                            let clean = ap.trim().trim_matches('/').to_string();
                            if !clean.is_empty() && !entry.allowed_prefixes.contains(&clean) {
                                entry.allowed_prefixes.push(clean);
                            }
                        }
                    } else if !scope_prefix.is_empty()
                        && !entry.allowed_prefixes.contains(&scope_prefix)
                    {
                        entry.allowed_prefixes.push(scope_prefix.clone());
                    }
                }
            }
        }
        for dev in &collab.trusted_devices {
            if dev.node_id.is_empty() || dev.node_id == self.node_id {
                continue;
            }
            map.entry(dev.node_id.clone()).or_insert_with(|| PeerAccess {
                role: PeerRole::Editor,
                allowed_prefixes: Vec::new(),
            });
        }
        // Strictly reject incoming writes from unknown peers once collab.json has peers configured.
        let strict_default = PeerAccess {
            role: PeerRole::ReadOnly,
            allowed_prefixes: vec!["__untrusted_peer__".to_string()],
        };
        self.node.replace_peer_access_map(map, strict_default);
    }

    /// Write a vault file serially through `VaultEngine::client_write` (6-step journaled
    /// `safe_write` + CRDT update) using the current live generation.
    pub fn client_write_latest(&self, rel_path: &str, bytes: Vec<u8>) -> Result<bool, String> {
        let mut eng = self
            .engine
            .lock()
            .map_err(|_| "engine mutex poisoned".to_string())?;
        let base_generation = eng
            .db
            .get_live_entry_by_path(rel_path)
            .map_err(|e| e.to_string())?
            .map(|e| e.generation)
            .unwrap_or(0);
        static WRITE_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let seq = WRITE_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let req_id = format!("tauri-write-{}-{seq}", crate::now_ms());
        let ack = eng
            .client_write(ClientWriteCmd {
                request_id: req_id,
                rel_path: rel_path.to_string(),
                base_generation,
                bytes,
            })
            .map_err(|e| e.to_string())?;
        Ok(!ack.deduplicated)
    }

    /// Reconcile `db_sync_state` in `index.db` against every live `.rdb` file on disk
    /// (refreshing cached frontiers and rotating writer IDs if an older backup was restored).
    /// Never holds `self.engine` while locking `self.db_backend`.
    pub fn reconcile_databases(&self) -> Result<usize, String> {
        let rdb_ids: Vec<String> = {
            let eng = self
                .engine
                .lock()
                .map_err(|_| "engine mutex poisoned".to_string())?;
            eng.db
                .list_entries()
                .map_err(|e| e.to_string())?
                .into_iter()
                .filter(|e| !e.deleted && e.kind == FileKind::Database)
                .map(|e| e.file_id)
                .collect()
        };
        if rdb_ids.is_empty() {
            return Ok(0);
        }
        let reconcile_db = IndexDb::open(&self.index_path).map_err(|e| e.to_string())?;
        let mut backend = self
            .db_backend
            .lock()
            .map_err(|_| "db_backend mutex poisoned".to_string())?;
        let mut reconciled = 0usize;
        for fid in rdb_ids {
            if DbSyncCoordinator::reconcile_startup(&reconcile_db, &mut *backend, &fid, false)
                .is_ok()
            {
                reconciled += 1;
            }
        }
        Ok(reconciled)
    }

    pub fn rescan(&self) -> Result<ScanSummary, String> {
        let summary = {
            let mut eng = self
                .engine
                .lock()
                .map_err(|_| "engine mutex poisoned".to_string())?;
            eng.rescan().map_err(|e| e.to_string())?
        };
        let _ = self.reconcile_databases();
        Ok(summary)
    }

    /// Put this vault's `VaultEngine` into two-way Merge Vault (`join_mode`) before syncing
    /// a newly mounted share onto an existing local vault folder.
    pub fn enter_join_mode(&self) -> Result<usize, String> {
        let mut eng = self
            .engine
            .lock()
            .map_err(|_| "engine mutex poisoned".to_string())?;
        eng.enter_join_mode().map_err(|e| e.to_string())
    }

    pub fn status_json(&self) -> Result<JsonValue, String> {
        let eng = self
            .engine
            .lock()
            .map_err(|_| "engine mutex poisoned".to_string())?;
        let entries = eng.db.list_entries().map_err(|e| e.to_string())?;
        let live_files = entries.iter().filter(|e| !e.deleted).count();
        let tombstones = entries.iter().filter(|e| e.deleted).count();
        let pending = eng.db.list_pending().map_err(|e| e.to_string())?;
        Ok(json!({
            "protocol": "riddlenote/sync/2",
            "vaultId": self.vault_id,
            "vaultRoot": self.vault_root.to_string_lossy(),
            "nodeId": self.node_id,
            "ipcSocket": self.ipc_socket_path.to_string_lossy(),
            "liveFiles": live_files,
            "tombstones": tombstones,
            "pendingItems": pending,
            "initialScan": {
                "unchanged": self.initial_scan.unchanged,
                "created": self.initial_scan.created,
                "edited": self.initial_scan.edited + self.initial_scan.atomic_saved,
                "moved": self.initial_scan.moved_by_inode + self.initial_scan.moved_by_hash,
                "deleted": self.initial_scan.deleted,
            }
        }))
    }

    pub async fn sync_peer(&self, peer_id: &str, share_id: &str) -> Result<SyncRoundStats, String> {
        self.refresh_peer_access_from_collab();
        let ep: EndpointId = peer_id
            .trim()
            .parse()
            .map_err(|e| format!("invalid peer endpoint id '{peer_id}': {e}"))?;
        self.node
            .sync_with_peer(EndpointAddr::from(ep), share_id)
            .await
            .map_err(|e| e.to_string())
    }
}

impl Drop for LiveVaultHost {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.ipc_task.lock() {
            if let Some(handle) = guard.take() {
                handle.abort();
            }
        }
        let _ = std::fs::remove_file(&self.ipc_socket_path);
    }
}

/// Thin wrapper so `Box<dyn DbSyncBackend>` can sit inside `Arc<Mutex<dyn DbSyncBackend>>`.
struct BoxedDbBackend(Box<dyn rn_sync::db_transport::DbSyncBackend>);

impl rn_sync::db_transport::DbSyncBackend for BoxedDbBackend {
    fn db_id(&self, file_id: &str) -> rn_sync::SyncResult<String> {
        self.0.db_id(file_id)
    }
    fn set_db_id(&mut self, file_id: &str, new_db_id: &str) -> rn_sync::SyncResult<()> {
        self.0.set_db_id(file_id, new_db_id)
    }
    fn rotate_writer_id(&mut self, file_id: &str) -> rn_sync::SyncResult<String> {
        self.0.rotate_writer_id(file_id)
    }
    fn frontier(&self, file_id: &str) -> rn_sync::SyncResult<std::collections::BTreeMap<String, i64>> {
        self.0.frontier(file_id)
    }
    fn export_delta(
        &self,
        file_id: &str,
        peer_frontier: &std::collections::BTreeMap<String, i64>,
    ) -> rn_sync::SyncResult<rn_sync::proto::DbDeltaPayload> {
        self.0.export_delta(file_id, peer_frontier)
    }
    fn apply_delta(
        &mut self,
        file_id: &str,
        payload: &rn_sync::proto::DbDeltaPayload,
    ) -> rn_sync::SyncResult<usize> {
        self.0.apply_delta(file_id, payload)
    }
}

#[cfg(unix)]
fn spawn_unix_ipc_server(
    socket_path: &Path,
    dispatcher: IpcDispatcher<RealFs, RealClock>,
) -> Option<tokio::task::JoinHandle<()>> {
    use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
    use tokio::net::UnixListener;

    if let Some(parent) = socket_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::remove_file(socket_path);
    let listener = UnixListener::bind(socket_path).ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = std::fs::set_permissions(socket_path, std::fs::Permissions::from_mode(0o600));
    }

    Some(tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            let disp = dispatcher.clone();
            tokio::spawn(async move {
                let (read_half, mut write_half) = stream.into_split();
                let mut reader = BufReader::new(read_half);
                let mut line = String::new();
                while let Ok(n) = reader.read_line(&mut line).await {
                    if n == 0 {
                        break;
                    }
                    let resp = match serde_json::from_str::<IpcRequest>(line.trim()) {
                        Ok(req) => disp.handle(req),
                        Err(e) => IpcResponse::Error {
                            code: "bad_json".to_string(),
                            message: format!("invalid IPC JSON: {e}"),
                        },
                    };
                    if let Ok(mut out) = serde_json::to_string(&resp) {
                        out.push('\n');
                        if write_half.write_all(out.as_bytes()).await.is_err() {
                            break;
                        }
                    }
                    line.clear();
                }
            });
        }
    }))
}

#[cfg(not(unix))]
fn spawn_unix_ipc_server(
    _socket_path: &Path,
    _dispatcher: IpcDispatcher<RealFs, RealClock>,
) -> Option<tokio::task::JoinHandle<()>> {
    None
}

/// Process-wide registry of active `LiveVaultHost` instances (shared by `rn-daemon` and `src-tauri`).
/// Supports multiple open vaults sharing a single `iroh::Endpoint` with per-connection
/// `share_id` / `vault_id` routing over `riddlenote/sync/2`.
#[derive(Clone, Default)]
pub struct SyncV2Registry {
    hosts: Arc<tokio::sync::Mutex<HashMap<PathBuf, Arc<LiveVaultHost>>>>,
    shared_endpoint: Arc<tokio::sync::Mutex<Option<Endpoint>>>,
}

impl SyncV2Registry {
    fn key(vault_root: &Path) -> PathBuf {
        std::fs::canonicalize(vault_root).unwrap_or_else(|_| vault_root.to_path_buf())
    }

    /// Configure the process-wide shared `iroh::Endpoint` so every vault opened through
    /// `open_or_get` attaches to that single QUIC endpoint without binding duplicate sockets.
    pub async fn set_shared_endpoint(&self, endpoint: Endpoint) {
        *self.shared_endpoint.lock().await = Some(endpoint);
    }

    pub async fn open_or_get(
        &self,
        data_dir: &Path,
        vault_root: &Path,
        db_pool: DatabasePool,
    ) -> Result<Arc<LiveVaultHost>, String> {
        let ep = self.shared_endpoint.lock().await.clone();
        self.open_or_get_with_endpoint(data_dir, vault_root, db_pool, ep)
            .await
    }

    pub async fn open_or_get_with_endpoint(
        &self,
        data_dir: &Path,
        vault_root: &Path,
        db_pool: DatabasePool,
        shared_endpoint: Option<Endpoint>,
    ) -> Result<Arc<LiveVaultHost>, String> {
        let key = Self::key(vault_root);
        let mut guard = self.hosts.lock().await;
        if let Some(existing) = guard.get(&key) {
            existing.refresh_peer_access_from_collab();
            return Ok(existing.clone());
        }
        let ep = match shared_endpoint {
            Some(ep) => Some(ep),
            None => self.shared_endpoint.lock().await.clone(),
        };
        let host =
            LiveVaultHost::open_with_endpoint(data_dir, vault_root, db_pool, ep)
                .await?;
        guard.insert(key, host.clone());
        Ok(host)
    }

    pub async fn get_open(&self, vault_root: &Path) -> Option<Arc<LiveVaultHost>> {
        let key = Self::key(vault_root);
        self.hosts.lock().await.get(&key).cloned()
    }

    pub async fn list_open_vaults(&self) -> Vec<Arc<LiveVaultHost>> {
        self.hosts.lock().await.values().cloned().collect()
    }

    /// Evict all cached QUIC peer connections across every open vault (e.g. on mobile
    /// network switch or wake from Doze) so the next sync pass dials fresh sockets.
    pub async fn evict_all_connections(&self) {
        let hosts = self.list_open_vaults().await;
        for h in hosts {
            h.node.evict_all_connections().await;
        }
    }

    /// Resolve which open `LiveVaultHost` owns an incoming `riddlenote/sync/2` `share_id`.
    /// Matches by `vault_id` first, then by `share.id` in each open vault's `collab.json`.
    /// Only falls back to a single open vault when exactly 1 vault is open and `share_id` is
    /// absent or `"default"`. Never cross-routes between multiple open vaults.
    pub async fn resolve_host_for_share(&self, share_id: Option<&str>) -> Option<Arc<LiveVaultHost>> {
        let hosts: Vec<Arc<LiveVaultHost>> = self.hosts.lock().await.values().cloned().collect();
        if let Some(sid) = share_id.map(str::trim).filter(|s| !s.is_empty()) {
            for h in &hosts {
                if h.vault_id == sid {
                    h.refresh_peer_access_from_collab();
                    return Some(h.clone());
                }
            }
            for h in &hosts {
                if let Ok(collab) =
                    rn_core::collab::store::load_collab_file(&h.vault_root.to_string_lossy())
                {
                    if collab.shares.iter().any(|s| s.id == sid) {
                        h.refresh_peer_access_from_collab();
                        return Some(h.clone());
                    }
                }
            }
        }
        if hosts.len() == 1 && matches!(share_id.map(str::trim), None | Some("") | Some("default")) {
            let h = hosts[0].clone();
            h.refresh_peer_access_from_collab();
            return Some(h);
        }
        None
    }

    /// Multi-vault `riddlenote/sync/2` accept handler suitable for mounting ONCE on
    /// `CollabEngine::register_sync_v2_handler`. Routes every incoming QUIC connection to the
    /// matching open vault by inspecting the `Handshake.share_id`.
    pub fn accept_connection_fn(&self) -> SyncV2AcceptFn {
        let registry = self.clone();
        Arc::new(move |connection| {
            let reg = registry.clone();
            Box::pin(async move {
                route_incoming_connection(connection, move |share_id| async move {
                    reg.resolve_host_for_share(share_id.as_deref())
                        .await
                        .map(|h| h.node.node_handle())
                })
                .await;
            })
        })
    }

    /// Trigger a watcher rescan on whichever open vault contains `file_path` (e.g. an `.rdb` path).
    pub fn notify_db_file_change(&self, file_path: &Path) {
        let target = std::fs::canonicalize(file_path).unwrap_or_else(|_| file_path.to_path_buf());
        if let Ok(guard) = self.hosts.try_lock() {
            for (vault_key, host) in guard.iter() {
                if target.starts_with(vault_key) {
                    host.watcher.trigger_rescan();
                    return;
                }
            }
        }
    }

    /// If a `LiveVaultHost` is active for `vault_root`, route the write serially through
    /// `VaultEngine::client_write`. Returns `None` if no v2 host is open for this vault yet.
    pub fn try_client_write(
        &self,
        vault_root: &Path,
        rel_path: &str,
        bytes: Vec<u8>,
    ) -> Option<Result<bool, String>> {
        let key = Self::key(vault_root);
        let host = self.hosts.try_lock().ok()?.get(&key)?.clone();
        Some(host.client_write_latest(rel_path, bytes))
    }

    pub async fn close(&self, vault_root: &Path) {
        let key = Self::key(vault_root);
        self.hosts.lock().await.remove(&key);
    }

    pub fn notify_fs_change(&self, vault_root: &Path) {
        let key = Self::key(vault_root);
        if let Ok(guard) = self.hosts.try_lock() {
            if let Some(host) = guard.get(&key) {
                host.watcher.trigger_rescan();
            }
        }
    }

    pub async fn status_json(
        &self,
        data_dir: &Path,
        vault_root: &Path,
        db_pool: DatabasePool,
    ) -> Result<JsonValue, String> {
        let host = self.open_or_get(data_dir, vault_root, db_pool).await?;
        host.status_json()
    }

    pub async fn rescan(
        &self,
        data_dir: &Path,
        vault_root: &Path,
        db_pool: DatabasePool,
    ) -> Result<JsonValue, String> {
        let host = self.open_or_get(data_dir, vault_root, db_pool).await?;
        let s = host.rescan()?;
        Ok(json!({
            "unchanged": s.unchanged,
            "created": s.created,
            "edited": s.edited + s.atomic_saved,
            "moved": s.moved_by_inode + s.moved_by_hash,
            "deleted": s.deleted,
        }))
    }

    pub async fn dispatch_ipc(
        &self,
        data_dir: &Path,
        vault_root: &Path,
        db_pool: DatabasePool,
        req: IpcRequest,
    ) -> Result<IpcResponse, String> {
        let host = self.open_or_get(data_dir, vault_root, db_pool).await?;
        Ok(host.dispatcher.handle(req))
    }

    pub async fn sync_peer(
        &self,
        data_dir: &Path,
        vault_root: &Path,
        db_pool: DatabasePool,
        peer_id: &str,
        share_id: &str,
    ) -> Result<JsonValue, String> {
        let host = self.open_or_get(data_dir, vault_root, db_pool).await?;
        let stats = host.sync_peer(peer_id, share_id).await?;
        Ok(json!({
            "peerId": stats.peer_id,
            "sentMessages": stats.sent_messages,
            "receivedMessages": stats.received_messages,
            "fetchedBlobs": stats.fetched_blobs,
            "dbOpsApplied": stats.db_ops_applied,
        }))
    }
}

fn ensure_vault_id(vault_root: &Path) -> Result<String, String> {
    let meta_dir = vault_root.join(".riddlenote");
    std::fs::create_dir_all(&meta_dir).map_err(|e| e.to_string())?;
    let id_path = meta_dir.join("vault.id");
    if id_path.exists() {
        let existing = std::fs::read_to_string(&id_path).map_err(|e| e.to_string())?;
        let trimmed = existing.trim();
        if !trimmed.is_empty() {
            return Ok(trimmed.to_string());
        }
    }
    let mut rnd = [0u8; 16];
    getrandom::getrandom(&mut rnd).map_err(|e| format!("CSPRNG failed: {e}"))?;
    let id = format!("v-{}", hex::encode(rnd));
    std::fs::write(&id_path, &id).map_err(|e| e.to_string())?;
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::engine::general_purpose::STANDARD as BASE64;
    use base64::Engine as _;
    use rn_sync::ipc::IPC_PROTOCOL_VERSION;

    #[test]
    fn daemon_vault_host_boots_locks_migrates_and_serves_ipc() {
        let base = std::env::temp_dir().join(format!(
            "rn_daemon_sync_ipc_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let data_dir = base.join("data");
        let vault_dir = base.join("vault");
        std::fs::create_dir_all(&vault_dir).unwrap();
        std::fs::write(vault_dir.join("hello.md"), b"initial").unwrap();

        let host = DaemonVaultHost::open(&data_dir, &vault_dir, "daemon-dev-1").expect("open host");
        assert_eq!(host.initial_scan.created, 1);

        // Second engine on the same vault must be blocked by OS advisory lock.
        assert!(DaemonVaultHost::open(&data_dir, &vault_dir, "daemon-dev-2").is_err());

        // Verify IPC hello + read + optimistic write.
        assert_eq!(
            host.dispatcher.handle(IpcRequest::Hello {
                client_name: "cli".to_string(),
                protocol_version: IPC_PROTOCOL_VERSION,
            }),
            IpcResponse::HelloAck {
                protocol_version: IPC_PROTOCOL_VERSION,
                upgrade_required: false,
            }
        );

        let read_resp = host.dispatcher.handle(IpcRequest::ReadFile {
            rel_path: "hello.md".to_string(),
        });
        let gen1 = match read_resp {
            IpcResponse::FileContent { generation, .. } => generation,
            other => panic!("unexpected read response: {other:?}"),
        };

        let write_resp = host.dispatcher.handle(IpcRequest::WriteFile {
            request_id: "req-daemon-1".to_string(),
            rel_path: "hello.md".to_string(),
            base_generation: gen1,
            bytes_b64: BASE64.encode(b"updated via daemon ipc"),
        });
        assert!(matches!(write_resp, IpcResponse::WriteAck { .. }));
        assert_eq!(
            std::fs::read(vault_dir.join("hello.md")).unwrap(),
            b"updated via daemon ipc"
        );

        drop(host);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn live_vault_host_registry_boots_watcher_quic_and_ipc() {
        let base = std::env::temp_dir().join(format!(
            "rn_daemon_live_v2_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let data_dir = base.join("data");
        let vault_dir = base.join("vault");
        std::fs::create_dir_all(&vault_dir).unwrap();
        std::fs::write(vault_dir.join("note.md"), b"live v2").unwrap();

        let registry = SyncV2Registry::default();
        let pool = DatabasePool::default();
        let status = registry
            .status_json(&data_dir, &vault_dir, pool.clone())
            .await
            .expect("status_json");
        assert_eq!(status["protocol"], "riddlenote/sync/2");
        assert_eq!(status["liveFiles"], 1);
        assert!(!status["nodeId"].as_str().unwrap_or_default().is_empty());

        let resp = registry
            .dispatch_ipc(
                &data_dir,
                &vault_dir,
                pool,
                IpcRequest::Hello {
                    client_name: "tauri".to_string(),
                    protocol_version: IPC_PROTOCOL_VERSION,
                },
            )
            .await
            .expect("dispatch_ipc");
        assert_eq!(
            resp,
            IpcResponse::HelloAck {
                protocol_version: IPC_PROTOCOL_VERSION,
                upgrade_required: false,
            }
        );

        registry.close(&vault_dir).await;
        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn live_vault_host_boots_with_rdb_without_deadlock() {
        let base = std::env::temp_dir().join(format!(
            "rn_daemon_live_rdb_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let data_dir = base.join("data");
        let vault_dir = base.join("vault");
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::create_dir_all(&vault_dir).unwrap();
        // Create a real `.rdb` database inside the vault so startup exercises `.rdb` reconciliation.
        let rdb_path = vault_dir.join("tasks.rdb");
        let db = rn_core::database::Database::open(&rdb_path, "test-node").unwrap();
        drop(db);

        let reg = SyncV2Registry::default();
        let host = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            reg.open_or_get(&data_dir, &vault_dir, DatabasePool::default()),
        )
        .await
        .expect("LiveVaultHost startup deadlocked on .rdb vault")
        .expect("open_or_get failed");

        let scan = host.rescan().expect("rescan");
        assert!(scan.unchanged >= 1);
        let _ = std::fs::remove_dir_all(&base);
    }
}
