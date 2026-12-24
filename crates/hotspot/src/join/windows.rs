//! Windows: Native Wifi, with a temporary profile that Windows never saves.
//!
//! Scanning and asking which network is connected need location permission
//! from Windows 11 24H2 on, so neither is done: connecting is followed through
//! its notifications.

use std::net::Ipv4Addr;

use super::{joined, Joined};
use crate::Error;

#[cfg(windows)]
mod native;
#[cfg(windows)]
pub use native::Real;

/// How often to ask again while Windows has not heard the network yet.
const ATTEMPTS: usize = 5;
/// How often to look for an address, a quarter of a second apart.
const LOOKS: usize = 80;

#[derive(Clone, Copy, Debug)]
pub struct Interface {
    pub id: u128,
    pub connected: bool,
    pub radio_on: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct Link {
    pub local: Ipv4Addr,
    pub dhcp: Option<Ipv4Addr>,
    pub gateway: Option<Ipv4Addr>,
}

/// Every call out to Windows, so tests can fake them.
pub trait Wlan: Send {
    fn interfaces(&mut self) -> Result<Vec<Interface>, Error>;
    /// Connects with a temporary profile and waits for Windows to say how it
    /// went.
    fn connect(&mut self, id: u128, ssid: &[u8], profile: &str) -> Result<(), Error>;
    /// False once the connection made by `connect` has ended or been replaced.
    fn still_ours(&mut self) -> bool;
    fn disconnect(&mut self, id: u128);
    /// The IPv4 address of the interface, once it has a real one.
    fn link(&mut self, id: u128) -> Option<Link>;
    fn pause(&self);
}

#[derive(Default)]
pub struct Windows<W: Wlan> {
    wlan: W,
    /// The interface that we connected.
    ours: Option<u128>,
}

impl<W: Wlan> Windows<W> {
    pub fn join(&mut self, name: &str, password: &str) -> Result<Joined, Error> {
        self.leave();
        let cards = self.wlan.interfaces()?;
        if cards.is_empty() {
            return Err(Error::NoWifi);
        }
        // A card that is doing nothing is best: the other keeps its network.
        let card = cards
            .iter()
            .filter(|c| c.radio_on)
            .min_by_key(|c| c.connected)
            .ok_or(Error::WifiOff)?;
        let id = card.id;
        let profile = profile(name, password);
        let mut attempt = 1;
        loop {
            match self.wlan.connect(id, name.as_bytes(), &profile) {
                Ok(()) => break,
                Err(Error::NoSuchNetwork) if attempt < ATTEMPTS => {
                    attempt += 1;
                    for _ in 0..8 {
                        self.wlan.pause();
                    }
                }
                Err(error) => return Err(error),
            }
        }
        for _ in 0..LOOKS {
            if let Some(link) = self.wlan.link(id) {
                self.ours = Some(id);
                return Ok(joined(link.local, link.dhcp, link.gateway));
            }
            self.wlan.pause();
        }
        self.wlan.disconnect(id);
        Err(Error::NoJoinAddress)
    }

    pub fn leave(&mut self) {
        if let Some(id) = self.ours.take() {
            if self.wlan.still_ours() {
                self.wlan.disconnect(id);
            }
        }
    }

    pub fn lost(&mut self) -> bool {
        if self.ours.is_none() || self.wlan.still_ours() {
            return false;
        }
        self.ours = None;
        true
    }

    pub fn is_joined(&self) -> bool {
        self.ours.is_some()
    }
}

impl<W: Wlan> Drop for Windows<W> {
    fn drop(&mut self) {
        self.leave();
    }
}

/// The WPA2 profile. It holds the password, so it is only ever handed to
/// `WlanConnect`.
fn profile(name: &str, password: &str) -> String {
    let hex: String = name.bytes().map(|b| format!("{b:02X}")).collect();
    let (name, password) = (xml(name), xml(password));
    format!(
        "<?xml version=\"1.0\"?>\
<WLANProfile xmlns=\"http://www.microsoft.com/networking/WLAN/profile/v1\">\
<name>boxcar-join</name>\
<SSIDConfig><SSID><hex>{hex}</hex><name>{name}</name></SSID></SSIDConfig>\
<connectionType>ESS</connectionType>\
<connectionMode>manual</connectionMode>\
<MSM><security>\
<authEncryption><authentication>WPA2PSK</authentication><encryption>AES</encryption>\
<useOneX>false</useOneX></authEncryption>\
<sharedKey><keyType>passPhrase</keyType><protected>false</protected>\
<keyMaterial>{password}</keyMaterial></sharedKey>\
</security></MSM></WLANProfile>"
    )
}

fn xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

#[cfg(test)]
mod tests {
    use std::{
        collections::VecDeque,
        sync::{Arc, Mutex},
    };

    use super::*;

    #[derive(Default)]
    struct State {
        cards: Vec<Interface>,
        results: VecDeque<Result<(), Error>>,
        connects: Vec<u128>,
        disconnects: Vec<u128>,
        addressed: bool,
        replaced: bool,
    }

    #[derive(Default)]
    struct Fake(Arc<Mutex<State>>);

    impl Wlan for Fake {
        fn interfaces(&mut self) -> Result<Vec<Interface>, Error> {
            Ok(self.0.lock().unwrap().cards.clone())
        }
        fn connect(&mut self, id: u128, _: &[u8], _: &str) -> Result<(), Error> {
            let mut state = self.0.lock().unwrap();
            state.connects.push(id);
            state.results.pop_front().unwrap_or(Ok(()))
        }
        fn still_ours(&mut self) -> bool {
            !self.0.lock().unwrap().replaced
        }
        fn disconnect(&mut self, id: u128) {
            self.0.lock().unwrap().disconnects.push(id);
        }
        fn link(&mut self, _: u128) -> Option<Link> {
            self.0.lock().unwrap().addressed.then_some(Link {
                local: Ipv4Addr::new(192, 168, 137, 24),
                dhcp: Some(Ipv4Addr::new(192, 168, 137, 1)),
                gateway: None,
            })
        }
        fn pause(&self) {}
    }

    fn card(id: u128, connected: bool, radio_on: bool) -> Interface {
        Interface {
            id,
            connected,
            radio_on,
        }
    }

    fn joiner() -> (Windows<Fake>, Arc<Mutex<State>>) {
        let fake = Fake::default();
        let state = fake.0.clone();
        state.lock().unwrap().cards = vec![card(1, true, true), card(2, false, true)];
        state.lock().unwrap().addressed = true;
        let joiner = Windows {
            wlan: fake,
            ours: None,
        };
        (joiner, state)
    }

    #[test]
    fn joins_on_the_idle_card_and_leaves_once() {
        let (mut joiner, state) = joiner();
        let joined = joiner.join("Boxcar-ab3k", "12345678").unwrap();
        assert_eq!(joined.host, Ipv4Addr::new(192, 168, 137, 1));
        assert!(joiner.is_joined() && !joiner.lost());
        joiner.leave();
        drop(joiner);
        assert_eq!(state.lock().unwrap().disconnects, [2]);
    }

    #[test]
    fn a_connection_that_is_no_longer_ours_is_left_alone() {
        let (mut joiner, state) = joiner();
        joiner.join("Boxcar-ab3k", "12345678").unwrap();
        state.lock().unwrap().replaced = true;
        assert!(joiner.lost());
        assert!(!joiner.lost());
        drop(joiner);
        assert!(state.lock().unwrap().disconnects.is_empty());
    }

    #[test]
    fn a_network_not_heard_yet_is_asked_for_again() {
        let (mut joiner, state) = joiner();
        state.lock().unwrap().results = [Err(Error::NoSuchNetwork), Ok(())].into();
        joiner.join("Boxcar-ab3k", "12345678").unwrap();
        assert_eq!(state.lock().unwrap().connects.len(), 2);
        state.lock().unwrap().results = vec![Err(Error::NoSuchNetwork); ATTEMPTS].into();
        assert_eq!(
            joiner.join("Boxcar-ab3k", "12345678"),
            Err(Error::NoSuchNetwork)
        );
    }

    #[test]
    fn failures_leave_nothing_joined() {
        let (mut joiner, state) = joiner();
        state.lock().unwrap().results = [Err(Error::WrongPassword)].into();
        assert_eq!(
            joiner.join("Boxcar-ab3k", "12345678"),
            Err(Error::WrongPassword)
        );
        assert!(state.lock().unwrap().disconnects.is_empty());
        state.lock().unwrap().addressed = false;
        assert_eq!(
            joiner.join("Boxcar-ab3k", "12345678"),
            Err(Error::NoJoinAddress)
        );
        assert!(!joiner.is_joined());
        assert_eq!(state.lock().unwrap().disconnects, [2]);
        state.lock().unwrap().cards = vec![card(1, false, false)];
        assert_eq!(joiner.join("n", "12345678"), Err(Error::WifiOff));
        state.lock().unwrap().cards.clear();
        assert_eq!(joiner.join("n", "12345678"), Err(Error::NoWifi));
    }

    #[test]
    fn the_profile_is_escaped() {
        let text = profile("a<&>b", "pa\"ss'</keyMaterial>");
        assert!(text.contains("<hex>613C263E62</hex><name>a&lt;&amp;&gt;b</name>"));
        assert!(text.contains("<keyMaterial>pa&quot;ss&apos;&lt;/keyMaterial&gt;</keyMaterial>"));
        assert_eq!(text.matches("</keyMaterial>").count(), 1);
    }
}
