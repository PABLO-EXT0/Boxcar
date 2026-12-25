//! Files for Boxcar: pick, read, save and keep a transfer alive.
//!
//! On Android this talks to the Kotlin `FilesPlugin`; on computers it uses
//! std paths. Both give the same API, and both hand out [`std::fs::File`]s.
//! See the crate's README.

use serde::{Deserialize, Serialize};
use tauri::{
    plugin::{Builder, TauriPlugin},
    Manager, Runtime,
};

#[cfg(not(target_os = "android"))]
mod desktop;
#[cfg(target_os = "android")]
mod mobile;
mod names;

#[cfg(not(target_os = "android"))]
pub use desktop::Files;
#[cfg(target_os = "android")]
pub use mobile::Files;
pub use names::{safe_dirs, safe_name};

/// A file chosen to be sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PickedFile {
    /// Opaque: a `content://` address on Android, a path on computers.
    pub id: String,
    pub name: String,
    /// Folders from the picked folder (included) down to the file. Empty for a
    /// loose file.
    pub dirs: Vec<String>,
    /// `None` if the system does not say.
    pub size: Option<u64>,
}

/// What a pick gave back. Both fields are empty if the user backed out.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Picked {
    pub files: Vec<PickedFile>,
    /// Entries that could not be listed and will not be sent. Tell the user.
    pub skipped: u32,
}

/// Where a received file should go. Computers ignore this.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Destination {
    /// Loose photos and videos to the gallery, everything else (and every
    /// folder, so it stays whole) to Downloads.
    #[default]
    Auto,
    /// Photos and videos to the gallery, anything else to Downloads.
    Gallery,
    Downloads,
}

/// A file about to be received.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NewFile {
    /// Folders to keep, outermost first. Cleaned before use.
    pub dirs: Vec<String>,
    /// Cleaned before use.
    pub name: String,
    pub destination: Destination,
}

/// What the phone was doing, to explain a dropped link.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PhoneState {
    pub screen_on: bool,
    /// The app itself is in front, not just its service.
    pub on_screen: bool,
    pub power_save: bool,
    /// Android's battery optimization applies to the app.
    pub battery_limited: bool,
    /// Why the foreground service could not start.
    pub service_error: Option<String>,
}

/// Something on the shelf, for Android to find.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShelfItem {
    /// Received: the path below Download/Boxcar. Sent: its `content://` address.
    pub at: String,
    pub sent: bool,
    pub folder: bool,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct ShelfState {
    pub there: bool,
    pub open: bool,
}

/// How handing files to another app went.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Shared {
    pub sent: u32,
    pub left_out: u32,
    /// That app is not installed.
    pub missing: bool,
}

/// A file being received. It is hidden or marked partial until
/// `finish` is called.
#[derive(Debug)]
pub struct PendingFile {
    /// Keep this to `reopen`, `finish` or `discard`.
    pub id: String,
    /// Open for reading and writing, seekable.
    pub file: std::fs::File,
}

/// A received file, published.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedFile {
    /// May differ from the name asked for, so that nothing is overwritten.
    pub name: String,
    /// The folder, for showing to the user.
    pub location: String,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("not available on this system")]
    Unsupported,
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Plugin(String),
}

pub type Result<T> = std::result::Result<T, Error>;

/// Reaches the plugin from an `AppHandle` or a window.
pub trait FilesExt<R: Runtime> {
    fn files(&self) -> &Files<R>;
}

impl<R: Runtime, T: Manager<R>> FilesExt<R> for T {
    fn files(&self) -> &Files<R> {
        self.state::<Files<R>>().inner()
    }
}

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("files")
        .setup(|app, api| {
            #[cfg(target_os = "android")]
            app.manage(mobile::init(api)?);
            #[cfg(not(target_os = "android"))]
            {
                let _ = api;
                app.manage(desktop::init(app));
            }
            Ok(())
        })
        .build()
}
