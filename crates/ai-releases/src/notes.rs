//! A release's full notes: the file [`NOTES_FILE`] among its files, with
//! its size and SHA-256 in the list like every other file. `notes` in the
//! list stays the summary. The rules are the 6529 validator's
//! (`docs/releases-feed.md`, section 9).

use crate::feed::Release;

/// The notes' file name in a release.
pub const NOTES_FILE: &str = "NOTES.md";

/// The largest notes file read.
pub const MAX_NOTES_BYTES: u64 = 65_536;

/// Why a notes file was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotesError {
    /// Larger than [`MAX_NOTES_BYTES`].
    TooLarge,
    /// Not UTF-8.
    NotText,
    /// A character the notes may not hold, and where.
    Character(char, usize),
}

impl std::fmt::Display for NotesError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NotesError::TooLarge => write!(f, "{NOTES_FILE} is larger than {MAX_NOTES_BYTES} bytes"),
            NotesError::NotText => write!(f, "{NOTES_FILE} is not UTF-8"),
            NotesError::Character(c, at) => write!(f, "{NOTES_FILE} holds U+{:04X} at byte {at}", *c as u32),
        }
    }
}

impl std::error::Error for NotesError {}

/// Checks a notes file: UTF-8 with LF line breaks, at most
/// [`MAX_NOTES_BYTES`], no control character but a line break or a tab, no
/// U+2028 or U+2029, no byte-order mark and no direction control (U+202A
/// to U+202E, U+2066 to U+2069).
///
/// # Errors
///
/// The first rule it breaks.
pub fn check(bytes: &[u8]) -> Result<&str, NotesError> {
    if bytes.len() as u64 > MAX_NOTES_BYTES {
        return Err(NotesError::TooLarge);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| NotesError::NotText)?;
    for (at, c) in text.char_indices() {
        let bad = (c.is_control() && c != '\n' && c != '\t')
            || matches!(c, '\u{2028}' | '\u{2029}' | '\u{feff}')
            || ('\u{202a}'..='\u{202e}').contains(&c)
            || ('\u{2066}'..='\u{2069}').contains(&c);
        if bad {
            return Err(NotesError::Character(c, at));
        }
    }
    Ok(text)
}

/// The release's notes file entry, when the list names one of an allowed
/// size.
pub fn notes_file(release: &Release) -> Option<&crate::feed::ReleaseFile> {
    release.file(NOTES_FILE).filter(|f| f.size <= MAX_NOTES_BYTES)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_markdown_passes() {
        assert_eq!(check(b"# 0.1.0-rc.3\n\n- Updates\tinstall by themselves.\n").unwrap().len(), 47);
        assert!(check("Caf\u{e9}".as_bytes()).is_ok());
    }

    #[test]
    fn anything_else_is_refused() {
        assert_eq!(check(&vec![b'a'; MAX_NOTES_BYTES as usize + 1]), Err(NotesError::TooLarge));
        assert_eq!(check(&[0xff, 0xfe]), Err(NotesError::NotText));
        for (text, c) in [
            ("a\rb", '\r'),
            ("a\u{1b}[31m", '\u{1b}'),
            ("\u{feff}notes", '\u{feff}'),
            ("a\u{2028}b", '\u{2028}'),
            ("a\u{202e}b", '\u{202e}'),
            ("a\u{2067}b", '\u{2067}'),
        ] {
            assert!(matches!(check(text.as_bytes()), Err(NotesError::Character(x, _)) if x == c), "{text:?}");
        }
    }
}
