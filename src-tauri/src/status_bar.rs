#[cfg(target_os = "android")]
use tauri::{Manager, plugin::PluginHandle};
use tauri::{AppHandle, Runtime, plugin::TauriPlugin};

#[cfg(target_os = "android")]
struct StatusBarPluginState<R: Runtime>(PluginHandle<R>);

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    tauri::plugin::Builder::new("android-status-bar")
        .setup(|_app, _api| {
            #[cfg(target_os = "android")]
            {
                let handle =
                    _api.register_android_plugin("com.snauts.riddlenote", "StatusBarPlugin")?;
                _app.manage(StatusBarPluginState(handle));
            }
            Ok(())
        })
        .build()
}

/// Set Android status/navigation bar icon appearance for the app's resolved
/// color scheme (`dark` = dark theme → light icons). No-op on other platforms.
#[tauri::command]
pub async fn set_status_bar_appearance<R: Runtime>(
    app: AppHandle<R>,
    dark: bool,
) -> Result<(), String> {
    #[cfg(target_os = "android")]
    {
        let state = app.state::<StatusBarPluginState<R>>();
        let _: serde_json::Value = state
            .0
            .run_mobile_plugin("setAppearance", serde_json::json!({ "dark": dark }))
            .map_err(|e| e.to_string())?;
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (app, dark);
    }
    Ok(())
}

#[tauri::command]
pub async fn set_system_bars_hidden<R: Runtime>(
    app: AppHandle<R>,
    hidden: bool,
) -> Result<(), String> {
    #[cfg(target_os = "android")]
    {
        let state = app.state::<StatusBarPluginState<R>>();
        let _: serde_json::Value = state
            .0
            .run_mobile_plugin("setSystemBarsHidden", serde_json::json!({ "hidden": hidden }))
            .map_err(|e| e.to_string())?;
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (app, hidden);
    }
    Ok(())
}
