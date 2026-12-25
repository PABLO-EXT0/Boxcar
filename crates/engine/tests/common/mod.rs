//! Test links, stores and drivers. No test touches a network.
#![allow(dead_code)]

use std::collections::HashMap;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Condvar, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use boxcar_engine::*;
use tokio::io::{AsyncRead, AsyncWrite, DuplexStream, ReadBuf};
use tokio::sync::mpsc::UnboundedReceiver;

/// What goes wrong on a link, after so many bytes from this end.
#[derive(Clone, Copy, Debug)]
pub enum Fault {
    None,
    /// Writes start failing, like a closed connection.
    Cut(u64),
    /// Nothing moves any more, in either direction, without any error.
    Stall(u64),
    /// One byte is flipped.
    Flip(u64),
}

pub struct Link {
    inner: DuplexStream,
    fault: Fault,
    written: u64,
}

impl AsyncRead for Link {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if matches!(self.fault, Fault::Stall(at) if self.written >= at) {
            return Poll::Pending;
        }
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl AsyncWrite for Link {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<io::Result<usize>> {
        let mut len = data.len();
        match self.fault {
            Fault::Cut(at) => {
                if self.written >= at {
                    return Poll::Ready(Err(io::ErrorKind::BrokenPipe.into()));
                }
                len = len.min((at - self.written) as usize);
            }
            Fault::Stall(at) => {
                if self.written >= at {
                    return Poll::Pending;
                }
                len = len.min((at - self.written) as usize);
            }
            _ => {}
        }
        let mut copy;
        let mut send = &data[..len];
        if let Fault::Flip(at) = self.fault {
            if (self.written..self.written + len as u64).contains(&at) {
                copy = send.to_vec();
                copy[(at - self.written) as usize] ^= 1;
                send = &copy;
            }
        }
        let poll = Pin::new(&mut self.inner).poll_write(cx, send);
        if let Poll::Ready(Ok(n)) = poll {
            self.written += n as u64;
        }
        poll
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

pub fn links(a: Fault, b: Fault) -> (Link, Link) {
    let (x, y) = tokio::io::duplex(256 * 1024);
    (
        Link {
            inner: x,
            fault: a,
            written: 0,
        },
        Link {
            inner: y,
            fault: b,
            written: 0,
        },
    )
}

pub fn config() -> Config {
    Config {
        ping: Duration::from_millis(100),
        idle: Duration::from_secs(20),
        progress: Duration::from_millis(20),
        spare_bytes: 0,
        ask: false,
    }
}

pub struct Peer {
    pub handle: SessionHandle,
    pub events: UnboundedReceiver<Event>,
}

impl Peer {
    pub async fn next(&mut self) -> Event {
        tokio::time::timeout(Duration::from_secs(180), self.events.recv())
            .await
            .expect("the engine got stuck")
            .expect("the session ended")
    }

    /// Reads events up to the first one `f` accepts, returning all of them.
    pub async fn until(&mut self, mut f: impl FnMut(&Event) -> bool) -> Vec<Event> {
        let mut seen = Vec::new();
        loop {
            let e = self.next().await;
            let hit = f(&e);
            seen.push(e);
            if hit {
                return seen;
            }
        }
    }

    pub async fn finished(&mut self) -> Summary {
        let seen = self.until(is_end).await;
        match seen.last() {
            Some(Event::Finished { summary, .. }) => summary.clone(),
            other => panic!("did not finish: {other:?}"),
        }
    }
}

pub fn is_end(e: &Event) -> bool {
    matches!(
        e,
        Event::Finished { .. } | Event::Disconnected(_) | Event::Refused { .. }
    )
}

pub fn start(link: Link, store: Arc<impl Source + Sink>, config: Config) -> Peer {
    let (handle, events) = Session::start(link, store.clone(), store, config);
    Peer { handle, events }
}

pub fn pair<A: Source + Sink, B: Source + Sink>(
    a: &Arc<A>,
    b: &Arc<B>,
    fault: Fault,
    config: Config,
) -> (Peer, Peer) {
    let (x, y) = links(fault, Fault::None);
    (
        start(x, a.clone(), config.clone()),
        start(y, b.clone(), config),
    )
}

pub struct Run {
    pub connections: u32,
    pub resumed_part_way: u32,
    pub summary: Summary,
}

/// Sends `job`, reconnecting after every drop until it finishes.
pub async fn send_through<A: Source + Sink, B: Source + Sink>(
    a: &Arc<A>,
    b: &Arc<B>,
    job: &Job,
    mut fault: impl FnMut(u32) -> Fault,
    config: Config,
) -> Run {
    let mut run = Run {
        connections: 0,
        resumed_part_way: 0,
        summary: Summary::default(),
    };
    loop {
        run.connections += 1;
        assert!(run.connections < 500, "no progress");
        let (mut send, mut recv) = pair(a, b, fault(run.connections), config.clone());
        send.handle.send(job.clone());
        let seen = send.until(is_end).await;
        for e in &seen {
            if matches!(e, Event::FileStarted { offset, .. } if *offset > 0) {
                run.resumed_part_way += 1;
            }
        }
        match seen.last() {
            Some(Event::Finished { summary, .. }) => {
                run.summary = summary.clone();
                recv.finished().await;
            }
            // Let it take in what did arrive. Closing at once would throw that
            // away, and a slow disk would then make no progress at all.
            Some(Event::Disconnected(_)) => {
                recv.until(is_end).await;
            }
            other => panic!("{other:?}"),
        }
        // The old receiver must let go of its files before the next try.
        recv.handle.close().await;
        send.handle.close().await;
        if job.is_finished() {
            return run;
        }
    }
}

pub fn content(seed: u64, len: usize) -> Vec<u8> {
    let mut v = vec![0; len];
    pattern(seed, 0, &mut v);
    v
}

/// Byte `at` of the endless file number `seed`.
pub fn pattern(seed: u64, at: u64, out: &mut [u8]) {
    let word = |i: u64| {
        let x = (i ^ seed.rotate_left(32)).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        (x ^ (x >> 29)).to_le_bytes()
    };
    let mut at = at;
    let mut out = out;
    while !out.is_empty() {
        let skip = (at % 8) as usize;
        let n = (8 - skip).min(out.len());
        out[..n].copy_from_slice(&word(at / 8)[skip..skip + n]);
        at += n as u64;
        out = &mut out[n..];
    }
}

pub fn write(root: &Path, rel: &str, data: &[u8]) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, data).unwrap();
}

/// Every file below `root`, outside the engine's own folder.
pub fn tree(root: &Path) -> HashMap<String, Vec<u8>> {
    fn walk(root: &Path, dir: &Path, out: &mut HashMap<String, Vec<u8>>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let e = e.unwrap();
            if e.file_name() == ".boxcar" {
                continue;
            }
            if e.file_type().unwrap().is_dir() {
                walk(root, &e.path(), out);
            } else {
                let rel = e.path().strip_prefix(root).unwrap().to_owned();
                let rel = rel.to_string_lossy().replace('\\', "/");
                out.insert(rel, std::fs::read(e.path()).unwrap());
            }
        }
    }
    let mut out = HashMap::new();
    if root.exists() {
        walk(root, root, &mut out);
    }
    out
}

pub fn parts(root: &Path) -> usize {
    std::fs::read_dir(root.join(".boxcar")).map_or(0, |d| {
        d.filter(|e| {
            e.as_ref()
                .unwrap()
                .path()
                .extension()
                .is_some_and(|x| x == "part")
        })
        .count()
    })
}

/// Holds back writes to one file until opened, to fix the moment of a test.
pub struct Gated {
    pub inner: StdStore,
    pub file: u32,
    pub gate: Gate,
}

#[derive(Clone, Default)]
pub struct Gate(Arc<(Mutex<bool>, Condvar)>);

impl Gate {
    pub fn open(&self) {
        *self.0 .0.lock().unwrap() = true;
        self.0 .1.notify_all();
    }
    pub fn wait(&self) {
        let open = self.0 .0.lock().unwrap();
        drop(self.0 .1.wait_while(open, |open| !*open).unwrap());
    }
}

struct GatedPart(Box<dyn PartFile>, Gate);

impl Read for GatedPart {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}

impl Seek for GatedPart {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.0.seek(to)
    }
}

impl Write for GatedPart {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.1.wait();
        self.0.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

impl PartFile for GatedPart {
    fn set_len(&mut self, len: u64) -> io::Result<()> {
        self.0.set_len(len)
    }
    fn sync(&mut self) -> io::Result<()> {
        self.0.sync()
    }
}

impl Source for Gated {
    fn open(&self, key: &Path) -> io::Result<Box<dyn SourceFile>> {
        self.inner.open(key)
    }
}

impl Sink for Gated {
    fn free_space(&self) -> io::Result<Option<u64>> {
        self.inner.free_space()
    }
    fn part_len(&self, id: &PartId) -> io::Result<u64> {
        self.inner.part_len(id)
    }
    fn open_part(&self, id: &PartId) -> io::Result<Box<dyn PartFile>> {
        let part = self.inner.open_part(id)?;
        if id.file == self.file {
            return Ok(Box::new(GatedPart(part, self.gate.clone())));
        }
        Ok(part)
    }
    fn commit(&self, id: &PartId, path: &[String], mtime: Option<u64>) -> io::Result<String> {
        self.inner.commit(id, path, mtime)
    }
    fn discard(&self, id: &PartId) -> io::Result<()> {
        self.inner.discard(id)
    }
    fn journal_read(&self, t: &str) -> io::Result<Vec<u8>> {
        self.inner.journal_read(t)
    }
    fn journal_append(&self, t: &str, bytes: &[u8]) -> io::Result<()> {
        self.inner.journal_append(t, bytes)
    }
}

/// Files that exist only as a rule for their bytes, so any size costs nothing.
/// What is written is checked against the rule.
#[derive(Default)]
pub struct Virtual {
    pub free: Option<u64>,
    /// The size of every file this store can be asked to open.
    pub size: u64,
    pub parts: Parts,
    pub stored: Mutex<Vec<(u64, Vec<String>)>>,
    pub journals: Mutex<HashMap<String, Vec<u8>>>,
}

type Parts = Arc<Mutex<HashMap<PartId, u64>>>;

struct VirtualFile {
    seed: u64,
    at: u64,
    len: u64,
    part: Option<(PartId, Parts)>,
}

impl Read for VirtualFile {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = (self.len.saturating_sub(self.at)).min(buf.len() as u64) as usize;
        pattern(self.seed, self.at, &mut buf[..n]);
        self.at += n as u64;
        Ok(n)
    }
}

impl Seek for VirtualFile {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.at = match to {
            SeekFrom::Start(n) => n,
            SeekFrom::End(d) => self.len.checked_add_signed(d).unwrap(),
            SeekFrom::Current(d) => self.at.checked_add_signed(d).unwrap(),
        };
        Ok(self.at)
    }
}

impl Write for VirtualFile {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut expect = vec![0; buf.len()];
        pattern(self.seed, self.at, &mut expect);
        if expect != buf {
            return Err(io::Error::other("wrong bytes, or the wrong place"));
        }
        self.at += buf.len() as u64;
        self.len = self.len.max(self.at);
        let (id, parts) = self.part.as_ref().unwrap();
        parts.lock().unwrap().insert(id.clone(), self.len);
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl PartFile for VirtualFile {
    fn set_len(&mut self, len: u64) -> io::Result<()> {
        assert!(len <= self.len);
        self.len = len;
        let (id, parts) = self.part.as_ref().unwrap();
        parts.lock().unwrap().insert(id.clone(), len);
        Ok(())
    }
    fn sync(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Source for Virtual {
    fn open(&self, key: &Path) -> io::Result<Box<dyn SourceFile>> {
        let seed = key.to_str().unwrap().parse().unwrap();
        Ok(Box::new(VirtualFile {
            seed,
            at: 0,
            len: self.size,
            part: None,
        }))
    }
}

impl Sink for Virtual {
    fn free_space(&self) -> io::Result<Option<u64>> {
        Ok(self.free)
    }
    fn part_len(&self, id: &PartId) -> io::Result<u64> {
        Ok(self.parts.lock().unwrap().get(id).copied().unwrap_or(0))
    }
    fn open_part(&self, id: &PartId) -> io::Result<Box<dyn PartFile>> {
        let len = self.part_len(id)?;
        let seed = id.file.into();
        let part = Some((id.clone(), self.parts.clone()));
        Ok(Box::new(VirtualFile {
            seed,
            at: 0,
            len,
            part,
        }))
    }
    fn commit(&self, id: &PartId, path: &[String], _: Option<u64>) -> io::Result<String> {
        let len = self.parts.lock().unwrap().remove(id).unwrap_or(0);
        self.stored.lock().unwrap().push((len, path.to_vec()));
        Ok(path.join("/"))
    }
    fn discard(&self, id: &PartId) -> io::Result<()> {
        self.parts.lock().unwrap().remove(id);
        Ok(())
    }
    fn journal_read(&self, t: &str) -> io::Result<Vec<u8>> {
        Ok(self
            .journals
            .lock()
            .unwrap()
            .get(t)
            .cloned()
            .unwrap_or_default())
    }
    fn journal_append(&self, t: &str, bytes: &[u8]) -> io::Result<()> {
        self.journals
            .lock()
            .unwrap()
            .entry(t.into())
            .or_default()
            .extend(bytes);
        Ok(())
    }
}

/// A job whose file `i` holds the bytes of pattern `i`.
pub fn virtual_job(lots: &[&str], files: &[(u32, u64)]) -> Job {
    let files = files
        .iter()
        .enumerate()
        .map(|(i, &(lot, size))| NewFile {
            lot,
            path: vec![lots[lot as usize].into(), format!("{i}.bin")],
            size,
            mtime: None,
            key: PathBuf::from(i.to_string()),
        })
        .collect();
    Job::new(lots.iter().map(|s| s.to_string()).collect(), files).unwrap()
}
