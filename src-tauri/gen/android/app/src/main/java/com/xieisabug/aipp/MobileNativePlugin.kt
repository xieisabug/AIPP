package com.xieisabug.aipp

import android.Manifest
import android.app.Activity
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.os.PowerManager
import android.provider.Settings
import android.util.Log
import android.view.HapticFeedbackConstants
import android.view.WindowManager
import androidx.core.app.ActivityCompat
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import app.tauri.annotation.Command
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.lang.ref.WeakReference

/**
 * Android native bridge for:
 * - #251: Reply keep-alive (FLAG_KEEP_SCREEN_ON + short non-refcounted PARTIAL_WAKE_LOCK),
 *         Android 13+ notification permission request & system settings jump,
 *         native conversation notifications with conversation_id PendingIntent
 * - #253: Draining unified incoming intent queue & cleaning up discarded imported share files
 * - #257: Predictive back intercept synchronization, SplashScreen ready signal, and haptic feedback
 */
@TauriPlugin
class MobileNativePlugin(private val activity: Activity) : Plugin(activity) {
    companion object {
        private const val TAG = "AippMobileNative"
        private const val NOTIFICATION_CHANNEL_ID = "aipp_conversation_events"
        private const val WAKE_LOCK_TAG = "com.xieisabug.aipp:reply_keep_alive"
        private const val WAKE_LOCK_TIMEOUT_MS = 10L * 60L * 1000L // 10 min safety cap

        @Volatile
        private var activePluginRef: WeakReference<MobileNativePlugin>? = null

        @Volatile
        private var appInForeground: Boolean = false

        @Volatile
        private var replyKeepAliveWanted: Boolean = false

        fun isForeground(): Boolean = appInForeground

        fun onActivityResumed(activity: Activity) {
            appInForeground = true
            if (replyKeepAliveWanted) {
                activePluginRef?.get()?.applyKeepAlive(activity, true)
            }
        }

        fun onActivityPaused(activity: Activity) {
            appInForeground = false
            // Always release WakeLock and screen flag when moving to background (#251 A-tier boundary).
            activePluginRef?.get()?.applyKeepAlive(activity, false)
        }

        fun onActivityDestroyed(activity: Activity) {
            appInForeground = false
            replyKeepAliveWanted = false
            activePluginRef?.get()?.applyKeepAlive(activity, false)
        }
    }

    private val wakeLockGuard = Any()
    private var wakeLock: PowerManager.WakeLock? = null

    init {
        activePluginRef = WeakReference(this)
    }

    private fun applyKeepAlive(targetActivity: Activity, acquire: Boolean) {
        targetActivity.runOnUiThread {
            if (acquire && appInForeground) {
                targetActivity.window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
            } else {
                targetActivity.window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
            }
        }
        synchronized(wakeLockGuard) {
            if (acquire && appInForeground) {
                try {
                    val existing = wakeLock
                    if (existing == null) {
                        val pm = targetActivity.getSystemService(Context.POWER_SERVICE) as? PowerManager
                        if (pm != null) {
                            wakeLock = pm.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, WAKE_LOCK_TAG).apply {
                                setReferenceCounted(false)
                                acquire(WAKE_LOCK_TIMEOUT_MS)
                            }
                        }
                    } else if (!existing.isHeld) {
                        existing.acquire(WAKE_LOCK_TIMEOUT_MS)
                    }
                } catch (ex: Exception) {
                    Log.w(TAG, "Failed to acquire short WakeLock; screen-on flag remains active", ex)
                }
            } else {
                try {
                    val existing = wakeLock
                    if (existing != null && existing.isHeld) {
                        existing.release()
                    }
                } catch (ex: Exception) {
                    Log.w(TAG, "Failed to release WakeLock cleanly", ex)
                }
            }
            Unit
        }
    }

    @Command
    fun setReplyKeepAlive(invoke: Invoke) {
        val active = invoke.getArgs().optBoolean("active", false)
        replyKeepAliveWanted = active
        applyKeepAlive(activity, active)
        invoke.resolve(JSObject().put("active", active && appInForeground))
    }

    @Command
    fun isAppInForeground(invoke: Invoke) {
        invoke.resolve(JSObject().put("foreground", appInForeground))
    }

    private fun buildNotificationPermissionStatus(): JSObject {
        ensureNotificationChannel()
        val notificationsEnabled = NotificationManagerCompat.from(activity).areNotificationsEnabled() &&
            isConversationChannelEnabled()
        val status = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            val granted = ContextCompat.checkSelfPermission(
                activity,
                Manifest.permission.POST_NOTIFICATIONS,
            ) == PackageManager.PERMISSION_GRANTED
            when {
                granted && notificationsEnabled -> "granted"
                granted && !notificationsEnabled -> "denied"
                ActivityCompat.shouldShowRequestPermissionRationale(activity, Manifest.permission.POST_NOTIFICATIONS) -> "denied"
                else -> "prompt"
            }
        } else {
            if (notificationsEnabled) "granted" else "denied"
        }
        return JSObject()
            .put("status", status)
            .put("notificationsEnabled", notificationsEnabled)
            .put("apiLevel", Build.VERSION.SDK_INT)
    }

    @Command
    fun getNotificationPermissionStatus(invoke: Invoke) {
        invoke.resolve(buildNotificationPermissionStatus())
    }

    @Command
    fun requestNotificationPermission(invoke: Invoke) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) {
            invoke.resolve(buildNotificationPermissionStatus())
            return
        }
        val alreadyGranted = ContextCompat.checkSelfPermission(
            activity,
            Manifest.permission.POST_NOTIFICATIONS,
        ) == PackageManager.PERMISSION_GRANTED
        if (alreadyGranted) {
            invoke.resolve(buildNotificationPermissionStatus())
            return
        }
        val mainActivity = activity as? MainActivity
        if (mainActivity == null) {
            invoke.resolve(buildNotificationPermissionStatus())
            return
        }
        mainActivity.requestRuntimePermission(Manifest.permission.POST_NOTIFICATIONS) { granted ->
            val result = buildNotificationPermissionStatus()
            if (!granted && result.optString("status") == "prompt") {
                result.put("status", "permanently_denied")
            }
            invoke.resolve(result)
        }
    }

    @Command
    fun openNotificationSettings(invoke: Invoke) {
        activity.runOnUiThread {
            try {
                val intent = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                    Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS).apply {
                        putExtra(Settings.EXTRA_APP_PACKAGE, activity.packageName)
                    }
                } else {
                    Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS).apply {
                        data = android.net.Uri.fromParts("package", activity.packageName, null)
                    }
                }
                intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                activity.startActivity(intent)
                invoke.resolve(JSObject().put("opened", true))
            } catch (ex: Exception) {
                invoke.reject("MOBILE_NATIVE openNotificationSettings: ${ex.message ?: ex.javaClass.simpleName}")
            }
        }
    }

    private fun ensureNotificationChannel() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val manager = activity.getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager ?: return
            val existing = manager.getNotificationChannel(NOTIFICATION_CHANNEL_ID)
            if (existing == null) {
                val channel = NotificationChannel(
                    NOTIFICATION_CHANNEL_ID,
                    "对话与回复提醒",
                    NotificationManager.IMPORTANCE_DEFAULT,
                ).apply {
                    description = "AI 回复完成与回复中断提醒"
                }
                manager.createNotificationChannel(channel)
            }
        }
    }

    private fun isConversationChannelEnabled(): Boolean {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return true
        val manager = activity.getSystemService(NotificationManager::class.java) ?: return false
        val channel = manager.getNotificationChannel(NOTIFICATION_CHANNEL_ID) ?: return false
        return channel.importance != NotificationManager.IMPORTANCE_NONE
    }

    @Command
    fun showConversationNotification(invoke: Invoke) {
        try {
            val args = invoke.getArgs()
            val conversationId = args.optLong("conversationId", -1L)
            val title = args.optString("title", "AIPP")
            val body = args.optString("body", "")
            val kind = args.optString("kind", "completion")
            val notificationId = args.optInt(
                "notificationId",
                if (conversationId > 0L) (conversationId % Int.MAX_VALUE).toInt() else System.currentTimeMillis().toInt(),
            )

            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                val granted = ContextCompat.checkSelfPermission(
                    activity,
                    Manifest.permission.POST_NOTIFICATIONS,
                ) == PackageManager.PERMISSION_GRANTED
                if (!granted) {
                    invoke.resolve(JSObject().put("shown", false).put("reason", "permission_denied"))
                    return
                }
            }
            if (!NotificationManagerCompat.from(activity).areNotificationsEnabled()) {
                invoke.resolve(JSObject().put("shown", false).put("reason", "notifications_disabled"))
                return
            }

            ensureNotificationChannel()
            if (!isConversationChannelEnabled()) {
                invoke.resolve(JSObject().put("shown", false).put("reason", "channel_disabled"))
                return
            }

            val tapIntent = Intent(activity, MainActivity::class.java).apply {
                flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
                if (conversationId > 0L) {
                    putExtra(MobileIntentRouter.EXTRA_ACTION, MobileIntentRouter.ACTION_OPEN_CONVERSATION)
                    putExtra(MobileIntentRouter.EXTRA_CONVERSATION_ID, conversationId)
                    putExtra(MobileIntentRouter.EXTRA_NOTIFICATION_KIND, kind)
                }
            }
            val pendingFlags = PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
            val pendingIntent = PendingIntent.getActivity(activity, notificationId, tapIntent, pendingFlags)

            val notification = NotificationCompat.Builder(activity, NOTIFICATION_CHANNEL_ID)
                .setSmallIcon(R.mipmap.ic_launcher)
                .setContentTitle(title)
                .setContentText(body)
                .setStyle(NotificationCompat.BigTextStyle().bigText(body))
                .setAutoCancel(true)
                .setPriority(NotificationCompat.PRIORITY_DEFAULT)
                .setContentIntent(pendingIntent)
                .build()

            NotificationManagerCompat.from(activity).notify(notificationId, notification)
            invoke.resolve(JSObject().put("shown", true))
        } catch (ex: SecurityException) {
            invoke.resolve(JSObject().put("shown", false).put("reason", "permission_denied"))
        } catch (ex: Exception) {
            invoke.reject("MOBILE_NATIVE showConversationNotification: ${ex.message ?: ex.javaClass.simpleName}")
        }
    }

    @Command
    fun takePendingIntents(invoke: Invoke) {
        val intents = MobileIntentRouter.drainPending()
        invoke.resolve(JSObject().put("intents", intents))
    }

    @Command
    fun cleanupImportedFile(invoke: Invoke) {
        val path = invoke.getArgs().optString("path", "")
        val deleted = try {
            MobileFileImporter.deleteImportedFile(MobileFileImporter.managedRoot(activity), path)
        } catch (_: Exception) {
            false
        }
        invoke.resolve(JSObject().put("deleted", deleted))
    }

    @Command
    fun setBackGestureInterceptEnabled(invoke: Invoke) {
        val enabled = invoke.getArgs().optBoolean("enabled", true)
        (activity as? MainActivity)?.setBackGestureInterceptEnabled(enabled)
        invoke.resolve(JSObject().put("enabled", enabled))
    }

    @Command
    fun markWebViewReady(invoke: Invoke) {
        (activity as? MainActivity)?.markWebViewReady()
        invoke.resolve(JSObject().put("ready", true))
    }

    @Command
    fun triggerHaptic(invoke: Invoke) {
        val style = invoke.getArgs().optString("style", "light")
        activity.runOnUiThread {
            try {
                val feedbackConstant = when (style) {
                    "long_press" -> HapticFeedbackConstants.LONG_PRESS
                    "delete", "reject" -> if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                        HapticFeedbackConstants.REJECT
                    } else {
                        HapticFeedbackConstants.LONG_PRESS
                    }
                    "confirm", "send" -> if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                        HapticFeedbackConstants.CONFIRM
                    } else {
                        HapticFeedbackConstants.KEYBOARD_TAP
                    }
                    "tick" -> HapticFeedbackConstants.CLOCK_TICK
                    else -> HapticFeedbackConstants.KEYBOARD_TAP
                }
                val performed = activity.window?.decorView?.performHapticFeedback(feedbackConstant) ?: false
                invoke.resolve(JSObject().put("performed", performed))
            } catch (_: Exception) {
                invoke.resolve(JSObject().put("performed", false))
            }
        }
    }
}
