//! The phone's half: it joins the other device's network, or makes one with
//! Wi-Fi Direct and waits on it.

use std::fs::File;
use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use boxcar_engine::{PartFile, PartId, Sink, Source, SourceFile, StdStore};
use boxcar_pairing::{Store, DEFAULT_PORT};
use boxcar_screen::{
    openable_on_phone, phone_types, DeviceKind, Entry, Keep, Network, Partner, Platform, Power,
    Redial, Screen, Side,
};
use tauri::{AppHandle, Manager};
use tauri_plugin_files::{Destination, FilesExt, NewFile, Picked as FilePicked, ShelfItem};
use tauri_plugin_link::{
    HostEvent, HostRequest, JoinRequest, LinkExt, LinkInfo, Status as LinkStatus,
};
use tokio::net::{TcpSocket, TcpStream};

use crate::bridge::{Details, Device, Handed, Status, Task};

fn package(app: Partner) -> &'static str {
    match app {
        Partner::Vidsize => "com.vidsize.app",
        Partner::Sleeve => "space.vortexmc.sleeve",
    }
}

/// The network last joined, to join it again after a drop. Kept in memory only.
#[derive(Clone, Default)]
pub struct Joined(Arc<Mutex<Option<JoinRequest>>>);

impl Joined {
    fn set(&self, request: &JoinRequest) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(request.clone());
    }

    fn get(&self) -> Option<JoinRequest> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

struct Sources(AppHandle);

impl Source for Sources {
    fn open(&self, key: &Path) -> io::Result<Box<dyn SourceFile>> {
        let id = key.to_str().ok_or(io::ErrorKind::InvalidInput)?;
        let file = self.0.files().open_read(id).map_err(io::Error::other)?;
        Ok(Box::new(file))
    }
}

/// Parts and finished files are first kept in the app's own folder, then copied
/// to Download/Boxcar once checked. That needs twice the space for a moment.
struct Downloads {
    app: AppHandle,
    private: StdStore,
    root: std::path::PathBuf,
}

impl Sink for Downloads {
    fn free_space(&self) -> io::Result<Option<u64>> {
        let free = self.app.files().free_space().map_err(io::Error::other)?;
        Ok(Some(free / 2))
    }
    fn part_len(&self, id: &PartId) -> io::Result<u64> {
        self.private.part_len(id)
    }
    fn open_part(&self, id: &PartId) -> io::Result<Box<dyn PartFile>> {
        self.private.open_part(id)
    }
    fn commit(&self, id: &PartId, path: &[String], mtime: Option<u64>) -> io::Result<String> {
        let kept = self.root.join(self.private.commit(id, path, mtime)?);
        let saved = self.publish(&kept, path);
        let _ = std::fs::remove_file(&kept);
        saved
    }
    fn discard(&self, id: &PartId) -> io::Result<()> {
        self.private.discard(id)
    }
    fn journal_read(&self, transfer: &str) -> io::Result<Vec<u8>> {
        self.private.journal_read(transfer)
    }
    fn journal_append(&self, transfer: &str, bytes: &[u8]) -> io::Result<()> {
        self.private.journal_append(transfer, bytes)
    }
}

impl Downloads {
    fn publish(&self, kept: &Path, path: &[String]) -> io::Result<String> {
        let files = self.app.files();
        let (name, dirs) = path.split_last().ok_or(io::ErrorKind::InvalidInput)?;
        let mut pending = files
            .create(&NewFile {
                dirs: dirs.to_vec(),
                name: name.clone(),
                destination: Destination::Downloads,
            })
            .map_err(io::Error::other)?;
        let copied = File::open(kept).and_then(|mut from| io::copy(&mut from, &mut pending.file));
        drop(pending.file);
        let saved = copied.and_then(|_| files.finish(&pending.id).map_err(io::Error::other));
        if saved.is_err() {
            let _ = files.discard(&pending.id);
        }
        let saved = saved?;
        // The name with its folders below Download/Boxcar, as they were used.
        Ok(match saved.location.strip_prefix("Download/Boxcar/") {
            Some(folders) => format!("{folders}/{}", saved.name),
            None => saved.name,
        })
    }
}

pub struct Phone(AppHandle);

pub fn platform(app: &AppHandle) -> Result<(Platform, Phone), Box<dyn std::error::Error>> {
    let data = app.path().app_data_dir()?;
    let root = data.join("incoming");
    let private = StdStore::new(root.clone());
    // Anything left from a transfer that was never carried on.
    let _ = private.clean_older_than(Duration::from_secs(7 * 24 * 3600));
    let joined = Joined::default();
    app.manage(joined.clone());
    let platform = Platform {
        me: Side::Phone,
        kind: DeviceKind::Phone,
        settings: Some(data.join("settings.json")),
        history: Some(data.join("history.json")),
        keep: keep(app.clone()),
        identity: Store::open(data.join("identity.json"), "Phone")?,
        source: Arc::new(Sources(app.clone())),
        sink: Arc::new(Downloads {
            app: app.clone(),
            private,
            root,
        }),
        folder: "Download/Boxcar".into(),
        awake: awake(app.clone()),
        redial: Some(redial(app.clone(), joined)),
        note: {
            let app = app.clone();
            Arc::new(move || note(&app))
        },
    };
    watch_hosting(app);
    Ok((platform, Phone(app.clone())))
}

/// A sent file can be opened again only if Android lets the app keep reading
/// it. A sent folder cannot be shown from here at all.
fn keep(app: AppHandle) -> Keep {
    Arc::new(move |key, up| {
        let uri = key.to_str().filter(|_| up == 0)?;
        app.files()
            .keep_access(uri)
            .unwrap_or(false)
            .then(|| uri.to_owned())
    })
}

/// One thread makes the calls, so that they arrive in order: the files plugin
/// must not be called from the main thread, and `awake` must not block.
fn awake(app: AppHandle) -> Box<dyn Fn(Power) + Send + Sync> {
    let (tx, rx) = mpsc::channel::<Power>();
    std::thread::spawn(move || {
        for power in rx {
            // A refusal is not worth stopping for: the transfer runs while the
            // app is on screen, and a drop reports why the service did not.
            let _ = match power {
                Power::Off => app.files().stop_transfer(),
                Power::Linked => app
                    .files()
                    .start_transfer("Boxcar", "Boxcar link is on", false),
                Power::Moving => app.files().start_transfer("Boxcar", "Moving a file", true),
            };
        }
    });
    Box::new(move |power| {
        let _ = tx.send(power);
    })
}

fn redial(app: AppHandle, joined: Joined) -> Redial {
    Box::new(move || {
        let (app, request) = (app.clone(), joined.get());
        Box::pin(async move {
            let mut request = request.ok_or("Connect again by hand.")?;
            request.timeout_ms = Some(20_000);
            let link = app
                .link()
                .join(request)
                .await
                .map_err(|e| join_problem(e.code(), &e.to_string()))?;
            reach(&app, &link).await
        })
    })
}

/// What Android says about a drop that just happened.
fn note(app: &AppHandle) -> Option<String> {
    let mut parts = Vec::new();
    if app.link().status() == LinkStatus::Lost {
        parts.push("Android ended the Wi-Fi connection".to_owned());
    }
    if let Ok(phone) = app.files().phone_state() {
        let screen = if phone.screen_on { "on" } else { "off" };
        let front = if phone.on_screen {
            "in front"
        } else {
            "in the background"
        };
        parts.push(format!("The screen was {screen} and Boxcar was {front}"));
        if phone.power_save {
            parts.push("Battery saver is on".into());
        }
        if phone.battery_limited {
            parts.push("Battery optimization applies to Boxcar".into());
        }
        if let Some(e) = phone.service_error {
            parts.push(format!(
                "Boxcar could not stay running in the background ({e})"
            ));
        }
    }
    (!parts.is_empty()).then(|| parts.join(". "))
}

/// Stops the screen if the hosted network goes away by itself.
fn watch_hosting(app: &AppHandle) {
    let handle = app.clone();
    app.link().on_host_event(move |event| {
        if *event != HostEvent::Lost {
            return;
        }
        // This runs on Android's main thread, which must not block.
        let app = handle.clone();
        tauri::async_runtime::spawn(async move {
            let screen = Arc::clone(app.state::<Arc<Screen>>().inner());
            if screen.network_name().is_some() {
                screen.disconnect().await;
                screen.set_problem(Some("The Wi-Fi network went down. Start it again.".into()));
            }
        });
    });
}

async fn ask_notifications(app: &AppHandle) {
    let asking = app.clone();
    let _ = tauri::async_runtime::spawn_blocking(move || {
        asking.files().request_notification_permission()
    })
    .await;
}

/// Makes a Wi-Fi Direct network and waits on it for the other device.
async fn host(app: AppHandle, screen: Arc<Screen>) -> Result<(), String> {
    if screen.network_name().is_some() {
        return Ok(());
    }
    ask_notifications(&app).await;
    if screen.is_joined() {
        screen.disconnect().await;
        // Leave now: hosting may be refused, and the process must not stay
        // bound to the old network.
        let _ = app.link().leave().await;
    }
    let (name, password) = boxcar_screen::phone_network()?;
    let info = app
        .link()
        .host(HostRequest {
            ssid: name.clone(),
            passphrase: password.clone(),
        })
        .await
        .map_err(|e| format!("{e}"))?;
    screen.set_network(Some(Network {
        name,
        password,
        radio: None,
        warning: None,
    }));
    // Only this phone's address on that network, never every address: nothing
    // from another network may knock.
    let listening = match info.address.parse::<Ipv4Addr>() {
        Ok(address) if address.is_private() => screen
            .listen(SocketAddr::from((address, DEFAULT_PORT)))
            .await
            .map(drop),
        _ => Err("The network has no address.".to_owned()),
    };
    if listening.is_err() {
        screen.set_network(None);
        let _ = app.link().unhost().await;
    }
    listening
}

/// Joins the other device's network, then pairs (with a code) or connects again
/// (without).
async fn connect(
    app: AppHandle,
    screen: Arc<Screen>,
    details: Option<Details>,
) -> Result<(), String> {
    ask_notifications(&app).await;
    if screen.network_name().is_some() {
        screen.disconnect().await;
        app.link().unhost().await.map_err(|e| e.to_string())?;
    }
    let (request, code) = match details {
        Some(d) => (
            JoinRequest {
                ssid: d.name.trim().to_owned(),
                passphrase: d.password.chars().filter(|c| !c.is_whitespace()).collect(),
                bssid: None,
                timeout_ms: None,
            },
            d.code,
        ),
        None => (
            app.state::<Joined>()
                .get()
                .ok_or("Type the key shown on the other device.")?,
            String::new(),
        ),
    };
    app.state::<Joined>().set(&request);
    screen.set_joined(true);
    let socket = match app.link().join(request).await {
        Ok(link) => reach(&app, &link).await,
        Err(e) => Err(join_problem(e.code(), &e.to_string())),
    };
    match socket {
        // The network stays joined if only the pairing fails, so that another
        // code can be tried at once.
        Ok(socket) => screen.connect(socket, &code).await,
        Err(e) => {
            let _ = app.link().leave().await;
            screen.set_joined(false);
            Err(e)
        }
    }
}

fn join_problem(code: &str, detail: &str) -> String {
    match code {
        "permission_denied" => "Boxcar was not allowed to use the local network. Allow \"Nearby devices\" for Boxcar in the phone's settings, then try again.".into(),
        "invalid" => "Check the network name and password: copy them exactly as the other device shows them.".into(),
        "unavailable" => "The phone did not join the network. Check it is started on the other device, the name and password are exact, and tap Connect when Android asks.".into(),
        _ => format!("The phone could not join that network ({detail})."),
    }
}

/// The host's address is usually announced by the network; if not, it is
/// the first address of the phone's own range.
fn host_address(link: &LinkInfo) -> Option<Ipv4Addr> {
    if let Some(host) = link.host_address.as_deref().and_then(|a| a.parse().ok()) {
        return Some(host);
    }
    let [a, b, c, _] = link
        .local_address
        .as_deref()?
        .parse::<Ipv4Addr>()
        .ok()?
        .octets();
    Some(Ipv4Addr::new(a, b, c, 1))
}

async fn reach(app: &AppHandle, link: &LinkInfo) -> Result<TcpStream, String> {
    let address = host_address(link)
        .map(|a| SocketAddr::from((a, DEFAULT_PORT)))
        .ok_or("The phone joined the network but got no address on it. A firewall on the other device may be blocking it.")?;
    let mut last = String::new();
    for _ in 0..5 {
        let socket = TcpSocket::new_v4().map_err(|e| e.to_string())?;
        app.link()
            .bind_socket(&socket)
            .map_err(|e| format!("The link was lost ({e}). Press Connect again."))?;
        match tokio::time::timeout(Duration::from_secs(3), socket.connect(address)).await {
            Ok(Ok(stream)) => return Ok(stream),
            Ok(Err(e)) => last = e.to_string(),
            Err(_) => last = "no answer".into(),
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    Err(format!("The phone joined the network but could not reach Boxcar on the other device ({last}). Its firewall may be blocking it."))
}

impl Device for Phone {
    fn pick(&self, folders: bool) -> Result<FilePicked, String> {
        let files = self.0.files();
        let picked = if folders {
            files.pick_folder()
        } else {
            files.pick_files()
        };
        picked.map_err(|e| format!("The files could not be picked ({e})."))
    }

    fn host(&self, screen: Arc<Screen>) -> Task {
        Box::pin(host(self.0.clone(), screen))
    }

    fn join(&self, screen: Arc<Screen>, details: Option<Details>) -> Task {
        Box::pin(connect(self.0.clone(), screen, details))
    }

    fn disconnect(&self, screen: Arc<Screen>) -> Task {
        let app = self.0.clone();
        Box::pin(async move {
            screen.disconnect().await;
            let left = app.link().leave().await;
            let stopped = app.link().unhost().await;
            left.map_err(|e| {
                format!("The phone could not leave the network ({e}). Closing the app will.")
            })?;
            stopped.map_err(|e| e.to_string())
        })
    }

    fn status(&self, entries: &[Entry]) -> Vec<Status> {
        let items: Vec<ShelfItem> = entries.iter().filter_map(|e| item(e)).collect();
        let mut checked = self.0.files().check(&items).unwrap_or_default().into_iter();
        entries
            .iter()
            .map(|e| {
                if e.at.is_none() {
                    return match (e.sent, e.folder) {
                        (true, true) => Status {
                            note: Some(
                                "A folder you sent is not opened from here. It is in the Files app."
                                    .into(),
                            ),
                            ..Status::default()
                        },
                        (true, false) => Status {
                            note: Some(
                                "Android did not let Boxcar keep access to this file.".into(),
                            ),
                            ..Status::default()
                        },
                        _ => Status::gone(false),
                    };
                }
                match checked.next() {
                    Some(c) if c.there => {
                        let safe = openable_on_phone(&e.name);
                        Status {
                            there: true,
                            // A folder is seen through the Downloads view.
                            open: c.open && !e.folder && safe,
                            show: !e.sent,
                            note: (!e.folder && !safe)
                                .then(|| "Not opened from here, to be safe.".into()),
                        }
                    }
                    _ if e.sent => Status {
                        note: Some("No longer there, or Android took back access to it.".into()),
                        ..Status::default()
                    },
                    _ => Status::gone(true),
                }
            })
            .collect()
    }

    fn open(&self, entry: &Entry) -> Result<(), String> {
        let item = item(entry)
            .filter(|i| !i.folder)
            .ok_or("That cannot be opened from here.")?;
        // The plugin checks the name of the file it really opens.
        self.0
            .files()
            .open_item(&item, &phone_types())
            .map_err(|e| e.to_string())
    }

    fn show(&self, _: &Entry) -> Result<(), String> {
        self.0.files().show_downloads().map_err(|e| e.to_string())
    }

    fn take_shared(&self) -> FilePicked {
        // A failure here leaves the files with the plugin for the next call.
        self.0.files().take_shared().unwrap_or_default()
    }

    fn hand_to(&self, entries: &[Entry], app: Partner) -> Result<Handed, String> {
        let items: Vec<ShelfItem> = entries.iter().filter_map(item).collect();
        let done = self
            .0
            .files()
            .share(package(app), app.name(), &items, &app.types())
            .map_err(|e| e.to_string())?;
        Ok(Handed {
            sent: done.sent,
            // Entries whose place was never noted count as left out too.
            left_out: done.left_out + (entries.len() - items.len()) as u32,
            missing: done.missing,
        })
    }

    fn get_app(&self, app: Partner) -> Result<(), String> {
        let page = match app {
            Partner::Vidsize => "https://vortexmc.space/vidsize/",
            Partner::Sleeve => "https://vortexmc.space/sleeve/",
        };
        self.0.files().get_app(page).map_err(|e| e.to_string())
    }
}

fn item(entry: &Entry) -> Option<ShelfItem> {
    Some(ShelfItem {
        at: entry.at.clone()?,
        sent: entry.sent,
        folder: entry.folder,
    })
}
