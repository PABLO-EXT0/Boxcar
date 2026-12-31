//! Mounted drives, offered as places to pick from: the file chooser's side bar
//! only lists those under /media, /run/media and the home folder.

use std::collections::BTreeMap;

use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Drive {
    /// The last part of where it is mounted.
    pub name: String,
    pub path: String,
}

/// File systems that hold a person's files.
const STORAGE: &[&str] = &[
    "bcachefs",
    "btrfs",
    "cifs",
    "exfat",
    "ext2",
    "ext3",
    "ext4",
    "f2fs",
    "fuse.mergerfs",
    "fuse.rclone",
    "fuse.sshfs",
    "fuseblk",
    "hfs",
    "hfsplus",
    "iso9660",
    "jfs",
    "nfs",
    "nfs4",
    "ntfs",
    "ntfs3",
    "reiserfs",
    "smb3",
    "udf",
    "vfat",
    "xfs",
    "zfs",
];

/// Folders whose mounts belong to the system.
const SYSTEM: &[&str] = &[
    "boot", "dev", "efi", "nix", "opt", "proc", "recovery", "root", "run", "snap", "swap", "sys",
    "tmp", "usr", "var",
];

/// Whether this mount is a drive of the person's.
fn wanted(at: &str, kind: &str, options: &str) -> bool {
    let mut parts = at.split('/').filter(|p| !p.is_empty());
    let Some(top) = parts.next() else {
        return false;
    };
    let added = ["/mnt/", "/media/", "/run/media/"]
        .iter()
        .any(|p| at.starts_with(p));
    if at == "/home" || at.split('/').any(|p| p.starts_with('.')) {
        return false;
    }
    if SYSTEM.contains(&top) && !at.starts_with("/run/media/") {
        return false;
    }
    match kind {
        // Held in memory, or mounted only when first opened: a drive only
        // where a person puts drives.
        "tmpfs" => added && !options.split(',').any(|o| o == "ro"),
        "autofs" => added,
        _ => STORAGE.contains(&kind),
    }
}

/// Spaces and the like are written as `\040`: a backslash and three octal
/// digits.
fn unescape(field: &str) -> Option<String> {
    let bytes = field.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let code = (bytes[i] == b'\\')
            .then(|| bytes.get(i + 1..i + 4))
            .flatten()
            .and_then(|d| std::str::from_utf8(d).ok())
            .and_then(|d| u8::from_str_radix(d, 8).ok());
        match code {
            Some(byte) => {
                out.push(byte);
                i += 4;
            }
            None => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

/// The drives in a mount table in the form of /proc/self/mounts, by path.
pub fn parse(table: &[u8]) -> Vec<Drive> {
    let mut found = BTreeMap::new();
    for line in table.split(|&b| b == b'\n') {
        // A name that is not text cannot be shown; the other lines still can.
        let Ok(line) = std::str::from_utf8(line) else {
            continue;
        };
        let mut fields = line.split(' ').skip(1);
        let (Some(at), Some(kind), Some(options)) = (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let Some(at) = unescape(at) else {
            continue;
        };
        // A later mount on the same folder covers the earlier one.
        if wanted(&at, kind, options) {
            let name = at.rsplit('/').next().unwrap_or(&at).to_owned();
            found.insert(at.clone(), Drive { name, path: at });
        } else {
            found.remove(&at);
        }
    }
    found.into_values().collect()
}

/// The drives mounted now. None anywhere but on Linux.
pub fn mounted() -> Vec<Drive> {
    if cfg!(target_os = "linux") {
        std::fs::read("/proc/self/mounts")
            .map(|table| parse(&table))
            .unwrap_or_default()
    } else {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(table: &str) -> Vec<String> {
        parse(table.as_bytes())
            .into_iter()
            .map(|d| d.path)
            .collect()
    }

    #[test]
    fn lists_drives_and_leaves_the_system_out() {
        let table = "\
/dev/nvme0n1p2 / ext4 rw 0 0
/dev/nvme0n1p1 /boot/efi vfat rw 0 0
/dev/nvme0n1p3 /home ext4 rw 0 0
/dev/nvme0n1p2 /var/log btrfs rw 0 0
/dev/nvme0n1p2 /.snapshots btrfs rw 0 0
proc /proc proc rw 0 0
tmpfs /run tmpfs rw 0 0
tmpfs /tmp tmpfs rw 0 0
tmpfs /dev/shm tmpfs rw 0 0
/dev/loop0 /snap/core/1 squashfs ro 0 0
Boxcar.AppImage /tmp/.mount_Boxcar fuse.Boxcar.AppImage ro 0 0
overlay /var/lib/docker/overlay2/x/merged overlay rw 0 0
gvfsd-fuse /run/user/1000/gvfs fuse.gvfsd-fuse rw 0 0
portal /run/user/1000/doc fuse.portal rw 0 0
tmpfs /mnt/sealed tmpfs ro 0 0
/dev/sdb1 /mnt/storage ext4 rw 0 0
/dev/sdc1 /run/media/sam/STICK exfat rw 0 0
/dev/sdd1 /media/sam/Old fuseblk rw 0 0
/dev/sde1 /data xfs rw 0 0
nas:/films /mnt/nas/films nfs4 rw 0 0
tmpfs /mnt/scratch tmpfs rw 0 0
";
        assert_eq!(
            paths(table),
            [
                "/data",
                "/media/sam/Old",
                "/mnt/nas/films",
                "/mnt/scratch",
                "/mnt/storage",
                "/run/media/sam/STICK",
            ]
        );
    }

    #[test]
    fn decodes_escapes() {
        let drives = parse(b"/dev/sdb1 /mnt/My\\040Films\\134a ext4 rw 0 0\n");
        assert_eq!(drives[0].path, "/mnt/My Films\\a");
        assert_eq!(drives[0].name, "My Films\\a");
        assert_eq!(unescape("a\\04").as_deref(), Some("a\\04"));
    }

    #[test]
    fn a_later_mount_covers_an_earlier_one() {
        let waiting = "systemd-1 /mnt/storage autofs rw 0 0\n";
        assert_eq!(paths(waiting), ["/mnt/storage"]);
        let both = format!("{waiting}/dev/sdb1 /mnt/storage ext4 rw 0 0\n");
        assert_eq!(paths(&both), ["/mnt/storage"]);
        let covered = "/dev/sdb1 /mnt/a ext4 rw 0 0\nproc /mnt/a proc rw 0 0\n";
        assert!(paths(covered).is_empty());
    }

    #[test]
    fn bad_lines_do_not_hide_good_ones() {
        let mut table = b"nonsense\n/dev/x /mnt/\xff ext4 rw 0 0\n".to_vec();
        table.extend_from_slice(b"/dev/sdb1 /mnt/ok ext4 rw 0 0\n");
        assert_eq!(parse(&table).len(), 1);
    }
}
