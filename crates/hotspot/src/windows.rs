//! Windows 10 and 11: a Wi-Fi Direct "legacy" access point. Windows gives
//! devices on it no internet access, and takes it down when the app exits.

use std::net::Ipv4Addr;

use crate::{new_credentials, Credentials, Error, Network};

#[cfg(windows)]
mod winrt;
#[cfg(windows)]
pub use winrt::Real;

/// The address Windows gives itself on a network it hosts.
const HOST_ADDRESS: Ipv4Addr = Ipv4Addr::new(192, 168, 137, 1);

/// Every call out to Windows, so tests can fake them.
pub trait Radio {
    /// Starts advertising. Returns once Windows says it has started.
    fn start(&mut self, credentials: &Credentials) -> Result<(), Error>;
    fn stop(&mut self) -> Result<(), Error>;
    /// Whether a started network is still up.
    fn is_up(&self) -> bool;
    /// This computer's IPv4 addresses.
    fn addresses(&self) -> Vec<Ipv4Addr>;
    fn pause(&self);
}

#[derive(Default)]
pub struct Windows<R> {
    radio: R,
    running: Option<Network>,
}

impl<R: Radio> Windows<R> {
    pub fn start(&mut self) -> Result<Network, Error> {
        if let Some(network) = &self.running {
            if self.radio.is_up() {
                return Ok(network.clone());
            }
            let _ = self.stop();
        }
        // Mobile hotspot and connection sharing use the same address, and both
        // do pass internet on.
        let before = self.radio.addresses();
        if before.contains(&HOST_ADDRESS) {
            return Err(Error::SharingIsOn);
        }
        let credentials = new_credentials()?;
        self.radio.start(&credentials)?;
        // The adapter appears a moment after the network does: up to 15 s.
        for _ in 0..60 {
            if self.radio.addresses().contains(&HOST_ADDRESS) {
                let network = Network {
                    credentials,
                    address: HOST_ADDRESS,
                    radio: None,
                };
                self.running = Some(network.clone());
                return Ok(network);
            }
            self.radio.pause();
        }
        let _ = self.radio.stop();
        Err(Error::NoAddress)
    }

    /// True once, when a running network has gone down by itself.
    pub fn lost(&mut self) -> bool {
        if self.running.is_none() || self.radio.is_up() {
            return false;
        }
        let _ = self.stop();
        true
    }

    pub fn stop(&mut self) -> Result<(), Error> {
        if self.running.take().is_none() {
            return Ok(());
        }
        self.radio.stop()
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    #[derive(Default)]
    struct Fake {
        fail: Option<Error>,
        sharing: bool,
        never_addressed: bool,
        up: bool,
        stops: usize,
        waits: Cell<usize>,
    }

    impl Radio for Fake {
        fn start(&mut self, _: &Credentials) -> Result<(), Error> {
            self.fail.clone().map_or(Ok(()), Err)?;
            self.up = true;
            Ok(())
        }
        fn stop(&mut self) -> Result<(), Error> {
            self.up = false;
            self.stops += 1;
            Ok(())
        }
        fn is_up(&self) -> bool {
            self.up
        }
        fn addresses(&self) -> Vec<Ipv4Addr> {
            // The address shows up only after a couple of looks.
            if self.sharing || (self.up && !self.never_addressed && self.waits.get() >= 2) {
                vec![HOST_ADDRESS]
            } else {
                vec![Ipv4Addr::new(192, 168, 1, 20)]
            }
        }
        fn pause(&self) {
            self.waits.set(self.waits.get() + 1);
        }
    }

    fn hotspot(fake: Fake) -> Windows<Fake> {
        Windows {
            radio: fake,
            running: None,
        }
    }

    #[test]
    fn waits_for_the_address_then_stops_cleanly() {
        let mut hotspot = hotspot(Fake::default());
        let network = hotspot.start().unwrap();
        assert_eq!(network.address, HOST_ADDRESS);
        assert_eq!(hotspot.start().unwrap(), network);
        assert_eq!(hotspot.stop(), Ok(()));
        assert_eq!(hotspot.stop(), Ok(()));
        assert_eq!(hotspot.radio.stops, 1);
    }

    #[test]
    fn a_network_that_dropped_is_started_again() {
        let mut hotspot = hotspot(Fake::default());
        let first = hotspot.start().unwrap();
        hotspot.radio.up = false;
        assert_ne!(hotspot.start().unwrap(), first);
    }

    #[test]
    fn a_network_that_dropped_is_reported_once() {
        let mut hotspot = hotspot(Fake::default());
        assert!(!hotspot.lost());
        hotspot.start().unwrap();
        assert!(!hotspot.lost());
        hotspot.radio.up = false;
        assert!(hotspot.lost());
        assert!(!hotspot.lost());
        assert_eq!(hotspot.radio.stops, 1);
    }

    #[test]
    fn refuses_while_windows_is_sharing_internet() {
        let mut hotspot = hotspot(Fake {
            sharing: true,
            ..Fake::default()
        });
        assert_eq!(hotspot.start(), Err(Error::SharingIsOn));
        assert!(!hotspot.radio.up);
    }

    #[test]
    fn failures_leave_nothing_running() {
        let mut failing = hotspot(Fake {
            fail: Some(Error::WifiOff),
            ..Fake::default()
        });
        assert_eq!(failing.start(), Err(Error::WifiOff));

        let mut silent = hotspot(Fake {
            never_addressed: true,
            ..Fake::default()
        });
        assert_eq!(silent.start(), Err(Error::NoAddress));
        assert!(!silent.radio.up);
    }
}
