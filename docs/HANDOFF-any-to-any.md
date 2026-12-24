# Any-to-any, easier connecting, shelf, dark look: handoff (12-24)

Not reviewed, not on main.

## Done
- Any device can start the network or join one; QR code (phone scans, jsQR) or a 4+8 character key; the train draws the real pair. Wire protocol unchanged.
- Passes on Linux, including a type-check of the Android Rust code. Only simulated: phone hosting, computer joining, camera scanning, a 0.1.1 peer on real Wi-Fi. The Android app itself has not been built.

- Shelf (history in `history.json` in the app data folder; open rule in `crates/screen/src/history.rs` and `src-tauri/src/reveal.rs`), dark look only, Linux app category, version 0.2.0.
- Not run anywhere: the new Kotlin (MediaStore lookup, Open, installer, keeping access to sent files), the Android theme and splash, "Show in folder" and Open on a real Linux desktop or Windows.

## Next
Independent security review, CI, a run on real devices, then merge and the release run.
