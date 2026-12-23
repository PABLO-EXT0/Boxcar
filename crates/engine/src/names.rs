//! Rules for names that arrive from the other device.

/// Longest single file or folder name, in bytes.
pub const MAX_NAME_BYTES: usize = 255;
/// Deepest folder nesting.
pub const MAX_DEPTH: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NameError {
    #[error("empty path or name")]
    Empty,
    #[error("\".\" and \"..\" are not names")]
    Dots,
    #[error("a name holds a path separator")]
    Separator,
    #[error("a name holds a control character")]
    Control,
    #[error("a name is too long")]
    TooLong,
    #[error("folders are nested too deeply")]
    TooDeep,
}

/// Rejects anything that could leave the destination folder or confuse a filesystem.
/// The path is relative, one element per folder level.
pub fn check_path(path: &[String]) -> Result<(), NameError> {
    if path.is_empty() {
        return Err(NameError::Empty);
    }
    if path.len() > MAX_DEPTH {
        return Err(NameError::TooDeep);
    }
    for name in path {
        match name.as_str() {
            "" => return Err(NameError::Empty),
            "." | ".." => return Err(NameError::Dots),
            _ => {}
        }
        if name.contains(['/', '\\']) {
            return Err(NameError::Separator);
        }
        if name.chars().any(char::is_control) {
            return Err(NameError::Control);
        }
        if name.len() > MAX_NAME_BYTES {
            return Err(NameError::TooLong);
        }
    }
    Ok(())
}

/// Makes a name that passed [`check_path`] safe on Windows and Android shared storage.
pub fn portable_name(name: &str) -> String {
    let mut out: String = name
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '|' | '?' | '*' | '/' | '\\' => '_',
            // Text-direction overrides can disguise a file's extension.
            '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    // Windows silently drops trailing dots and spaces.
    let kept = out.trim_end_matches(['.', ' ']).len();
    if kept < out.len() {
        let dropped = out.len() - kept;
        out.truncate(kept);
        out.extend(std::iter::repeat_n('_', dropped));
    }
    let stem = out
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.ends_with(|c: char| c.is_ascii_digit()));
    if device {
        out.insert(0, '_');
    }
    clip(&out, "")
}

/// `stem + tail`, with the stem shortened so the whole fits in a name.
pub(crate) fn clip(stem: &str, tail: &str) -> String {
    let mut end = stem.len().min(MAX_NAME_BYTES.saturating_sub(tail.len()));
    while !stem.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{tail}", &stem[..end])
}

/// The `n`th choice for a file name that is taken: `photo (2).jpg`.
pub(crate) fn numbered(name: &str, n: u32, is_dir: bool) -> String {
    if n == 0 {
        return name.to_owned();
    }
    let (stem, ext) = match name.rfind('.') {
        Some(i) if !is_dir && i > 0 && name.len() - i <= 32 => name.split_at(i),
        _ => (name, ""),
    };
    clip(stem, &format!(" ({n}){ext}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn traversal_and_hostile_names_are_rejected() {
        let long = "a".repeat(256);
        for bad in [
            vec![],
            p(&[""]),
            p(&[".."]),
            p(&["a", "..", "b"]),
            p(&["."]),
            p(&["/etc/passwd"]),
            p(&["..\\..\\x"]),
            p(&["a\0b"]),
            p(&["a\nb"]),
            p(&[&long]),
            vec!["d".to_string(); MAX_DEPTH + 1],
        ] {
            assert!(check_path(&bad).is_err(), "{bad:?}");
        }
        assert!(check_path(&p(&["Trip", "IMG (1).jpg", ".hidden", "Été 🚂"])).is_ok());
    }

    #[test]
    fn portable_names() {
        assert_eq!(portable_name("a:b?.txt"), "a_b_.txt");
        assert_eq!(portable_name("C:"), "C_");
        assert_eq!(portable_name("nul.txt"), "_nul.txt");
        assert_eq!(portable_name("com1"), "_com1");
        assert_eq!(portable_name("end. "), "end__");
        assert_eq!(portable_name("gpj\u{202e}.exe"), "gpj_.exe");
        assert_eq!(portable_name("common.txt"), "common.txt");
    }

    #[test]
    fn numbering_keeps_the_extension_and_the_length_limit() {
        assert_eq!(numbered("a.tar.gz", 2, false), "a.tar (2).gz");
        assert_eq!(numbered(".env", 1, false), ".env (1)");
        assert_eq!(numbered("v1.0", 1, true), "v1.0 (1)");
        let n = numbered(&format!("{}.jpg", "é".repeat(125)), 12, false);
        assert!(n.len() <= MAX_NAME_BYTES && n.ends_with(" (12).jpg"));
    }
}
