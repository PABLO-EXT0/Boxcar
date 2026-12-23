package com.boxcar.files

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.net.wifi.WifiManager
import android.os.Build
import android.os.IBinder
import android.os.PowerManager
import android.util.Log

/**
 * Keeps the process, the processor and Wi-Fi awake while files move.
 *
 * The type is `connectedDevice`: `dataSync` is cut off after six hours a day on
 * Android 15 and newer. Everything here runs on the main thread.
 */
class TransferService : Service() {
    private var wakeLock: PowerManager.WakeLock? = null
    private var wifiLock: WifiManager.WifiLock? = null

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        try {
            startForeground(
                ID,
                notification(this),
                ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE,
            )
        } catch (e: Exception) {
            Log.e("Boxcar", "Cannot run in the foreground", e)
            error = e.message ?: e.toString()
            stopSelf()
            return START_NOT_STICKY
        }
        running = true
        error = null
        // Stopped before it had started: Android insists on startForeground first.
        if (!wanted) {
            running = false
            stopSelf()
            return START_NOT_STICKY
        }
        hold()
        return START_NOT_STICKY
    }

    private fun hold() {
        if (wakeLock != null) return
        val power = getSystemService(PowerManager::class.java)
        wakeLock = power.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "boxcar:transfer")
            .apply {
                setReferenceCounted(false)
                acquire()
            }
        val wifi = applicationContext.getSystemService(WifiManager::class.java)
        @Suppress("DEPRECATION") // the only mode that works with the screen off before 14
        val mode = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            WifiManager.WIFI_MODE_FULL_LOW_LATENCY
        } else {
            WifiManager.WIFI_MODE_FULL_HIGH_PERF
        }
        wifiLock = wifi.createWifiLock(mode, "boxcar:transfer").apply {
            setReferenceCounted(false)
            acquire()
        }
    }

    // Swiped away: the transfer goes with the app.
    override fun onTaskRemoved(rootIntent: Intent?) {
        wanted = false
        stopSelf()
    }

    override fun onDestroy() {
        running = false
        wakeLock?.release()
        wifiLock?.release()
        wakeLock = null
        wifiLock = null
        super.onDestroy()
    }

    companion object {
        private const val ID = 1
        private const val CHANNEL = "transfer"
        private var wanted = false
        private var running = false
        /** Why the last start failed, if it did. */
        var error: String? = null
            private set
        private var title = ""
        private var text = ""
        private var percent = -1

        fun start(context: Context, newTitle: String, newText: String) {
            title = newTitle
            text = newText
            percent = -1
            wanted = true
            // Already up: only the words change.
            if (running) {
                update(context, newText, -1)
                return
            }
            context.getSystemService(NotificationManager::class.java).createNotificationChannel(
                NotificationChannel(CHANNEL, "Transfers", NotificationManager.IMPORTANCE_LOW),
            )
            context.startForegroundService(Intent(context, TransferService::class.java))
        }

        fun update(context: Context, newText: String, newPercent: Int) {
            text = newText
            percent = newPercent
            if (wanted && running) {
                context.getSystemService(NotificationManager::class.java)
                    .notify(ID, notification(context))
            }
        }

        fun stop(context: Context) {
            wanted = false
            // Before onStartCommand, stopping here would crash the app.
            if (running) {
                // Now, not in onDestroy: a start and stop may follow before it.
                running = false
                context.stopService(Intent(context, TransferService::class.java))
            }
        }

        private fun notification(context: Context): Notification {
            val open = context.packageManager.getLaunchIntentForPackage(context.packageName)
            val builder = Notification.Builder(context, CHANNEL)
                .setSmallIcon(android.R.drawable.stat_sys_upload)
                .setContentTitle(title)
                .setContentText(text)
                .setOngoing(true)
                .setOnlyAlertOnce(true)
                .setProgress(100, percent.coerceAtLeast(0), percent < 0)
            if (open != null) {
                builder.setContentIntent(
                    PendingIntent.getActivity(context, 0, open, PendingIntent.FLAG_IMMUTABLE),
                )
            }
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                builder.setForegroundServiceBehavior(Notification.FOREGROUND_SERVICE_IMMEDIATE)
            }
            return builder.build()
        }
    }
}
