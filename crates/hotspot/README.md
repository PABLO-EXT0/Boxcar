# boxcar-hotspot

The computer's own Wi-Fi network, which the phone joins, and joining another device's. Linux and Windows 10/11; other systems get `Error::Unsupported`.

## API

```rust
let network = boxcar_hotspot::Hotspot.start()?; // Network
network.credentials.ssid;        // "Boxcar-xxxx"
network.credentials.passphrase;  // 16 characters, new on every start; `Debug` hides it
network.address;                 // this computer's Ipv4Addr on the network
boxcar_hotspot::Hotspot.lost();  // true once, if it went down by itself
boxcar_hotspot::Hotspot.stop()?;
```

- Every `Hotspot` value refers to the same network. A second `start` returns the running one; `stop` with nothing running is `Ok`.
- Both calls block (on Linux, `start` may wait for a password). Call them with `spawn_blocking`.
- `Error`'s `Display` text is plain language, meant to be shown as it is.
- If the app exits or crashes, the network comes down without further help.
- `start` returning is not a promise that the link stays up. Ask `lost` about once a second while it runs; after `true`, call `start` again. A restarted network has a new name and passphrase.
- Nothing is logged.

## Linux

There are two ways, chosen before the password prompt by whether the `iwd` service is running. Either way `Network::radio` is read back from the card with `iw` (band, channel, width), and `Radio::warning` says so when it is on the slow path.

**NetworkManager's own hotspot** (the usual `wpa_supplicant` backend): `ipv4.method shared`, IPv6 off, 5 GHz first (channels 36 and 44, 80 MHz where NetworkManager 1.50 or later allows it), then 2.4 GHz. The profile is never saved to disk.

**Our own access point** (NetworkManager with the `iwd` backend). That hotspot is slow, for two reasons found in the sources and then reproduced on virtual radios:

- NetworkManager hands iwd only the name and password ([`nm-device-iwd.c`](https://gitlab.freedesktop.org/NetworkManager/NetworkManager/-/blob/main/src/core/devices/wifi/nm-device-iwd.c), `AccessPoint.Start`), so iwd uses its default, channel 6 on 2.4 GHz.
- iwd announces 802.11n but never tells the kernel that the phone can use it, or WMM ([`src/ap.c`](https://git.kernel.org/pub/scm/network/wireless/iwd.git/tree/src/ap.c), `ap_associate_sta`), so there is no aggregation.

So the card is taken from NetworkManager for as long as the network is up (`nmcli device set … managed no`, not persistent) and held down, an interface `boxcar0` is added to it, and `hostapd` and `dnsmasq` run that. The interface is needed: `hostapd` switches an existing card to station mode for a moment, and iwd then starts a scan that stops the access point from getting its channel. iwd leaves an added interface alone. No setting file is written and no country is set; `hostapd` reads its settings, with the passphrase, from a pipe. It tries 802.11ax, ac and n on channels 36–48 (80, 40, 20 MHz), then 2.4 GHz. Those channels need no radar check and are allowed indoors in [most countries](https://git.kernel.org/pub/scm/linux/kernel/git/wens/wireless-regdb.git/tree/db.txt); the system's regulatory setting still decides. If none of this works, NetworkManager's slow hotspot is used instead, with the warning.

The phone gets an address (10.77.0.x), and no more: `dnsmasq` answers no names, and nothing is forwarded or translated.

Checks that need no rights run first. Then `src/guard.sh` is run as root through `pkexec`. It stays until the app exits, so the password is asked once per app run. It:

1. loads the nftables table `inet boxcar_hotspot`, which drops all forwarding to and from the network's interface, and DNS questions from it;
2. only then brings the network up, and refuses (`CannotBlockInternet`) if the rules are not there;
3. closes the network if the rules disappear, or the network goes down (suspend, Wi-Fi off, another network chosen, `hostapd` ending), then says `lost` (checked every second). While it cannot confirm that the network is down, the rules stay;
4. on `stop`, when the app's end of the pipe closes, or if the helper itself is killed, takes the network down, gives the card back and only then removes the rules.

What has to be given back is noted in `/run/boxcar-hotspot.state`, so if both the helper and its watch are killed, the next `start` (or a restart of the computer) puts it right.

Needs: NetworkManager, `dnsmasq` (the program only, not its service), `nft`, `pkexec` with a polkit agent, `flock`; with iwd also `hostapd` (its service stays off), `iw` and `ip`. A missing program is named before any password prompt. The `.deb` depends on them.

## Windows

A Wi-Fi Direct autonomous group owner with legacy settings, as in Microsoft's [wifi-direct-legacy sample](https://learn.microsoft.com/en-us/samples/microsoft/windows-classic-samples/wifi-direct-legacy), which states that these APIs do not support cross-connectivity: devices on the network get no internet. These APIs give no way to choose or read the band: Windows and the driver pick it ([Microsoft Q&A, staff answer](https://learn.microsoft.com/en-gb/answers/questions/2131866/how-does-wifidirectadvertisementpublisher-decide-w)). No administrator prompt. Windows ends the network with the process.

**How the phone gets an address.** Microsoft's sample and API pages do not say. A [third-party project tested on real hardware](https://github.com/ConorTttttt/holochain-wifi-direct-demo) found that Windows is `192.168.137.1/24` and serves DHCP itself (the client got `192.168.137.24`). This crate waits for `192.168.137.1` to appear and returns `NoAddress` if it does not. It refuses (`SharingIsOn`) if that address exists beforehand, which means Mobile hotspot or connection sharing is on.

## Joining another device's network

```rust
let joiner = boxcar_hotspot::join::Joiner::default(); // Send + Sync
let joined = joiner.join(name, password)?; // blocks; joined.local, joined.host
joiner.lost();      // true once, if the link went
joiner.is_joined();
joiner.leave();     // also on drop
boxcar_hotspot::join::cleanup_stale(); // when the app starts
```

`host` is the network's DHCP server, else its gateway, else `.1`. A name is 1 to 32 bytes with no control characters and no leading hyphen; a password is 8 to 63 printable ASCII characters. The network is never made the way to the internet, and nothing about it is saved. The password is never in a process's arguments.

**Linux** (no root): a NetworkManager profile `boxcar-join` with `save no`, no autoconnect, no default route and none of the offered routes or name servers. The password goes to `nmcli` on stdin. Leaving deletes the profile and asks for the card's earlier connection again. With the `iwd` backend, iwd itself writes the password of a joined network under `/var/lib/iwd`; on leaving, `iwctl` is asked to forget a `Boxcar-` or `DIRECT-bx-` network. After a crash that file can remain.

**Windows**: `WlanConnect` with a temporary profile, which Windows does not save. There is no scan and no question about the current connection (both need location permission on Windows 11 24H2); the result comes from notifications. Only a connection made here is disconnected.

A computer with one Wi-Fi card cannot keep its usual Wi-Fi while joined, and should not join while it is making its own network.

## Not tested on real hardware

Tests fake `nmcli`, `nft`, `hostapd`, `iw`, `ip`, `dnsmasq` and Windows. The Linux helper was also run in a virtual machine with the real programs (NetworkManager 1.46, iwd 2.14, hostapd 2.10) on virtual radios (`mac80211_hwsim`): the access point came up on channel 36 at 80 MHz, a second radio joined with WMM, got an address and could not reach past the computer, and the card went back to its earlier network after `stop`, after the app went away, after the helper was killed and after `hostapd` died. Virtual radios say nothing about speed or a real driver. In particular:

- Joining: all of it. Tests use a fake NetworkManager and a fake Windows; `src/join/windows/native.rs` is only type-checked.
- Linux: any real Wi-Fi card (whether its driver accepts the added interface and 80 MHz), the speed, a real Android phone joining, suspend, and NetworkManager's own hotspot path on real hardware.
- Windows: everything in `src/windows/winrt.rs` (only type-checked), the phone getting an address, what `is_up` reports after sleep or a driver reset.

## Firewalls

On Linux, `guard.sh` opens DHCP (67/udp) and the app's port (`PORT`, 47800/tcp) for the network's interface only while it is up, and closes them on stop, when the app or the helper dies, and on the next start after anything worse. Nothing permanent is written, so a restart of the computer also forgets them.

- `ufw`: rules inserted with `iptables` into `ufw-user-input`, for that interface only. `ufw status` does not list them. A `ufw reload` drops them and they are put back within seconds.
- `firewalld`: run-time (not `--permanent`) ports in the zone of the interface; for the added interface that is `nm-shared` where it exists, else the default zone, where the two ports are then open on the default zone's other networks too while the network is up. A port that was already open is left alone.

Other firewalls (a hand-written nftables set) are not changed. On Windows the installer adds the rule (`src-tauri/windows/firewall.nsh`). Not tested with a real `ufw` or `firewalld`.
