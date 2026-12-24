# boxcar-screen

The app's logic, kept free of window code so it can be tested on any computer:
pairing and connecting, what is on the train, pause, stop, taking off and
sending first, carrying on after a drop. The app's commands in
`src-tauri/src/bridge.rs` call straight into `Screen`, and `Screen::view` is
the `Snapshot` of `src/backend/types.ts`.

The device hosting the network calls `listen` (with its address on that network
only), the one joining calls `connect` with the 6-digit code (or an empty code
once paired). Either kind of device can do either. `Side` is the role: `pc` hosts,
`phone` joins; `View::devices` says what each one is. Either side then calls `add`
and `start`.

After a drop the joiner uses `Platform::redial` to get the link back, waiting
longer between each of 10 tries, and an unfinished trip carries on.
`Platform::awake` says how awake the device must stay.

```sh
cargo test -p boxcar-screen
cargo test -p boxcar-screen --release -- --ignored   # a 2 GB file
```
