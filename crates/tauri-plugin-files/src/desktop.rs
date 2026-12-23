//! Computers: plain std paths. Received files go under `Downloads/Boxcar`.

use std::{
    fs::{self, File, OpenOptions},
    io,
    marker::PhantomData,
    path::{Path, PathBuf},
};

use tauri::{AppHandle, Manager, Runtime};

use crate::{
    safe_dirs, safe_name, Error, NewFile, PendingFile, Picked, PickedFile, Result, SavedFile,
};

const PART: &str = ".boxcar-part";

pub struct Files<R: Runtime> {
    root: Option<PathBuf>,
    _runtime: PhantomData<fn() -> R>,
}

pub(crate) fn init<R: Runtime>(app: &AppHandle<R>) -> Files<R> {
    Files {
        root: app.path().download_dir().ok().map(|d| d.join("Boxcar")),
        _runtime: PhantomData,
    }
}

impl<R: Runtime> Files<R> {
    fn root(&self) -> Result<&Path> {
        self.root.as_deref().ok_or(Error::Unsupported)
    }

    /// Android only. On a computer, get paths from a dialog or a drop and pass
    /// them to [`Files::list_paths`].
    pub fn pick_files(&self) -> Result<Picked> {
        Err(Error::Unsupported)
    }

    /// Android only, like [`Files::pick_files`].
    pub fn pick_folder(&self) -> Result<Picked> {
        Err(Error::Unsupported)
    }

    /// Files and whole folders by path. Links inside folders are not followed.
    pub fn list_paths(&self, paths: &[PathBuf]) -> Result<Picked> {
        Ok(list(paths))
    }

    pub fn open_read(&self, id: &str) -> Result<File> {
        Ok(File::open(id)?)
    }

    pub fn create(&self, new: &NewFile) -> Result<PendingFile> {
        create(self.root()?, new)
    }

    pub fn reopen(&self, id: &str) -> Result<File> {
        check_part(id)?;
        Ok(OpenOptions::new().read(true).write(true).open(id)?)
    }

    pub fn finish(&self, id: &str) -> Result<SavedFile> {
        finish(id)
    }

    pub fn discard(&self, id: &str) -> Result<()> {
        check_part(id)?;
        Ok(fs::remove_file(id)?)
    }

    /// Bytes free where received files are saved.
    pub fn free_space(&self) -> Result<u64> {
        let root = self.root()?;
        let existing = root.ancestors().find(|p| p.exists()).unwrap_or(root);
        Ok(fs4::available_space(existing)?)
    }

    /// Nothing to do on a computer.
    pub fn start_transfer(&self, _title: &str, _text: &str, _screen_on: bool) -> Result<()> {
        Ok(())
    }

    /// Nothing to do on a computer.
    pub fn update_transfer(&self, _text: &str, _percent: Option<u8>) -> Result<()> {
        Ok(())
    }

    /// Nothing to do on a computer.
    pub fn stop_transfer(&self) -> Result<()> {
        Ok(())
    }

    /// Android only.
    pub fn phone_state(&self) -> Result<crate::PhoneState> {
        Err(Error::Unsupported)
    }

    /// Nothing to ask on a computer.
    pub fn request_notification_permission(&self) -> Result<()> {
        Ok(())
    }
}

fn list(paths: &[PathBuf]) -> Picked {
    let mut picked = Picked::default();
    let mut stack: Vec<(PathBuf, Vec<String>)> = paths
        .iter()
        .rev()
        .map(|p| (p.clone(), Vec::new()))
        .collect();
    while let Some((path, dirs)) = stack.pop() {
        // What the user chose may be a link; links found inside are not.
        let meta = if dirs.is_empty() {
            fs::metadata(&path)
        } else {
            fs::symlink_metadata(&path)
        };
        let name = path.file_name().map(|n| n.to_str().map(str::to_owned));
        let (Ok(meta), Some(Some(name))) = (meta, name) else {
            picked.skipped += 1;
            continue;
        };
        if meta.is_dir() {
            let mut inner = dirs;
            inner.push(name);
            match fs::read_dir(&path) {
                Ok(entries) => {
                    for entry in entries {
                        match entry {
                            Ok(e) => stack.push((e.path(), inner.clone())),
                            Err(_) => picked.skipped += 1,
                        }
                    }
                }
                Err(_) => picked.skipped += 1,
            }
        } else if let (true, Some(id)) = (meta.is_file(), path.to_str()) {
            picked.files.push(PickedFile {
                id: id.to_owned(),
                name,
                dirs,
                size: Some(meta.len()),
            });
        } else {
            picked.skipped += 1;
        }
    }
    picked
}

fn create(root: &Path, new: &NewFile) -> Result<PendingFile> {
    let mut dir = root.to_path_buf();
    dir.extend(safe_dirs(&new.dirs));
    fs::create_dir_all(&dir)?;
    let name = safe_name(&new.name);
    for n in 0u32.. {
        let part = dir.join(format!("{n}~{name}{PART}"));
        match OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&part)
        {
            Ok(file) => {
                let id = part.to_str().ok_or(Error::Unsupported)?.to_owned();
                return Ok(PendingFile { id, file });
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.into()),
        }
    }
    Err(Error::Unsupported)
}

fn check_part(id: &str) -> Result<()> {
    if id.ends_with(PART) {
        Ok(())
    } else {
        Err(Error::Plugin("not a partial file".into()))
    }
}

/// Gives the partial file its real name, or `name (1).ext` if that is taken.
fn finish(id: &str) -> Result<SavedFile> {
    check_part(id)?;
    let part = Path::new(id);
    let bad = || Error::Plugin("not a partial file".into());
    let dir = part.parent().ok_or_else(bad)?;
    let name = part
        .file_name()
        .and_then(|n| n.to_str())
        .and_then(|n| n.strip_suffix(PART))
        .and_then(|n| n.split_once('~'))
        .map(|(_, name)| name)
        .ok_or_else(bad)?;
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => name.split_at(i),
        _ => (name, ""),
    };
    for n in 0u32.. {
        let candidate = if n == 0 {
            name.to_owned()
        } else {
            format!("{stem} ({n}){ext}")
        };
        let target = dir.join(&candidate);
        // Claim the name first: a rename alone would overwrite.
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)
        {
            Ok(claim) => {
                drop(claim);
                if let Err(e) = fs::rename(part, &target) {
                    let _ = fs::remove_file(&target);
                    return Err(e.into());
                }
                return Ok(SavedFile {
                    name: candidate,
                    location: dir.display().to_string(),
                });
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            // A folder of that name reports differently on Windows.
            Err(_) if target.is_dir() => {}
            Err(e) => return Err(e.into()),
        }
    }
    Err(Error::Unsupported)
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    struct Temp(PathBuf);

    impl Temp {
        fn new(tag: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("boxcar-files-{tag}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Temp(dir)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn saving_keeps_folders_and_never_overwrites() {
        let tmp = Temp::new("save");
        let new = NewFile {
            dirs: vec!["..".into(), "Trip".into()],
            name: "a.txt".into(),
            ..Default::default()
        };
        // Two at once, then a third after both exist.
        let mut first = create(&tmp.0, &new).unwrap();
        let mut second = create(&tmp.0, &new).unwrap();
        first.file.write_all(b"1").unwrap();
        second.file.write_all(b"2").unwrap();
        drop((first.file, second.file));
        assert_eq!(finish(&first.id).unwrap().name, "a.txt");
        assert_eq!(finish(&second.id).unwrap().name, "a (1).txt");
        let third = create(&tmp.0, &new).unwrap();
        drop(third.file);
        assert_eq!(finish(&third.id).unwrap().name, "a (2).txt");
        assert_eq!(fs::read(tmp.0.join("Trip/a.txt")).unwrap(), b"1");
        assert_eq!(fs::read(tmp.0.join("Trip/a (1).txt")).unwrap(), b"2");
    }

    #[test]
    fn lists_folders_with_their_paths() {
        let tmp = Temp::new("list");
        fs::create_dir_all(tmp.0.join("top/sub")).unwrap();
        fs::write(tmp.0.join("top/sub/b"), b"123").unwrap();
        fs::write(tmp.0.join("loose"), b"1").unwrap();
        let got = list(&[tmp.0.join("top"), tmp.0.join("loose"), tmp.0.join("gone")]);
        assert_eq!(got.skipped, 1);
        assert_eq!(got.files.len(), 2);
        assert_eq!(got.files[0].dirs, ["top", "sub"]);
        assert_eq!(got.files[0].size, Some(3));
        assert!(got.files[1].dirs.is_empty());
    }
}
