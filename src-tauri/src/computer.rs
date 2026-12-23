//! The computer's half: it makes the Wi-Fi network and waits.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use boxcar_engine::StdStore;
use boxcar_hotspot::Hotspot;
use boxcar_pairing::{Store, DEFAULT_PORT};
use boxcar_screen::{Network, Platform, Screen, Side};
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_files::{FilesExt, Picked};

use crate::bridge::{add_picked, Details, Device, Task};

pub struct Computer {
    app: AppHandle,
    downloads: PathBuf,
}

pub fn platform(app: &AppHandle) -> Result<(Platform, Computer), Box<dyn std::error::Error>> {
    let downloads = app.path().download_dir()?.join("Boxcar");
    let store = Arc::new(StdStore::new(downloads.clone()));
    let data = app.path().app_data_dir()?;
    let device = Computer {
        app: app.clone(),
        downloads: downloads.clone(),
    };
    let platform = Platform {
        me: Side::Pc,
        settings: Some(data.join("settings.json")),
        can_open: true,
        identity: Store::open(data.join("identity.json"), "Computer")?,
        source: store.clone(),
        sink: store,
        folder: downloads.display().to_string(),
        awake: Box::new(|_| {}),
        redial: None,
        note: Arc::new(|| None),
    };
    Ok((platform, device))
}

/// Starts the Wi-Fi network and waits for the phone on it.
async fn start_network(screen: Arc<Screen>) -> Result<(), String> {
    if screen.network_name().is_some() {
        return Ok(());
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
        let dialog = self.app.dialog().file();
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
        list(&self.app, &paths)
    }

    fn connect(&self, screen: Arc<Screen>, _: Option<Details>) -> Task {
        Box::pin(start_network(screen))
    }

    fn disconnect(&self, screen: Arc<Screen>) -> Task {
        Box::pin(async move {
            screen.disconnect().await;
            stop_network().await
        })
    }

    fn open(&self, folder: &str) -> Result<(), String> {
        let inside = self.downloads.join(folder);
        // The name may have been changed to suit this system.
        let shown = if folder.is_empty() || !inside.is_dir() {
            &self.downloads
        } else {
            &inside
        };
        let program = if cfg!(windows) {
            "explorer"
        } else {
            "xdg-open"
        };
        std::process::Command::new(program)
            .arg(shown)
            .spawn()
            .map(drop)
            .map_err(|e| format!("The folder could not be opened ({e})."))
    }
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
