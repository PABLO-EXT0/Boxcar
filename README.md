# Boxcar

Sends files between a computer (Linux, Windows) and a phone (Android 10 or newer) over a direct Wi-Fi link. Early days: files and folders are loaded on a toy train and sent across. It passes automated tests; the train screen has not been confirmed on real hardware; [docs/TEST-1.md](docs/TEST-1.md) says how to try it.

## Layout

- `src/`: the screen (Vite and TypeScript)
- `src-tauri/`: the Tauri 2 app; `src-tauri/gen/android` is the Android project
- `crates/hotspot`: the computer's own Wi-Fi network
- `crates/engine`: resumable file transfers
- `crates/pairing`: pairing the two devices and encrypting the link
- `crates/screen`: the logic behind the screen
- `crates/tauri-plugin-files`: picking and saving files
- `crates/tauri-plugin-link`: the phone joining that network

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
