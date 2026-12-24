package com.snauts.riddlenote

import android.app.AlarmManager
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import android.os.PowerManager
import androidx.core.app.NotificationCompat
import androidx.core.content.ContextCompat

/**
 * Persistent-notification foreground service that keeps the RiddleNote
 * process alive for background sync. All actual sync scheduling lives in
 * Rust (rn-core SyncSchedule); this service only:
 *  - keeps the process foreground-resident (persistent notification),
 *  - holds a partial wake lock while Rust reports an active sync window,
 *  - accepts AlarmManager wake-ups for the next scheduled window.
 *
 * Battery contract: outside sync windows the service does nothing — no
 * timers, no wakelock, no periodic work of its own.
 */
class BackgroundSyncService : Service() {

  override fun onBind(intent: Intent?): IBinder? = null

  override fun onCreate() {
    super.onCreate()
    isRunning = true
    val channel = NotificationChannel(
      CHANNEL_ID,
      "Background sync",
      NotificationManager.IMPORTANCE_LOW
    ).apply { description = "Keeps RiddleNote sync running in the background" }
    val nm = getSystemService(NotificationManager::class.java)
    nm.createNotificationChannel(channel)
  }

  override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
    if (intent?.action == ACTION_STOP) {
      stopSelf()
      return START_NOT_STICKY
    }
    val text = intent?.getStringExtra(EXTRA_TEXT) ?: defaultText
    val notification = buildNotification(text)
    if (Build.VERSION.SDK_INT >= 34) {
      startForeground(NOTIFICATION_ID, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE)
    } else if (Build.VERSION.SDK_INT >= 29) {
      startForeground(NOTIFICATION_ID, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC)
    } else {
      startForeground(NOTIFICATION_ID, notification)
    }
    return START_STICKY
  }

  override fun onDestroy() {
    isRunning = false
    releaseWake()
    super.onDestroy()
  }

  private fun buildNotification(text: String): Notification {
    val launchIntent = packageManager.getLaunchIntentForPackage(packageName)?.apply {
      flags = Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TASK
    }
    val contentIntent = launchIntent?.let {
      PendingIntent.getActivity(
        this, 0, it,
        PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
      )
    }
    val stopIntent = PendingIntent.getService(
      this, 1,
      Intent(this, BackgroundSyncService::class.java).setAction(ACTION_STOP),
      PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
    )
    return NotificationCompat.Builder(this, CHANNEL_ID)
      .setSmallIcon(android.R.drawable.ic_popup_sync)
      .setContentTitle("RiddleNote sync")
      .setContentText(text)
      .setOngoing(true)
      .setOnlyAlertOnce(true)
      .setSilent(true)
      .setContentIntent(contentIntent)
      .addAction(android.R.drawable.ic_menu_close_clear_cancel, "Stop", stopIntent)
      .build()
  }

  companion object {
    const val CHANNEL_ID = "riddlenote-sync"
    const val NOTIFICATION_ID = 7741
    const val ACTION_STOP = "com.snauts.riddlenote.SYNC_STOP"
    const val EXTRA_TEXT = "text"
    var defaultText = "Background sync scheduled"

    @Volatile
    var isRunning = false

    private var wakeLock: PowerManager.WakeLock? = null

    fun acquireWake(context: Context, timeoutMs: Long) {
      try {
        val pm = context.getSystemService(Context.POWER_SERVICE) as PowerManager
        wakeLock?.let { if (it.isHeld) it.release() }
        wakeLock = pm.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "riddlenote:SyncWindow")
          .apply {
            setReferenceCounted(false)
            acquire(timeoutMs.coerceAtLeast(1000L))
          }
      } catch (_: Exception) {
      }
    }

    fun releaseWake() {
      try {
        wakeLock?.let { if (it.isHeld) it.release() }
      } catch (_: Exception) {
      }
      wakeLock = null
    }

    fun scheduleAlarm(context: Context, atMs: Long) {
      if (atMs <= 0) return
      try {
        val am = context.getSystemService(Context.ALARM_SERVICE) as AlarmManager
        val pi = alarmPendingIntent(context)
        try {
          am.setAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, atMs, pi)
        } catch (_: SecurityException) {
          // Exact-alarm permission unavailable: fall back to inexact.
          am.set(AlarmManager.RTC_WAKEUP, atMs, pi)
        }
      } catch (_: Exception) {
      }
    }

    fun cancelAlarm(context: Context) {
      try {
        val am = context.getSystemService(Context.ALARM_SERVICE) as AlarmManager
        am.cancel(alarmPendingIntent(context))
      } catch (_: Exception) {
      }
    }

    private fun alarmPendingIntent(context: Context): PendingIntent {
      val intent = Intent(context, SyncAlarmReceiver::class.java)
      return PendingIntent.getBroadcast(
        context, 7, intent,
        PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
      )
    }

    fun start(context: Context, text: String) {
      defaultText = text
      val intent = Intent(context, BackgroundSyncService::class.java)
        .putExtra(EXTRA_TEXT, text)
      ContextCompat.startForegroundService(context, intent)
    }

    fun stop(context: Context) {
      cancelAlarm(context)
      releaseWake()
      context.stopService(Intent(context, BackgroundSyncService::class.java))
    }
  }
}
