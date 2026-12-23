//! What the sender wants to send, and the controls over it. A [`Job`] outlives
//! connections: give the same one to a new session to carry on.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use crate::names::{check_path, clip, NameError, MAX_DEPTH};
use crate::{MAX_FILES, MAX_FILE_BYTES, MAX_NAMES_BYTES};

/// One file as both devices see it. Its id is its position in the manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileInfo {
    /// Index into [`Manifest::lots`].
    pub lot: u32,
    /// Relative path, one element per level.
    pub path: Vec<String>,
    pub size: u64,
    /// Seconds since 1970.
    pub mtime: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    /// One per folder (or group of loose files) somebody added.
    pub lots: Vec<String>,
    pub files: Vec<FileInfo>,
}

/// A file to send, with what the [`Source`](crate::Source) needs to open it.
#[derive(Debug, Clone)]
pub struct NewFile {
    pub lot: u32,
    pub path: Vec<String>,
    pub size: u64,
    pub mtime: Option<u64>,
    pub key: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FileStatus {
    Pending,
    Done,
    Failed,
    Removed,
}

#[derive(Debug, thiserror::Error)]
pub enum JobError {
    #[error("nothing to send")]
    Empty,
    #[error("too many files")]
    TooMany,
    #[error("a file is too large")]
    TooLarge,
    #[error("bad name: {0}")]
    Name(#[from] NameError),
    #[error("a file names a folder that does not exist")]
    Lot,
}

/// Checks a manifest, ours or the other device's.
pub(crate) fn check_manifest(m: &Manifest) -> Result<(), JobError> {
    if m.files.is_empty() {
        return Err(JobError::Empty);
    }
    if m.files.len() > MAX_FILES || m.lots.len() > MAX_FILES {
        return Err(JobError::TooMany);
    }
    let mut names = 0usize;
    for lot in &m.lots {
        names = names.saturating_add(lot.len());
    }
    for f in &m.files {
        check_path(&f.path)?;
        names = names.saturating_add(f.path.iter().map(String::len).sum());
        // MAX_FILES * MAX_FILE_BYTES fits in a u64, so totals cannot overflow.
        if f.size > MAX_FILE_BYTES {
            return Err(JobError::TooLarge);
        }
        if f.lot as usize >= m.lots.len() {
            return Err(JobError::Lot);
        }
    }
    if names > MAX_NAMES_BYTES {
        return Err(JobError::TooMany);
    }
    Ok(())
}

/// Everything about a job, for saving it across app restarts.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobSnapshot {
    id: String,
    manifest: Manifest,
    keys: Vec<PathBuf>,
    status: Vec<FileStatus>,
    order: Vec<u32>,
    paused: bool,
    stopped: bool,
    finished: bool,
}

#[derive(Debug)]
struct Inner {
    id: String,
    manifest: Arc<Manifest>,
    keys: Vec<PathBuf>,
    state: Mutex<State>,
    /// Bumped when the user changes something.
    changed: watch::Sender<u64>,
}

#[derive(Debug)]
pub(crate) struct State {
    pub status: Vec<FileStatus>,
    pub order: Vec<u32>,
    pub paused: bool,
    pub stopped: bool,
    pub finished: bool,
}

/// A transfer to send. Clones share the same state.
#[derive(Debug, Clone)]
pub struct Job(Arc<Inner>);

impl Job {
    pub fn new(lots: Vec<String>, files: Vec<NewFile>) -> Result<Self, JobError> {
        let mut keys = Vec::with_capacity(files.len());
        let files = files
            .into_iter()
            .map(|f| {
                keys.push(f.key);
                FileInfo {
                    lot: f.lot,
                    path: f.path,
                    size: f.size,
                    mtime: f.mtime,
                }
            })
            .collect();
        let manifest = Manifest { lots, files };
        check_manifest(&manifest)?;
        let mut id = [0u8; 16];
        getrandom::fill(&mut id).expect("the system has no random numbers");
        let n = manifest.files.len();
        Ok(Self::build(JobSnapshot {
            id: id.iter().map(|b| format!("{b:02x}")).collect(),
            manifest,
            keys,
            status: vec![FileStatus::Pending; n],
            order: (0..n as u32).collect(),
            paused: false,
            stopped: false,
            finished: false,
        }))
    }

    /// Builds a job from files and folders on disk. Each folder is a lot; loose
    /// files share one. Symlinks and empty folders are left out. Names the
    /// other side would refuse are cleaned up.
    pub fn from_paths(paths: &[PathBuf]) -> io::Result<Self> {
        let mut lots = Vec::new();
        let mut files = Vec::new();
        let mut loose = None;
        for path in paths {
            let meta = fs::metadata(path)?;
            let name = path
                .canonicalize()?
                .file_name()
                .map(|n| clean(&n.to_string_lossy()))
                .unwrap_or_else(|| "Folder".into());
            if meta.is_dir() {
                let lot = lots.len() as u32;
                lots.push(name.clone());
                walk(path, &mut vec![name], lot, &mut files)?;
            } else {
                let lot = *loose.get_or_insert_with(|| {
                    lots.push("Files".into());
                    lots.len() as u32 - 1
                });
                files.push(entry(path, vec![name], lot, &meta));
            }
        }
        Self::new(lots, files).map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))
    }

    pub fn restore(s: JobSnapshot) -> Result<Self, JobError> {
        check_manifest(&s.manifest)?;
        let n = s.manifest.files.len();
        let id_ok = s.id.len() == 32 && s.id.bytes().all(|b| b.is_ascii_hexdigit());
        if !id_ok || s.keys.len() != n || s.status.len() != n || s.order.len() != n {
            return Err(JobError::Empty);
        }
        if s.order.iter().any(|&i| i as usize >= n) {
            return Err(JobError::Empty);
        }
        Ok(Self::build(s))
    }

    fn build(s: JobSnapshot) -> Self {
        Self(Arc::new(Inner {
            id: s.id,
            manifest: Arc::new(s.manifest),
            keys: s.keys,
            state: Mutex::new(State {
                status: s.status,
                order: s.order,
                paused: s.paused,
                stopped: s.stopped,
                finished: s.finished,
            }),
            changed: watch::Sender::new(0),
        }))
    }

    pub fn snapshot(&self) -> JobSnapshot {
        let s = self.state();
        JobSnapshot {
            id: self.0.id.clone(),
            manifest: (*self.0.manifest).clone(),
            keys: self.0.keys.clone(),
            status: s.status.clone(),
            order: s.order.clone(),
            paused: s.paused,
            stopped: s.stopped,
            finished: s.finished,
        }
    }

    pub fn id(&self) -> &str {
        &self.0.id
    }

    pub fn manifest(&self) -> Arc<Manifest> {
        self.0.manifest.clone()
    }

    pub fn status(&self, file: u32) -> Option<FileStatus> {
        self.state().status.get(file as usize).copied()
    }

    /// File ids in the order they will be sent.
    pub fn order(&self) -> Vec<u32> {
        self.state().order.clone()
    }

    pub fn is_paused(&self) -> bool {
        self.state().paused
    }

    /// True once the other device has confirmed the end of the transfer.
    pub fn is_finished(&self) -> bool {
        self.state().finished
    }

    pub fn pause(&self) {
        self.set_paused(true);
    }

    pub fn resume(&self) {
        self.set_paused(false);
    }

    pub(crate) fn set_paused(&self, paused: bool) {
        self.change(|s| std::mem::replace(&mut s.paused, paused) != paused);
    }

    /// Ends the transfer. Files that arrived stay; half-received ones are deleted.
    pub fn stop(&self) {
        self.change(|s| !std::mem::replace(&mut s.stopped, true));
    }

    /// Takes files off. Those already delivered stay delivered.
    pub fn remove(&self, files: &[u32]) {
        self.change(|s| {
            let mut any = false;
            for &id in files {
                if let Some(st @ FileStatus::Pending) = s.status.get_mut(id as usize) {
                    *st = FileStatus::Removed;
                    any = true;
                }
            }
            any
        });
    }

    pub fn remove_lot(&self, lot: u32) {
        self.remove(&self.lot_files(lot));
    }

    /// Sends this lot next, after the file now moving.
    pub fn send_first(&self, lot: u32) {
        self.change(|s| {
            let files = &self.0.manifest.files;
            // A stable sort keeps the order inside each group.
            s.order.sort_by_key(|&i| files[i as usize].lot != lot);
            true
        });
    }

    fn lot_files(&self, lot: u32) -> Vec<u32> {
        let files = &self.0.manifest.files;
        (0..files.len() as u32)
            .filter(|&i| files[i as usize].lot == lot)
            .collect()
    }

    fn change(&self, f: impl FnOnce(&mut State) -> bool) {
        let changed = f(&mut self.state());
        if changed {
            self.0.changed.send_modify(|v| *v += 1);
        }
    }

    pub(crate) fn state(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn key(&self, file: u32) -> &Path {
        &self.0.keys[file as usize]
    }

    pub(crate) fn watch(&self) -> watch::Receiver<u64> {
        self.0.changed.subscribe()
    }
}

/// A name the receiving side will accept.
fn clean(name: &str) -> String {
    let n: String = name
        .chars()
        .map(|c| {
            if c == '\\' || c == '/' || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    // Lossy decoding can make a name longer than it was on disk.
    clip(&n, "")
}

fn entry(path: &Path, rel: Vec<String>, lot: u32, meta: &fs::Metadata) -> NewFile {
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok());
    NewFile {
        lot,
        path: rel,
        size: meta.len(),
        mtime: mtime.map(|d| d.as_secs()),
        key: path.into(),
    }
}

fn walk(dir: &Path, rel: &mut Vec<String>, lot: u32, out: &mut Vec<NewFile>) -> io::Result<()> {
    let mut entries = fs::read_dir(dir)?.collect::<io::Result<Vec<_>>>()?;
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let kind = e.file_type()?;
        rel.push(clean(&e.file_name().to_string_lossy()));
        if rel.len() > MAX_DEPTH {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                NameError::TooDeep,
            ));
        }
        if kind.is_dir() {
            walk(&e.path(), rel, lot, out)?;
        } else if kind.is_file() {
            out.push(entry(&e.path(), rel.clone(), lot, &e.metadata()?));
        }
        rel.pop();
        if out.len() > MAX_FILES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                JobError::TooMany,
            ));
        }
    }
    Ok(())
}
