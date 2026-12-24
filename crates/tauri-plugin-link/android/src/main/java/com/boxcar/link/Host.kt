package com.boxcar.link

import android.annotation.SuppressLint
import android.content.Context
import android.content.pm.PackageManager
import android.location.LocationManager
import android.net.wifi.WifiManager
import android.net.wifi.p2p.WifiP2pConfig
import android.net.wifi.p2p.WifiP2pGroup
import android.net.wifi.p2p.WifiP2pManager
import android.os.Build
import android.os.Handler
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import java.net.NetworkInterface

/** Networks of ours are named so. Only those are ever removed. */
private const val OWN_PREFIX = "DIRECT-bx-"
/** Where Android always puts the owner of a Wi-Fi Direct group. */
private const val OWNER_ADDRESS = "192.168.49.1"

private const val FORM_CHECK_MS = 300L
private const val FORM_CHECKS = 50 // 15 s for each band
private const val WATCH_MS = 2_000L
private const val WATCH_MISSES = 2
private const val REMOVE_CHECK_MS = 500L
private const val REMOVE_CHECKS = 12
/** How long a group asked for, but not yet seen, is waited for before giving up on it. */
private const val UNSEEN_CHECKS = 6
private const val BUSY_RETRIES = 3
private const val BUSY_WAIT_MS = 1_000L

/**
 * Hosts a network as the owner of a Wi-Fi Direct group. Others join it like any
 * WPA2 network. It gives them no internet.
 *
 * Main thread only. The caller has checked the permissions.
 */
@SuppressLint("MissingPermission", "NewApi")
class Host(
    private val context: Context,
    private val main: Handler,
    private val report: (type: String, address: String?) -> Unit
) {
    private class Attempt(val ssid: String, val passphrase: String, var pending: Invoke?) {
        var up = false
        var misses = 0
    }

    private val manager =
        context.getSystemService(Context.WIFI_P2P_SERVICE) as WifiP2pManager?
    private var channel: WifiP2pManager.Channel? = null
    private var current: Attempt? = null
    /** What was last reported: "started", "lost" or "stopped". */
    private var said = "stopped"

    /** The group asked for, until it is seen to be gone. */
    private var mine: String? = null
    /** Whether `mine` was ever seen to exist. */
    private var seen = false
    /** Non-null while a removal runs: what to do when it ends. */
    private var removing: MutableList<(Boolean) -> Unit>? = null

    /** Whether there is anything to stop. */
    val active: Boolean
        get() = current != null || mine != null || removing != null

    /**
     * Resolves `invoke` once the group exists and has its address. `ready` runs
     * when nothing rules hosting out, before the group is asked for.
     */
    fun start(ssid: String, passphrase: String, invoke: Invoke, ready: () -> Unit) {
        current?.let {
            if (it.up && it.ssid == ssid && it.passphrase == passphrase) {
                invoke.resolve(info())
                return
            }
        }
        if (!ssid.startsWith(OWN_PREFIX)) {
            invoke.reject("The network name is not valid", "invalid")
            return
        }
        val wifi = context.getSystemService(Context.WIFI_SERVICE) as WifiManager
        if (manager == null ||
            !context.packageManager.hasSystemFeature(PackageManager.FEATURE_WIFI_DIRECT)
        ) {
            invoke.reject(NO_DIRECT, "unsupported_device")
            return
        }
        if (!wifi.isWifiEnabled) {
            invoke.reject("Turn Wi-Fi on, then try again.", "wifi_off")
            return
        }

        val next = Attempt(ssid, passphrase, invoke)
        current?.let { drop(it, "cancelled", "another host replaced this one") }
        current = next
        remove { removed ->
            // A later `host` or `unhost` may have come while the old group went.
            if (current !== next) return@remove
            if (removed) {
                removeLeftover(next, ready)
            } else {
                fail(next, "busy", "The last network is still closing. Turn Wi-Fi off and on.")
            }
        }
    }

    /**
     * Ends hosting, and clears a reported loss. `done` gets false if the group
     * could not be removed.
     */
    fun stop(code: String, reason: String, done: (Boolean) -> Unit) {
        current?.let { drop(it, code, reason) }
        say("stopped")
        if (mine != null || removing != null) return remove(done)
        // Nothing known of, but a group of ours may have outlived an earlier run.
        query { group ->
            // A `host` that came meanwhile deals with it itself.
            if (current == null && group != null && isLeftover(group)) {
                mine = group.networkName
                seen = true
                remove(done)
            } else {
                done(true)
            }
        }
    }

    /** Forgets a reported loss, for when the app moves on. */
    fun clear() = say("stopped")

    private fun say(type: String, address: String? = null) {
        if (type == "stopped" && said == "stopped") return
        said = type
        report(type, address)
    }

    private fun isLeftover(group: WifiP2pGroup) =
        group.isGroupOwner && group.networkName?.startsWith(OWN_PREFIX) == true

    /** The app is closing: no time to wait for answers. */
    fun destroy() {
        current?.let { drop(it, "cancelled", "the app is closing") }
        val open = channel
        if (mine != null && open != null) manager?.removeGroup(open, null)
    }

    private fun drop(attempt: Attempt, code: String, reason: String) {
        if (current === attempt) current = null
        if (attempt.up) {
            attempt.up = false
            say("stopped")
        }
        attempt.pending?.reject(reason, code)
        attempt.pending = null
    }

    private fun fail(attempt: Attempt, code: String, reason: String) {
        if (current !== attempt) return
        drop(attempt, code, reason)
        remove {}
    }

    private fun open(): WifiP2pManager.Channel? {
        channel?.let { return it }
        channel = manager?.initialize(context, main.looper) {
            // Android dropped the channel, and with it any word about the group.
            channel = null
            // The service is gone, and the group with it. Answers will not come.
            mine = null
            val waiting = removing
            removing = null
            waiting?.forEach { it(true) }
            current?.let {
                if (it.up) lose(it) else fail(it, "failed", "Android stopped Wi-Fi Direct.")
            }
        }
        return channel
    }

    private fun query(answer: (WifiP2pGroup?) -> Unit) {
        val open = open() ?: return answer(null)
        try {
            manager!!.requestGroupInfo(open) { answer(it) }
        } catch (e: SecurityException) {
            answer(null)
        }
    }

    /** A group of ours that outlived the app is removed. Anyone else's is left alone. */
    private fun removeLeftover(own: Attempt, ready: () -> Unit) {
        if (open() == null) return fail(own, "unsupported_device", NO_DIRECT)
        query { group ->
            if (current !== own) return@query
            if (group == null) {
                ready()
                create(own, fiveGhz = true, busy = 0)
            } else if (isLeftover(group)) {
                mine = group.networkName
                seen = true
                remove { removed ->
                    if (current !== own) return@remove
                    if (removed) {
                        ready()
                        create(own, fiveGhz = true, busy = 0)
                    } else {
                        fail(own, "busy", "An old network would not close. Turn Wi-Fi off and on.")
                    }
                }
            } else {
                fail(
                    own, "busy",
                    "Wi-Fi Direct is in use by something else, such as screen casting. " +
                        "Turn that off, then try again."
                )
            }
        }
    }

    private fun create(own: Attempt, fiveGhz: Boolean, busy: Int) {
        val open = open() ?: return fail(own, "failed", "Android stopped Wi-Fi Direct.")
        val config: WifiP2pConfig
        try {
            config = WifiP2pConfig.Builder()
                .setNetworkName(own.ssid)
                .setPassphrase(own.passphrase)
                .setGroupOperatingBand(
                    if (fiveGhz) WifiP2pConfig.GROUP_OWNER_BAND_5GHZ
                    else WifiP2pConfig.GROUP_OWNER_BAND_AUTO
                )
                .build()
        } catch (e: RuntimeException) {
            // Not the message: it could quote the passphrase.
            return fail(own, "invalid", "The network name or password is not valid")
        }

        val listener = object : WifiP2pManager.ActionListener {
            override fun onSuccess() {
                // Only accepted so far. The group is real once it is seen.
                if (current === own) awaitGroup(own, fiveGhz, 0)
            }

            override fun onFailure(reason: Int) {
                if (current !== own) return
                mine = null
                when {
                    reason == WifiP2pManager.P2P_UNSUPPORTED ->
                        fail(own, "unsupported_device", NO_DIRECT)
                    reason == WifiP2pManager.BUSY && busy < BUSY_RETRIES ->
                        main.postDelayed({
                            if (current === own) create(own, fiveGhz, busy + 1)
                        }, BUSY_WAIT_MS)
                    reason == WifiP2pManager.BUSY -> fail(
                        own, "busy",
                        "Wi-Fi is busy. Turn off the phone's hotspot and screen casting, " +
                            "then try again."
                    )
                    fiveGhz -> create(own, fiveGhz = false, busy = 0)
                    else -> refused(own)
                }
            }
        }
        mine = own.ssid
        seen = false
        try {
            manager!!.createGroup(open, config, listener)
        } catch (e: SecurityException) {
            mine = null
            fail(own, "permission_denied", "Android did not allow Boxcar to make a network.")
        }
    }

    private fun refused(own: Attempt) {
        val location = context.getSystemService(Context.LOCATION_SERVICE) as LocationManager?
        // Android 13 and later never need it. Some phones before do.
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU &&
            location?.isLocationEnabled == false
        ) {
            fail(own, "location_off", "Turn Location on, then try again.")
        } else {
            fail(
                own, "failed",
                "The phone could not make a network. Turn off its hotspot, " +
                    "turn Wi-Fi off and on, then try again."
            )
        }
    }

    private fun isOurs(group: WifiP2pGroup?, ssid: String) =
        group != null && group.isGroupOwner && group.networkName == ssid

    /** Whether the group's own interface carries the address the app will listen on. */
    private fun addressed(group: WifiP2pGroup): Boolean = try {
        val name: String? = group.`interface`
        NetworkInterface.getNetworkInterfaces()?.asSequence().orEmpty()
            .filter { it.name == name }
            .flatMap { it.inetAddresses.asSequence() }
            .any { it.hostAddress == OWNER_ADDRESS }
    } catch (e: java.net.SocketException) {
        false
    }

    private fun awaitGroup(own: Attempt, fiveGhz: Boolean, checks: Int) {
        query { group ->
            if (current !== own) return@query
            if (isOurs(group, own.ssid)) seen = true
            if (group != null && isOurs(group, own.ssid) && addressed(group)) {
                own.up = true
                say("started", OWNER_ADDRESS)
                own.pending?.resolve(info())
                own.pending = null
                watch(own)
            } else if (checks < FORM_CHECKS) {
                main.postDelayed({
                    if (current === own) awaitGroup(own, fiveGhz, checks + 1)
                }, FORM_CHECK_MS)
            } else if (fiveGhz) {
                // Accepted but never up: some phones do this on 5 GHz.
                remove { removed ->
                    if (current !== own) return@remove
                    if (removed) create(own, fiveGhz = false, busy = 0)
                    else fail(own, "failed", "The network did not start. Turn Wi-Fi off and on.")
                }
            } else {
                fail(own, "failed", "The network did not start. Turn Wi-Fi off and on.")
            }
        }
    }

    private fun watch(own: Attempt) {
        main.postDelayed({
            if (current !== own) return@postDelayed
            query { group ->
                if (current !== own) return@query
                val there = group != null && isOurs(group, own.ssid) && addressed(group)
                own.misses = if (there) 0 else own.misses + 1
                if (own.misses >= WATCH_MISSES) lose(own) else watch(own)
            }
        }, WATCH_MS)
    }

    private fun lose(own: Attempt) {
        own.up = false // so `drop` does not call this a stop
        drop(own, "failed", "The network went away")
        say("lost")
        remove {}
    }

    /**
     * Removes the group `mine`, and only that one, and checks that it went.
     * A group still forming cannot be removed yet, so this keeps looking.
     */
    private fun remove(done: (Boolean) -> Unit) {
        removing?.let {
            it.add(done)
            return
        }
        if (mine == null) return done(true)
        val waiting = mutableListOf(done)
        removing = waiting

        fun finish(removed: Boolean) {
            if (removed) mine = null
            removing = null
            waiting.forEach { it(removed) }
        }

        fun step(checks: Int) {
            query { group ->
                val ssid = mine ?: return@query finish(true)
                val open = channel
                if (isOurs(group, ssid) && open != null) {
                    seen = true
                    if (checks >= REMOVE_CHECKS) return@query finish(false)
                    manager!!.removeGroup(open, null)
                } else if (!seen && checks == 0 && open != null) {
                    // Still forming: `removeGroup` cannot reach it, this can.
                    manager!!.cancelConnect(open, null)
                } else if (seen || checks >= UNSEEN_CHECKS) {
                    return@query finish(true)
                }
                main.postDelayed({ step(checks + 1) }, REMOVE_CHECK_MS)
            }
        }
        step(0)
    }

    private fun info() = JSObject().apply { put("address", OWNER_ADDRESS) }

    private companion object {
        const val NO_DIRECT = "This phone cannot make a network (no Wi-Fi Direct)."
    }
}
