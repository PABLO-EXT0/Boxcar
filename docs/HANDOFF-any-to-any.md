# Any-to-any, easier connecting, shelf: handoff (12-24)

Not reviewed, not on main.

## Done
- Any device can start the network or join one; QR code (phone scans, jsQR) or a 4+8 character key; the train draws the real pair. Wire protocol unchanged.
- Passes on Linux, including a type-check of the Android Rust code. Only simulated: phone hosting, computer joining, camera scanning, a 0.1.1 peer on real Wi-Fi. The Android app itself has not been built.

## Next
1. Shelf: history of sent and received on each device; open file or folder; APK opens the installer; do not launch received executables on a computer.
2. Independent security review, CI, a run on real devices, then merge and the release run (0.2.0 suggested).
