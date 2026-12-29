package com.snauts.riddlenote

import android.Manifest
import android.app.Activity
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.ConnectivityManager
import android.net.Network
import android.os.Build
import android.webkit.WebView
import android.provider.Settings
import androidx.core.app.ActivityCompat
import androidx.core.content.ContextCompat
import app.tauri.annotation.Command
import app.tauri.annotation.Permission
import app.tauri.annotation.PermissionCallback
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin

/**
 * Bridge for the Rust-side background sync scheduler: manages the
 * persistent-notification foreground service preference (shown only
 * while the app is in the background) and drives its wake lock,
 * next-window alarm, and notification permission checks.
 */
@TauriPlugin(
  permissions = [
    Permission(
      strings = [Manifest.permission.POST_NOTIFICATIONS],
      alias = "notifications"
    )
  ]
)
class BackgroundSyncPlugin(private val activity: Activity) : Plugin(activity) {
  private var connectivityManager: ConnectivityManager? = null
  private var networkCallback: ConnectivityManager.NetworkCallback? = null
  @Volatile private var hasSeenInitialNetwork = false
  @Volatile private var lastNetworkAvailableMs = 0L

  override fun load(webView: WebView) {
    super.load(webView)
    instance = this
    registerNetworkCallback()
  }

  companion object {
    @Volatile
    private var instance: BackgroundSyncPlugin? = null

    fun notifyAppLifecycle(foreground: Boolean) {
      try {
        instance?.trigger("app-lifecycle", JSObject().put("foreground", foreground))
      } catch (_: Exception) {
      }
    }

    fun notifyAlarmWake() {
      try {
        instance?.trigger("alarm-wake", JSObject().put("atMs", System.currentTimeMillis()))
      } catch (_: Exception) {
      }
    }
  }

  private fun registerNetworkCallback() {
    if (networkCallback != null) return
    try {
      val cm = activity.applicationContext.getSystemService(Context.CONNECTIVITY_SERVICE) as? ConnectivityManager
        ?: return
      val cb = object : ConnectivityManager.NetworkCallback() {
        override fun onAvailable(network: Network) {
          val now = System.currentTimeMillis()
          // Skip the initial bind callback; fire on actual reconnects / network switches (debounced 2s).
          if (!hasSeenInitialNetwork) {
            hasSeenInitialNetwork = true
            lastNetworkAvailableMs = now
            return
          }
          if (now - lastNetworkAvailableMs < 2_000L) return
          lastNetworkAvailableMs = now
          trigger("network-available", JSObject().put("atMs", now))
        }

        override fun onLost(network: Network) {
          hasSeenInitialNetwork = true
        }
      }
      cm.registerDefaultNetworkCallback(cb)
      connectivityManager = cm
      networkCallback = cb
    } catch (_: Exception) {
    }
  }

  private fun runtimeNotificationGranted(): Boolean {
    return Build.VERSION.SDK_INT < 33 ||
      ContextCompat.checkSelfPermission(
        activity, Manifest.permission.POST_NOTIFICATIONS
      ) == PackageManager.PERMISSION_GRANTED
  }

  private fun notificationPermissionGranted(): Boolean {
    return runtimeNotificationGranted() && BackgroundSyncService.areNotificationsEnabled(activity)
  }

  private fun notificationPermissionStatus(): String {
    if (notificationPermissionGranted()) return "granted"
    if (Build.VERSION.SDK_INT < 33) return "denied"
    if (runtimeNotificationGranted()) return "denied"
    if (ActivityCompat.shouldShowRequestPermissionRationale(
        activity, Manifest.permission.POST_NOTIFICATIONS
      )
    ) {
      return "prompt"
    }
    return if (BackgroundSyncService.wasNotificationPermissionAsked(activity)) {
      "denied"
    } else {
      "prompt"
    }
  }

  private fun permissionPayload(): JSObject {
    return JSObject()
      .put("granted", notificationPermissionGranted())
      .put("status", notificationPermissionStatus())
  }

  @Command
  fun start(invoke: Invoke) {
    val text = invoke.getArgs().optString("text", "Background sync scheduled")
    try {
      BackgroundSyncService.start(activity, text)
      invoke.resolve(
        JSObject()
          .put("running", BackgroundSyncService.isRunning)
          .put("permissionGranted", notificationPermissionGranted())
          .put("permissionStatus", notificationPermissionStatus())
      )
    } catch (e: Exception) {
      invoke.resolve(
        JSObject()
          .put("running", false)
          .put("permissionGranted", notificationPermissionGranted())
          .put("permissionStatus", notificationPermissionStatus())
          .put("error", e.message ?: "start failed")
      )
    }
  }

  @Command
  fun notificationPermission(invoke: Invoke) {
    invoke.resolve(permissionPayload())
  }

  @Command
  fun requestNotificationPermission(invoke: Invoke) {
    if (Build.VERSION.SDK_INT < 33 || notificationPermissionGranted()) {
      invoke.resolve(permissionPayload())
      return
    }
    BackgroundSyncService.markNotificationPermissionAsked(activity)
    requestPermissionForAlias("notifications", invoke, "onNotificationPermissionResult")
  }

  @PermissionCallback
  fun onNotificationPermissionResult(invoke: Invoke) {
    invoke.resolve(permissionPayload())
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
        .put("permissionStatus", notificationPermissionStatus())
    )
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

  @Command
  fun notifyRequest(invoke: Invoke) {
    val args = invoke.getArgs()
    val title = args.optString("title", "RiddleNote")
    val body = args.optString("body", "")
    BackgroundSyncService.showRequestNotification(activity, title, body)
    invoke.resolve(JSObject())
  }
}
