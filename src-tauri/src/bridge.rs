//! What the screen (`src/bridge/`) can ask the app to do. Thin commands over
//! `boxcar_screen::Screen`; what differs between a computer and a phone is
//! behind [`Device`].

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use boxcar_screen::{Chosen, DeviceKind, Entry, Kind, Screen, View};
use serde::{Deserialize, Serialize};
use tauri::{Runtime, State};
use tauri_plugin_files::Picked;

/// What a joining device needs to reach the host.
#[derive(Clone, Deserialize)]
pub struct Details {
    pub name: String,
    pub password: String,
    /// Empty when connecting again.
    pub code: String,
}

pub type Task = Pin<Box<dyn Future<Output = Result<(), String>> + Send>>;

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
async fn bridge_add(screen: App<'_>, device: Dev<'_>, folders: bool) -> Result<u32, String> {
    let (screen, device) = (Arc::clone(&screen), Arc::clone(&device));
    tauri::async_runtime::spawn_blocking(move || add_picked(&screen, device.pick(folders)?))
        .await
        .map_err(|e| e.to_string())?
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
        bridge_host,
        bridge_connect,
        bridge_disconnect,
        bridge_shelf,
        bridge_shelf_open,
        bridge_shelf_show,
        bridge_shelf_remove,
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
