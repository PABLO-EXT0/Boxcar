/// Why pairing or connecting failed.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The code did not match, or someone is between the two devices.
    #[error("the pairing code did not match")]
    WrongCode,
    /// No code is showing: never opened, expired, used up or cancelled.
    #[error("the other device is not accepting pairing; show a new code")]
    PairingUnavailable,
    /// The other end is a device this one has not paired with.
    #[error("that device is not paired with this one")]
    UnknownDevice,
    /// The other device does not list this one as paired.
    #[error("the other device no longer accepts this one; pair again")]
    Refused,
    #[error("the other device took too long")]
    Timeout,
    /// The bytes received were not a valid Boxcar handshake.
    #[error("unexpected data from the other device: {0}")]
    Protocol(&'static str),
    #[error("encryption handshake failed: {0}")]
    Noise(#[from] snow::Error),
    #[error("connection failed: {0}")]
    Io(#[from] std::io::Error),
    /// The identity file could not be read or written.
    #[error("could not use the identity file: {0}")]
    Store(String),
}
