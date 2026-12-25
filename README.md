# Boxcar

Sends files between computers (Linux, Windows) and phones (Android 10 or newer), any two of them, over a direct Wi-Fi link: one starts a temporary network, the other joins it by scanning a code or typing a short key. No internet is used for the files. Early days: files and folders are loaded on a toy train and sent across. Each device keeps a **Shelf** of what it sent and received. On a phone, "Share" in any app can give Boxcar files, which wait on the train until you pull the lever. Received photos and videos can be ticked on the Shelf and handed to VidSize (phone and computer) or Sleeve (phone). The look is dark only. It passes automated tests; the train screen has not been confirmed on real hardware; [docs/TEST-1.md](docs/TEST-1.md) says how to try it.

## Layout

- `src/`: the screen (Vite and TypeScript)
- `src-tauri/`: the Tauri 2 app; `src-tauri/gen/android` is the Android project
- `crates/hotspot`: a computer making a Wi-Fi network, or joining one
- `crates/engine`: resumable file transfers
- `crates/pairing`: pairing the two devices and encrypting the link
- `crates/screen`: the logic behind the screen
- `crates/tauri-plugin-files`: picking and saving files
- `crates/tauri-plugin-link`: a phone joining a network, or making one (Wi-Fi Direct)

## Build

```sh
npm ci
npm run tauri build                                             # Linux or Windows
npm run tauri android build -- --apk --target aarch64 --debug   # Android
cargo test --workspace                                          # after `npm run build`
```

The Android build needs JDK 17, the Android SDK and NDK 27, with `ANDROID_HOME` and `NDK_HOME` set.

## License

GPL-3.0-only

## What it does on Windows, and uninstalling

The installer adds a Windows Defender Firewall rule named "Boxcar", which lets the other device on your local network reach
the app. Windows asks for administrator rights for that step. To uninstall, use Settings > Apps > Installed apps >
Boxcar > Uninstall; it removes the rule too.

## Code signing policy

Windows releases are not signed yet. This project is applying to SignPath Foundation. Once accepted: free code
signing provided by [SignPath.io](https://about.signpath.io), certificate by [SignPath Foundation](https://signpath.org).

Author, reviewer and approver: [PABLO-EXT0](https://github.com/PABLO-EXT0)

## Privacy

Boxcar has no telemetry, no analytics, no server and no account. Files go directly between your two devices,
encrypted. A phone's camera is used only while you scan the other device's code, and the picture stays on the phone. The only internet use is checking GitHub for updates and downloading them: when you press Check for
updates, or by itself if you turn that on.
