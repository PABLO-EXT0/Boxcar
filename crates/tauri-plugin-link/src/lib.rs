//! The phone side of the link: joins the Wi-Fi network the laptop makes, or
//! hosts one that another device joins.
//!
//! See the README. On computers there is nothing to join or host here.

use tauri::{
    plugin::{Builder, TauriPlugin},
    Manager, Runtime,
};

mod commands;
mod error;
mod host;
mod state;

#[cfg(not(target_os = "android"))]
mod desktop;
#[cfg(target_os = "android")]
mod mobile;

#[cfg(not(target_os = "android"))]
pub use desktop::Link;
#[cfg(target_os = "android")]
pub use mobile::Link;

pub use error::Error;
pub use host::{HostEvent, HostInfo, HostRequest, HostStatus};
pub use state::{JoinRequest, LinkEvent, LinkInfo, Status};

/// Reaches the plugin from an `AppHandle` or a window.
pub trait LinkExt<R: Runtime> {
    fn link(&self) -> &Link<R>;
}

impl<R: Runtime, T: Manager<R>> LinkExt<R> for T {
    fn link(&self) -> &Link<R> {
        self.state::<Link<R>>().inner()
    }
}

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    // Commands not listed here (scan, the listener and permission ones) go to Kotlin.
    Builder::new("link")
        .invoke_handler(tauri::generate_handler![
            commands::join,
            commands::leave,
            commands::status,
            commands::host,
            commands::unhost,
            commands::host_status
        ])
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
