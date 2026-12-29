package com.snauts.riddlenote

import android.os.Bundle
import androidx.activity.enableEdgeToEdge

class MainActivity : TauriActivity() {
  override fun onCreate(savedInstanceState: Bundle?) {
    BackgroundSyncService.isAppInForeground = true
    enableEdgeToEdge()
    super.onCreate(savedInstanceState)
  }

  override fun onStart() {
    super.onStart()
    BackgroundSyncService.onAppForeground(this)
    BackgroundSyncPlugin.notifyAppLifecycle(true)
  }

  override fun onStop() {
    super.onStop()
    BackgroundSyncService.onAppBackground(this)
    BackgroundSyncPlugin.notifyAppLifecycle(false)
  }
}
