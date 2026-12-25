//! Boxcar's app logic, between the screen and the link. See `README.md`.

use std::future::Future;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use boxcar_engine::{
    Config, Direction, Disconnect, Event, Job, Refusal, Session, SessionHandle, Sink, Source,
};
use boxcar_pairing::{PairingWindow, SecureStream, Store};
use serde::Serialize;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::task::JoinHandle;

mod history;
mod key;
mod trip;

use history::History;
pub use history::{openable, openable_on_phone, phone_types, Entry, Partner};
pub use key::phone_network;
pub use trip::{Arrival, ArrivedLot, Chosen, Kind, LotView, PieceView, Run, Side};
use trip::{Cargo, Trip};

/// What the platform provides.
pub struct Platform {
    /// The role this device has until it hosts or joins: a computer hosts
    /// ([`Side::Pc`]), a phone joins ([`Side::Phone`]).
    pub me: Side,
    /// What this device is.
    pub kind: DeviceKind,
    pub identity: Store,
    pub source: Arc<dyn Source>,
    pub sink: Arc<dyn Sink>,
    /// Where received files end up, for showing: "Download/Boxcar".
    pub folder: String,
    /// Where the settings are kept, if anywhere.
    pub settings: Option<PathBuf>,
    /// Where the list of what was sent and received is kept, if anywhere.
    pub history: Option<PathBuf>,
    /// Where a sent item is, to open it later. Gets the file that was picked
    /// and how many folders above it the item is. `None` if it cannot be opened
    /// again. Called off the screen's threads, so it may block.
    pub keep: Keep,
    /// How much the device has to stay awake. Must not block, nor call back
    /// into the screen.
    pub awake: Box<dyn Fn(Power) + Send + Sync>,
    /// Joining: a fresh socket to the host after a drop, joining its network
    /// again if need be. Not used while hosting, which only waits.
    pub redial: Option<Redial>,
    /// What the system knows about a drop that just happened. May block.
    pub note: Arc<dyn Fn() -> Option<String> + Send + Sync>,
}

pub type Keep = Arc<dyn Fn(&Path, usize) -> Option<String> + Send + Sync>;

pub type Redial =
    Box<dyn Fn() -> Pin<Box<dyn Future<Output = Result<TcpStream, String>> + Send>> + Send + Sync>;

/// What a device is, for names and pictures.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DeviceKind {
    Computer,
    Phone,
}

impl DeviceKind {
    /// From the name a device pairs under, which 0.1.1 sends too.
    fn from_paired(name: &str) -> Option<Self> {
        match name {
            "Computer" => Some(Self::Computer),
            "Phone" => Some(Self::Phone),
            _ => None,
        }
    }

    fn other(self) -> Self {
        match self {
            Self::Computer => Self::Phone,
            Self::Phone => Self::Computer,
        }
    }
}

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

/// The state of the connection itself.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
enum Conn {
    #[default]
    Off,
    /// Hosting, and waiting for the other device.
    Waiting,
    Connected,
    /// The joiner is trying to get the link back.
    Reconnecting,
    Lost,
}

/// What the screen's link sign shows.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Link {
    #[default]
    Off,
    On,
    Lost,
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

#[derive(Clone, Copy, Serialize)]
pub struct Sides<T> {
    pub pc: T,
    pub phone: T,
}

#[derive(Clone, Copy, Default, Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Ask on this device before receiving.
    pub ask: bool,
}

#[derive(Clone, Serialize)]
pub struct Pairing {
    pub code: String,
}

/// Something the other device wants to send, waiting for a yes.
#[derive(Clone, Serialize)]
pub struct Offer {
    pub files: usize,
    pub bytes: u64,
}

/// How a trip ended.
#[derive(Clone, Serialize)]
pub struct Outcome {
    pub title: String,
    pub detail: String,
}

/// Everything the screen shows: the `Snapshot` of `src/backend/types.ts`.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct View {
    pub me: Side,
    pub from: Side,
    pub run: Run,
    pub link: Link,
    pub names: Sides<&'static str>,
    /// What the device in each role is. Before the other one has connected, it
    /// is assumed to be the other kind.
    pub devices: Sides<DeviceKind>,
    /// On the other device's Wi-Fi network (joined, whether or not connected).
    pub joined: bool,
    pub lots: Vec<LotView>,
    /// Measured over the last few seconds; `None` when nothing is moving.
    pub speed: Option<u64>,
    /// Never measured, so always `None`: the screen then claims nothing.
    pub internet_bytes: Option<u64>,
    pub free: Sides<Option<u64>>,
    pub arrived: Vec<Arrival>,
    pub settings: Settings,
    pub band: Option<String>,
    pub problem: Option<String>,
    /// The code to type on the joining device. Host only.
    pub pairing: Option<Pairing>,
    pub network: Option<Network>,
    /// Why the link last dropped. Stays after it is back.
    pub last_drop: Option<String>,
    pub reconnecting: bool,
    pub offer: Option<Offer>,
    pub outcome: Option<Outcome>,
}

struct Inner {
    /// The role this device has now.
    me: Side,
    /// What the other device last said it is.
    peer: Option<DeviceKind>,
    joined: bool,
    conn: Conn,
    network: Option<Network>,
    problem: Option<String>,
    last_drop: Option<String>,
    session: Option<SessionHandle>,
    /// Counts connections, so that an old one cannot change anything.
    generation: u64,
    listener: Option<JoinHandle<()>>,
    window: Option<PairingWindow>,
    /// Picked here and not yet started.
    draft: Cargo,
    trip: Option<Trip>,
    lots_made: u64,
    history: History,
    arrived: Vec<Arrival>,
    offer: Option<(String, Offer)>,
    outcome: Option<Outcome>,
    settings: Settings,
    /// A job stopped while there was no link: sent once to tell the other side.
    closing: Option<Job>,
    /// A transfer stopped here while there was no link.
    refused: Option<String>,
    /// Changes when a connection is made or given up on purpose, which ends
    /// any reconnecting that is going on.
    epoch: u64,
}

impl Inner {
    fn new(me: Side, settings: Settings, history: History) -> Self {
        Self {
            me,
            peer: None,
            joined: false,
            conn: Conn::default(),
            network: None,
            problem: None,
            last_drop: None,
            session: None,
            generation: 0,
            listener: None,
            window: None,
            draft: Cargo::default(),
            trip: None,
            lots_made: 0,
            history,
            arrived: Vec::new(),
            offer: None,
            outcome: None,
            settings,
            closing: None,
            refused: None,
            epoch: 0,
        }
    }

    /// Takes on a role. Sides are roles, so what arrived earlier swaps with it.
    fn set_role(&mut self, me: Side) {
        if self.me != me {
            self.me = me;
            for arrival in &mut self.arrived {
                arrival.from = arrival.from.other();
            }
        }
    }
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
        let settings = platform
            .settings
            .as_ref()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let history = History::open(platform.history.clone());
        let inner = Inner::new(platform.me, settings, history);
        Arc::new(Self {
            platform,
            retries,
            inner: Mutex::new(inner),
            changing: tokio::sync::Mutex::default(),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn view(&self) -> View {
        let mut inner = self.lock();
        let me = inner.me;
        // A code that timed out is replaced; one used up by wrong guesses is not.
        let expired = inner.conn == Conn::Waiting
            && inner
                .window
                .as_ref()
                .is_some_and(|w| !w.is_open() && w.attempts_left() > 0);
        if expired {
            inner.window = Some(PairingWindow::new());
        }
        let trip = inner.trip.as_ref();
        let running = trip.is_some_and(Trip::running);
        let link = match inner.conn {
            Conn::Connected => Link::On,
            Conn::Reconnecting | Conn::Lost => Link::Lost,
            Conn::Waiting | Conn::Off if running => Link::Lost,
            Conn::Waiting | Conn::Off => Link::Off,
        };
        View {
            me,
            from: match trip {
                Some(t) if !t.sending => me.other(),
                _ => me,
            },
            run: trip.map_or(Run::Idle, |t| t.run),
            link,
            names: names(me, self.platform.kind, inner.peer),
            devices: sides(me, self.platform.kind, inner.peer),
            joined: inner.joined,
            lots: trip.map_or(&inner.draft, |t| &t.cargo).view(),
            speed: trip
                .filter(|t| link == Link::On && t.run == Run::Go && t.speed > 0)
                .map(|t| t.speed),
            internet_bytes: None,
            free: Sides {
                pc: None,
                phone: None,
            },
            arrived: inner.arrived.clone(),
            settings: inner.settings,
            band: inner.network.as_ref().and_then(|n| n.radio.clone()),
            problem: inner.problem.clone(),
            pairing: inner
                .window
                .as_ref()
                .filter(|w| w.is_open())
                .map(|w| Pairing {
                    code: w.code().to_owned(),
                }),
            network: inner.network.clone(),
            last_drop: inner.last_drop.clone(),
            reconnecting: inner.conn == Conn::Reconnecting,
            offer: inner.offer.as_ref().map(|o| o.1.clone()),
            outcome: inner.outcome.clone(),
        }
    }

    pub fn set_network(&self, network: Option<Network>) {
        self.lock().network = network;
    }

    /// The name of the network this computer has started, if it has.
    pub fn network_name(&self) -> Option<String> {
        self.lock().network.as_ref().map(|n| n.name.clone())
    }

    /// Whether this device is on the other one's Wi-Fi network.
    pub fn set_joined(&self, joined: bool) {
        self.lock().joined = joined;
    }

    pub fn is_joined(&self) -> bool {
        self.lock().joined
    }

    /// The system says the Wi-Fi link is gone: drop the connection now, without
    /// waiting for it to time out, and reconnect if joining.
    pub async fn link_down(self: &Arc<Self>, reason: &str) {
        let _changing = self.changing.lock().await;
        if self.lock().conn != Conn::Connected {
            return;
        }
        self.close_session().await;
        let mut inner = self.lock();
        self.dropped(&mut inner, Disconnect::Lost(reason.to_owned()));
    }

    pub fn set_problem(&self, problem: Option<String>) {
        self.lock().problem = problem;
    }

    pub fn new_code(&self) {
        let mut inner = self.lock();
        inner.window = Some(PairingWindow::new());
        inner.problem = None;
    }

    pub fn set_ask(&self, ask: bool) {
        let mut inner = self.lock();
        inner.settings.ask = ask;
        if let (Some(path), Ok(bytes)) =
            (&self.platform.settings, serde_json::to_vec(&inner.settings))
        {
            if std::fs::write(path, bytes).is_err() {
                inner.problem = Some("The setting could not be saved.".into());
            }
        }
    }

    /// Whether a trip is under way or paused, when nothing can be added.
    pub fn trip_running(&self) -> bool {
        self.lock().trip.as_ref().is_some_and(Trip::running)
    }

    /// Puts files and folders on the train.
    pub fn add(&self, picks: Vec<Chosen>) -> Result<(), String> {
        if picks.is_empty() {
            return Ok(());
        }
        let mut inner = self.lock();
        let inner = &mut *inner;
        if inner.trip.as_ref().is_some_and(Trip::running) {
            return Err("Wait for this trip to finish, or stop it, before adding more.".into());
        }
        inner.draft.add(picks, &mut inner.lots_made)?;
        inner.trip = None;
        inner.outcome = None;
        inner.problem = None;
        Ok(())
    }

    /// Sends what is on the train, or carries on after a pause.
    pub fn start(&self) -> Result<(), String> {
        let mut inner = self.lock();
        let inner = &mut *inner;
        let session = inner
            .session
            .as_ref()
            .filter(|_| inner.conn == Conn::Connected);
        if let Some(t) = inner.trip.as_mut().filter(|t| t.running()) {
            match (&t.job, session) {
                (Some(job), session) => {
                    job.resume();
                    if let (true, Some(session)) = (t.stalled, session) {
                        session.send(job.clone());
                        t.stalled = false;
                    }
                }
                (None, Some(session)) => session.resume(),
                (None, None) => return Err("Connect the two devices first.".into()),
            }
            t.run = Run::Go;
            inner.problem = None;
            return Ok(());
        }
        if inner.draft.is_empty() {
            return Err("Add some files first.".into());
        }
        let session = session.ok_or("Connect the two devices first.")?;
        let mut cargo = inner.draft.clone();
        let job = cargo.job()?;
        let mut trip = Trip::new(true, cargo, job.id().to_owned());
        session.send(job.clone());
        trip.job = Some(job);
        inner.trip = Some(trip);
        inner.draft = Cargo::default();
        inner.outcome = None;
        inner.problem = None;
        Ok(())
    }

    pub fn pause(&self) -> Result<(), String> {
        let mut inner = self.lock();
        let inner = &mut *inner;
        let Some(t) = inner.trip.as_mut().filter(|t| t.running()) else {
            return Ok(());
        };
        match (&t.job, inner.conn, &inner.session) {
            (Some(job), ..) => job.pause(),
            (None, Conn::Connected, Some(session)) => session.pause(),
            _ => return Err("Not connected: there is nothing to pause.".into()),
        }
        t.run = Run::Pause;
        t.speed = 0;
        Ok(())
    }

    /// Ends the trip: what arrived stays, the rest is let go.
    pub fn stop(self: &Arc<Self>) {
        let mut inner = self.lock();
        let inner = &mut *inner;
        let Some(t) = inner.trip.as_mut().filter(|t| t.running()) else {
            return;
        };
        let session = inner
            .session
            .as_ref()
            .filter(|_| inner.conn == Conn::Connected);
        match &t.job {
            Some(job) => {
                job.stop();
                match session {
                    // The connection has the job: the end comes back as an event.
                    Some(_) if !t.stalled => return,
                    Some(session) => session.send(job.clone()),
                    None => inner.closing = Some(job.clone()),
                }
            }
            None => match session {
                Some(session) if t.live && !t.stalled => {
                    session.stop();
                    return;
                }
                _ => inner.refused = Some(t.transfer.clone()),
            },
        }
        self.finished(inner, true);
    }

    /// Takes waiting pieces off.
    pub fn remove(&self, pieces: &[String]) {
        let mut inner = self.lock();
        let inner = &mut *inner;
        match inner.trip.as_mut() {
            Some(t) if t.running() && t.sending => {
                let files = t.cargo.remove(pieces);
                if let Some(job) = &t.job {
                    job.remove(&files);
                }
            }
            Some(_) => {}
            None => {
                inner.draft.remove(pieces);
                if inner.draft.is_empty() {
                    inner.draft = Cargo::default();
                }
            }
        }
    }

    /// Sends this lot next.
    pub fn first(&self, lot: &str) {
        let mut inner = self.lock();
        let inner = &mut *inner;
        match inner.trip.as_mut() {
            Some(t) if t.running() && t.sending => {
                if let (Some(index), Some(job)) = (t.cargo.first(lot), &t.job) {
                    job.send_first(index);
                }
            }
            Some(_) => {}
            None => {
                inner.draft.first(lot);
            }
        }
    }

    /// Clears a finished trip away.
    pub fn clear(&self) {
        let mut inner = self.lock();
        if inner.trip.as_ref().is_some_and(|t| !t.running()) {
            inner.trip = None;
            inner.outcome = None;
        }
    }

    /// The answer to an offer.
    pub fn answer(&self, yes: bool) {
        let mut inner = self.lock();
        if let (Some(_), Some(session)) = (inner.offer.take(), &inner.session) {
            if yes {
                session.accept();
            } else {
                session.decline();
            }
        }
    }

    /// What was sent and received, newest first.
    pub fn shelf(&self) -> Vec<Entry> {
        self.lock().history.list().to_vec()
    }

    pub fn shelf_entry(&self, id: u64) -> Option<Entry> {
        self.lock().history.get(id).cloned()
    }

    /// Takes an entry off the list; the file stays.
    pub fn shelf_remove(&self, id: u64) {
        let mut inner = self.lock();
        inner.history.remove(id);
        save_history(&mut inner);
    }

    /// Puts what has arrived, and passed its check, on the shelf.
    fn remember(self: &Arc<Self>, inner: &mut Inner, trip: &Trip) {
        let with = inner.peer.unwrap_or(self.platform.kind.other());
        let (entries, keys) = trip::shelved(trip, with);
        if entries.is_empty() {
            return;
        }
        let ids = inner.history.put(entries);
        save_history(inner);
        if !trip.sending {
            return;
        }
        // Finding where a sent item is may call into the system, which must
        // not be waited for here.
        let screen = self.clone();
        std::thread::spawn(move || {
            for (id, (key, up)) in ids.into_iter().zip(keys) {
                if let Some(at) = (screen.platform.keep)(&key, up) {
                    screen.lock().history.place(id, Some(at));
                }
            }
            save_history(&mut screen.lock());
        });
    }

    /// Ends the trip on screen. Everything it moved is already stored.
    fn finished(self: &Arc<Self>, inner: &mut Inner, stopped: bool) {
        let Some(mut t) = inner.trip.take() else {
            return;
        };
        inner.offer = None;
        let done = t.cargo.files.iter().filter(|f| f.done).count();
        let failed = t.cargo.files.iter().filter(|f| f.failed).count();
        let bytes: u64 = t
            .cargo
            .files
            .iter()
            .filter(|f| f.done)
            .map(|f| f.size)
            .sum();
        t.cargo.keep_arrived();
        self.remember(inner, &t);
        t.run = Run::Done;
        t.job = None;
        t.speed = 0;
        let from = if t.sending {
            inner.me
        } else {
            inner.me.other()
        };
        let files = |n: usize| {
            if n == 1 {
                "1 file".to_owned()
            } else {
                format!("{n} files")
            }
        };
        let why = t.trouble.clone().unwrap_or_default();
        let Some(arrival) = t.cargo.arrival(from) else {
            inner.problem = Some(if failed > 0 {
                why
            } else if stopped {
                "Stopped. Nothing had arrived.".into()
            } else {
                "Nothing was sent.".into()
            });
            return;
        };
        inner.arrived.insert(0, arrival);
        inner.arrived.truncate(50);
        let title = if failed > 0 {
            format!("{done} arrived, {failed} did not")
        } else if stopped {
            format!("Stopped: {done} arrived")
        } else {
            format!("All {done} arrived")
        };
        let mut detail = vec![format!(
            "Check passed: {} identical to the original.",
            if done == 1 {
                "the file that arrived is".to_owned()
            } else {
                format!("the {} that arrived are", files(done))
            }
        )];
        if let (Some(began), false) = (t.began, stopped) {
            let seconds = began.elapsed().as_secs_f64();
            let moved = bytes.saturating_sub(t.before);
            if seconds > 0.0 && moved > 0 {
                detail.push(format!(
                    "Took {seconds:.1} seconds, {:.1} MB/s overall (including checking and saving).",
                    moved as f64 / seconds / 1e6
                ));
            }
        }
        if !t.sending {
            detail.push(match (&t.saved, done) {
                (Some(saved), 1) => format!("Saved as {}/{saved}.", self.platform.folder),
                _ => format!("Saved in {}.", self.platform.folder),
            });
        }
        if failed > 0 {
            detail.push(why);
        }
        inner.problem = None;
        inner.outcome = Some(Outcome {
            title,
            detail: detail.join(" "),
        });
        inner.trip = Some(t);
    }

    /// Host: waits for the other device on `address`, which must be this
    /// device's address on the direct link and nothing wider.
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
        inner.set_role(Side::Pc);
        inner.window = Some(PairingWindow::new());
        inner.conn = Conn::Waiting;
        inner.problem = None;
        (self.platform.awake)(Power::Linked);
        Ok(local)
    }

    async fn incoming(self: Arc<Self>, socket: TcpStream) {
        let _ = socket.set_nodelay(true);
        let window = self.lock().window.clone();
        match boxcar_pairing::accept(socket, &self.platform.identity, window.as_ref()).await {
            Ok(accepted) => {
                if accepted.newly_paired {
                    self.lock().window = None;
                }
                self.take(accepted.stream).await;
            }
            Err(e) => {
                let mut inner = self.lock();
                if inner.conn != Conn::Connected {
                    inner.problem = Some(pairing_problem(&e, false));
                }
            }
        }
    }

    /// Joiner: pairs with `code`, or connects again if `code` is empty. The
    /// socket is already connected to the host.
    pub async fn connect(self: &Arc<Self>, socket: TcpStream, code: &str) -> Result<(), String> {
        let _ = socket.set_nodelay(true);
        let identity = &self.platform.identity;
        let stream = if code.trim().is_empty() {
            boxcar_pairing::connect(socket, identity).await
        } else {
            boxcar_pairing::pair(socket, identity, code).await
        }
        .map_err(|e| pairing_problem(&e, true))?;
        self.lock().set_role(Side::Phone);
        self.take(stream).await;
        Ok(())
    }

    async fn take(self: &Arc<Self>, stream: SecureStream<TcpStream>) {
        let _changing = self.changing.lock().await;
        self.take_locked(stream).await;
    }

    /// `take`, with `changing` already held.
    async fn take_locked(self: &Arc<Self>, stream: SecureStream<TcpStream>) {
        self.close_session().await;
        let peer = DeviceKind::from_paired(&stream.peer().name);
        let config = Config {
            idle: IDLE,
            // Offers are answered here, so that the setting can change.
            ask: true,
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
            let inner = &mut *inner;
            if let Some(job) = inner.closing.take() {
                session.send(job);
            } else if let Some(t) = inner.trip.as_mut().filter(|t| t.running()) {
                if let (Some(job), false) = (&t.job, t.stalled) {
                    session.send(job.clone());
                }
            }
            inner.peer = peer;
            inner.session = Some(session);
            inner.epoch += 1;
            inner.conn = Conn::Connected;
            inner.problem = None;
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
            inner.offer = None;
            if let Some(t) = &mut inner.trip {
                t.live = false;
            }
            inner.session.take()
        };
        if let Some(old) = old {
            old.close().await;
        }
    }

    /// Joiner: tries to get the link back until it works, the tries run out, or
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
                    inner.problem = Some(format!(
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
                        let _changing = self.changing.lock().await;
                        if self.lock().epoch == epoch {
                            self.take_locked(stream).await;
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
            inner.conn = Conn::Lost;
            inner.problem = Some(format!(
                "Could not reconnect. {last} Check the network is still started on the other device, then connect again (leave the code empty)."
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
        if let Some(reason) = &mut self.lock().last_drop {
            reason.push_str(". ");
            reason.push_str(&note);
        }
    }

    /// Ends everything: the connection, and on the host the listening.
    /// What is on the train and not yet started stays.
    pub async fn disconnect(self: &Arc<Self>) {
        let _changing = self.changing.lock().await;
        self.close_session().await;
        let mut inner = self.lock();
        if let Some(listener) = inner.listener.take() {
            listener.abort();
        }
        if let Some(t) = inner.trip.as_ref().filter(|t| t.running()) {
            if let Some(job) = &t.job {
                job.stop();
            }
            self.finished(&mut inner, true);
        }
        inner.conn = Conn::Off;
        inner.joined = false;
        inner.network = None;
        inner.window = None;
        inner.problem = None;
        inner.last_drop = None;
        inner.closing = None;
        inner.epoch += 1;
        (self.platform.awake)(Power::Off);
    }

    async fn follow(self: Arc<Self>, generation: u64, mut events: UnboundedReceiver<Event>) {
        while let Some(event) = events.recv().await {
            let mut inner = self.lock();
            if inner.generation != generation {
                return;
            }
            if let Event::Disconnected(why) = event {
                self.dropped(&mut inner, why);
                return;
            }
            if let Some(power) = self.apply(&mut inner, event) {
                (self.platform.awake)(power);
            }
        }
    }

    /// Returns `Some` when the device should stay awake more or less.
    fn apply(self: &Arc<Self>, inner: &mut Inner, event: Event) -> Option<Power> {
        // The trip the event is about, if it names one that is on screen.
        let ours = |inner: &Inner, id: &str| inner.trip.as_ref().is_some_and(|t| t.transfer == id);
        match event {
            Event::Offer {
                transfer,
                manifest,
                skipped,
            } => {
                let session = inner.session.as_ref()?;
                if inner.refused.as_ref() == Some(&transfer) {
                    session.accept();
                    session.stop();
                } else if !inner.settings.ask || ours(inner, &transfer) {
                    session.accept();
                } else {
                    let wanted = || {
                        manifest
                            .files
                            .iter()
                            .enumerate()
                            .filter(|(i, _)| !skipped.contains(&(*i as u32)))
                    };
                    let offer = Offer {
                        files: wanted().count(),
                        bytes: wanted().map(|(_, f)| f.size).sum(),
                    };
                    inner.offer = Some((transfer, offer));
                }
            }
            Event::Started {
                transfer,
                direction,
                manifest,
                already_done,
            } => {
                inner.offer = None;
                if inner.refused.as_ref() == Some(&transfer) {
                    return None;
                }
                if direction == Direction::Receiving {
                    // Carried on after a drop: the train on screen is this one.
                    if !ours(inner, &transfer) || !inner.trip.as_ref().is_some_and(Trip::running) {
                        // Both sent at once and the other one goes first: ours
                        // goes back to waiting.
                        if let Some(old) = inner.trip.take().filter(|t| t.sending && t.running()) {
                            if let Some(job) = old.job {
                                job.stop();
                            }
                            inner.draft = old.cargo;
                        }
                        let cargo = Cargo::received(&manifest, &mut inner.lots_made);
                        inner.trip = Some(Trip::new(false, cargo, transfer));
                        inner.outcome = None;
                    }
                } else if !ours(inner, &transfer) {
                    return None;
                }
                let t = inner.trip.as_mut()?;
                t.live = true;
                t.current = None;
                t.began = None;
                for &id in &already_done {
                    if let Some(f) = t.cargo.files.get_mut(id as usize) {
                        f.done = true;
                        f.gone = false;
                    }
                }
                t.before = t
                    .cargo
                    .files
                    .iter()
                    .filter(|f| f.done)
                    .map(|f| f.size)
                    .sum();
                match &t.job {
                    // Tell the other side again: a new connection does not know.
                    Some(job) if job.is_paused() => {
                        job.resume();
                        job.pause();
                    }
                    _ => t.run = Run::Go,
                }
                inner.problem = None;
                return Some(Power::Moving);
            }
            Event::FileStarted { id, offset } => {
                let t = inner.trip.as_mut()?;
                if let Some(last) = t.current.replace(id) {
                    if let Some(f) = t.cargo.files.get_mut(last as usize) {
                        f.sent = f.size;
                    }
                }
                if t.began.is_none() {
                    t.began = Some(Instant::now());
                    t.before += offset;
                }
                if let Some(f) = t.cargo.files.get_mut(id as usize) {
                    f.sent = offset;
                }
            }
            Event::Progress(p) => {
                let t = inner.trip.as_mut().filter(|t| t.live && t.running())?;
                t.speed = p.bytes_per_sec;
                if let Some((id, at)) = p.current {
                    if let Some(f) = t.cargo.files.get_mut(id as usize) {
                        f.sent = at;
                    }
                }
            }
            Event::FileDone { id, saved_as } => {
                let t = inner.trip.as_mut().filter(|t| t.live)?;
                if let Some(f) = t.cargo.files.get_mut(id as usize) {
                    f.done = true;
                }
                if let Some(saved) = saved_as {
                    if let Some(f) = t.cargo.files.get_mut(id as usize) {
                        f.saved = Some(saved.clone());
                    }
                    t.saved = Some(saved);
                }
            }
            Event::FileFailed { id, reason } => {
                let t = inner.trip.as_mut().filter(|t| t.live)?;
                let f = t.cargo.files.get_mut(id as usize)?;
                f.failed = true;
                f.gone = true;
                t.trouble = Some(format!("\"{}\" did not arrive: {reason}", f.pick.name));
            }
            Event::Removed { ids } => {
                let t = inner.trip.as_mut().filter(|t| t.live)?;
                for id in ids {
                    if let Some(f) = t.cargo.files.get_mut(id as usize) {
                        f.gone = true;
                    }
                }
            }
            Event::Paused(paused) => {
                let t = inner.trip.as_mut().filter(|t| t.live && t.running())?;
                t.run = if paused { Run::Pause } else { Run::Go };
                t.speed = 0;
            }
            Event::Finished { transfer, summary } => {
                inner.offer = None;
                if inner.refused.as_ref() == Some(&transfer) {
                    inner.refused = None;
                }
                if !ours(inner, &transfer) || !inner.trip.as_ref().is_some_and(Trip::running) {
                    return None;
                }
                self.finished(inner, summary.stopped);
                return Some(Power::Linked);
            }
            Event::Refused { transfer, why } => {
                inner.offer = None;
                let t = inner.trip.as_mut().filter(|t| t.transfer == transfer);
                let sending = t.as_ref().map(|t| t.sending);
                // Saying no to an offer also comes back as a refusal.
                if sending.is_none() && why == Refusal::Declined {
                    return None;
                }
                let problem = refusal_problem(&why, sending == Some(true));
                match t {
                    Some(t) if t.running() => {
                        t.speed = 0;
                        if why == Refusal::Declined && t.sending {
                            // Back on the train, to change or try again.
                            let t = inner.trip.take()?;
                            if let Some(job) = t.job {
                                job.stop();
                            }
                            inner.draft = t.cargo;
                        } else {
                            t.run = Run::Pause;
                            t.stalled = true;
                        }
                    }
                    _ => {}
                }
                inner.problem = Some(problem);
                return Some(Power::Linked);
            }
            Event::Connected | Event::Disconnected(_) => {}
        }
        None
    }

    fn dropped(self: &Arc<Self>, inner: &mut Inner, why: Disconnect) {
        // What got across is on the shelf even if the trip is never taken up again.
        if let Some(t) = inner.trip.take() {
            self.remember(inner, &t);
            inner.trip = Some(t);
        }
        let hosting = inner.listener.is_some();
        let retry =
            !hosting && self.platform.redial.is_some() && !matches!(why, Disconnect::Protocol(_));
        inner.conn = if hosting {
            Conn::Waiting
        } else if retry {
            Conn::Reconnecting
        } else {
            Conn::Lost
        };
        inner.offer = None;
        let mut moving = false;
        if let Some(t) = &mut inner.trip {
            t.speed = 0;
            t.live = false;
            moving = t.run == Run::Go;
        }
        inner.last_drop = Some(match &why {
            Disconnect::Lost(reason) => reason.clone(),
            Disconnect::Protocol(what) => what.clone(),
            Disconnect::Closed => "the link was closed here".into(),
        });
        inner.problem = Some(match why {
            Disconnect::Protocol(what) => format!(
                "The other device sent something unexpected ({what}). Check both have the same version of Boxcar."
            ),
            _ if hosting => "The link dropped. The other device tries to reconnect by itself; keep them close.".into(),
            _ if retry => "The link dropped. Reconnecting.".into(),
            _ => "The link between the two devices dropped. Keep them close, then join again (leave the code empty).".into(),
        });
        // A host stays awake: its network has to outlive the screen going off.
        (self.platform.awake)(match (retry || hosting, moving) {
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

fn refusal_problem(why: &Refusal, sending: bool) -> String {
    let receiver = if sending {
        "the other device"
    } else {
        "this device"
    };
    match why {
        Refusal::NoSpace { needed, free } => format!(
            "Not enough space on {receiver}: it needs {:.1} GB and has {:.1} GB free. Make room or take something off, then pull the lever.",
            *needed as f64 / 1e9,
            *free as f64 / 1e9
        ),
        Refusal::Declined => "The other device said no.".into(),
        Refusal::Busy => {
            "The other device is busy sending. Try again in a moment.".into()
        }
        Refusal::Invalid(what) => format!("The other device would not take these files ({what})."),
        Refusal::Storage(what) => format!("The files could not be saved on {receiver} ({what})."),
    }
}

fn pairing_problem(e: &boxcar_pairing::Error, joiner: bool) -> String {
    use boxcar_pairing::Error as E;
    match (e, joiner) {
        (E::WrongCode, true) => "That code did not match. Check the 6 digits on the other device.".into(),
        (E::WrongCode, false) => "A wrong code was typed on the other device. Try again with the code shown here.".into(),
        (E::PairingUnavailable, true) => "The other device is not accepting that code. Press \"New code\" there and type the new one.".into(),
        (E::UnknownDevice | E::Refused, true) => "These two devices are not paired yet. Type the 6-digit code shown on the other device.".into(),
        (_, true) => format!("The other device was reached but a safe connection could not be set up ({e}). Try again."),
        (_, false) => format!("Something tried to connect and was turned away ({e}). Try again on the other device."),
    }
}

/// What each role is, `mine` being this device's.
fn sides(me: Side, mine: DeviceKind, peer: Option<DeviceKind>) -> Sides<DeviceKind> {
    let theirs = peer.unwrap_or(mine.other());
    match me {
        Side::Pc => Sides {
            pc: mine,
            phone: theirs,
        },
        Side::Phone => Sides {
            pc: theirs,
            phone: mine,
        },
    }
}

/// "Laptop" and "Phone", or "This phone" and "Other phone" when both are alike.
fn names(me: Side, mine: DeviceKind, peer: Option<DeviceKind>) -> Sides<&'static str> {
    let kinds = sides(me, mine, peer);
    let same = kinds.pc == kinds.phone;
    let name = |side: Side, kind: DeviceKind| match (kind, same, side == me) {
        (DeviceKind::Computer, false, _) => "Laptop",
        (DeviceKind::Computer, true, true) => "This laptop",
        (DeviceKind::Computer, true, false) => "Other laptop",
        (DeviceKind::Phone, false, _) => "Phone",
        (DeviceKind::Phone, true, true) => "This phone",
        (DeviceKind::Phone, true, false) => "Other phone",
    };
    Sides {
        pc: name(Side::Pc, kinds.pc),
        phone: name(Side::Phone, kinds.phone),
    }
}

fn save_history(inner: &mut Inner) {
    if inner.history.save().is_err() {
        inner.problem = Some("The shelf could not be saved.".into());
    }
}
