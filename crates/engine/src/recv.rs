//! The receiving side of a transfer.

use std::collections::HashMap;
use std::io::{self, Seek, SeekFrom};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tokio::task::{JoinError, JoinHandle};
use tokio::time::Instant;

use crate::job::{check_manifest, FileInfo, FileStatus, Manifest};
use crate::progress::{Meter, Progress};
use crate::send::hash_prefix;
use crate::session::{blocking, Ctx, Direction, Event, Refusal, Summary};
use crate::store::{PartFile, PartId};
use crate::wire::Msg;
use crate::{MAX_FILES, MAX_NAMES_BYTES};

/// One stored file, remembered so a resumed transfer does not fetch it again.
#[derive(Serialize, Deserialize)]
struct Entry {
    id: u32,
    size: u64,
    mtime: Option<u64>,
    path: Vec<String>,
}

struct Current {
    id: u32,
    at: u64,
    part: Box<dyn PartFile>,
    hasher: blake3::Hasher,
}

/// How storing a file ended, with the name it was saved under.
pub(crate) type Stored = Result<io::Result<String>, JoinError>;

/// A checked file on its way to being stored, while the next one arrives.
pub(crate) struct Storing {
    id: u32,
    pub task: JoinHandle<io::Result<String>>,
}

pub(crate) struct Receiving {
    transfer: String,
    expected: usize,
    names_bytes: usize,
    collecting: Manifest,
    manifest: Arc<Manifest>,
    status: Vec<FileStatus>,
    skipped: Vec<u32>,
    listed: bool,
    started: bool,
    paused: bool,
    current: Option<Current>,
    /// At most one, so files are stored in the order they arrived.
    pub storing: Option<Storing>,
    meter: Meter,
}

fn out_of_space(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded
    )
}

impl Receiving {
    pub fn offered(transfer: String, lots: Vec<String>, files: u32) -> Result<Self, String> {
        // The id ends up in file names.
        if transfer.len() != 32 || !transfer.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("bad transfer id".into());
        }
        let expected = files as usize;
        if expected == 0 || expected > MAX_FILES || lots.len() > MAX_FILES {
            return Err("bad file count".into());
        }
        Ok(Self {
            transfer,
            expected,
            names_bytes: 0,
            collecting: Manifest {
                lots,
                files: Vec::new(),
            },
            manifest: Arc::default(),
            status: Vec::new(),
            skipped: Vec::new(),
            listed: false,
            started: false,
            paused: false,
            current: None,
            storing: None,
            meter: Meter::default(),
        })
    }

    fn part(&self, id: u32) -> PartId {
        PartId {
            transfer: self.transfer.clone(),
            file: id,
        }
    }

    fn info(&self, id: u32) -> Result<&FileInfo, String> {
        self.manifest
            .files
            .get(id as usize)
            .ok_or_else(|| "unknown file".into())
    }

    fn refuse(&self, ctx: &Ctx, why: Refusal) {
        ctx.msg(Msg::Refuse {
            transfer: self.transfer.clone(),
            why: why.clone(),
        });
        ctx.event(Event::Refused {
            transfer: self.transfer.clone(),
            why,
        });
    }

    pub fn ask_pause(&mut self, ctx: &Ctx, paused: bool) {
        ctx.msg(Msg::AskPause {
            transfer: self.transfer.clone(),
            paused,
        });
    }

    /// `false` ends the transfer.
    pub fn ask_stop(&mut self, ctx: &Ctx) -> bool {
        if self.started {
            ctx.msg(Msg::AskStop {
                transfer: self.transfer.clone(),
            });
        } else if self.listed {
            self.refuse(ctx, Refusal::Declined);
            return false;
        }
        true
    }

    /// The user's answer to an offer. `false` ends the transfer.
    pub async fn answer(&mut self, ctx: &Ctx, yes: bool) -> bool {
        if !self.listed || self.started {
            return true;
        }
        if !yes {
            self.refuse(ctx, Refusal::Declined);
            return false;
        }
        self.start(ctx).await
    }

    /// Handles a message from the sender. `Ok(false)` ends the transfer.
    pub async fn message(&mut self, ctx: &Ctx, msg: Msg) -> Result<bool, String> {
        if let (false, Msg::Finish { stopped }) = (self.started, &msg) {
            // Stopped before we said yes.
            self.finish(ctx, *stopped).await;
            return Ok(false);
        }
        if !self.listed {
            return match msg {
                Msg::Files(files) => {
                    if self.collecting.files.len() + files.len() > self.expected {
                        return Err("more files than offered".into());
                    }
                    for f in &files {
                        self.names_bytes += f.path.iter().map(String::len).sum::<usize>();
                    }
                    if self.names_bytes > MAX_NAMES_BYTES {
                        return Err("the file list is too large".into());
                    }
                    self.collecting.files.extend(files);
                    Ok(true)
                }
                Msg::Skip(ids) => {
                    if self.skipped.len() + ids.len() > self.expected {
                        return Err("too many files skipped".into());
                    }
                    self.skipped.extend(ids);
                    Ok(true)
                }
                Msg::OfferEnd => Ok(self.offer_complete(ctx).await),
                _ => Err("the offer was cut short".into()),
            };
        }
        if !self.started {
            // Nothing but the answer is expected before we accept.
            return Err("the sender did not wait".into());
        }
        match msg {
            Msg::Begin { id, offset } => return self.begin(ctx, id, offset).await,
            Msg::End { id, hash } => return Ok(self.end(ctx, id, hash).await),
            Msg::Abort { id, reason } => {
                self.info(id)?;
                if !self.settle_if(ctx, id).await {
                    return Ok(false);
                }
                self.drop_file(ctx, id).await;
                if self.status[id as usize] == FileStatus::Pending {
                    self.status[id as usize] = FileStatus::Failed;
                    ctx.event(Event::FileFailed { id, reason });
                }
            }
            Msg::Remove(ids) => {
                let mut removed = Vec::new();
                for id in ids {
                    self.info(id)?;
                    if !self.settle_if(ctx, id).await {
                        return Ok(false);
                    }
                    if self.status[id as usize] == FileStatus::Pending {
                        self.drop_file(ctx, id).await;
                        self.status[id as usize] = FileStatus::Removed;
                        removed.push(id);
                    }
                }
                ctx.event(Event::Removed { ids: removed });
            }
            Msg::Paused(paused) => {
                self.paused = paused;
                self.meter.reset();
                ctx.event(Event::Paused(paused));
            }
            Msg::Finish { stopped } => {
                if !self.settle(ctx).await {
                    return Ok(false);
                }
                self.finish(ctx, stopped).await;
                return Ok(false);
            }
            _ => return Err("unexpected message".into()),
        }
        Ok(true)
    }

    async fn offer_complete(&mut self, ctx: &Ctx) -> bool {
        let manifest = std::mem::take(&mut self.collecting);
        if manifest.files.len() != self.expected {
            self.refuse(ctx, Refusal::Invalid("fewer files than offered".into()));
            return false;
        }
        if let Err(e) = check_manifest(&manifest) {
            self.refuse(ctx, Refusal::Invalid(e.to_string()));
            return false;
        }
        self.status = vec![FileStatus::Pending; manifest.files.len()];
        for &id in &self.skipped {
            if let Some(st) = self.status.get_mut(id as usize) {
                *st = FileStatus::Removed;
            }
        }
        self.manifest = Arc::new(manifest);
        self.listed = true;
        if ctx.config.ask {
            ctx.event(Event::Offer {
                transfer: self.transfer.clone(),
                manifest: self.manifest.clone(),
                skipped: self.skipped.clone(),
            });
            true
        } else {
            self.start(ctx).await
        }
    }

    /// Finds what is already here, checks the space, and accepts.
    async fn start(&mut self, ctx: &Ctx) -> bool {
        let sink = ctx.sink.clone();
        let transfer = self.transfer.clone();
        let manifest = self.manifest.clone();
        let status = self.status.clone();
        let looked = blocking(move || {
            let journal = sink.journal_read(&transfer)?;
            // A torn last line, from a crash, is skipped.
            let stored: HashMap<u32, Entry> = journal
                .split(|&b| b == b'\n')
                .filter_map(|line| serde_json::from_slice::<Entry>(line).ok())
                .map(|e| (e.id, e))
                .collect();
            let (mut done, mut partial, mut needed) = (Vec::new(), Vec::new(), 0u64);
            for (i, f) in manifest.files.iter().enumerate() {
                let id = i as u32;
                if stored
                    .get(&id)
                    .is_some_and(|e| e.size == f.size && e.mtime == f.mtime && e.path == f.path)
                {
                    done.push(id);
                    continue;
                }
                if status[i] == FileStatus::Removed {
                    continue;
                }
                let part = PartId {
                    transfer: transfer.clone(),
                    file: id,
                };
                let mut have = sink.part_len(&part)?;
                if have > f.size {
                    sink.discard(&part)?;
                    have = 0;
                }
                if have > 0 {
                    partial.push((id, have));
                }
                needed += f.size - have;
            }
            Ok((done, partial, needed, sink.free_space()?))
        })
        .await;
        let (done, partial, needed, free) = match looked {
            Ok(found) => found,
            Err(e) => {
                self.refuse(ctx, Refusal::Storage(e.to_string()));
                return false;
            }
        };
        if let Some(free) = free {
            if needed > 0 && needed.saturating_add(ctx.config.spare_bytes) > free {
                self.refuse(ctx, Refusal::NoSpace { needed, free });
                return false;
            }
        }
        for &id in &done {
            self.status[id as usize] = FileStatus::Done;
        }
        let transfer = self.transfer.clone();
        for chunk in done.chunks(4096) {
            let done = chunk.to_vec();
            ctx.msg(Msg::Have {
                transfer: transfer.clone(),
                done,
                partial: Vec::new(),
            });
        }
        for chunk in partial.chunks(4096) {
            let partial = chunk.to_vec();
            ctx.msg(Msg::Have {
                transfer: transfer.clone(),
                done: Vec::new(),
                partial,
            });
        }
        ctx.msg(Msg::Accept {
            transfer: transfer.clone(),
        });
        self.started = true;
        ctx.event(Event::Started {
            transfer,
            direction: Direction::Receiving,
            manifest: self.manifest.clone(),
            already_done: done,
        });
        let ids: Vec<u32> = (0..self.status.len() as u32)
            .filter(|&i| self.status[i as usize] == FileStatus::Removed)
            .collect();
        if !ids.is_empty() {
            ctx.event(Event::Removed { ids });
        }
        true
    }

    /// Lets go of a file in flight and deletes what arrived of it.
    async fn drop_file(&mut self, ctx: &Ctx, id: u32) {
        if self.current.as_ref().is_some_and(|c| c.id == id) {
            self.current = None;
        }
        let sink = ctx.sink.clone();
        let part = self.part(id);
        // A part left behind is cleaned up later; it is never shown as a file.
        let _ = blocking(move || sink.discard(&part)).await;
    }

    /// Stops the transfer because storage is full. Parts stay for another try.
    fn halt(&mut self, ctx: &Ctx, e: &io::Error) {
        self.current = None;
        let left: u64 = self
            .manifest
            .files
            .iter()
            .zip(&self.status)
            .filter(|(_, s)| **s == FileStatus::Pending)
            .map(|(f, _)| f.size)
            .sum();
        let why = if out_of_space(e) {
            let free = ctx.sink.free_space().ok().flatten().unwrap_or(0);
            Refusal::NoSpace { needed: left, free }
        } else {
            Refusal::Storage(e.to_string())
        };
        self.refuse(ctx, why);
    }

    /// Reports one file as not stored.
    async fn bad(&mut self, ctx: &Ctx, id: u32, retry: bool, reason: String) {
        self.drop_file(ctx, id).await;
        let transfer = self.transfer.clone();
        ctx.msg(Msg::Bad {
            transfer,
            id,
            retry,
            reason: reason.clone(),
        });
        if !retry {
            self.status[id as usize] = FileStatus::Failed;
            ctx.event(Event::FileFailed { id, reason });
        }
    }

    async fn begin(&mut self, ctx: &Ctx, id: u32, offset: u64) -> Result<bool, String> {
        if !self.settle_if(ctx, id).await {
            return Ok(false);
        }
        if offset > self.info(id)?.size || self.status[id as usize] == FileStatus::Done {
            return Err("bad resume point".into());
        }
        // A retry after a failed check.
        self.status[id as usize] = FileStatus::Pending;
        self.current = None;
        let sink = ctx.sink.clone();
        let part = self.part(id);
        let opened = blocking(move || {
            let mut file = sink.open_part(&part)?;
            if file.seek(SeekFrom::End(0))? < offset {
                return Ok(None);
            }
            file.set_len(offset)?;
            let mut hasher = blake3::Hasher::new();
            hash_prefix(&mut *file, &mut hasher, offset)?;
            Ok(Some((file, hasher)))
        })
        .await;
        match opened {
            Ok(Some((part, hasher))) => {
                self.current = Some(Current {
                    id,
                    at: offset,
                    part,
                    hasher,
                });
                ctx.event(Event::FileStarted { id, offset });
            }
            Ok(None) => {
                self.bad(ctx, id, true, "the kept part is gone".into())
                    .await
            }
            Err(e) => self.bad(ctx, id, false, e.to_string()).await,
        }
        Ok(true)
    }

    /// `Ok(false)` ends the transfer.
    pub async fn data(&mut self, ctx: &Ctx, data: Vec<u8>) -> Result<bool, String> {
        // None: data still in flight for a file we have already given up on.
        let Some(mut cur) = self.current.take() else {
            return Ok(true);
        };
        let id = cur.id;
        let len = data.len() as u64;
        if len > self.info(id)?.size - cur.at {
            return Err("more data than the file holds".into());
        }
        let written = tokio::task::spawn_blocking(move || {
            let result = cur.part.write_all(&data);
            cur.hasher.update(&data);
            (cur, result)
        })
        .await;
        match written {
            Ok((mut cur, Ok(()))) => {
                cur.at += len;
                self.meter.add(len);
                self.current = Some(cur);
            }
            Ok((_, Err(e))) if out_of_space(&e) => {
                // Both sides go idle; anything still in flight is ignored.
                self.settle(ctx).await;
                self.halt(ctx, &e);
                return Ok(false);
            }
            Ok((_, Err(e))) => self.bad(ctx, id, false, e.to_string()).await,
            Err(e) => self.bad(ctx, id, false, e.to_string()).await,
        }
        Ok(true)
    }

    /// Checks a finished file and starts storing it. Storing can take a while
    /// (the phone copies the file to shared storage), so it runs beside the
    /// next file's arrival. `false` ends the transfer.
    async fn end(&mut self, ctx: &Ctx, id: u32, hash: [u8; 32]) -> bool {
        let Some(mut cur) = self.current.take() else {
            return true;
        };
        if cur.id != id {
            self.current = Some(cur);
            return true;
        }
        let Ok(info) = self.info(id).cloned() else {
            return true;
        };
        if cur.at != info.size || cur.hasher.finalize() != blake3::Hash::from_bytes(hash) {
            drop(cur);
            self.bad(
                ctx,
                id,
                true,
                "the file did not match after arriving".into(),
            )
            .await;
            return true;
        }
        if !self.settle(ctx).await {
            return false;
        }
        let sink = ctx.sink.clone();
        let part = self.part(id);
        let transfer = self.transfer.clone();
        let task = tokio::task::spawn_blocking(move || {
            cur.part.sync()?;
            drop(cur);
            let saved = sink.commit(&part, &info.path, info.mtime)?;
            let entry = Entry {
                id,
                size: info.size,
                mtime: info.mtime,
                path: info.path,
            };
            let mut line = vec![b'\n'];
            serde_json::to_writer(&mut line, &entry)?;
            line.push(b'\n');
            // The file is stored. Failing to note it only risks a second copy.
            let _ = sink.journal_append(&transfer, &line);
            Ok(saved)
        });
        self.storing = Some(Storing { id, task });
        true
    }

    /// Waits for the file being stored, if any. `false` ends the transfer.
    pub async fn settle(&mut self, ctx: &Ctx) -> bool {
        let Some(storing) = &mut self.storing else {
            return true;
        };
        let done = (&mut storing.task).await;
        self.stored(ctx, done).await
    }

    async fn settle_if(&mut self, ctx: &Ctx, id: u32) -> bool {
        if self.storing.as_ref().is_some_and(|s| s.id == id) {
            return self.settle(ctx).await;
        }
        true
    }

    /// Takes the result of the file that was being stored. `false` ends the
    /// transfer.
    pub async fn stored(&mut self, ctx: &Ctx, done: Stored) -> bool {
        let Some(Storing { id, .. }) = self.storing.take() else {
            return true;
        };
        match done.map_err(io::Error::other).and_then(|saved| saved) {
            Ok(saved) => {
                self.status[id as usize] = FileStatus::Done;
                ctx.msg(Msg::Stored {
                    transfer: self.transfer.clone(),
                    id,
                });
                ctx.event(Event::FileDone {
                    id,
                    saved_as: Some(saved),
                });
            }
            Err(e) if out_of_space(&e) => {
                self.halt(ctx, &e);
                return false;
            }
            Err(e) => {
                self.bad(ctx, id, false, e.to_string()).await;
            }
        }
        true
    }

    async fn finish(&mut self, ctx: &Ctx, stopped: bool) {
        self.current = None;
        let mut summary = Summary {
            stopped,
            ..Summary::default()
        };
        let mut leftover = Vec::new();
        for (i, st) in self.status.iter().enumerate() {
            match st {
                FileStatus::Done => {
                    summary.files_done += 1;
                    summary.bytes_done += self.manifest.files[i].size;
                    continue;
                }
                FileStatus::Failed => summary.files_failed += 1,
                FileStatus::Removed => summary.files_removed += 1,
                FileStatus::Pending => {}
            }
            leftover.push(self.part(i as u32));
        }
        let sink = ctx.sink.clone();
        let _ = blocking(move || leftover.iter().try_for_each(|p| sink.discard(p))).await;
        ctx.msg(Msg::Finished {
            transfer: self.transfer.clone(),
        });
        ctx.event(Event::Finished {
            transfer: self.transfer.clone(),
            summary,
        });
    }

    pub fn report(&mut self, ctx: &Ctx, now: Instant) {
        if !self.started {
            return;
        }
        let mut p = Progress {
            current: self.current.as_ref().map(|c| (c.id, c.at)),
            ..Progress::default()
        };
        for (f, st) in self.manifest.files.iter().zip(&self.status) {
            if matches!(st, FileStatus::Failed | FileStatus::Removed) {
                continue;
            }
            p.files_total += 1;
            p.bytes_total += f.size;
            if *st == FileStatus::Done {
                p.files_done += 1;
                p.bytes_done += f.size;
            }
        }
        if let Some(s) = &self.storing {
            p.bytes_done += self.manifest.files[s.id as usize].size;
        }
        p.bytes_done += p.current.map_or(0, |c| c.1);
        p.bytes_per_sec = if self.paused {
            0
        } else {
            self.meter.sample(now)
        };
        ctx.event(Event::Progress(p));
    }
}
