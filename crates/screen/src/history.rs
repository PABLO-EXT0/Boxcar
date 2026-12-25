//! The shelf: what this device has sent and received, kept across restarts.
//!
//! Only files that arrived and passed their check are listed. A folder is one
//! entry. Each device keeps its own list.

use std::fs;
use std::io;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::{DeviceKind, Kind};

/// The most entries kept; the oldest go first.
pub const CAP: usize = 500;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// What the screen uses to ask for something to be done with this entry.
    #[serde(default)]
    pub id: u64,
    /// Names the trip and the thing in it, so that telling it twice changes
    /// the entry and does not add another.
    #[serde(default)]
    pub key: String,
    pub name: String,
    pub kind: Kind,
    pub folder: bool,
    pub files: usize,
    pub bytes: u64,
    /// Seconds since 1970.
    pub time: u64,
    /// Sent from here; otherwise received here.
    pub sent: bool,
    /// What the other device was.
    pub with: DeviceKind,
    /// Where it is on this device: below the folder for received files, or for
    /// a sent one a path or `content://` address. Never shown to the screen.
    #[serde(default)]
    pub at: Option<String>,
}

#[derive(Default)]
pub(crate) struct History {
    path: Option<PathBuf>,
    /// Newest first.
    entries: Vec<Entry>,
    next: u64,
}

impl History {
    /// Reads the list. A file that cannot be understood is set aside (as
    /// `.bad`) and the list starts empty; single bad entries are skipped.
    pub fn open(path: Option<PathBuf>) -> Self {
        let mut entries: Vec<Entry> = Vec::new();
        if let Some(path) = &path {
            if let Ok(bytes) = fs::read(path) {
                match serde_json::from_slice::<Vec<serde_json::Value>>(&bytes) {
                    Ok(all) => entries.extend(
                        all.into_iter()
                            .filter_map(|v| serde_json::from_value(v).ok()),
                    ),
                    Err(_) => {
                        let _ = fs::rename(path, path.with_extension("bad"));
                    }
                }
            }
        }
        entries.truncate(CAP);
        let next = entries.iter().map(|e| e.id).max().unwrap_or(0);
        Self {
            path,
            entries,
            next,
        }
    }

    pub fn list(&self) -> &[Entry] {
        &self.entries
    }

    pub fn get(&self, id: u64) -> Option<&Entry> {
        self.entries.iter().find(|e| e.id == id)
    }

    /// Adds entries, or brings those with a known key up to date. Call `save`
    /// afterwards. Returns their ids.
    pub fn put(&mut self, new: Vec<Entry>) -> Vec<u64> {
        let mut ids = Vec::new();
        let mut added = Vec::new();
        for mut entry in new {
            match self.entries.iter_mut().find(|e| e.key == entry.key) {
                Some(old) => {
                    entry.id = old.id;
                    entry.time = old.time;
                    entry.at = entry.at.or_else(|| old.at.take());
                    *old = entry;
                    ids.push(old.id);
                }
                None => {
                    self.next += 1;
                    entry.id = self.next;
                    ids.push(entry.id);
                    added.push(entry);
                }
            }
        }
        self.entries.splice(0..0, added);
        self.entries.truncate(CAP);
        ids
    }

    pub fn place(&mut self, id: u64, at: Option<String>) {
        if let Some(entry) = self.entries.iter_mut().find(|e| e.id == id) {
            entry.at = at;
        }
    }

    /// Takes an entry off the list. The file is left alone.
    pub fn remove(&mut self, id: u64) {
        self.entries.retain(|e| e.id != id);
    }

    pub fn save(&self) -> io::Result<()> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        let part = path.with_extension("tmp");
        fs::write(&part, serde_json::to_vec(&self.entries)?)?;
        fs::rename(&part, path)
    }
}

/// The kinds of file that may be handed to their usual program on a computer.
/// The other device chose the name, so anything that could run is left out:
/// programs, scripts, launchers, web pages, and office files that hold macros.
const OPENABLE: &[&str] = &[
    "jpg", "jpeg", "png", "gif", "webp", "heic", "heif", "bmp", "tif", "tiff", "avif", "dng",
    "mp4", "mkv", "mov", "avi", "webm", "m4v", "3gp", "mp3", "m4a", "flac", "wav", "ogg", "opus",
    "aac", "pdf", "txt", "md", "csv", "docx", "xlsx", "pptx", "odt", "ods", "odp", "epub",
];

const PHOTOS: &[&str] = &[
    "jpg", "jpeg", "png", "gif", "webp", "heic", "heif", "bmp", "tif", "tiff", "avif", "dng",
];
const VIDEOS: &[&str] = &["mp4", "mkv", "mov", "avi", "webm", "m4v", "3gp"];

/// An app that received files can be handed to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Partner {
    /// Shrinks videos.
    Vidsize,
    /// The gallery: photos and videos, on a phone.
    Sleeve,
}

impl Partner {
    pub fn name(self) -> &'static str {
        match self {
            Self::Vidsize => "VidSize",
            Self::Sleeve => "Sleeve",
        }
    }

    /// The extensions of the files it takes.
    pub fn types(self) -> Vec<&'static str> {
        match self {
            Self::Vidsize => VIDEOS.to_vec(),
            Self::Sleeve => [PHOTOS, VIDEOS].concat(),
        }
    }

    pub fn takes(self, name: &str) -> bool {
        name.rsplit_once('.').is_some_and(|(stem, ext)| {
            !stem.is_empty() && self.types().contains(&ext.to_ascii_lowercase().as_str())
        })
    }
}

/// Whether a file of this name may be opened. `executable` is whether the
/// system would run the file itself.
pub fn openable(name: &str, executable: bool) -> bool {
    let Some((stem, ext)) = name.rsplit_once('.') else {
        return false;
    };
    !executable && !stem.is_empty() && OPENABLE.contains(&ext.to_ascii_lowercase().as_str())
}

/// The kinds of file a phone's "Open" may hand on: the same ones, and an app
/// package, which Android asks about first.
pub fn phone_types() -> Vec<&'static str> {
    OPENABLE.iter().copied().chain(["apk"]).collect()
}

/// Whether a phone offers "Open" for a file of this name.
pub fn openable_on_phone(name: &str) -> bool {
    let Some((stem, ext)) = name.rsplit_once('.') else {
        return false;
    };
    !stem.is_empty() && phone_types().contains(&ext.to_ascii_lowercase().as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(key: &str, at: Option<&str>) -> Entry {
        Entry {
            id: 0,
            key: key.into(),
            name: key.into(),
            kind: Kind::Doc,
            folder: false,
            files: 1,
            bytes: 3,
            time: 1,
            sent: false,
            with: DeviceKind::Phone,
            at: at.map(str::to_owned),
        }
    }

    #[test]
    fn each_partner_gets_only_what_it_takes() {
        assert!(Partner::Vidsize.takes("a.MP4"));
        assert!(!Partner::Vidsize.takes("a.jpg"));
        assert!(Partner::Sleeve.takes("a.jpg") && Partner::Sleeve.takes("a.mkv"));
        for name in ["a.pdf", "noext", ".mp4", "a.mp4.exe"] {
            assert!(!Partner::Sleeve.takes(name), "{name}");
        }
    }

    #[test]
    fn survives_a_restart_newest_first_without_doubles() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("history.json");
        let mut h = History::open(Some(path.clone()));
        let a = h.put(vec![entry("a", Some("a.txt"))])[0];
        h.put(vec![entry("b", None)]);
        // Told again, without knowing where: the place is kept.
        assert_eq!(h.put(vec![entry("a", None)]), vec![a]);
        h.save().unwrap();
        let mut h = History::open(Some(path.clone()));
        let names: Vec<_> = h.list().iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["b", "a"]);
        assert_eq!(h.get(a).unwrap().at.as_deref(), Some("a.txt"));
        h.remove(a);
        h.save().unwrap();
        let mut h = History::open(Some(path));
        assert_eq!(h.list().len(), 1);
        assert!(h.put(vec![entry("c", None)])[0] > a);
    }

    #[test]
    fn keeps_only_the_newest() {
        let mut h = History::open(None);
        for n in 0..CAP + 7 {
            h.put(vec![entry(&n.to_string(), None)]);
        }
        assert_eq!(h.list().len(), CAP);
        assert_eq!(h.list()[0].name, (CAP + 6).to_string());
    }

    #[test]
    fn a_damaged_file_is_set_aside_and_a_bad_entry_skipped() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("history.json");
        fs::write(&path, b"[{\"name\": ").unwrap();
        assert!(History::open(Some(path.clone())).list().is_empty());
        assert!(tmp.path().join("history.bad").exists());
        let good = serde_json::to_value(entry("a", None)).unwrap();
        fs::write(
            &path,
            serde_json::to_vec(&serde_json::json!([{"name": 5}, good])).unwrap(),
        )
        .unwrap();
        assert_eq!(History::open(Some(path)).list().len(), 1);
    }

    #[test]
    fn a_phone_also_opens_app_packages_and_nothing_else() {
        for name in ["a.jpg", "A.PDF", "game.apk", "Game.APK"] {
            assert!(openable_on_phone(name), "{name}");
        }
        for name in [
            "a.html",
            "a.svg",
            "a.sh",
            "a.exe",
            "a.apk.html",
            ".apk",
            "noext",
        ] {
            assert!(!openable_on_phone(name), "{name}");
        }
    }

    #[test]
    fn only_documents_and_media_open() {
        for name in ["a.jpg", "A.PDF", "song.flac", "x.tar.txt", "Report 2.docx"] {
            assert!(openable(name, false), "{name}");
        }
        for name in [
            "a.exe",
            "a.msi",
            "a.bat",
            "a.cmd",
            "a.ps1",
            "a.sh",
            "a.desktop",
            "a.AppImage",
            "a.jar",
            "a.lnk",
            "a.scr",
            "a.vbs",
            "a.apk",
            "a.html",
            "a.svg",
            "a.docm",
            "a.pdf.exe",
            "noext",
            ".jpg",
            "a.jpg.",
            "a.",
        ] {
            assert!(!openable(name, false), "{name}");
        }
        assert!(!openable("a.jpg", true), "marked as a program");
    }
}
