//! Joining another Boxcar device's temporary Wi-Fi network, from a computer.
//!
//! Nothing about the network is saved, and the password is handed to the system
//! without appearing in a process's arguments. See `README.md`.

#[cfg(any(target_os = "linux", windows))]
use std::sync::TryLockError;
use std::{fmt, net::Ipv4Addr, sync::Mutex};

use crate::Error;

#[cfg(any(target_os = "linux", all(test, unix)))]
mod linux;
#[cfg(any(windows, test))]
mod windows;

#[cfg(target_os = "linux")]
type Session = linux::Linux<linux::Real>;
#[cfg(windows)]
type Session = windows::Windows<windows::Real>;

/// A joined network.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Joined {
    /// This computer's address on the network.
    pub local: Ipv4Addr,
    /// The device that made the network; connect to it.
    pub host: Ipv4Addr,
}

/// This computer's join to another device's network.
///
/// The methods block, so call them away from the UI thread. Dropping it leaves
/// the network.
#[derive(Default)]
pub struct Joiner {
    #[cfg(any(target_os = "linux", windows))]
    session: Mutex<Session>,
    #[cfg(not(any(target_os = "linux", windows)))]
    session: Mutex<()>,
}

impl fmt::Debug for Joiner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Joiner")
    }
}

#[cfg(any(target_os = "linux", windows))]
impl Joiner {
    /// Joins the WPA2 network `name`, leaving one joined before. Returns once
    /// this computer has an address on it, which can take half a minute.
    pub fn join(&self, name: &str, password: &str) -> Result<Joined, Error> {
        check(name, password)?;
        self.session().join(name, password)
    }

    /// Leaves the network, so that the system can go back to the usual one.
    /// Does nothing if none is joined.
    pub fn leave(&self) {
        self.session().leave();
    }

    /// Leaves unless a join or leave is under way, and never waits for one.
    /// False if one was: the network is then not left.
    pub fn try_leave(&self) -> bool {
        let mut session = match self.session.try_lock() {
            Ok(session) => session,
            Err(TryLockError::Poisoned(e)) => e.into_inner(),
            Err(TryLockError::WouldBlock) => return false,
        };
        session.leave();
        true
    }

    /// True once, when the joined network has gone. Ask about once a second.
    /// Never waits: false while a join or leave is under way.
    pub fn lost(&self) -> bool {
        self.session.try_lock().is_ok_and(|mut s| s.lost())
    }

    /// Whether a network is joined, as far as was last seen. False while a
    /// join or leave is under way.
    pub fn is_joined(&self) -> bool {
        self.session.try_lock().is_ok_and(|s| s.is_joined())
    }

    fn session(&self) -> std::sync::MutexGuard<'_, Session> {
        self.session.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
impl Joiner {
    pub fn join(&self, _name: &str, _password: &str) -> Result<Joined, Error> {
        Err(Error::Unsupported)
    }

    pub fn leave(&self) {}

    pub fn try_leave(&self) -> bool {
        true
    }

    pub fn lost(&self) -> bool {
        false
    }

    pub fn is_joined(&self) -> bool {
        false
    }
}

/// Removes what a crash may have left of an earlier join, which on Linux can
/// keep the card on that network. Call it when the app starts. It would also
/// end a join that is in use.
pub fn cleanup_stale() {
    #[cfg(target_os = "linux")]
    linux::cleanup_stale(&linux::Real);
    // Windows saves nothing: the profile there is temporary.
}

/// Refuses what cannot be a network name or a WPA2 passphrase, so that nothing
/// odd reaches the system.
#[cfg(any(target_os = "linux", windows, test))]
fn check(name: &str, password: &str) -> Result<(), Error> {
    let odd = |c: char| c.is_control() || matches!(c, '\u{fffe}' | '\u{ffff}');
    // A leading hyphen could be read as an option.
    if name.is_empty() || name.len() > 32 || name.starts_with('-') || name.chars().any(odd) {
        return Err(Error::BadName);
    }
    if !(8..=63).contains(&password.len()) || !password.bytes().all(|b| (b' '..=b'~').contains(&b))
    {
        return Err(Error::BadPassword);
    }
    Ok(())
}

/// The host is the network's DHCP server, else its gateway, else the first
/// address beside ours.
#[cfg(any(target_os = "linux", windows, test))]
fn joined(local: Ipv4Addr, dhcp: Option<Ipv4Addr>, gateway: Option<Ipv4Addr>) -> Joined {
    let usable = |a: &Ipv4Addr| !a.is_unspecified() && !a.is_broadcast() && *a != local;
    let first = || {
        let [a, b, c, _] = local.octets();
        Ipv4Addr::new(a, b, c, 1)
    };
    Joined {
        local,
        host: dhcp
            .filter(usable)
            .or(gateway.filter(usable))
            .unwrap_or_else(first),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(any(target_os = "linux", windows))]
    #[test]
    fn leaving_at_exit_does_not_wait_for_a_busy_joiner() {
        let joiner = Joiner::default();
        let busy = joiner.session();
        assert!(!joiner.try_leave());
        drop(busy);
        assert!(joiner.try_leave());
    }

    #[test]
    fn names_and_passwords_are_checked() {
        for name in ["Boxcar-ab3k", "DIRECT-bx-ab3k", "é", &"n".repeat(32)] {
            assert_eq!(check(name, "12345678"), Ok(()), "{name}");
        }
        for name in [
            "",
            "-x",
            "--ask",
            "a\nb",
            "a\0",
            &"n".repeat(33),
            &"é".repeat(17),
        ] {
            assert_eq!(check(name, "12345678"), Err(Error::BadName));
        }
        assert_eq!(check("n", &"p".repeat(63)), Ok(()));
        for password in ["1234567", &"p".repeat(64), "1234567\n", "pässword1"] {
            assert_eq!(check("n", password), Err(Error::BadPassword));
        }
    }

    #[test]
    fn the_host_is_the_dhcp_server_then_the_gateway_then_the_first_address() {
        let ip = |d| Ipv4Addr::new(192, 168, 49, d);
        assert_eq!(joined(ip(7), Some(ip(2)), Some(ip(3))).host, ip(2));
        assert_eq!(joined(ip(7), None, Some(ip(3))).host, ip(3));
        let none = Some(Ipv4Addr::UNSPECIFIED);
        assert_eq!(joined(ip(7), none, None).host, ip(1));
    }
}
