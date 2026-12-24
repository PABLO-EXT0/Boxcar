# Any-to-any, easier connecting, shelf: handoff (12-24)

Not finished, not reviewed, not on main.

## Done
- Computer joining: `boxcar_hotspot::join` (Linux, Windows). Tests pass; only simulated. With NetworkManager's iwd backend a crash can leave the password saved by iwd.
- Phone hosting: `tauri-plugin-link` `host` / `unhost` / `host_status` (Wi-Fi Direct). Kotlin compiled outside the app build only; never run on a phone.
- The app does not call either one yet.

## Findings
- Wire protocol needs no change: the joiner keeps the old "phone" role and the host the old "laptop" role, so 0.1.1 devices still work.
- Peer kind for the train scene can come from the paired name ("Phone" / "Computer"), which 0.1.1 already sends.
- A phone host must listen on 192.168.49.1 only.

## Next
1. App: roles (start / join) on every device; train scene draws the real pair, same design, dark only.
2. Easier connecting (proposal): the host shows a QR code (name, password, code) that a phone scans, for example jsQR in the webview; a computer joiner types one short key (4 chars of the name + 8 of password) plus the code. Avoid ML Kit (sends usage data).
3. Shelf: history of sent and received on each device; open file or folder; APK opens the installer; do not launch received executables on a computer.
4. Independent security review, checks, CI, then merge and the release run (0.2.0 suggested).
