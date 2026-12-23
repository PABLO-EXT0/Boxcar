//! The phone's half: it joins the computer's network.

use std::fs::File;
use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use boxcar_engine::{PartFile, PartId, Sink, Source, SourceFile, StdStore};
use boxcar_pairing::{Store, DEFAULT_PORT};
use boxcar_screen::{Platform, Power, Redial, Screen, Side};
use tauri::{AppHandle, Manager};
use tauri_plugin_files::{Destination, FilesExt, NewFile, Picked as FilePicked};
use tauri_plugin_link::{JoinRequest, LinkExt, LinkInfo, Status};
use tokio::net::{TcpSocket, TcpStream};

use crate::bridge::{Details, Device, Task};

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
        Ok(saved?.name)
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
        settings: Some(data.join("settings.json")),
        can_open: false,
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
    Ok((platform, Phone(app.clone())))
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
                Power::Linked => {
                    app.files()
                        .start_transfer("Boxcar", "Connected to the computer", false)
                }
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
    if app.link().status() == Status::Lost {
        parts.push("Android ended the Wi-Fi connection to the computer".to_owned());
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

/// Joins the computer's network, then pairs (with a code) or connects again
/// (without).
async fn connect(
    app: AppHandle,
    screen: Arc<Screen>,
    details: Option<Details>,
) -> Result<(), String> {
    let asking = app.clone();
    let _ = tauri::async_runtime::spawn_blocking(move || {
        asking.files().request_notification_permission()
    })
    .await;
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
                .ok_or("Type the network name and password shown on the computer.")?,
            String::new(),
        ),
    };
    app.state::<Joined>().set(&request);
    let link = app
        .link()
        .join(request)
        .await
        .map_err(|e| join_problem(e.code(), &e.to_string()))?;
    let socket = reach(&app, &link).await?;
    screen.connect(socket, &code).await
}

fn join_problem(code: &str, detail: &str) -> String {
    match code {
        "permission_denied" => "Boxcar was not allowed to use the local network. Allow \"Nearby devices\" for Boxcar in the phone's settings, then try again.".into(),
        "invalid" => "Check the network name and password: copy them exactly as the computer shows them.".into(),
        "unavailable" => "The phone did not join the computer's network. Check the network is started on the computer, the name and password are exact, and tap Connect when Android asks.".into(),
        _ => format!("The phone could not join the computer's network ({detail})."),
    }
}

/// The computer's address is usually announced by the network; if not, it is
/// the first address of the phone's own range.
fn computer_address(link: &LinkInfo) -> Option<Ipv4Addr> {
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
    let address = computer_address(link)
        .map(|a| SocketAddr::from((a, DEFAULT_PORT)))
        .ok_or("The phone joined the network but got no address on it. A firewall on the computer may be blocking it.")?;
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
    Err(format!("The phone joined the network but could not reach Boxcar on the computer ({last}). The computer's firewall may be blocking it."))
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

    fn connect(&self, screen: Arc<Screen>, details: Option<Details>) -> Task {
        Box::pin(connect(self.0.clone(), screen, details))
    }

    fn disconnect(&self, screen: Arc<Screen>) -> Task {
        let app = self.0.clone();
        Box::pin(async move {
            screen.disconnect().await;
            app.link().leave().await.map_err(|e| {
                format!("The phone could not leave the network ({e}). Closing the app will.")
            })
        })
    }

    fn open(&self, _: &str) -> Result<(), String> {
        Err("Open the Files app: received files are in Download/Boxcar.".into())
    }
}
