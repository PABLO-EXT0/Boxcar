//! What is known about the link. Plain Rust, so it is tested on any computer.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};

/// Which network to join.
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JoinRequest {
    pub ssid: String,
    /// WPA2, 8 to 63 characters.
    pub passphrase: String,
    /// The laptop's access point, as `aa:bb:cc:dd:ee:ff`, if known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bssid: Option<String>,
    /// How long to wait, the system's question included. 60 s if absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u32>,
}

// By hand, so the passphrase cannot end up in a log.
impl std::fmt::Debug for JoinRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JoinRequest")
            .field("ssid", &self.ssid)
            .field("bssid", &self.bssid)
            .field("timeout_ms", &self.timeout_ms)
            .finish_non_exhaustive()
    }
}

/// A link that is up.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkInfo {
    pub ssid: String,
    /// Android's `Network.getNetworkHandle()`.
    pub network_handle: u64,
    /// The phone's IPv4 address on the link.
    #[serde(default)]
    pub local_address: Option<String>,
    /// The laptop's IPv4 address, when the network says what it is.
    #[serde(default)]
    pub host_address: Option<String>,
}

/// A change to the link.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum LinkEvent {
    Joined {
        link: LinkInfo,
    },
    /// The network went away. The app's sockets stay tied to it, so they fail.
    Lost,
    /// `leave` was called. The app's sockets use the phone's usual network again.
    Left,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum Status {
    #[default]
    Idle,
    Joined {
        link: LinkInfo,
    },
    Lost,
}

type Listener = Arc<dyn Fn(&LinkEvent) + Send + Sync>;

#[derive(Default)]
struct Inner {
    status: Status,
    listeners: Vec<Listener>,
}

#[derive(Clone, Default)]
pub(crate) struct Tracker(Arc<Mutex<Inner>>);

impl Tracker {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn status(&self) -> Status {
        self.lock().status.clone()
    }

    pub(crate) fn listen(&self, listener: impl Fn(&LinkEvent) + Send + Sync + 'static) {
        self.lock().listeners.push(Arc::new(listener));
    }

    #[cfg_attr(not(any(target_os = "android", test)), allow(dead_code))]
    pub(crate) fn apply(&self, event: LinkEvent) {
        let listeners = {
            let mut inner = self.lock();
            inner.status = match &event {
                LinkEvent::Joined { link } => Status::Joined { link: link.clone() },
                LinkEvent::Lost => Status::Lost,
                LinkEvent::Left => Status::Idle,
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

    #[test]
    fn follows_what_the_phone_reports() {
        let tracker = Tracker::default();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (log, inside) = (seen.clone(), tracker.clone());
        tracker.listen(move |_| log.lock().unwrap().push(inside.status()));

        let joined: LinkEvent = serde_json::from_str(
            r#"{"type":"joined","link":{"ssid":"DIRECT-bx","networkHandle":432902426637,
                "localAddress":"192.168.137.20"}}"#,
        )
        .unwrap();
        let LinkEvent::Joined { link } = joined.clone() else {
            panic!("not joined");
        };
        assert_eq!(link.host_address, None);

        tracker.apply(joined);
        tracker.apply(serde_json::from_str(r#"{"type":"lost"}"#).unwrap());
        tracker.apply(serde_json::from_str(r#"{"type":"left"}"#).unwrap());

        assert_eq!(
            *seen.lock().unwrap(),
            [Status::Joined { link }, Status::Lost, Status::Idle]
        );
    }

    #[test]
    fn passphrase_is_not_printed() {
        let request: JoinRequest =
            serde_json::from_str(r#"{"ssid":"a","passphrase":"secret-words"}"#).unwrap();
        assert!(!format!("{request:?}").contains("secret-words"));
    }
}
