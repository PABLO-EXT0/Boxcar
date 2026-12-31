//! The computer's half: it makes a Wi-Fi network and waits, or joins the
//! other device's.

use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use boxcar_engine::StdStore;
use boxcar_hotspot::join::{Joined, Joiner};
use boxcar_hotspot::Hotspot;
use boxcar_pairing::{Store, DEFAULT_PORT};
use boxcar_screen::{DeviceKind, Entry, Network, Partner, Platform, Redial, Screen, Side};
use tauri::{AppHandle, Manager, Wry};
use tauri_plugin_dialog::{DialogExt, FileDialogBuilder};
use tauri_plugin_files::{FilesExt, Picked};
use tokio::net::{TcpSocket, TcpStream};

use crate::bridge::{add_picked, Details, Device, Handed, Status, Task};
use crate::{neighbours, reveal};

/// The join to another device's network, shared with the redial.
#[derive(Default)]
struct Link {
    joiner: Joiner,
    /// The name and password last joined with, and where that led. Kept in
    /// memory only.
    last: Mutex<Option<Last>>,
    /// Whether the thread watching for a lost network runs.
    watched: AtomicBool,
    /// False once the person has left, so that a reconnect already under way
    /// does not join again behind their back.
    wanted: AtomicBool,
}

#[derive(Clone)]
struct Last {
    name: String,
    password: String,
    at: Option<Joined>,
}

impl Link {
    fn last(&self) -> MutexGuard<'_, Option<Last>> {
        self.last.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Joins, unless already on that very network.
    async fn join(self: &Arc<Self>, name: String, password: String) -> Result<Joined, String> {
        let link = self.clone();
        tauri::async_runtime::spawn_blocking(move || {
            if let Some(Last {
                name: n,
                password: p,
                at: Some(at),
            }) = link.last().clone()
            {
                if n == name && p == password && link.joiner.is_joined() {
                    return Ok(at);
                }
            }
            *link.last() = Some(Last {
                name: name.clone(),
                password: password.clone(),
                at: None,
            });
            let at = link
                .joiner
                .join(&name, &password)
                .map_err(|e| sentence(&e.to_string()))?;
            if !link.wanted.load(Ordering::SeqCst) {
                link.joiner.leave();
                return Err("Joining was called off.".into());
            }
            *link.last() = Some(Last {
                name,
                password,
                at: Some(at),
            });
            Ok(at)
        })
        .await
        .map_err(|e| e.to_string())?
    }

    async fn leave(self: &Arc<Self>) {
        self.wanted.store(false, Ordering::SeqCst);
        let link = self.clone();
        let _ = tauri::async_runtime::spawn_blocking(move || link.joiner.leave()).await;
    }
}

/// A socket to the host, from this computer's address on its network.
async fn reach(at: Joined) -> Result<TcpStream, String> {
    let mut last = String::new();
    for _ in 0..5 {
        let socket = TcpSocket::new_v4().map_err(|e| e.to_string())?;
        socket
            .bind(SocketAddr::from((at.local, 0)))
            .map_err(|e| format!("The link was lost ({e}). Join again."))?;
        let to = SocketAddr::from((at.host, DEFAULT_PORT));
        match tokio::time::timeout(Duration::from_secs(3), socket.connect(to)).await {
            Ok(Ok(stream)) => return Ok(stream),
            Ok(Err(e)) => last = e.to_string(),
            Err(_) => last = "no answer".into(),
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    Err(format!(
        "Joined the network but could not reach Boxcar on the other device ({last})."
    ))
}

/// Files given to Boxcar as arguments, until the screen takes them.
#[derive(Default)]
pub struct Inbox(Mutex<Vec<PathBuf>>);

/// Notes the files among a start's arguments, and brings the window forward.
pub fn handed(app: &AppHandle, args: impl Iterator<Item = PathBuf>, cwd: &Path) {
    let files = neighbours::files_in(args, cwd);
    if let Some(inbox) = app.try_state::<Inbox>() {
        inbox
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend(files);
    }
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

pub struct Computer {
    app: AppHandle,
    downloads: PathBuf,
    link: Arc<Link>,
}

pub fn platform(app: &AppHandle) -> Result<(Platform, Computer), Box<dyn std::error::Error>> {
    let downloads = app.path().download_dir()?.join("Boxcar");
    let store = Arc::new(StdStore::new(downloads.clone()));
    let data = app.path().app_data_dir()?;
    let link = Arc::new(Link::default());
    app.manage(link.clone());
    app.manage(Inbox::default());
    if let Ok(dir) = app.path().data_dir() {
        // Lets the other apps find Boxcar to hand it files.
        neighbours::announce(&dir);
    }
    let cwd = std::env::current_dir().unwrap_or_default();
    handed(app, std::env::args_os().skip(1).map(PathBuf::from), &cwd);
    // A crash may have left a join behind.
    tauri::async_runtime::spawn_blocking(boxcar_hotspot::join::cleanup_stale);
    let device = Computer {
        app: app.clone(),
        downloads: downloads.clone(),
        link: link.clone(),
    };
    let platform = Platform {
        me: Side::Pc,
        kind: DeviceKind::Computer,
        settings: Some(data.join("settings.json")),
        history: Some(data.join("history.json")),
        keep: Arc::new(|key, up| key.ancestors().nth(up)?.to_str().map(str::to_owned)),
        identity: Store::open(data.join("identity.json"), "Computer")?,
        source: store.clone(),
        sink: store,
        folder: downloads.display().to_string(),
        awake: Box::new(|_| {}),
        redial: Some(redial(link)),
        note: Arc::new(|| None),
    };
    Ok((platform, device))
}

fn redial(link: Arc<Link>) -> Redial {
    Box::new(move || {
        let link = link.clone();
        Box::pin(async move {
            let last = link.last().clone().ok_or("Join again by hand.")?;
            let at = link.join(last.name, last.password).await?;
            reach(at).await
        })
    })
}

/// Joins the other device's network, then pairs (with a code) or connects
/// again (without).
async fn join_network(
    link: Arc<Link>,
    screen: Arc<Screen>,
    details: Option<Details>,
) -> Result<(), String> {
    if screen.network_name().is_some() {
        screen.disconnect().await;
        stop_network().await?;
    }
    let (name, password, code) = match details {
        Some(d) => (
            d.name.trim().to_owned(),
            d.password.chars().filter(|c| !c.is_whitespace()).collect(),
            d.code,
        ),
        None => {
            let last = link
                .last()
                .clone()
                .ok_or("Type the key shown on the other device.")?;
            (last.name, last.password, String::new())
        }
    };
    link.wanted.store(true, Ordering::SeqCst);
    screen.set_joined(true);
    watch_link(link.clone(), screen.clone());
    let socket = match link.join(name, password).await {
        Ok(at) => reach(at).await,
        Err(e) => Err(e),
    };
    match socket {
        // The network stays joined if only the pairing fails, so that another
        // code can be tried at once.
        Ok(socket) => screen.connect(socket, &code).await,
        Err(e) => {
            link.leave().await;
            screen.set_joined(false);
            Err(e)
        }
    }
}

/// Tells the screen if the joined network goes away, so that it need not wait
/// for the connection to time out.
fn watch_link(link: Arc<Link>, screen: Arc<Screen>) {
    if link.watched.swap(true, Ordering::SeqCst) {
        return;
    }
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            if link.joiner.lost() {
                screen.link_down("the Wi-Fi network went away").await;
            }
        }
    });
}

/// Leaves a joined network and stops a hosted one, as the app closes.
pub fn closing(app: &AppHandle) {
    let link = app.state::<Arc<Link>>();
    // A join that finishes before the process ends leaves by itself. One cut
    // off by the exit is cleaned up at the next start (`cleanup_stale`).
    link.wanted.store(false, Ordering::SeqCst);
    link.joiner.try_leave();
    let _ = Hotspot.stop();
}

/// Starts the Wi-Fi network and waits for the other device on it.
async fn start_network(link: Arc<Link>, screen: Arc<Screen>) -> Result<(), String> {
    if screen.network_name().is_some() {
        return Ok(());
    }
    if screen.is_joined() {
        screen.disconnect().await;
        link.leave().await;
    }
    let network = tauri::async_runtime::spawn_blocking(|| Hotspot.start())
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| sentence(&e.to_string()))?;
    screen.set_network(Some(Network {
        name: network.credentials.ssid.clone(),
        password: network.credentials.passphrase.clone(),
        radio: network.radio.map(|r| r.describe()),
        warning: network.radio.and_then(|r| r.warning()).map(str::to_owned),
    }));
    // Never every address: only devices on this network may knock.
    if network.address == Ipv4Addr::UNSPECIFIED {
        stop_network().await?;
        screen.set_network(None);
        return Err("The network has no address.".into());
    }
    let address = SocketAddr::from((network.address, DEFAULT_PORT));
    if let Err(e) = screen.listen(address).await {
        stop_network().await?;
        screen.set_network(None);
        return Err(e);
    }
    watch_network(screen, network.credentials.ssid);
    Ok(())
}

/// Tells the screen if the network goes down by itself. Ends once the screen no
/// longer shows this network.
fn watch_network(screen: Arc<Screen>, name: String) {
    tauri::async_runtime::spawn(async move {
        while screen.network_name().as_ref() == Some(&name) {
            if Hotspot.lost() {
                screen.disconnect().await;
                screen.set_problem(Some(
                    "The Wi-Fi network went down (the computer slept, Wi-Fi was switched off or another network was chosen). Start it again.".into(),
                ));
                break;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    });
}

fn sentence(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => format!("{}{}.", first.to_uppercase(), chars.as_str()),
        None => String::new(),
    }
}

async fn stop_network() -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(|| Hotspot.stop())
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| sentence(&e.to_string()))
}

impl Device for Computer {
    fn pick(&self, folders: bool) -> Result<Picked, String> {
        choose(&self.app, self.app.dialog().file(), folders)
    }

    fn pick_in(&self, folders: bool, folder: &Path) -> Result<Picked, String> {
        let dialog = self.app.dialog().file().set_directory(folder);
        choose(&self.app, dialog, folders)
    }

    fn host(&self, screen: Arc<Screen>) -> Task {
        Box::pin(start_network(self.link.clone(), screen))
    }

    fn join(&self, screen: Arc<Screen>, details: Option<Details>) -> Task {
        Box::pin(join_network(self.link.clone(), screen, details))
    }

    fn disconnect(&self, screen: Arc<Screen>) -> Task {
        let link = self.link.clone();
        Box::pin(async move {
            screen.disconnect().await;
            link.leave().await;
            stop_network().await
        })
    }

    fn status(&self, entries: &[Entry]) -> Vec<Status> {
        entries
            .iter()
            .map(|e| reveal::status(&self.downloads, e))
            .collect()
    }

    fn open(&self, entry: &Entry) -> Result<(), String> {
        reveal::open(&self.downloads, entry)
    }

    fn show(&self, entry: &Entry) -> Result<(), String> {
        reveal::show(&self.downloads, entry)
    }

    fn take_shared(&self) -> Picked {
        let paths = std::mem::take(
            &mut *self
                .app
                .state::<Inbox>()
                .0
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        if paths.is_empty() {
            return Picked::default();
        }
        let count = paths.len() as u32;
        list(&self.app, &paths).unwrap_or(Picked {
            files: Vec::new(),
            skipped: count,
        })
    }

    fn hand_to(&self, entries: &[Entry], partner: Partner) -> Result<Handed, String> {
        if partner != Partner::Vidsize {
            return Err(format!("{} is only on phones.", partner.name()));
        }
        let data = self.app.path().data_dir().map_err(|e| e.to_string())?;
        let Some(program) = neighbours::find(&data, partner) else {
            return Ok(Handed {
                missing: true,
                ..Handed::default()
            });
        };
        let mut files = Vec::new();
        let mut left_out = 0;
        // Windows takes a command line of 32,767 characters at most.
        let mut room = if cfg!(windows) { 30_000 } else { 500_000 };
        for entry in entries {
            let Some(path) = reveal::received(&self.downloads, entry) else {
                left_out += 1;
                continue;
            };
            for file in list(&self.app, &[path])?.files {
                let needs = file.id.len() + 3;
                if partner.takes(&file.name) && needs <= room {
                    room -= needs;
                    files.push(file.id);
                } else {
                    left_out += 1;
                }
            }
        }
        if files.is_empty() {
            return Err(format!(
                "There is nothing there that {} takes.",
                partner.name()
            ));
        }
        neighbours::start(Command::new(program).args(&files), partner)?;
        Ok(Handed {
            sent: files.len() as u32,
            left_out,
            missing: false,
        })
    }

    fn get_app(&self, partner: Partner) -> Result<(), String> {
        reveal::browse(neighbours::page(partner))
    }
}

/// Shows the picker and reads what was chosen.
fn choose(
    app: &AppHandle,
    dialog: FileDialogBuilder<Wry>,
    folders: bool,
) -> Result<Picked, String> {
    let chosen = if folders {
        dialog.blocking_pick_folders()
    } else {
        dialog.blocking_pick_files()
    };
    let paths: Vec<_> = chosen
        .unwrap_or_default()
        .into_iter()
        .filter_map(|p| p.into_path().ok())
        .collect();
    list(app, &paths)
}

fn list(app: &AppHandle, paths: &[PathBuf]) -> Result<Picked, String> {
    app.files()
        .list_paths(paths)
        .map_err(|e| format!("The files could not be read ({e})."))
}

/// Adds what was dropped on the window. Walking folders takes a while, so it
/// is done off the main thread.
pub fn dropped(app: &AppHandle, paths: Vec<PathBuf>) {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let screen = app.state::<Arc<Screen>>();
        match list(&app, &paths).and_then(|picked| add_picked(&screen, picked)) {
            Ok(0) => {}
            Ok(n) => screen.set_problem(Some(format!(
                "{n} of the dropped items could not be read and are not included."
            ))),
            Err(e) => screen.set_problem(Some(e)),
        }
    });
}
