package com.xieisabug.aipp

import android.app.Activity
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.util.Log
import app.tauri.plugin.JSArray
import app.tauri.plugin.JSObject
import java.util.UUID
import java.util.concurrent.Executors

/**
 * Unified Android entry-point parser for all incoming Intents (cold start onCreate and warm onNewIntent).
 * Covers:
 * - Notification tap (#251): open_conversation with conversation_id
 * - System share (#253): ACTION_SEND / ACTION_SEND_MULTIPLE -> editable draft only
 * - App shortcuts (#257): whitelisted targets (new_chat / collections / tasks)
 *
 * Security invariants:
 * - Intents never auto-send messages, execute tools, or bypass approval.
 * - Unknown shortcut targets are explicitly rejected and reported.
 */
object MobileIntentRouter {
    const val EXTRA_ACTION = "aipp_action"
    const val ACTION_OPEN_CONVERSATION = "open_conversation"
    const val EXTRA_CONVERSATION_ID = "aipp_conversation_id"
    const val EXTRA_NOTIFICATION_KIND = "aipp_notification_kind"

    const val ACTION_SHORTCUT = "shortcut"
    const val EXTRA_SHORTCUT_TARGET = "aipp_shortcut_target"

    private const val EXTRA_CONSUMED = "aipp_intent_consumed"
    private val ALLOWED_SHORTCUT_TARGETS = setOf("new_chat", "collections", "tasks")

    private val lock = Any()
    private val pendingQueue = ArrayDeque<JSObject>()
    private val shareWorker = Executors.newSingleThreadExecutor { task ->
        Thread(task, "AippShareImport").apply { isDaemon = true }
    }

    @Volatile
    private var onPendingAdded: (() -> Unit)? = null

    fun setOnPendingAdded(listener: (() -> Unit)?) {
        onPendingAdded = listener
        val hasItems = synchronized(lock) { pendingQueue.isNotEmpty() }
        if (hasItems) {
            listener?.invoke()
        }
    }

    fun drainPending(): JSArray {
        val result = JSArray()
        synchronized(lock) {
            while (pendingQueue.isNotEmpty()) {
                result.put(pendingQueue.removeFirst())
            }
        }
        return result
    }

    private fun enqueue(item: JSObject) {
        synchronized(lock) {
            pendingQueue.addLast(item)
        }
        onPendingAdded?.invoke()
    }

    fun handleIntent(activity: Activity, intent: Intent?) {
        if (intent == null) return
        if (intent.getBooleanExtra(EXTRA_CONSUMED, false)) {
            return
        }

        val customAction = intent.getStringExtra(EXTRA_ACTION)
        when {
            customAction == ACTION_OPEN_CONVERSATION -> {
                intent.putExtra(EXTRA_CONSUMED, true)
                val conversationId = intent.getLongExtra(EXTRA_CONVERSATION_ID, -1L)
                val kind = intent.getStringExtra(EXTRA_NOTIFICATION_KIND) ?: "completion"
                if (conversationId > 0L) {
                    enqueue(
                        JSObject()
                            .put("kind", "open_conversation")
                            .put("intentId", UUID.randomUUID().toString())
                            .put("conversationId", conversationId)
                            .put("notificationKind", kind),
                    )
                } else {
                    enqueue(
                        JSObject()
                            .put("kind", "invalid")
                            .put("intentId", UUID.randomUUID().toString())
                            .put("reason", "通知缺少有效的会话标识"),
                    )
                }
            }

            customAction == ACTION_SHORTCUT -> {
                intent.putExtra(EXTRA_CONSUMED, true)
                val target = intent.getStringExtra(EXTRA_SHORTCUT_TARGET)?.trim().orEmpty()
                if (target in ALLOWED_SHORTCUT_TARGETS) {
                    enqueue(
                        JSObject()
                            .put("kind", "shortcut")
                            .put("intentId", UUID.randomUUID().toString())
                            .put("target", target),
                    )
                } else {
                    Log.w("AippIntentRouter", "Rejected non-whitelisted shortcut target: $target")
                    enqueue(
                        JSObject()
                            .put("kind", "invalid")
                            .put("intentId", UUID.randomUUID().toString())
                            .put("reason", "不允许的快捷方式目标: $target"),
                    )
                }
            }

            intent.action == Intent.ACTION_SEND || intent.action == Intent.ACTION_SEND_MULTIPLE -> {
                intent.putExtra(EXTRA_CONSUMED, true)
                handleShareIntent(activity, intent)
            }
        }
    }

    private fun handleShareIntent(activity: Activity, intent: Intent) {
        val intentId = UUID.randomUUID().toString()
        val rawMime = intent.type
        val text = intent.getCharSequenceExtra(Intent.EXTRA_TEXT)?.toString()?.trim().orEmpty()
        val subject = intent.getCharSequenceExtra(Intent.EXTRA_SUBJECT)?.toString()?.trim().orEmpty()
        val uris = extractSharedUris(intent)

        if (uris.isEmpty()) {
            val payload = JSObject()
                .put("kind", "share")
                .put("intentId", intentId)
                .put("text", text)
                .put("subject", subject)
                .put("files", JSArray())
                .put("errors", JSArray())
                .put("unsupportedMimeTypes", JSArray())

            if (text.isEmpty() && subject.isEmpty()) {
                val mimeLabel = rawMime ?: "unknown"
                payload.getJSONArray("unsupportedMimeTypes").put(mimeLabel)
                payload.getJSONArray("errors").put("分享内容为空或类型不受支持 ($mimeLabel)")
            }
            enqueue(payload)
            return
        }

        val appContext = activity.applicationContext
        val managedRoot = MobileFileImporter.managedRoot(appContext)
        val pendingItems = MobileFileImporter.describeContentUris(appContext, uris, rawMime)

        // Immediately surface text & pending attachment placeholders in the composer before copying.
        enqueue(
            JSObject()
                .put("kind", "share_start")
                .put("intentId", "$intentId:start")
                .put("batchId", intentId)
                .put("text", text)
                .put("subject", subject)
                .put("pendingItems", pendingItems),
        )

        // Copy content:// URIs immediately while the temporary Intent read grant is active.
        shareWorker.execute {
            try {
                val batch = MobileFileImporter.importContentUris(
                    context = appContext,
                    managedRoot = managedRoot,
                    uris = uris,
                    skillOnly = false,
                    fallbackMime = rawMime,
                )
                enqueue(
                    JSObject()
                        .put("kind", "share_ready")
                        .put("intentId", "$intentId:ready")
                        .put("batchId", intentId)
                        .put("files", batch.files)
                        .put("errors", batch.errors)
                        .put("unsupportedMimeTypes", batch.unsupportedMimeTypes),
                )
            } catch (ex: Exception) {
                Log.e("AippIntentRouter", "Failed to import shared content", ex)
                enqueue(
                    JSObject()
                        .put("kind", "share_ready")
                        .put("intentId", "$intentId:ready")
                        .put("batchId", intentId)
                        .put("files", JSArray())
                        .put("errors", JSArray().put("导入分享文件失败: ${ex.message ?: ex.javaClass.simpleName}"))
                        .put("unsupportedMimeTypes", JSArray()),
                )
            }
        }
    }

    @Suppress("DEPRECATION")
    private fun extractSharedUris(intent: Intent): List<Uri> {
        val result = LinkedHashSet<Uri>()
        if (intent.action == Intent.ACTION_SEND) {
            val single = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                intent.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java)
            } else {
                intent.getParcelableExtra(Intent.EXTRA_STREAM) as? Uri
            }
            if (single != null) result.add(single)
        } else if (intent.action == Intent.ACTION_SEND_MULTIPLE) {
            val list = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM, Uri::class.java)
            } else {
                intent.getParcelableArrayListExtra<Uri>(Intent.EXTRA_STREAM)
            }
            if (list != null) {
                for (uri in list) {
                    if (uri != null) result.add(uri)
                }
            }
        }
        val clip = intent.clipData
        if (result.isEmpty() && clip != null) {
            for (i in 0 until clip.itemCount) {
                clip.getItemAt(i)?.uri?.let { result.add(it) }
            }
        }
        return result.toList()
    }
}
