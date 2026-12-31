//! Opening what is on the shelf, on a computer. Names were chosen by the other
//! device, so only documents and media are handed to their program; everything
//! else can only be shown in its folder. Nothing goes through a shell.

use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use boxcar_screen::{openable, Entry};

use crate::bridge::Status;

/// The path an entry stands for. A received one is always below `root`.
fn locate(root: &Path, entry: &Entry) -> Option<PathBuf> {
    let at = Path::new(entry.at.as_deref()?);
    if entry.sent {
        at.is_absolute().then(|| at.to_path_buf())
    } else {
        let plain = at.components().all(|c| matches!(c, Component::Normal(_)));
        (plain && at.components().next().is_some()).then(|| root.join(at))
    }
}

#[cfg(unix)]
fn executable(meta: &fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn executable(_: &fs::Metadata) -> bool {
    false
}

/// A received file or folder that is still there.
pub fn received(root: &Path, entry: &Entry) -> Option<PathBuf> {
    (!entry.sent)
        .then(|| locate(root, entry))
        .flatten()
        .filter(|p| p.exists())
}

/// What "Open" may hand to the system: a folder, or a harmless file. A link is
/// judged by what it points to.
fn to_open(path: &Path, folder: bool) -> Option<PathBuf> {
    let meta = fs::metadata(path).ok()?;
    if folder {
        return meta.is_dir().then(|| path.to_path_buf());
    }
    let real = fs::canonicalize(path).ok()?;
    let safe = |p: &Path| {
        p.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| openable(n, executable(&meta)))
    };
    (meta.is_file() && safe(path) && safe(&real)).then(|| path.to_path_buf())
}

pub fn status(root: &Path, entry: &Entry) -> Status {
    let path = locate(root, entry).filter(|p| p.exists());
    let Some(path) = path else {
        return Status::gone(entry.at.is_some());
    };
    let open = to_open(&path, entry.folder).is_some();
    Status {
        there: true,
        open,
        show: true,
        note: (!open).then(|| "Not opened from here, to be safe.".into()),
    }
}

fn run(mut command: Command) -> Result<(), String> {
    // Boxcar's own dark theme is not for the program that opens.
    command.env_remove("GTK_THEME");
    let mut child = command
        .spawn()
        .map_err(|e| format!("That could not be opened ({e})."))?;
    // Collect it when it ends, without waiting here.
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// Explorer reads commas in its own way, so the path is always quoted. A
/// Windows path cannot hold a quote.
#[cfg(windows)]
fn explorer(before: &str, path: &Path) -> Command {
    use std::os::windows::process::CommandExt;
    let mut command = Command::new("explorer");
    let mut arg = std::ffi::OsString::from(before);
    arg.push("\"");
    arg.push(path);
    arg.push("\"");
    command.raw_arg(arg);
    command
}

#[cfg(windows)]
fn launch(path: &Path) -> Result<(), String> {
    run(explorer("", path))
}

#[cfg(not(windows))]
fn launch(path: &Path) -> Result<(), String> {
    let mut command = Command::new("xdg-open");
    command.arg(path);
    run(command)
}

#[cfg(windows)]
fn select(path: &Path) -> Result<(), String> {
    run(explorer("/select,", path))
}

/// A `file://` address with everything unusual escaped.
#[cfg(not(windows))]
fn address(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut out = String::from("file://");
    for &b in path.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Asks the file manager to show the item selected; where none answers, opens
/// the folder it is in.
#[cfg(not(windows))]
fn select(path: &Path) -> Result<(), String> {
    let shown = Command::new("dbus-send")
        .args([
            "--session",
            "--print-reply",
            "--dest=org.freedesktop.FileManager1",
            "--type=method_call",
            "/org/freedesktop/FileManager1",
            "org.freedesktop.FileManager1.ShowItems",
        ])
        .arg(format!("array:string:{}", address(path)))
        .arg("string:")
        .output()
        .is_ok_and(|o| o.status.success());
    if shown {
        return Ok(());
    }
    launch(path.parent().ok_or("That has no folder.")?)
}

/// Opens one of Boxcar's own web addresses in the browser.
pub fn browse(address: &'static str) -> Result<(), String> {
    launch(Path::new(address))
}

pub fn open(root: &Path, entry: &Entry) -> Result<(), String> {
    let path = locate(root, entry).ok_or("That is not there any more.")?;
    let path =
        to_open(&path, entry.folder).ok_or("That is not opened from here. Use Show in folder.")?;
    launch(&path)
}

pub fn show(root: &Path, entry: &Entry) -> Result<(), String> {
    let path = locate(root, entry)
        .filter(|p| p.exists())
        .ok_or("That is not there any more.")?;
    select(&path)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::os::unix::fs::{symlink, PermissionsExt};

    use boxcar_screen::{DeviceKind, Kind};

    use super::*;

    fn entry(at: &str, sent: bool, folder: bool) -> Entry {
        Entry {
            id: 1,
            key: "k".into(),
            name: at.into(),
            kind: Kind::Doc,
            folder,
            files: 1,
            bytes: 1,
            time: 0,
            sent,
            with: DeviceKind::Phone,
            at: Some(at.into()),
        }
    }

    #[test]
    fn a_received_entry_cannot_leave_the_folder() {
        let root = Path::new("/srv/in");
        for at in ["../x", "/etc/passwd", "a/../../x", ""] {
            assert_eq!(locate(root, &entry(at, false, false)), None, "{at}");
        }
        assert_eq!(
            locate(root, &entry("Trip/a.jpg", false, false)),
            Some(root.join("Trip/a.jpg"))
        );
    }

    #[test]
    fn programs_are_shown_and_never_opened() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        for name in ["a.txt", "run.sh", "marked.txt"] {
            fs::write(root.join(name), b"#!/bin/sh\n").unwrap();
        }
        fs::set_permissions(root.join("marked.txt"), fs::Permissions::from_mode(0o755)).unwrap();
        symlink(root.join("run.sh"), root.join("link.txt")).unwrap();
        fs::create_dir(root.join("Trip.sh")).unwrap();
        let can = |at: &str, folder| status(root, &entry(at, false, folder));
        assert!(can("a.txt", false).open);
        for name in ["run.sh", "marked.txt", "link.txt"] {
            let s = can(name, false);
            assert!(s.there && s.show && !s.open, "{name}");
        }
        assert!(can("Trip.sh", true).open, "a folder only opens as a folder");
        assert!(!can("run.sh", true).open, "a file is not a folder");
        let gone = can("gone.txt", false);
        assert!(!gone.there && !gone.open && !gone.show);
    }

    #[test]
    fn addresses_are_escaped() {
        assert_eq!(
            address(Path::new("/a b/c,d#.txt")),
            "file:///a%20b/c%2Cd%23.txt"
        );
    }
}
