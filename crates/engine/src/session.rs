//! One connection. Either side may send; one transfer moves at a time.

use std::io;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{mpsc, watch, Semaphore};
use tokio::task::JoinHandle;
use tokio::time::{interval, timeout, Instant, MissedTickBehavior};

use crate::job::{Job, Manifest};
use crate::progress::Progress;
use crate::recv::{Receiving, Stored, Storing};
use crate::send::Sending;
use crate::store::{Sink, Source};
use crate::wire::{self, In, Msg, Out, VERSION};

#[derive(Debug, Clone)]
pub struct Config {
    /// How often to say something when there is nothing to send.
    pub ping: Duration,
    /// The link is lost after this long without a byte from the other side.
    pub idle: Duration,
    /// Time between [`Event::Progress`] reports.
    pub progress: Duration,
    /// Space to leave free on top of what a transfer needs.
    pub spare_bytes: u64,
    /// Ask before receiving: wait for [`SessionHandle::accept`].
    pub ask: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            ping: Duration::from_secs(2),
            idle: Duration::from_secs(10),
            progress: Duration::from_millis(200),
            spare_bytes: 32 << 20,
            ask: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Sending,
    Receiving,
}

/// Why a transfer did not start, or could not go on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Refusal {
    NoSpace { needed: u64, free: u64 },
    Declined,
    Busy,
    Invalid(String),
    Storage(String),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Summary {
    pub stopped: bool,
    pub files_done: u32,
    pub files_failed: u32,
    pub files_removed: u32,
    pub bytes_done: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Disconnect {
    /// We closed the session.
    Closed,
    /// The link dropped. Connect again and resend the job to carry on.
    Lost(String),
    /// The other side broke the protocol.
    Protocol(String),
}

#[derive(Debug, Clone)]
pub enum Event {
    /// Both sides are ready.
    Connected,
    /// Only with [`Config::ask`]: answer with `accept` or `decline`.
    /// `skipped` files were already taken off by the sender.
    Offer {
        transfer: String,
        manifest: Arc<Manifest>,
        skipped: Vec<u32>,
    },
    /// Files are about to move. `already_done` arrived on an earlier try.
    Started {
        transfer: String,
        direction: Direction,
        manifest: Arc<Manifest>,
        already_done: Vec<u32>,
    },
    FileStarted {
        id: u32,
        offset: u64,
    },
    /// Checked and stored. `saved_as` is set on the receiving side.
    FileDone {
        id: u32,
        saved_as: Option<String>,
    },
    FileFailed {
        id: u32,
        reason: String,
    },
    Removed {
        ids: Vec<u32>,
    },
    Paused(bool),
    Progress(Progress),
    Finished {
        transfer: String,
        summary: Summary,
    },
    Refused {
        transfer: String,
        why: Refusal,
    },
    /// Always the last event.
    Disconnected(Disconnect),
}

enum Command {
    Send(Job),
    Pause(bool),
    Stop,
    Accept(bool),
    Close,
}

/// Controls a running session. Dropping it closes the session.
#[derive(Debug)]
pub struct SessionHandle {
    tx: mpsc::UnboundedSender<Command>,
    task: JoinHandle<()>,
}

impl SessionHandle {
    /// Sends a job, or carries one on after a drop.
    pub fn send(&self, job: Job) {
        let _ = self.tx.send(Command::Send(job));
    }

    /// Pauses the current transfer, in either direction.
    pub fn pause(&self) {
        let _ = self.tx.send(Command::Pause(true));
    }

    pub fn resume(&self) {
        let _ = self.tx.send(Command::Pause(false));
    }

    /// Stops the current transfer, in either direction.
    pub fn stop(&self) {
        let _ = self.tx.send(Command::Stop);
    }

    pub fn accept(&self) {
        let _ = self.tx.send(Command::Accept(true));
    }

    pub fn decline(&self) {
        let _ = self.tx.send(Command::Accept(false));
    }

    /// Ends the session and waits until it has let go of every file. Do this to
    /// an old session before starting a new one for the same peer.
    pub async fn close(self) {
        let _ = self.tx.send(Command::Close);
        let _ = self.task.await;
    }
}

pub struct Session;

impl Session {
    /// Runs the engine over `stream`, which must already be encrypted and
    /// authenticated. Needs a tokio runtime.
    pub fn start<S>(
        stream: S,
        source: Arc<dyn Source>,
        sink: Arc<dyn Sink>,
        config: Config,
    ) -> (SessionHandle, mpsc::UnboundedReceiver<Event>)
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let (events, event_rx) = mpsc::unbounded_channel();
        let (r, w) = tokio::io::split(stream);
        let (in_tx, in_rx) = mpsc::channel(16);
        let (out, out_rx) = mpsc::unbounded_channel();
        let in_tx2 = in_tx.clone();
        let reader = tokio::spawn(wire::reader(r, in_tx, config.idle));
        let ping = config.ping;
        // A failed write reaches the engine the same way a failed read does,
        // so the engine is never cancelled half way through storing a file.
        let mut writer = tokio::spawn(async move {
            if let Err(e) = wire::writer(w, out_rx, ping).await {
                let _ = in_tx2.send(Err(e)).await;
            }
        });
        let task = tokio::spawn(async move {
            let ctx = Ctx {
                source,
                sink,
                config,
                out,
                events,
            };
            let mut engine = Engine {
                ctx,
                role: Role::Idle,
                nonce: nonce(),
                peer: None,
            };
            let why = engine.run(cmd_rx, in_rx).await;
            reader.abort();
            let Engine { ctx, mut role, .. } = engine;
            // Let a file that is being stored finish and be noted, so that
            // carrying on does not fetch it again.
            if let Role::Receiving(r) = &mut role {
                r.settle(&ctx).await;
            }
            drop(role);
            let Ctx { out, events, .. } = ctx;
            drop(out);
            // On a clean close, give queued messages a moment to leave.
            if why != Disconnect::Closed
                || timeout(Duration::from_secs(1), &mut writer).await.is_err()
            {
                writer.abort();
            }
            let _ = events.send(Event::Disconnected(why));
        });
        (SessionHandle { tx: cmd_tx, task }, event_rx)
    }
}

fn nonce() -> u64 {
    let mut b = [0u8; 8];
    getrandom::fill(&mut b).expect("the system has no random numbers");
    u64::from_le_bytes(b)
}

/// What both roles need.
pub(crate) struct Ctx {
    pub source: Arc<dyn Source>,
    pub sink: Arc<dyn Sink>,
    pub config: Config,
    out: mpsc::UnboundedSender<Out>,
    events: mpsc::UnboundedSender<Event>,
}

impl Ctx {
    pub fn msg(&self, m: Msg) {
        // A closed writer is noticed by the main loop.
        let _ = self.out.send(Out::Msg(m));
    }

    pub fn data(&self, d: Vec<u8>, permit: tokio::sync::OwnedSemaphorePermit) {
        let _ = self.out.send(Out::Data(d, permit));
    }

    pub fn event(&self, e: Event) {
        let _ = self.events.send(e);
    }
}

/// Runs blocking file work off the async threads.
pub(crate) async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> io::Result<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(io::Error::other)?
}

enum Role {
    Idle,
    Sending(Box<Sending>),
    Receiving(Box<Receiving>),
}

struct Engine {
    ctx: Ctx,
    role: Role,
    nonce: u64,
    peer: Option<u64>,
}

async fn job_changed(rx: Option<&mut watch::Receiver<u64>>) {
    match rx {
        // The job holds the sender, so this cannot fail while it is alive.
        Some(rx) => {
            if rx.changed().await.is_err() {
                std::future::pending().await
            }
        }
        None => std::future::pending().await,
    }
}

async fn storing_done(storing: Option<&mut Storing>) -> Stored {
    match storing {
        // Safe to drop half way: the task goes on and is asked again.
        Some(s) => (&mut s.task).await,
        None => std::future::pending().await,
    }
}

impl Engine {
    async fn run(
        &mut self,
        mut commands: mpsc::UnboundedReceiver<Command>,
        mut incoming: mpsc::Receiver<io::Result<In>>,
    ) -> Disconnect {
        self.ctx.msg(Msg::Hello {
            version: VERSION,
            nonce: self.nonce,
        });
        let window = Arc::new(Semaphore::new(8));
        let mut tick = interval(self.ctx.config.progress);
        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            let (can_send, watcher, storing) = match &mut self.role {
                Role::Sending(s) => (s.can_send(), Some(&mut s.changes), None),
                Role::Receiving(r) => (false, None, r.storing.as_mut()),
                Role::Idle => (false, None, None),
            };
            tokio::select! {
                // Data comes after the rare events, which it would otherwise starve.
                biased;
                command = commands.recv() => match command {
                    None | Some(Command::Close) => return Disconnect::Closed,
                    Some(c) => self.command(c).await,
                },
                _ = job_changed(watcher) => {
                    if let Role::Sending(s) = &mut self.role {
                        s.sync(&self.ctx);
                    }
                }
                _ = tick.tick() => {
                    let now = Instant::now();
                    match &mut self.role {
                        Role::Sending(s) => s.report(&self.ctx, now),
                        Role::Receiving(r) => r.report(&self.ctx, now),
                        Role::Idle => {}
                    }
                }
                done = storing_done(storing) => {
                    if let Role::Receiving(r) = &mut self.role {
                        if !r.stored(&self.ctx, done).await {
                            self.role = Role::Idle;
                        }
                    }
                }
                frame = incoming.recv() => {
                    let result = match frame {
                        Some(Ok(frame)) => self.frame(frame).await,
                        Some(Err(e)) if e.kind() == io::ErrorKind::InvalidData => {
                            Err(e.to_string())
                        }
                        Some(Err(e)) => return Disconnect::Lost(e.to_string()),
                        None => return Disconnect::Lost("the link closed".into()),
                    };
                    if let Err(what) = result {
                        return Disconnect::Protocol(what);
                    }
                }
                permit = window.clone().acquire_owned(), if can_send => {
                    if let (Role::Sending(s), Ok(permit)) = (&mut self.role, permit) {
                        s.step(&self.ctx, permit).await;
                    }
                }
            }
        }
    }

    async fn command(&mut self, command: Command) {
        match command {
            Command::Send(job) => {
                if !matches!(self.role, Role::Idle) {
                    let transfer = job.id().to_owned();
                    self.ctx.event(Event::Refused {
                        transfer,
                        why: Refusal::Busy,
                    });
                    return;
                }
                self.role = Role::Sending(Box::new(Sending::offer(&self.ctx, job)));
            }
            Command::Pause(paused) => match &mut self.role {
                Role::Sending(s) => s.job.set_paused(paused),
                Role::Receiving(r) => r.ask_pause(&self.ctx, paused),
                Role::Idle => {}
            },
            Command::Stop => match &mut self.role {
                Role::Sending(s) => s.job.stop(),
                Role::Receiving(r) => {
                    if !r.ask_stop(&self.ctx) {
                        self.role = Role::Idle;
                    }
                }
                Role::Idle => {}
            },
            Command::Accept(yes) => {
                if let Role::Receiving(r) = &mut self.role {
                    if !r.answer(&self.ctx, yes).await {
                        self.role = Role::Idle;
                    }
                }
            }
            Command::Close => {}
        }
    }

    /// `Err` means the other side broke the protocol.
    async fn frame(&mut self, frame: In) -> Result<(), String> {
        let msg = match frame {
            In::Data(d) => {
                return match &mut self.role {
                    Role::Receiving(r) => {
                        if !r.data(&self.ctx, d).await? {
                            self.role = Role::Idle;
                        }
                        Ok(())
                    }
                    // Late data from a transfer that has ended.
                    _ => Ok(()),
                };
            }
            In::Msg(m) => m,
        };
        if self.peer.is_none() {
            return match msg {
                Msg::Hello {
                    version: VERSION,
                    nonce,
                } => {
                    self.peer = Some(nonce);
                    self.ctx.event(Event::Connected);
                    Ok(())
                }
                _ => Err("the other device runs a different version".into()),
            };
        }
        match msg {
            Msg::Offer {
                transfer,
                lots,
                files,
            } => {
                match &self.role {
                    Role::Idle => {}
                    // Both offered at once: the higher number goes first.
                    Role::Sending(s) if !s.accepted() && self.peer > Some(self.nonce) => {
                        let transfer = s.job.id().to_owned();
                        self.ctx.event(Event::Refused {
                            transfer,
                            why: Refusal::Busy,
                        });
                    }
                    Role::Sending(s) if !s.accepted() => return Ok(()),
                    _ => return Err("offered while a transfer is running".into()),
                }
                self.role = Role::Receiving(Box::new(Receiving::offered(transfer, lots, files)?));
            }
            m @ (Msg::Files(_)
            | Msg::Skip(_)
            | Msg::OfferEnd
            | Msg::Begin { .. }
            | Msg::End { .. }
            | Msg::Abort { .. }
            | Msg::Remove(_)
            | Msg::Paused(_)
            | Msg::Finish { .. }) => {
                if let Role::Receiving(r) = &mut self.role {
                    if !r.message(&self.ctx, m).await? {
                        self.role = Role::Idle;
                    }
                }
            }
            m @ (Msg::Have { .. }
            | Msg::Accept { .. }
            | Msg::Refuse { .. }
            | Msg::Stored { .. }
            | Msg::Bad { .. }
            | Msg::AskPause { .. }
            | Msg::AskStop { .. }
            | Msg::Finished { .. }) => {
                if let Role::Sending(s) = &mut self.role {
                    if !s.message(&self.ctx, m) {
                        self.role = Role::Idle;
                    }
                }
            }
            Msg::Hello { .. } | Msg::Ping => {}
        }
        Ok(())
    }
}
