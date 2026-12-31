# tauri-plugin-link

The phone joins the Wi-Fi network the laptop makes, with Android's
[Wi-Fi Network Request API](https://developer.android.com/develop/connectivity/wifi/wifi-bootstrap).
Android 10 or newer (minSdk 29). It can also [host](#hosting) a network itself.
On computers `join`, `leave`, `host` and `unhost` fail with `unsupported`.

## What it guarantees

- **Only this app uses the link.** Android gives the network to the app that
  asked for it.
- **No internet from it.** It is requested without the internet capability, so it
  never becomes the phone's usual network.
- **The app's sockets use it.** `join` ties the whole process to the network
  (`bindProcessToNetwork`). That covers sockets and name lookups made afterwards,
  from Kotlin and from Rust. Sockets already open are not moved.
- **No falling back.** A lost link leaves the app tied to the dead network, so
  connections fail. Only `leave` unties it (or the app closing).

While tied, the app cannot reach the internet: check for updates before `join`
or after `leave`. `tauri android dev` also loses its dev server.

## Scanning

`scan` (from the interface: `invoke("plugin:link|scan")`) opens a camera screen
and resolves with `{ text }` of the first QR code, or `{}` if the person went
back. It is [zxing-android-embedded](https://github.com/journeyapps/zxing-android-embedded):
no network, no Google services. It asks for the camera, and rejects with
`permission_denied` if refused. The app's manifest lets the scanner turn with
the phone.

## Rust

```rust
use tauri_plugin_link::{JoinRequest, LinkEvent, LinkExt};

app.link().on_event(|event| match event {
    LinkEvent::Joined { link } => { /* link.host_address */ }
    LinkEvent::Lost => { /* pause; join again, or leave */ }
    LinkEvent::Left => {}
});

let link = app.link().join(JoinRequest {
    ssid, passphrase,        // WPA2
    bssid: None,             // "aa:bb:cc:dd:ee:ff"
    timeout_ms: None,        // 60 s
}).await?;
app.link().bind_socket(&socket)?;   // Android only
app.link().status();                // Idle | Joined { link } | Lost
app.link().leave().await?;
```

- `on_event` listeners run on Android's main thread. Do not block in them.
- `bind_socket` takes anything `AsFd` (std, tokio, socket2). Call it before
  `connect` or `bind`. It fails with `not_joined` when there is no link, which
  the process-wide tie alone cannot say.
- For a listening socket, also bind to `link.local_address`, not `0.0.0.0`.
- `host_address` comes from the DHCP server or gateway the network announces. It
  can be absent, so pairing should not depend on it alone.

## Hosting

`host` makes the phone the owner of a Wi-Fi Direct group, which another phone or
a laptop joins like any WPA2 network. It gives them no internet. The phone is at
`192.168.49.1`.

```rust
use tauri_plugin_link::{HostEvent, HostRequest, LinkExt};

app.link().on_host_event(|event| match event {
    HostEvent::Started { info } => { /* info.address */ }
    HostEvent::Lost => { /* host again, or unhost */ }
    HostEvent::Stopped => {}
});

let info = app.link().host(HostRequest {
    ssid,        // "DIRECT-bx-xxxx", at most 32 bytes
    passphrase,  // 8 to 63 printable ASCII characters
}).await?;
app.link().host_status();           // Idle | Hosting { info } | Lost
app.link().unhost().await?;
```

- The caller chooses the name and password. Make the password random.
- `host` returns once the group exists and the address is on its interface.
  Bind the listener to that address; `bind_socket` is for joined links only, and
  the app is not tied to any network while hosting.
- `join` ends hosting first, and `host` leaves a joined link.
- 5 GHz is tried first, then whatever band the phone picks.
- `unhost` removes the group, and so does closing the app. If the app is killed,
  the group stays until the next `host` or `unhost`. Only groups named
  `DIRECT-bx-` are ever removed.
- A group that goes away is noticed within a few seconds and reported as lost.
- Permissions are asked for only by `host`: "Nearby devices" on Android 13 and
  later, precise location before (Location may also have to be on), and local
  network on Android 17. `request_permissions` needs the aliases listed by name:
  `localNetwork`, `nearbyWifi` (13+), `location` (up to 12L).
- Events in JavaScript: `addPluginListener("link", "host", …)`. Commands:
  `plugin:link|host` (`{ request }`), `unhost`, `host_status`.

## Interface (JavaScript)

Allowed by `link:default`.

```ts
import { addPluginListener, invoke } from "@tauri-apps/api/core";

await addPluginListener("link", "state", (e) => {}); // { type: "joined", link } | { type: "lost" } | { type: "left" }
const link = await invoke("plugin:link|join", { request: { ssid, passphrase } });
// { ssid, networkHandle, localAddress, hostAddress }
await invoke("plugin:link|status"); // { state: "idle" | "joined" | "lost", link? }
await invoke("plugin:link|leave");
```

`plugin:link|check_permissions` and `request_permissions` report `localNetwork`,
`nearbyWifi` and `location`.

Errors are `{ code, message }`:

| code | meaning |
|------|---------|
| `permission_denied` | a permission was refused |
| `invalid` | bad name, password or address |
| `wifi_off` | hosting: Wi-Fi is off |
| `location_off` | hosting, before Android 13: Location is off |
| `unsupported_device` | hosting: no Wi-Fi Direct |
| `busy` | hosting: Wi-Fi Direct is in use (hotspot, casting) |
| `failed` | hosting: the network did not start, or went away |
| `remove_failed` | `unhost` could not remove the group |
| `unavailable` | declined, not found, wrong password, or timed out |
| `bind_failed` | could not tie the app to the network, or a socket to it |
| `cancelled` | another of these calls came first |
| `refused` | Android rejected the request itself |
| `not_joined` | `bind_socket` without a link |
| `unsupported` | not Android |
| `plugin` | the bridge to Kotlin failed |

## Android rules

- `join` must be called with the app on screen.
- The first time, Android asks the person to allow the network. It remembers the
  answer for the same network name and security type; giving `bssid` helps older
  versions. Keep the laptop's network name the same between sessions.
- **Local network permission.** With target SDK 37, Android 17 blocks local
  traffic without `ACCESS_LOCAL_NETWORK`
  ([rules](https://developer.android.com/privacy-and-security/local-network-permission)).
  No exception is listed for this kind of network, so `join` asks for it first.
  It is in the "Nearby devices" group.
- Manifest, merged into the app: `INTERNET`, `ACCESS_NETWORK_STATE`,
  `CHANGE_NETWORK_STATE`, `ACCESS_LOCAL_NETWORK`, and for hosting
  `ACCESS_WIFI_STATE`, `CHANGE_WIFI_STATE`, `NEARBY_WIFI_DEVICES` (never for
  location) and location up to API 32 only.
- A lost link is not joined again by itself. Call `join` again.
- Phones that cannot hold two Wi-Fi connections leave their usual Wi-Fi while
  joined.
- An always-on VPN that blocks other traffic can stop the app from using the link.

Not yet tried on a real phone.
