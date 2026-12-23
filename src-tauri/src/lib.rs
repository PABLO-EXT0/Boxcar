//! Boxcar: the app around the link.
//!
//! For now this is the plain test screen (task 1d): thin commands over
//! `boxcar_screen::Screen`, which has the logic and the tests.

use std::sync::Arc;

use boxcar_screen::Screen;
use tauri::Manager;

#[cfg(desktop)]
mod computer;
#[cfg(mobile)]
mod phone;
mod setup;

#[cfg(desktop)]
use computer as device;
#[cfg(mobile)]
use phone as device;

#[tauri::command]
fn test_is_phone() -> bool {
    cfg!(mobile)
}

#[tauri::command]
fn test_view(screen: tauri::State<'_, Arc<Screen>>) -> boxcar_screen::View {
    screen.view()
}

#[tauri::command]
fn test_stop_transfer(screen: tauri::State<'_, Arc<Screen>>) {
    screen.stop_transfer();
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_link::init())
        .plugin(tauri_plugin_files::init());

    #[cfg(target_os = "android")]
    let builder = builder
        .plugin(setup::link_plugin())
        .plugin(setup::files_plugin());

    #[cfg(desktop)]
    let builder = builder
        .plugin(tauri_plugin_dialog::init())
        .manage(boxcar_hotspot::Hotspot);

    builder
        .setup(|app| {
            let platform = device::platform(app.handle())?;
            app.manage(Screen::new(platform));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            test_is_phone,
            test_view,
            test_stop_transfer,
            device::test_connect,
            device::test_new_code,
            device::test_send,
            device::test_disconnect,
            setup::setup_check,
            setup::setup_run,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Boxcar");
}
