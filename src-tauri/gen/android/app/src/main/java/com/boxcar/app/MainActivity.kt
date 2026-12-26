package com.boxcar.app

import android.graphics.Color
import android.graphics.drawable.ColorDrawable
import android.graphics.drawable.LayerDrawable
import android.os.Bundle
import android.view.Gravity
import android.view.View
import android.webkit.WebView
import androidx.activity.SystemBarStyle
import androidx.activity.enableEdgeToEdge
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat

// --bg (sea) and --paper (the bottom desk) of src/styles.css.
private val SKY = Color.parseColor("#0E3342")
private val PAPER = Color.parseColor("#15242B")

class MainActivity : TauriActivity() {
  override fun onCreate(savedInstanceState: Bundle?) {
    // the page is always dark, so the system's icons are always light
    val bars = SystemBarStyle.dark(Color.TRANSPARENT)
    enableEdgeToEdge(bars, bars)
    super.onCreate(savedInstanceState)
    keepClearOfSystemBars()
  }

  // An app's screen, not a web page: no edge stretch, side bars or zoom. Lists still scroll.
  override fun onWebViewCreate(webView: WebView) {
    super.onWebViewCreate(webView)
    webView.overScrollMode = View.OVER_SCROLL_NEVER
    webView.isVerticalScrollBarEnabled = false
    webView.isHorizontalScrollBarEnabled = false
    webView.settings.setSupportZoom(false)
  }

  // The WebView does not reliably report env(safe-area-inset-*), so the view that
  // holds it is padded instead and the page never reaches under the status bar,
  // camera cutout, navigation bar or keyboard.
  private fun keepClearOfSystemBars() {
    val content = findViewById<View>(android.R.id.content)
    ViewCompat.setOnApplyWindowInsetsListener(content) { view, insets ->
      val edge = insets.getInsets(
        WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout()
      )
      val keyboard = insets.getInsets(WindowInsetsCompat.Type.ime()).bottom
      view.setPadding(edge.left, edge.top, edge.right, maxOf(edge.bottom, keyboard))
      // sea behind the status bar, paper behind the navigation bar
      view.background = LayerDrawable(arrayOf(ColorDrawable(SKY), ColorDrawable(PAPER))).apply {
        setLayerGravity(1, Gravity.BOTTOM or Gravity.FILL_HORIZONTAL)
        setLayerHeight(1, edge.bottom)
      }
      WindowInsetsCompat.CONSUMED
    }
  }
}
