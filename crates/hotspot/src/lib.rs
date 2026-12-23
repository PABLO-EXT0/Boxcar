//! The laptop's own Wi-Fi network, which the phone joins. Computers only.
//!
//! The network never carries internet traffic. See `README.md` for how each
//! system does it.

use std::{fmt, net::Ipv4Addr, sync::Mutex};

#[cfg(any(target_os = "linux", all(test, unix)))]
mod linux;
#[cfg(any(windows, test))]
mod windows;

/// What a phone needs to join the network.
#[derive(Clone, PartialEq, Eq)]
pub struct Credentials {
    pub ssid: String,
    pub passphrase: String,
}

// By hand, so the passphrase cannot end up in a log.
impl fmt::Debug for Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Credentials")
            .field("ssid", &self.ssid)
            .field("passphrase", &"<hidden>")
            .finish()
    }
}

/// A running network.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Network {
    pub credentials: Credentials,
    /// This computer's address on the network; the phone connects to it.
    pub address: Ipv4Addr,
    /// The radio band in use, or `None` if the system does not say (Windows
    /// picks it and has no way to ask or choose).
    pub band: Option<Band>,
}

/// A Wi-Fi radio band.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Band {
    Ghz2,
    Ghz5,
}

/// Why the network could not be started or stopped. The messages are written to
/// be shown to the person using the app.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("this computer's system cannot make its own Wi-Fi network")]
    Unsupported,
    #[error("NetworkManager is not installed or not running, and it is needed to make the Wi-Fi network")]
    NoNetworkManager,
    #[error("this computer has no Wi-Fi card that can be used")]
    NoWifi,
    #[error("Wi-Fi is switched off; turn it on and try again")]
    WifiOff,
    #[error("this Wi-Fi card cannot make its own network")]
    NotCapable,
    #[error("the {0} program is needed and is not installed")]
    MissingTool(&'static str),
    #[error("permission was not given, so the network was not started")]
    PermissionDenied,
    #[error("internet could not be blocked for the network, so it was not started")]
    CannotBlockInternet,
    #[error("the Wi-Fi network could not be started")]
    StartFailed,
    #[error("the network started but this computer got no address on it, so it was stopped")]
    NoAddress,
    #[error("another copy of Boxcar is already using the network")]
    Busy,
    #[error(
        "Windows Mobile hotspot or internet connection sharing is on; turn it off and try again"
    )]
    SharingIsOn,
    #[error("the network may not have stopped; turning Wi-Fi off and on will end it")]
    StopFailed,
}

#[cfg(target_os = "linux")]
type Session = linux::Linux<linux::Real>;
#[cfg(windows)]
type Session = windows::Windows<windows::Real>;

#[cfg(any(target_os = "linux", windows))]
static SESSION: Mutex<Option<Session>> = Mutex::new(None);

/// The one network of this app. Every value refers to the same network.
///
/// Both methods block (starting may wait for a password), so call them away from
/// the UI thread. If the app exits or crashes, the network comes down by itself.
#[derive(Debug, Default)]
pub struct Hotspot;

#[cfg(any(target_os = "linux", windows))]
impl Hotspot {
    /// Starts the network with a new name and passphrase, and says how to join
    /// it. If it is already running, returns the running one.
    pub fn start(&self) -> Result<Network, Error> {
        let mut session = SESSION.lock().unwrap_or_else(|e| e.into_inner());
        session.get_or_insert_with(Session::default).start()
    }

    /// Stops the network. Does nothing if it is not running.
    pub fn stop(&self) -> Result<(), Error> {
        let mut session = SESSION.lock().unwrap_or_else(|e| e.into_inner());
        session.as_mut().map_or(Ok(()), Session::stop)
    }

    /// True once, when a running network has gone down by itself (suspend,
    /// Wi-Fi switched off, another network chosen). Ask about once a second
    /// while it runs. Never waits: false while a start or stop is under way.
    pub fn lost(&self) -> bool {
        match SESSION.try_lock() {
            Ok(mut session) => session.as_mut().is_some_and(Session::lost),
            Err(_) => false,
        }
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
impl Hotspot {
    pub fn start(&self) -> Result<Network, Error> {
        Err(Error::Unsupported)
    }

    pub fn stop(&self) -> Result<(), Error> {
        Ok(())
    }

    pub fn lost(&self) -> bool {
        false
    }
}

/// A new network name and passphrase from the system's random numbers.
#[cfg(any(target_os = "linux", windows, test))]
fn new_credentials() -> Result<Credentials, Error> {
    // 32 symbols with no look-alikes, so every byte maps to one without bias.
    const SYMBOLS: &[u8; 32] = b"abcdefghijkmnpqrstuvwxyz23456789";
    let mut bytes = [0u8; 20];
    getrandom::fill(&mut bytes).map_err(|_| Error::StartFailed)?;
    let text: String = bytes
        .iter()
        .map(|b| SYMBOLS[usize::from(b % 32)] as char)
        .collect();
    Ok(Credentials {
        ssid: format!("Boxcar-{}", &text[..4]),
        passphrase: text[4..].to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credentials_are_fresh_and_fit_wpa2() {
        let (a, b) = (new_credentials().unwrap(), new_credentials().unwrap());
        assert_ne!(a.passphrase, b.passphrase);
        assert_eq!(a.passphrase.len(), 16);
        assert!(a.ssid.len() <= 32 && a.ssid.starts_with("Boxcar-"));
    }

    #[test]
    fn debug_output_hides_the_passphrase() {
        let network = Network {
            credentials: new_credentials().unwrap(),
            address: Ipv4Addr::new(10, 42, 0, 1),
            band: None,
        };
        assert!(!format!("{network:?}").contains(&network.credentials.passphrase));
    }

    #[test]
    fn stop_without_a_network_is_quiet() {
        assert_eq!(Hotspot.stop(), Ok(()));
    }
}
