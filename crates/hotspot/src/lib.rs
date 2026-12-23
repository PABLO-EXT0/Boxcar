//! The laptop's own Wi-Fi network, which the phone joins. Computers only.
//!
//! A stub: nothing is started yet, and every call to start says so.

/// What a phone needs to join the network.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Credentials {
    pub ssid: String,
    pub passphrase: String,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("the Wi-Fi network is not available yet")]
    Unsupported,
}

#[derive(Debug, Default)]
pub struct Hotspot;

impl Hotspot {
    /// Starts the network and says how to join it.
    pub fn start(&self) -> Result<Credentials, Error> {
        Err(Error::Unsupported)
    }

    /// Stops the network. Does nothing if it is not running.
    pub fn stop(&self) -> Result<(), Error> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stub_refuses_to_start_and_stops_quietly() {
        let hotspot = Hotspot;
        assert!(matches!(hotspot.start(), Err(Error::Unsupported)));
        assert!(hotspot.stop().is_ok());
    }
}
