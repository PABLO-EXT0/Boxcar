use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::handshake::noise_builder;
use crate::Error;

const MAX_NAME_CHARS: usize = 64;

/// A device's public identity key. Displays as 64 hex characters.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DeviceId(pub(crate) [u8; 32]);

impl fmt::Display for DeviceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|b| write!(f, "{b:02x}"))
    }
}

impl fmt::Debug for DeviceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "DeviceId({self})")
    }
}

impl FromStr for DeviceId {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self, Error> {
        let bad = || Error::Protocol("not a device id");
        if s.len() != 64 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(bad());
        }
        let mut id = [0u8; 32];
        for (i, byte) in id.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).map_err(|_| bad())?;
        }
        Ok(Self(id))
    }
}

/// A device this one has paired with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Peer {
    pub id: DeviceId,
    pub name: String,
    /// Seconds since 1970.
    pub paired_at: u64,
}

#[derive(Clone, Serialize, Deserialize)]
struct Saved {
    private_key: [u8; 32],
    public_key: [u8; 32],
    peers: Vec<Peer>,
}

struct Inner {
    path: PathBuf,
    name: String,
    saved: Saved,
}

/// This device's identity key and its paired devices, kept in one file.
///
/// Open it once and clone it: clones share the same state.
#[derive(Clone)]
pub struct Store(Arc<Mutex<Inner>>);

impl Store {
    /// Loads the file at `path`, creating a new identity if there is none.
    /// `name` is what the other device will call this one.
    ///
    /// The file holds the private key: put it in the app's private data folder.
    pub fn open(path: impl AsRef<Path>, name: &str) -> Result<Self, Error> {
        let path = path.as_ref().to_path_buf();
        let saved = match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(store_error)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let keys = noise_builder(crate::handshake::CONNECT_PATTERN)?.generate_keypair()?;
                let saved = Saved {
                    private_key: keys.private.try_into().map_err(|_| bad_key())?,
                    public_key: keys.public.try_into().map_err(|_| bad_key())?,
                    peers: Vec::new(),
                };
                write_private(&path, &saved).map_err(store_error)?;
                saved
            }
            Err(e) => return Err(store_error(e)),
        };
        let name = clean_name(name);
        Ok(Self(Arc::new(Mutex::new(Inner { path, name, saved }))))
    }

    /// This device's own public identity.
    pub fn id(&self) -> DeviceId {
        DeviceId(self.lock().saved.public_key)
    }

    pub fn name(&self) -> String {
        self.lock().name.clone()
    }

    pub fn peers(&self) -> Vec<Peer> {
        self.lock().saved.peers.clone()
    }

    pub fn peer(&self, id: DeviceId) -> Option<Peer> {
        self.lock().saved.peers.iter().find(|p| p.id == id).cloned()
    }

    /// Forgets a device, so it can no longer connect. Returns false if it was
    /// not paired. Streams that are already open are not closed.
    pub fn unpair(&self, id: DeviceId) -> Result<bool, Error> {
        let mut inner = self.lock();
        let mut next = inner.saved.clone();
        next.peers.retain(|p| p.id != id);
        if next.peers.len() == inner.saved.peers.len() {
            return Ok(false);
        }
        write_private(&inner.path, &next).map_err(store_error)?;
        inner.saved = next;
        Ok(true)
    }

    pub(crate) fn private_key(&self) -> [u8; 32] {
        self.lock().saved.private_key
    }

    pub(crate) fn add_peer(&self, id: DeviceId, name: &str) -> Result<Peer, Error> {
        let paired_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let peer = Peer {
            id,
            name: clean_name(name),
            paired_at,
        };
        let mut inner = self.lock();
        let mut next = inner.saved.clone();
        next.peers.retain(|p| p.id != id);
        next.peers.push(peer.clone());
        write_private(&inner.path, &next).map_err(store_error)?;
        inner.saved = next;
        Ok(peer)
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        // State is only replaced whole, so a poisoned lock is still consistent.
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

fn clean_name(name: &str) -> String {
    name.chars()
        .filter(|c| !c.is_control())
        .take(MAX_NAME_CHARS)
        .collect()
}

fn store_error(e: impl fmt::Display) -> Error {
    Error::Store(e.to_string())
}

fn bad_key() -> Error {
    Error::Protocol("identity key has the wrong length")
}

/// Replaces the file in one step, readable by the owner only on Unix.
fn write_private(path: &Path, saved: &Saved) -> io::Result<()> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    match fs::remove_file(&tmp) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&tmp)?;
    file.write_all(&serde_json::to_vec(saved)?)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&tmp, path)
}
