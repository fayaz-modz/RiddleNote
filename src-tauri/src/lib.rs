mod android_storage;
mod collab;
mod vault;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let _ = rustls::crypto::ring::default_provider().install_default();
    tauri::Builder::default()
        .manage(vault::VaultWatcher::default())
        .manage(collab::CollabEngine::default())
        .plugin(android_storage::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_deep_link::init())
        .invoke_handler(tauri::generate_handler![
            android_storage::pick_android_directory,
            vault::get_app_config,
            vault::get_default_vault_parent,
            vault::create_vault,
            vault::open_vault,
            vault::close_vault,
            vault::forget_vault,
            vault::configure_sync_onboarding,
            vault::list_vault_tree,
            vault::read_vault_file,
            vault::read_vault_binary_data_url,
            vault::write_vault_file,
            vault::write_vault_binary_file,
            vault::create_vault_entry,
            vault::delete_vault_entry,
            vault::delete_vault_entries,
            vault::rename_vault_entry,
            vault::move_vault_entries,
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
            collab::collab_send_awareness,
            collab::collab_sync_now,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
