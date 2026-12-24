//! What is known about a network this phone hosts. Plain Rust, so it is tested
//! on any computer.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};

use crate::Error;

/// How every hosted network's name starts. Android wants `DIRECT-` and two
/// letters or digits; ours are fixed, so that a network left over from an
/// earlier run is recognised and no one else's is ever removed.
const NAME_PREFIX: &str = "DIRECT-bx-";

/// The network to make. The caller chooses both.
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostRequest {
    /// `DIRECT-bx-` and something after it, at most 32 bytes.
    pub ssid: String,
    /// WPA2, 8 to 63 printable ASCII characters.
    pub passphrase: String,
}

// By hand, so the passphrase cannot end up in a log.
impl std::fmt::Debug for HostRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostRequest")
            .field("ssid", &self.ssid)
            .finish_non_exhaustive()
    }
}

fn printable(text: &str) -> bool {
    text.bytes().all(|b| b == b' ' || b.is_ascii_graphic())
}

impl HostRequest {
    #[cfg_attr(not(any(target_os = "android", test)), allow(dead_code))]
    pub(crate) fn validate(&self) -> Result<(), Error> {
        let name = &self.ssid;
        if !(name.starts_with(NAME_PREFIX)
            && name.len() > NAME_PREFIX.len()
            && name.len() <= 32
            && printable(name))
        {
            return Err(Error::Invalid(
                "the network name must start with DIRECT-bx- and be at most 32 characters",
            ));
        }
        // The message never quotes it.
        if !((8..=63).contains(&self.passphrase.len()) && printable(&self.passphrase)) {
            return Err(Error::Invalid(
                "the password must be 8 to 63 plain characters",
            ));
        }
        Ok(())
    }
}

/// A hosted network that is up.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostInfo {
    /// This phone's IPv4 address on it, seen on the interface.
    pub address: String,
}

/// A change to the hosted network.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum HostEvent {
    Started {
        info: HostInfo,
    },
    /// The network went away by itself.
    Lost,
    /// The app ended it, or moved on after a loss.
    Stopped,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum HostStatus {
    #[default]
    Idle,
    Hosting {
        info: HostInfo,
    },
    Lost,
}

type Listener = Arc<dyn Fn(&HostEvent) + Send + Sync>;

#[derive(Default)]
struct Inner {
    status: HostStatus,
    listeners: Vec<Listener>,
}

#[derive(Clone, Default)]
pub(crate) struct HostTracker(Arc<Mutex<Inner>>);

impl HostTracker {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn status(&self) -> HostStatus {
        self.lock().status.clone()
    }

    pub(crate) fn listen(&self, listener: impl Fn(&HostEvent) + Send + Sync + 'static) {
        self.lock().listeners.push(Arc::new(listener));
    }

    #[cfg_attr(not(any(target_os = "android", test)), allow(dead_code))]
    pub(crate) fn apply(&self, event: HostEvent) {
        let listeners = {
            let mut inner = self.lock();
            inner.status = match &event {
                HostEvent::Started { info } => HostStatus::Hosting { info: info.clone() },
                HostEvent::Lost => HostStatus::Lost,
                HostEvent::Stopped => HostStatus::Idle,
            };
            inner.listeners.clone()
        };
        // Unlocked, so a listener may ask for the status.
        for listener in listeners {
            listener(&event);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(ssid: &str, passphrase: &str) -> HostRequest {
        HostRequest {
            ssid: ssid.into(),
            passphrase: passphrase.into(),
        }
    }

    #[test]
    fn follows_what_the_phone_reports() {
        let tracker = HostTracker::default();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (log, inside) = (seen.clone(), tracker.clone());
        tracker.listen(move |_| log.lock().unwrap().push(inside.status()));

        for json in [
            r#"{"type":"started","info":{"address":"192.168.49.1"}}"#,
            r#"{"type":"lost"}"#,
            r#"{"type":"stopped"}"#,
        ] {
            tracker.apply(serde_json::from_str(json).unwrap());
        }

        let info = HostInfo {
            address: "192.168.49.1".into(),
        };
        assert_eq!(
            *seen.lock().unwrap(),
            [
                HostStatus::Hosting { info },
                HostStatus::Lost,
                HostStatus::Idle
            ]
        );
    }

    #[test]
    fn checks_the_name_and_password() {
        let ok = |ssid: &str, pass: &str| request(ssid, pass).validate().is_ok();
        let name = "DIRECT-bx-ab12";
        assert!(ok(name, "12345678"));
        assert!(ok(
            &format!("DIRECT-bx-{}", "a".repeat(22)),
            &"p".repeat(63)
        ));
        for bad in [
            "DIRECT-bx-",
            "DIRECT-zz-ab12",
            "Boxcar-ab12",
            "DIRECT-bx-é",
            "DIRECT-bx-a\n",
        ] {
            assert!(!ok(bad, "12345678"), "{bad:?}");
        }
        assert!(!ok(&format!("DIRECT-bx-{}", "a".repeat(23)), "12345678"));
        for bad in ["1234567", &"p".repeat(64), "pässword", "pass\0word"] {
            assert!(!ok(name, bad));
        }
    }

    #[test]
    fn passphrase_is_not_printed_or_echoed() {
        let short = request("DIRECT-bx-a", "hunter2");
        assert!(!format!("{short:?}").contains("hunter2"));
        let error = short.validate().unwrap_err();
        assert!(!format!("{error} {error:?}").contains("hunter2"));
    }
}
