//! Pair two devices once with a short code, then connect them over an encrypted,
//! mutually authenticated stream. See the crate README for the protocol.

mod error;
mod handshake;
mod store;
mod stream;
mod window;

pub use error::Error;
pub use handshake::{accept, connect, pair, Accepted, HANDSHAKE_TIMEOUT};
pub use store::{DeviceId, Peer, Store};
pub use stream::SecureStream;
pub use window::{PairingWindow, CODE_DIGITS, CODE_LIFETIME, MAX_ATTEMPTS};

/// The TCP port the laptop listens on. The phone reaches it at the address of
/// the laptop on the direct link.
pub const DEFAULT_PORT: u16 = 47_800;
