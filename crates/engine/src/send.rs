//! The sending side of a transfer.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{self, Read, Seek, SeekFrom};

use tokio::sync::{watch, OwnedSemaphorePermit};
use tokio::time::Instant;

use crate::job::{FileInfo, FileStatus, Job};
use crate::progress::{Meter, Progress};
use crate::session::{blocking, Ctx, Direction, Event, Summary};
use crate::store::SourceFile;
use crate::wire::{Msg, CHUNK};

struct Current {
    id: u32,
    size: u64,
    at: u64,
    file: Box<dyn SourceFile>,
    hasher: blake3::Hasher,
}

pub(crate) struct Sending {
    pub job: Job,
    pub changes: watch::Receiver<u64>,
    accepted: bool,
    finishing: bool,
    queue: VecDeque<u32>,
    current: Option<Current>,
    /// Sent in full, not yet confirmed.
    awaiting: HashSet<u32>,
    retried: HashSet<u32>,
    /// How much of each file the receiver already has.
    have: HashMap<u32, u64>,
    /// Files the receiver says it has stored.
    reported: HashSet<u32>,
    told_removed: HashSet<u32>,
    told_paused: bool,
    meter: Meter,
}

/// Reads and hashes the first `len` bytes, leaving the file there.
pub(crate) fn hash_prefix<R: Read + Seek + ?Sized>(
    file: &mut R,
    hasher: &mut blake3::Hasher,
    len: u64,
) -> io::Result<()> {
    file.seek(SeekFrom::Start(0))?;
    let mut buf = vec![0; CHUNK];
    let mut left = len;
    while left > 0 {
        let n = (left.min(CHUNK as u64)) as usize;
        file.read_exact(&mut buf[..n])?;
        hasher.update(&buf[..n]);
        left -= n as u64;
    }
    Ok(())
}

impl Sending {
    pub fn offer(ctx: &Ctx, job: Job) -> Self {
        // Watch before the other side can see the offer, or a stop made while
        // the offer is going out would never be noticed.
        let changes = job.watch();
        let manifest = job.manifest();
        ctx.msg(Msg::Offer {
            transfer: job.id().to_owned(),
            lots: manifest.lots.clone(),
            files: manifest.files.len() as u32,
        });
        // Split the list so no frame gets large.
        let mut batch: Vec<FileInfo> = Vec::new();
        let mut bytes = 0;
        for f in &manifest.files {
            // A generous bound on the JSON size of one entry.
            bytes += 128 + f.path.iter().map(|p| p.len() * 2 + 4).sum::<usize>();
            batch.push(f.clone());
            if bytes >= 256 * 1024 {
                ctx.msg(Msg::Files(std::mem::take(&mut batch)));
                bytes = 0;
            }
        }
        if !batch.is_empty() {
            ctx.msg(Msg::Files(batch));
        }
        // Say what is already off, so it does not count against free space.
        let skipped: Vec<u32> = {
            let s = job.state();
            (0..s.status.len() as u32)
                .filter(|&i| match s.status[i as usize] {
                    FileStatus::Removed | FileStatus::Failed => true,
                    // Stopped: only the clean-up is left, so nothing needs room.
                    FileStatus::Pending => s.stopped,
                    FileStatus::Done => false,
                })
                .collect()
        };
        for chunk in skipped.chunks(4096) {
            ctx.msg(Msg::Skip(chunk.to_vec()));
        }
        ctx.msg(Msg::OfferEnd);
        Self {
            job,
            changes,
            accepted: false,
            finishing: false,
            queue: VecDeque::new(),
            current: None,
            awaiting: HashSet::new(),
            retried: HashSet::new(),
            have: HashMap::new(),
            reported: HashSet::new(),
            told_removed: skipped.into_iter().collect(),
            told_paused: false,
            meter: Meter::default(),
        }
    }

    pub fn accepted(&self) -> bool {
        self.accepted
    }

    pub fn can_send(&self) -> bool {
        if !self.accepted || self.finishing {
            return false;
        }
        if self.current.is_some() || !self.queue.is_empty() {
            !self.job.is_paused()
        } else {
            // Nothing left: finish once everything is confirmed.
            self.awaiting.is_empty()
        }
    }

    fn rebuild_queue(&mut self) {
        let current = self.current.as_ref().map(|c| c.id);
        let s = self.job.state();
        self.queue = s
            .order
            .iter()
            .copied()
            .filter(|&id| {
                s.status[id as usize] == FileStatus::Pending
                    && Some(id) != current
                    && !self.awaiting.contains(&id)
            })
            .collect();
    }

    /// Passes the user's changes on to the receiver.
    pub fn sync(&mut self, ctx: &Ctx) {
        if self.finishing {
            return;
        }
        if !self.accepted {
            // Stopping must work while the other side is still being asked.
            if self.job.state().stopped {
                self.finish(ctx, true);
            }
            return;
        }
        let (stopped, paused, removed) = {
            let s = self.job.state();
            let removed: Vec<u32> = (0..s.status.len() as u32)
                .filter(|&i| {
                    s.status[i as usize] == FileStatus::Removed && !self.told_removed.contains(&i)
                })
                .collect();
            (s.stopped, s.paused, removed)
        };
        if !removed.is_empty() {
            for id in &removed {
                self.told_removed.insert(*id);
                self.awaiting.remove(id);
            }
            if self
                .current
                .as_ref()
                .is_some_and(|c| removed.contains(&c.id))
            {
                self.current = None;
            }
            ctx.msg(Msg::Remove(removed.clone()));
            ctx.event(Event::Removed { ids: removed });
        }
        if paused != self.told_paused {
            self.told_paused = paused;
            self.meter.reset();
            ctx.msg(Msg::Paused(paused));
            ctx.event(Event::Paused(paused));
        }
        if stopped {
            self.finish(ctx, true);
        } else {
            self.rebuild_queue();
        }
    }

    fn finish(&mut self, ctx: &Ctx, stopped: bool) {
        self.finishing = true;
        self.current = None;
        ctx.msg(Msg::Finish { stopped });
    }

    fn fail(&mut self, ctx: &Ctx, id: u32, reason: String) {
        let mut s = self.job.state();
        s.status[id as usize] = FileStatus::Failed;
        drop(s);
        self.current = None;
        ctx.event(Event::FileFailed { id, reason });
    }

    /// Does one piece of work: opens the next file, or sends its next chunk.
    pub async fn step(&mut self, ctx: &Ctx, permit: OwnedSemaphorePermit) {
        if self.current.is_none() {
            match self.queue.pop_front() {
                Some(id) => self.open(ctx, id).await,
                None => self.finish(ctx, false),
            }
            return;
        }
        let Some(mut cur) = self.current.take() else {
            return;
        };
        let id = cur.id;
        let want = (cur.size - cur.at).min(CHUNK as u64) as usize;
        let read = blocking(move || {
            let mut chunk = vec![0; want];
            cur.file.read_exact(&mut chunk)?;
            cur.hasher.update(&chunk);
            Ok((cur, chunk))
        })
        .await;
        match read {
            Ok((mut cur, chunk)) => {
                cur.at += chunk.len() as u64;
                self.meter.add(chunk.len() as u64);
                if !chunk.is_empty() {
                    ctx.data(chunk, permit);
                }
                if cur.at == cur.size {
                    ctx.msg(Msg::End {
                        id,
                        hash: *cur.hasher.finalize().as_bytes(),
                    });
                    self.awaiting.insert(id);
                } else {
                    self.current = Some(cur);
                }
            }
            Err(e) => {
                let reason = format!("could not read the file: {e}");
                ctx.msg(Msg::Abort {
                    id,
                    reason: reason.clone(),
                });
                self.fail(ctx, id, reason);
            }
        }
    }

    async fn open(&mut self, ctx: &Ctx, id: u32) {
        let size = self.job.manifest().files[id as usize].size;
        let offset = self.have.remove(&id).filter(|&o| o <= size).unwrap_or(0);
        let source = ctx.source.clone();
        let key = self.job.key(id).to_owned();
        let opened = blocking(move || {
            let mut file = source.open(&key)?;
            if file.seek(SeekFrom::End(0))? != size {
                return Err(io::Error::other("the file changed after it was added"));
            }
            let mut hasher = blake3::Hasher::new();
            hash_prefix(&mut *file, &mut hasher, offset)?;
            Ok((file, hasher))
        })
        .await;
        match opened {
            Ok((file, hasher)) => {
                ctx.msg(Msg::Begin { id, offset });
                ctx.event(Event::FileStarted { id, offset });
                self.current = Some(Current {
                    id,
                    size,
                    at: offset,
                    file,
                    hasher,
                });
            }
            Err(e) => {
                let reason = format!("could not open the file: {e}");
                ctx.msg(Msg::Abort {
                    id,
                    reason: reason.clone(),
                });
                self.fail(ctx, id, reason);
            }
        }
    }

    /// Handles a message from the receiver. `false` ends the transfer.
    pub fn message(&mut self, ctx: &Ctx, msg: Msg) -> bool {
        let mine = |t: &str| t == self.job.id();
        match msg {
            Msg::Have {
                transfer,
                done,
                partial,
            } if mine(&transfer) && !self.accepted => {
                let manifest = self.job.manifest();
                let mut s = self.job.state();
                for id in done {
                    if let Some(st) = s.status.get_mut(id as usize) {
                        *st = FileStatus::Done;
                        self.reported.insert(id);
                    }
                }
                self.have.extend(
                    partial
                        .into_iter()
                        .filter(|&(id, _)| (id as usize) < manifest.files.len()),
                );
            }
            Msg::Accept { transfer } if mine(&transfer) && !self.accepted && !self.finishing => {
                self.accepted = true;
                // The receiver's record wins: send again anything it does not have.
                for (i, st) in self.job.state().status.iter_mut().enumerate() {
                    if *st == FileStatus::Done && !self.reported.contains(&(i as u32)) {
                        *st = FileStatus::Pending;
                    }
                }
                let done = self.reported.iter().copied().collect();
                ctx.event(Event::Started {
                    transfer,
                    direction: Direction::Sending,
                    manifest: self.job.manifest(),
                    already_done: done,
                });
                self.sync(ctx);
            }
            Msg::Refuse { transfer, why } if mine(&transfer) => {
                ctx.event(Event::Refused { transfer, why });
                return false;
            }
            Msg::Stored { transfer, id } if mine(&transfer) => {
                // Counts even if it was removed while the answer was on its way.
                self.awaiting.remove(&id);
                let newly = self
                    .job
                    .state()
                    .status
                    .get_mut(id as usize)
                    .is_some_and(|st| std::mem::replace(st, FileStatus::Done) != FileStatus::Done);
                if newly {
                    ctx.event(Event::FileDone { id, saved_as: None });
                }
            }
            Msg::Bad {
                transfer,
                id,
                retry,
                reason,
            } if mine(&transfer) => {
                let active =
                    self.awaiting.remove(&id) || self.current.as_ref().is_some_and(|c| c.id == id);
                if active {
                    if self.current.as_ref().is_some_and(|c| c.id == id) {
                        self.current = None;
                    }
                    // Once more from the start, then give up on this file.
                    if retry && self.retried.insert(id) {
                        self.queue.push_front(id);
                    } else {
                        self.fail_kept_current(ctx, id, reason);
                    }
                }
            }
            Msg::AskPause { transfer, paused } if mine(&transfer) => self.job.set_paused(paused),
            Msg::AskStop { transfer } if mine(&transfer) => self.job.stop(),
            Msg::Finished { transfer } if mine(&transfer) && self.finishing => {
                let manifest = self.job.manifest();
                let mut summary = Summary::default();
                {
                    let mut s = self.job.state();
                    s.finished = true;
                    summary.stopped = s.stopped;
                    for (i, st) in s.status.iter().enumerate() {
                        match st {
                            FileStatus::Done => {
                                summary.files_done += 1;
                                summary.bytes_done += manifest.files[i].size;
                            }
                            FileStatus::Failed => summary.files_failed += 1,
                            FileStatus::Removed => summary.files_removed += 1,
                            FileStatus::Pending => {}
                        }
                    }
                }
                ctx.event(Event::Finished { transfer, summary });
                return false;
            }
            _ => {}
        }
        true
    }

    /// Marks a file failed without disturbing another one in flight.
    fn fail_kept_current(&mut self, ctx: &Ctx, id: u32, reason: String) {
        let current = self.current.take();
        self.fail(ctx, id, reason);
        self.current = current;
    }

    pub fn report(&mut self, ctx: &Ctx, now: Instant) {
        if !self.accepted || self.finishing {
            return;
        }
        let manifest = self.job.manifest();
        let s = self.job.state();
        let mut p = Progress {
            current: self.current.as_ref().map(|c| (c.id, c.at)),
            ..Progress::default()
        };
        for (i, st) in s.status.iter().enumerate() {
            if matches!(st, FileStatus::Failed | FileStatus::Removed) {
                continue;
            }
            let size = manifest.files[i].size;
            p.files_total += 1;
            p.bytes_total += size;
            if *st == FileStatus::Done {
                p.files_done += 1;
                p.bytes_done += size;
            } else if self.awaiting.contains(&(i as u32)) {
                p.bytes_done += size;
            }
        }
        p.bytes_done += p.current.map_or(0, |c| c.1);
        let paused = s.paused;
        drop(s);
        p.bytes_per_sec = if paused { 0 } else { self.meter.sample(now) };
        ctx.event(Event::Progress(p));
    }
}
