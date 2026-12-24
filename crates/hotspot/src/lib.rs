//! The laptop's own Wi-Fi network, which the phone joins, and ([`join`])
//! joining another device's. Computers only.
//!
//! The network never carries internet traffic. See `README.md` for how each
//! system does it.

use std::{fmt, net::Ipv4Addr, sync::Mutex};

pub mod join;
#[cfg(any(target_os = "linux", all(test, unix)))]
mod linux;
pub mod setup;
#[cfg(any(windows, test))]
mod windows;

/// The app's listening port, which the computer's firewall is opened for while
/// the network is up.
pub const PORT: u16 = 47800;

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
    /// What the radio is doing, or `None` if the system does not say (Windows
    /// picks it and has no way to ask or choose).
    pub radio: Option<Radio>,
}

/// The radio's band and, where the system says, channel and width.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Radio {
    pub band: Band,
    pub channel: Option<u16>,
    pub width_mhz: Option<u16>,
}

impl Radio {
    /// For showing: "5 GHz, channel 36, 80 MHz wide".
    pub fn describe(&self) -> String {
        let mut text = match self.band {
            Band::Ghz2 => "2.4 GHz".to_owned(),
            Band::Ghz5 => "5 GHz".to_owned(),
        };
        if let Some(channel) = self.channel {
            text += &format!(", channel {channel}");
        }
        if let Some(width) = self.width_mhz {
            text += &format!(", {width} MHz wide");
        }
        text
    }

    /// What to tell the person when the network is slower than it should be.
    pub fn warning(&self) -> Option<&'static str> {
        match (self.band, self.width_mhz) {
            (Band::Ghz2, _) => Some(
                "Slow network: it is on 2.4 GHz, so files move several times slower than on 5 GHz. This computer, its Wi-Fi software or its country setting did not allow 5 GHz.",
            ),
            (Band::Ghz5, Some(20)) => Some(
                "Slow network: the Wi-Fi channel is only 20 MHz wide, so files move slower than they could.",
            ),
            _ => None,
        }
    }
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
    #[error("NetworkManager is not installed or not running, and Boxcar needs it for Wi-Fi")]
    NoNetworkManager,
    #[error("this computer has no Wi-Fi card that can be used")]
    NoWifi,
    #[error("Wi-Fi is switched off; turn it on and try again")]
    WifiOff,
    #[error("this Wi-Fi card cannot make its own network")]
    NotCapable,
    #[error(
        "the {0} program is needed and is not installed; Boxcar can set it up, under what it needs"
    )]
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
    #[error("that Wi-Fi network was not found; check the name, and that the other device is still showing it and is close by")]
    NoSuchNetwork,
    #[error("the other device did not accept the password; check it and try again")]
    WrongPassword,
    #[error("that cannot be a Wi-Fi network name; check what you typed")]
    BadName,
    #[error("a Wi-Fi password is 8 to 63 characters, using only plain letters, numbers and signs")]
    BadPassword,
    #[error("this computer could not join that Wi-Fi network; try again")]
    JoinFailed,
    #[error("this computer's settings do not let you join that Wi-Fi network (permission denied)")]
    JoinNotAllowed,
    #[error("this computer joined the Wi-Fi network but got no address on it, so it left again")]
    NoJoinAddress,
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

/// A new network name and passphrase from the system's random numbers. Short
/// enough to type as one key: the four characters ending the name, then the
/// eight of the passphrase. The first of the four is a letter; a phone's starts
/// with a digit, which tells a joiner which of the two names to look for.
#[cfg(any(target_os = "linux", windows, test))]
fn new_credentials() -> Result<Credentials, Error> {
    // 32 symbols with no look-alikes, so every byte maps to one without bias.
    const SYMBOLS: &[u8; 32] = b"abcdefghijkmnpqrstuvwxyz23456789";
    const LETTERS: usize = 24;
    let mut bytes = [0u8; 12];
    getrandom::fill(&mut bytes).map_err(|_| Error::StartFailed)?;
    // Not every byte maps to a letter without bias, so draw again if need be.
    while usize::from(bytes[0]) >= 256 - 256 % LETTERS {
        getrandom::fill(&mut bytes[..1]).map_err(|_| Error::StartFailed)?;
    }
    let text: String = bytes
        .iter()
        .enumerate()
        .map(|(i, &b)| {
            let among = if i == 0 { LETTERS } else { SYMBOLS.len() };
            SYMBOLS[usize::from(b) % among] as char
        })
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
        assert_eq!(a.passphrase.len(), 8);
        let tag = a.ssid.strip_prefix("Boxcar-").unwrap();
        assert_eq!(tag.len(), 4);
        assert!(tag.starts_with(|c: char| c.is_ascii_lowercase()));
    }

    #[test]
    fn debug_output_hides_the_passphrase() {
        let network = Network {
            credentials: new_credentials().unwrap(),
            address: Ipv4Addr::new(10, 42, 0, 1),
            radio: None,
        };
        assert!(!format!("{network:?}").contains(&network.credentials.passphrase));
    }

    #[test]
    fn the_radio_is_described_and_slowness_is_said() {
        let radio = |band, channel, width_mhz| Radio {
            band,
            channel,
            width_mhz,
        };
        let fast = radio(Band::Ghz5, Some(36), Some(80));
        assert_eq!(fast.describe(), "5 GHz, channel 36, 80 MHz wide");
        assert_eq!(fast.warning(), None);
        assert_eq!(radio(Band::Ghz5, None, None).describe(), "5 GHz");
        assert!(radio(Band::Ghz2, Some(6), Some(40)).warning().is_some());
        assert!(radio(Band::Ghz5, Some(36), Some(20)).warning().is_some());
    }

    #[test]
    fn stop_without_a_network_is_quiet() {
        assert_eq!(Hotspot.stop(), Ok(()));
    }
}
