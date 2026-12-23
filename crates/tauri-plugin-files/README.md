# tauri-plugin-files

Picks what to send, saves what arrives and keeps a transfer running with the
screen off. Android 10+ (API 29), target SDK 37. On computers the same API
works with std paths.

It is a Rust API only: the web interface gets no commands, because file
descriptors mean nothing there.

## Use

```rust
use tauri_plugin_files::{Destination, FilesExt, NewFile};

let files = app.files();
```

**Never call these on the main thread** (so: from `async` commands or worker
threads, not plain commands). On Android each call waits for that thread.

### Sending

| call | does |
|------|------|
| `pick_files()` | Android picker, many files. `Picked { files, skipped }`. |
| `pick_folder()` | Android picker, one folder, listed all the way down. Call again for more folders. |
| `list_paths(&paths)` | Computers: the same list from dropped or chosen paths. |
| `open_read(&file.id)` | A `std::fs::File`. |

`PickedFile { id, name, dirs, size }`: `dirs` starts with the picked folder.
`size` can be `None`. `skipped` counts what could not be listed; show it.

Open files one at a time, as they are sent: there is a limit on open
descriptors. Android ids work until the app is closed; they are not kept
across restarts. A third-party file provider could hand out a pipe that cannot
seek, so to resume, try `seek` and fall back to reading up to the offset.
Empty folders are not listed.

### Receiving

```rust
let pending = files.create(&NewFile {
    dirs: vec!["Trip".into()],
    name: "a.jpg".into(),
    destination: Destination::Auto,
})?;
// write to pending.file (read, write, seek); after a drop: files.reopen(&pending.id)
drop(pending.file);
let saved = files.finish(&pending.id)?; // or files.discard(&pending.id)
```

- `saved.name` can differ from the name asked for (`a (1).jpg`). Nothing is
  overwritten. Folders of the same name are merged.
- Names and folders are cleaned here (`safe_name`, `safe_dirs`).
- Android: saved through MediaStore, no storage permission. `Auto` puts loose
  photos and videos in `Pictures/Boxcar` or `Movies/Boxcar`, everything else
  and every folder in `Download/Boxcar`. `Gallery` also sends foldered photos
  and videos to the gallery. Unfinished files are hidden, and Android deletes
  them after about a week.
- Computers: `Downloads/Boxcar`, destination ignored. Unfinished files end in
  `.boxcar-part` and stay until discarded.
- `free_space()`: bytes free where files are saved.

### Screen off

```rust
files.request_notification_permission()?; // optional, Android 13+
files.start_transfer("Boxcar", "Sending 12 files", true)?; // first while on screen; true keeps the screen lit
files.update_transfer("5 of 12", Some(41))?;
files.stop_transfer()?; // when the link is given up; not on a short drop
```

On computers these do nothing.

## Android notes

- The service type is `connectedDevice`. `dataSync` is limited to 6 hours a day
  on Android 15+
  ([timeouts](https://developer.android.com/develop/background-work/services/fgs/timeout));
  `connectedDevice` covers a device reached over a network, has no time limit,
  and needs `CHANGE_NETWORK_STATE` or `CHANGE_WIFI_STATE`, which the manifest
  declares
  ([types](https://developer.android.com/develop/background-work/services/fgs/service-types)).
- A wake lock and a Wi-Fi lock are held while the service runs. From Android 14
  the only Wi-Fi lock left (low latency) is inactive with the screen off.
- Swiping the app away ends the service.
- Starting it again from the background is refused on Android 12+.
- Targeting SDK 37, sockets on the local network also need the runtime
  permission `ACCESS_LOCAL_NETWORK`
  ([docs](https://developer.android.com/privacy-and-security/local-network-permission)).
  **This crate does not ask for it**; whatever opens the connection must. Tauri
  declares it in debug builds only, so release builds need it declared too.
- The system picker does not allow choosing the whole `Download` folder or the
  top of storage (Android 11+).

Not yet tried on a real phone.
