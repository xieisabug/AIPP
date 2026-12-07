package com.xieisabug.aipp

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.net.Uri
import android.provider.OpenableColumns
import android.util.Base64
import app.tauri.plugin.JSArray
import app.tauri.plugin.JSObject
import java.io.ByteArrayOutputStream
import java.io.File
import java.util.UUID

internal data class MobileImportBatch(
    val files: JSArray,
    val errors: JSArray,
    val unsupportedMimeTypes: JSArray,
)

/**
 * Shared Android file import, validation, thumbnail and cleanup pipeline used by:
 * - SAF document picker (MobileFilesPlugin.pick)
 * - Camera capture (MobileFilesPlugin.capturePhoto)
 * - Incoming system shares (ACTION_SEND / ACTION_SEND_MULTIPLE)
 */
internal object MobileFileImporter {
    const val SINGLE_LIMIT = 20L * 1024 * 1024
    const val BATCH_LIMIT = 50L * 1024 * 1024
    const val MAX_BATCH_COUNT = 10

    val SUPPORTED_EXT_TO_MIME: Map<String, String> = mapOf(
        "png" to "image/png",
        "jpg" to "image/jpeg",
        "jpeg" to "image/jpeg",
        "gif" to "image/gif",
        "webp" to "image/webp",
        "txt" to "text/plain",
        "md" to "text/markdown",
        "csv" to "text/csv",
        "json" to "application/json",
        "zip" to "application/zip",
        "docx" to "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xlsx" to "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "pptx" to "application/vnd.openxmlformats-officedocument.presentationml.presentation",
    )

    private val MIME_TO_DEFAULT_EXT: Map<String, String> = mapOf(
        "image/png" to "png",
        "image/jpeg" to "jpg",
        "image/jpg" to "jpg",
        "image/gif" to "gif",
        "image/webp" to "webp",
        "text/plain" to "txt",
        "text/markdown" to "md",
        "text/x-markdown" to "md",
        "text/csv" to "csv",
        "text/comma-separated-values" to "csv",
        "application/json" to "json",
        "application/zip" to "zip",
        "application/x-zip-compressed" to "zip",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document" to "docx",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" to "xlsx",
        "application/vnd.openxmlformats-officedocument.presentationml.presentation" to "pptx",
    )

    fun managedRoot(context: Context): File {
        // Tauri's app_data_dir() on Android is the app root (/data/user/0/<pkg>),
        // so Rust's `app_data_dir().join("files/mobile-files")` resolves to `context.filesDir/mobile-files`.
        val dir = File(context.filesDir, "mobile-files").canonicalFile
        dir.mkdirs()
        return dir
    }

    fun sanitizeFileName(raw: String, fallbackExt: String? = null): String {
        var name = raw
            .substringAfterLast('/')
            .substringAfterLast('\\')
            .replace(Regex("[\\x00-\\x1f]"), "_")
            .trim()
            .take(160)
        if (name.isBlank() || name == "." || name == "..") {
            name = "document"
        }
        val currentExt = name.substringAfterLast('.', "").lowercase()
        if ((currentExt.isEmpty() || currentExt == name.lowercase()) && !fallbackExt.isNullOrBlank()) {
            name = "$name.$fallbackExt"
        }
        return name
    }

    fun normalizeMime(rawMime: String?): String? {
        val cleaned = rawMime?.substringBefore(';')?.trim()?.lowercase()?.takeIf { it.isNotEmpty() } ?: return null
        return when (cleaned) {
            "image/jpg" -> "image/jpeg"
            "text/x-markdown" -> "text/markdown"
            "text/comma-separated-values" -> "text/csv"
            "application/x-zip-compressed" -> "application/zip"
            else -> cleaned
        }
    }

    fun describeContentUris(
        context: Context,
        uris: List<Uri>,
        fallbackMime: String? = null,
    ): JSArray {
        val items = JSArray()
        val resolver = context.contentResolver
        for (uri in uris.take(MAX_BATCH_COUNT)) {
            var displayName = "document"
            try {
                if (uri.scheme == "content") {
                    resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { cursor ->
                        if (cursor.moveToFirst()) {
                            displayName = cursor.getString(0) ?: displayName
                        }
                    }
                }
            } catch (_: Exception) {
                // Fall back to default placeholder label; actual import reports exact error.
            }
            val resolvedMime = normalizeMime(
                try { resolver.getType(uri) } catch (_: Exception) { null },
            ) ?: normalizeMime(fallbackMime) ?: ""
            val inferredExt = resolvedMime.takeIf { it.isNotEmpty() }?.let { MIME_TO_DEFAULT_EXT[it] }
            val name = sanitizeFileName(displayName, inferredExt)
            items.put(
                JSObject()
                    .put("name", name)
                    .put("mime", resolvedMime),
            )
        }
        return items
    }

    fun importContentUris(
        context: Context,
        managedRoot: File,
        uris: List<Uri>,
        skillOnly: Boolean = false,
        fallbackMime: String? = null,
    ): MobileImportBatch {
        val files = JSArray()
        val errors = JSArray()
        val unsupported = JSArray()
        val unsupportedSeen = LinkedHashSet<String>()

        if (uris.size > MAX_BATCH_COUNT) {
            errors.put("一次最多导入 $MAX_BATCH_COUNT 个文件（本次共 ${uris.size} 个）")
        }

        val importsDir = File(managedRoot, "imports").apply { mkdirs() }
        val resolver = context.contentResolver
        var total = 0L

        for (uri in uris.take(MAX_BATCH_COUNT)) {
            var target: File? = null
            try {
                require(uri.scheme == "content") { "仅支持通过 Android content:// 授权读取文件" }
                var displayName = "document"
                var declaredSize = -1L
                resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE), null, null, null)?.use { cursor ->
                    if (cursor.moveToFirst()) {
                        displayName = cursor.getString(0) ?: displayName
                        if (!cursor.isNull(1)) declaredSize = cursor.getLong(1)
                    }
                }
                val resolvedMime = normalizeMime(resolver.getType(uri)) ?: normalizeMime(fallbackMime)
                val inferredExt = resolvedMime?.let { MIME_TO_DEFAULT_EXT[it] }
                val name = sanitizeFileName(displayName, inferredExt)
                val ext = name.substringAfterLast('.', "").lowercase()
                val mime = SUPPORTED_EXT_TO_MIME[ext]
                if (mime == null) {
                    val label = resolvedMime ?: if (ext.isNotEmpty()) ".$ext" else name
                    if (unsupportedSeen.add(label)) {
                        unsupported.put(label)
                    }
                    error("不支持的文件类型 ($label): $name；当前支持 PNG/JPEG/GIF/WebP、TXT/MD/CSV/JSON、DOCX/XLSX/PPTX")
                }
                if ((ext == "zip") != skillOnly) {
                    val label = resolvedMime ?: "application/zip"
                    if (unsupportedSeen.add(label)) {
                        unsupported.put(label)
                    }
                    error("ZIP 压缩包仅支持通过 Skills 导入")
                }
                require(declaredSize <= SINGLE_LIMIT) { "$name 超过单文件 20 MiB 限制" }
                require(declaredSize < 0 || total + declaredSize <= BATCH_LIMIT) { "总大小超过 50 MiB 限制" }

                val documentDir = File(importsDir, UUID.randomUUID().toString())
                check(documentDir.mkdir()) { "无法创建应用私有附件目录" }
                target = File(documentDir, name)

                var count = 0L
                resolver.openInputStream(uri)?.use { input ->
                    target.outputStream().use { output ->
                        count = copyMobileFile(input, output, SINGLE_LIMIT, BATCH_LIMIT, total) { importsDir.usableSpace }
                    }
                } ?: error("ContentResolver 未返回可读数据流（文件授权可能已失效）")

                val fileJson = finalizeImportedFile(target, name, mime, count)
                total += count
                files.put(fileJson)
            } catch (ex: Exception) {
                cleanupTarget(target)
                errors.put("${ex.javaClass.simpleName}: ${ex.message ?: "导入失败"}")
            }
        }

        return MobileImportBatch(files = files, errors = errors, unsupportedMimeTypes = unsupported)
    }

    fun importLocalPhotoFile(managedRoot: File, tempPhotoFile: File): JSObject {
        val importsDir = File(managedRoot, "imports").apply { mkdirs() }
        var target: File? = null
        try {
            require(tempPhotoFile.isFile && tempPhotoFile.length() > 0L) { "拍照未生成有效图片文件" }
            require(tempPhotoFile.length() <= SINGLE_LIMIT) { "照片超过单文件 20 MiB 上限，请调低相机分辨率后重试" }
            check(importsDir.usableSpace > tempPhotoFile.length() + 1024 * 1024) { "设备可用存储空间不足（需预留至少 1 MiB）" }

            val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
            BitmapFactory.decodeFile(tempPhotoFile.path, bounds)
            require(bounds.outWidth > 0 && bounds.outHeight > 0) { "无法解析拍摄的图片内容" }

            val decodedMime = normalizeMime(bounds.outMimeType) ?: "image/jpeg"
            val ext = MIME_TO_DEFAULT_EXT[decodedMime]?.takeIf { SUPPORTED_EXT_TO_MIME[it]?.startsWith("image/") == true }
                ?: error("不支持的相机输出格式: $decodedMime")
            val mime = SUPPORTED_EXT_TO_MIME.getValue(ext)
            val name = "camera-${System.currentTimeMillis()}.$ext"

            val documentDir = File(importsDir, UUID.randomUUID().toString())
            check(documentDir.mkdir()) { "无法创建应用私有附件目录" }
            target = File(documentDir, name)

            var count = 0L
            tempPhotoFile.inputStream().use { input ->
                target.outputStream().use { output ->
                    count = copyMobileFile(input, output, SINGLE_LIMIT, BATCH_LIMIT, 0L) { importsDir.usableSpace }
                }
            }
            return finalizeImportedFile(target, name, mime, count)
        } catch (ex: Exception) {
            cleanupTarget(target)
            throw ex
        }
    }

    fun deleteImportedFile(managedRoot: File, rawPath: String): Boolean {
        if (rawPath.isBlank()) return false
        val importsRoot = File(managedRoot, "imports").canonicalFile
        val target = File(rawPath).canonicalFile
        if (!target.path.startsWith(importsRoot.path + File.separator)) {
            return false
        }
        val deleted = target.delete()
        File("${target.path}.metadata.json").delete()
        val parent = target.parentFile
        if (parent != null && parent != importsRoot && parent.listFiles().isNullOrEmpty()) {
            parent.delete()
        }
        return deleted
    }

    private fun finalizeImportedFile(target: File, name: String, mime: String, count: Long): JSObject {
        var thumbnail: String? = null
        if (mime.startsWith("image/")) {
            val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
            BitmapFactory.decodeFile(target.path, bounds)
            require(bounds.outWidth > 0 && bounds.outHeight > 0) { "无效的图片编码" }
            val actualMime = normalizeMime(bounds.outMimeType)
            require(actualMime == mime) { "图片实际格式 ($actualMime) 与扩展名 ($mime) 不一致" }
            val opts = BitmapFactory.Options().apply {
                inSampleSize = maxOf(1, maxOf(bounds.outWidth, bounds.outHeight) / 192)
            }
            BitmapFactory.decodeFile(target.path, opts)?.let { bitmap ->
                val out = ByteArrayOutputStream()
                bitmap.compress(Bitmap.CompressFormat.PNG, 100, out)
                bitmap.recycle()
                thumbnail = "data:image/png;base64," + Base64.encodeToString(out.toByteArray(), Base64.NO_WRAP)
            }
        }
        val metadata = JSObject()
            .put("name", name)
            .put("mime", mime)
            .put("size", count)
            .put("thumbnail", thumbnail)
        File("${target.path}.metadata.json").writeText(metadata.toString(), Charsets.UTF_8)
        return JSObject()
            .put("path", target.path)
            .put("name", name)
            .put("mime", mime)
            .put("size", count)
            .put("thumbnail", thumbnail)
    }

    private fun cleanupTarget(target: File?) {
        if (target == null) return
        File("${target.path}.metadata.json").delete()
        target.delete()
        val parent = target.parentFile
        if (parent != null && parent.listFiles().isNullOrEmpty()) {
            parent.delete()
        }
    }
}
