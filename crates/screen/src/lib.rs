//! The plain test screen's logic. See `README.md`.

use std::future::Future;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use boxcar_engine::{
    Config, Direction, Disconnect, Event, Job, Manifest, NewFile, Refusal, Session, SessionHandle,
    Sink, Source,
};
use boxcar_pairing::{PairingWindow, SecureStream, Store};
use serde::Serialize;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::task::JoinHandle;

/// What the platform provides.
pub struct Platform {
    pub identity: Store,
    pub source: Arc<dyn Source>,
    pub sink: Arc<dyn Sink>,
    /// Where received files end up, for showing: "Download/Boxcar".
    pub folder: String,
    /// How much the device has to stay awake. Must not block, nor call back
    /// into the screen.
    pub awake: Box<dyn Fn(Power) + Send + Sync>,
    /// Phone: a fresh socket to the computer after a drop, joining its network
    /// again if need be. `None` on the computer, which only waits.
    pub redial: Option<Redial>,
    /// What the system knows about a drop that just happened. May block.
    pub note: Arc<dyn Fn() -> Option<String> + Send + Sync>,
}

pub type Redial =
    Box<dyn Fn() -> Pin<Box<dyn Future<Output = Result<TcpStream, String>> + Send>> + Send + Sync>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Power {
    /// No link and not looking for one.
    Off,
    /// Linked, or reconnecting: the app must survive the screen going off.
    Linked,
    /// Files are moving, or were when the link dropped: keep the screen on too.
    Moving,
}

/// The waits before each try to reconnect. After the last one, it gives up.
const RETRY_SECONDS: [u64; 10] = [1, 2, 3, 5, 8, 13, 20, 30, 30, 30];

/// How long the link may be silent. Phones stall for longer than the engine's
/// own 10 seconds when the screen is off, and a new connection replaces a dead
/// one anyway.
const IDLE: Duration = Duration::from_secs(30);

/// A file picked to be sent.
pub struct Chosen {
    /// A path, or a `content://` address on Android.
    pub key: PathBuf,
    pub name: String,
    pub size: Option<u64>,
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Link {
    #[default]
    Off,
    /// The computer is waiting for the phone.
    Waiting,
    Connected,
    /// The phone is trying to get the link back.
    Reconnecting,
    Lost,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Moving,
    Done,
    Stopped,
    Failed,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Transfer {
    pub sending: bool,
    pub name: String,
    pub state: State,
    pub done: u64,
    pub total: u64,
    /// Measured over the last few seconds.
    pub speed: u64,
    /// Measured from the first byte to the last file checked.
    pub average: Option<u64>,
    pub seconds: Option<f64>,
    /// Files that arrived, were checked against the original and stored.
    pub checked: u32,
    pub files: u32,
    pub message: Option<String>,
}

#[derive(Clone, Default, Serialize)]
pub struct Network {
    pub name: String,
    pub password: String,
    /// Band, channel and width in use, where the system says.
    pub radio: Option<String>,
    /// Said plainly when the network is on the slow path.
    pub warning: Option<String>,
}

/// Everything the screen shows.
#[derive(Clone, Default, Serialize)]
pub struct View {
    pub link: Link,
    pub network: Option<Network>,
    /// The code to type on the phone. Computer only.
    pub code: Option<String>,
    pub peer: Option<String>,
    pub transfer: Option<Transfer>,
    pub problem: Option<String>,
    /// Why the link last dropped. Stays after it is back.
    #[serde(rename = "lastDrop")]
    pub last_drop: Option<String>,
}

#[derive(Default)]
struct Inner {
    view: View,
    session: Option<SessionHandle>,
    /// Counts connections, so that an old one cannot change the view.
    generation: u64,
    listener: Option<JoinHandle<()>>,
    window: Option<PairingWindow>,
    /// Kept after a drop, to carry on from the same place.
    job: Option<Job>,
    /// Changes when a connection is made or given up on purpose, which ends
    /// any reconnecting that is going on.
    epoch: u64,
}

pub struct Screen {
    platform: Platform,
    inner: Mutex<Inner>,
    /// One connection change at a time.
    changing: tokio::sync::Mutex<()>,
    retries: Vec<Duration>,
}

impl Screen {
    pub fn new(platform: Platform) -> Arc<Self> {
        Self::with_retries(platform, RETRY_SECONDS.map(Duration::from_secs).to_vec())
    }

    /// `new`, with other waits between tries to reconnect.
    pub fn with_retries(platform: Platform, retries: Vec<Duration>) -> Arc<Self> {
        Arc::new(Self {
            platform,
            retries,
            inner: Mutex::default(),
            changing: tokio::sync::Mutex::default(),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn view(&self) -> View {
        let mut inner = self.lock();
        // A code that timed out is replaced; one used up by wrong guesses is not.
        let expired = inner.view.link == Link::Waiting
            && inner
                .window
                .as_ref()
                .is_some_and(|w| !w.is_open() && w.attempts_left() > 0);
        if expired && inner.view.peer.is_none() {
            inner.window = Some(PairingWindow::new());
        }
        let mut view = inner.view.clone();
        view.code = inner
            .window
            .as_ref()
            .filter(|w| w.is_open())
            .map(|w| w.code().to_owned());
        view
    }

    pub fn set_network(&self, network: Option<Network>) {
        self.lock().view.network = network;
    }

    pub fn set_problem(&self, problem: Option<String>) {
        self.lock().view.problem = problem;
    }

    pub fn new_code(&self) {
        let mut inner = self.lock();
        inner.window = Some(PairingWindow::new());
        inner.view.problem = None;
    }

    /// Computer: waits for the phone on `address`.
    pub async fn listen(self: &Arc<Self>, address: SocketAddr) -> Result<SocketAddr, String> {
        let listener = TcpListener::bind(address).await.map_err(|e| {
            format!("Boxcar could not open its connection on this computer ({e}). Is another copy of Boxcar open?")
        })?;
        let local = listener.local_addr().map_err(|e| e.to_string())?;
        let screen = self.clone();
        let task = tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let screen = screen.clone();
                tokio::spawn(async move { screen.incoming(socket).await });
            }
        });
        let mut inner = self.lock();
        if let Some(old) = inner.listener.replace(task) {
            old.abort();
        }
        inner.window = Some(PairingWindow::new());
        inner.view.link = Link::Waiting;
        inner.view.peer = None;
        inner.view.problem = None;
        Ok(local)
    }

    async fn incoming(self: Arc<Self>, socket: TcpStream) {
        let _ = socket.set_nodelay(true);
        let window = self.lock().window.clone();
        match boxcar_pairing::accept(socket, &self.platform.identity, window.as_ref()).await {
            Ok(accepted) => {
                let name = accepted.stream.peer().name.clone();
                if accepted.newly_paired {
                    self.lock().window = None;
                }
                self.start(accepted.stream, name).await;
            }
            Err(e) => {
                let mut inner = self.lock();
                if inner.view.link != Link::Connected {
                    inner.view.problem = Some(pairing_problem(&e, false));
                }
            }
        }
    }

    /// Phone: pairs with `code`, or connects again if `code` is empty. The
    /// socket is already connected to the computer.
    pub async fn connect(self: &Arc<Self>, socket: TcpStream, code: &str) -> Result<(), String> {
        let _ = socket.set_nodelay(true);
        let identity = &self.platform.identity;
        let stream = if code.trim().is_empty() {
            boxcar_pairing::connect(socket, identity).await
        } else {
            boxcar_pairing::pair(socket, identity, code).await
        }
        .map_err(|e| pairing_problem(&e, true))?;
        let name = stream.peer().name.clone();
        self.start(stream, name).await;
        Ok(())
    }

    async fn start(self: &Arc<Self>, stream: SecureStream<TcpStream>, peer: String) {
        let _changing = self.changing.lock().await;
        self.start_locked(stream, peer).await;
    }

    /// `start`, with `changing` already held.
    async fn start_locked(self: &Arc<Self>, stream: SecureStream<TcpStream>, peer: String) {
        self.close_session().await;
        let config = Config {
            idle: IDLE,
            ..Config::default()
        };
        let (session, events) = Session::start(
            stream,
            self.platform.source.clone(),
            self.platform.sink.clone(),
            config,
        );
        let generation = {
            let mut inner = self.lock();
            if let Some(job) = inner.job.as_ref().filter(|j| !j.is_finished()) {
                session.send(job.clone());
            }
            inner.session = Some(session);
            inner.epoch += 1;
            inner.view.link = Link::Connected;
            inner.view.peer = Some(peer);
            inner.view.problem = None;
            (self.platform.awake)(Power::Linked);
            inner.generation
        };
        tokio::spawn(self.clone().follow(generation, events));
    }

    /// Ends the current session and waits until it has let go of its files.
    async fn close_session(&self) {
        let old = {
            let mut inner = self.lock();
            inner.generation += 1;
            inner.session.take()
        };
        if let Some(old) = old {
            old.close().await;
        }
    }

    /// Phone: tries to get the link back until it works, the tries run out, or
    /// someone connects or leaves. Unfinished sends then carry on by themselves.
    fn reconnect(self: Arc<Self>, epoch: u64) -> Pin<Box<dyn Future<Output = ()> + Send>> {
        Box::pin(async move {
            let Some(redial) = &self.platform.redial else {
                return;
            };
            let mut last = String::new();
            let total = self.retries.len();
            for (tried, wait) in self.retries.iter().enumerate() {
                tokio::time::sleep(*wait).await;
                {
                    let mut inner = self.lock();
                    if inner.epoch != epoch {
                        return;
                    }
                    inner.view.problem = Some(format!(
                        "The link dropped. Reconnecting, try {} of {total}.",
                        tried + 1
                    ));
                }
                let socket = match redial().await {
                    Ok(socket) => socket,
                    Err(e) => {
                        last = e;
                        continue;
                    }
                };
                if self.lock().epoch != epoch {
                    return;
                }
                let _ = socket.set_nodelay(true);
                match boxcar_pairing::connect(socket, &self.platform.identity).await {
                    Ok(stream) => {
                        let name = stream.peer().name.clone();
                        let _changing = self.changing.lock().await;
                        if self.lock().epoch == epoch {
                            self.start_locked(stream, name).await;
                        }
                        return;
                    }
                    Err(e) => last = pairing_problem(&e, true),
                }
            }
            let mut inner = self.lock();
            if inner.epoch != epoch {
                return;
            }
            inner.view.link = Link::Lost;
            inner.view.problem = Some(format!(
                "The phone could not reconnect. {last} Check the network is still started on the computer, then connect again (leave the code empty)."
            ));
            (self.platform.awake)(Power::Off);
        })
    }

    /// Adds what the system knows about the drop to the reason on screen.
    async fn add_note(self: Arc<Self>) {
        let note = self.platform.note.clone();
        let Ok(Some(note)) = tokio::task::spawn_blocking(move || note()).await else {
            return;
        };
        if let Some(reason) = &mut self.lock().view.last_drop {
            reason.push_str(". ");
            reason.push_str(&note);
        }
    }

    pub fn send(&self, files: Vec<Chosen>) -> Result<(), String> {
        if files.is_empty() {
            return Ok(());
        }
        let mut new = Vec::new();
        for f in files {
            let size = f.size.ok_or_else(|| {
                format!("The size of \"{}\" is not known, so it cannot be sent. Pick a file stored on this device.", f.name)
            })?;
            new.push(NewFile {
                lot: 0,
                path: vec![f.name],
                size,
                mtime: None,
                key: f.key,
            });
        }
        let job = Job::new(vec!["Files".into()], new)
            .map_err(|e| format!("This file cannot be sent: {e}."))?;
        let mut inner = self.lock();
        if inner
            .view
            .transfer
            .as_ref()
            .is_some_and(|t| t.state == State::Moving)
        {
            return Err("Wait for the current file to finish, or press Stop.".into());
        }
        let session = inner
            .session
            .as_ref()
            .filter(|_| inner.view.link == Link::Connected)
            .ok_or("Connect the two devices first.")?;
        session.send(job.clone());
        inner.job = Some(job);
        inner.view.transfer = None;
        inner.view.problem = None;
        Ok(())
    }

    pub fn stop_transfer(&self) {
        let mut inner = self.lock();
        if let (Some(session), Link::Connected) = (&inner.session, inner.view.link) {
            session.stop();
            return;
        }
        // Not connected: just forget it.
        if let Some(job) = inner.job.take() {
            job.stop();
        }
        if let Some(t) = &mut inner.view.transfer {
            t.state = State::Stopped;
            t.speed = 0;
        }
    }

    /// Ends everything: the connection, and on the computer the listening.
    pub async fn disconnect(&self) {
        let _changing = self.changing.lock().await;
        self.close_session().await;
        let mut inner = self.lock();
        if let Some(listener) = inner.listener.take() {
            listener.abort();
        }
        if let Some(job) = inner.job.take() {
            job.stop();
        }
        inner.window = None;
        inner.epoch += 1;
        inner.view = View::default();
        (self.platform.awake)(Power::Off);
    }

    async fn follow(self: Arc<Self>, generation: u64, mut events: UnboundedReceiver<Event>) {
        let mut track = Track::default();
        while let Some(event) = events.recv().await {
            let mut inner = self.lock();
            if inner.generation != generation {
                return;
            }
            if let Event::Disconnected(why) = event {
                self.dropped(&mut inner, why);
                return;
            }
            if let Some(power) = track.apply(&mut inner, &self.platform.folder, event) {
                (self.platform.awake)(power);
            }
        }
    }

    fn dropped(self: &Arc<Self>, inner: &mut Inner, why: Disconnect) {
        let computer = inner.listener.is_some();
        let retry =
            !computer && self.platform.redial.is_some() && !matches!(why, Disconnect::Protocol(_));
        inner.view.link = if computer {
            Link::Waiting
        } else if retry {
            Link::Reconnecting
        } else {
            Link::Lost
        };
        let mut moving = false;
        if let Some(t) = &mut inner.view.transfer {
            t.speed = 0;
            if t.state == State::Moving {
                moving = true;
                t.state = State::Failed;
                t.message = Some("Interrupted. It carries on from the same place once the two devices connect again.".into());
            }
        }
        inner.view.last_drop = Some(match &why {
            Disconnect::Lost(reason) => reason.clone(),
            Disconnect::Protocol(what) => what.clone(),
            Disconnect::Closed => "the link was closed here".into(),
        });
        inner.view.problem = Some(match why {
            Disconnect::Protocol(what) => format!(
                "The other device sent something unexpected ({what}). Check both have the same version of Boxcar."
            ),
            _ if computer => "The link to the phone dropped. The phone tries to reconnect by itself; keep them close.".into(),
            _ if retry => "The link dropped. Reconnecting.".into(),
            _ => "The link between the two devices dropped. Keep them close, then connect again on the phone (leave the code empty).".into(),
        });
        (self.platform.awake)(match (retry, moving) {
            (false, _) => Power::Off,
            (true, false) => Power::Linked,
            (true, true) => Power::Moving,
        });
        tokio::spawn(self.clone().add_note());
        if retry {
            tokio::spawn(self.clone().reconnect(inner.epoch));
        }
    }
}

/// What is needed to turn one connection's events into the view.
#[derive(Default)]
struct Track {
    manifest: Arc<Manifest>,
    began: Option<Instant>,
    /// Bytes already across before this connection moved anything.
    before: u64,
}

impl Track {
    /// Returns `Some` when the device should stay awake more or less.
    fn apply(&mut self, inner: &mut Inner, folder: &str, event: Event) -> Option<Power> {
        let view = &mut inner.view;
        match event {
            Event::Started {
                direction,
                manifest,
                already_done,
                ..
            } => {
                let total = manifest.files.iter().map(|f| f.size).sum();
                self.before = already_done
                    .iter()
                    .filter_map(|&id| manifest.files.get(id as usize))
                    .map(|f| f.size)
                    .sum();
                self.began = None;
                let first = manifest.files.first();
                let mut name = first
                    .and_then(|f| f.path.last())
                    .cloned()
                    .unwrap_or_default();
                if manifest.files.len() > 1 {
                    name = format!("{name} and {} more", manifest.files.len() - 1);
                }
                view.problem = None;
                view.transfer = Some(Transfer {
                    sending: direction == Direction::Sending,
                    name,
                    state: State::Moving,
                    done: self.before,
                    total,
                    speed: 0,
                    average: None,
                    seconds: None,
                    checked: already_done.len() as u32,
                    files: manifest.files.len() as u32,
                    message: None,
                });
                self.manifest = manifest;
                return Some(Power::Moving);
            }
            Event::FileStarted { offset, .. } => {
                if self.began.is_none() {
                    self.began = Some(Instant::now());
                    self.before += offset;
                }
            }
            Event::Progress(p) => {
                if let Some(t) = view.transfer.as_mut().filter(|t| t.state == State::Moving) {
                    t.done = p.bytes_done;
                    t.total = p.bytes_total;
                    t.speed = p.bytes_per_sec;
                }
            }
            Event::FileDone { saved_as, .. } => {
                if let Some(t) = &mut view.transfer {
                    t.checked += 1;
                    if let Some(saved) = saved_as {
                        t.message = Some(format!("Saved as {folder}/{saved}"));
                    }
                }
            }
            Event::FileFailed { id, reason } => {
                let name = self
                    .manifest
                    .files
                    .get(id as usize)
                    .and_then(|f| f.path.last())
                    .cloned()
                    .unwrap_or_default();
                if let Some(t) = &mut view.transfer {
                    t.message = Some(format!("\"{name}\" did not arrive: {reason}"));
                }
            }
            Event::Finished { summary, .. } => {
                inner.job = None;
                if let Some(t) = &mut view.transfer {
                    t.speed = 0;
                    t.state = if summary.stopped {
                        State::Stopped
                    } else if summary.files_failed > 0 || t.checked < t.files {
                        State::Failed
                    } else {
                        t.done = t.total;
                        State::Done
                    };
                    if let (State::Done, Some(began)) = (t.state, self.began) {
                        let seconds = began.elapsed().as_secs_f64();
                        t.seconds = Some(seconds);
                        let moved = t.total.saturating_sub(self.before);
                        t.average = (seconds > 0.0).then(|| (moved as f64 / seconds) as u64);
                    }
                }
                return Some(Power::Linked);
            }
            Event::Refused { why, .. } => {
                inner.job = None;
                view.problem = Some(refusal_problem(&why));
                return Some(Power::Linked);
            }
            Event::Connected
            | Event::Offer { .. }
            | Event::Removed { .. }
            | Event::Paused(_)
            | Event::Disconnected(_) => {}
        }
        None
    }
}

fn refusal_problem(why: &Refusal) -> String {
    match why {
        Refusal::NoSpace { needed, free } => format!(
            "Not enough space on the receiving device: it needs {:.1} GB and has {:.1} GB free.",
            *needed as f64 / 1e9,
            *free as f64 / 1e9
        ),
        Refusal::Declined => "The other device said no.".into(),
        Refusal::Busy => {
            "The other device is busy with another file. Try again in a moment.".into()
        }
        Refusal::Invalid(what) => format!("The other device would not take this file ({what})."),
        Refusal::Storage(what) => format!("The other device could not save the file ({what})."),
    }
}

fn pairing_problem(e: &boxcar_pairing::Error, phone: bool) -> String {
    use boxcar_pairing::Error as E;
    match (e, phone) {
        (E::WrongCode, true) => "That code did not match. Check the 6 digits on the computer.".into(),
        (E::WrongCode, false) => "A wrong code was typed on the phone. Try again with the code shown here.".into(),
        (E::PairingUnavailable, true) => "The computer is not accepting that code. Press \"New code\" on the computer and type the new one.".into(),
        (E::UnknownDevice | E::Refused, true) => "These two devices are not paired yet. Type the 6-digit code shown on the computer.".into(),
        (_, true) => format!("The phone reached the computer but they could not set up a safe connection ({e}). Try again."),
        (_, false) => format!("Something tried to connect and was turned away ({e}). Try again on the phone."),
    }
}
