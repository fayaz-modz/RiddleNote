package com.snauts.riddlenote

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import androidx.core.content.ContextCompat

/**
 * Fires at the next scheduled sync window (set from Rust via the
 * `bg-next-wake` scheduler event). Acquires a short wake lock so the
 * Rust scheduler loop can notice the window and start its burst (it
 * extends the lock via the plugin while the window is active), and
 * makes sure the foreground service is up.
 */
class SyncAlarmReceiver : BroadcastReceiver() {
  override fun onReceive(context: Context, intent: Intent?) {
    BackgroundSyncService.acquireWake(context, 90_000L)
    try {
      ContextCompat.startForegroundService(
        context,
        Intent(context, BackgroundSyncService::class.java)
      )
    } catch (_: Exception) {
      // Service already running or background-start restricted; the wake
      // lock alone still lets the in-process scheduler run its burst.
    }
  }
}
