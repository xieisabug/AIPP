package com.xieisabug.aipp

import android.content.Intent
import android.content.pm.PackageManager
import android.os.Bundle
import android.os.SystemClock
import android.util.Log
import android.view.View
import android.view.ViewGroup
import android.webkit.WebView
import android.widget.ImageView
import androidx.activity.OnBackPressedCallback
import androidx.activity.enableEdgeToEdge
import androidx.core.app.ActivityCompat
import androidx.core.splashscreen.SplashScreen.Companion.installSplashScreen
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import androidx.webkit.WebViewCompat
import androidx.webkit.WebViewFeature
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicInteger

class MainActivity : TauriActivity() {
  // Rust calls this over JNI. The WebView has no command to export a paired device token.
  @androidx.annotation.Keep
  fun hostBridgeCredential(id: String): String = HostBridgePlugin(this).readPair(id)

  override val handleBackNavigation: Boolean = false
  private var appWebView: WebView? = null
  private var backPending = false
  private var backCallback: OnBackPressedCallback? = null

  private var launchLogo: ImageView? = null
  private val dismissLaunchScreen = Runnable {
    launchLogo?.let { (it.parent as? ViewGroup)?.removeView(it) }
    launchLogo = null
  }

  private val permissionSeq = AtomicInteger(2100)
  private val permissionCallbacks = ConcurrentHashMap<Int, (Boolean) -> Unit>()

  private val ipcExecutor = Executors.newSingleThreadExecutor { task ->
    Thread(task, "AippIpc").apply { isDaemon = true }
  }
  private external fun initCertificateVerifier(context: android.content.Context)

  fun markWebViewReady() {
    runOnUiThread {
      if (launchLogo == null) return@runOnUiThread
      val view = appWebView ?: return@runOnUiThread
      view.postVisualStateCallback(0, object : WebView.VisualStateCallback() {
        override fun onComplete(requestId: Long) {
          window.decorView.removeCallbacks(dismissLaunchScreen)
          dismissLaunchScreen.run()
        }
      })
    }
  }

  fun setBackGestureInterceptEnabled(enabled: Boolean) {
    runOnUiThread {
      backCallback?.isEnabled = enabled
    }
  }

  fun requestRuntimePermission(permission: String, callback: (Boolean) -> Unit) {
    val requestCode = permissionSeq.incrementAndGet()
    permissionCallbacks[requestCode] = callback
    runOnUiThread {
      ActivityCompat.requestPermissions(this, arrayOf(permission), requestCode)
    }
  }

  override fun onRequestPermissionsResult(
    requestCode: Int,
    permissions: Array<out String>,
    grantResults: IntArray,
  ) {
    val callback = permissionCallbacks.remove(requestCode)
    if (callback != null) {
      val granted = grantResults.isNotEmpty() && grantResults[0] == PackageManager.PERMISSION_GRANTED
      callback(granted)
      return
    }
    super.onRequestPermissionsResult(requestCode, permissions, grantResults)
  }

  fun dispatchWebViewEvent(eventName: String, detailJson: String? = null) {
    runOnUiThread {
      val script = if (detailJson != null) {
        "window.dispatchEvent(new CustomEvent('$eventName', { detail: $detailJson }))"
      } else {
        "window.dispatchEvent(new CustomEvent('$eventName'))"
      }
      appWebView?.evaluateJavascript(script, null)
    }
  }

  private fun notifyWebViewIncomingIntent() {
    dispatchWebViewEvent("aipp:mobile-incoming-intent")
  }

  override fun onWebViewCreate(webView: WebView) {
    appWebView = webView
    webView.setBackgroundColor(getColor(R.color.splash_background))
    initCertificateVerifier(applicationContext)
    super.onWebViewCreate(webView)
    MobileIntentRouter.setOnPendingAdded { notifyWebViewIncomingIntent() }
  }

  override fun setContentView(view: View?) {
    // Wry calls onWebViewCreate BEFORE adding its legacy Java IPC interface.
    // setContentView follows that registration, while its initial loadUrl is
    // still queued on the UI thread. Replace the bridge at this final boundary.
    if (view is RustWebView) installFrameAwareIpc(view)
    super.setContentView(view)
  }

  private fun installFrameAwareIpc(webView: RustWebView) {
    // addJavascriptInterface is exposed to every frame, including sandboxed
    // srcdoc. Use the frame-aware WebMessage API before the first navigation.
    check(WebViewFeature.isFeatureSupported(WebViewFeature.WEB_MESSAGE_LISTENER)) {
      "AIPP IPC initialization failed: Android System WebView lacks WEB_MESSAGE_LISTENER; update System WebView"
    }
    webView.removeJavascriptInterface("ipc")
    WebViewCompat.addWebMessageListener(webView, "ipc", setOf("*")) { view, message, sourceOrigin, isMainFrame, _ ->
      val host = sourceOrigin.host.orEmpty()
      val trustedHost = host == "tauri.localhost" || host == "localhost" || host == "127.0.0.1"
      val developmentHost = BuildConfig.DEBUG && (host.startsWith("192.168.") || host.startsWith("10.") ||
        Regex("^172\\.(1[6-9]|2[0-9]|3[01])\\.").containsMatchIn(host))
      if (!isMainFrame || sourceOrigin.scheme !in listOf("http", "https") || (!trustedHost && !developmentHost)) {
        Log.w("AippSecurity", "Rejected IPC from non-main or untrusted frame: $sourceOrigin")
        return@addWebMessageListener
      }
      val body = message.data ?: return@addWebMessageListener
      val nativeView = view as RustWebView
      val id = nativeView.id
      val url = view.url ?: sourceOrigin.toString()
      ipcExecutor.execute { Rust.ipc(id, url, body) }
    }
  }

  override fun onNewIntent(intent: Intent) {
    super.onNewIntent(intent)
    setIntent(intent)
    MobileIntentRouter.handleIntent(this, intent)
  }

  override fun onResume() {
    super.onResume()
    // Re-sync icon contrast after rotation / process foreground (#151).
    SystemUiPlugin.reapply(this)
    MobileNativePlugin.onActivityResumed(this)
  }

  override fun onPause() {
    MobileNativePlugin.onActivityPaused(this)
    super.onPause()
  }

  override fun onDestroy() {
    window.decorView.removeCallbacks(dismissLaunchScreen)
    dismissLaunchScreen.run()
    MobileNativePlugin.onActivityDestroyed(this)
    MobileIntentRouter.setOnPendingAdded(null)
    permissionCallbacks.clear()
    ipcExecutor.shutdown()
    appWebView = null
    super.onDestroy()
  }

  override fun onCreate(savedInstanceState: Bundle?) {
    val splashScreen = installSplashScreen()
    enableEdgeToEdge()
    super.onCreate(savedInstanceState)
    // Wry replaces the activity's content with its WebView during startup.
    // Keep the still logo above that content until Chromium can draw the SVG.
    val decor = window.decorView as ViewGroup
    launchLogo = ImageView(this).apply {
      scaleType = ImageView.ScaleType.CENTER
      setImageResource(R.drawable.aipp_logo)
      setBackgroundColor(getColor(R.color.splash_background))
      importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
      decor.addView(this, ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT)
    }
    val splashDeadline = SystemClock.uptimeMillis() + 2000L
    splashScreen.setKeepOnScreenCondition {
      launchLogo != null && SystemClock.uptimeMillis() < splashDeadline
    }
    // The Activity already shows the same logo underneath. A system exit
    // animation can shrink the icon to an empty frame before revealing it.
    splashScreen.setOnExitAnimationListener { it.remove() }
    // A failed navigation must eventually reveal its own error page.
    decor.postDelayed(dismissLaunchScreen, 15_000L)

    MobileIntentRouter.handleIntent(this, intent)

    // Register before the asynchronously created WebView is ready, so an early
    // Back cannot destroy the Activity while the native runtime is starting.
    // Once React hydrates, MobileShell syncs isEnabled so root chat_ui hands
    // gesture back to Android's predictive back animation (#257).
    val callback = object : OnBackPressedCallback(true) {
      override fun handleOnBackPressed() {
        // App navigation uses React state, not WebView history. Going back in
        // bootstrap history can load tauri.localhost/ and render "Not Found".
        // Keep the Activity and WebView alive with the native runtime.
        val view = appWebView
        if (ViewCompat.getRootWindowInsets(window.decorView)?.isVisible(WindowInsetsCompat.Type.ime()) == true) {
          WindowInsetsControllerCompat(window, window.decorView).hide(WindowInsetsCompat.Type.ime())
          return
        }
        if (backPending) return
        if (view == null) { moveTaskToBack(true); return }
        backPending = true
        view.evaluateJavascript("window.__aippMobileBack ? window.__aippMobileBack() : false") { handled ->
          backPending = false
          if (handled != "true") moveTaskToBack(true)
        }
      }
    }
    backCallback = callback
    onBackPressedDispatcher.addCallback(this, callback)
  }
}
