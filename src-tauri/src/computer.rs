//! The computer's half of the test screen: it makes the Wi-Fi network and waits.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use boxcar_engine::StdStore;
use boxcar_hotspot::Hotspot;
use boxcar_pairing::{Store, DEFAULT_PORT};
use boxcar_screen::{Chosen, Network, Platform, Screen};
use tauri::{AppHandle, Manager, State};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_files::FilesExt;

pub fn platform(app: &AppHandle) -> Result<Platform, Box<dyn std::error::Error>> {
    let downloads = app.path().download_dir()?.join("Boxcar");
    let store = Arc::new(StdStore::new(downloads.clone()));
    Ok(Platform {
        identity: Store::open(app.path().app_data_dir()?.join("identity.json"), "Computer")?,
        source: store.clone(),
        sink: store,
        folder: downloads.display().to_string(),
        awake: Box::new(|_| {}),
        redial: None,
        note: Arc::new(|| None),
    })
}

/// Starts the Wi-Fi network and waits for the phone on it. The arguments are
/// for the phone only.
#[tauri::command]
pub async fn test_connect(
    screen: State<'_, Arc<Screen>>,
    hotspot: State<'_, Hotspot>,
) -> Result<(), String> {
    let _ = &hotspot;
    screen.set_problem(None);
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
    watch_network(Arc::clone(&screen), network.credentials.ssid);
    Ok(())
}

/// Tells the screen if the network goes down by itself. Ends once the screen no
/// longer shows this network.
fn watch_network(screen: Arc<Screen>, name: String) {
    tauri::async_runtime::spawn(async move {
        while screen.view().network.is_some_and(|n| n.name == name) {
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

#[tauri::command]
pub fn test_new_code(screen: State<'_, Arc<Screen>>) {
    screen.new_code();
}

/// Asks for files and sends them.
#[tauri::command]
pub async fn test_send(app: AppHandle, screen: State<'_, Arc<Screen>>) -> Result<(), String> {
    let handle = app.clone();
    let picked = tauri::async_runtime::spawn_blocking(move || {
        let paths: Vec<_> = handle
            .dialog()
            .file()
            .blocking_pick_files()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|p| p.into_path().ok())
            .collect();
        handle.files().list_paths(&paths)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| format!("The file could not be read ({e})."))?;
    screen.send(
        picked
            .files
            .into_iter()
            .map(|f| Chosen {
                key: f.id.into(),
                name: f.name,
                size: f.size,
            })
            .collect(),
    )
}

#[tauri::command]
pub async fn test_disconnect(screen: State<'_, Arc<Screen>>) -> Result<(), String> {
    screen.disconnect().await;
    stop_network().await
}
