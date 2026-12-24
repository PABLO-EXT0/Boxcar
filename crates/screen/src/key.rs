//! The name and password of a network a phone hosts. (A computer's are made
//! by `boxcar-hotspot`, in the same shape.)
//!
//! Both are short enough to type as one "key", `abcd-efgh-jkmn`: the four
//! characters that end the name, then the password. `src/link.ts` turns the key
//! back into the two.

/// No look-alikes (0, 1, l, o), and 32 long, so a byte maps without bias.
const SYMBOLS: &[u8; 32] = b"abcdefghijkmnpqrstuvwxyz23456789";
/// The last eight of [`SYMBOLS`]. A phone's tag starts with one, a computer's
/// with a letter: that is how a joiner knows which name to look for.
const DIGITS: &[u8] = b"23456789";

/// A new name (`DIRECT-bx-` and a tag) and password, from the system's random
/// numbers.
pub fn phone_network() -> Result<(String, String), String> {
    let mut bytes = [0u8; 12];
    getrandom::fill(&mut bytes).map_err(|_| "No random numbers from the system.".to_owned())?;
    let text: String = bytes
        .iter()
        .enumerate()
        .map(|(i, &b)| {
            let from: &[u8] = if i == 0 { DIGITS } else { SYMBOLS };
            from[usize::from(b) % from.len()] as char
        })
        .collect();
    Ok((format!("DIRECT-bx-{}", &text[..4]), text[4..].to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_phone_network_fits_the_key() {
        for _ in 0..200 {
            let (name, password) = phone_network().unwrap();
            let tag = name.strip_prefix("DIRECT-bx-").unwrap();
            assert_eq!((tag.len(), password.len()), (4, 8));
            assert!(DIGITS.contains(&tag.as_bytes()[0]));
            assert!(tag
                .bytes()
                .chain(password.bytes())
                .all(|b| SYMBOLS.contains(&b)));
        }
        assert_ne!(phone_network().unwrap(), phone_network().unwrap());
    }
}
