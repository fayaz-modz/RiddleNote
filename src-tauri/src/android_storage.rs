#[cfg(target_os = "android")]
use serde::Deserialize;
use tauri::{plugin::TauriPlugin, AppHandle, Runtime};

#[cfg(target_os = "android")]
use tauri::{Manager, plugin::PluginHandle};

#[cfg(target_os = "android")]
struct StoragePluginState<R: Runtime>(PluginHandle<R>);

#[cfg(target_os = "android")]
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PickDirectoryResponse {
    path: Option<String>,
    #[serde(default)]
    cancelled: bool,
}

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    tauri::plugin::Builder::new("android-storage")
        .setup(|_app, _api| {
            #[cfg(target_os = "android")]
            {
                let handle =
                    _api.register_android_plugin("com.snauts.riddlenote", "StoragePermissionPlugin")?;
                _app.manage(StoragePluginState(handle));
            }
            Ok(())
        })
        .build()
}

#[tauri::command]
pub async fn pick_android_directory<R: Runtime>(app: AppHandle<R>) -> Result<Option<String>, String> {
    #[cfg(target_os = "android")]
    {
        let state = app.state::<StoragePluginState<R>>();
        let resp: PickDirectoryResponse = state
            .0
            .run_mobile_plugin("pickDirectory", ())
            .map_err(|e| e.to_string())?;
        if resp.cancelled {
            return Ok(None);
        }
        return Ok(resp.path);
    }

    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        Err("pick_android_directory is only supported on Android".to_string())
    }
}
