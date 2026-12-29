//! Thin Tauri wrappers over `rn-core` service functions. All logic lives in
//! the core crate; this module only adapts `AppHandle`/`State` into the
//! host traits (`CollabHost`, `VaultEventSink`) the core expects.

use std::path::PathBuf;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use serde_json::{Map, Value as JsonValue};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_opener::OpenerExt;

use rn_core::collab::host::{CollabHost, LocalCollabHost};
use rn_core::collab::{
    CollabDocInit, CollabEngine, CollabStateResponse, CollabSyncResult, ShareEntry,
};
use rn_core::database::{
    DatabasePool, ExecResult, QueryResult, RowsPage,
};
use rn_core::plugin_db::PluginDbPool;
use rn_core::tag_index::{IndexEventSink, IndexedTagRow, TagIndexStatus};
use rn_core::vault::config::{load_config, save_config, AppConfig, AppPaths, DeveloperConfig, VaultSettings};
use rn_core::vault::{VaultCssEntry, VaultEntry, VaultEventSink, VaultFontEntry, VaultWatcher, MovedEntry};
use rn_core::SyncHooks;

fn app_paths(app: &AppHandle) -> AppPaths {
    AppPaths::new(
        app.path()
            .app_data_dir()
            .unwrap_or_else(|_| PathBuf::from(".")),
    )
}

fn watcher_of(app: &AppHandle) -> Arc<VaultWatcher> {
    app.state::<Arc<VaultWatcher>>().inner().clone()
}

fn plugin_pool_of(app: &AppHandle) -> Arc<PluginDbPool> {
    app.state::<Arc<PluginDbPool>>().inner().clone()
}

fn engine_of(app: &AppHandle) -> CollabEngine {
    let st = app.state::<CollabEngine>();
    CollabEngine::clone(&*st)
}

fn db_pool_of(app: &AppHandle) -> DatabasePool {
    DatabasePool::clone(&*app.state::<DatabasePool>())
}

pub(crate) fn collab_host(app: &AppHandle) -> Arc<dyn CollabHost> {
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        rn_core::init_runtime(handle);
    }
    let app_c = app.clone();
    Arc::new(LocalCollabHost::new(
        app_paths(app).data_dir,
        Arc::new(move |event, payload| {
            handle_bg_event(&app_c, event, &payload);
            let _ = app_c.emit(event, payload);
        }),
        Some(db_pool_of(app)),
    ))
}

fn sync_hooks(app: &AppHandle) -> SyncHooks {
    SyncHooks::new(engine_of(app), collab_host(app))
}

struct TauriVaultSink {
    app: AppHandle,
}

impl VaultEventSink for TauriVaultSink {
    fn emit(&self, event: &str, payload: JsonValue) {
        let _ = self.app.emit(event, payload);
    }

    fn on_external_change(&self, vault_path: &str, _paths: &[String]) {
        self.app
            .state::<rn_daemon::SyncV2Registry>()
            .notify_fs_change(std::path::Path::new(vault_path));
        let hooks = sync_hooks(&self.app);
        rn_core::collab::notify_fs_change(&hooks.engine, &hooks.host, vault_path);
    }
}

fn vault_sink(app: &AppHandle) -> Arc<dyn VaultEventSink> {
    Arc::new(TauriVaultSink { app: app.clone() })
}

fn index_sink(app: &AppHandle) -> Option<IndexEventSink> {
    let app_c = app.clone();
    Some(Arc::new(move |event, status: TagIndexStatus| {
        let _ = app_c.emit(event, status);
    }))
}

// ---- vault / config ----

#[tauri::command]
pub fn get_app_config(app: AppHandle) -> Result<AppConfig, String> {
    let watcher = watcher_of(&app);
    rn_core::vault::get_app_config(&app_paths(&app), &watcher, &vault_sink(&app))
}

#[tauri::command]
pub fn get_default_vault_parent(app: AppHandle) -> Result<String, String> {
    rn_core::vault::get_default_vault_parent(&app_paths(&app))
}

#[tauri::command]
pub fn create_vault(
    app: AppHandle,
    name: String,
    parent_dir: Option<String>,
    seed_defaults: Option<bool>,
) -> Result<AppConfig, String> {
    let watcher = watcher_of(&app);
    rn_core::vault::create_vault(
        &app_paths(&app),
        &watcher,
        &vault_sink(&app),
        name,
        parent_dir,
        seed_defaults,
    )
}

#[tauri::command]
pub fn open_vault(app: AppHandle, path: String) -> Result<AppConfig, String> {
    let watcher = watcher_of(&app);
    let cfg = rn_core::vault::open_vault(&app_paths(&app), &watcher, &vault_sink(&app), path.clone())?;
    let app2 = app.clone();
    tauri::async_runtime::spawn(async move {
        if open_sync_v2_host(&app2, &path).await.is_ok() {
            schedule_v2_sync_after(&app2, 150, true, "open_vault");
        }
    });
    Ok(cfg)
}

#[tauri::command]
pub fn close_vault(app: AppHandle) -> Result<AppConfig, String> {
    let watcher = watcher_of(&app);
    rn_core::vault::close_vault(&app_paths(&app), &watcher)
}

#[tauri::command]
pub fn forget_vault(
    app: AppHandle,
    path: String,
    delete_files: Option<bool>,
) -> Result<AppConfig, String> {
    let watcher = watcher_of(&app);
    rn_core::vault::forget_vault(&app_paths(&app), &watcher, path, delete_files)
}

#[tauri::command]
pub fn configure_sync_onboarding(
    app: AppHandle,
    enabled: bool,
    device_name: Option<String>,
    avatar_id: Option<String>,
    invite_ticket: Option<String>,
) -> Result<AppConfig, String> {
    rn_core::vault::configure_sync_onboarding(
        &app_paths(&app),
        enabled,
        device_name,
        avatar_id,
        invite_ticket,
    )
}

#[tauri::command]
pub fn list_vault_tree(vault_path: String) -> Result<Vec<VaultEntry>, String> {
    rn_core::vault::list_vault_tree(vault_path)
}

#[tauri::command]
pub fn list_vault_fonts(vault_path: String) -> Result<Vec<VaultFontEntry>, String> {
    rn_core::vault::list_vault_fonts(vault_path)
}

#[tauri::command]
pub fn list_vault_themes(vault_path: String) -> Result<Vec<VaultCssEntry>, String> {
    rn_core::vault::list_vault_themes(vault_path)
}

#[tauri::command]
pub fn list_vault_snippets(vault_path: String) -> Result<Vec<VaultCssEntry>, String> {
    rn_core::vault::list_vault_snippets(vault_path)
}

#[tauri::command]
pub fn read_vault_file(vault_path: String, rel_path: String) -> Result<String, String> {
    rn_core::vault::read_vault_file(vault_path, rel_path)
}

#[tauri::command]
pub fn read_vault_binary_data_url(vault_path: String, rel_path: String) -> Result<String, String> {
    rn_core::vault::read_vault_binary_data_url(vault_path, rel_path)
}

fn offline_peer_backoff_map(
) -> &'static std::sync::Mutex<std::collections::HashMap<String, (std::time::Instant, u32)>> {
    static MAP: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<String, (std::time::Instant, u32)>>,
    > = std::sync::OnceLock::new();
    MAP.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

fn mark_peer_sync_reachable(peer_id: &str) {
    if let Ok(mut guard) = offline_peer_backoff_map().lock() {
        guard.remove(peer_id);
    }
}

fn clear_all_offline_peer_backoffs() {
    if let Ok(mut guard) = offline_peer_backoff_map().lock() {
        guard.clear();
    }
}

fn mark_peer_sync_offline(peer_id: &str) {
    if let Ok(mut guard) = offline_peer_backoff_map().lock() {
        let next_streak = guard
            .get(peer_id)
            .map(|(_, streak)| streak.saturating_add(1).min(4))
            .unwrap_or(1);
        guard.insert(peer_id.to_string(), (std::time::Instant::now(), next_streak));
    }
}

fn should_skip_hot_dial(peer_id: &str) -> bool {
    let Ok(guard) = offline_peer_backoff_map().lock() else {
        return false;
    };
    let Some((since, streak)) = guard.get(peer_id) else {
        return false;
    };
    // Exponential cooldown for hot delta pushes: 15s -> 30s -> 60s (capped at 60s).
    // Full passes (Sync Now, startup, reconnect, Android wake) always bypass this.
    let cooldown_secs = match streak {
        0 | 1 => 15,
        2 => 30,
        _ => 60,
    };
    since.elapsed() < std::time::Duration::from_secs(cooldown_secs)
}

fn schedule_v2_sync_after(app: &AppHandle, delay_ms: u64, rescan: bool, reason: &'static str) {
    use std::sync::atomic::{AtomicBool, Ordering};
    static IN_FLIGHT: AtomicBool = AtomicBool::new(false);
    static DIRTY_AGAIN: AtomicBool = AtomicBool::new(false);
    static NEEDS_RESCAN: AtomicBool = AtomicBool::new(false);
    static NEEDS_GOSSIP: AtomicBool = AtomicBool::new(false);

    if rescan {
        NEEDS_RESCAN.store(true, Ordering::SeqCst);
    }
    if rescan || reason == "peer_reconnected" || reason == "collab_mount_merge" {
        NEEDS_GOSSIP.store(true, Ordering::SeqCst);
    }
    let already_in_flight = IN_FLIGHT
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err();
    rn_sync::debug_log::log(
        "sched",
        format!("schedule_v2_sync_after reason={reason} delay_ms={delay_ms} rescan={rescan} already_in_flight={already_in_flight}"),
    );
    if already_in_flight {
        DIRTY_AGAIN.store(true, Ordering::SeqCst);
        return;
    }
    let app2 = app.clone();
    tauri::async_runtime::spawn(async move {
        if delay_ms > 0 {
            tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
        }
        loop {
            DIRTY_AGAIN.store(false, Ordering::SeqCst);
            let do_rescan = NEEDS_RESCAN.swap(false, Ordering::SeqCst);
            let do_gossip = NEEDS_GOSSIP.swap(false, Ordering::SeqCst);
            let _ = run_sync_v2_pass(&app2, do_rescan, do_gossip).await;
            if !DIRTY_AGAIN.swap(false, Ordering::SeqCst) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(120)).await;
        }
        IN_FLIGHT.store(false, Ordering::SeqCst);
    });
}

/// Zero-scan delta push for normal file saves (`try_client_write` already updated `index.db`).
fn schedule_debounced_v2_sync(app: &AppHandle) {
    schedule_v2_sync_after(app, 300, false, "debounced_write");
}

/// Fast push for structural ops (`create`, `rename`, `move`, `delete`).
fn schedule_immediate_v2_sync(app: &AppHandle) {
    schedule_v2_sync_after(app, 50, true, "structural_op");
}

#[tauri::command]
pub fn write_vault_file(
    app: AppHandle,
    vault_path: String,
    rel_path: String,
    content: String,
) -> Result<(), String> {
    let clean = rel_path.trim_start_matches('/');
    let syncable = !rn_sync::paths::is_ignored_temp_or_backup(clean);
    rn_sync::debug_log::log(
        "cmd",
        format!("write_vault_file rel={clean} syncable={syncable} bytes={}", content.len()),
    );
    if syncable {
        if let Some(res) = app
            .state::<rn_daemon::SyncV2Registry>()
            .try_client_write(std::path::Path::new(&vault_path), clean, content.as_bytes().to_vec())
        {
            return match res {
                Ok(changed) => {
                    if changed {
                        // Never call reconcile_synced_file on local editor saves: JS Y.Doc
                        // coalesces outbound DocUpdates (60ms), so diffing disk back into
                        // doc_registry under Rust's clientID duplicates characters at the caret.
                        schedule_debounced_v2_sync(&app);
                    }
                    Ok(())
                }
                Err(e) => Err(e),
            };
        }
    }
    let res = rn_core::vault::write_vault_file(vault_path, rel_path, content);
    if res.is_ok() && syncable {
        // Fallback path wrote directly to disk without updating `index.db`,
        // so the scheduled sync pass MUST rescan disk before pushing deltas.
        schedule_v2_sync_after(&app, 300, true, "fallback_write");
    }
    res
}

#[tauri::command]
pub fn write_vault_binary_file(
    app: AppHandle,
    vault_path: String,
    rel_path: String,
    data: Vec<u8>,
) -> Result<(), String> {
    let clean = rel_path.trim_start_matches('/');
    let syncable = !rn_sync::paths::is_ignored_temp_or_backup(clean);
    if syncable {
        if let Some(res) = app
            .state::<rn_daemon::SyncV2Registry>()
            .try_client_write(std::path::Path::new(&vault_path), clean, data.clone())
        {
            return match res {
                Ok(changed) => {
                    if changed {
                        schedule_debounced_v2_sync(&app);
                    }
                    Ok(())
                }
                Err(e) => Err(e),
            };
        }
    }
    let res = rn_core::vault::write_vault_binary_file(vault_path, rel_path, data);
    if res.is_ok() && syncable {
        schedule_v2_sync_after(&app, 300, true, "fallback_binary_write");
    }
    res
}

#[tauri::command]
pub fn create_vault_entry(
    app: AppHandle,
    vault_path: String,
    rel_path: String,
    is_dir: bool,
) -> Result<(), String> {
    let hooks = sync_hooks(&app);
    let res = rn_core::vault::create_vault_entry(Some(&hooks), vault_path.clone(), rel_path, is_dir);
    if res.is_ok() {
        app.state::<rn_daemon::SyncV2Registry>()
            .notify_fs_change(std::path::Path::new(&vault_path));
        schedule_immediate_v2_sync(&app);
    }
    res
}

#[tauri::command]
pub async fn delete_vault_entry(
    app: AppHandle,
    vault_path: String,
    rel_path: String,
) -> Result<(), String> {
    let hooks = sync_hooks(&app);
    rn_core::vault::delete_vault_entry(Some(&hooks), vault_path.clone(), rel_path).await?;
    // Immediately commit the delete tombstone into rn-sync's index.db before returning
    // so a concurrent peer sync can never respawn the deleted file.
    if let Ok(host) = open_sync_v2_host(&app, &vault_path).await {
        let _ = host.rescan();
    }
    schedule_v2_sync_after(&app, 50, false, "delete_entry");
    Ok(())
}

#[tauri::command]
pub async fn delete_vault_entries(
    app: AppHandle,
    vault_path: String,
    rel_paths: Vec<String>,
) -> Result<(), String> {
    let hooks = sync_hooks(&app);
    rn_core::vault::delete_vault_entries(Some(&hooks), vault_path.clone(), rel_paths).await?;
    if let Ok(host) = open_sync_v2_host(&app, &vault_path).await {
        let _ = host.rescan();
    }
    schedule_v2_sync_after(&app, 50, false, "delete_entry");
    Ok(())
}

#[tauri::command]
pub fn rename_vault_entry(
    app: AppHandle,
    vault_path: String,
    old_rel: String,
    new_rel: String,
) -> Result<(), String> {
    let hooks = sync_hooks(&app);
    rn_core::vault::rename_vault_entry(Some(&hooks), vault_path.clone(), old_rel, new_rel)?;
    app.state::<rn_daemon::SyncV2Registry>()
        .notify_fs_change(std::path::Path::new(&vault_path));
    schedule_immediate_v2_sync(&app);
    Ok(())
}

#[tauri::command]
pub fn move_vault_entries(
    app: AppHandle,
    vault_path: String,
    sources: Vec<String>,
    dest_dir: String,
) -> Result<Vec<MovedEntry>, String> {
    let hooks = sync_hooks(&app);
    let res = rn_core::vault::move_vault_entries(Some(&hooks), vault_path.clone(), sources, dest_dir);
    if res.is_ok() {
        app.state::<rn_daemon::SyncV2Registry>()
            .notify_fs_change(std::path::Path::new(&vault_path));
        schedule_immediate_v2_sync(&app);
    }
    res
}

#[tauri::command]
pub fn copy_external_files(
    vault_path: String,
    sources: Vec<String>,
    dest_dir: String,
) -> Result<Vec<String>, String> {
    rn_core::vault::copy_external_files(vault_path, sources, dest_dir)
}

#[tauri::command]
pub fn import_file_bytes(
    vault_path: String,
    dest_dir: String,
    name: String,
    bytes: Vec<u8>,
) -> Result<String, String> {
    rn_core::vault::import_file_bytes(vault_path, dest_dir, name, bytes)
}

#[tauri::command]
pub fn read_vault_settings(vault_path: String) -> Result<VaultSettings, String> {
    rn_core::vault::read_vault_settings(vault_path)
}

#[tauri::command]
pub fn write_vault_settings(
    app: AppHandle,
    vault_path: String,
    settings: VaultSettings,
) -> Result<(), String> {
    let hooks = sync_hooks(&app);
    rn_core::vault::write_vault_settings(Some(&hooks), vault_path, settings)
}

// ---- tag index ----

#[tauri::command]
pub async fn vault_index_rebuild(app: AppHandle, vault_path: String) -> Result<TagIndexStatus, String> {
    rn_core::tag_index::vault_index_rebuild(index_sink(&app), vault_path).await
}

#[tauri::command]
pub fn vault_index_update_file(
    app: AppHandle,
    vault_path: String,
    rel_path: String,
    content: String,
) -> Result<usize, String> {
    rn_core::tag_index::vault_index_update_file(index_sink(&app), vault_path, rel_path, content)
}

#[tauri::command]
pub fn vault_index_remove_file(
    app: AppHandle,
    vault_path: String,
    rel_path: String,
) -> Result<usize, String> {
    rn_core::tag_index::vault_index_remove_file(index_sink(&app), vault_path, rel_path)
}

#[tauri::command]
pub fn vault_index_query_tags(
    vault_path: String,
    prefix: Option<String>,
) -> Result<Vec<IndexedTagRow>, String> {
    rn_core::tag_index::vault_index_query_tags(vault_path, prefix)
}

// ---- collab ----

#[tauri::command]
pub async fn collab_get_state(
    app: AppHandle,
    engine: State<'_, CollabEngine>,
    vault_path: String,
    device_name: Option<String>,
    avatar_id: Option<String>,
) -> Result<CollabStateResponse, String> {
    rn_core::collab::collab_get_state(collab_host(&app), &engine, vault_path, device_name, avatar_id).await
}

#[tauri::command]
pub async fn collab_save_share(
    app: AppHandle,
    engine: State<'_, CollabEngine>,
    vault_path: String,
    share: ShareEntry,
) -> Result<CollabStateResponse, String> {
    rn_core::collab::collab_save_share(collab_host(&app), &engine, vault_path, share).await
}

#[tauri::command]
pub async fn collab_delete_share(
    app: AppHandle,
    engine: State<'_, CollabEngine>,
    vault_path: String,
    share_id: String,
) -> Result<CollabStateResponse, String> {
    rn_core::collab::collab_delete_share(collab_host(&app), &engine, vault_path, share_id).await
}

#[tauri::command]
pub async fn collab_request_join(
    app: AppHandle,
    engine: State<'_, CollabEngine>,
    vault_path: String,
    invite: String,
    device_name: String,
) -> Result<CollabStateResponse, String> {
    rn_core::collab::collab_request_join(collab_host(&app), &engine, vault_path, invite, device_name).await
}

#[tauri::command]
pub async fn collab_join_status(
    app: AppHandle,
    engine: State<'_, CollabEngine>,
    vault_path: String,
    device_name: String,
) -> Result<CollabStateResponse, String> {
    rn_core::collab::collab_join_status(collab_host(&app), &engine, vault_path, device_name).await
}

#[tauri::command]
pub async fn collab_respond_join(
    app: AppHandle,
    engine: State<'_, CollabEngine>,
    vault_path: String,
    request_id: String,
    accept: bool,
) -> Result<CollabStateResponse, String> {
    rn_core::collab::collab_respond_join(collab_host(&app), &engine, vault_path, request_id, accept).await
}

#[tauri::command]
pub async fn collab_mount_share(
    app: AppHandle,
    engine: State<'_, CollabEngine>,
    vault_path: String,
    share_id: String,
    local_path: String,
    supersede_share_ids: Option<Vec<String>>,
    target_vault_path: Option<String>,
) -> Result<CollabStateResponse, String> {
    let dest_vault = target_vault_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&vault_path)
        .to_string();
    let resp = rn_core::collab::collab_mount_share(
        collab_host(&app),
        &engine,
        vault_path,
        share_id,
        local_path,
        supersede_share_ids,
        target_vault_path,
    )
    .await?;
    // Put the mounted vault into join_mode so identical local files adopt remote file_ids
    // silently without conflict copies, unique files on both sides are preserved, and real
    // content conflicts create deterministic `.sync-conflict-...` copies (`.rdb` CRDT-merges).
    if let Ok(host) = open_sync_v2_host(&app, &dest_vault).await {
        let _ = host.enter_join_mode();
        host.refresh_peer_access_from_collab();
        schedule_v2_sync_after(&app, 50, false, "collab_mount_merge");
    }
    Ok(resp)
}

#[tauri::command]
pub async fn collab_set_open_file(
    app: AppHandle,
    engine: State<'_, CollabEngine>,
    vault_path: String,
    rel_path: String,
) -> Result<(), String> {
    let res = rn_core::collab::collab_set_open_file(collab_host(&app), &engine, vault_path, rel_path).await;
    if res.is_ok() {
        schedule_v2_sync_after(&app, 50, false, "collab_file_switch");
    }
    res
}

#[tauri::command]
pub async fn collab_open_doc(
    app: AppHandle,
    engine: State<'_, CollabEngine>,
    vault_path: String,
    share_id: String,
    share_rel_path: String,
    seed_content: String,
    seed_is_dirty: Option<bool>,
) -> Result<CollabDocInit, String> {
    rn_core::collab::collab_open_doc_with_dirty(
        collab_host(&app),
        &engine,
        vault_path,
        share_id,
        share_rel_path,
        seed_content,
        seed_is_dirty.unwrap_or(false),
    )
    .await
}

#[tauri::command]
pub async fn collab_send_doc_update(
    app: AppHandle,
    engine: State<'_, CollabEngine>,
    vault_path: String,
    rel_path: String,
    share_id: String,
    update_b64: String,
) -> Result<(), String> {
    rn_core::collab::collab_send_doc_update(collab_host(&app), &engine, vault_path, rel_path, share_id, update_b64).await
}

#[tauri::command]
pub async fn collab_ack_disk_saved(
    app: AppHandle,
    engine: State<'_, CollabEngine>,
    vault_path: String,
    share_id: String,
    rel_path: String,
    content: String,
) -> Result<(), String> {
    rn_core::collab::collab_ack_disk_saved(collab_host(&app), &engine, vault_path, share_id, rel_path, content).await
}

#[tauri::command]
pub async fn collab_send_awareness(
    app: AppHandle,
    engine: State<'_, CollabEngine>,
    vault_path: String,
    rel_path: String,
    share_id: String,
    update_b64: String,
) -> Result<(), String> {
    rn_core::collab::collab_send_awareness(collab_host(&app), &engine, vault_path, rel_path, share_id, update_b64).await
}

#[tauri::command]
pub async fn collab_send_live_preview(
    app: AppHandle,
    engine: State<'_, CollabEngine>,
    vault_path: String,
    rel_path: String,
    share_id: String,
    payload_json: String,
) -> Result<(), String> {
    rn_core::collab::collab_send_live_preview(collab_host(&app), &engine, vault_path, rel_path, share_id, payload_json).await
}

#[tauri::command]
pub async fn collab_send_db_cursor(
    app: AppHandle,
    engine: State<'_, CollabEngine>,
    vault_path: String,
    rel_path: String,
    table_id: String,
    row_id: Option<String>,
    column_id: Option<String>,
    seq: Option<u64>,
) -> Result<(), String> {
    rn_core::collab::collab_send_db_cursor(collab_host(&app), &engine, vault_path, rel_path, table_id, row_id, column_id, seq).await
}

#[tauri::command]
pub async fn collab_sync_now(
    app: AppHandle,
    engine: State<'_, CollabEngine>,
    vault_path: String,
    share_id: String,
) -> Result<CollabSyncResult, String> {
    rn_core::collab::collab_sync_now(collab_host(&app), &engine, vault_path, share_id).await
}

#[tauri::command]
pub async fn collab_debug_stats(engine: State<'_, CollabEngine>) -> Result<JsonValue, String> {
    rn_core::collab::collab_debug_stats(&engine).await
}

#[tauri::command]
pub async fn collab_push_share_to_peer(
    app: AppHandle,
    engine: State<'_, CollabEngine>,
    vault_path: String,
    share_id: String,
    peer_node_id: String,
    device_name: Option<String>,
    avatar_id: Option<String>,
) -> Result<CollabStateResponse, String> {
    rn_core::collab::collab_push_share_to_peer(collab_host(&app), &engine, vault_path, share_id, peer_node_id, device_name, avatar_id).await
}

#[tauri::command]
pub async fn collab_respond_share_offer(
    app: AppHandle,
    engine: State<'_, CollabEngine>,
    vault_path: String,
    offer_id: String,
    accept: bool,
    local_path: Option<String>,
    supersede_share_ids: Option<Vec<String>>,
) -> Result<CollabStateResponse, String> {
    rn_core::collab::collab_respond_share_offer(collab_host(&app), &engine, vault_path, offer_id, accept, local_path, supersede_share_ids).await
}

#[tauri::command]
pub async fn collab_replace_peer_id(
    app: AppHandle,
    engine: State<'_, CollabEngine>,
    vault_path: String,
    share_id: String,
    old_node_id: String,
    new_node_id: String,
    new_name: Option<String>,
) -> Result<CollabStateResponse, String> {
    let resp = rn_core::collab::collab_replace_peer_id(
        collab_host(&app),
        &engine,
        vault_path.clone(),
        share_id,
        old_node_id,
        new_node_id,
        new_name,
    )
    .await?;
    if let Ok(host) = open_sync_v2_host(&app, &vault_path).await {
        host.refresh_peer_access_from_collab();
        schedule_v2_sync_after(&app, 100, false, "peer_id_replaced");
    }
    Ok(resp)
}

#[tauri::command]
pub async fn collab_remove_trusted_device(
    app: AppHandle,
    engine: State<'_, CollabEngine>,
    vault_path: String,
    peer_node_id: String,
) -> Result<CollabStateResponse, String> {
    rn_core::collab::collab_remove_trusted_device(collab_host(&app), &engine, vault_path, peer_node_id).await
}

#[tauri::command]
pub async fn collab_respond_delete_notice(
    app: AppHandle,
    engine: State<'_, CollabEngine>,
    vault_path: String,
    notice_id: String,
    accept: bool,
) -> Result<CollabStateResponse, String> {
    rn_core::collab::collab_respond_delete_notice(collab_host(&app), &engine, vault_path, notice_id, accept).await
}

#[tauri::command]
pub async fn collab_restore_rejected_delete(
    app: AppHandle,
    engine: State<'_, CollabEngine>,
    vault_path: String,
    share_id: String,
    rel_path: String,
) -> Result<CollabStateResponse, String> {
    rn_core::collab::collab_restore_rejected_delete(collab_host(&app), &engine, vault_path, share_id, rel_path).await
}

#[tauri::command]
pub async fn collab_dismiss_rejected_delete(
    app: AppHandle,
    engine: State<'_, CollabEngine>,
    vault_path: String,
    share_id: String,
    rel_path: String,
) -> Result<CollabStateResponse, String> {
    rn_core::collab::collab_dismiss_rejected_delete(collab_host(&app), &engine, vault_path, share_id, rel_path).await
}

// ---- databases ----

#[tauri::command]
pub fn db_create(
    app: AppHandle,
    pool: State<'_, DatabasePool>,
    path: String,
    node_id: String,
) -> Result<String, String> {
    let id = rn_core::database::db_create(&pool, path, node_id)?;
    schedule_v2_sync_after(&app, 150, true, "db_created");
    Ok(id)
}

#[tauri::command]
pub fn db_open(pool: State<'_, DatabasePool>, path: String, node_id: String) -> Result<JsonValue, String> {
    rn_sync::debug_log::log("cmd", format!("db_open path={path}"));
    rn_core::database::db_open(&pool, path, node_id)
}

#[tauri::command]
pub fn db_add_table(
    app: AppHandle,
    pool: State<'_, DatabasePool>,
    path: String,
    node_id: String,
    name: String,
    columns: Vec<Map<String, JsonValue>>,
    dedup_mode: Option<String>,
) -> Result<String, String> {
    let hooks = sync_hooks(&app);
    let id = rn_core::database::db_add_table(Some(&hooks), &pool, path, node_id, name, columns, dedup_mode)?;
    notify_db_v2_mutated(&app);
    Ok(id)
}

#[tauri::command]
pub fn db_add_column(
    app: AppHandle,
    pool: State<'_, DatabasePool>,
    path: String,
    node_id: String,
    table: String,
    name: String,
    kind: Option<String>,
    target_table: Option<String>,
    target_column: Option<String>,
) -> Result<String, String> {
    let hooks = sync_hooks(&app);
    let id = rn_core::database::db_add_column(Some(&hooks), &pool, path, node_id, table, name, kind, target_table, target_column)?;
    notify_db_v2_mutated(&app);
    Ok(id)
}

#[tauri::command]
pub fn db_rename_table(
    app: AppHandle,
    pool: State<'_, DatabasePool>,
    path: String,
    node_id: String,
    table: String,
    new_name: String,
) -> Result<(), String> {
    let hooks = sync_hooks(&app);
    rn_core::database::db_rename_table(Some(&hooks), &pool, path, node_id, table, new_name)?;
    notify_db_v2_mutated(&app);
    Ok(())
}

#[tauri::command]
pub fn db_drop_table(
    app: AppHandle,
    pool: State<'_, DatabasePool>,
    path: String,
    node_id: String,
    table: String,
) -> Result<(), String> {
    let hooks = sync_hooks(&app);
    rn_core::database::db_drop_table(Some(&hooks), &pool, path, node_id, table)?;
    notify_db_v2_mutated(&app);
    Ok(())
}

#[tauri::command]
pub fn db_rename_column(
    app: AppHandle,
    pool: State<'_, DatabasePool>,
    path: String,
    node_id: String,
    table: String,
    column: String,
    new_name: String,
) -> Result<(), String> {
    let hooks = sync_hooks(&app);
    rn_core::database::db_rename_column(Some(&hooks), &pool, path, node_id, table, column, new_name)?;
    notify_db_v2_mutated(&app);
    Ok(())
}

#[tauri::command]
pub fn db_drop_column(
    app: AppHandle,
    pool: State<'_, DatabasePool>,
    path: String,
    node_id: String,
    table: String,
    column: String,
) -> Result<(), String> {
    let hooks = sync_hooks(&app);
    rn_core::database::db_drop_column(Some(&hooks), &pool, path, node_id, table, column)?;
    notify_db_v2_mutated(&app);
    Ok(())
}

#[tauri::command]
pub fn db_set_column_indexed(
    app: AppHandle,
    pool: State<'_, DatabasePool>,
    path: String,
    node_id: String,
    table: String,
    column: String,
    indexed: bool,
) -> Result<(), String> {
    let hooks = sync_hooks(&app);
    rn_core::database::db_set_column_indexed(Some(&hooks), &pool, path, node_id, table, column, indexed)?;
    notify_db_v2_mutated(&app);
    Ok(())
}

fn notify_db_v2_mutated(app: &AppHandle) {
    schedule_v2_sync_after(app, 25, false, "db_mutated");
}

#[tauri::command]
pub fn db_insert_row(
    app: AppHandle,
    pool: State<'_, DatabasePool>,
    path: String,
    node_id: String,
    table: String,
    values: std::collections::BTreeMap<String, JsonValue>,
) -> Result<String, String> {
    let hooks = sync_hooks(&app);
    let res = rn_core::database::db_insert_row(Some(&hooks), &pool, path, node_id, table, values)?;
    notify_db_v2_mutated(&app);
    Ok(res)
}

#[tauri::command]
pub fn db_update_cells(
    app: AppHandle,
    pool: State<'_, DatabasePool>,
    path: String,
    node_id: String,
    table: String,
    row_id: String,
    values: std::collections::BTreeMap<String, JsonValue>,
) -> Result<(), String> {
    let hooks = sync_hooks(&app);
    rn_core::database::db_update_cells(Some(&hooks), &pool, path, node_id, table, row_id, values)?;
    notify_db_v2_mutated(&app);
    Ok(())
}

#[tauri::command]
pub fn db_delete_row(
    app: AppHandle,
    pool: State<'_, DatabasePool>,
    path: String,
    node_id: String,
    table: String,
    row_id: String,
) -> Result<(), String> {
    let hooks = sync_hooks(&app);
    rn_core::database::db_delete_row(Some(&hooks), &pool, path, node_id, table, row_id)?;
    notify_db_v2_mutated(&app);
    Ok(())
}

#[tauri::command]
pub fn db_restore_row(
    app: AppHandle,
    pool: State<'_, DatabasePool>,
    path: String,
    node_id: String,
    table: String,
    row_id: String,
) -> Result<(), String> {
    let hooks = sync_hooks(&app);
    rn_core::database::db_restore_row(Some(&hooks), &pool, path, node_id, table, row_id)?;
    notify_db_v2_mutated(&app);
    Ok(())
}

#[tauri::command]
pub fn db_dump_hash(pool: State<'_, DatabasePool>, path: String, node_id: String) -> Result<String, String> {
    rn_core::database::db_dump_hash(&pool, path, node_id)
}

#[tauri::command]
pub fn db_query(
    pool: State<'_, DatabasePool>,
    path: String,
    node_id: String,
    sql: String,
    params: Option<Vec<JsonValue>>,
) -> Result<QueryResult, String> {
    rn_core::database::db_query(&pool, path, node_id, sql, params)
}

#[tauri::command]
pub fn db_exec(
    app: AppHandle,
    pool: State<'_, DatabasePool>,
    path: String,
    node_id: String,
    sql: String,
    params: Option<Vec<JsonValue>>,
) -> Result<ExecResult, String> {
    let hooks = sync_hooks(&app);
    let res = rn_core::database::db_exec(Some(&hooks), &pool, path, node_id, sql, params)?;
    notify_db_v2_mutated(&app);
    Ok(res)
}

#[tauri::command]
pub fn db_list_rows(
    pool: State<'_, DatabasePool>,
    path: String,
    node_id: String,
    table: String,
    limit: Option<usize>,
    after: Option<String>,
) -> Result<RowsPage, String> {
    rn_core::database::db_list_rows(&pool, path, node_id, table, limit, after)
}

#[tauri::command]
pub fn vault_query(
    tables: Vec<rn_core::database::TempTableInput>,
    sql: String,
    params: Option<Vec<JsonValue>>,
) -> Result<QueryResult, String> {
    rn_core::database::vault_query(tables, sql, params)
}

// ---- plugin-local databases ----

#[tauri::command]
pub fn plugin_local_db_query(
    pool: State<'_, Arc<PluginDbPool>>,
    vault_path: String,
    plugin_id: String,
    db_name: Option<String>,
    sql: String,
    params: Option<Vec<JsonValue>>,
) -> Result<rn_core::plugin_db::PluginDbQueryResult, String> {
    rn_core::plugin_db::plugin_local_db_query(&*pool, vault_path, plugin_id, db_name, sql, params)
}

#[tauri::command]
pub fn plugin_local_db_exec(
    pool: State<'_, Arc<PluginDbPool>>,
    vault_path: String,
    plugin_id: String,
    db_name: Option<String>,
    sql: String,
    params: Option<Vec<JsonValue>>,
) -> Result<rn_core::plugin_db::PluginDbExecResult, String> {
    rn_core::plugin_db::plugin_local_db_exec(&*pool, vault_path, plugin_id, db_name, sql, params)
}

#[tauri::command]
pub fn plugin_local_db_batch(
    pool: State<'_, Arc<PluginDbPool>>,
    vault_path: String,
    plugin_id: String,
    db_name: Option<String>,
    sql: String,
) -> Result<(), String> {
    rn_core::plugin_db::plugin_local_db_batch(&*pool, vault_path, plugin_id, db_name, sql)
}

// ---- misc ----

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileMetadata {
    name: String,
    rel_path: String,
    abs_path: String,
    is_dir: bool,
    size_bytes: u64,
    modified_ms: Option<u64>,
    created_ms: Option<u64>,
    readonly: bool,
    child_count: Option<usize>,
    share_id: Option<String>,
    owner_node_id: Option<String>,
    peer_count: Option<usize>,
    last_synced_hash: Option<String>,
}

#[tauri::command]
pub fn get_file_metadata(vault_path: String, rel_path: String) -> Result<FileMetadata, String> {
    let abs = std::path::Path::new(&vault_path).join(&rel_path);
    let meta = std::fs::metadata(&abs).map_err(|e| e.to_string())?;
    let name = abs
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(&rel_path)
        .to_string();
    let to_ms = |r: std::io::Result<std::time::SystemTime>| -> Option<u64> {
        r.ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as u64)
    };
    let is_dir = meta.is_dir();
    let child_count = if is_dir {
        std::fs::read_dir(&abs).ok().map(|it| it.count())
    } else {
        None
    };

    let collab = rn_core::collab::store::load_collab_file(&vault_path).unwrap_or_default();
    let matched_share = collab.shares.iter().find(|s| {
        s.target_path.is_empty()
            || rel_path == s.target_path
            || rel_path.starts_with(&format!("{}/", s.target_path))
    });
    let (share_id, owner_node_id, peer_count, last_synced_hash) = if let Some(s) = matched_share {
        (
            Some(s.id.clone()),
            Some(s.owner_node_id.clone()),
            Some(s.peers.len()),
            None,
        )
    } else {
        (None, None, None, None)
    };

    Ok(FileMetadata {
        name,
        rel_path,
        abs_path: abs.to_string_lossy().to_string(),
        is_dir,
        size_bytes: meta.len(),
        modified_ms: to_ms(meta.modified()),
        created_ms: to_ms(meta.created()),
        readonly: meta.permissions().readonly(),
        child_count,
        share_id,
        owner_node_id,
        peer_count,
        last_synced_hash,
    })
}

#[tauri::command]
pub fn open_folder(app: AppHandle, path: String) -> Result<(), String> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        app.opener()
            .open_path(path, None::<&str>)
            .map_err(|e| e.to_string())
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        let _ = (app, path);
        Ok(())
    }
}

#[tauri::command]
pub fn toggle_devtools(window: tauri::WebviewWindow) {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        if window.is_devtools_open() {
            window.close_devtools();
        } else {
            window.open_devtools();
        }
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        let _ = window;
    }
}

// ---- embedded daemon API server (Settings > Developer options) ----

pub struct EmbeddedRunning {
    handle: rn_daemon::EmbeddedHandle,
    _lock: rn_daemon::DataDirLock,
    bind: String,
}

#[derive(Default)]
struct EmbeddedInner {
    running: Option<EmbeddedRunning>,
    last_error: Option<String>,
}

#[derive(Default)]
pub struct EmbeddedDaemon {
    inner: Mutex<EmbeddedInner>,
}

impl EmbeddedDaemon {
    fn lock_inner(&self) -> std::sync::MutexGuard<'_, EmbeddedInner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeveloperStatus {
    pub enabled: bool,
    pub running: bool,
    pub bind: String,
    pub actual_bind: Option<String>,
    pub error: Option<String>,
    pub has_password: bool,
}

fn log_capacity() -> usize {
    std::env::var("RN_DAEMON_LOG_CAPACITY")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(rn_daemon::DEFAULT_CAPACITY)
}

struct EmbeddedVaultSink {
    app: AppHandle,
    events: rn_daemon::EventBus,
    hooks: SyncHooks,
    logs: Arc<rn_daemon::LogStore>,
}

impl VaultEventSink for EmbeddedVaultSink {
    fn emit(&self, event: &str, payload: JsonValue) {
        rn_daemon::record_event(&self.logs, event, &payload);
        let _ = self.app.emit(event, payload.clone());
        let _ = self.events.send((event.to_string(), payload));
    }

    fn on_external_change(&self, vault_path: &str, _paths: &[String]) {
        rn_core::collab::notify_fs_change(&self.hooks.engine, &self.hooks.host, vault_path);
    }
}

fn developer_status(app: &AppHandle) -> DeveloperStatus {
    let paths = app_paths(app);
    let cfg = load_config(&paths).unwrap_or_default();
    let emb = app.state::<EmbeddedDaemon>();
    let mut inner = emb.lock_inner();
    let running = match &inner.running {
        Some(r) if r.handle.is_running() => Some(r.bind.clone()),
        _ => {
            inner.running = None;
            None
        }
    };
    DeveloperStatus {
        enabled: cfg.developer.api_enabled,
        running: running.is_some(),
        bind: cfg.developer.api_bind.clone(),
        actual_bind: running,
        error: inner.last_error.clone(),
        has_password: rn_daemon::AuthStore::load(&paths.data_dir)
            .map(|a| a.has_password())
            .unwrap_or(false),
    }
}

async fn start_embedded_server(app: &AppHandle) -> Result<(), String> {
    let paths = app_paths(app);
    let cfg = load_config(&paths)?;
    let bind_str = cfg.developer.api_bind.clone();
    let bind: SocketAddr = bind_str
        .parse()
        .map_err(|e| format!("invalid bind address '{bind_str}': {e}"))?;

    {
        let emb = app.state::<EmbeddedDaemon>();
        let inner = emb.lock_inner();
        if let Some(r) = &inner.running {
            if r.handle.is_running() && r.bind == bind.to_string() {
                return Ok(());
            }
        }
    }

    let lock = rn_daemon::DataDirLock::acquire(&paths.data_dir)?;
    let logs = Arc::new(rn_daemon::LogStore::new(log_capacity()));
    let (events_tx, _) = tokio::sync::broadcast::channel::<(String, JsonValue)>(1024);
    let db_pool = db_pool_of(app);
    let host: Arc<dyn CollabHost> = Arc::new(LocalCollabHost::new(
        paths.data_dir.clone(),
        Arc::new({
            let app_c = app.clone();
            let tx = events_tx.clone();
            let logs_c = logs.clone();
            move |event: &str, payload: JsonValue| {
                rn_daemon::record_event(&logs_c, event, &payload);
                handle_bg_event(&app_c, event, &payload);
                let _ = app_c.emit(event, payload.clone());
                let _ = tx.send((event.to_string(), payload));
            }
        }),
        Some(db_pool.clone()),
    ));
    let engine = engine_of(app);
    let hooks = SyncHooks::new(engine.clone(), host);
    let sink: Arc<dyn VaultEventSink> = Arc::new(EmbeddedVaultSink {
        app: app.clone(),
        events: events_tx.clone(),
        hooks: hooks.clone(),
        logs: logs.clone(),
    });
    let index_sink: Option<IndexEventSink> = {
        let app_c = app.clone();
        let tx = events_tx.clone();
        let logs_c = logs.clone();
        Some(Arc::new(move |event: &str, status: TagIndexStatus| {
            let payload = serde_json::to_value(&status).unwrap_or(JsonValue::Null);
            rn_daemon::record_event(&logs_c, event, &payload);
            let _ = app_c.emit(event, payload.clone());
            let _ = tx.send((event.to_string(), payload));
        }))
    };
    let auth = Arc::new(rn_daemon::AuthStore::load(&paths.data_dir)?);
    let state = rn_daemon::DaemonState {
        paths: paths.clone(),
        hooks,
        db_pool,
        plugin_pool: plugin_pool_of(app),
        engine,
        sync_v2: rn_daemon::SyncV2Registry::clone(&*app.state::<rn_daemon::SyncV2Registry>()),
        watcher: watcher_of(app),
        sink,
        index_sink,
        auth,
        events: events_tx,
        limiter: Arc::new(rn_daemon::RateLimiter::default()),
        logs: logs.clone(),
        metrics: Arc::new(rn_daemon::Metrics::default()),
        started_at_ms: rn_daemon::now_ms(),
        bind: bind_str.clone(),
    };

    match rn_daemon::start_embedded(state, bind).await {
        Ok(handle) => {
            let actual = handle.addr().to_string();
            logs.info("daemon", format!("embedded API server listening on {actual}"));
            let emb = app.state::<EmbeddedDaemon>();
            let mut inner = emb.lock_inner();
            inner.running = Some(EmbeddedRunning {
                handle,
                _lock: lock,
                bind: actual,
            });
            inner.last_error = None;
            Ok(())
        }
        Err(e) => {
            let emb = app.state::<EmbeddedDaemon>();
            emb.lock_inner().last_error = Some(e.clone());
            logs.error("daemon", format!("embedded API server failed to start: {e}"));
            Err(e)
        }
    }
}

async fn stop_embedded_server(app: &AppHandle) {
    let running = {
        let emb = app.state::<EmbeddedDaemon>();
        emb.lock_inner().running.take()
    };
    if let Some(r) = running {
        let EmbeddedRunning { handle, .. } = r;
        handle.shutdown().await;
    }
}

pub(crate) async fn maybe_autostart(app: &AppHandle) {
    let paths = app_paths(app);
    let Ok(cfg) = load_config(&paths) else { return };
    engine_of(app)
        .set_sync_schedule(rn_core::collab::scheduler::SyncSchedule::from_developer_config(
            &cfg.developer,
        ))
        .await;
    if cfg.developer.bg_service_enabled {
        // Register the Android foreground service preference so MainActivity.onStop starts
        // it when the user actually backgrounds the app. Never force `background_mode = true`
        // at launch while the UI is in the foreground.
        let _ = crate::android_bg::start(app, &bg_summary_text(&cfg.developer)).await;
    }

    let mut vaults_to_open: Vec<String> = Vec::new();
    let mut seen_vaults: std::collections::HashSet<std::path::PathBuf> =
        std::collections::HashSet::new();
    let mut add_vault = |raw: &str| {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return;
        }
        let pb = std::path::PathBuf::from(trimmed);
        if !pb.exists() {
            return;
        }
        let canon = std::fs::canonicalize(&pb).unwrap_or(pb);
        if seen_vaults.insert(canon.clone()) {
            vaults_to_open.push(canon.to_string_lossy().to_string());
        }
    };
    if let Some(vp) = &cfg.active_vault_path {
        add_vault(vp);
    }
    if cfg.developer.bg_service_enabled {
        for rv in &cfg.recent_vaults {
            add_vault(&rv.path);
        }
    }
    if !vaults_to_open.is_empty() {
        let app2 = app.clone();
        tauri::async_runtime::spawn(async move {
            for vp in vaults_to_open {
                if let Err(e) = open_sync_v2_host(&app2, &vp).await {
                    eprintln!("riddlenote: sync v2 autostart failed for {vp}: {e}");
                }
            }
            // Lightweight peer catch-up on startup without triggering a redundant full-vault scan.
            let _ = run_sync_v2_pass(&app2, false, true).await;
        });
    }
    if cfg.developer.api_enabled {
        if let Err(e) = start_embedded_server(app).await {
            eprintln!("riddlenote: embedded API server autostart failed: {e}");
        }
    }
}

#[tauri::command]
pub fn developer_get_status(app: AppHandle) -> DeveloperStatus {
    developer_status(&app)
}

#[tauri::command]
pub async fn developer_set_enabled(
    app: AppHandle,
    enabled: bool,
    bind: Option<String>,
) -> Result<DeveloperStatus, String> {
    {
        let paths = app_paths(&app);
        let mut cfg = load_config(&paths)?;
        cfg.developer.api_enabled = enabled;
        if let Some(b) = bind.filter(|s| !s.trim().is_empty()) {
            cfg.developer.api_bind = b;
        }
        save_config(&paths, &cfg)?;
    }
    if enabled {
        let _ = start_embedded_server(&app).await;
    } else {
        stop_embedded_server(&app).await;
    }
    Ok(developer_status(&app))
}

// ---- Android background sync (schedule + foreground service) ----

fn bg_window_secs(dev: &DeveloperConfig) -> u64 {
    match dev.bg_mode.as_str() {
        "scheduled" => (dev.bg_window_duration_mins.max(1) as u64) * 60,
        "periodic" => (dev.bg_periodic_window_mins.max(1) as u64) * 60,
        _ => 60,
    }
}

fn bg_summary_text(dev: &DeveloperConfig) -> String {
    match dev.bg_mode.as_str() {
        "scheduled" => format!(
            "Daily sync window · {} min",
            dev.bg_window_duration_mins.max(1)
        ),
        "periodic" => format!(
            "Sync every {} min · {} min window",
            dev.bg_periodic_interval_mins.max(1),
            dev.bg_periodic_window_mins.max(1)
        ),
        _ => "Background sync always on".to_string(),
    }
}

/// Forward rn-core scheduler events to the Android service: wake lock +
/// alarm for the next window. No-op off Android (plugin stubs).
fn handle_bg_event(app: &AppHandle, event: &str, payload: &JsonValue) {
    match event {
        "bg-window-start" => {
            let app2 = app.clone();
            tauri::async_runtime::spawn(async move {
                let secs = load_config(&app_paths(&app2))
                    .map(|c| bg_window_secs(&c.developer))
                    .unwrap_or(60);
                crate::android_bg::wake(&app2, secs + 30).await;
                engine_of(&app2).handle_network_or_foreground_resume().await;
                app2.state::<rn_daemon::SyncV2Registry>().evict_all_connections().await;
                clear_all_offline_peer_backoffs();
                let _ = run_sync_v2_window(&app2).await;
            });
        }
        "collab-peer-reconnected" => {
            let mut cleared_any = false;
            if let Some(arr) = payload.get("peers").and_then(|v| v.as_array()) {
                for item in arr {
                    if let Some(pid) = item.as_str() {
                        mark_peer_sync_reachable(pid);
                        cleared_any = true;
                    }
                }
            }
            if let Some(pid) = payload.get("peerId").and_then(|v| v.as_str()) {
                mark_peer_sync_reachable(pid);
                cleared_any = true;
            }
            if !cleared_any {
                clear_all_offline_peer_backoffs();
            }
            schedule_v2_sync_after(app, 200, false, "peer_reconnected");
        }
        "bg-window-end" => {
            let app2 = app.clone();
            tauri::async_runtime::spawn(async move {
                crate::android_bg::release_wake(&app2).await;
            });
        }
        "bg-next-wake" => {
            if let Some(at) = payload.get("at").and_then(|v| v.as_u64()) {
                let app2 = app.clone();
                tauri::async_runtime::spawn(async move {
                    crate::android_bg::schedule_wake(&app2, at * 1000).await;
                });
            }
        }
        "collab-notification" => {
            let title = payload
                .get("title")
                .and_then(|v| v.as_str())
                .unwrap_or("RiddleNote")
                .to_string();
            let body = payload
                .get("body")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let app2 = app.clone();
            tauri::async_runtime::spawn(async move {
                #[cfg(target_os = "android")]
                {
                    crate::android_bg::notify_request(&app2, &title, &body).await;
                }
                #[cfg(not(target_os = "android"))]
                {
                    use tauri_plugin_notification::NotificationExt;
                    let _ = app2.notification().builder().title(title).body(body).show();
                }
            });
        }
        _ => {}
    }
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackgroundSyncStatus {
    pub mode: String,
    pub window_start_utc_mins: u32,
    pub window_duration_mins: u32,
    pub periodic_interval_mins: u32,
    pub periodic_window_mins: u32,
    pub service_enabled: bool,
    pub service_running: bool,
    pub notification_permission: bool,
    pub notification_permission_status: String,
}

async fn bg_status(app: &AppHandle, cfg: &AppConfig) -> BackgroundSyncStatus {
    let notif = crate::android_bg::notification_permission_info(app).await;
    BackgroundSyncStatus {
        mode: cfg.developer.bg_mode.clone(),
        window_start_utc_mins: cfg.developer.bg_window_start_utc_mins,
        window_duration_mins: cfg.developer.bg_window_duration_mins,
        periodic_interval_mins: cfg.developer.bg_periodic_interval_mins,
        periodic_window_mins: cfg.developer.bg_periodic_window_mins,
        service_enabled: cfg.developer.bg_service_enabled,
        service_running: crate::android_bg::is_running(app).await,
        notification_permission: notif.granted,
        notification_permission_status: notif.status,
    }
}

#[tauri::command]
pub async fn developer_get_background_sync(
    app: AppHandle,
) -> Result<BackgroundSyncStatus, String> {
    let paths = app_paths(&app);
    let cfg = load_config(&paths)?;
    Ok(bg_status(&app, &cfg).await)
}

#[tauri::command]
pub async fn developer_set_background_sync(
    app: AppHandle,
    mode: String,
    window_start_utc_mins: u32,
    window_duration_mins: u32,
    periodic_interval_mins: u32,
    periodic_window_mins: u32,
    service_enabled: bool,
) -> Result<BackgroundSyncStatus, String> {
    let paths = app_paths(&app);
    let mut cfg = load_config(&paths)?;
    cfg.developer.bg_mode = mode.clone();
    cfg.developer.bg_window_start_utc_mins = window_start_utc_mins % 1440;
    cfg.developer.bg_window_duration_mins = window_duration_mins.max(1);
    cfg.developer.bg_periodic_interval_mins = periodic_interval_mins.max(1);
    cfg.developer.bg_periodic_window_mins = periodic_window_mins.max(1);
    cfg.developer.bg_service_enabled = service_enabled;
    save_config(&paths, &cfg)?;

    engine_of(&app)
        .set_sync_schedule(rn_core::collab::scheduler::SyncSchedule::from_developer_config(
            &cfg.developer,
        ))
        .await;

    // Background mode tracks actual foreground/background lifecycle, not this preference.
    if service_enabled {
        // Explicit user action from Settings: asking for the notification
        // permission here is appropriate (the UI explains it first).
        // Autostart on app launch deliberately does NOT do this.
        let _ = crate::android_bg::android_bg_request_notification_permission(app.clone()).await;
        let _ = crate::android_bg::start(&app, &bg_summary_text(&cfg.developer)).await;
        let app2 = app.clone();
        let all_vaults: Vec<String> = cfg
            .active_vault_path
            .iter()
            .cloned()
            .chain(cfg.recent_vaults.iter().map(|rv| rv.path.clone()))
            .collect();
        tauri::async_runtime::spawn(async move {
            for vp in all_vaults {
                if std::path::Path::new(&vp).exists() {
                    let _ = open_sync_v2_host(&app2, &vp).await;
                }
            }
        });
    } else {
        let _ = crate::android_bg::stop(&app).await;
    }
    Ok(bg_status(&app, &cfg).await)
}

// ---- sync v2 (rn-sync: riddlenote/sync/2) ----

/// Open or retrieve the active `LiveVaultHost` attached to `CollabEngine`'s single shared
/// `iroh_secret.key` Endpoint & Router, disable competing legacy `iroh-docs` file writes,
/// and wire `.rdb` reload notifications to the frontend.
fn open_sync_v2_host<'a>(
    app: &'a AppHandle,
    vault_path: &'a str,
) -> std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<Arc<rn_daemon::LiveVaultHost>, String>> + Send + 'a>,
> {
    Box::pin(async move {
    let collab_engine = engine_of(app);
    let shared_ep = collab_engine.shared_endpoint(&collab_host(app)).await.ok();
    let registry = app.state::<rn_daemon::SyncV2Registry>();
    if let Some(ep) = shared_ep.clone() {
        registry.set_shared_endpoint(ep).await;
    }
    let data_dir = app_paths(app).data_dir;
    let host = registry
        .open_or_get_with_endpoint(
            &data_dir,
            std::path::Path::new(vault_path),
            db_pool_of(app),
            shared_ep,
        )
        .await?;
    collab_engine.register_vault(vault_path).await;
    collab_engine.register_sync_v2_handler(registry.accept_connection_fn());
    let app_for_trigger = app.clone();
    collab_engine.register_sync_v2_trigger(Arc::new(move |vp: String, _share_id: String, do_rescan: bool| {
        let app_c = app_for_trigger.clone();
        Box::pin(async move {
            if do_rescan {
                let reg = app_c.state::<rn_daemon::SyncV2Registry>();
                reg.evict_all_connections().await;
                clear_all_offline_peer_backoffs();
            }
            let val = run_sync_v2_pass_for_vault(&app_c, vp, do_rescan, do_rescan, true).await?;
            let peers_contacted = val
                .get("syncedPeers")
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as usize;
            let errors = val
                .get("errors")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|e| e.as_str().map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_default();
            Ok(rn_core::collab::CollabSyncResult {
                updated_files: Vec::new(),
                merged_files: Vec::new(),
                pushed_files: Vec::new(),
                conflict_files: Vec::new(),
                peers_contacted,
                errors,
            })
        })
    }));
    let app_for_db = app.clone();
    let vp_for_db = vault_path.to_string();
    host.node.set_on_db_applied(Arc::new(move |rel_path: &str| {
        let _ = app_for_db.emit(
            "db-synced",
            serde_json::json!({
                "vaultPath": vp_for_db,
                "relPath": rel_path,
            }),
        );
    }));
    let app_for_files = app.clone();
    let vp_for_files = vault_path.trim_end_matches('/').to_string();
    let vp_raw_for_files = vault_path.to_string();
    host.node.set_on_files_applied(Arc::new(move |rel_paths: Vec<String>| {
        let abs_paths: Vec<String> = rel_paths
            .iter()
            .map(|r| format!("{vp_for_files}/{r}"))
            .collect();
        let _ = app_for_files.emit("vault-fs-changed", abs_paths);
        // Bridge durable sync/2 updates into any open live collab yrs::Doc (idempotent;
        // zero-op when disk already matches live doc, merges offline peer edits cleanly).
        let app_c = app_for_files.clone();
        let vp_c = vp_raw_for_files.clone();
        tauri::async_runtime::spawn(async move {
            let eng = engine_of(&app_c);
            let ch = collab_host(&app_c);
            for rel in rel_paths {
                let _ = eng.reconcile_synced_file(&ch, &vp_c, &rel).await;
            }
        });
    }));
    let app_for_peer = app.clone();
    let vp_for_peer = vault_path.to_string();
    host.node.set_on_peer_activity(Arc::new(move |peer_id: &str| {
        mark_peer_sync_reachable(peer_id);
        let app_c = app_for_peer.clone();
        let vp_c = vp_for_peer.clone();
        let pid = peer_id.to_string();
        tauri::async_runtime::spawn(async move {
            let eng = engine_of(&app_c);
            let ch = collab_host(&app_c);
            eng.mark_peer_online(&ch, Some(&vp_c), &pid, None).await;
        });
    }));
    let app_for_scan = app.clone();
    host.set_on_local_scan_changed(Arc::new(move || {
        schedule_v2_sync_after(&app_for_scan, 150, false, "watcher_scan_changed");
    }));
    Ok(host)
    })
}

#[tauri::command]
pub async fn sync_v2_status(
    app: AppHandle,
    vault_path: String,
) -> Result<JsonValue, String> {
    let host = open_sync_v2_host(&app, &vault_path).await?;
    host.status_json()
}

#[tauri::command]
pub async fn sync_v2_scan(
    app: AppHandle,
    vault_path: String,
) -> Result<JsonValue, String> {
    let host = open_sync_v2_host(&app, &vault_path).await?;
    let s = host.rescan()?;
    Ok(serde_json::json!({
        "unchanged": s.unchanged,
        "created": s.created,
        "edited": s.edited + s.atomic_saved,
        "moved": s.moved_by_inode + s.moved_by_hash,
        "deleted": s.deleted,
    }))
}

#[tauri::command]
pub async fn sync_v2_ipc(
    app: AppHandle,
    vault_path: String,
    request: rn_sync::ipc::IpcRequest,
) -> Result<rn_sync::ipc::IpcResponse, String> {
    let host = open_sync_v2_host(&app, &vault_path).await?;
    Ok(host.dispatcher.handle(request))
}

/// Event-driven network recovery hook (called on Android `NetworkCallback.onAvailable`,
/// desktop/mobile `online`, or app resume): evicts stale QUIC sockets, clears peer backoffs,
/// and triggers a single rescan + delta catch-up pass across all open vaults (zero polling).
#[tauri::command]
pub async fn sync_v2_network_reconnected(app: AppHandle) -> Result<(), String> {
    engine_of(&app).handle_network_or_foreground_resume().await;
    let reg = app.state::<rn_daemon::SyncV2Registry>();
    reg.evict_all_connections().await;
    clear_all_offline_peer_backoffs();
    schedule_v2_sync_after(&app, 100, true, "network_reconnected");
    Ok(())
}

/// Update `CollabEngine` background mode based on actual app foreground/background lifecycle
/// rather than conflating it with the background-service-enabled preference.
#[tauri::command]
pub async fn collab_set_app_foreground(
    app: AppHandle,
    foreground: bool,
) -> Result<(), String> {
    let eng = engine_of(&app);
    eng.set_background_mode(!foreground);
    if foreground {
        eng.handle_network_or_foreground_resume().await;
        let reg = app.state::<rn_daemon::SyncV2Registry>();
        reg.evict_all_connections().await;
        clear_all_offline_peer_backoffs();
        schedule_v2_sync_after(&app, 150, true, "app_foreground");
    }
    Ok(())
}

#[tauri::command]
pub async fn sync_v2_sync_peer(
    app: AppHandle,
    vault_path: String,
    peer_id: String,
    share_id: Option<String>,
) -> Result<JsonValue, String> {
    let host = open_sync_v2_host(&app, &vault_path).await?;
    let stats = host
        .sync_peer(&peer_id, share_id.as_deref().unwrap_or("default"))
        .await?;
    Ok(serde_json::json!({
        "peerId": stats.peer_id,
        "sentMessages": stats.sent_messages,
        "receivedMessages": stats.received_messages,
        "fetchedBlobs": stats.fetched_blobs,
        "dbOpsApplied": stats.db_ops_applied,
    }))
}

/// Run a full `rn-sync` v2 rescan + peer sync pass for the active vault.
/// Called by Android foreground sync wake windows (`bg-window-start`), app
/// autostart (when background sync is enabled), `.rdb` mutations, and manual frontend triggers.
fn emit_v2_sync_status(
    app: &AppHandle,
    state: &str,
    completed_files: usize,
    total_files: usize,
    message: String,
) {
    let payload = rn_core::collab::SyncStatusPayload {
        state: state.to_string(),
        bytes_per_sec: 0,
        completed_files,
        total_files,
        message: message.clone(),
    };
    let eng = engine_of(app);
    tauri::async_runtime::spawn(async move {
        eng.set_cached_sync_status(payload).await;
    });
    let _ = app.emit(
        "collab-sync-status",
        serde_json::json!({
            "state": state,
            "bytesPerSec": 0,
            "completedFiles": completed_files,
            "totalFiles": total_files,
            "message": message,
        }),
    );
}

pub(crate) async fn run_sync_v2_window(app: &AppHandle) -> Result<JsonValue, String> {
    run_sync_v2_pass(app, true, true).await
}

pub(crate) async fn run_sync_v2_pass(
    app: &AppHandle,
    do_rescan: bool,
    do_gossip: bool,
) -> Result<JsonValue, String> {
    rn_sync::debug_log::log("sync", format!("run_sync_v2_pass start do_rescan={do_rescan}"));
    let paths = app_paths(app);
    let cfg = load_config(&paths)?;
    let mut vault_paths: Vec<String> = Vec::new();
    let mut seen_vaults = std::collections::HashSet::<String>::new();
    if let Some(active) = cfg.active_vault_path.filter(|p| !p.trim().is_empty()) {
        if seen_vaults.insert(active.clone()) {
            vault_paths.push(active);
        }
    }
    // Include all other currently open vaults so watcher events & background wake windows
    // sync secondary/recent vaults too, not only `active_vault_path`.
    let open_hosts = app.state::<rn_daemon::SyncV2Registry>().list_open_vaults().await;
    for h in open_hosts {
        let p = h.vault_root.to_string_lossy().to_string();
        if !p.trim().is_empty() && seen_vaults.insert(p.clone()) {
            vault_paths.push(p);
        }
    }
    if vault_paths.is_empty() {
        return Ok(serde_json::json!({
            "skipped": true,
            "reason": "no_active_vault",
        }));
    }
    let mut primary_result: Option<JsonValue> = None;
    for (idx, vp) in vault_paths.into_iter().enumerate() {
        let res = run_sync_v2_pass_for_vault(app, vp, do_rescan, do_gossip, idx == 0).await;
        if idx == 0 {
            primary_result = Some(res?);
        }
    }
    Ok(primary_result.unwrap_or_else(|| serde_json::json!({ "skipped": true })))
}

async fn run_sync_v2_pass_for_vault(
    app: &AppHandle,
    vault_path: String,
    do_rescan: bool,
    do_gossip: bool,
    emit_ui_status: bool,
) -> Result<JsonValue, String> {
    let _ = emit_ui_status;

    if do_rescan {
        emit_v2_sync_status(app, "indexing", 0, 0, "Indexing vault…".to_string());
    }
    let host = match open_sync_v2_host(app, &vault_path).await {
        Ok(h) => h,
        Err(e) => {
            emit_v2_sync_status(app, "error", 0, 0, format!("Sync init failed: {e}"));
            return Err(e);
        }
    };

    let (total_indexed, changed_files, scan) = if do_rescan {
        let host_for_scan = host.clone();
        let s = match tokio::task::spawn_blocking(move || host_for_scan.rescan())
            .await
            .map_err(|e| format!("Indexing task failed: {e}"))
            .and_then(|r| r)
        {
            Ok(s) => s,
            Err(e) => {
                emit_v2_sync_status(app, "error", 0, 0, format!("Indexing failed: {e}"));
                return Err(e);
            }
        };
        let total = s.unchanged
            + s.created
            + s.edited
            + s.atomic_saved
            + s.moved_by_inode
            + s.moved_by_hash;
        let changed = s.created
            + s.edited
            + s.atomic_saved
            + s.moved_by_inode
            + s.moved_by_hash
            + s.deleted;
        emit_v2_sync_status(
            app,
            "indexing",
            total,
            total,
            format!("Indexing {total} files completed ({changed} changed)"),
        );
        (total, changed, s)
    } else {
        let total = host
            .engine
            .lock()
            .ok()
            .and_then(|eng| eng.db.list_live_entries().ok())
            .map(|v| v.len())
            .unwrap_or(0);
        (total, 0, rn_sync::scanner::ScanSummary::default())
    };

    // Exchange v2 membership gossip on rescan/startup/reconnect passes so hot delta pushes
    // (e.g. live `.rdb` cell edits) don't stall behind sequential gossip timeouts.
    if do_gossip {
        if let Ok(collab_pre) = rn_core::collab::store::load_collab_file(&vault_path) {
            let collab_engine = engine_of(app);
            let ch = collab_host(app);
            let mut any_membership_update = false;
            for share in &collab_pre.shares {
                if let Ok(n) = collab_engine
                    .gossip_share_membership(&ch, &vault_path, &share.id)
                    .await
                {
                    if n > 0 {
                        any_membership_update = true;
                    }
                }
            }
            if any_membership_update {
                host.refresh_peer_access_from_collab();
            }
        }
    }

    // Gather unique `(peer_node_id, share_id)` targets from collab.json.
    let mut targets: Vec<(String, String)> = Vec::new();
    let mut seen = std::collections::HashSet::<(String, String)>::new();
    if let Ok(collab) = rn_core::collab::store::load_collab_file(&vault_path) {
        for share in &collab.shares {
            if !share.owner_node_id.is_empty()
                && share.owner_node_id != host.node_id
                && seen.insert((share.owner_node_id.clone(), share.id.clone()))
            {
                targets.push((share.owner_node_id.clone(), share.id.clone()));
            }
            for peer in &share.peers {
                if !peer.node_id.is_empty()
                    && peer.node_id != host.node_id
                    && seen.insert((peer.node_id.clone(), share.id.clone()))
                {
                    targets.push((peer.node_id.clone(), share.id.clone()));
                }
            }
        }
        if targets.is_empty() {
            for dev in &collab.trusted_devices {
                if !dev.node_id.is_empty()
                    && dev.node_id != host.node_id
                    && seen.insert((dev.node_id.clone(), "default".to_string()))
                {
                    targets.push((dev.node_id.clone(), "default".to_string()));
                }
            }
        }
    }

    let total_peers = targets.len();
    let mut synced_peers = 0usize;
    let mut fetched_blobs = 0usize;
    let mut db_ops_applied = 0usize;
    let mut errors: Vec<String> = Vec::new();
    let mut offline_peers: usize = 0;

    if total_peers > 0 {
        emit_v2_sync_status(
            app,
            "syncing",
            0,
            0,
            format!("Syncing {total_peers} peer(s)…"),
        );
    }
    let is_hot_delta = !do_rescan && !do_gossip;
    let peer_timeout = if is_hot_delta {
        std::time::Duration::from_secs(4)
    } else {
        std::time::Duration::from_secs(12)
    };
    let mut join_set = tokio::task::JoinSet::new();
    for (peer_id, share_id) in targets.iter().cloned() {
        if is_hot_delta && should_skip_hot_dial(&peer_id) {
            offline_peers += 1;
            continue;
        }
        let host_c = host.clone();
        join_set.spawn(async move {
            let short_id: String = peer_id.chars().take(8).collect();
            let res = tokio::time::timeout(
                peer_timeout,
                host_c.sync_peer(&peer_id, &share_id),
            )
            .await;
            (peer_id, short_id, res)
        });
    }
    let mut completed_peers = offline_peers;
    while let Some(joined) = join_set.join_next().await {
        completed_peers += 1;
        match joined {
            Ok((peer_id, _, Ok(Ok(stats)))) => {
                mark_peer_sync_reachable(&peer_id);
                synced_peers += 1;
                fetched_blobs += stats.fetched_blobs;
                db_ops_applied += stats.db_ops_applied;
                emit_v2_sync_status(
                    app,
                    "syncing",
                    completed_peers,
                    total_peers,
                    format!(
                        "Synced {synced_peers}/{total_peers} peers · {fetched_blobs} blobs, {db_ops_applied} db ops"
                    ),
                );
            }
            Ok((peer_id, short_id, Ok(Err(e)))) => {
                if e.contains("timed out") || e.contains("connect failed") {
                    mark_peer_sync_offline(&peer_id);
                    offline_peers += 1;
                } else {
                    errors.push(format!("{short_id}: {e}"));
                }
            }
            Ok((peer_id, _short_id, Err(_))) => {
                mark_peer_sync_offline(&peer_id);
                offline_peers += 1;
            }
            Err(e) => errors.push(format!("sync task error: {e}")),
        }
    }

    if !errors.is_empty() {
        let summary = if synced_peers == 0 {
            format!(
                "Indexed {total_indexed} files · sync error: {}",
                errors[0]
            )
        } else {
            format!(
                "Synced {synced_peers}/{total_peers} peers with {} error(s): {}",
                errors.len(),
                errors[0]
            )
        };
        emit_v2_sync_status(app, "error", synced_peers, total_peers, summary);
    } else {
        let peer_word = if synced_peers == 1 { "peer" } else { "peers" };
        let summary = if total_peers == 0 {
            format!("Indexing {total_indexed} files completed ({changed_files} changed)")
        } else if offline_peers > 0 {
            format!(
                "Indexed {total_indexed} files · synced {synced_peers}/{total_peers} {peer_word} ({offline_peers} offline)"
            )
        } else {
            format!(
                "Indexed {total_indexed} files · synced {synced_peers}/{total_peers} {peer_word}"
            )
        };
        emit_v2_sync_status(app, "synced", total_indexed, total_indexed, summary);
    }

    let payload = serde_json::json!({
        "vaultPath": vault_path,
        "nodeId": host.node_id,
        "totalIndexed": total_indexed,
        "changedFiles": changed_files,
        "syncedPeers": synced_peers,
        "totalPeers": total_peers,
        "fetchedBlobs": fetched_blobs,
        "dbOpsApplied": db_ops_applied,
        "errors": errors,
        "scan": {
            "unchanged": scan.unchanged,
            "created": scan.created,
            "edited": scan.edited + scan.atomic_saved,
            "moved": scan.moved_by_inode + scan.moved_by_hash,
            "deleted": scan.deleted,
        },
    });
    rn_sync::debug_log::log(
        "sync",
        format!(
            "run_sync_v2_pass done indexed={total_indexed} changed={changed_files} peers={synced_peers}/{total_peers} blobs={fetched_blobs} db_ops={db_ops_applied} offline={offline_peers} errs={}",
            errors.len(),
        ),
    );
    let _ = app.emit("sync-v2-window-complete", &payload);
    Ok(payload)
}

#[tauri::command]
pub async fn sync_v2_run_bg_window(app: AppHandle) -> Result<JsonValue, String> {
    run_sync_v2_window(&app).await
}
