package com.snauts.riddlenote

import android.Manifest
import android.app.Activity
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.provider.Settings
import androidx.core.content.ContextCompat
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

  private fun notificationPermissionGranted(): Boolean {
    return Build.VERSION.SDK_INT < 33 ||
      ContextCompat.checkSelfPermission(
        activity, Manifest.permission.POST_NOTIFICATIONS
      ) == PackageManager.PERMISSION_GRANTED
  }

  private fun requestNotificationPermission() {
    if (Build.VERSION.SDK_INT >= 33 && !notificationPermissionGranted()) {
      activity.runOnUiThread {
        try {
          activity.requestPermissions(
            arrayOf(Manifest.permission.POST_NOTIFICATIONS),
            REQUEST_NOTIFICATIONS
          )
        } catch (_: Exception) {
        }
      }
    }
  }

  @Command
  fun start(invoke: Invoke) {
    val text = invoke.getArgs().optString("text", "Background sync scheduled")
    // Android 13+: without this runtime permission the persistent
    // notification is hidden. Ask now (service runs regardless).
    requestNotificationPermission()
    try {
      BackgroundSyncService.start(activity, text)
      invoke.resolve(
        JSObject()
          .put("running", true)
          .put("permissionGranted", notificationPermissionGranted())
      )
    } catch (e: Exception) {
      invoke.resolve(
        JSObject()
          .put("running", false)
          .put("permissionGranted", notificationPermissionGranted())
          .put("error", e.message ?: "start failed")
      )
    }
  }

  @Command
  fun notificationPermission(invoke: Invoke) {
    invoke.resolve(JSObject().put("granted", notificationPermissionGranted()))
  }

  @Command
  fun requestNotificationPermission(invoke: Invoke) {
    requestNotificationPermission()
    invoke.resolve(JSObject().put("granted", notificationPermissionGranted()))
  }

  @Command
  fun openNotificationSettings(invoke: Invoke) {
    try {
      val intent = Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS)
        .putExtra(Settings.EXTRA_APP_PACKAGE, activity.packageName)
      activity.startActivity(intent)
    } catch (_: Exception) {
    }
    invoke.resolve(JSObject())
  }

  @Command
  fun stop(invoke: Invoke) {
    BackgroundSyncService.stop(activity)
    invoke.resolve(JSObject().put("running", false))
  }

  @Command
  fun isRunning(invoke: Invoke) {
    invoke.resolve(
      JSObject()
        .put("running", BackgroundSyncService.isRunning)
        .put("permissionGranted", notificationPermissionGranted())
    )
  }

  companion object {
    private const val REQUEST_NOTIFICATIONS = 7742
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
