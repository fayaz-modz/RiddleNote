//! Android background-sync foreground service bridge.
//!
//! The Kotlin `BackgroundSyncService` keeps the process alive with a
//! persistent notification while Rust-side scheduling (rn-core
//! `SyncSchedule`) decides when sync windows actually run. This module
//! is the Rust side of the mobile plugin: start/stop the service and
//! drive its wake lock / alarm from engine scheduler events
//! (`bg-window-start`, `bg-next-wake`, `bg-window-end`).
//!
//! All functions are no-ops returning `false` on non-Android platforms,
//! so callers need no cfg gates.

#[cfg(target_os = "android")]
use tauri::{Manager, plugin::PluginHandle};
use tauri::{plugin::TauriPlugin, AppHandle, Runtime};

#[cfg(target_os = "android")]
struct BackgroundSyncPluginState<R: Runtime>(PluginHandle<R>);

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    tauri::plugin::Builder::new("android-background-sync")
        .setup(|_app, _api| {
            #[cfg(target_os = "android")]
            {
                let handle = _api.register_android_plugin(
                    "com.snauts.riddlenote",
                    "BackgroundSyncPlugin",
                )?;
                _app.manage(BackgroundSyncPluginState(handle));
            }
            Ok(())
        })
        .build()
}

#[cfg(target_os = "android")]
fn call<R: Runtime>(
    app: &AppHandle<R>,
    method: &str,
    payload: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let state = app.state::<BackgroundSyncPluginState<R>>();
    state
        .0
        .run_mobile_plugin(method, payload)
        .map_err(|e| e.to_string())
}

/// Start (or update) the persistent-notification foreground service.
pub async fn start<R: Runtime>(app: &AppHandle<R>, text: &str) -> Result<bool, String> {
    #[cfg(target_os = "android")]
    {
        let resp = call(app, "start", serde_json::json!({ "text": text }))?;
        return Ok(resp.get("running").and_then(|v| v.as_bool()).unwrap_or(true));
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (app, text);
        Ok(false)
    }
}

pub async fn stop<R: Runtime>(app: &AppHandle<R>) -> Result<bool, String> {
    #[cfg(target_os = "android")]
    {
        let resp = call(app, "stop", serde_json::json!({}))?;
        return Ok(resp.get("running").and_then(|v| v.as_bool()).unwrap_or(false));
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        Ok(false)
    }
}

pub async fn is_running<R: Runtime>(app: &AppHandle<R>) -> bool {
    #[cfg(target_os = "android")]
    {
        return call(app, "isRunning", serde_json::json!({}))
            .ok()
            .and_then(|resp| resp.get("running").and_then(|v| v.as_bool()))
            .unwrap_or(false);
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        false
    }
}

/// Hold a partial wake lock for `seconds` (sync window burst).
pub async fn wake<R: Runtime>(app: &AppHandle<R>, seconds: u64) {
    #[cfg(target_os = "android")]
    {
        let _ = call(
            app,
            "wake",
            serde_json::json!({ "seconds": seconds }),
        );
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (app, seconds);
    }
}

/// Schedule an alarm at `at_ms` (epoch milliseconds) to wake the process
/// for the next sync window.
pub async fn schedule_wake<R: Runtime>(app: &AppHandle<R>, at_ms: u64) {
    #[cfg(target_os = "android")]
    {
        let _ = call(app, "scheduleWake", serde_json::json!({ "atMs": at_ms }));
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (app, at_ms);
    }
}

pub async fn release_wake<R: Runtime>(app: &AppHandle<R>) {
    #[cfg(target_os = "android")]
    {
        let _ = call(app, "releaseWake", serde_json::json!({}));
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
    }
}

/// Whether the POST_NOTIFICATIONS runtime permission is granted
/// (always true below Android 13 and off Android).
pub async fn notification_permission_granted<R: Runtime>(app: &AppHandle<R>) -> bool {
    #[cfg(target_os = "android")]
    {
        return call(app, "notificationPermission", serde_json::json!({}))
            .ok()
            .and_then(|resp| resp.get("granted").and_then(|v| v.as_bool()))
            .unwrap_or(false);
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        true
    }
}

#[tauri::command]
pub async fn android_bg_request_notification_permission<R: Runtime>(
    app: AppHandle<R>,
) -> Result<bool, String> {
    #[cfg(target_os = "android")]
    {
        let resp = call(
            &app,
            "requestNotificationPermission",
            serde_json::json!({}),
        )?;
        return Ok(resp.get("granted").and_then(|v| v.as_bool()).unwrap_or(false));
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        Ok(true)
    }
}

#[tauri::command]
pub async fn android_bg_open_notification_settings<R: Runtime>(
    app: AppHandle<R>,
) -> Result<(), String> {
    #[cfg(target_os = "android")]
    {
        call(&app, "openNotificationSettings", serde_json::json!({}))?;
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
    }
    Ok(())
}
