mod android_storage;
pub mod database;
mod pdf;
mod plugin_db;
mod plugins;
mod status_bar;
mod tag_index;
mod collab;
mod typst_engine;
mod vault;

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

#[tauri::command]
fn open_folder(app: tauri::AppHandle, path: String) -> Result<(), String> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        use tauri_plugin_opener::OpenerExt;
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
fn toggle_devtools(window: tauri::WebviewWindow) {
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

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let _ = rustls::crypto::ring::default_provider().install_default();
    tauri::Builder::default()
        .manage(vault::VaultWatcher::default())
        .manage(collab::CollabEngine::default())
        .manage(database::DatabasePool::default())
        .manage(plugin_db::PluginDbPool::default())
        .plugin(android_storage::init())
        .plugin(status_bar::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(external_links_plugin())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_deep_link::init())
        .invoke_handler(tauri::generate_handler![
            android_storage::pick_android_directory,
            status_bar::set_status_bar_appearance,
            status_bar::set_system_bars_hidden,
            tag_index::vault_index_rebuild,
            tag_index::vault_index_update_file,
            tag_index::vault_index_remove_file,
            tag_index::vault_index_query_tags,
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
            vault::get_app_config,
            vault::get_default_vault_parent,
            vault::create_vault,
            vault::open_vault,
            vault::close_vault,
            vault::forget_vault,
            vault::configure_sync_onboarding,
            vault::list_vault_tree,
            vault::list_vault_fonts,
            vault::list_vault_themes,
            vault::list_vault_snippets,
            vault::read_vault_file,
            vault::read_vault_binary_data_url,
            vault::write_vault_file,
            vault::write_vault_binary_file,
            vault::create_vault_entry,
            vault::delete_vault_entry,
            vault::delete_vault_entries,
            vault::rename_vault_entry,
            vault::move_vault_entries,
            vault::copy_external_files,
            vault::import_file_bytes,
            vault::read_vault_settings,
            vault::write_vault_settings,
            collab::collab_get_state,
            collab::collab_save_share,
            collab::collab_delete_share,
            collab::collab_request_join,
            collab::collab_join_status,
            collab::collab_respond_join,
            collab::collab_mount_share,
            collab::collab_set_open_file,
            collab::collab_open_doc,
            collab::collab_send_doc_update,
            collab::collab_ack_disk_saved,
            collab::collab_send_awareness,
            collab::collab_send_live_preview,
            collab::collab_send_db_cursor,
            collab::collab_sync_now,
            collab::collab_debug_stats,
            collab::collab_push_share_to_peer,
            collab::collab_respond_share_offer,
            collab::collab_remove_trusted_device,
            collab::collab_respond_delete_notice,
            collab::collab_restore_rejected_delete,
            database::db_create,
            database::db_open,
            database::db_add_table,
            database::db_add_column,
            database::db_rename_table,
            database::db_drop_table,
            database::db_rename_column,
            database::db_drop_column,
            database::db_set_column_indexed,
            database::db_insert_row,
            database::db_update_cells,
            database::db_delete_row,
            database::db_restore_row,
            database::db_dump_hash,
            database::db_query,
            database::db_exec,
            database::db_list_rows,
            database::vault_query,
            plugin_db::plugin_local_db_query,
            plugin_db::plugin_local_db_exec,
            plugin_db::plugin_local_db_batch,
            plugins::list_plugin_manifests,
            plugins::import_plugin_folder,
            plugins::read_plugin_file,
            plugins::remove_plugin_folder,
            open_folder,
            toggle_devtools,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
