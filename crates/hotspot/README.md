# boxcar-hotspot

The computer's own Wi-Fi network, which the phone joins. Linux and Windows 10/11; other systems get `Error::Unsupported`.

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

NetworkManager hotspot with `ipv4.method shared` (which gives the phone its address by DHCP) and IPv6 off. 5 GHz is tried first (channels 36 and 149, 80 MHz where NetworkManager 1.50 or later allows it), then 2.4 GHz; `Network::band` says which came up. Power saving is turned off for the network. A card or country setting that forbids hosting on 5 GHz (common with Intel cards) ends up on 2.4 GHz. The profile is never saved to disk.

Checks that need no rights run first. Then `src/guard.sh` is run as root through `pkexec`. It stays until the app exits, so the password is asked once per app run. It:

1. loads the nftables table `inet boxcar_hotspot`, which drops all forwarding to and from the Wi-Fi interface, and DNS questions from it (NetworkManager would otherwise pass them on);
2. only then brings the network up, and refuses (`CannotBlockInternet`) if the rules are not there;
3. closes the network if the rules disappear, or if NetworkManager no longer lists it as active (suspend, Wi-Fi off, another network chosen), then removes the rules and says `lost` (checked every second). While it cannot confirm that the network is down, the rules stay;
4. on `stop`, or when the app's end of the pipe closes, takes the network down and only then removes the rules. If the network will not stop, the rules stay.

If the helper itself is killed, the rules stay in place (internet stays blocked) and the next `start` cleans up.

Needs: NetworkManager, `dnsmasq` (the program only, not its service), `nft`, `pkexec` with a polkit agent, `flock`. A missing program is named before any password prompt. The `.deb` depends on them.

## Windows

A Wi-Fi Direct autonomous group owner with legacy settings, as in Microsoft's [wifi-direct-legacy sample](https://learn.microsoft.com/en-us/samples/microsoft/windows-classic-samples/wifi-direct-legacy), which states that these APIs do not support cross-connectivity: devices on the network get no internet. These APIs give no way to choose or read the band: Windows and the driver pick it ([Microsoft Q&A, staff answer](https://learn.microsoft.com/en-gb/answers/questions/2131866/how-does-wifidirectadvertisementpublisher-decide-w)). No administrator prompt. Windows ends the network with the process.

**How the phone gets an address.** Microsoft's sample and API pages do not say. A [third-party project tested on real hardware](https://github.com/ConorTttttt/holochain-wifi-direct-demo) found that Windows is `192.168.137.1/24` and serves DHCP itself (the client got `192.168.137.24`). This crate waits for `192.168.137.1` to appear and returns `NoAddress` if it does not. It refuses (`SharingIsOn`) if that address exists beforehand, which means Mobile hotspot or connection sharing is on.

## Not tested on real hardware

Tests fake `nmcli`, `nft` and Windows. The nftables rules were loaded into a real kernel between network namespaces (forwarding stopped, the computer itself stayed reachable), and the `nmcli` profile arguments were accepted by NetworkManager 1.46. No Wi-Fi network has been started on either system. In particular:

- Linux: the access point actually coming up (5 GHz on channel 36 especially), `passwd-file` supplying the passphrase for it, the phone getting an address, the old Wi-Fi connection coming back after `stop`.
- Windows: everything in `src/windows/winrt.rs` (only type-checked), the phone getting an address, what `is_up` reports after sleep or a driver reset.

## Firewalls (for whoever adds the listening port)

The computer's own firewall can still stop the phone reaching the app. On Linux, `ufw` may block DHCP or the app's port, and `firewalld` puts shared connections in a zone that rejects most ports. On Windows the app (or its installer) needs an inbound allow rule, including for public networks.
