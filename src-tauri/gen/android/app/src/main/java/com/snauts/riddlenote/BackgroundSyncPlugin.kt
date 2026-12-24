package com.snauts.riddlenote

import android.app.Activity
import app.tauri.annotation.Command
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin

/**
 * Bridge for the Rust-side background sync scheduler: starts/stops the
 * persistent-notification foreground service and drives its wake lock
 * and next-window alarm.
 */
@TauriPlugin
class BackgroundSyncPlugin(private val activity: Activity) : Plugin(activity) {

  @Command
  fun start(invoke: Invoke) {
    val text = invoke.getArgs().optString("text", "Background sync scheduled")
    try {
      BackgroundSyncService.start(activity, text)
      invoke.resolve(JSObject().put("running", true))
    } catch (e: Exception) {
      invoke.resolve(JSObject().put("running", false).put("error", e.message ?: "start failed"))
    }
  }

  @Command
  fun stop(invoke: Invoke) {
    BackgroundSyncService.stop(activity)
    invoke.resolve(JSObject().put("running", false))
  }

  @Command
  fun isRunning(invoke: Invoke) {
    invoke.resolve(JSObject().put("running", BackgroundSyncService.isRunning))
  }

  @Command
  fun wake(invoke: Invoke) {
    val seconds = invoke.getArgs().optLong("seconds", 60L)
    BackgroundSyncService.acquireWake(activity, seconds * 1000L)
    invoke.resolve(JSObject())
  }

  @Command
  fun releaseWake(invoke: Invoke) {
    BackgroundSyncService.releaseWake()
    invoke.resolve(JSObject())
  }

  @Command
  fun scheduleWake(invoke: Invoke) {
    val atMs = invoke.getArgs().optLong("atMs", 0L)
    BackgroundSyncService.scheduleAlarm(activity, atMs)
    invoke.resolve(JSObject())
  }

  @Command
  fun cancelWake(invoke: Invoke) {
    BackgroundSyncService.cancelAlarm(activity)
    invoke.resolve(JSObject())
  }
}
