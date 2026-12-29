mod android_bg;
mod android_storage;
mod commands;
mod pdf;
mod plugins;
mod status_bar;
mod typst_engine;

use tauri::Manager;
use tauri_plugin_opener::OpenerExt;

fn is_internal_url(webview: &tauri::Webview, url: &tauri::Url) -> bool {
    let scheme = url.scheme();
    if matches!(scheme, "about" | "data" | "blob" | "tauri" | "asset" | "ipc") {
        return true;
    }
    if matches!(
        url.host_str(),
        Some("tauri.localhost") | Some("asset.localhost")
    ) {
        return true;
    }
    if let Ok(current) = webview.url() {
        if current.origin() == url.origin() {
            return true;
        }
    }
    if cfg!(debug_assertions) && scheme == "http" && url.port() == Some(1420) {
        return true;
    }
    false
}

fn external_links_plugin() -> tauri::plugin::TauriPlugin<tauri::Wry> {
    tauri::plugin::Builder::new("external-links")
        .on_navigation(|webview, url| {
            if matches!(url.scheme(), "http" | "https" | "mailto" | "tel")
                && !is_internal_url(webview, url)
            {
                let _ = webview.app_handle().opener().open_url(url.as_str(), None::<&str>);
                return false;
            }
            true
        })
        .build()
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let _ = rustls::crypto::ring::default_provider().install_default();
    tauri::Builder::default()
        .setup(|app| {
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                if let Ok(rt) = tokio::runtime::Handle::try_current() {
                    rn_core::init_runtime(rt);
                }
                // Auto-start the embedded daemon API server if enabled in
                // Settings > Developer options (persisted in app config).
                commands::maybe_autostart(&handle).await;
            });
            Ok(())
        })
        .manage(std::sync::Arc::new(rn_core::vault::VaultWatcher::default()))
        .manage(rn_core::collab::CollabEngine::default())
        .manage(rn_daemon::SyncV2Registry::default())
        .manage(rn_core::database::DatabasePool::default())
        .manage(std::sync::Arc::new(rn_core::plugin_db::PluginDbPool::default()))
        .manage(commands::EmbeddedDaemon::default())
        .plugin(android_storage::init())
        .plugin(android_bg::init())
        .plugin(status_bar::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(external_links_plugin())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_deep_link::init())
        .plugin(tauri_plugin_notification::init())
        .invoke_handler(tauri::generate_handler![
            android_storage::pick_android_directory,
            status_bar::set_status_bar_appearance,
            status_bar::set_system_bars_hidden,
            commands::vault_index_rebuild,
            commands::vault_index_update_file,
            commands::vault_index_remove_file,
            commands::vault_index_query_tags,
            pdf::pdf_info,
            pdf::pdf_render_page,
            pdf::pdf_search,
            pdf::pdf_list_annotations,
            pdf::pdf_add_highlight,
            pdf::pdf_delete_annotation,
            typst_engine::commands::typst_render_svg,
            typst_engine::commands::typst_export_pdf,
            typst_engine::commands::typst_export_svg,
            typst_engine::commands::typst_init_template,
            typst_engine::ide::typst_complete,
            typst_engine::ide::typst_hover,
            typst_engine::ide::typst_definition,
            typst_engine::ide::typst_format,
            commands::get_app_config,
            commands::get_default_vault_parent,
            commands::create_vault,
            commands::open_vault,
            commands::close_vault,
            commands::forget_vault,
            commands::configure_sync_onboarding,
            commands::list_vault_tree,
            commands::list_vault_fonts,
            commands::list_vault_themes,
            commands::list_vault_snippets,
            commands::read_vault_file,
            commands::read_vault_binary_data_url,
            commands::write_vault_file,
            commands::write_vault_binary_file,
            commands::create_vault_entry,
            commands::delete_vault_entry,
            commands::delete_vault_entries,
            commands::rename_vault_entry,
            commands::move_vault_entries,
            commands::copy_external_files,
            commands::import_file_bytes,
            commands::read_vault_settings,
            commands::write_vault_settings,
            commands::collab_get_state,
            commands::collab_save_share,
            commands::collab_delete_share,
            commands::collab_request_join,
            commands::collab_join_status,
            commands::collab_respond_join,
            commands::collab_mount_share,
            commands::collab_set_open_file,
            commands::collab_open_doc,
            commands::collab_send_doc_update,
            commands::collab_ack_disk_saved,
            commands::collab_send_awareness,
            commands::collab_send_live_preview,
            commands::collab_send_db_cursor,
            commands::collab_sync_now,
            commands::collab_debug_stats,
            commands::collab_push_share_to_peer,
            commands::collab_respond_share_offer,
            commands::collab_replace_peer_id,
            commands::collab_remove_trusted_device,
            commands::collab_respond_delete_notice,
            commands::collab_restore_rejected_delete,
            commands::collab_dismiss_rejected_delete,
            commands::sync_v2_status,
            commands::sync_v2_scan,
            commands::sync_v2_ipc,
            commands::sync_v2_sync_peer,
            commands::sync_v2_network_reconnected,
            commands::collab_set_app_foreground,
            commands::sync_v2_run_bg_window,
            commands::db_create,
            commands::db_open,
            commands::db_add_table,
            commands::db_add_column,
            commands::db_rename_table,
            commands::db_drop_table,
            commands::db_rename_column,
            commands::db_drop_column,
            commands::db_set_column_indexed,
            commands::db_insert_row,
            commands::db_update_cells,
            commands::db_delete_row,
            commands::db_restore_row,
            commands::db_dump_hash,
            commands::db_query,
            commands::db_exec,
            commands::db_list_rows,
            commands::vault_query,
            commands::plugin_local_db_query,
            commands::plugin_local_db_exec,
            commands::plugin_local_db_batch,
            plugins::list_plugin_manifests,
            plugins::import_plugin_folder,
            plugins::read_plugin_file,
            plugins::remove_plugin_folder,
            commands::developer_get_status,
            commands::developer_set_enabled,
            commands::developer_get_background_sync,
            commands::developer_set_background_sync,
            android_bg::android_bg_request_notification_permission,
            android_bg::android_bg_open_notification_settings,
            commands::get_file_metadata,
            commands::open_folder,
            commands::toggle_devtools,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
