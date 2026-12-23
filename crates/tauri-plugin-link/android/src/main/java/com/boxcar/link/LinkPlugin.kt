package com.boxcar.link

import android.app.Activity
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Plugin

/** Joins the laptop's Wi-Fi network. A stub: no commands yet. */
@TauriPlugin
class LinkPlugin(activity: Activity) : Plugin(activity)
