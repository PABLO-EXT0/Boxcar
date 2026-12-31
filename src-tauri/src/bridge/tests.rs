//! A computer and a phone on 127.0.0.1, each a Tauri app (with the mock
//! window) driven only through the commands the screen calls.

use std::fs;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use boxcar_engine::StdStore;
use boxcar_pairing::Store;
use boxcar_screen::{Entry, Platform, Screen, Side};
use serde_json::{json, Value};
use tauri::test::{mock_builder, mock_context, noop_assets, MockRuntime, INVOKE_KEY};
use tauri::{Manager, WebviewWindow};
use tauri_plugin_files::{Picked, PickedFile};
use tokio::net::TcpStream;

use super::{Details, Device, Status, Task};
use crate::drives::Drive;

/// Stands in for the pickers and the Wi-Fi: folders from disk, loopback.
struct Loopback {
    /// What the next pick returns.
    pick: Mutex<Vec<PathBuf>>,
    /// What another app has just given.
    shared: Mutex<Vec<PathBuf>>,
    /// Where the computer listens, once it does.
    address: Arc<Mutex<Option<SocketAddr>>>,
}

fn list(path: &Path, dirs: Vec<String>, out: &mut Vec<PickedFile>) {
    let name = path.file_name().unwrap().to_str().unwrap().to_owned();
    if path.is_dir() {
        let mut inner = dirs;
        inner.push(name);
        for entry in fs::read_dir(path).unwrap() {
            list(&entry.unwrap().path(), inner.clone(), out);
        }
    } else {
        out.push(PickedFile {
            id: path.to_str().unwrap().to_owned(),
            name,
            dirs,
            size: Some(fs::metadata(path).unwrap().len()),
        });
    }
}

impl Device for Loopback {
    fn take_shared(&self) -> Picked {
        let mut files = Vec::new();
        for path in std::mem::take(&mut *self.shared.lock().unwrap()) {
            list(&path, Vec::new(), &mut files);
        }
        Picked { files, skipped: 0 }
    }

    fn pick(&self, _folders: bool) -> Result<Picked, String> {
        let mut files = Vec::new();
        for path in self.pick.lock().unwrap().iter() {
            list(path, Vec::new(), &mut files);
        }
        Ok(Picked { files, skipped: 0 })
    }

    fn drives(&self) -> Vec<Drive> {
        vec![Drive {
            name: "storage".into(),
            path: "/mnt/storage".into(),
        }]
    }

    fn pick_in(&self, folders: bool, folder: &Path) -> Result<Picked, String> {
        assert_eq!(folder, Path::new("/mnt/storage"));
        self.pick(folders)
    }

    fn host(&self, screen: Arc<Screen>) -> Task {
        let address = self.address.clone();
        Box::pin(async move {
            let local = screen.listen("127.0.0.1:0".parse().unwrap()).await?;
            *address.lock().unwrap() = Some(local);
            Ok(())
        })
    }

    fn join(&self, screen: Arc<Screen>, details: Option<Details>) -> Task {
        let address = self.address.clone();
        Box::pin(async move {
            let details = details.ok_or("no details")?;
            let to = address.lock().unwrap().ok_or("not listening")?;
            let socket = TcpStream::connect(to).await.map_err(|e| e.to_string())?;
            screen.connect(socket, &details.code).await
        })
    }

    fn disconnect(&self, screen: Arc<Screen>) -> Task {
        Box::pin(async move {
            screen.disconnect().await;
            Ok(())
        })
    }

    fn status(&self, entries: &[Entry]) -> Vec<Status> {
        entries.iter().map(|_| Status::default()).collect()
    }

    fn open(&self, _entry: &Entry) -> Result<(), String> {
        Ok(())
    }

    fn show(&self, _entry: &Entry) -> Result<(), String> {
        Ok(())
    }
}

struct App {
    window: WebviewWindow<MockRuntime>,
    device: Arc<Loopback>,
    // Keeps the app alive.
    _app: tauri::App<MockRuntime>,
}

impl App {
    fn new(dir: &Path, me: Side, address: Arc<Mutex<Option<SocketAddr>>>) -> Self {
        let store = Arc::new(StdStore::new(dir.join("received")));
        fs::create_dir_all(dir).unwrap();
        let screen = Screen::new(Platform {
            me,
            kind: if me == Side::Pc {
                boxcar_screen::DeviceKind::Computer
            } else {
                boxcar_screen::DeviceKind::Phone
            },
            identity: Store::open(dir.join("identity.json"), "x").unwrap(),
            source: store.clone(),
            sink: store,
            folder: "received".into(),
            settings: None,
            history: Some(dir.join("history.json")),
            keep: Arc::new(|key, up| key.ancestors().nth(up)?.to_str().map(str::to_owned)),
            awake: Box::new(|_| {}),
            redial: None,
            note: Arc::new(|| None),
        });
        let device = Arc::new(Loopback {
            pick: Mutex::default(),
            shared: Mutex::default(),
            address,
        });
        let app = mock_builder()
            .invoke_handler(super::handler())
            .build(mock_context(noop_assets()))
            .unwrap();
        app.manage(screen);
        app.manage::<Arc<dyn Device>>(device.clone());
        app.manage(Arc::new(super::Waiting::default()));
        let window = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .unwrap();
        Self {
            window,
            device,
            _app: app,
        }
    }

    async fn call(&self, command: &str, args: Value) -> Result<Value, String> {
        let window = self.window.clone();
        let request = tauri::webview::InvokeRequest {
            cmd: command.into(),
            callback: tauri::ipc::CallbackFn(0),
            error: tauri::ipc::CallbackFn(1),
            url: "tauri://localhost".parse().unwrap(),
            body: tauri::ipc::InvokeBody::Json(args),
            headers: Default::default(),
            invoke_key: INVOKE_KEY.to_string(),
        };
        tokio::task::spawn_blocking(move || {
            tauri::test::get_ipc_response(&window, request)
                .map(|body| body.deserialize::<Value>().unwrap())
                .map_err(|e| e.to_string())
        })
        .await
        .unwrap()
    }

    async fn until(&self, what: impl Fn(&Value) -> bool) -> Value {
        for _ in 0..3_000 {
            let view = self.call("bridge_view", json!({})).await.unwrap();
            if what(&view) {
                return view;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!(
            "timed out: {}",
            self.call("bridge_view", json!({})).await.unwrap()
        );
    }

    async fn send_to(&self, other: &App, paths: &[PathBuf], files: usize) {
        *self.device.pick.lock().unwrap() = paths.to_vec();
        self.call("bridge_add", json!({ "folders": true }))
            .await
            .unwrap();
        self.call("bridge_start", json!({})).await.unwrap();
        for app in [self, other] {
            let view = app.until(|v| v["run"] == "done").await;
            assert_eq!(view["outcome"]["title"], format!("All {files} arrived"));
        }
        self.call("bridge_clear", json!({})).await.unwrap();
        other.call("bridge_clear", json!({})).await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn folders_go_both_ways_through_the_commands() {
    let tmp = tempfile::tempdir().unwrap();
    let address = Arc::default();
    let laptop = App::new(&tmp.path().join("laptop"), Side::Pc, Arc::clone(&address));
    let phone = App::new(&tmp.path().join("phone"), Side::Phone, address);

    laptop.call("bridge_host", json!({})).await.unwrap();
    let view = laptop.call("bridge_view", json!({})).await.unwrap();
    let code = view["pairing"]["code"].as_str().unwrap().to_owned();
    phone
        .call(
            "bridge_connect",
            json!({ "details": { "name": "n", "password": "p", "code": code } }),
        )
        .await
        .unwrap();
    laptop.until(|v| v["link"] == "on").await;

    let source = tmp.path().join("source");
    let files = ["Trip/a.jpg", "Trip/day 2/b.jpg", "Music/c.mp3"];
    for (n, file) in files.iter().enumerate() {
        let path = source.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, vec![n as u8 + 1; (n + 1) << 20]).unwrap();
    }
    let folders = [source.join("Trip"), source.join("Music")];
    for (from, to, into) in [
        (&laptop, &phone, "phone/received"),
        (&phone, &laptop, "laptop/received"),
    ] {
        from.send_to(to, &folders, 3).await;
        for file in files {
            assert_eq!(
                fs::read(source.join(file)).unwrap(),
                fs::read(tmp.path().join(into).join(file)).unwrap(),
                "{into}/{file}"
            );
        }
    }
    phone.call("bridge_disconnect", json!({})).await.unwrap();
    laptop.call("bridge_disconnect", json!({})).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn files_from_other_apps_wait_on_the_train() {
    let tmp = tempfile::tempdir().unwrap();
    let phone = App::new(&tmp.path().join("phone"), Side::Phone, Arc::default());
    let file = tmp.path().join("clip.mp4");
    fs::write(&file, b"abc").unwrap();
    *phone.device.shared.lock().unwrap() = vec![file];
    let got = phone.call("bridge_take_shared", json!({})).await.unwrap();
    assert_eq!(got["added"], 1);
    // On the train, and nothing has set off by itself.
    let view = phone.call("bridge_view", json!({})).await.unwrap();
    assert_eq!(view["run"], "idle");
    assert_eq!(view["lots"].as_array().unwrap().len(), 1);
    let again = phone.call("bridge_take_shared", json!({})).await.unwrap();
    assert_eq!(again["added"], 0);
    // Nothing on the shelf, so nothing to hand on.
    let refused = phone
        .call("bridge_hand_to", json!({ "ids": [1], "app": "sleeve" }))
        .await;
    assert!(refused.is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_picker_opens_only_on_a_listed_drive() {
    let tmp = tempfile::tempdir().unwrap();
    let laptop = App::new(&tmp.path().join("laptop"), Side::Pc, Arc::default());
    let drives = laptop.call("bridge_drives", json!({})).await.unwrap();
    assert_eq!(
        drives,
        json!([{ "name": "storage", "path": "/mnt/storage" }])
    );

    fs::write(tmp.path().join("a.txt"), b"a").unwrap();
    *laptop.device.pick.lock().unwrap() = vec![tmp.path().join("a.txt")];
    let add = |drive: &str| json!({ "folders": false, "drive": drive });
    let refused = laptop.call("bridge_add", add("/etc")).await.unwrap_err();
    assert!(refused.contains("not there"), "{refused}");
    laptop
        .call("bridge_add", add("/mnt/storage"))
        .await
        .unwrap();
    let view = laptop.call("bridge_view", json!({})).await.unwrap();
    assert_eq!(view["lots"].as_array().unwrap().len(), 1);
}
