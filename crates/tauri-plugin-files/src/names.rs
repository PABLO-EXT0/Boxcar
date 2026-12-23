//! Names arrive from the other device, so they are cleaned before they touch
//! a disk.

/// Longest name in bytes, leaving room for the suffixes added to it.
const MAX_BYTES: usize = 180;

const WINDOWS_RESERVED: &[&str] = &[
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
    "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

/// One file or folder name that is safe on Android, Linux and Windows.
pub fn safe_name(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| match c {
            '/' | '\\' | '<' | '>' | ':' | '"' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let mut name = cleaned.trim_end_matches(['.', ' ']).to_string();
    if name.is_empty() {
        return "_".into();
    }
    let stem = name.split('.').next().unwrap_or("").to_ascii_lowercase();
    if WINDOWS_RESERVED.contains(&stem.trim_end()) {
        name.insert(0, '_');
    }
    shorten(name)
}

/// Cleans a folder path. `.`, `..` and empty parts are dropped.
pub fn safe_dirs(dirs: &[String]) -> Vec<String> {
    dirs.iter()
        .filter(|d| !matches!(d.as_str(), "" | "." | ".."))
        .map(|d| safe_name(d))
        .collect()
}

/// Cuts a long name, keeping its extension.
fn shorten(name: String) -> String {
    if name.len() <= MAX_BYTES {
        return name;
    }
    let ext = match name.rfind('.') {
        Some(i) if i > 0 && name.len() - i <= 20 => &name[i..],
        _ => "",
    };
    let mut end = MAX_BYTES - ext.len();
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{ext}", &name[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cannot_escape_the_folder() {
        assert_eq!(safe_name("../../etc/passwd"), ".._.._etc_passwd");
        assert_eq!(safe_name(".."), "_");
        assert_eq!(safe_name(""), "_");
        let dirs = ["..", "a/b", "", "."].map(String::from);
        assert_eq!(safe_dirs(&dirs), ["a_b"]);
    }

    #[test]
    fn keeps_ordinary_names() {
        assert_eq!(safe_name(".gitignore"), ".gitignore");
        assert_eq!(safe_name("Été 2026 (1).jpg"), "Été 2026 (1).jpg");
        assert_eq!(safe_name("CON.txt"), "_CON.txt");
    }

    #[test]
    fn shortens_and_keeps_the_extension() {
        let long = safe_name(&format!("{}.jpeg", "é".repeat(300)));
        assert!(long.len() <= MAX_BYTES && long.ends_with(".jpeg"));
    }
}
