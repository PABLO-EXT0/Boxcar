# boxcar-screen

The logic behind the plain test screen (`src/test-screen/`), kept free of window
code so it can be tested on any computer. The app's commands in
`src-tauri/src/lib.rs` call straight into `Screen`.

The computer calls `listen`, the phone calls `connect` with the 6-digit code (or
an empty code once paired). Either side then calls `send`. `view` is everything
the screen shows. Task 3a replaces this with `src/bridge`.

```sh
cargo test -p boxcar-screen
cargo test -p boxcar-screen --release -- --ignored   # a 2 GB file
```
