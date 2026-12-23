# boxcar-pairing

Pairs a phone with a laptop once, using a code on the laptop's screen, and
afterwards gives both an encrypted stream that only those two can use.

## Using it

The crate never opens or finds a network connection. Pass it a socket that is
already connected (Android has to bind it to the Boxcar Wi-Fi first). The
laptop listens on `DEFAULT_PORT`; the phone connects to the laptop's address on
the direct link (normally that network's gateway). There is no discovery
broadcast.

```rust,ignore
// Both sides, once per app. The file holds the private key.
let store = Store::open(private_app_dir.join("identity.json"), "Pixel")?;

// Laptop: show window.code(), then handle each incoming socket in its own task.
let window = PairingWindow::new();
let accepted = accept(socket, &store, Some(&window)).await?; // None when no code is shown

// Phone, first time:
let stream = pair(socket, &store, typed_code).await?;
// Phone, afterwards:
let stream = connect(socket, &store).await?;
```

`accept` returns `Accepted { stream, newly_paired }`. `stream` is a
`SecureStream<S>`: tokio `AsyncRead + AsyncWrite + Unpin`, `Send` when the
socket is, and `stream.peer()` names the other device.

- **Flush** after writing a message you expect an answer to.
- **Shut down** when done. Only then does the other side read a normal end.
  A cut connection reads as `UnexpectedEof`; altered, replayed or reordered
  data reads as `InvalidData`. Never treat either as a complete transfer.
- `store.peers()` lists paired devices; `store.unpair(id)` forgets one. It does
  not close streams already open, so drop those too.
- After `Error::Refused` (the laptop unpaired this phone) or
  `Error::UnknownDevice` on the phone, offer pairing again.
- Open each identity file once per process and clone the `Store`.
- Handshakes give up after `HANDSHAKE_TIMEOUT` (10 s).

## Protocol

Every connection starts with 5 bytes: `BXC1P` (pair) or `BXC1C` (connect).
Handshake messages are prefixed with a 2-byte big-endian length.

**Pairing.** Both sides run SPAKE2 (`spake2` crate) on the 6-digit code. Its
result is the pre-shared key of a `Noise_XXpsk0_25519_ChaChaPoly_BLAKE2s`
handshake (`snow` crate), which carries each device's identity key and name and
proves both sides got the same code. The laptop then confirms, and each side
saves the other's key.

- A recording cannot be used to test guesses offline.
- Someone in the middle gets one guess per attempt, and needs the right one.
- A code allows 5 attempts in total, lasts 2 minutes and pairs one device.
  An attempt is spent before the laptop sends anything that depends on the code.

**Connecting.** `Noise_XX_25519_ChaChaPoly_BLAKE2s` with the saved identity
keys. The phone checks the laptop's key before revealing its own; the laptop
checks the phone's key and answers yes or no.

**Data.** Noise transport messages, each with a 2-byte length, up to 65,519
bytes of data each. An empty message marks a clean end.

## Limits

- The `spake2` crate has had no independent security audit.
- The identity file is protected by file permissions (0600 on Linux and
  Android; the user's profile folder on Windows), not by a keystore.
- Anyone on the direct link can use up a code's attempts. The fix is a new code.
