//! What the screen (`src/bridge/`) can ask the app to do. Thin commands over
//! `boxcar_screen::Screen`; what differs between a computer and a phone is
//! behind [`Device`].

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};

use boxcar_screen::{Chosen, DeviceKind, Entry, Kind, Partner, Screen, View};
use serde::{Deserialize, Serialize};
use tauri::{Runtime, State};
use tauri_plugin_files::Picked;

use crate::drives::{self, Drive};

/// What a joining device needs to reach the host.
#[derive(Clone, Deserialize)]
pub struct Details {
    pub name: String,
    pub password: String,
    /// Empty when connecting again.
    pub code: String,
}

pub type Task = Pin<Box<dyn Future<Output = Result<(), String>> + Send>>;

/// How handing files to another app went.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Handed {
    /// Files handed over.
    pub sent: u32,
    /// Files among the chosen ones that the app does not take, or that are gone.
    pub left_out: u32,
    /// The app is not on this device; nothing was done.
    pub missing: bool,
}

/// Files other apps gave to Boxcar that are not on the train yet.
#[derive(Default)]
pub struct Waiting(Mutex<Picked>);

/// What became of files given by other apps.
#[derive(Default, Serialize)]
pub struct Arrived {
    /// Put on the train just now.
    added: usize,
    /// Held back until the trip under way ends.
    waiting: usize,
    /// Could not be read.
    skipped: u32,
}

/// What can be done with a shelf entry on this device, now.
#[derive(Clone, Default, Serialize)]
pub struct Status {
    /// The file or folder is still where it was.
    pub there: bool,
    pub open: bool,
    /// "Show in folder" does something.
    pub show: bool,
    /// Why it cannot be opened, in plain words.
    pub note: Option<String>,
}

impl Status {
    /// For an entry that leads nowhere. `known` is whether a place was noted.
    pub fn gone(known: bool) -> Self {
        Self {
            note: Some(if known {
                "No longer there: moved, renamed or deleted.".into()
            } else {
                "Boxcar cannot find this one again from here.".into()
            }),
            ..Self::default()
        }
    }
}

/// One line of the shelf. Where the file is stays on this side: the screen
/// asks by `id`.
#[derive(Serialize)]
pub struct Row {
    id: u64,
    name: String,
    kind: Kind,
    folder: bool,
    files: usize,
    bytes: u64,
    time: u64,
    sent: bool,
    with: DeviceKind,
    #[serde(flatten)]
    status: Status,
}

/// The platform's half of the commands.
pub trait Device: Send + Sync + 'static {
    /// Asks for files, or for folders. Blocks for as long as the person likes.
    fn pick(&self, folders: bool) -> Result<Picked, String>;
    /// Drives to offer as places to pick from. May block.
    fn drives(&self) -> Vec<Drive> {
        drives::mounted()
    }
    /// As `pick`, with the picker opened in `folder`.
    fn pick_in(&self, folders: bool, _folder: &Path) -> Result<Picked, String> {
        self.pick(folders)
    }
    /// Starts a Wi-Fi network and waits on it for the other device.
    fn host(&self, screen: Arc<Screen>) -> Task;
    /// Joins the other device's network. Without `details`, the one joined
    /// last.
    fn join(&self, screen: Arc<Screen>, details: Option<Details>) -> Task;
    fn disconnect(&self, screen: Arc<Screen>) -> Task;
    /// What can be done with each of these, in the same order. May block, as
    /// may the two below.
    fn status(&self, entries: &[Entry]) -> Vec<Status>;
    fn open(&self, entry: &Entry) -> Result<(), String>;
    /// Shows where it is.
    fn show(&self, entry: &Entry) -> Result<(), String>;
    /// Files other apps have given to Boxcar since the last call.
    fn take_shared(&self) -> Picked {
        Picked::default()
    }
    /// Hands received files to another app on this device. May block.
    fn hand_to(&self, _entries: &[Entry], _app: Partner) -> Result<Handed, String> {
        Err("This device cannot do that.".into())
    }
    /// Opens the way to installing an app that is missing.
    fn get_app(&self, _app: Partner) -> Result<(), String> {
        Err("This device cannot do that.".into())
    }
}

type Dev<'a> = State<'a, Arc<dyn Device>>;
type App<'a> = State<'a, Arc<Screen>>;

/// Puts what was picked or dropped on the train. Returns how many entries
/// could not be read and are not included.
pub fn add_picked(screen: &Screen, picked: Picked) -> Result<u32, String> {
    let mut skipped = picked.skipped;
    let files: Vec<Chosen> = picked
        .files
        .into_iter()
        .filter_map(|f| {
            if f.size.is_none() {
                skipped += 1;
                return None;
            }
            // Android's ids are not paths, so this finds nothing there.
            let mtime = std::fs::metadata(&f.id)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs());
            Some(Chosen {
                key: f.id.into(),
                name: f.name,
                dirs: f.dirs,
                size: f.size,
                mtime,
            })
        })
        .collect();
    if files.is_empty() && skipped > 0 {
        return Err("Nothing there could be read. Pick files stored on this device.".into());
    }
    screen.add(files)?;
    Ok(skipped)
}

#[tauri::command]
fn bridge_view(screen: App<'_>) -> View {
    screen.view()
}

#[tauri::command]
async fn bridge_add(
    screen: App<'_>,
    device: Dev<'_>,
    folders: bool,
    drive: Option<PathBuf>,
) -> Result<u32, String> {
    away(screen, device, move |screen, device| {
        let picked = match drive {
            // Only a drive that is mounted now: the page names no other folder.
            Some(at) if device.drives().iter().any(|d| Path::new(&d.path) == at) => {
                device.pick_in(folders, &at)?
            }
            Some(_) => return Err("That drive is not there any more.".to_owned()),
            None => device.pick(folders)?,
        };
        add_picked(screen, picked)
    })
    .await?
}

#[tauri::command]
async fn bridge_drives(screen: App<'_>, device: Dev<'_>) -> Result<Vec<Drive>, String> {
    away(screen, device, |_, device| device.drives()).await
}

#[tauri::command]
async fn bridge_host(screen: App<'_>, device: Dev<'_>) -> Result<(), String> {
    screen.set_problem(None);
    device.host(Arc::clone(&screen)).await
}

#[tauri::command]
async fn bridge_connect(
    screen: App<'_>,
    device: Dev<'_>,
    details: Option<Details>,
) -> Result<(), String> {
    screen.set_problem(None);
    device.join(Arc::clone(&screen), details).await
}

#[tauri::command]
async fn bridge_disconnect(screen: App<'_>, device: Dev<'_>) -> Result<(), String> {
    device.disconnect(Arc::clone(&screen)).await
}

/// Runs `work` off the main thread: it looks at files and calls the system.
async fn away<T: Send + 'static>(
    screen: App<'_>,
    device: Dev<'_>,
    work: impl FnOnce(&Screen, &dyn Device) -> T + Send + 'static,
) -> Result<T, String> {
    let (screen, device) = (Arc::clone(&screen), Arc::clone(&device));
    tauri::async_runtime::spawn_blocking(move || work(&screen, device.as_ref()))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn bridge_shelf(screen: App<'_>, device: Dev<'_>) -> Result<Vec<Row>, String> {
    away(screen, device, |screen, device| {
        let entries = screen.shelf();
        let status = device.status(&entries);
        entries
            .into_iter()
            .zip(status)
            .map(|(e, status)| Row {
                id: e.id,
                name: e.name,
                kind: e.kind,
                folder: e.folder,
                files: e.files,
                bytes: e.bytes,
                time: e.time,
                sent: e.sent,
                with: e.with,
                status,
            })
            .collect()
    })
    .await
}

/// Puts what other apps gave on the train, or keeps it while a trip is under
/// way. Nothing is sent until the person starts the trip.
fn board(screen: &Screen, device: &dyn Device, waiting: &Waiting) -> Result<Arrived, String> {
    let new = device.take_shared();
    let mut held = waiting.0.lock().unwrap_or_else(PoisonError::into_inner);
    held.files.extend(new.files);
    held.skipped += new.skipped;
    if held.files.is_empty() && held.skipped == 0 {
        return Ok(Arrived::default());
    }
    if screen.trip_running() {
        return Ok(Arrived {
            waiting: held.files.len(),
            ..Arrived::default()
        });
    }
    let picked = std::mem::take(&mut *held);
    let files = picked.files.len();
    let skipped = add_picked(screen, picked.clone()).inspect_err(|_| {
        // A trip may have set off just now: these wait for its end.
        if screen.trip_running() {
            *held = picked;
        }
    })?;
    Ok(Arrived {
        added: files.saturating_sub(skipped as usize),
        waiting: 0,
        skipped,
    })
}

#[tauri::command]
async fn bridge_take_shared(
    screen: App<'_>,
    device: Dev<'_>,
    waiting: State<'_, Arc<Waiting>>,
) -> Result<Arrived, String> {
    let waiting = Arc::clone(&waiting);
    away(screen, device, move |screen, device| {
        board(screen, device, &waiting)
    })
    .await?
}

#[tauri::command]
async fn bridge_hand_to(
    screen: App<'_>,
    device: Dev<'_>,
    ids: Vec<u64>,
    app: Partner,
) -> Result<Handed, String> {
    away(screen, device, move |screen, device| {
        // Only what was received here: nothing else is Boxcar's to hand on.
        let entries: Vec<Entry> = ids
            .iter()
            .filter_map(|&id| screen.shelf_entry(id))
            .filter(|e| !e.sent)
            .collect();
        if entries.is_empty() {
            return Err(UNLISTED.to_owned());
        }
        device.hand_to(&entries, app)
    })
    .await?
}

#[tauri::command]
async fn bridge_get_app(screen: App<'_>, device: Dev<'_>, app: Partner) -> Result<(), String> {
    away(screen, device, move |_, device| device.get_app(app)).await?
}

const UNLISTED: &str = "That is not on the shelf any more.";

#[tauri::command]
async fn bridge_shelf_open(screen: App<'_>, device: Dev<'_>, id: u64) -> Result<(), String> {
    away(screen, device, move |screen, device| {
        device.open(&screen.shelf_entry(id).ok_or(UNLISTED)?)
    })
    .await?
}

#[tauri::command]
async fn bridge_shelf_show(screen: App<'_>, device: Dev<'_>, id: u64) -> Result<(), String> {
    away(screen, device, move |screen, device| {
        device.show(&screen.shelf_entry(id).ok_or(UNLISTED)?)
    })
    .await?
}

#[tauri::command]
fn bridge_shelf_remove(screen: App<'_>, id: u64) {
    screen.shelf_remove(id);
}

#[tauri::command]
fn bridge_start(screen: App<'_>) -> Result<(), String> {
    screen.start()
}

#[tauri::command]
fn bridge_pause(screen: App<'_>) -> Result<(), String> {
    screen.pause()
}

#[tauri::command]
fn bridge_stop(screen: App<'_>) {
    screen.stop();
}

#[tauri::command]
fn bridge_remove(screen: App<'_>, pieces: Vec<String>) {
    screen.remove(&pieces);
}

#[tauri::command]
fn bridge_first(screen: App<'_>, lot: String) {
    screen.first(&lot);
}

#[tauri::command]
fn bridge_clear(screen: App<'_>) {
    screen.clear();
}

#[tauri::command]
fn bridge_answer(screen: App<'_>, yes: bool) {
    screen.answer(yes);
}

#[tauri::command]
fn bridge_ask(screen: App<'_>, ask: bool) {
    screen.set_ask(ask);
}

#[tauri::command]
fn bridge_new_code(screen: App<'_>) {
    screen.new_code();
}

pub fn handler<R: Runtime>() -> impl Fn(tauri::ipc::Invoke<R>) -> bool + Send + Sync + 'static {
    tauri::generate_handler![
        bridge_view,
        bridge_add,
        bridge_drives,
        bridge_host,
        bridge_connect,
        bridge_disconnect,
        bridge_shelf,
        bridge_shelf_open,
        bridge_shelf_show,
        bridge_shelf_remove,
        bridge_take_shared,
        bridge_hand_to,
        bridge_get_app,
        bridge_start,
        bridge_pause,
        bridge_stop,
        bridge_remove,
        bridge_first,
        bridge_clear,
        bridge_answer,
        bridge_ask,
        bridge_new_code,
    ]
}

#[cfg(all(test, target_os = "linux"))]
mod tests;
