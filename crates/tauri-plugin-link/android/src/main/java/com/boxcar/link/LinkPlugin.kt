package com.boxcar.link

import android.Manifest
import android.app.Activity
import android.content.Context
import android.content.pm.PackageManager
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
import androidx.activity.result.ActivityResult
import app.tauri.PermissionState
import app.tauri.annotation.ActivityCallback
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.Permission
import app.tauri.annotation.PermissionCallback
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Channel
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import com.google.zxing.client.android.Intents
import com.google.zxing.integration.android.IntentIntegrator
import java.net.Inet4Address
import java.net.InetAddress

// Spelled out: the constant only exists from compileSdk 37.
private const val LOCAL_NETWORK_PERMISSION = "android.permission.ACCESS_LOCAL_NETWORK"
private const val LOCAL_NETWORK = "localNetwork"
private const val LOCAL_NETWORK_SDK = 37
private const val DEFAULT_TIMEOUT_MS = 60_000

// For hosting. Spelled out, so one list serves every Android version.
private const val NEARBY_PERMISSION = "android.permission.NEARBY_WIFI_DEVICES"
private const val NEARBY = "nearbyWifi"
private const val LOCATION = "location"
private const val NEARBY_SDK = 33

private const val CAMERA = "camera"
private const val NO_CAMERA =
    "Boxcar may not use the camera. Allow it in the phone's settings, under Apps, Boxcar, " +
        "Permissions. Or type the key."

@InvokeArg
class HostArgs {
    lateinit var ssid: String
    lateinit var passphrase: String
    var onEvent: Channel? = null
}

@InvokeArg
class JoinArgs {
    lateinit var ssid: String
    lateinit var passphrase: String
    var bssid: String? = null
    var timeoutMs: Int? = null
    var onEvent: Channel? = null
}

/**
 * Joins the laptop's Wi-Fi network and ties this app's sockets to it, or has
 * this phone host one instead ([Host]). Never both at once. It also reads
 * the other device's QR code ([scan]).
 *
 * One rule keeps traffic off other networks: once the app is tied to the link,
 * only `leave` unties it. A lost link leaves the app tied to a dead network.
 *
 * All state is touched on the main thread only.
 */
@TauriPlugin(
    permissions = [
        Permission(strings = [LOCAL_NETWORK_PERMISSION], alias = LOCAL_NETWORK),
        Permission(strings = [NEARBY_PERMISSION], alias = NEARBY),
        Permission(
            strings = [
                Manifest.permission.ACCESS_FINE_LOCATION,
                Manifest.permission.ACCESS_COARSE_LOCATION,
            ],
            alias = LOCATION
        ),
        Permission(strings = [Manifest.permission.CAMERA], alias = CAMERA),
    ]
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
    /** Whether the process is tied to a joined network, live or lost. */
    private var tied = false
    private var hostEvents: Channel? = null
    private val host = Host(activity.applicationContext, main) { type, address ->
        emitHost(type, address)
    }
    /** A `join` waiting for the hosted network to come down. */
    private var waitingJoin: Invoke? = null
    /** A `host` waiting for the person to answer the permission question. */
    private var askingHost: Invoke? = null

    @Command
    fun join(invoke: Invoke) {
        if (Build.VERSION.SDK_INT >= LOCAL_NETWORK_SDK &&
            getPermissionState(LOCAL_NETWORK) != PermissionState.GRANTED
        ) {
            requestPermissionForAlias(LOCAL_NETWORK, invoke, "localNetworkAnswered")
        } else {
            main.post { stopHostingThenConnect(invoke) }
        }
    }

    @PermissionCallback
    fun localNetworkAnswered(invoke: Invoke) {
        if (getPermissionState(LOCAL_NETWORK) == PermissionState.GRANTED) {
            main.post { stopHostingThenConnect(invoke) }
        } else {
            invoke.reject("Boxcar may not use the local network", "permission_denied")
        }
    }

    /**
     * Opens the scanner and resolves with the `text` of the first QR code, or
     * without it if the person went back. All on this phone.
     */
    @Command
    fun scan(invoke: Invoke) {
        if (getPermissionState(CAMERA) == PermissionState.GRANTED) {
            openScanner(invoke)
        } else {
            requestPermissionForAlias(CAMERA, invoke, "cameraAnswered")
        }
    }

    @PermissionCallback
    fun cameraAnswered(invoke: Invoke) {
        if (getPermissionState(CAMERA) == PermissionState.GRANTED) {
            openScanner(invoke)
        } else {
            invoke.reject(NO_CAMERA, "permission_denied")
        }
    }

    private fun openScanner(invoke: Invoke) {
        val intent = IntentIntegrator(activity)
            .setDesiredBarcodeFormats(IntentIntegrator.QR_CODE)
            .setPrompt("Point the camera at the code on the other device")
            .setBeepEnabled(false)
            .setOrientationLocked(false)
            .createScanIntent()
        startActivityForResult(invoke, intent, "scanned")
    }

    // A camera that does not open is reported by the scanner itself, on its screen.
    @ActivityCallback
    fun scanned(invoke: Invoke, result: ActivityResult) {
        val data = result.data
        if (data?.getBooleanExtra(Intents.Scan.MISSING_CAMERA_PERMISSION, false) == true) {
            invoke.reject(NO_CAMERA, "permission_denied")
            return
        }
        val text = IntentIntegrator.parseActivityResult(result.resultCode, data)?.contents
        invoke.resolve(JSObject().apply { put("text", text) })
    }

    @Command
    fun leave(invoke: Invoke) {
        main.post {
            cancelWaitingJoin("leave was called")
            leaveNow()
            invoke.resolve()
        }
    }

    private fun leaveNow() {
        end("cancelled", "leave was called")
        connectivity.bindProcessToNetwork(null)
        tied = false
        emit("left")
    }

    @Command
    fun host(invoke: Invoke) {
        main.post {
            cancelAskingHost("another host replaced this one")
            val missing = missingForHosting()
            if (missing.isEmpty()) {
                startHosting(invoke)
            } else {
                askingHost = invoke
                requestPermissionForAliases(missing.toTypedArray(), invoke, "hostAnswered")
            }
        }
    }

    @PermissionCallback
    fun hostAnswered(invoke: Invoke) {
        main.post {
            // Otherwise `unhost`, `join` or another `host` came first and rejected it.
            if (askingHost !== invoke) return@post
            askingHost = null
            val missing = missingForHosting()
            when {
                missing.isEmpty() -> startHosting(invoke)
                LOCATION in missing -> invoke.reject(
                    "To make a network, Android needs Boxcar to have precise location. " +
                        "Allow it in the app's settings, under Permissions.",
                    "permission_denied"
                )
                else -> invoke.reject(
                    "To make a network, allow Boxcar \"Nearby devices\" in the app's " +
                        "settings, under Permissions.",
                    "permission_denied"
                )
            }
        }
    }

    @Command
    fun unhost(invoke: Invoke) {
        main.post {
            cancelAskingHost("unhost was called")
            host.stop("cancelled", "unhost was called") { removed ->
                if (removed) {
                    invoke.resolve()
                } else {
                    invoke.reject(
                        "Could not stop the network. Turn Wi-Fi off to end it.",
                        "remove_failed"
                    )
                }
            }
        }
    }

    /** The aliases still to be granted before this phone can host. */
    private fun missingForHosting(): List<String> {
        fun denied(permission: String) =
            activity.checkSelfPermission(permission) != PackageManager.PERMISSION_GRANTED

        val missing = mutableListOf<String>()
        if (Build.VERSION.SDK_INT >= NEARBY_SDK) {
            if (denied(NEARBY_PERMISSION)) missing.add(NEARBY)
        } else if (denied(Manifest.permission.ACCESS_FINE_LOCATION)) {
            missing.add(LOCATION)
        }
        if (Build.VERSION.SDK_INT >= LOCAL_NETWORK_SDK && denied(LOCAL_NETWORK_PERMISSION)) {
            missing.add(LOCAL_NETWORK)
        }
        return missing
    }

    private fun startHosting(invoke: Invoke) {
        val args: HostArgs
        try {
            args = invoke.parseArgs(HostArgs::class.java)
        } catch (e: Exception) {
            // Not the message: it could quote the passphrase.
            invoke.reject("The network name or password is not valid", "invalid")
            return
        }
        args.onEvent?.let { hostEvents = it }
        cancelWaitingJoin("host was called")
        host.start(args.ssid, args.passphrase, invoke) {
            // Only now that hosting can go ahead: end a joined link.
            if (session != null || tied) leaveNow()
        }
    }

    private fun stopHostingThenConnect(invoke: Invoke) {
        cancelAskingHost("join was called")
        cancelWaitingJoin("another join replaced this one")
        if (!host.active) {
            host.clear()
            connect(invoke)
            return
        }
        waitingJoin = invoke
        host.stop("cancelled", "join was called") {
            if (waitingJoin === invoke) {
                waitingJoin = null
                connect(invoke)
            }
        }
    }

    private fun cancelWaitingJoin(reason: String) {
        waitingJoin?.reject(reason, "cancelled")
        waitingJoin = null
    }

    private fun cancelAskingHost(reason: String) {
        askingHost?.reject(reason, "cancelled")
        askingHost = null
    }

    // A permission that this Android version does not use counts as granted.
    override fun getPermissionStates(): Map<String, PermissionState> {
        val states = super.getPermissionStates().toMutableMap()
        if (Build.VERSION.SDK_INT < LOCAL_NETWORK_SDK) {
            states[LOCAL_NETWORK] = PermissionState.GRANTED
        }
        if (Build.VERSION.SDK_INT < NEARBY_SDK) {
            states[NEARBY] = PermissionState.GRANTED
        } else {
            states[LOCATION] = PermissionState.GRANTED
        }
        return states
    }

    // The form without an argument spares this library a dependency on appcompat.
    @Suppress("OVERRIDE_DEPRECATION")
    override fun onDestroy() {
        if (activity.isFinishing) {
            cancelAskingHost("the app is closing")
            cancelWaitingJoin("the app is closing")
            host.destroy()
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
            if (connectivity.bindProcessToNetwork(network)) {
                tied = true
            } else {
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

    private fun emitHost(type: String, address: String? = null) {
        val event = JSObject().apply {
            put("type", type)
            address?.let { put("info", JSObject().apply { put("address", it) }) }
        }
        hostEvents?.send(event) // Rust
        trigger("host", event) // the interface
    }
}
