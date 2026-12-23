# boxcar-engine

Sends files and folders over any `AsyncRead + AsyncWrite + Unpin + Send`
stream, in both directions, and carries on from the same place after a drop.

The engine has no network or cryptography of its own. **The stream you give it
must already be encrypted and authenticated** (that is `crates/pairing`).

## Use

```rust,ignore
use boxcar_engine::*;

// One per connection. Either side may send; one transfer moves at a time.
let store = Arc::new(StdStore::new(download_folder));
let (session, mut events) = Session::start(stream, store.clone(), store, Config::default());

let job = Job::from_paths(&[folder, file])?;   // blocking: walks the folders
session.send(job.clone());

while let Some(event) = events.recv().await { /* draw the train */ }
```

The receiving side starts a session the same way and only listens to events.

### After a drop

The session ends with `Event::Disconnected(Disconnect::Lost(_))`. On the new
connection:

1. **Close the old session first** (`session.close().await`), on both devices.
   The receiver may not have noticed the drop yet, and two sessions must never
   write the same transfer.
2. Start a new session and `send` the **same `Job`** again.

The receiver reports what it has; finished files are not sent again and a
half-received one continues from its length on disk. To survive an app restart,
save `job.snapshot()` (serde) and use `Job::restore`.

`job.is_finished()` turns true once the receiver has confirmed the end.

### Controls

| Call | Who | Effect |
|---|---|---|
| `job.pause()` / `resume()` | sender | holds after the chunk in flight |
| `job.stop()` | sender | stored files stay, half-received ones are deleted |
| `job.remove(ids)` / `remove_lot(lot)` | sender | takes unsent files off |
| `job.send_first(lot)` | sender | that lot goes next, after the current file |
| `session.pause()` / `resume()` / `stop()` | either side | same, asked over the link |
| `session.accept()` / `decline()` | receiver | only with `Config::ask` |

`job` controls also work while disconnected and apply on reconnect.

### Events

`Connected`, `Offer` (ask mode), `Started`, `FileStarted`, `FileDone`,
`FileFailed`, `Removed`, `Paused`, `Progress`, `Finished`, `Refused`,
`Disconnected` (always last).

- A lot is `Manifest::lots[file.lot]`; a file id is its index in `Manifest::files`.
- `FileDone` means checked **and** stored on the receiving device, on both sides.
- `Progress::bytes_per_sec` is measured from bytes that crossed the link over
  the last three seconds; it is 0 while paused. The UI works out time left.
- `Refused` with `NoSpace { needed, free }` comes before anything moves (or if
  the disk fills part way; kept parts make a retry continue). The job is still
  usable: remove files and `send` it again.

## Files

Implement these to back the engine with something other than plain paths.

- `Source::open(key)` returns any `Read + Seek + Send`. `key` is what you put in
  `NewFile::key` (a path, or a `content://` URI). It must be seekable, and
  report the size given in `NewFile::size` when seeked to the end.
- `Sink` keeps half-received "parts" (`PartFile`: `Read + Write + Seek` plus
  `set_len` and `sync`; `std::fs::File` already is one, so a file descriptor
  works), turns a part into a file with `commit`, reports free space, and keeps
  a small append-only journal per transfer.

A `Sink` must hold to these:

- `commit` **never replaces an existing file**; pick `name (1).ext` instead.
  Pass each name through `portable_name` for Android shared storage.
- `part_len` and the journal must survive a restart, or resume starts over.
- `free_space` is for where the parts and the files end up. `None` skips the
  check.

`StdStore` keeps parts and journals in `<root>/.boxcar/`. Call
`clean_older_than` now and then to drop abandoned ones.

## Safety rules

- Names from the peer: relative components only. `..`, `.`, empty names,
  separators, control characters, names over 255 bytes and more than 32 levels
  refuse the whole transfer. On Windows and Android, characters and device
  names the system cannot store are replaced with `_`.
- At most 200,000 files, 4 TiB per file, 32 MiB of names, 4 MiB per frame. More
  bytes than announced ends the session.
- Each file is checked with BLAKE3 before it gets its name. A mismatch is sent
  once more from the start, then reported as failed.
- A symlink or a file where a folder is wanted is left alone.

## Limits

- Empty folders and symlinks are not sent.
- On resume both sides re-read the part already moved to check it. For a very
  large file that takes seconds, during which that side reports no progress and
  reacts to no control.
- A crash between storing a file and noting it in the journal gives a second,
  numbered copy. Nothing is lost.

## Protocol (version 1)

Frames are `u32` big-endian length, one kind byte (0 JSON message, 1 file data),
body. Both sides send `Hello`, then `Ping` when idle; silence for `Config::idle`
means the link is lost.

```
sender:   Offer, Files…, Skip…, OfferEnd
receiver: Have…, Accept                      (or Refuse)
sender:   Begin{id, offset}, data…, End{id, hash}   (per file, not waiting)
receiver: Stored{id}                         (or Bad{id, retry})
sender:   Finish        receiver: Finished
```

If both offer at once, the side with the higher `Hello` nonce goes first and the
other is `Refused` with `Busy`.

## Tests

```sh
cargo test -p boxcar-engine
cargo test -p boxcar-engine --release -- --ignored   # 20 GB, a few minutes
```
