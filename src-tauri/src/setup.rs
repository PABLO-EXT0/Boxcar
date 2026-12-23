//! What the app needs on this device and, after one click, getting it.
//!
//! `setup_check` and `setup_run` are the whole interface for a screen. On a
//! computer the work is in `boxcar_hotspot::setup`; on Android it is asking for
//! permissions.

use serde::Serialize;

/// The port the hotspot opens the firewall for is the one the app listens on.
#[cfg(desktop)]
const _: () = assert!(boxcar_hotspot::PORT == boxcar_pairing::DEFAULT_PORT);

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Check {
    /// What is missing, in words for the person. Empty when all is well.
    missing: Vec<String>,
    /// Whether `setup_run` can do something about it.
    can_install: bool,
    /// Steps and explanations. Lines indented by four spaces are commands, to
    /// be offered for copying.
    manual: String,
}

#[derive(Serialize)]
pub struct Done {
    ok: bool,
    message: String,
}

#[cfg(desktop)]
mod device {
    use boxcar_hotspot::setup;
    use tauri::AppHandle;

    use super::{Check, Done};

    pub async fn check(_app: AppHandle) -> Result<Check, String> {
        let report = tauri::async_runtime::spawn_blocking(setup::check)
            .await
            .map_err(|e| e.to_string())?;
        Ok(Check {
            missing: report.missing,
            can_install: report.can_install,
            manual: report.manual,
        })
    }

    pub async fn run(_app: AppHandle) -> Result<Done, String> {
        let outcome = tauri::async_runtime::spawn_blocking(setup::install)
            .await
            .map_err(|e| e.to_string())?;
        Ok(Done {
            ok: outcome.ok,
            message: outcome.message,
        })
    }
}

#[cfg(target_os = "android")]
mod device {
    use std::collections::HashMap;

    use serde::Serialize;
    use tauri::{
        plugin::{Builder, PluginHandle, TauriPlugin},
        AppHandle, Manager, Wry,
    };

    use super::{Check, Done};

    /// The link and files plugins' Kotlin classes, reached a second time for
    /// the permission questions every Tauri plugin answers.
    struct LinkPermissions(PluginHandle<Wry>);
    struct FilePermissions(PluginHandle<Wry>);

    pub fn link_plugin() -> TauriPlugin<Wry> {
        Builder::new("setup-link")
            .setup(|app, api| {
                let handle = api.register_android_plugin("com.boxcar.link", "LinkPlugin")?;
                app.manage(LinkPermissions(handle));
                Ok(())
            })
            .build()
    }

    pub fn files_plugin() -> TauriPlugin<Wry> {
        Builder::new("setup-files")
            .setup(|app, api| {
                let handle = api.register_android_plugin("com.boxcar.files", "FilesPlugin")?;
                app.manage(FilePermissions(handle));
                Ok(())
            })
            .build()
    }

    struct Wanted {
        /// The plugin's name for it.
        alias: &'static str,
        /// The first Android version (API level) that asks.
        since: u32,
        what: &'static str,
    }

    const LINK: Wanted = Wanted {
        alias: "localNetwork",
        since: 37,
        what: "Permission to reach your computer over its Wi-Fi network. Android calls this \"local network\" or \"Nearby devices\"; without it nothing can be sent",
    };
    const FILES: Wanted = Wanted {
        alias: "notifications",
        since: 33,
        what: "Permission to show a notification while a file moves, so you can see it and Android keeps Boxcar running",
    };

    #[derive(Serialize)]
    struct Ask {
        permissions: Vec<&'static str>,
    }

    fn api_level() -> u32 {
        std::process::Command::new("getprop")
            .arg("ro.build.version.sdk")
            .output()
            .ok()
            .and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse().ok())
            .unwrap_or(0)
    }

    /// The permissions not yet given, and whether Android will still ask.
    async fn ungiven(app: &AppHandle) -> Result<Vec<(&'static Wanted, bool)>, String> {
        let level = api_level();
        let mut found = Vec::new();
        for (wanted, plugin) in [
            (&LINK, &app.state::<LinkPermissions>().0),
            (&FILES, &app.state::<FilePermissions>().0),
        ] {
            if level < wanted.since {
                continue;
            }
            let states: HashMap<String, String> = plugin
                .run_mobile_plugin_async("checkPermissions", ())
                .await
                .map_err(|e| e.to_string())?;
            match states.get(wanted.alias).map(String::as_str) {
                Some("granted") => {}
                state => found.push((wanted, state != Some("denied"))),
            }
        }
        Ok(found)
    }

    const BY_HAND: &str = "Open the phone's Settings, then Apps, Boxcar, Permissions, and allow what is listed above.";

    pub async fn check(app: AppHandle) -> Result<Check, String> {
        let found = ungiven(&app).await?;
        let can_install = found.iter().any(|(_, asks)| *asks);
        let manual = if found.is_empty() {
            String::new()
        } else if can_install {
            "Press the button, then choose Allow when Android asks.".into()
        } else {
            BY_HAND.into()
        };
        Ok(Check {
            missing: found.iter().map(|(w, _)| w.what.to_owned()).collect(),
            can_install,
            manual,
        })
    }

    pub async fn run(app: AppHandle) -> Result<Done, String> {
        for (wanted, asks) in ungiven(&app).await? {
            if !asks {
                continue;
            }
            let plugin = if wanted.alias == LINK.alias {
                &app.state::<LinkPermissions>().0
            } else {
                &app.state::<FilePermissions>().0
            };
            let _: HashMap<String, String> = plugin
                .run_mobile_plugin_async(
                    "requestPermissions",
                    Ask {
                        permissions: vec![wanted.alias],
                    },
                )
                .await
                .map_err(|e| e.to_string())?;
        }
        let ok = ungiven(&app).await?.is_empty();
        let message = if ok { "All set." } else { BY_HAND };
        Ok(Done {
            ok,
            message: message.to_owned(),
        })
    }
}

#[cfg(all(mobile, not(target_os = "android")))]
mod device {
    use tauri::AppHandle;

    use super::{Check, Done};

    pub async fn check(_app: AppHandle) -> Result<Check, String> {
        Ok(Check {
            missing: Vec::new(),
            can_install: false,
            manual: String::new(),
        })
    }

    pub async fn run(_app: AppHandle) -> Result<Done, String> {
        Ok(Done {
            ok: true,
            message: String::new(),
        })
    }
}

#[cfg(target_os = "android")]
pub use device::{files_plugin, link_plugin};

#[tauri::command]
pub async fn setup_check(app: tauri::AppHandle) -> Result<Check, String> {
    device::check(app).await
}

#[tauri::command]
pub async fn setup_run(app: tauri::AppHandle) -> Result<Done, String> {
    device::run(app).await
}
