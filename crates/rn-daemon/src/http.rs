//! REST API mirroring the Tauri command surface over `rn-core`, plus
//! bearer-token auth, per-IP rate limiting, and a WebSocket event stream
//! (the daemon equivalent of Tauri `emit`).

use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, Extension, Path, Query, Request, State};
use axum::http::{header, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use futures_lite::StreamExt;
use serde::Deserialize;
use serde_json::{json, Map, Value as JsonValue};

use rn_core::collab::ShareEntry;
use rn_core::database::TempTableInput;
use rn_core::vault::config::VaultSettings;

use crate::auth::{AuthUser, parse_scopes};
use crate::state::DaemonState;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug)]
pub struct ApiError {
    status: StatusCode,
    message: String,
}

impl ApiError {
    fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self { status, message: message.into() }
    }
    fn bad(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, message)
    }
    fn unauthorized(message: impl Into<String>) -> Self {
        Self::new(StatusCode::UNAUTHORIZED, message)
    }
    fn forbidden(message: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, message)
    }
    fn too_many(message: impl Into<String>) -> Self {
        Self::new(StatusCode::TOO_MANY_REQUESTS, message)
    }
}

impl From<String> for ApiError {
    fn from(e: String) -> Self {
        Self::bad(e)
    }
}

type ApiResult<T> = Result<T, ApiError>;

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, Json(json!({ "error": self.message }))).into_response()
    }
}

fn client_ip(connect: &ConnectInfo<SocketAddr>) -> IpAddr {
    connect.0.ip()
}

fn client_ip_of(req: &Request) -> IpAddr {
    req.extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|c| c.0.ip())
        .unwrap_or_else(|| IpAddr::from([127, 0, 0, 1]))
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn need(user: &AuthUser, scope: &str) -> ApiResult<()> {
    if user.allows(scope) {
        Ok(())
    } else {
        Err(ApiError::forbidden(format!("scope '{scope}' required")))
    }
}

// ---- middleware ----

fn is_public(path: &str) -> bool {
    // /dashboard is a public shell page; its data APIs require auth.
    matches!(path, "/health" | "/v1/health" | "/v1/auth/login" | "/dashboard")
}

/// Records request metrics and logs failures (4xx/5xx). Login attempts
/// are logged explicitly by the login handler (source=auth), so this
/// middleware skips that path to avoid duplicates. Successful requests
/// are counted but not logged (the ring buffer is for issues, not noise).
pub async fn log_middleware(
    State(state): State<DaemonState>,
    req: Request,
    next: Next,
) -> Response {
    let method = req.method().to_string();
    let path = req.uri().path().to_string();
    let ip = client_ip_of(&req);
    let is_login = path == "/v1/auth/login";
    let resp = next.run(req).await;
    let status = resp.status().as_u16();
    state.metrics.record_status(status);
    if !is_login && status >= 400 {
        let source = if status == 401 || path.starts_with("/v1/auth") { "auth" } else { "http" };
        let message = format!("{method} {path} -> {status} from {ip}");
        if status >= 500 {
            state.logs.error(source, message);
        } else {
            state.logs.warn(source, message);
        }
    }
    resp
}

pub async fn rate_limit_middleware(
    State(state): State<DaemonState>,
    req: Request,
    next: Next,
) -> Response {
    if !is_public(req.uri().path()) {
        let ip = client_ip_of(&req);
        // 600 burst, sustained 10/s per IP.
        if !state.limiter.check(ip, "global", 600.0, 10.0) {
            return ApiError::too_many("rate limit exceeded").into_response();
        }
    }
    next.run(req).await
}

pub async fn auth_middleware(
    State(state): State<DaemonState>,
    mut req: Request,
    next: Next,
) -> Response {
    let path = req.uri().path().to_string();
    if is_public(&path) {
        return next.run(req).await;
    }
    let token = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(|s| s.trim().to_string())
        .or_else(|| {
            // WebSocket clients cannot set headers; allow ?token= for /v1/events.
            if path == "/v1/events" {
                req.uri().query().and_then(|q| {
                    q.split('&')
                        .find_map(|kv| kv.strip_prefix("token="))
                        .map(|v| v.to_string())
                })
            } else {
                None
            }
        });
    let Some(token) = token else {
        return ApiError::unauthorized("missing bearer token").into_response();
    };
    match state.auth.authenticate(&token) {
        Some(user) => {
            req.extensions_mut().insert(user);
            next.run(req).await
        }
        None => ApiError::unauthorized("invalid or expired token").into_response(),
    }
}

// ---- public handlers ----

async fn health() -> Json<JsonValue> {
    Json(json!({ "status": "ok", "version": VERSION, "service": "riddlenote-daemon" }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LoginRequest {
    password: String,
}

async fn login(
    State(state): State<DaemonState>,
    connect: ConnectInfo<SocketAddr>,
    Json(body): Json<LoginRequest>,
) -> ApiResult<Json<JsonValue>> {
    let ip = client_ip(&connect);
    if state.limiter.login_locked(ip) {
        state.logs.error("auth", format!("login attempt from {ip} while locked out"));
        return Err(ApiError::too_many("too many failed attempts; login locked for 15 minutes"));
    }
    // 5 attempts per minute per IP.
    if !state.limiter.check(ip, "login", 5.0, 5.0 / 60.0) {
        return Err(ApiError::too_many("login rate limit exceeded"));
    }
    let auth = state.auth.clone();
    let password = body.password.clone();
    let ok = tokio::task::spawn_blocking(move || auth.verify_password(&password))
        .await
        .unwrap_or(false);
    if !ok {
        state.limiter.login_failed(ip);
        state.logs.warn("auth", format!("failed login from {ip}"));
        return Err(ApiError::unauthorized("invalid password"));
    }
    state.limiter.login_succeeded(ip);
    state.logs.info("auth", format!("successful login from {ip}"));
    let (record, token) = state
        .auth
        .create_token(&format!("login-{ip}"), vec!["admin".to_string()], None)
        .map_err(ApiError::bad)?;
    Ok(Json(json!({
        "token": token,
        "tokenId": record.id,
        "scopes": record.scopes,
    })))
}

// ---- auth user handlers ----

async fn me(Extension(user): Extension<AuthUser>) -> Json<JsonValue> {
    Json(json!({ "id": user.id, "name": user.name, "scopes": user.scopes }))
}

async fn list_tokens(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "admin")?;
    let tokens: Vec<JsonValue> = state
        .auth
        .list_tokens()
        .iter()
        .map(|t| {
            json!({
                "id": t.id, "name": t.name, "scopes": t.scopes,
                "createdAt": t.created_at, "expiresAt": t.expires_at,
                "lastUsedAt": t.last_used_at,
            })
        })
        .collect();
    Ok(Json(json!({ "tokens": tokens })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateTokenRequest {
    name: Option<String>,
    #[serde(default)]
    scopes: Vec<String>,
    // Accept a comma-separated string too by flattening in handler fallback.
    scope: Option<String>,
    expires_in_secs: Option<u64>,
}

async fn create_token(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<CreateTokenRequest>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "admin")?;
    let scopes = if !body.scopes.is_empty() {
        body.scopes.clone()
    } else if let Some(s) = &body.scope {
        parse_scopes(s)
    } else {
        vec!["read".to_string()]
    };
    let expires_at = body.expires_in_secs.map(|s| now_secs() + s);
    let (record, token) = state
        .auth
        .create_token(body.name.as_deref().unwrap_or("unnamed"), scopes, expires_at)
        .map_err(ApiError::bad)?;
    Ok(Json(json!({ "id": record.id, "token": token, "scopes": record.scopes })))
}

async fn revoke_token(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Path(id): Path<String>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "admin")?;
    let removed = state.auth.revoke_token(&id).map_err(ApiError::bad)?;
    Ok(Json(json!({ "revoked": removed })))
}

// ---- generic request bodies ----

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VaultQuery {
    vault_path: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FileQuery {
    vault_path: String,
    rel_path: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FileWrite {
    vault_path: String,
    rel_path: String,
    content: Option<String>,
    data: Option<Vec<u8>>,
    data_base64: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateEntry {
    vault_path: String,
    rel_path: String,
    is_dir: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeleteEntry {
    vault_path: String,
    rel_path: Option<String>,
    rel_paths: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RenameEntry {
    vault_path: String,
    old_rel: String,
    new_rel: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MoveEntries {
    vault_path: String,
    sources: Vec<String>,
    dest_dir: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OpenVault {
    path: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateVault {
    name: String,
    parent_dir: Option<String>,
    seed_defaults: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ForgetVault {
    path: String,
    delete_files: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SettingsBody {
    vault_path: String,
    settings: VaultSettings,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ImportBytes {
    vault_path: String,
    dest_dir: String,
    name: String,
    bytes: Vec<u8>,
}

fn notify_fs(state: &DaemonState, vault_path: &str) {
    state
        .sync_v2
        .notify_fs_change(std::path::Path::new(vault_path));
    rn_core::collab::notify_fs_change(&state.hooks.engine, &state.hooks.host, vault_path);
}

// ---- config / vault handlers ----

async fn get_config(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "read")?;
    let cfg = rn_core::vault::load_config(&state.paths)?;
    Ok(Json(serde_json::to_value(cfg).unwrap_or(JsonValue::Null)))
}

async fn open_vault(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<OpenVault>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "write")?;
    let vp = body.path.clone();
    let cfg = rn_core::vault::open_vault(&state.paths, &state.watcher, &state.sink, body.path)?;
    let _ = state.open_vault_v2(&vp).await;
    Ok(Json(serde_json::to_value(cfg).unwrap_or(JsonValue::Null)))
}

async fn create_vault(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<CreateVault>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "write")?;
    let cfg = rn_core::vault::create_vault(
        &state.paths,
        &state.watcher,
        &state.sink,
        body.name,
        body.parent_dir,
        body.seed_defaults,
    )?;
    Ok(Json(serde_json::to_value(cfg).unwrap_or(JsonValue::Null)))
}

async fn close_vault(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "write")?;
    let prev = rn_core::vault::load_config(&state.paths)
        .ok()
        .and_then(|c| c.active_vault_path);
    let cfg = rn_core::vault::close_vault(&state.paths, &state.watcher)?;
    if let Some(vp) = prev {
        state.sync_v2.close(std::path::Path::new(&vp)).await;
    }
    Ok(Json(serde_json::to_value(cfg).unwrap_or(JsonValue::Null)))
}

async fn forget_vault(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<ForgetVault>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "admin")?;
    let cfg = rn_core::vault::forget_vault(&state.paths, &state.watcher, body.path, body.delete_files)?;
    Ok(Json(serde_json::to_value(cfg).unwrap_or(JsonValue::Null)))
}

// ---- file handlers ----

async fn list_tree(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Query(q): Query<VaultQuery>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "read")?;
    let _ = &state;
    Ok(Json(serde_json::to_value(rn_core::vault::list_vault_tree(q.vault_path)?).unwrap_or(JsonValue::Null)))
}

async fn read_file(
    Extension(user): Extension<AuthUser>,
    Query(q): Query<FileQuery>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "read")?;
    let content = rn_core::vault::read_vault_file(q.vault_path, q.rel_path)?;
    Ok(Json(json!({ "content": content })))
}

async fn read_binary(
    Extension(user): Extension<AuthUser>,
    Query(q): Query<FileQuery>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "read")?;
    let data_url = rn_core::vault::read_vault_binary_data_url(q.vault_path, q.rel_path)?;
    Ok(Json(json!({ "dataUrl": data_url })))
}

async fn write_file(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<FileWrite>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "write")?;
    use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
    let bytes = if let Some(content) = body.content {
        content.into_bytes()
    } else if let Some(data) = body.data {
        data
    } else if let Some(encoded) = body.data_base64 {
        B64.decode(encoded.trim()).map_err(|e| ApiError::bad(format!("invalid base64: {e}")))?
    } else {
        return Err(ApiError::bad("content, data, or dataBase64 required"));
    };
    match state
        .sync_v2
        .try_client_write(std::path::Path::new(&body.vault_path), &body.rel_path, bytes.clone())
    {
        Some(res) => {
            let _ = res?;
        }
        None => {
            rn_core::vault::write_vault_binary_file(
                body.vault_path.clone(),
                body.rel_path.clone(),
                bytes,
            )?;
        }
    }
    notify_fs(&state, &body.vault_path);
    Ok(Json(json!({ "ok": true })))
}

async fn create_entry(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<CreateEntry>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "write")?;
    rn_core::vault::create_vault_entry(Some(&state.hooks), body.vault_path, body.rel_path, body.is_dir)?;
    Ok(Json(json!({ "ok": true })))
}

async fn delete_entry(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<DeleteEntry>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "write")?;
    if let Some(paths) = body.rel_paths {
        rn_core::vault::delete_vault_entries(Some(&state.hooks), body.vault_path, paths).await?;
    } else if let Some(rel) = body.rel_path {
        rn_core::vault::delete_vault_entry(Some(&state.hooks), body.vault_path, rel).await?;
    } else {
        return Err(ApiError::bad("relPath or relPaths required"));
    }
    Ok(Json(json!({ "ok": true })))
}

async fn rename_entry(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<RenameEntry>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "write")?;
    rn_core::vault::rename_vault_entry(Some(&state.hooks), body.vault_path, body.old_rel, body.new_rel)?;
    Ok(Json(json!({ "ok": true })))
}

async fn move_entries(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<MoveEntries>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "write")?;
    let moved = rn_core::vault::move_vault_entries(Some(&state.hooks), body.vault_path.clone(), body.sources, body.dest_dir)?;
    notify_fs(&state, &body.vault_path);
    Ok(Json(serde_json::to_value(moved).unwrap_or(JsonValue::Null)))
}

async fn copy_external(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<MoveEntries>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "write")?;
    let copied = rn_core::vault::copy_external_files(body.vault_path.clone(), body.sources, body.dest_dir)?;
    notify_fs(&state, &body.vault_path);
    Ok(Json(json!({ "copied": copied })))
}

async fn import_bytes(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<ImportBytes>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "write")?;
    let rel = rn_core::vault::import_file_bytes(body.vault_path.clone(), body.dest_dir, body.name, body.bytes)?;
    notify_fs(&state, &body.vault_path);
    Ok(Json(json!({ "relPath": rel })))
}

async fn get_settings(
    Extension(user): Extension<AuthUser>,
    Query(q): Query<VaultQuery>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "read")?;
    let settings = rn_core::vault::read_vault_settings(q.vault_path)?;
    Ok(Json(serde_json::to_value(settings).unwrap_or(JsonValue::Null)))
}

async fn put_settings(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<SettingsBody>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "write")?;
    rn_core::vault::write_vault_settings(Some(&state.hooks), body.vault_path, body.settings)?;
    Ok(Json(json!({ "ok": true })))
}

async fn list_fonts(
    Extension(user): Extension<AuthUser>,
    Query(q): Query<VaultQuery>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "read")?;
    Ok(Json(serde_json::to_value(rn_core::vault::list_vault_fonts(q.vault_path)?).unwrap_or(JsonValue::Null)))
}

async fn list_themes(
    Extension(user): Extension<AuthUser>,
    Query(q): Query<VaultQuery>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "read")?;
    Ok(Json(serde_json::to_value(rn_core::vault::list_vault_themes(q.vault_path)?).unwrap_or(JsonValue::Null)))
}

async fn list_snippets(
    Extension(user): Extension<AuthUser>,
    Query(q): Query<VaultQuery>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "read")?;
    Ok(Json(serde_json::to_value(rn_core::vault::list_vault_snippets(q.vault_path)?).unwrap_or(JsonValue::Null)))
}

// ---- tag index handlers ----

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct IndexFileBody {
    vault_path: String,
    rel_path: String,
    content: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TagsQuery {
    vault_path: String,
    prefix: Option<String>,
}

async fn index_rebuild(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<VaultQuery>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "write")?;
    let status = rn_core::tag_index::vault_index_rebuild(state.index_sink.clone(), body.vault_path).await?;
    Ok(Json(serde_json::to_value(status).unwrap_or(JsonValue::Null)))
}

async fn index_update_file(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<IndexFileBody>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "write")?;
    let count = rn_core::tag_index::vault_index_update_file(
        state.index_sink.clone(),
        body.vault_path,
        body.rel_path,
        body.content.unwrap_or_default(),
    )?;
    Ok(Json(json!({ "tagCount": count })))
}

async fn index_remove_file(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<IndexFileBody>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "write")?;
    let count = rn_core::tag_index::vault_index_remove_file(state.index_sink.clone(), body.vault_path, body.rel_path)?;
    Ok(Json(json!({ "tagCount": count })))
}

async fn index_tags(
    Extension(user): Extension<AuthUser>,
    Query(q): Query<TagsQuery>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "read")?;
    let rows = rn_core::tag_index::vault_index_query_tags(q.vault_path, q.prefix)?;
    Ok(Json(serde_json::to_value(rows).unwrap_or(JsonValue::Null)))
}

// ---- database handlers ----

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DbBody {
    path: String,
    node_id: String,
    #[serde(default)]
    sql: Option<String>,
    #[serde(default)]
    params: Option<Vec<JsonValue>>,
    #[serde(default)]
    table: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    new_name: Option<String>,
    #[serde(default)]
    column: Option<String>,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    target_table: Option<String>,
    #[serde(default)]
    target_column: Option<String>,
    #[serde(default)]
    indexed: Option<bool>,
    #[serde(default)]
    dedup_mode: Option<String>,
    #[serde(default)]
    columns: Vec<Map<String, JsonValue>>,
    #[serde(default)]
    values: BTreeMap<String, JsonValue>,
    #[serde(default)]
    row_id: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
    #[serde(default)]
    after: Option<String>,
}

fn req_str(v: &Option<String>, field: &str) -> ApiResult<String> {
    v.clone().ok_or_else(|| ApiError::bad(format!("{field} required")))
}

async fn db_create(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<DbBody>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "write")?;
    let id = rn_core::database::db_create(&state.db_pool, body.path, body.node_id)?;
    Ok(Json(json!({ "dbId": id })))
}

async fn db_open(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<DbBody>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "read")?;
    let v = rn_core::database::db_open(&state.db_pool, body.path, body.node_id)?;
    Ok(Json(v))
}

async fn db_query(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<DbBody>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "read")?;
    let sql = req_str(&body.sql, "sql")?;
    let r = rn_core::database::db_query(&state.db_pool, body.path, body.node_id, sql, body.params)?;
    Ok(Json(serde_json::to_value(r).unwrap_or(JsonValue::Null)))
}

async fn db_exec(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<DbBody>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "write")?;
    let sql = req_str(&body.sql, "sql")?;
    let db_path = body.path.clone();
    let r = rn_core::database::db_exec(Some(&state.hooks), &state.db_pool, body.path, body.node_id, sql, body.params)?;
    state.sync_v2.notify_db_file_change(std::path::Path::new(&db_path));
    Ok(Json(serde_json::to_value(r).unwrap_or(JsonValue::Null)))
}

async fn db_list_rows(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<DbBody>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "read")?;
    let table = req_str(&body.table, "table")?;
    let r = rn_core::database::db_list_rows(&state.db_pool, body.path, body.node_id, table, body.limit, body.after)?;
    Ok(Json(serde_json::to_value(r).unwrap_or(JsonValue::Null)))
}

async fn db_dump_hash(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<DbBody>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "read")?;
    let h = rn_core::database::db_dump_hash(&state.db_pool, body.path, body.node_id)?;
    Ok(Json(json!({ "hash": h })))
}

async fn db_insert_row(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<DbBody>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "write")?;
    let table = req_str(&body.table, "table")?;
    let id = rn_core::database::db_insert_row(Some(&state.hooks), &state.db_pool, body.path, body.node_id, table, body.values)?;
    Ok(Json(json!({ "rowId": id })))
}

async fn db_update_cells(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<DbBody>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "write")?;
    let table = req_str(&body.table, "table")?;
    let row_id = req_str(&body.row_id, "rowId")?;
    rn_core::database::db_update_cells(Some(&state.hooks), &state.db_pool, body.path, body.node_id, table, row_id, body.values)?;
    Ok(Json(json!({ "ok": true })))
}

async fn db_delete_row(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<DbBody>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "write")?;
    let table = req_str(&body.table, "table")?;
    let row_id = req_str(&body.row_id, "rowId")?;
    rn_core::database::db_delete_row(Some(&state.hooks), &state.db_pool, body.path, body.node_id, table, row_id)?;
    Ok(Json(json!({ "ok": true })))
}

async fn db_restore_row(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<DbBody>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "write")?;
    let table = req_str(&body.table, "table")?;
    let row_id = req_str(&body.row_id, "rowId")?;
    rn_core::database::db_restore_row(Some(&state.hooks), &state.db_pool, body.path, body.node_id, table, row_id)?;
    Ok(Json(json!({ "ok": true })))
}

async fn db_add_table(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<DbBody>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "write")?;
    let name = req_str(&body.name, "name")?;
    let id = rn_core::database::db_add_table(Some(&state.hooks), &state.db_pool, body.path, body.node_id, name, body.columns, body.dedup_mode)?;
    Ok(Json(json!({ "tableId": id })))
}

async fn db_add_column(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<DbBody>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "write")?;
    let table = req_str(&body.table, "table")?;
    let name = req_str(&body.name, "name")?;
    let id = rn_core::database::db_add_column(Some(&state.hooks), &state.db_pool, body.path, body.node_id, table, name, body.kind, body.target_table, body.target_column)?;
    Ok(Json(json!({ "columnId": id })))
}

async fn db_rename_table(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<DbBody>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "write")?;
    let table = req_str(&body.table, "table")?;
    let new_name = req_str(&body.new_name, "newName")?;
    rn_core::database::db_rename_table(Some(&state.hooks), &state.db_pool, body.path, body.node_id, table, new_name)?;
    Ok(Json(json!({ "ok": true })))
}

async fn db_drop_table(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<DbBody>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "write")?;
    let table = req_str(&body.table, "table")?;
    rn_core::database::db_drop_table(Some(&state.hooks), &state.db_pool, body.path, body.node_id, table)?;
    Ok(Json(json!({ "ok": true })))
}

async fn db_rename_column(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<DbBody>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "write")?;
    let table = req_str(&body.table, "table")?;
    let column = req_str(&body.column, "column")?;
    let new_name = req_str(&body.new_name, "newName")?;
    rn_core::database::db_rename_column(Some(&state.hooks), &state.db_pool, body.path, body.node_id, table, column, new_name)?;
    Ok(Json(json!({ "ok": true })))
}

async fn db_drop_column(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<DbBody>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "write")?;
    let table = req_str(&body.table, "table")?;
    let column = req_str(&body.column, "column")?;
    rn_core::database::db_drop_column(Some(&state.hooks), &state.db_pool, body.path, body.node_id, table, column)?;
    Ok(Json(json!({ "ok": true })))
}

async fn db_set_column_indexed(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<DbBody>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "write")?;
    let table = req_str(&body.table, "table")?;
    let column = req_str(&body.column, "column")?;
    rn_core::database::db_set_column_indexed(Some(&state.hooks), &state.db_pool, body.path, body.node_id, table, column, body.indexed.unwrap_or(false))?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VaultQueryBody {
    tables: Vec<TempTableInput>,
    sql: String,
    params: Option<Vec<JsonValue>>,
}

async fn vault_query(
    Extension(user): Extension<AuthUser>,
    Json(body): Json<VaultQueryBody>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "read")?;
    let r = rn_core::database::vault_query(body.tables, body.sql, body.params)?;
    Ok(Json(serde_json::to_value(r).unwrap_or(JsonValue::Null)))
}

// ---- plugin db handlers ----

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PluginDbBody {
    vault_path: String,
    plugin_id: String,
    db_name: Option<String>,
    sql: String,
    params: Option<Vec<JsonValue>>,
}

async fn plugin_db_query(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<PluginDbBody>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "read")?;
    let r = rn_core::plugin_db::plugin_local_db_query(&state.plugin_pool, body.vault_path, body.plugin_id, body.db_name, body.sql, body.params)?;
    Ok(Json(serde_json::to_value(r).unwrap_or(JsonValue::Null)))
}

async fn plugin_db_exec(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<PluginDbBody>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "write")?;
    let r = rn_core::plugin_db::plugin_local_db_exec(&state.plugin_pool, body.vault_path, body.plugin_id, body.db_name, body.sql, body.params)?;
    Ok(Json(serde_json::to_value(r).unwrap_or(JsonValue::Null)))
}

async fn plugin_db_batch(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<PluginDbBody>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "write")?;
    rn_core::plugin_db::plugin_local_db_batch(&state.plugin_pool, body.vault_path, body.plugin_id, body.db_name, body.sql)?;
    Ok(Json(json!({ "ok": true })))
}

// ---- sync handlers ----

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SyncStateQuery {
    vault_path: String,
    device_name: Option<String>,
    avatar_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SyncBody {
    vault_path: String,
    share: Option<ShareEntry>,
    share_id: Option<String>,
    invite: Option<String>,
    device_name: Option<String>,
    avatar_id: Option<String>,
    request_id: Option<String>,
    accept: Option<bool>,
    local_path: Option<String>,
    supersede_share_ids: Option<Vec<String>>,
    target_vault_path: Option<String>,
    rel_path: Option<String>,
    share_rel_path: Option<String>,
    seed_content: Option<String>,
    update_b64: Option<String>,
    content: Option<String>,
    payload_json: Option<String>,
    table_id: Option<String>,
    row_id: Option<String>,
    column_id: Option<String>,
    seq: Option<u64>,
    peer_node_id: Option<String>,
    offer_id: Option<String>,
    notice_id: Option<String>,
}

async fn sync_state(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Query(q): Query<SyncStateQuery>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "read")?;
    let r = rn_core::collab::collab_get_state(state.hooks.host.clone(), &state.engine, q.vault_path, q.device_name, q.avatar_id).await?;
    Ok(Json(serde_json::to_value(r).unwrap_or(JsonValue::Null)))
}

async fn sync_save_share(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<SyncBody>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "write")?;
    let share = body.share.ok_or_else(|| ApiError::bad("share required"))?;
    let r = rn_core::collab::collab_save_share(state.hooks.host.clone(), &state.engine, body.vault_path, share).await?;
    Ok(Json(serde_json::to_value(r).unwrap_or(JsonValue::Null)))
}

async fn sync_delete_share(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<SyncBody>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "write")?;
    let share_id = req_str(&body.share_id, "shareId")?;
    let r = rn_core::collab::collab_delete_share(state.hooks.host.clone(), &state.engine, body.vault_path, share_id).await?;
    Ok(Json(serde_json::to_value(r).unwrap_or(JsonValue::Null)))
}

async fn sync_request_join(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<SyncBody>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "write")?;
    let invite = req_str(&body.invite, "invite")?;
    let device_name = body.device_name.clone().unwrap_or_default();
    let r = rn_core::collab::collab_request_join(state.hooks.host.clone(), &state.engine, body.vault_path, invite, device_name).await?;
    Ok(Json(serde_json::to_value(r).unwrap_or(JsonValue::Null)))
}

async fn sync_join_status(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Query(q): Query<SyncStateQuery>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "read")?;
    let r = rn_core::collab::collab_join_status(state.hooks.host.clone(), &state.engine, q.vault_path, q.device_name.unwrap_or_default()).await?;
    Ok(Json(serde_json::to_value(r).unwrap_or(JsonValue::Null)))
}

async fn sync_respond_join(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<SyncBody>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "write")?;
    let request_id = req_str(&body.request_id, "requestId")?;
    let r = rn_core::collab::collab_respond_join(state.hooks.host.clone(), &state.engine, body.vault_path, request_id, body.accept.unwrap_or(false)).await?;
    Ok(Json(serde_json::to_value(r).unwrap_or(JsonValue::Null)))
}

async fn sync_mount_share(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<SyncBody>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "write")?;
    let share_id = req_str(&body.share_id, "shareId")?;
    let local_path = body.local_path.clone().unwrap_or_default();
    let r = rn_core::collab::collab_mount_share(state.hooks.host.clone(), &state.engine, body.vault_path, share_id, local_path, body.supersede_share_ids, body.target_vault_path).await?;
    Ok(Json(serde_json::to_value(r).unwrap_or(JsonValue::Null)))
}

async fn sync_set_open_file(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<SyncBody>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "write")?;
    let rel_path = req_str(&body.rel_path, "relPath")?;
    rn_core::collab::collab_set_open_file(state.hooks.host.clone(), &state.engine, body.vault_path, rel_path).await?;
    Ok(Json(json!({ "ok": true })))
}

async fn sync_open_doc(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<SyncBody>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "write")?;
    let share_id = req_str(&body.share_id, "shareId")?;
    let rel = req_str(&body.share_rel_path, "shareRelPath")?;
    let r = rn_core::collab::collab_open_doc(state.hooks.host.clone(), &state.engine, body.vault_path, share_id, rel, body.seed_content.unwrap_or_default()).await?;
    Ok(Json(serde_json::to_value(r).unwrap_or(JsonValue::Null)))
}

async fn sync_doc_update(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<SyncBody>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "write")?;
    let rel_path = req_str(&body.rel_path, "relPath")?;
    let share_id = req_str(&body.share_id, "shareId")?;
    let update_b64 = req_str(&body.update_b64, "updateB64")?;
    rn_core::collab::collab_send_doc_update(state.hooks.host.clone(), &state.engine, body.vault_path, rel_path, share_id, update_b64).await?;
    Ok(Json(json!({ "ok": true })))
}

async fn sync_ack_disk_saved(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<SyncBody>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "write")?;
    let share_id = req_str(&body.share_id, "shareId")?;
    let rel_path = req_str(&body.rel_path, "relPath")?;
    rn_core::collab::collab_ack_disk_saved(state.hooks.host.clone(), &state.engine, body.vault_path, share_id, rel_path, body.content.unwrap_or_default()).await?;
    Ok(Json(json!({ "ok": true })))
}

async fn sync_awareness(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<SyncBody>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "write")?;
    let rel_path = req_str(&body.rel_path, "relPath")?;
    let share_id = req_str(&body.share_id, "shareId")?;
    let update_b64 = req_str(&body.update_b64, "updateB64")?;
    rn_core::collab::collab_send_awareness(state.hooks.host.clone(), &state.engine, body.vault_path, rel_path, share_id, update_b64).await?;
    Ok(Json(json!({ "ok": true })))
}

async fn sync_live_preview(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<SyncBody>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "write")?;
    let rel_path = req_str(&body.rel_path, "relPath")?;
    let share_id = req_str(&body.share_id, "shareId")?;
    let payload_json = req_str(&body.payload_json, "payloadJson")?;
    rn_core::collab::collab_send_live_preview(state.hooks.host.clone(), &state.engine, body.vault_path, rel_path, share_id, payload_json).await?;
    Ok(Json(json!({ "ok": true })))
}

async fn sync_db_cursor(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<SyncBody>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "write")?;
    let rel_path = req_str(&body.rel_path, "relPath")?;
    let table_id = req_str(&body.table_id, "tableId")?;
    rn_core::collab::collab_send_db_cursor(state.hooks.host.clone(), &state.engine, body.vault_path, rel_path, table_id, body.row_id, body.column_id, body.seq).await?;
    Ok(Json(json!({ "ok": true })))
}

async fn sync_now(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<SyncBody>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "write")?;
    let r = state
        .sync_vault_v2(&body.vault_path, body.share_id.as_deref())
        .await?;
    Ok(Json(r))
}

async fn sync_debug_stats(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "admin")?;
    let r = rn_core::collab::collab_debug_stats(&state.engine).await?;
    Ok(Json(r))
}

async fn sync_push_share(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<SyncBody>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "write")?;
    let share_id = req_str(&body.share_id, "shareId")?;
    let peer = req_str(&body.peer_node_id, "peerNodeId")?;
    let r = rn_core::collab::collab_push_share_to_peer(state.hooks.host.clone(), &state.engine, body.vault_path, share_id, peer, body.device_name, body.avatar_id).await?;
    Ok(Json(serde_json::to_value(r).unwrap_or(JsonValue::Null)))
}

async fn sync_respond_share_offer(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<SyncBody>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "write")?;
    let offer_id = req_str(&body.offer_id, "offerId")?;
    let r = rn_core::collab::collab_respond_share_offer(state.hooks.host.clone(), &state.engine, body.vault_path, offer_id, body.accept.unwrap_or(false), body.local_path, body.supersede_share_ids).await?;
    Ok(Json(serde_json::to_value(r).unwrap_or(JsonValue::Null)))
}

async fn sync_remove_trusted(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<SyncBody>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "admin")?;
    let peer = req_str(&body.peer_node_id, "peerNodeId")?;
    let r = rn_core::collab::collab_remove_trusted_device(state.hooks.host.clone(), &state.engine, body.vault_path, peer).await?;
    Ok(Json(serde_json::to_value(r).unwrap_or(JsonValue::Null)))
}

async fn sync_respond_delete_notice(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<SyncBody>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "write")?;
    let notice_id = req_str(&body.notice_id, "noticeId")?;
    let r = rn_core::collab::collab_respond_delete_notice(state.hooks.host.clone(), &state.engine, body.vault_path, notice_id, body.accept.unwrap_or(false)).await?;
    Ok(Json(serde_json::to_value(r).unwrap_or(JsonValue::Null)))
}

async fn sync_restore_rejected_delete(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<SyncBody>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "write")?;
    let share_id = req_str(&body.share_id, "shareId")?;
    let rel_path = req_str(&body.rel_path, "relPath")?;
    let r = rn_core::collab::collab_restore_rejected_delete(state.hooks.host.clone(), &state.engine, body.vault_path, share_id, rel_path).await?;
    Ok(Json(serde_json::to_value(r).unwrap_or(JsonValue::Null)))
}


// ---- sync v2 (rn-sync: riddlenote/sync/2 + single-owner index.db + RealDbSyncBackend) ----

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SyncV2VaultQuery {
    vault_path: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SyncV2VaultBody {
    vault_path: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SyncV2IpcBody {
    vault_path: String,
    request: rn_sync::ipc::IpcRequest,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SyncV2PeerBody {
    vault_path: String,
    peer_id: String,
    share_id: Option<String>,
}

async fn sync_v2_status(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Query(q): Query<SyncV2VaultQuery>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "read")?;
    let v = state
        .sync_v2
        .status_json(
            &state.paths.data_dir,
            std::path::Path::new(&q.vault_path),
            state.db_pool.clone(),
        )
        .await?;
    Ok(Json(v))
}

async fn sync_v2_scan(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<SyncV2VaultBody>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "write")?;
    let v = state
        .sync_v2
        .rescan(
            &state.paths.data_dir,
            std::path::Path::new(&body.vault_path),
            state.db_pool.clone(),
        )
        .await?;
    Ok(Json(v))
}

async fn sync_v2_ipc(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<SyncV2IpcBody>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "write")?;
    let resp = state
        .sync_v2
        .dispatch_ipc(
            &state.paths.data_dir,
            std::path::Path::new(&body.vault_path),
            state.db_pool.clone(),
            body.request,
        )
        .await?;
    Ok(Json(serde_json::to_value(resp).unwrap_or(JsonValue::Null)))
}

async fn sync_v2_sync_peer(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<SyncV2PeerBody>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "write")?;
    let share_id = body.share_id.as_deref().unwrap_or("default");
    let v = state
        .sync_v2
        .sync_peer(
            &state.paths.data_dir,
            std::path::Path::new(&body.vault_path),
            state.db_pool.clone(),
            &body.peer_id,
            share_id,
        )
        .await?;
    Ok(Json(v))
}

async fn sync_v2_vaults(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "read")?;
    let hosts = state.sync_v2.list_open_vaults().await;
    let mut vaults = Vec::with_capacity(hosts.len());
    for h in hosts {
        if let Ok(st) = h.status_json() {
            vaults.push(st);
        }
    }
    Ok(Json(json!({
        "protocol": "riddlenote/sync/2",
        "count": vaults.len(),
        "vaults": vaults,
    })))
}

// ---- dashboard / admin handlers ----

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LogsQuery {
    level: Option<String>,
    source: Option<String>,
    after_seq: Option<u64>,
    limit: Option<usize>,
}

fn valid_level(l: &str) -> bool {
    matches!(l, "info" | "warn" | "error")
}

async fn admin_status(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "admin")?;
    let cfg = rn_core::vault::load_config(&state.paths).unwrap_or_default();
    let active_vault = cfg.active_vault_path.clone();
    let (shares, peers) = match &active_vault {
        Some(vp) => {
            let file = rn_core::collab::store::load_collab_file(vp).unwrap_or_default();
            let peers: usize = file.shares.iter().map(|s| s.peers.len()).sum();
            (file.shares.len(), peers)
        }
        None => (0, 0),
    };
    let uptime_secs = (now_secs()).saturating_sub(state.started_at_ms / 1000);
    Ok(Json(json!({
        "version": VERSION,
        "bind": state.bind,
        "startedAt": state.started_at_ms,
        "uptimeSecs": uptime_secs,
        "activeVault": active_vault,
        "nodeId": cfg.sync.local_node_id,
        "syncEnabled": cfg.sync.enabled,
        "deviceName": cfg.sync.device_name,
        "shares": shares,
        "peers": peers,
        "tokens": state.auth.list_tokens().len(),
        "requests": {
            "total": state.metrics.total.load(std::sync::atomic::Ordering::Relaxed),
            "status4xx": state.metrics.status_4xx.load(std::sync::atomic::Ordering::Relaxed),
            "status5xx": state.metrics.status_5xx.load(std::sync::atomic::Ordering::Relaxed),
        },
        "logs": state.logs.stats(),
    })))
}

async fn admin_logs(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Query(q): Query<LogsQuery>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "admin")?;
    if let Some(level) = &q.level {
        if !level.is_empty() && !valid_level(level) {
            return Err(ApiError::bad("level must be info, warn, or error"));
        }
    }
    let entries = state.logs.query(
        q.level.as_deref(),
        q.source.as_deref(),
        q.after_seq,
        q.limit.unwrap_or(200),
    );
    Ok(Json(json!({
        "entries": serde_json::to_value(entries).unwrap_or(JsonValue::Null),
        "stats": state.logs.stats(),
    })))
}

async fn admin_clear_logs(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
) -> ApiResult<Json<JsonValue>> {
    need(&user, "admin")?;
    state.logs.clear();
    state.logs.info("daemon", format!("log buffer cleared by {}", user.name));
    Ok(Json(json!({ "ok": true })))
}

/// Dashboard page shell (public; all data APIs behind it require auth).
/// The page itself contains no secrets — it prompts for a password/token
/// and keeps the token in localStorage.
async fn dashboard_page() -> axum::response::Html<&'static str> {
    axum::response::Html(crate::dashboard::DASHBOARD_HTML)
}

// ---- WebSocket events ----

async fn events_ws(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    ws: WebSocketUpgrade,
) -> Response {
    if !user.allows("read") && !user.allows_mcp() {
        return ApiError::forbidden("read scope required").into_response();
    }
    let rx = state.events.subscribe();
    ws.on_upgrade(move |socket| handle_ws(socket, rx))
}

async fn handle_ws(mut socket: WebSocket, mut rx: tokio::sync::broadcast::Receiver<(String, JsonValue)>) {
    // Send a hello so clients can confirm the stream is live.
    let _ = socket
        .send(Message::Text(
            json!({ "event": "connected", "payload": { "service": "riddlenote-daemon" } })
                .to_string()
                .into(),
        ))
        .await;
    loop {
        tokio::select! {
            msg = rx.recv() => {
                match msg {
                    Ok((event, payload)) => {
                        let frame = json!({ "event": event, "payload": payload }).to_string();
                        if socket.send(Message::Text(frame.into())).await.is_err() {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => break,
                }
            }
            incoming = socket.next() => {
                match incoming {
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Ok(_)) => continue,
                    Some(Err(_)) => break,
                }
            }
        }
    }
}

/// REST routes (everything except health/login, which `main` mounts publicly).
pub fn protected_routes() -> Router<DaemonState> {
    Router::new()
        .route("/v1/auth/me", get(me))
        .route("/v1/auth/tokens", get(list_tokens).post(create_token))
        .route("/v1/auth/tokens/{id}", delete(revoke_token))
        .route("/v1/config", get(get_config))
        .route("/v1/vaults/open", post(open_vault))
        .route("/v1/vaults/create", post(create_vault))
        .route("/v1/vaults/close", post(close_vault))
        .route("/v1/vaults/forget", post(forget_vault))
        .route("/v1/files/tree", get(list_tree))
        .route("/v1/files/content", get(read_file).put(write_file))
        .route("/v1/files/binary", get(read_binary).put(write_file))
        .route("/v1/files/entries", post(create_entry))
        .route("/v1/files/delete", post(delete_entry))
        .route("/v1/files/rename", post(rename_entry))
        .route("/v1/files/move", post(move_entries))
        .route("/v1/files/copy-external", post(copy_external))
        .route("/v1/files/import-bytes", post(import_bytes))
        .route("/v1/settings", get(get_settings).put(put_settings))
        .route("/v1/fonts", get(list_fonts))
        .route("/v1/themes", get(list_themes))
        .route("/v1/snippets", get(list_snippets))
        .route("/v1/index/rebuild", post(index_rebuild))
        .route("/v1/index/file", post(index_update_file).delete(index_remove_file))
        .route("/v1/index/tags", get(index_tags))
        .route("/v1/db/create", post(db_create))
        .route("/v1/db/open", post(db_open))
        .route("/v1/db/query", post(db_query))
        .route("/v1/db/exec", post(db_exec))
        .route("/v1/db/list-rows", post(db_list_rows))
        .route("/v1/db/dump-hash", post(db_dump_hash))
        .route("/v1/db/insert-row", post(db_insert_row))
        .route("/v1/db/update-cells", post(db_update_cells))
        .route("/v1/db/delete-row", post(db_delete_row))
        .route("/v1/db/restore-row", post(db_restore_row))
        .route("/v1/db/add-table", post(db_add_table))
        .route("/v1/db/add-column", post(db_add_column))
        .route("/v1/db/rename-table", post(db_rename_table))
        .route("/v1/db/drop-table", post(db_drop_table))
        .route("/v1/db/rename-column", post(db_rename_column))
        .route("/v1/db/drop-column", post(db_drop_column))
        .route("/v1/db/set-column-indexed", post(db_set_column_indexed))
        .route("/v1/vault-query", post(vault_query))
        .route("/v1/plugin-db/query", post(plugin_db_query))
        .route("/v1/plugin-db/exec", post(plugin_db_exec))
        .route("/v1/plugin-db/batch", post(plugin_db_batch))
        .route("/v1/sync/state", get(sync_state))
        .route("/v1/sync/shares", post(sync_save_share).delete(sync_delete_share))
        .route("/v1/sync/request-join", post(sync_request_join))
        .route("/v1/sync/join-status", get(sync_join_status))
        .route("/v1/sync/respond-join", post(sync_respond_join))
        .route("/v1/sync/mount-share", post(sync_mount_share))
        .route("/v1/sync/set-open-file", post(sync_set_open_file))
        .route("/v1/sync/open-doc", post(sync_open_doc))
        .route("/v1/sync/doc-update", post(sync_doc_update))
        .route("/v1/sync/ack-disk-saved", post(sync_ack_disk_saved))
        .route("/v1/sync/awareness", post(sync_awareness))
        .route("/v1/sync/live-preview", post(sync_live_preview))
        .route("/v1/sync/db-cursor", post(sync_db_cursor))
        .route("/v1/sync/now", post(sync_now))
        .route("/v1/sync/debug-stats", get(sync_debug_stats))
        .route("/v1/sync/push-share-to-peer", post(sync_push_share))
        .route("/v1/sync/respond-share-offer", post(sync_respond_share_offer))
        .route("/v1/sync/remove-trusted-device", post(sync_remove_trusted))
        .route("/v1/sync/respond-delete-notice", post(sync_respond_delete_notice))
        .route("/v1/sync/restore-rejected-delete", post(sync_restore_rejected_delete))
        .route("/v2/sync/status", get(sync_v2_status))
        .route("/v2/sync/scan", post(sync_v2_scan))
        .route("/v2/sync/ipc", post(sync_v2_ipc))
        .route("/v2/sync/peer/sync", post(sync_v2_sync_peer))
        .route("/v2/sync/vaults", get(sync_v2_vaults))
        .route("/v1/events", get(events_ws))
        .route("/v1/admin/status", get(admin_status))
        .route("/v1/admin/logs", get(admin_logs).delete(admin_clear_logs))
}

pub fn public_routes() -> Router<DaemonState> {
    Router::new()
        .route("/dashboard", get(dashboard_page))
        .route("/health", get(health))
        .route("/v1/health", get(health))
        .route("/v1/auth/login", post(login))
}
