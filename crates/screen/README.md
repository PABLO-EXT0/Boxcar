# boxcar-screen

The logic behind the plain test screen (`src/test-screen/`), kept free of window
code so it can be tested on any computer. The app's commands in
`src-tauri/src/lib.rs` call straight into `Screen`.

The computer calls `listen`, the phone calls `connect` with the 6-digit code (or
an empty code once paired). Either side then calls `send`. `view` is everything
the screen shows.

After a drop the phone uses `Platform::redial` to get the link back, waiting
longer between each of 10 tries, and unfinished sends on either side carry on.
`Platform::awake` says how awake the device must stay. Task 3a replaces this with `src/bridge`.

```sh
cargo test -p boxcar-screen
cargo test -p boxcar-screen --release -- --ignored   # a 2 GB file
```
