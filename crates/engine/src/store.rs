//! Where bytes come from and go to. Implement [`Source`] and [`Sink`] to back
//! the engine with something other than plain paths (Android file descriptors).

use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::names::{check_path, numbered};

/// An open file being sent. `std::fs::File` is one.
pub trait SourceFile: Read + Seek + Send {}
impl<T: Read + Seek + Send> SourceFile for T {}

/// Opens files to send.
pub trait Source: Send + Sync + 'static {
    /// `key` is whatever the job was built with: a path, or a `content://` URI.
    fn open(&self, key: &Path) -> io::Result<Box<dyn SourceFile>>;
}

/// A half-received file. `std::fs::File` is one.
pub trait PartFile: Read + Write + Seek + Send {
    fn set_len(&mut self, len: u64) -> io::Result<()>;
    /// Returns once the bytes are safely stored.
    fn sync(&mut self) -> io::Result<()>;
}

impl PartFile for File {
    fn set_len(&mut self, len: u64) -> io::Result<()> {
        File::set_len(self, len)
    }
    fn sync(&mut self) -> io::Result<()> {
        self.sync_data()
    }
}

/// Names one half-received file. `transfer` is always 32 hex digits.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PartId {
    pub transfer: String,
    pub file: u32,
}

/// Stores received files. All calls may block; the engine runs them off the
/// async threads.
pub trait Sink: Send + Sync + 'static {
    /// Free bytes at the destination, or `None` if it cannot be known.
    fn free_space(&self) -> io::Result<Option<u64>>;
    /// Bytes already held for a part; 0 if there is none.
    fn part_len(&self, id: &PartId) -> io::Result<u64>;
    /// Opens a part for reading and writing, creating it if needed.
    fn open_part(&self, id: &PartId) -> io::Result<Box<dyn PartFile>>;
    /// Turns a checked, closed part into a real file at `path`. It must never
    /// replace an existing file. Returns the name actually used.
    fn commit(&self, id: &PartId, path: &[String], mtime: Option<u64>) -> io::Result<String>;
    /// Deletes a part. Succeeds if there is none.
    fn discard(&self, id: &PartId) -> io::Result<()>;
    /// Everything appended for this transfer; empty if nothing.
    fn journal_read(&self, transfer: &str) -> io::Result<Vec<u8>>;
    fn journal_append(&self, transfer: &str, bytes: &[u8]) -> io::Result<()>;
}

const HIDDEN: &str = ".boxcar";
const TRIES: u32 = 100_000;

/// Plain filesystem access. Received files go under `root`; half-received ones
/// and resume journals go under `root/.boxcar`.
#[derive(Debug, Clone)]
pub struct StdStore {
    root: PathBuf,
}

impl StdStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    fn hidden(&self) -> io::Result<PathBuf> {
        let dir = self.root.join(HIDDEN);
        fs::create_dir_all(&dir)?;
        Ok(dir)
    }

    fn part_path(&self, id: &PartId) -> PathBuf {
        self.root
            .join(HIDDEN)
            .join(format!("{}-{}.part", id.transfer, id.file))
    }

    /// Removes parts and journals untouched for `age`: transfers that were
    /// never resumed. Call it now and then, for instance at start-up.
    pub fn clean_older_than(&self, age: Duration) -> io::Result<()> {
        let entries = match fs::read_dir(self.root.join(HIDDEN)) {
            Ok(e) => e,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        for entry in entries {
            let entry = entry?;
            let modified = entry.metadata()?.modified()?;
            if SystemTime::now()
                .duration_since(modified)
                .is_ok_and(|a| a >= age)
            {
                fs::remove_file(entry.path())?;
            }
        }
        Ok(())
    }
}

impl Source for StdStore {
    fn open(&self, key: &Path) -> io::Result<Box<dyn SourceFile>> {
        Ok(Box::new(File::open(key)?))
    }
}

/// The name to use on this system for a name that passed `check_path`.
fn local_name(name: &str) -> String {
    if cfg!(any(windows, target_os = "android")) {
        crate::names::portable_name(name)
    } else {
        name.to_owned()
    }
}

/// The folder `name` inside `dir`, created if needed. A file or symlink in the
/// way is left alone and a numbered folder is used instead.
fn folder(dir: &Path, name: &str) -> io::Result<PathBuf> {
    for n in 0..TRIES {
        let path = dir.join(numbered(name, n, true));
        match fs::create_dir(&path) {
            Ok(()) => return Ok(path),
            Err(e) => match fs::symlink_metadata(&path) {
                Ok(m) if m.is_dir() => return Ok(path),
                Ok(_) => {}
                Err(_) => return Err(e),
            },
        }
    }
    Err(io::Error::other("too many folders with the same name"))
}

impl Sink for StdStore {
    fn free_space(&self) -> io::Result<Option<u64>> {
        fs::create_dir_all(&self.root)?;
        fs4::available_space(&self.root).map(Some)
    }

    fn part_len(&self, id: &PartId) -> io::Result<u64> {
        match fs::metadata(self.part_path(id)) {
            Ok(m) => Ok(m.len()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(0),
            Err(e) => Err(e),
        }
    }

    fn open_part(&self, id: &PartId) -> io::Result<Box<dyn PartFile>> {
        self.hidden()?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.part_path(id))?;
        Ok(Box::new(file))
    }

    fn commit(&self, id: &PartId, path: &[String], mtime: Option<u64>) -> io::Result<String> {
        check_path(path).map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
        let part = self.part_path(id);
        if let Some(time) = mtime.and_then(|s| UNIX_EPOCH.checked_add(Duration::from_secs(s))) {
            // Keeping the date is nice to have, not worth failing a file over.
            let _ = File::options()
                .write(true)
                .open(&part)
                .and_then(|f| f.set_modified(time));
        }
        let (name, folders) = path.split_last().expect("checked: not empty");
        let mut dir = self.root.clone();
        let mut used = Vec::new();
        for (level, f) in folders.iter().enumerate() {
            let mut f = local_name(f);
            if level == 0 && f.eq_ignore_ascii_case(HIDDEN) {
                f.insert(0, '_');
            }
            dir = folder(&dir, &f)?;
            used.push(
                dir.file_name()
                    .unwrap_or(OsStr::new(""))
                    .to_string_lossy()
                    .into_owned(),
            );
        }
        let mut name = local_name(name);
        if folders.is_empty() && name.eq_ignore_ascii_case(HIDDEN) {
            name.insert(0, '_');
        }
        for n in 0..TRIES {
            let candidate = numbered(&name, n, false);
            let dest = dir.join(&candidate);
            if fs::symlink_metadata(&dest).is_ok() {
                continue;
            }
            // Claim the name first: `create_new` fails if anything is there, and
            // the rename then replaces only our own empty placeholder.
            match OpenOptions::new().write(true).create_new(true).open(&dest) {
                Ok(placeholder) => drop(placeholder),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
            if let Err(e) = fs::rename(&part, &dest) {
                let _ = fs::remove_file(&dest);
                return Err(e);
            }
            used.push(candidate);
            return Ok(used.join("/"));
        }
        Err(io::Error::other("too many files with the same name"))
    }

    fn discard(&self, id: &PartId) -> io::Result<()> {
        match fs::remove_file(self.part_path(id)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }

    fn journal_read(&self, transfer: &str) -> io::Result<Vec<u8>> {
        match fs::read(self.root.join(HIDDEN).join(format!("{transfer}.journal"))) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
            other => other,
        }
    }

    fn journal_append(&self, transfer: &str, bytes: &[u8]) -> io::Result<()> {
        let path = self.hidden()?.join(format!("{transfer}.journal"));
        OpenOptions::new()
            .append(true)
            .create(true)
            .open(path)?
            .write_all(bytes)
    }
}
