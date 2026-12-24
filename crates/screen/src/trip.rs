//! What is on the train: folders (lots), the things on their wagons (pieces)
//! and the files behind them. No networking here.

use std::path::PathBuf;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use boxcar_engine::{Job, NewFile};
use serde::Serialize;

use crate::{DeviceKind, Entry};

/// Folders over this many files are bundled, several files to a piece.
const MAX_PIECES: usize = 90;

/// A file picked to be sent.
#[derive(Clone, Debug)]
pub struct Chosen {
    /// A path, or a `content://` address on Android.
    pub key: PathBuf,
    pub name: String,
    /// Folders from the picked folder (included) down to the file. Empty for a
    /// loose file.
    pub dirs: Vec<String>,
    pub size: Option<u64>,
    pub mtime: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Pc,
    Phone,
}

impl Side {
    pub fn other(self) -> Self {
        match self {
            Side::Pc => Side::Phone,
            Side::Phone => Side::Pc,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Photo,
    Video,
    Song,
    Doc,
    Zip,
}

impl Kind {
    pub(crate) fn of(name: &str) -> Kind {
        let ext = name.rsplit_once('.').map_or("", |(_, e)| e);
        match ext.to_ascii_lowercase().as_str() {
            "jpg" | "jpeg" | "png" | "gif" | "webp" | "heic" | "heif" | "bmp" | "tif" | "tiff"
            | "dng" | "raw" | "svg" => Kind::Photo,
            "mp4" | "mkv" | "mov" | "avi" | "webm" | "m4v" | "3gp" => Kind::Video,
            "mp3" | "m4a" | "flac" | "wav" | "ogg" | "opus" | "aac" => Kind::Song,
            "pdf" | "txt" | "md" | "doc" | "docx" | "odt" | "rtf" | "xls" | "xlsx" | "ods"
            | "csv" | "ppt" | "pptx" | "odp" | "epub" => Kind::Doc,
            _ => Kind::Zip,
        }
    }

    fn most(names: impl Iterator<Item = Kind>) -> Kind {
        let all = [Kind::Photo, Kind::Video, Kind::Song, Kind::Doc, Kind::Zip];
        let mut count = [0usize; 5];
        for k in names {
            count[all.iter().position(|a| *a == k).unwrap_or(4)] += 1;
        }
        let best = (0..5).rev().max_by_key(|&i| count[i]).unwrap_or(4);
        all[best]
    }
}

#[derive(Clone, Debug)]
pub(crate) struct File {
    pub pick: Chosen,
    pub size: u64,
    pub sent: u64,
    pub done: bool,
    /// Taken off, or did not arrive.
    pub gone: bool,
    pub failed: bool,
    /// Received: the name it was saved under, below the received folder.
    pub saved: Option<String>,
}

#[derive(Clone, Debug)]
pub(crate) struct Piece {
    pub id: String,
    pub name: String,
    pub kind: Kind,
    /// Indexes into [`Cargo::files`].
    pub files: Vec<usize>,
}

#[derive(Clone, Debug)]
pub(crate) struct Lot {
    pub id: String,
    pub name: String,
    pub kind: Kind,
    /// Its place in the job's list of folders.
    pub index: u32,
    pub pieces: Vec<Piece>,
}

/// Lots and their files. Once a job is made from it, a file's place in
/// `files` is its id in the job.
#[derive(Clone, Debug, Default)]
pub(crate) struct Cargo {
    pub lots: Vec<Lot>,
    pub files: Vec<File>,
}

/// A name the receiving side will accept.
fn clean(name: &str) -> String {
    let mut name: String = name
        .chars()
        .map(|c| match c {
            '/' | '\\' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    while name.len() > boxcar_engine::MAX_NAME_BYTES {
        name.pop();
    }
    match name.as_str() {
        "" | "." | ".." => "_".into(),
        _ => name,
    }
}

impl Cargo {
    /// Adds picked files: one lot per picked folder, and one for the loose
    /// files. `next` numbers the lots.
    pub fn add(&mut self, picks: Vec<Chosen>, next: &mut u64) -> Result<(), String> {
        let mut groups: Vec<(Option<String>, Vec<Chosen>)> = Vec::new();
        for mut pick in picks {
            if pick.size.is_none() {
                return Err(format!("The size of \"{}\" is not known, so it cannot be sent. Pick a file stored on this device.", pick.name));
            }
            pick.name = clean(&pick.name);
            pick.dirs = pick.dirs.iter().map(|d| clean(d)).collect();
            let folder = pick.dirs.first().cloned();
            match groups.iter_mut().find(|g| g.0 == folder) {
                Some(g) => g.1.push(pick),
                None => groups.push((folder, vec![pick])),
            }
        }
        for (folder, mut picks) in groups {
            picks.sort_by(|a, b| (&a.dirs, &a.name).cmp(&(&b.dirs, &b.name)));
            *next += 1;
            let id = next.to_string();
            let kind = Kind::most(picks.iter().map(|p| Kind::of(&p.name)));
            let name = folder.unwrap_or_else(|| match picks.as_slice() {
                [one] => one.name.clone(),
                _ => "Files".into(),
            });
            let per = picks.len().div_ceil(MAX_PIECES);
            let start = self.files.len();
            self.files.extend(picks.into_iter().map(|pick| File {
                size: pick.size.unwrap_or(0),
                pick,
                sent: 0,
                done: false,
                gone: false,
                failed: false,
                saved: None,
            }));
            let all: Vec<usize> = (start..self.files.len()).collect();
            let pieces = all
                .chunks(per.max(1))
                .enumerate()
                .map(|(n, chunk)| {
                    let first = &self.files[chunk[0]].pick.name;
                    Piece {
                        id: format!("{id}.{n}"),
                        kind: if chunk.len() == 1 {
                            Kind::of(first)
                        } else {
                            kind
                        },
                        name: match chunk.len() {
                            1 => first.clone(),
                            more => format!("{first} and {} more", more - 1),
                        },
                        files: chunk.to_vec(),
                    }
                })
                .collect();
            self.lots.push(Lot {
                id,
                name,
                kind,
                index: 0,
                pieces,
            });
        }
        Ok(())
    }

    pub fn is_empty(&self) -> bool {
        self.lots.is_empty()
    }

    /// Makes the job, and puts `files` in the job's order.
    pub fn job(&mut self) -> Result<Job, String> {
        let mut files = Vec::new();
        let mut new = Vec::new();
        for (index, lot) in self.lots.iter_mut().enumerate() {
            lot.index = index as u32;
            for piece in &mut lot.pieces {
                for at in &mut piece.files {
                    let file = self.files[*at].clone();
                    let mut path = file.pick.dirs.clone();
                    path.push(file.pick.name.clone());
                    new.push(NewFile {
                        lot: index as u32,
                        path,
                        size: file.size,
                        mtime: file.pick.mtime,
                        key: file.pick.key.clone(),
                    });
                    *at = files.len();
                    files.push(file);
                }
            }
        }
        self.files = files;
        let names = self.lots.iter().map(|l| l.name.clone()).collect();
        Job::new(names, new).map_err(|e| format!("These files cannot be sent: {e}."))
    }

    /// What the other device offered, as a train.
    pub fn received(manifest: &boxcar_engine::Manifest, next: &mut u64) -> Cargo {
        let mut picks: Vec<Vec<usize>> = vec![Vec::new(); manifest.lots.len()];
        let files: Vec<File> = manifest
            .files
            .iter()
            .enumerate()
            .map(|(at, f)| {
                if let Some(lot) = picks.get_mut(f.lot as usize) {
                    lot.push(at);
                }
                let mut dirs = f.path.clone();
                let name = dirs.pop().unwrap_or_default();
                File {
                    pick: Chosen {
                        key: PathBuf::new(),
                        name,
                        dirs,
                        size: Some(f.size),
                        mtime: f.mtime,
                    },
                    size: f.size,
                    sent: 0,
                    done: false,
                    gone: false,
                    failed: false,
                    saved: None,
                }
            })
            .collect();
        let mut lots = Vec::new();
        for (index, (name, all)) in manifest.lots.iter().zip(picks).enumerate() {
            if all.is_empty() {
                continue;
            }
            *next += 1;
            let id = next.to_string();
            let kind = Kind::most(all.iter().map(|&i| Kind::of(&files[i].pick.name)));
            let pieces = all
                .chunks(all.len().div_ceil(MAX_PIECES))
                .enumerate()
                .map(|(n, chunk)| {
                    let first = &files[chunk[0]].pick.name;
                    Piece {
                        id: format!("{id}.{n}"),
                        kind: if chunk.len() == 1 {
                            Kind::of(first)
                        } else {
                            kind
                        },
                        name: match chunk.len() {
                            1 => first.clone(),
                            more => format!("{first} and {} more", more - 1),
                        },
                        files: chunk.to_vec(),
                    }
                })
                .collect();
            lots.push(Lot {
                id,
                name: name.clone(),
                kind,
                index: index as u32,
                pieces,
            });
        }
        Cargo { lots, files }
    }

    /// Pieces that nothing has moved of yet.
    fn waiting(&self, piece: &Piece) -> bool {
        piece.files.iter().all(|&i| {
            let f = &self.files[i];
            !f.done && f.sent == 0
        })
    }

    /// Takes waiting pieces off. Returns the files that were on them.
    pub fn remove(&mut self, ids: &[String]) -> Vec<u32> {
        let off: Vec<String> = self
            .lots
            .iter()
            .flat_map(|l| &l.pieces)
            .filter(|p| ids.contains(&p.id) && self.waiting(p))
            .map(|p| p.id.clone())
            .collect();
        let mut files = Vec::new();
        for lot in &mut self.lots {
            lot.pieces.retain(|p| {
                let gone = off.contains(&p.id);
                if gone {
                    files.extend(p.files.iter().map(|&i| i as u32));
                }
                !gone
            });
        }
        self.lots.retain(|l| !l.pieces.is_empty());
        for &i in &files {
            self.files[i as usize].gone = true;
        }
        files
    }

    /// Moves a lot to go next, behind those already across.
    pub fn first(&mut self, id: &str) -> Option<u32> {
        let at = self.lots.iter().position(|l| l.id == id)?;
        let lot = self.lots.remove(at);
        let index = lot.index;
        let arrived = self
            .lots
            .iter()
            .take_while(|l| {
                l.pieces
                    .iter()
                    .flat_map(|p| &p.files)
                    .all(|&i| self.files[i].done)
            })
            .count();
        self.lots.insert(arrived, lot);
        Some(index)
    }

    /// Lets go of everything that did not arrive.
    pub fn keep_arrived(&mut self) {
        let files = &mut self.files;
        for lot in &mut self.lots {
            for piece in &mut lot.pieces {
                piece.files.retain(|&i| {
                    files[i].gone |= !files[i].done;
                    files[i].done
                });
            }
            lot.pieces.retain(|p| !p.files.is_empty());
        }
        self.lots.retain(|l| !l.pieces.is_empty());
    }

    pub fn view(&self) -> Vec<LotView> {
        self.lots
            .iter()
            .filter_map(|lot| {
                let pieces: Vec<PieceView> = lot
                    .pieces
                    .iter()
                    .filter_map(|p| {
                        let live = || p.files.iter().map(|&i| &self.files[i]).filter(|f| !f.gone);
                        let files = live().count();
                        let bytes: u64 = live().map(|f| f.size).sum();
                        let sent: u64 = live()
                            .map(|f| if f.done { f.size } else { f.sent.min(f.size) })
                            .sum();
                        let here = live().all(|f| f.done);
                        (files > 0).then(|| PieceView {
                            id: p.id.clone(),
                            kind: p.kind,
                            name: p.name.clone(),
                            files,
                            bytes,
                            sent,
                            state: if here {
                                "here"
                            } else if sent > 0 {
                                "move"
                            } else {
                                "wait"
                            },
                        })
                    })
                    .collect();
                (!pieces.is_empty()).then(|| LotView {
                    id: lot.id.clone(),
                    name: lot.name.clone(),
                    kind: lot.kind,
                    pieces,
                })
            })
            .collect()
    }

    /// The finished trip, for the list of arrivals.
    pub fn arrival(&self, from: Side) -> Option<Arrival> {
        let lots: Vec<ArrivedLot> = self
            .view()
            .into_iter()
            .filter_map(|l| {
                let here = || l.pieces.iter().filter(|p| p.state == "here");
                let files: usize = here().map(|p| p.files).sum();
                let bytes = here().map(|p| p.bytes).sum();
                (files > 0).then_some(ArrivedLot {
                    id: l.id.clone(),
                    name: l.name.clone(),
                    kind: l.kind,
                    files,
                    bytes,
                })
            })
            .collect();
        (!lots.is_empty()).then_some(Arrival { from, lots })
    }
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Run {
    #[default]
    Idle,
    Go,
    Pause,
    Done,
}

/// A transfer that is under way or has just ended.
pub(crate) struct Trip {
    pub sending: bool,
    pub cargo: Cargo,
    /// The engine's name for the transfer.
    pub transfer: String,
    pub job: Option<Job>,
    pub run: Run,
    /// The other device would not go on (no room, busy): start() tries again.
    pub stalled: bool,
    /// The connection there is now has taken the transfer up.
    pub live: bool,
    pub current: Option<u32>,
    pub speed: u64,
    pub began: Option<Instant>,
    /// Bytes already across before this connection moved anything.
    pub before: u64,
    /// The last reason a file did not arrive.
    pub trouble: Option<String>,
    pub saved: Option<String>,
}

impl Trip {
    pub fn new(sending: bool, cargo: Cargo, transfer: String) -> Self {
        Self {
            sending,
            cargo,
            transfer,
            job: None,
            run: Run::Go,
            stalled: false,
            live: false,
            current: None,
            speed: 0,
            began: None,
            before: 0,
            trouble: None,
            saved: None,
        }
    }

    pub fn running(&self) -> bool {
        matches!(self.run, Run::Go | Run::Pause)
    }
}

/// The shelf entries for what of a trip has arrived: each loose file, and each
/// folder as one. With each, the picked file it stands for and how many folders
/// above that file it is.
pub(crate) fn shelved(trip: &Trip, with: DeviceKind) -> (Vec<Entry>, Vec<(PathBuf, usize)>) {
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let entry = |key: String, name: String, kind, at: Option<String>| Entry {
        id: 0,
        key: format!("{}/{key}", trip.transfer),
        name,
        kind,
        folder: false,
        files: 1,
        bytes: 0,
        time,
        sent: trip.sending,
        with,
        at,
    };
    let (mut entries, mut keys) = (Vec::new(), Vec::new());
    for lot in &trip.cargo.lots {
        let done: Vec<usize> = lot
            .pieces
            .iter()
            .flat_map(|p| &p.files)
            .copied()
            .filter(|&i| trip.cargo.files[i].done)
            .collect();
        let Some(&first) = done.first() else {
            continue;
        };
        if let Some(top) = trip.cargo.files[first].pick.dirs.first() {
            // The folder may have been saved under another name.
            let used = done
                .iter()
                .find_map(|&i| trip.cargo.files[i].saved.as_deref())
                .and_then(|s| s.split_once('/'))
                .map(|(top, _)| top.to_owned());
            let name = used.clone().unwrap_or_else(|| top.clone());
            let mut folder = entry(format!("folder{}", lot.index), name, lot.kind, used);
            folder.folder = true;
            folder.files = done.len();
            folder.bytes = done.iter().map(|&i| trip.cargo.files[i].size).sum();
            entries.push(folder);
            let pick = &trip.cargo.files[first].pick;
            keys.push((pick.key.clone(), pick.dirs.len()));
        } else {
            for i in done {
                let file = &trip.cargo.files[i];
                let name = file.saved.clone().unwrap_or_else(|| file.pick.name.clone());
                let kind = Kind::of(&name);
                let mut one = entry(i.to_string(), name, kind, file.saved.clone());
                one.bytes = file.size;
                entries.push(one);
                keys.push((file.pick.key.clone(), 0));
            }
        }
    }
    (entries, keys)
}

#[derive(Clone, Debug, Serialize)]
pub struct PieceView {
    pub id: String,
    pub kind: Kind,
    pub name: String,
    pub files: usize,
    pub bytes: u64,
    pub sent: u64,
    /// "wait", "move" or "here".
    pub state: &'static str,
}

#[derive(Clone, Debug, Serialize)]
pub struct LotView {
    pub id: String,
    pub name: String,
    pub kind: Kind,
    pub pieces: Vec<PieceView>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ArrivedLot {
    pub id: String,
    pub name: String,
    pub kind: Kind,
    pub files: usize,
    pub bytes: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct Arrival {
    pub from: Side,
    pub lots: Vec<ArrivedLot>,
}
