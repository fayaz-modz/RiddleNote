package com.snauts.riddlenote

import android.app.Activity
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import app.tauri.annotation.Command
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin

/**
 * Sets the system bar icon appearance to match the in-app color scheme.
 * `enableEdgeToEdge()` in MainActivity only applies the *system* night mode
 * at startup; toggling light/dark inside the app must update the bars here.
 */
@TauriPlugin
class StatusBarPlugin(private val activity: Activity) : Plugin(activity) {

  @Command
  fun setAppearance(invoke: Invoke) {
    val dark = invoke.getArgs().optBoolean("dark", false)
    activity.runOnUiThread {
      val controller = WindowCompat.getInsetsController(activity.window, activity.window.decorView)
      controller.isAppearanceLightStatusBars = !dark
      controller.isAppearanceLightNavigationBars = !dark
    }
    invoke.resolve(JSObject())
  }

  @Command
  fun setSystemBarsHidden(invoke: Invoke) {
    val hidden = invoke.getArgs().optBoolean("hidden", false)
    activity.runOnUiThread {
      val controller = WindowCompat.getInsetsController(activity.window, activity.window.decorView)
      if (hidden) {
        controller.systemBarsBehavior =
          WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
        controller.hide(WindowInsetsCompat.Type.systemBars())
      } else {
        controller.show(WindowInsetsCompat.Type.systemBars())
      }
    }
    invoke.resolve(JSObject())
  }
}
