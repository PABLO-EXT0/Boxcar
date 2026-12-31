//! Boxcar: the app around the link.
//!
//! The logic is in `boxcar_screen`; `bridge` is what the screen can call, and
//! `computer` or `phone` is the platform behind it.

use std::sync::Arc;

use boxcar_screen::Screen;
use tauri::Manager;

mod bridge;
#[cfg(desktop)]
mod computer;
mod drives;
#[cfg(desktop)]
mod neighbours;
#[cfg(mobile)]
mod phone;
#[cfg(desktop)]
mod reveal;
mod setup;
mod update;

#[cfg(desktop)]
use computer as device;
#[cfg(mobile)]
use phone as device;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // The AppImage's start script picks a light GTK theme unless the system is
    // dark. Boxcar is dark only, and so are its file choosers. Set here, before
    // GTK starts and while there is one thread.
    #[cfg(target_os = "linux")]
    std::env::set_var("GTK_THEME", "Adwaita:dark");

    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_link::init())
        .plugin(tauri_plugin_files::init());

    #[cfg(target_os = "android")]
    let builder = builder
        .plugin(setup::link_plugin())
        .plugin(setup::files_plugin());

    // Registered first: a second start hands its files to this one and ends.
    #[cfg(desktop)]
    let builder = builder
        .plugin(tauri_plugin_single_instance::init(|app, args, cwd| {
            computer::handed(app, args.into_iter().skip(1).map(Into::into), cwd.as_ref());
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(boxcar_hotspot::Hotspot)
        // Files and folders dropped on the window go on the train. The paths
        // come from the system, not from the page.
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::DragDrop(tauri::DragDropEvent::Drop { paths, .. }) = event {
                computer::dropped(window.app_handle(), paths.clone());
            }
        });

    // The transfer's commands are in `bridge`; these are about the app itself.
    let transfer = bridge::handler();
    let app: fn(tauri::ipc::Invoke) -> bool = tauri::generate_handler![
        setup::setup_check,
        setup::setup_run,
        update::update_check,
        update::update_install,
        update::update_settings_get,
        update::update_settings_set
    ];

    builder
        .setup(|app| {
            let (platform, device) = device::platform(app.handle())?;
            app.manage(Screen::new(platform));
            let device: Arc<dyn bridge::Device> = Arc::new(device);
            app.manage(device);
            app.manage(Arc::new(bridge::Waiting::default()));
            app.manage(update::Offered::default());
            Ok(())
        })
        .invoke_handler(move |invoke| {
            if invoke.message.command().starts_with("bridge_") {
                transfer(invoke)
            } else {
                app(invoke)
            }
        })
        .build(tauri::generate_context!())
        .expect("error while running Boxcar")
        .run(|_app, _event| {
            #[cfg(desktop)]
            if let tauri::RunEvent::Exit = _event {
                computer::closing(_app);
            }
        });
}
