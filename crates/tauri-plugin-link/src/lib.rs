//! The phone side of the link: joins the Wi-Fi network the laptop makes.
//!
//! A stub: nothing is joined yet. On computers there is nothing to join.

use tauri::{
    plugin::{Builder, TauriPlugin},
    Manager, Runtime,
};

#[cfg(not(target_os = "android"))]
mod desktop;
#[cfg(target_os = "android")]
mod mobile;

#[cfg(not(target_os = "android"))]
pub use desktop::Link;
#[cfg(target_os = "android")]
pub use mobile::Link;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("joining a network is only possible on Android")]
    Unsupported,
}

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
    Builder::new("link")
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
