//! In-app updates.
//!
//! The app reads `latest.json` from the `feed` branch (docs/RELEASE.md). On
//! Windows and the AppImage the Tauri updater installs; on Android the APK is
//! downloaded here, checked against the pinned key and handed to Android's
//! installer. Nothing is installed except by `update_install`, and nothing
//! uses the internet while the Boxcar link is up.

// Parts of this are only used on one kind of device, and tested on computers.
#![allow(dead_code)]

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use base64::Engine as _;
use boxcar_screen::{Link, Screen, View};
use minisign_verify::{PublicKey, Signature};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Manager, State};

const RELEASES: &str = "https://github.com/PABLO-EXT0/Boxcar/releases/latest";
const LINKED: &str = "Disconnect from the other device first: updates never use the Boxcar link.";
const MAX_FEED: usize = 256 * 1024;
const MAX_PACKAGE: usize = 500 * 1024 * 1024;

#[derive(Debug, Deserialize)]
struct Feed {
    version: String,
    #[serde(default)]
    notes: String,
    platforms: HashMap<String, Package>,
}

#[derive(Clone, Debug, Deserialize)]
struct Package {
    url: String,
    signature: String,
    sha256: Option<String>,
}

/// A newer version this device can be given.
#[derive(Clone, Debug)]
pub struct Offer {
    version: String,
    notes: String,
    package: Package,
}

/// What the last check found. Install takes only this.
#[derive(Default)]
pub struct Offered(Mutex<Option<Offer>>);

impl Offered {
    fn set(&self, offer: Option<Offer>) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = offer;
    }

    fn get(&self) -> Option<Offer> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// The feed's offer for `platform`, or `None` if it is not newer than `current`.
fn offer(json: &[u8], platform: &str, current: &str) -> Result<Option<Offer>, String> {
    let bad = |what: &str| format!("The update list could not be read ({what}).");
    let mut feed: Feed = serde_json::from_slice(json).map_err(|e| bad(&e.to_string()))?;
    let version = semver::Version::parse(&feed.version).map_err(|_| bad("bad version"))?;
    let current = semver::Version::parse(current).map_err(|_| bad("bad app version"))?;
    if version <= current {
        return Ok(None);
    }
    let package = feed
        .platforms
        .remove(platform)
        .ok_or_else(|| bad("nothing for this device"))?;
    if !package.url.starts_with("https://") {
        return Err(bad("unsafe address"));
    }
    Ok(Some(Offer {
        version: feed.version,
        notes: feed.notes,
        package,
    }))
}

/// Checks a download against the pinned key and the feed. The signature must
/// also name the offered version, so an old package cannot be passed off as new.
/// `pubkey` and `signature` are base64-wrapped minisign text, as Tauri writes.
fn verify(
    data: &[u8],
    pubkey: &str,
    signature: &str,
    version: &str,
    sha256: Option<&str>,
) -> Result<(), String> {
    let fail = || "The download failed its safety check and was not installed.".to_owned();
    let unwrap = |wrapped: &str| {
        base64::engine::general_purpose::STANDARD
            .decode(wrapped.trim())
            .ok()
            .and_then(|b| String::from_utf8(b).ok())
            .ok_or_else(fail)
    };
    if let Some(expected) = sha256 {
        let actual: String = Sha256::digest(data)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        if !actual.eq_ignore_ascii_case(expected.trim()) {
            return Err(fail());
        }
    }
    let key = PublicKey::decode(&unwrap(pubkey)?).map_err(|_| fail())?;
    let signature = Signature::decode(&unwrap(signature)?).map_err(|_| fail())?;
    key.verify(data, &signature, false).map_err(|_| fail())?;
    let signed = signature
        .trusted_comment()
        .split('\t')
        .find_map(|field| field.strip_prefix("version:"));
    if signed != Some(version) {
        return Err(fail());
    }
    Ok(())
}

fn link_up(view: &View) -> bool {
    view.network.is_some() || view.joined || view.reconnecting || view.link != Link::Off
}

/// Runs `work`, giving it up as soon as the Boxcar link comes up.
async fn off_link<T>(
    app: &AppHandle,
    work: impl std::future::Future<Output = Result<T, String>>,
) -> Result<T, String> {
    let screen = Arc::clone(app.state::<Arc<Screen>>().inner());
    if link_up(&screen.view()) {
        return Err(LINKED.into());
    }
    let watch = async {
        while !link_up(&screen.view()) {
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    };
    tokio::pin!(work, watch);
    std::future::poll_fn(|cx| {
        use std::future::Future as _;
        use std::task::Poll;
        if watch.as_mut().poll(cx).is_ready() {
            return Poll::Ready(Err(LINKED.to_owned()));
        }
        work.as_mut().poll(cx)
    })
    .await
}

async fn fetch(url: &str, limit: usize) -> Result<Vec<u8>, String> {
    let fail = |e: reqwest::Error| {
        format!(
            "Could not reach the update server. Check the internet connection ({}).",
            e.without_url()
        )
    };
    let client = reqwest::Client::builder()
        .https_only(true)
        .user_agent("boxcar-updater")
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(30))
        .build()
        .map_err(fail)?;
    let mut response = client
        .get(url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(fail)?;
    let mut data = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(fail)? {
        if data.len() + chunk.len() > limit {
            return Err("The update server sent too much.".into());
        }
        data.extend_from_slice(&chunk);
    }
    Ok(data)
}

fn config(app: &AppHandle, name: &str) -> Result<String, String> {
    let updater = app.config().plugins.0.get("updater");
    let value = updater.and_then(|u| match name {
        "endpoint" => u.get("endpoints")?.get(0),
        _ => u.get(name),
    });
    value
        .and_then(|v| v.as_str())
        .map(str::to_owned)
        .ok_or_else(|| "This build has no update settings.".into())
}

fn platform() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

#[derive(Serialize)]
pub struct Check {
    available: bool,
    version: String,
    notes: String,
}

/// Asks the feed for a newer version. Installs nothing.
#[tauri::command]
pub async fn update_check(app: AppHandle, offered: State<'_, Offered>) -> Result<Check, String> {
    offered.set(None);
    let url = config(&app, "endpoint")?;
    let current = app.package_info().version.to_string();
    let json = off_link(&app, fetch(&url, MAX_FEED)).await?;
    let found = offer(&json, &platform(), &current)?;
    offered.set(found.clone());
    Ok(match found {
        Some(o) => Check {
            available: true,
            version: o.version,
            notes: o.notes,
        },
        None => Check {
            available: false,
            version: current,
            notes: String::new(),
        },
    })
}

#[derive(Serialize)]
pub struct Installed {
    ok: bool,
    message: String,
}

/// Downloads and installs what the last check offered. Only the user's Install
/// button calls this.
#[tauri::command]
pub async fn update_install(
    app: AppHandle,
    offered: State<'_, Offered>,
) -> Result<Installed, String> {
    let result = match offered.get() {
        Some(offer) => install(&app, &offer).await,
        None => Err("Check for updates first.".into()),
    };
    Ok(match result {
        Ok(message) => Installed { ok: true, message },
        Err(message) => Installed { ok: false, message },
    })
}

#[cfg(desktop)]
async fn install(app: &AppHandle, offer: &Offer) -> Result<String, String> {
    use tauri_plugin_updater::UpdaterExt;

    // A .deb or a hand-made build cannot be replaced from inside.
    #[cfg(target_os = "linux")]
    if app.env().appimage.is_none() {
        return Err(format!(
            "This copy does not update itself. Download the new .deb from {RELEASES} and install it."
        ));
    }
    let fail = |e: tauri_plugin_updater::Error| format!("The update did not install ({e}).");
    let (update, bytes) = off_link(app, async {
        let update = app
            .updater()
            .map_err(fail)?
            .check()
            .await
            .map_err(fail)?
            .filter(|u| u.version == offer.version)
            .ok_or("The update changed. Check for updates again.")?;
        // Verifies the signature and the signed version.
        let bytes = update.download(|_, _| {}, || {}).await.map_err(fail)?;
        Ok((update, bytes))
    })
    .await?;
    tauri::async_runtime::spawn_blocking(move || update.install(bytes))
        .await
        .map_err(|e| e.to_string())?
        .map_err(fail)?;
    Ok("Installed. Close Boxcar and open it again.".into())
}

#[cfg(mobile)]
async fn install(app: &AppHandle, offer: &Offer) -> Result<String, String> {
    use tauri_plugin_files::FilesExt;

    let pubkey = config(app, "pubkey")?;
    let sha256 = offer
        .package
        .sha256
        .as_deref()
        .ok_or("The update list has no checksum for this phone.")?;
    let data = off_link(app, fetch(&offer.package.url, MAX_PACKAGE)).await?;
    verify(
        &data,
        &pubkey,
        &offer.package.signature,
        &offer.version,
        Some(sha256),
    )?;
    // The app's own cache: no other app can swap the file after the check.
    let dir = app.path().app_cache_dir().map_err(|e| e.to_string())?;
    let path = dir.join("update.apk");
    std::fs::create_dir_all(&dir)
        .and_then(|()| std::fs::write(&path, &data))
        .map_err(|e| format!("The update could not be saved ({e})."))?;
    let handle = app.clone();
    let started = tauri::async_runtime::spawn_blocking(move || handle.files().install_apk(&path))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("Android's installer did not open ({e})."))?;
    if started {
        Ok("Follow Android's prompt to finish.".into())
    } else {
        Err(
            "Allow Boxcar to install apps on the page that opened, then press Install again."
                .into(),
        )
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    auto_check: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { auto_check: true }
    }
}

/// A missing file means the default. A damaged one means off: it may have said
/// so, and the automatic check is the only unasked use of the internet.
fn load(path: &Path) -> Settings {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or(Settings { auto_check: false }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Settings::default(),
        Err(_) => Settings { auto_check: false },
    }
}

fn save(path: &Path, settings: Settings) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, serde_json::to_vec(&settings)?)
}

fn settings_path(app: &AppHandle) -> Result<std::path::PathBuf, String> {
    let dir = app.path().app_config_dir().map_err(|e| e.to_string())?;
    Ok(dir.join("update.json"))
}

/// The screen calls `update_check` at start only if `autoCheck` is on.
#[tauri::command]
pub fn update_settings_get(app: AppHandle) -> Result<Settings, String> {
    Ok(load(&settings_path(&app)?))
}

#[tauri::command]
pub fn update_settings_set(app: AppHandle, auto_check: bool) -> Result<Settings, String> {
    let settings = Settings { auto_check };
    save(&settings_path(&app)?, settings)
        .map_err(|e| format!("The setting was not saved ({e})."))?;
    Ok(settings)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Made with `tauri signer sign --app-version 0.2.0` and a throwaway key.
    const DATA: &[u8] = b"boxcar test package\n";
    const KEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IEI2Qzk0NkZCM0E3MDUzMjgKUldRb1UzQTYrMGJKdHRpVXFrOHJqRHZzZHZGNDJvNlNDZnQyNmhGQnJpck1YSWtLamRLekw4RmIK";
    const SIG: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHRhdXJpIHNlY3JldCBrZXkKUlVRb1UzQTYrMGJKdGozSmNLRHV4akpIK0w0NVhMdThDcW5qYlBDcm5wZmhFclhGcHZxUHVCMmE0YjNWeS94cy8rbTB4a2IvYlBIODBGdHVXbnBvUFpQY0VnR1Z0aUlZQmdJPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzk4MDU5MjI1CWZpbGU6cGtnLmJpbgl2ZXJzaW9uOjAuMi4wCktWL0YrbDk0OUZwdmp5c3h5dEZRKzZQYmg2RTg3UEdGYnYyMmlyNkFBeS81bzc4VkFwUENtSHRwZ0NuMWwzSVVSUUZCdWxYK3h4bjBzU2JqZXhSeUFnPT0K";

    const FEED: &str = r#"{
        "version": "0.2.0",
        "notes": "- faster",
        "pub_date": "2026-12-23T00:00:00Z",
        "platforms": {
            "android-aarch64": {"url": "https://example.invalid/a.apk", "signature": "s", "sha256": "ab"}
        }
    }"#;

    #[test]
    fn reads_the_feed() {
        let found = offer(FEED.as_bytes(), "android-aarch64", "0.1.9")
            .unwrap()
            .unwrap();
        assert_eq!(
            (found.version.as_str(), found.notes.as_str()),
            ("0.2.0", "- faster")
        );
        assert_eq!(found.package.sha256.as_deref(), Some("ab"));
    }

    #[test]
    fn offers_only_newer_versions() {
        for current in ["0.2.0", "0.10.0"] {
            assert!(offer(FEED.as_bytes(), "android-aarch64", current)
                .unwrap()
                .is_none());
        }
    }

    #[test]
    fn refuses_a_bad_feed() {
        assert!(offer(b"<html>", "android-aarch64", "0.1.0").is_err());
        assert!(offer(FEED.as_bytes(), "linux-x86_64", "0.1.0").is_err());
        let http = FEED.replace("https://", "http://");
        assert!(offer(http.as_bytes(), "android-aarch64", "0.1.0").is_err());
    }

    fn sum() -> String {
        Sha256::digest(DATA)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    #[test]
    fn accepts_a_signed_package() {
        verify(DATA, KEY, SIG, "0.2.0", None).unwrap();
        verify(DATA, KEY, SIG, "0.2.0", Some(&sum())).unwrap();
    }

    #[test]
    fn rejects_a_tampered_package() {
        let mut bad = DATA.to_vec();
        bad[0] ^= 1;
        assert!(verify(&bad, KEY, SIG, "0.2.0", None).is_err());
        assert!(verify(&bad, KEY, SIG, "0.2.0", Some(&sum())).is_err());
        assert!(verify(DATA, KEY, SIG, "0.2.0", Some("00")).is_err());
    }

    #[test]
    fn rejects_another_version_or_key() {
        assert!(verify(DATA, KEY, SIG, "0.3.0", None).is_err());
        // The app's real key did not sign this.
        let config: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let pinned = config["plugins"]["updater"]["pubkey"].as_str().unwrap();
        assert!(PublicKey::decode(
            &String::from_utf8(
                base64::engine::general_purpose::STANDARD
                    .decode(pinned)
                    .unwrap()
            )
            .unwrap()
        )
        .is_ok());
        assert!(verify(DATA, pinned, SIG, "0.2.0", None).is_err());
    }

    #[test]
    fn keeps_the_auto_check_setting() {
        let dir = std::env::temp_dir().join(format!("boxcar-update-{}", std::process::id()));
        let path = dir.join("update.json");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(load(&path).auto_check);
        save(&path, Settings { auto_check: false }).unwrap();
        assert!(!load(&path).auto_check);
        std::fs::write(&path, "junk").unwrap();
        assert!(!load(&path).auto_check);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
