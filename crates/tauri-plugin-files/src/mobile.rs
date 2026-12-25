//! Android: the Kotlin side opens files and hands over their descriptors.

use std::{
    fs::File,
    os::fd::{FromRawFd, OwnedFd, RawFd},
    path::PathBuf,
};

use serde::{de::DeserializeOwned, Deserialize};
use serde_json::{json, Value};
use tauri::{
    plugin::{PluginApi, PluginHandle},
    Runtime,
};

use crate::{
    safe_dirs, safe_name, Error, NewFile, PendingFile, PhoneState, Picked, Result, SavedFile,
    Shared, ShelfItem, ShelfState,
};

const PLUGIN_IDENTIFIER: &str = "com.boxcar.files";

/// The handle to the Kotlin side, `FilesPlugin`.
///
/// Every method waits for the Android main thread, so never call one from it
/// (which includes non-`async` Tauri commands).
pub struct Files<R: Runtime>(PluginHandle<R>);

pub(crate) fn init<R: Runtime, C: DeserializeOwned>(
    api: PluginApi<R, C>,
) -> std::result::Result<Files<R>, Box<dyn std::error::Error>> {
    let handle = api.register_android_plugin(PLUGIN_IDENTIFIER, "FilesPlugin")?;
    Ok(Files(handle))
}

#[derive(Deserialize)]
struct Opened {
    fd: RawFd,
    #[serde(default)]
    id: String,
}

#[derive(Deserialize)]
struct Install {
    started: bool,
}

#[derive(Deserialize)]
struct Kept {
    kept: bool,
}

#[derive(Deserialize)]
struct Checked {
    items: Vec<ShelfState>,
}

#[derive(Deserialize)]
struct Space {
    bytes: u64,
}

/// Takes ownership of a descriptor the Kotlin side detached for us.
fn adopt(fd: RawFd) -> Result<File> {
    if fd < 0 {
        return Err(Error::Plugin("no file descriptor".into()));
    }
    // SAFETY: `detachFd` gave up ownership, and each reply is read once.
    Ok(File::from(unsafe { OwnedFd::from_raw_fd(fd) }))
}

impl<R: Runtime> Files<R> {
    fn call<T: DeserializeOwned>(&self, command: &str, args: Value) -> Result<T> {
        self.0
            .run_mobile_plugin(command, args)
            .map_err(|e| Error::Plugin(e.to_string()))
    }

    fn run(&self, command: &str, args: Value) -> Result<()> {
        self.call::<Value>(command, args).map(drop)
    }

    /// Hands an APK in the app's cache to Android's installer. `false` means
    /// Android first needs the user to allow installs from Boxcar; its
    /// settings page has been opened.
    pub fn install_apk(&self, path: &std::path::Path) -> Result<bool> {
        Ok(self
            .call::<Install>("installApk", json!({ "path": path }))?
            .started)
    }

    /// Asks Android to let the app read a picked file after a restart.
    pub fn keep_access(&self, uri: &str) -> Result<bool> {
        Ok(self.call::<Kept>("keepAccess", json!({ "id": uri }))?.kept)
    }

    /// Which shelf items are still there, in the same order.
    pub fn check(&self, items: &[ShelfItem]) -> Result<Vec<ShelfState>> {
        Ok(self
            .call::<Checked>("check", json!({ "items": items }))?
            .items)
    }

    /// Opens a file in whatever app handles it, if its extension is one of
    /// `types`. An APK goes to the installer, after the user says yes.
    pub fn open_item(&self, item: &ShelfItem, types: &[&str]) -> Result<()> {
        let mut args = json!(item);
        args["types"] = json!(types);
        self.run("openItem", args)
    }

    pub fn show_downloads(&self) -> Result<()> {
        self.run("showDownloads", json!({}))
    }

    /// Files other apps have shared with this one since the last call.
    pub fn take_shared(&self) -> Result<Picked> {
        self.call("takeShared", json!({}))
    }

    /// Hands the received files among `items` whose extension is in `types` to
    /// the app `package`, with leave to read them. `name` is what to call it.
    pub fn share(
        &self,
        package: &str,
        name: &str,
        items: &[ShelfItem],
        types: &[&str],
    ) -> Result<Shared> {
        self.call(
            "share",
            json!({ "target": package, "name": name, "items": items, "types": types }),
        )
    }

    /// Opens the app store of these apps if it is installed, else `page`.
    pub fn get_app(&self, page: &str) -> Result<()> {
        self.run("getApp", json!({ "page": page }))
    }

    /// Opens the system picker and waits for the user.
    pub fn pick_files(&self) -> Result<Picked> {
        self.call("pickFiles", json!({}))
    }

    /// Picks one folder and lists everything in it. Waits for the user.
    pub fn pick_folder(&self) -> Result<Picked> {
        self.call("pickFolder", json!({}))
    }

    /// Computers only.
    pub fn list_paths(&self, _paths: &[PathBuf]) -> Result<Picked> {
        Err(Error::Unsupported)
    }

    pub fn open_read(&self, id: &str) -> Result<File> {
        let opened: Opened = self.call("openRead", json!({ "id": id }))?;
        adopt(opened.fd)
    }

    pub fn create(&self, new: &NewFile) -> Result<PendingFile> {
        let opened: Opened = self.call(
            "create",
            json!({
                "dirs": safe_dirs(&new.dirs),
                "name": safe_name(&new.name),
                "destination": new.destination,
            }),
        )?;
        Ok(PendingFile {
            file: adopt(opened.fd)?,
            id: opened.id,
        })
    }

    pub fn reopen(&self, id: &str) -> Result<File> {
        let opened: Opened = self.call("reopen", json!({ "id": id }))?;
        adopt(opened.fd)
    }

    /// Publishes a received file. Drop its `File` first.
    pub fn finish(&self, id: &str) -> Result<SavedFile> {
        self.call("finish", json!({ "id": id }))
    }

    pub fn discard(&self, id: &str) -> Result<()> {
        self.run("discard", json!({ "id": id }))
    }

    /// Bytes free in shared storage.
    pub fn free_space(&self) -> Result<u64> {
        Ok(self.call::<Space>("freeSpace", json!({}))?.bytes)
    }

    /// Starts the foreground service, or changes it. The first start must be
    /// while the app is on screen. `screen_on` stops the screen timing out.
    pub fn start_transfer(&self, title: &str, text: &str, screen_on: bool) -> Result<()> {
        self.run(
            "startTransfer",
            json!({ "title": title, "text": text, "screenOn": screen_on }),
        )
    }

    pub fn phone_state(&self) -> Result<PhoneState> {
        self.call("phoneState", json!({}))
    }

    /// Changes the notification. `None` shows an endless bar.
    pub fn update_transfer(&self, text: &str, percent: Option<u8>) -> Result<()> {
        let percent = percent.map_or(-1, |p| i32::from(p.min(100)));
        self.run(
            "updateTransfer",
            json!({ "text": text, "percent": percent }),
        )
    }

    pub fn stop_transfer(&self) -> Result<()> {
        self.run("stopTransfer", json!({}))
    }

    /// Android 13+ asks before a notification is shown. The transfer runs
    /// either way.
    pub fn request_notification_permission(&self) -> Result<()> {
        self.run("requestNotifications", json!({}))
    }
}
