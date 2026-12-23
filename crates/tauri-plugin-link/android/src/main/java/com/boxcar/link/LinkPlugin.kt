package com.boxcar.link

import android.app.Activity
import android.content.Context
import android.net.ConnectivityManager
import android.net.LinkProperties
import android.net.MacAddress
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import android.net.wifi.WifiNetworkSpecifier
import android.os.Build
import android.os.Handler
import android.os.Looper
import app.tauri.PermissionState
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.Permission
import app.tauri.annotation.PermissionCallback
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Channel
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.net.Inet4Address
import java.net.InetAddress

// Spelled out: the constant only exists from compileSdk 37.
private const val LOCAL_NETWORK_PERMISSION = "android.permission.ACCESS_LOCAL_NETWORK"
private const val LOCAL_NETWORK = "localNetwork"
private const val LOCAL_NETWORK_SDK = 37
private const val DEFAULT_TIMEOUT_MS = 60_000

@InvokeArg
class JoinArgs {
    lateinit var ssid: String
    lateinit var passphrase: String
    var bssid: String? = null
    var timeoutMs: Int? = null
    var onEvent: Channel? = null
}

/**
 * Joins the laptop's Wi-Fi network and ties this app's sockets to it.
 *
 * One rule keeps traffic off other networks: once the app is tied to the link,
 * only `leave` unties it. A lost link leaves the app tied to a dead network.
 *
 * All state is touched on the main thread only.
 */
@TauriPlugin(
    permissions = [Permission(strings = [LOCAL_NETWORK_PERMISSION], alias = LOCAL_NETWORK)]
)
class LinkPlugin(private val activity: Activity) : Plugin(activity) {
    /** One request to the system, from `join` until it is given up. */
    private class Session(val ssid: String, var pending: Invoke?) {
        lateinit var callback: ConnectivityManager.NetworkCallback
        var network: Network? = null
        var info: JSObject? = null
    }

    private val main = Handler(Looper.getMainLooper())
    private val connectivity =
        activity.applicationContext.getSystemService(Context.CONNECTIVITY_SERVICE)
            as ConnectivityManager
    private var session: Session? = null
    private var events: Channel? = null

    @Command
    fun join(invoke: Invoke) {
        if (Build.VERSION.SDK_INT >= LOCAL_NETWORK_SDK &&
            getPermissionState(LOCAL_NETWORK) != PermissionState.GRANTED
        ) {
            requestPermissionForAlias(LOCAL_NETWORK, invoke, "localNetworkAnswered")
        } else {
            main.post { connect(invoke) }
        }
    }

    @PermissionCallback
    fun localNetworkAnswered(invoke: Invoke) {
        if (getPermissionState(LOCAL_NETWORK) == PermissionState.GRANTED) {
            main.post { connect(invoke) }
        } else {
            invoke.reject("Boxcar may not use the local network", "permission_denied")
        }
    }

    @Command
    fun leave(invoke: Invoke) {
        main.post {
            end("cancelled", "leave was called")
            connectivity.bindProcessToNetwork(null)
            emit("left")
            invoke.resolve()
        }
    }

    // Below Android 17 there is no such permission, so it counts as granted.
    override fun getPermissionStates(): Map<String, PermissionState> =
        if (Build.VERSION.SDK_INT >= LOCAL_NETWORK_SDK) super.getPermissionStates()
        else mapOf(LOCAL_NETWORK to PermissionState.GRANTED)

    // The form without an argument spares this library a dependency on appcompat.
    @Suppress("OVERRIDE_DEPRECATION")
    override fun onDestroy() {
        if (activity.isFinishing) {
            end("cancelled", "the app is closing")
            connectivity.bindProcessToNetwork(null)
        }
    }

    private fun connect(invoke: Invoke) {
        val args: JoinArgs
        val request: NetworkRequest
        try {
            args = invoke.parseArgs(JoinArgs::class.java)
            val wifi = WifiNetworkSpecifier.Builder()
                .setSsid(args.ssid)
                .setWpa2Passphrase(args.passphrase)
            args.bssid?.let { wifi.setBssid(MacAddress.fromString(it)) }
            request = NetworkRequest.Builder()
                .addTransportType(NetworkCapabilities.TRANSPORT_WIFI)
                // The laptop's network gives no internet, and must not need to.
                .removeCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
                .setNetworkSpecifier(wifi.build())
                .build()
        } catch (e: Exception) {
            // Not the message: it could quote the passphrase.
            invoke.reject("The network name, password or address is not valid", "invalid")
            return
        }
        args.onEvent?.let { events = it }

        session?.let {
            val info = it.info
            if (it.ssid == args.ssid && info != null) {
                invoke.resolve(info)
                return
            }
            val wasUp = info != null
            end("cancelled", "another join replaced this one")
            if (wasUp) emit("lost")
        }

        val next = Session(args.ssid, invoke)
        next.callback = callbackFor(next)
        session = next
        try {
            connectivity.requestNetwork(
                request, next.callback, main, args.timeoutMs ?: DEFAULT_TIMEOUT_MS
            )
        } catch (e: RuntimeException) {
            session = null
            invoke.reject("Android refused the request: ${e.message}", "refused")
        }
    }

    private fun callbackFor(own: Session) = object : ConnectivityManager.NetworkCallback() {
        override fun onAvailable(network: Network) {
            if (session !== own) return
            own.network = network
            // Covers every socket opened from now on, Java's and Rust's alike.
            if (!connectivity.bindProcessToNetwork(network)) {
                end("bind_failed", "Could not tie the app to the network (is a VPN on?)")
            }
        }

        // Always follows onAvailable, and brings the addresses.
        override fun onLinkPropertiesChanged(network: Network, properties: LinkProperties) {
            if (session !== own || own.network != network || own.info != null) return
            val info = describe(own.ssid, network, properties)
            own.info = info
            emit("joined", info)
            own.pending?.resolve(info)
            own.pending = null
        }

        override fun onLost(network: Network) {
            if (session !== own || own.network != network) return
            val wasUp = own.info != null
            // Stays tied to the dead network, so nothing moves elsewhere.
            end("unavailable", "The network went away")
            if (wasUp) emit("lost")
        }

        override fun onUnavailable() {
            if (session !== own) return
            end("unavailable", "Declined, not found, or the password is wrong")
        }
    }

    /** Gives up the current request. Does not untie the app. */
    private fun end(code: String, reason: String) {
        val old = session ?: return
        session = null
        try {
            connectivity.unregisterNetworkCallback(old.callback)
        } catch (e: IllegalArgumentException) {
            // The system already dropped it, after onUnavailable.
        }
        old.pending?.reject(reason, code)
    }

    private fun describe(ssid: String, network: Network, properties: LinkProperties): JSObject {
        val local = properties.linkAddresses.map { it.address }.firstOrNull { it is Inet4Address }
        val server: InetAddress? =
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) properties.dhcpServerAddress
            else null
        val host = server ?: properties.routes
            .mapNotNull { it.gateway }
            .firstOrNull { it is Inet4Address && !it.isAnyLocalAddress }

        return JSObject().apply {
            put("ssid", ssid)
            put("networkHandle", network.networkHandle)
            put("localAddress", local?.hostAddress)
            put("hostAddress", host?.hostAddress)
        }
    }

    private fun emit(type: String, link: JSObject? = null) {
        val event = JSObject().apply {
            put("type", type)
            link?.let { put("link", it) }
        }
        events?.send(event) // Rust
        trigger("state", event) // the interface
    }
}
