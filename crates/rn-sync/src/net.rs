//! Live `iroh` QUIC transport for `riddlenote/sync/2` (replaces `iroh-docs`).
//!
//! - Uses `SYNC_V2_ALPN = b"riddlenote/sync/2"` over `iroh::Endpoint` + `iroh::protocol::Router`.
//! - Single-connection tie-breaking via `should_initiate_connection(local_id, remote_id)`.
//! - Bi-directional QUIC streams carrying JSON `SyncMessage` frames (capped at 64 MiB).
//! - Pulls missing binary/content blobs over the same QUIC connection before invoking
//!   `VaultEngine::handle_sync_message`, and exchanges `.rdb` frontiers/deltas via `DbSyncBackend`.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use std::future::Future;
use std::pin::Pin;

pub use iroh::endpoint::Connection;
use iroh::protocol::{AcceptError, ProtocolHandler, Router};
pub use iroh::{Endpoint, EndpointAddr, EndpointId, SecretKey};

pub type SyncV2AcceptFn =
    Arc<dyn Fn(Connection) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync>;
use tokio::sync::Mutex as AsyncMutex;

use crate::actor::VaultEngine;
use crate::db_transport::DbSyncBackend;
use crate::proto::{
    should_initiate_connection, PeerRole, SyncMessage, SYNC_V2_ALPN,
};
use crate::traits::{Clock, Fs};
use crate::types::{DbSyncRecord, FileKind};
use crate::{SyncError, SyncResult};

const MAX_FRAME_BYTES: usize = 64 * 1024 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone)]
pub struct PeerAccess {
    pub role: PeerRole,
    pub allowed_prefixes: Vec<String>,
}

impl Default for PeerAccess {
    fn default() -> Self {
        Self {
            role: PeerRole::Editor,
            allowed_prefixes: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct SyncRoundStats {
    pub peer_id: String,
    pub sent_messages: usize,
    pub received_messages: usize,
    pub fetched_blobs: usize,
    pub db_ops_applied: usize,
}

/// Load or generate a persistent 32-byte Ed25519 `SecretKey` using the OS CSPRNG (`getrandom`),
/// written atomically with `0o600` permissions on Unix.
pub fn load_or_create_sync_secret_key(dir: &Path, filename: &str) -> SyncResult<SecretKey> {
    fs::create_dir_all(dir)?;
    let key_path = dir.join(filename);
    if key_path.exists() {
        let bytes = fs::read(&key_path)?;
        if bytes.len() == 32 {
            let mut arr = [0u8; 32];
            arr.copy_from_slice(&bytes);
            return Ok(SecretKey::from_bytes(&arr));
        }
    }
    let mut seed = [0u8; 32];
    getrandom::getrandom(&mut seed)
        .map_err(|e| SyncError::Io(format!("OS CSPRNG failed while generating sync key: {e}")))?;
    let key = SecretKey::from_bytes(&seed);
    let tmp_path = dir.join(format!("{filename}.{}.tmp", std::process::id()));
    {
        use std::io::Write as _;
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&tmp_path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let _ = f.set_permissions(fs::Permissions::from_mode(0o600));
        }
        f.write_all(&key.to_bytes())?;
        f.sync_all()?;
    }
    fs::rename(&tmp_path, &key_path).inspect_err(|_| {
        let _ = fs::remove_file(&tmp_path);
    })?;
    Ok(key)
}

/// Shared state accessed by incoming QUIC handlers and outbound sync calls.
struct SyncV2State<F: Fs + Send + 'static, C: Clock + Send + 'static> {
    engine: Arc<Mutex<VaultEngine<F, C>>>,
    db_backend: Option<Arc<Mutex<dyn DbSyncBackend>>>,
    peer_access: Mutex<HashMap<String, PeerAccess>>,
    default_access: Mutex<PeerAccess>,
    on_db_applied: Mutex<Option<Arc<dyn Fn(&str) + Send + Sync>>>,
    on_files_applied: Mutex<Option<Arc<dyn Fn(Vec<String>) + Send + Sync>>>,
    on_peer_activity: Mutex<Option<Arc<dyn Fn(&str) + Send + Sync>>>,
    conns: AsyncMutex<HashMap<EndpointId, Connection>>,
}

struct SyncV2ProtocolHandler<F: Fs + Send + 'static, C: Clock + Send + 'static> {
    state: Arc<SyncV2State<F, C>>,
}

impl<F: Fs + Send + 'static, C: Clock + Send + 'static> Clone for SyncV2ProtocolHandler<F, C> {
    fn clone(&self) -> Self {
        Self {
            state: self.state.clone(),
        }
    }
}

impl<F: Fs + Send + 'static, C: Clock + Send + 'static> std::fmt::Debug
    for SyncV2ProtocolHandler<F, C>
{
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SyncV2ProtocolHandler").finish()
    }
}

impl<F: Fs + Send + 'static, C: Clock + Send + 'static> ProtocolHandler
    for SyncV2ProtocolHandler<F, C>
{
    async fn accept(&self, connection: Connection) -> Result<(), AcceptError> {
        let remote_id = connection.remote_id();
        {
            let mut map = self.state.conns.lock().await;
            map.insert(remote_id, connection.clone());
        }
        serve_connection_streams(self.state.clone(), connection).await;
        Ok(())
    }
}

fn notify_peer_activity<F: Fs + Send + 'static, C: Clock + Send + 'static>(
    state: &SyncV2State<F, C>,
    peer_id: &str,
) {
    if let Ok(guard) = state.on_peer_activity.lock() {
        if let Some(cb) = guard.as_ref() {
            cb(peer_id);
        }
    }
}

async fn serve_connection_streams<F: Fs + Send + 'static, C: Clock + Send + 'static>(
    state: Arc<SyncV2State<F, C>>,
    connection: Connection,
) {
    let remote_str = connection.remote_id().to_string();
    notify_peer_activity(&state, &remote_str);
    loop {
        let Ok((mut send, mut recv)) = connection.accept_bi().await else {
            break;
        };
        let state_c = state.clone();
        let conn_c = connection.clone();
        let peer_str = remote_str.clone();
        tokio::spawn(async move {
            let Ok(req_bytes) = recv.read_to_end(MAX_FRAME_BYTES).await else {
                return;
            };
            let Ok(msg) = serde_json::from_slice::<SyncMessage>(&req_bytes) else {
                return;
            };
            let replies = handle_inbound_message(&state_c, &conn_c, &peer_str, msg).await;
            if let Ok(resp_bytes) = serde_json::to_vec(&replies) {
                if send.write_all(&resp_bytes).await.is_ok() {
                    let _ = send.finish();
                }
            }
        });
    }
}

async fn rpc_send_message(
    conn: &Connection,
    msg: &SyncMessage,
) -> SyncResult<Vec<SyncMessage>> {
    let (mut send, mut recv) = conn
        .open_bi()
        .await
        .map_err(|e| SyncError::Io(format!("open_bi failed: {e}")))?;
    let bytes = serde_json::to_vec(msg)
        .map_err(|e| SyncError::Io(format!("serialize SyncMessage failed: {e}")))?;
    send.write_all(&bytes)
        .await
        .map_err(|e| SyncError::Io(format!("write_all failed: {e}")))?;
    send.finish()
        .map_err(|e| SyncError::Io(format!("stream finish failed: {e}")))?;
    let resp_bytes = recv
        .read_to_end(MAX_FRAME_BYTES)
        .await
        .map_err(|e| SyncError::Io(format!("read_to_end failed: {e}")))?;
    if resp_bytes.is_empty() {
        return Ok(Vec::new());
    }
    serde_json::from_slice::<Vec<SyncMessage>>(&resp_bytes)
        .map_err(|e| SyncError::Io(format!("decode SyncMessage replies failed: {e}")))
}

fn is_empty_db_payload(payload: &crate::proto::DbDeltaPayload) -> bool {
    match payload {
        crate::proto::DbDeltaPayload::Ops { ops_json } => ops_json.is_empty(),
        crate::proto::DbDeltaPayload::ChangedRows { rows_json, .. } => rows_json.is_empty(),
        crate::proto::DbDeltaPayload::Snapshot { snapshot_bytes, .. } => snapshot_bytes.is_empty(),
    }
}

fn refresh_rdb_entry_stat<F: Fs + Send + 'static, C: Clock + Send + 'static>(
    eng: &VaultEngine<F, C>,
    file_id: &str,
) -> Option<String> {
    let mut entry = eng.db.get_entry(file_id).ok().flatten()?;
    if !entry.deleted {
        if let (Ok(Some(st)), Ok(bytes)) = (eng.fs.stat(&entry.rel_path), eng.fs.read(&entry.rel_path)) {
            entry.hash = hex::encode(blake3::hash(&bytes).as_bytes());
            entry.size = st.size;
            entry.mtime_ns = st.mtime_ns;
            entry.inode = st.inode;
            crate::debug_log::log(
                "net",
                format!(
                    "refresh_rdb_entry_stat file_id={} rel={} hash={} sz={}",
                    file_id,
                    entry.rel_path,
                    &entry.hash[..entry.hash.len().min(10)],
                    entry.size,
                ),
            );
            let _ = eng.db.upsert_entry(&entry);
        }
    }
    Some(entry.rel_path)
}

fn lookup_local_blob<F: Fs + Send + 'static, C: Clock + Send + 'static>(
    state: &SyncV2State<F, C>,
    hash: &str,
    allowed_prefixes: &[String],
) -> Option<Vec<u8>> {
    let eng = state.engine.lock().ok()?;
    if let Ok(entries) = eng.db.list_entries() {
        for e in entries {
            if !e.deleted
                && e.hash == hash
                && crate::proto::is_path_in_scope(&e.rel_path, allowed_prefixes)
            {
                if let Ok(bytes) = eng.fs.read(&e.rel_path) {
                    if blake3::hash(&bytes).to_hex().as_str() == hash {
                        return Some(bytes);
                    }
                }
            }
        }
    }
    None
}

fn file_id_in_scope<F: Fs + Send + 'static, C: Clock + Send + 'static>(
    state: &SyncV2State<F, C>,
    file_id: &str,
    allowed_prefixes: &[String],
) -> bool {
    if allowed_prefixes.is_empty() {
        return true;
    }
    let Ok(eng) = state.engine.lock() else {
        return false;
    };
    let Ok(Some(entry)) = eng.db.get_entry(file_id) else {
        return false;
    };
    crate::proto::is_path_in_scope(&entry.rel_path, allowed_prefixes)
}

fn access_for_peer<F: Fs + Send + 'static, C: Clock + Send + 'static>(
    state: &SyncV2State<F, C>,
    peer_id: &str,
) -> PeerAccess {
    state
        .peer_access
        .lock()
        .ok()
        .and_then(|m| m.get(peer_id).cloned())
        .unwrap_or_else(|| {
            state
                .default_access
                .lock()
                .map(|g| g.clone())
                .unwrap_or_default()
        })
}

async fn prefetch_needed_blobs<F: Fs + Send + 'static, C: Clock + Send + 'static>(
    state: &SyncV2State<F, C>,
    conn: &Connection,
    msg: &SyncMessage,
) -> HashMap<String, Vec<u8>> {
    let mut fetched = HashMap::new();
    let SyncMessage::IndexDelta { entries, .. } = msg else {
        return fetched;
    };
    let mut needed: HashSet<String> = HashSet::new();
    for ann in entries {
        if ann.deleted || ann.hash.is_empty() {
            continue;
        }
        if ann.crdt_state.is_some() {
            continue;
        }
        if let Some(local_bytes) = lookup_local_blob(state, &ann.hash, &[]) {
            fetched.insert(ann.hash.clone(), local_bytes);
        } else {
            needed.insert(ann.hash.clone());
        }
    }
    for hash in needed {
        if let Ok(replies) = rpc_send_message(conn, &SyncMessage::BlobRequest { hash: hash.clone() }).await {
            for r in replies {
                if let SyncMessage::BlobResponse { hash: rh, bytes } = r {
                    if blake3::hash(&bytes).to_hex().as_str() == rh {
                        fetched.insert(rh, bytes);
                    }
                }
            }
        }
    }
    fetched
}

async fn handle_inbound_message<F: Fs + Send + 'static, C: Clock + Send + 'static>(
    state: &SyncV2State<F, C>,
    conn: &Connection,
    from_peer: &str,
    msg: SyncMessage,
) -> Vec<SyncMessage> {
    notify_peer_activity(state, from_peer);
    match msg {
        SyncMessage::BlobRequest { hash } => {
            let access = access_for_peer(state, from_peer);
            if let Some(bytes) = lookup_local_blob(state, &hash, &access.allowed_prefixes) {
                vec![SyncMessage::BlobResponse { hash, bytes }]
            } else {
                Vec::new()
            }
        }
        SyncMessage::DbFrontier {
            file_id,
            db_id: _,
            frontier,
        } => {
            let access = access_for_peer(state, from_peer);
            if !file_id_in_scope(state, &file_id, &access.allowed_prefixes) {
                return Vec::new();
            }
            crate::debug_log::log(
                "net",
                format!("inbound DbFrontier from={} file_id={} frontier={:?}", &from_peer[..from_peer.len().min(8)], file_id, frontier),
            );
            let Some(backend_arc) = state.db_backend.as_ref() else {
                return Vec::new();
            };
            let Ok(backend) = backend_arc.lock() else {
                return Vec::new();
            };
            let local_db_id = match backend.db_id(&file_id) {
                Ok(id) => id,
                Err(e) => {
                    crate::debug_log::log("net", format!("inbound DbFrontier db_id err file_id={file_id}: {e}"));
                    return Vec::new();
                }
            };
            let mut out = Vec::new();
            match backend.export_delta(&file_id, &frontier) {
                Ok(payload) => {
                    if !is_empty_db_payload(&payload) {
                        out.push(SyncMessage::DbDeltaResponse {
                            file_id: file_id.clone(),
                            db_id: local_db_id.clone(),
                            payload,
                        });
                    }
                }
                Err(e) => {
                    crate::debug_log::log("net", format!("inbound DbFrontier export_delta err file_id={file_id}: {e}"));
                }
            }
            if let Ok(local_frontier) = backend.frontier(&file_id) {
                out.push(SyncMessage::DbFrontier {
                    file_id,
                    db_id: local_db_id,
                    frontier: local_frontier,
                });
            }
            out
        }
        SyncMessage::DbDeltaResponse {
            file_id,
            db_id: _,
            payload,
        } => {
            let access = access_for_peer(state, from_peer);
            if access.role == PeerRole::ReadOnly
                || !file_id_in_scope(state, &file_id, &access.allowed_prefixes)
            {
                return Vec::new();
            }
            let Some(backend_arc) = state.db_backend.as_ref() else {
                return Vec::new();
            };
            let applied_res = {
                let Ok(mut backend) = backend_arc.lock() else {
                    return Vec::new();
                };
                let applied = match backend.apply_delta(&file_id, &payload) {
                    Ok(n) => n,
                    Err(e) => {
                        crate::debug_log::log("net", format!("inbound DbDeltaResponse apply_delta err file_id={file_id}: {e}"));
                        return Vec::new();
                    }
                };
                crate::debug_log::log(
                    "net",
                    format!("inbound DbDeltaResponse from={} file_id={} applied={}", &from_peer[..from_peer.len().min(8)], file_id, applied),
                );
                match (backend.db_id(&file_id), backend.frontier(&file_id)) {
                    (Ok(id), Ok(f)) => Some((id, f, applied)),
                    _ => None,
                }
            };
            if let Some((local_db_id, f, applied)) = applied_res {
                if applied > 0 {
                    let rel_path_opt = if let Ok(eng) = state.engine.lock() {
                        let _ = eng.db.upsert_db_sync_state(&DbSyncRecord {
                            file_id: file_id.clone(),
                            db_id: local_db_id,
                            last_frontier_json: serde_json::to_string(&f)
                                .unwrap_or_else(|_| "{}".to_string()),
                        });
                        refresh_rdb_entry_stat(&eng, &file_id)
                    } else {
                        None
                    };
                    if let Ok(guard) = state.on_db_applied.lock() {
                        if let Some(cb) = guard.as_ref() {
                            cb(rel_path_opt.as_deref().unwrap_or(&file_id));
                        }
                    }
                }
            }
            Vec::new()
        }
        other => {
            let applied_paths: Vec<String> = match &other {
                SyncMessage::IndexDelta { entries, .. } => entries
                    .iter()
                    .map(|e| e.rel_path.clone())
                    .filter(|p| !p.is_empty())
                    .collect(),
                _ => Vec::new(),
            };
            if !applied_paths.is_empty() {
                crate::debug_log::log(
                    "net",
                    format!("inbound IndexDelta from={} paths={:?}", &from_peer[..from_peer.len().min(8)], applied_paths),
                );
            }
            let fetched = prefetch_needed_blobs(state, conn, &other).await;
            let access = access_for_peer(state, from_peer);
            let replies = {
                let Ok(mut eng) = state.engine.lock() else {
                    return Vec::new();
                };
                eng.handle_sync_message(
                    from_peer,
                    access.role,
                    &access.allowed_prefixes,
                    other,
                    |h| fetched.get(h).cloned(),
                )
                .unwrap_or_default()
            };
            if !applied_paths.is_empty() {
                if let Ok(guard) = state.on_files_applied.lock() {
                    if let Some(cb) = guard.as_ref() {
                        cb(applied_paths);
                    }
                }
            }
            replies
        }
    }
}

/// Opaque cloneable handle to an [`IrohSyncNode`]'s internal state for multi-vault routing.
pub struct SyncV2NodeHandle<F: Fs + Send + 'static, C: Clock + Send + 'static>(
    Arc<SyncV2State<F, C>>,
);

impl<F: Fs + Send + 'static, C: Clock + Send + 'static> Clone for SyncV2NodeHandle<F, C> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

/// Route an incoming `riddlenote/sync/2` QUIC connection to the owning vault by inspecting the
/// `share_id` in the first `SyncMessage::Handshake` frame, replying to that stream, and then
/// handing all subsequent streams on the connection to the matched vault's node.
pub async fn route_incoming_connection<F, C, R, Fut>(
    connection: Connection,
    resolve: R,
) where
    F: Fs + Send + 'static,
    C: Clock + Send + 'static,
    R: FnOnce(Option<String>) -> Fut,
    Fut: std::future::Future<Output = Option<SyncV2NodeHandle<F, C>>>,
{
    let remote_id = connection.remote_id();
    let remote_str = remote_id.to_string();
    let Ok((mut send, mut recv)) = connection.accept_bi().await else {
        return;
    };
    let Ok(req_bytes) = recv.read_to_end(MAX_FRAME_BYTES).await else {
        return;
    };
    let Ok(msg) = serde_json::from_slice::<SyncMessage>(&req_bytes) else {
        return;
    };
    let share_id = match &msg {
        SyncMessage::Handshake { share_id, .. } => Some(share_id.clone()),
        _ => None,
    };
    let Some(handle) = resolve(share_id).await else {
        return;
    };
    {
        let mut map = handle.0.conns.lock().await;
        map.insert(remote_id, connection.clone());
    }
    let replies = handle_inbound_message(&handle.0, &connection, &remote_str, msg).await;
    if let Ok(resp_bytes) = serde_json::to_vec(&replies) {
        if send.write_all(&resp_bytes).await.is_ok() {
            let _ = send.finish();
        }
    }
    serve_connection_streams(handle.0, connection).await;
}

/// Live `iroh` QUIC node serving `riddlenote/sync/2` for a single `VaultEngine`.
pub struct IrohSyncNode<F: Fs + Send + 'static, C: Clock + Send + 'static> {
    endpoint: Endpoint,
    _router: Option<Router>,
    state: Arc<SyncV2State<F, C>>,
}

impl<F: Fs + Send + 'static, C: Clock + Send + 'static> IrohSyncNode<F, C> {
    pub async fn bind(
        secret_key: SecretKey,
        engine: Arc<Mutex<VaultEngine<F, C>>>,
        db_backend: Option<Arc<Mutex<dyn DbSyncBackend>>>,
        default_access: PeerAccess,
    ) -> SyncResult<Self> {
        let endpoint = Endpoint::builder(iroh::endpoint::presets::N0)
            .secret_key(secret_key)
            .bind()
            .await
            .map_err(|e| SyncError::Io(format!("failed to bind iroh endpoint: {e}")))?;

        let state = Arc::new(SyncV2State {
            engine,
            db_backend,
            peer_access: Mutex::new(HashMap::new()),
            default_access: Mutex::new(default_access),
            on_db_applied: Mutex::new(None),
            on_files_applied: Mutex::new(None),
            on_peer_activity: Mutex::new(None),
            conns: AsyncMutex::new(HashMap::new()),
        });

        let handler = SyncV2ProtocolHandler {
            state: state.clone(),
        };
        let router = Router::builder(endpoint.clone())
            .accept(SYNC_V2_ALPN, handler)
            .spawn();

        Ok(Self {
            endpoint,
            _router: Some(router),
            state,
        })
    }

    /// Attach `riddlenote/sync/2` onto an existing shared `iroh::Endpoint` (e.g. `CollabEngine`'s
    /// `iroh_secret.key` endpoint) without spawning a duplicate endpoint or router.
    /// Register `accept_connection_fn()` on the shared router for `SYNC_V2_ALPN`.
    pub fn attach_to_endpoint(
        endpoint: Endpoint,
        engine: Arc<Mutex<VaultEngine<F, C>>>,
        db_backend: Option<Arc<Mutex<dyn DbSyncBackend>>>,
        default_access: PeerAccess,
    ) -> Self {
        let state = Arc::new(SyncV2State {
            engine,
            db_backend,
            peer_access: Mutex::new(HashMap::new()),
            default_access: Mutex::new(default_access),
            on_db_applied: Mutex::new(None),
            on_files_applied: Mutex::new(None),
            on_peer_activity: Mutex::new(None),
            conns: AsyncMutex::new(HashMap::new()),
        });
        Self {
            endpoint,
            _router: None,
            state,
        }
    }

    /// Returns an opaque handle suitable for multi-vault connection routing via
    /// [`route_incoming_connection`].
    pub fn node_handle(&self) -> SyncV2NodeHandle<F, C> {
        SyncV2NodeHandle(self.state.clone())
    }

    /// Returns a handler callback suitable for mounting `SYNC_V2_ALPN` on a shared `iroh::protocol::Router`.
    pub fn accept_connection_fn(&self) -> SyncV2AcceptFn {
        let state = self.state.clone();
        Arc::new(move |connection: Connection| {
            let st = state.clone();
            Box::pin(async move {
                let remote_id = connection.remote_id();
                {
                    let mut map = st.conns.lock().await;
                    map.insert(remote_id, connection.clone());
                }
                serve_connection_streams(st, connection).await;
            })
        })
    }

    pub fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }

    pub fn node_id(&self) -> EndpointId {
        self.endpoint.id()
    }

    pub fn node_id_string(&self) -> String {
        self.endpoint.id().to_string()
    }

    pub fn set_peer_access(&self, peer_id: &str, access: PeerAccess) {
        if let Ok(mut map) = self.state.peer_access.lock() {
            map.insert(peer_id.to_string(), access);
        }
    }

    pub fn replace_peer_access_map(
        &self,
        next: HashMap<String, PeerAccess>,
        default_access: PeerAccess,
    ) {
        if let Ok(mut map) = self.state.peer_access.lock() {
            *map = next;
        }
        if let Ok(mut def) = self.state.default_access.lock() {
            *def = default_access;
        }
    }

    pub fn set_on_db_applied(&self, cb: Arc<dyn Fn(&str) + Send + Sync>) {
        if let Ok(mut guard) = self.state.on_db_applied.lock() {
            *guard = Some(cb);
        }
    }

    pub fn set_on_files_applied(&self, cb: Arc<dyn Fn(Vec<String>) + Send + Sync>) {
        if let Ok(mut guard) = self.state.on_files_applied.lock() {
            *guard = Some(cb);
        }
    }

    pub fn set_on_peer_activity(&self, cb: Arc<dyn Fn(&str) + Send + Sync>) {
        if let Ok(mut guard) = self.state.on_peer_activity.lock() {
            *guard = Some(cb);
        }
    }

    /// Returns true if this node should initiate the outbound QUIC connection to `remote_id`
    /// under the deterministic single-connection tie-breaker.
    pub fn should_dial(&self, remote_id: EndpointId) -> bool {
        should_initiate_connection(&self.node_id_string(), &remote_id.to_string())
    }

    async fn get_or_connect(&self, addr: EndpointAddr) -> SyncResult<Connection> {
        let peer_id = addr.id;
        {
            let guard = self.state.conns.lock().await;
            if let Some(existing) = guard.get(&peer_id) {
                if existing.close_reason().is_none() {
                    return Ok(existing.clone());
                }
            }
        }
        let conn = tokio::time::timeout(
            CONNECT_TIMEOUT,
            self.endpoint.connect(addr, SYNC_V2_ALPN),
        )
        .await
        .map_err(|_| SyncError::Io("peer QUIC connect timed out".to_string()))?
        .map_err(|e| SyncError::Io(format!("peer QUIC connect failed: {e}")))?;

        self.state.conns.lock().await.insert(peer_id, conn.clone());
        let state_bg = self.state.clone();
        let conn_bg = conn.clone();
        tokio::spawn(async move {
            serve_connection_streams(state_bg, conn_bg).await;
        });
        Ok(conn)
    }

    /// Run a full bidirectional `riddlenote/sync/2` sync round with `peer_addr`:
    /// 1. Rescan local disk if needed.
    /// 2. Send `Handshake`, process peer's `IndexDelta` (prefetching missing blobs), send `IndexAck`.
    /// 3. Send our `IndexDelta` and process peer's `IndexAck`.
    /// 4. Exchange `.rdb` `DbFrontier` / `DbDeltaResponse` for all live `SqliteDb` entries if a
    ///    `DbSyncBackend` is attached.
    pub async fn sync_with_peer(
        &self,
        peer_addr: EndpointAddr,
        share_id: &str,
    ) -> SyncResult<SyncRoundStats> {
        let peer_str = peer_addr.id.to_string();
        crate::debug_log::log(
            "net",
            format!("sync_with_peer start peer={} share={}", &peer_str[..peer_str.len().min(8)], share_id),
        );
        let conn = self.get_or_connect(peer_addr).await?;
        let mut stats = SyncRoundStats {
            peer_id: peer_str.clone(),
            ..Default::default()
        };

        // 1. Handshake
        let handshake = {
            let eng = self
                .state
                .engine
                .lock()
                .map_err(|_| SyncError::Lock("engine mutex poisoned".to_string()))?;
            eng.build_handshake(share_id, &peer_str)?
        };
        stats.sent_messages += 1;
        let hs_replies = rpc_send_message(&conn, &handshake).await?;
        stats.received_messages += hs_replies.len();

        // Process any IndexDelta returned by the peer in response to Handshake.
        let mut followups = Vec::new();
        let mut received_paths: Vec<String> = Vec::new();
        for reply in hs_replies {
            if let SyncMessage::IndexDelta { ref entries, .. } = reply {
                for e in entries {
                    if !e.rel_path.is_empty() {
                        received_paths.push(e.rel_path.clone());
                    }
                }
            }
            let fetched = prefetch_needed_blobs(&self.state, &conn, &reply).await;
            stats.fetched_blobs += fetched.len();
            let access = access_for_peer(&self.state, &peer_str);
            let next = {
                let mut eng = self
                    .state
                    .engine
                    .lock()
                    .map_err(|_| SyncError::Lock("engine mutex poisoned".to_string()))?;
                eng.handle_sync_message(
                    &peer_str,
                    access.role,
                    &access.allowed_prefixes,
                    reply,
                    |h| fetched.get(h).cloned(),
                )?
            };
            followups.extend(next);
        }
        if !received_paths.is_empty() {
            if let Ok(guard) = self.state.on_files_applied.lock() {
                if let Some(cb) = guard.as_ref() {
                    cb(received_paths);
                }
            }
        }

        // Send IndexAck / follow-ups back to peer.
        for msg in followups {
            stats.sent_messages += 1;
            let _ = rpc_send_message(&conn, &msg).await?;
        }

        // 2. Push our IndexDelta to peer (filtered by peer's allowed_prefixes scope).
        let peer_access = access_for_peer(&self.state, &peer_str);
        let our_delta = {
            let eng = self
                .state
                .engine
                .lock()
                .map_err(|_| SyncError::Lock("engine mutex poisoned".to_string()))?;
            eng.build_index_delta_scoped(&peer_str, &peer_access.allowed_prefixes)?
        };
        if let SyncMessage::IndexDelta { ref entries, .. } = our_delta {
            if !entries.is_empty() {
                let paths: Vec<&str> = entries.iter().map(|e| e.rel_path.as_str()).collect();
                crate::debug_log::log(
                    "net",
                    format!("outbound IndexDelta peer={} paths={:?}", &peer_str[..peer_str.len().min(8)], paths),
                );
                stats.sent_messages += 1;
                let acks = rpc_send_message(&conn, &our_delta).await?;
                stats.received_messages += acks.len();
                let access = access_for_peer(&self.state, &peer_str);
                let mut eng = self
                    .state
                    .engine
                    .lock()
                    .map_err(|_| SyncError::Lock("engine mutex poisoned".to_string()))?;
                for ack in acks {
                    let _ = eng.handle_sync_message(
                        &peer_str,
                        access.role,
                        &access.allowed_prefixes,
                        ack,
                        |_| None,
                    )?;
                }
            }
        }

        // 3. Exchange `.rdb` frontiers/deltas directly over QUIC if a DbSyncBackend is attached.
        if let Some(backend_arc) = self.state.db_backend.as_ref() {
            let rdb_entries: Vec<String> = {
                let eng = self
                    .state
                    .engine
                    .lock()
                    .map_err(|_| SyncError::Lock("engine mutex poisoned".to_string()))?;
                eng.db
                    .list_entries()?
                    .into_iter()
                    .filter(|e| {
                        !e.deleted
                            && e.kind == FileKind::Database
                            && crate::proto::is_path_in_scope(&e.rel_path, &peer_access.allowed_prefixes)
                    })
                    .map(|e| e.file_id)
                    .collect()
            };
            for file_id in rdb_entries {
                let frontier_msg = {
                    let backend = backend_arc
                        .lock()
                        .map_err(|_| SyncError::Lock("db backend poisoned".to_string()))?;
                    match (backend.db_id(&file_id), backend.frontier(&file_id)) {
                        (Ok(db_id), Ok(frontier)) => Some(SyncMessage::DbFrontier {
                            file_id: file_id.clone(),
                            db_id,
                            frontier,
                        }),
                        _ => None,
                    }
                };
                if let Some(msg) = frontier_msg {
                    stats.sent_messages += 1;
                    let replies = rpc_send_message(&conn, &msg).await?;
                    stats.received_messages += replies.len();
                    for r in replies {
                        match r {
                            SyncMessage::DbDeltaResponse {
                                file_id: rfid,
                                payload,
                                ..
                            } => {
                                let applied = {
                                    let mut backend = backend_arc.lock().map_err(|_| {
                                        SyncError::Lock("db backend poisoned".to_string())
                                    })?;
                                    backend.apply_delta(&rfid, &payload)?
                                };
                                stats.db_ops_applied += applied;
                                if applied > 0 {
                                    crate::debug_log::log(
                                        "net",
                                        format!("outbound pulled DbDeltaResponse peer={} file_id={} applied={}", &peer_str[..peer_str.len().min(8)], rfid, applied),
                                    );
                                    let rel = self
                                        .state
                                        .engine
                                        .lock()
                                        .ok()
                                        .and_then(|eng| refresh_rdb_entry_stat(&eng, &rfid));
                                    if let Ok(guard) = self.state.on_db_applied.lock() {
                                        if let Some(cb) = guard.as_ref() {
                                            cb(rel.as_deref().unwrap_or(&rfid));
                                        }
                                    }
                                }
                            }
                            SyncMessage::DbFrontier {
                                file_id: rfid,
                                frontier: peer_frontier,
                                ..
                            } => {
                                let push_msg = {
                                    let backend = backend_arc.lock().map_err(|_| {
                                        SyncError::Lock("db backend poisoned".to_string())
                                    })?;
                                    match (backend.db_id(&rfid), backend.export_delta(&rfid, &peer_frontier)) {
                                        (Ok(local_db_id), Ok(payload)) if !is_empty_db_payload(&payload) => {
                                            Some(SyncMessage::DbDeltaResponse {
                                                file_id: rfid.clone(),
                                                db_id: local_db_id,
                                                payload,
                                            })
                                        }
                                        _ => None,
                                    }
                                };
                                if let Some(push) = push_msg {
                                    crate::debug_log::log(
                                        "net",
                                        format!("outbound pushing DbDeltaResponse peer={} file_id={}", &peer_str[..peer_str.len().min(8)], rfid),
                                    );
                                    stats.sent_messages += 1;
                                    let _ = rpc_send_message(&conn, &push).await?;
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
        }

        notify_peer_activity(&self.state, &peer_str);
        crate::debug_log::log(
            "net",
            format!(
                "sync_with_peer done peer={} sent={} recv={} blobs={} db_ops={}",
                &peer_str[..peer_str.len().min(8)],
                stats.sent_messages,
                stats.received_messages,
                stats.fetched_blobs,
                stats.db_ops_applied,
            ),
        );
        Ok(stats)
    }

    pub async fn shutdown(self) {
        if let Some(router) = self._router {
            let _ = router.shutdown().await;
        }
    }
}

/// Exponential backoff helper for background peer reconnect loops (1s -> 2s -> ... -> 30s).
pub fn reconnect_backoff(attempt: u32) -> Duration {
    let secs = 1u64.checked_shl(attempt.min(5)).unwrap_or(30).min(30);
    Duration::from_secs(secs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::IndexDb;
    use crate::traits::{RealClock, RealFs};

    #[tokio::test]
    async fn two_iroh_nodes_sync_files_and_crdt_over_quic_v2() {
        let tmp = tempfile::tempdir().unwrap();
        let dir_a = tmp.path().join("a");
        let dir_b = tmp.path().join("b");
        let vault_a = dir_a.join("vault");
        let vault_b = dir_b.join("vault");
        fs::create_dir_all(vault_a.join(".riddlenote")).unwrap();
        fs::create_dir_all(vault_b.join(".riddlenote")).unwrap();
        fs::write(vault_a.join(".riddlenote/vault.id"), b"v-quic-test").unwrap();
        fs::write(vault_b.join(".riddlenote/vault.id"), b"v-quic-test").unwrap();

        fs::create_dir_all(vault_a.join("notes")).unwrap();
        fs::write(vault_a.join("notes/alpha.md"), b"line 1\nfrom A\n").unwrap();
        fs::create_dir_all(vault_a.join("assets")).unwrap();
        fs::write(vault_a.join("assets/pic.bin"), b"\x89PNG\r\n\x1a\nPAYLOAD_A").unwrap();

        let key_a = load_or_create_sync_secret_key(&dir_a, "sync_v2.key").unwrap();
        let key_b = load_or_create_sync_secret_key(&dir_b, "sync_v2.key").unwrap();

        let db_a = IndexDb::open(&dir_a.join("index.db")).unwrap();
        db_a.init_meta(&key_a.public().to_string(), false).unwrap();
        let mut eng_a = VaultEngine::new(RealFs::new(vault_a.clone()), RealClock, db_a);
        eng_a.startup().unwrap();
        let shared_a = Arc::new(Mutex::new(eng_a));

        let db_b = IndexDb::open(&dir_b.join("index.db")).unwrap();
        db_b.init_meta(&key_b.public().to_string(), false).unwrap();
        let mut eng_b = VaultEngine::new(RealFs::new(vault_b.clone()), RealClock, db_b);
        eng_b.startup().unwrap();
        let shared_b = Arc::new(Mutex::new(eng_b));

        let node_a = IrohSyncNode::bind(key_a, shared_a.clone(), None, PeerAccess::default())
            .await
            .expect("bind node A");
        let node_b = IrohSyncNode::bind(key_b, shared_b.clone(), None, PeerAccess::default())
            .await
            .expect("bind node B");

        // Sync A -> B over real QUIC `riddlenote/sync/2`.
        let addr_b = node_b.endpoint().addr();
        let stats = node_a
            .sync_with_peer(addr_b.clone(), "share-quic-1")
            .await
            .expect("sync A->B");
        assert!(stats.sent_messages >= 2);

        // Verify both CRDT markdown and binary blob arrived on B.
        assert_eq!(
            fs::read(vault_b.join("notes/alpha.md")).unwrap(),
            b"line 1\nfrom A\n"
        );
        assert_eq!(
            fs::read(vault_b.join("assets/pic.bin")).unwrap(),
            b"\x89PNG\r\n\x1a\nPAYLOAD_A"
        );

        // Now edit on B and sync back to A.
        fs::write(vault_b.join("notes/alpha.md"), b"line 1\nfrom A\nfrom B\n").unwrap();
        shared_b.lock().unwrap().rescan().unwrap();

        node_a
            .sync_with_peer(addr_b, "share-quic-1")
            .await
            .expect("sync B->A");

        assert_eq!(
            fs::read(vault_a.join("notes/alpha.md")).unwrap(),
            b"line 1\nfrom A\nfrom B\n"
        );

        // Verify zero WAL/SHM sidecar files exist next to index.db on either peer.
        assert!(!dir_a.join("index.db-wal").exists());
        assert!(!dir_a.join("index.db-shm").exists());
        assert!(!dir_b.join("index.db-wal").exists());
        assert!(!dir_b.join("index.db-shm").exists());

        node_a.shutdown().await;
        node_b.shutdown().await;
    }
}
