//! Finding the other apps on a computer, to hand them files. Each app notes
//! where it was started from in `vortexmc-apps/<name>` in the data folder.

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use boxcar_screen::Partner;

const FOLDER: &str = "vortexmc-apps";

/// Writes where Boxcar is, for the others. A failure only means they will not
/// find it, so it is not reported.
pub fn announce(data: &Path) {
    // An AppImage's own program is in a folder that goes away with it.
    let here = std::env::var_os("APPIMAGE")
        .map(PathBuf::from)
        .or_else(|| std::env::current_exe().ok());
    let Some(path) = here.as_deref().and_then(Path::to_str) else {
        return;
    };
    let folder = data.join(FOLDER);
    if fs::create_dir_all(&folder).is_ok() {
        let _ = fs::write(folder.join("boxcar"), format!("{path}\n"));
    }
}

/// Where an app is, if it has said so and is still there.
pub fn find(data: &Path, app: Partner) -> Option<PathBuf> {
    let note = fs::read_to_string(data.join(FOLDER).join(app.name().to_ascii_lowercase())).ok()?;
    let path = PathBuf::from(note.lines().next()?.trim_end_matches('\r'));
    (path.is_absolute() && path.is_file()).then_some(path)
}

/// Where to get an app.
pub fn page(app: Partner) -> &'static str {
    match app {
        Partner::Vidsize => "https://vortexmc.space/vidsize/",
        Partner::Sleeve => "https://vortexmc.space/sleeve/",
    }
}

/// The files and folders among the arguments of a start. Options and anything
/// that is not there are left out.
pub fn files_in(args: impl Iterator<Item = PathBuf>, cwd: &Path) -> Vec<PathBuf> {
    args.filter(|a| {
        !a.as_os_str().is_empty() && !a.as_os_str().as_encoded_bytes().starts_with(b"-")
    })
    .map(|a| cwd.join(a))
    .filter(|p| p.exists())
    .collect()
}

/// Starts another app without this one's AppImage surroundings, which would
/// make it load Boxcar's libraries.
pub fn start(command: &mut Command, app: Partner) -> Result<(), String> {
    for key in [
        "APPIMAGE",
        "APPDIR",
        "OWD",
        "ARGV0",
        "LD_LIBRARY_PATH",
        "GTK_THEME",
    ] {
        command.env_remove(key);
    }
    if let Some(appdir) = std::env::var("APPDIR").ok().filter(|d| !d.is_empty()) {
        for (key, value) in std::env::vars_os() {
            let Some(value) = value.to_str().filter(|v| v.contains(&appdir)) else {
                continue;
            };
            let kept: Vec<&str> = value.split(':').filter(|v| !v.contains(&appdir)).collect();
            if kept.is_empty() {
                command.env_remove(&key);
            } else {
                command.env::<&OsStr, _>(&key, kept.join(":"));
            }
        }
    }
    let mut child = command
        .spawn()
        .map_err(|e| format!("{} could not be opened ({e}).", app.name()))?;
    // Collect it when it ends, without waiting here.
    std::thread::spawn(move || child.wait());
    Ok(())
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn finds_an_app_only_while_it_is_there() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path();
        assert_eq!(find(data, Partner::Vidsize), None);
        let program = data.join("VidSize.AppImage");
        fs::create_dir_all(data.join(FOLDER)).unwrap();
        fs::write(
            data.join(FOLDER).join("vidsize"),
            format!("{}\n", program.display()),
        )
        .unwrap();
        assert_eq!(find(data, Partner::Vidsize), None);
        fs::write(&program, b"x").unwrap();
        assert_eq!(find(data, Partner::Vidsize), Some(program));
    }

    #[test]
    fn only_real_files_are_taken_from_a_start() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join("a.mp4"), b"x").unwrap();
        fs::write(tmp.path().join("-x"), b"x").unwrap();
        let args = ["a.mp4", "--flag", "-x", "gone", ""].map(PathBuf::from);
        assert_eq!(
            files_in(args.into_iter(), tmp.path()),
            [tmp.path().join("a.mp4")]
        );
    }
}
