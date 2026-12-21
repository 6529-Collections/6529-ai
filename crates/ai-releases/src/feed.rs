//! `releases.json` (`docs/updates.md`, section 2).
//!
//! Fields a reader doesn't know are ignored, so a later list can add some
//! and still be read by this release; a change that older readers must not
//! misread raises [`crate::FEED_FORMAT`] instead. Every rule below is
//! checked by [`Feed::parse`]: a list that breaks one is refused whole.

use crate::version::Version;
use crate::{time, Error, MAX_FEED_BYTES};
use serde::{Deserialize, Serialize};

/// Releases in one list, at most.
pub const MAX_RELEASES: usize = 256;
/// Files of one release, at most.
pub const MAX_FILES: usize = 64;
/// Characters of a release's notes, at most.
pub const MAX_NOTES: usize = 1000;
/// Characters of a reason (urgent, unsafe, deadline), at most.
pub const MAX_REASON: usize = 300;

/// The `normal` severity: the quiet notice.
pub const NORMAL: &str = "normal";
/// The `urgent` severity.
pub const URGENT: &str = "urgent";
/// The test channel: release candidates for testers.
pub const TEST: &str = "test";
/// The stable channel.
pub const STABLE: &str = "stable";

/// The whole list. The fields are in the order the canonical bytes write
/// them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Feed {
    /// [`crate::FEED_FORMAT`].
    pub format: u32,
    /// Grows with every list 6529 signs. A reader never takes a list with
    /// a lower sequence than the one it holds.
    pub sequence: u64,
    /// When this list was signed, `YYYY-MM-DDTHH:MM:SSZ`.
    pub published: String,
    /// The page the releases are downloaded from (`https://`); absent:
    /// [`crate::DOWNLOAD_PAGE`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub download_page: Option<String>,
    /// The oldest version still supported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_supported: Option<String>,
    /// When versions below [`Feed::min_supported`] stop being supported,
    /// `YYYY-MM-DDTHH:MM:SSZ`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deadline: Option<String>,
    /// Why, in a sentence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deadline_reason: Option<String>,
    /// Versions that must not be run, with the reason.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unsafe_versions: Vec<UnsafeVersion>,
    /// Every release, newest first.
    pub releases: Vec<Release>,
}

/// One release.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    /// `0.1.0-rc.3`, `0.1.1`.
    pub version: String,
    /// [`TEST`], [`STABLE`], or another lowercase word. A build hears of
    /// its own channel and of stable; a release on a channel the build
    /// doesn't follow is never offered to it.
    pub channel: String,
    /// [`NORMAL`] or [`URGENT`]; absent: normal. A value this build doesn't
    /// know reads as urgent, so a later, stronger word is never played
    /// down.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub severity: Option<String>,
    /// Why it is urgent, in a sentence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The day it was released, `YYYY-MM-DD`.
    pub date: String,
    /// The full commit it was built from (40 hex digits).
    pub commit: String,
    /// keccak-256 of the release's `manifest.json`, `0x` and 64 hex
    /// digits. The format requires it; no 6529 AI program reads it.
    pub software_id: String,
    /// What changed, in plain text, a few sentences.
    pub notes: String,
    /// The full notes (`https://`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes_url: Option<String>,
    /// The release's files, as `SHA256SUMS` lists them.
    pub files: Vec<ReleaseFile>,
}

/// One file of a release.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseFile {
    /// Its name, no folders.
    pub name: String,
    /// Bytes.
    pub size: u64,
    /// SHA-256, 64 lowercase hex digits.
    pub sha256: String,
}

/// A version not to run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnsafeVersion {
    /// The version, as a release in the list names it.
    pub version: String,
    /// Why, in a sentence.
    pub reason: String,
}

impl Release {
    /// The parsed version (checked by [`Feed::parse`]).
    pub fn version(&self) -> Version {
        Version::parse(&self.version).unwrap_or_else(|_| Version::zero())
    }

    /// Urgent: [`URGENT`], or a severity this build doesn't know.
    pub fn is_urgent(&self) -> bool {
        self.severity.as_deref().is_some_and(|s| s != NORMAL)
    }

    /// The file named `name`.
    pub fn file(&self, name: &str) -> Option<&ReleaseFile> {
        updater_6529::unique(&self.files, |f| f.name == name)
    }
}

fn is_hex(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Plain text a page or a terminal can show as it is: no control
/// characters but line breaks (`multiline`), at most `max` characters.
pub fn plain(s: &str, max: usize, multiline: bool) -> bool {
    s.chars().count() <= max && s.chars().all(|c| !c.is_control() || (multiline && c == '\n'))
}

/// An `https://` address of at most 512 characters, with a host and no
/// space or control character.
pub fn https(s: &str) -> bool {
    s.len() <= 512
        && s.strip_prefix("https://").is_some_and(|r| !r.is_empty() && !r.starts_with('/'))
        && plain(s, 512, false)
        && !s.contains(char::is_whitespace)
}

/// A file name the list may hold: letters, digits and `._-+`, no leading
/// dot, at most 128 bytes.
pub fn file_name_ok(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && !name.starts_with('.')
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-+".contains(&b))
}

impl Feed {
    /// Parses `releases.json` and checks every rule.
    ///
    /// # Errors
    ///
    /// The first rule it breaks.
    pub fn parse(json: &[u8]) -> Result<Self, Error> {
        if json.len() > MAX_FEED_BYTES {
            return Err(Error::TooLarge("releases.json"));
        }
        // The format first, so a later list reads as "a later format", not
        // as malformed.
        let head: serde_json::Value = serde_json::from_slice(json).map_err(|e| Error::Malformed(e.to_string()))?;
        match head.get("format").and_then(serde_json::Value::as_u64) {
            Some(f) if f == u64::from(crate::FEED_FORMAT) => {}
            Some(f) => return Err(Error::Format(u32::try_from(f).unwrap_or(u32::MAX))),
            None => return Err(Error::Malformed("no format".into())),
        }
        let feed: Feed = serde_json::from_value(head).map_err(|e| Error::Malformed(e.to_string()))?;
        feed.check()?;
        Ok(feed)
    }

    /// The rules of `docs/updates.md`, section 2.
    ///
    /// # Errors
    ///
    /// The first rule broken.
    pub fn check(&self) -> Result<(), Error> {
        let bad = |m: String| Err(Error::Invalid(m));
        if self.sequence == 0 {
            return bad("sequence starts at 1".into());
        }
        if time::parse_utc(&self.published).is_none() {
            return bad(format!("published {:?} is not YYYY-MM-DDTHH:MM:SSZ", self.published));
        }
        if let Some(p) = &self.download_page {
            if !https(p) {
                return bad("download_page is not an https:// address".into());
            }
        }
        if let Some(m) = &self.min_supported {
            Version::parse(m).map_err(|e| Error::Invalid(format!("min_supported: {e}")))?;
        }
        match (&self.deadline, &self.min_supported) {
            (Some(d), Some(_)) if time::parse_utc(d).is_some() => {}
            (Some(d), Some(_)) => return bad(format!("deadline {d:?} is not YYYY-MM-DDTHH:MM:SSZ")),
            (Some(_), None) => return bad("a deadline needs min_supported".into()),
            (None, _) => {}
        }
        if let Some(r) = &self.deadline_reason {
            if !plain(r, MAX_REASON, false) {
                return bad("deadline_reason: one line of at most 300 characters".into());
            }
        }
        if self.releases.len() > MAX_RELEASES {
            return bad(format!("more than {MAX_RELEASES} releases"));
        }
        let mut seen: Vec<Version> = Vec::new();
        let mut ids: Vec<&str> = Vec::new();
        for r in &self.releases {
            let what = |m: &str| Error::Invalid(format!("release {:?}: {m}", r.version));
            let v = Version::parse(&r.version).map_err(Error::Invalid)?;
            if seen.contains(&v) {
                return Err(what("listed twice"));
            }
            if seen.last().is_some_and(|prev| *prev < v) {
                return Err(what("releases are listed newest first"));
            }
            seen.push(v);
            if r.channel.is_empty() || r.channel.len() > 16 || !r.channel.bytes().all(|b| b.is_ascii_lowercase()) {
                return Err(what("channel is a short lowercase word (test, stable)"));
            }
            if let Some(s) = &r.severity {
                if s.is_empty() || s.len() > 16 || !s.bytes().all(|b| b.is_ascii_lowercase()) {
                    return Err(what("severity is a short lowercase word (normal, urgent)"));
                }
            }
            if let Some(reason) = &r.reason {
                if !plain(reason, MAX_REASON, false) {
                    return Err(what("reason: one line of at most 300 characters"));
                }
            }
            if time::parse_date(&r.date).is_none() {
                return Err(what("date is YYYY-MM-DD"));
            }
            if !is_hex(&r.commit, 40) {
                return Err(what("commit is 40 lowercase hex digits"));
            }
            if !r.software_id.strip_prefix("0x").is_some_and(|h| is_hex(h, 64)) {
                return Err(what("software_id is 0x and 64 lowercase hex digits"));
            }
            if ids.contains(&r.software_id.as_str()) {
                return Err(what("its software_id is another release's"));
            }
            ids.push(&r.software_id);
            if r.notes.trim().is_empty() || !plain(&r.notes, MAX_NOTES, true) {
                return Err(what("notes: plain text, at most 1,000 characters"));
            }
            if r.notes_url.as_deref().is_some_and(|u| !https(u)) {
                return Err(what("notes_url is not an https:// address"));
            }
            if r.files.is_empty() || r.files.len() > MAX_FILES {
                return Err(what("1 to 64 files"));
            }
            let mut names: Vec<&str> = Vec::new();
            for f in &r.files {
                if !file_name_ok(&f.name) {
                    return Err(what(&format!("file name {:?}", f.name)));
                }
                if names.contains(&f.name.as_str()) {
                    return Err(what(&format!("{} is listed twice", f.name)));
                }
                names.push(&f.name);
                if !is_hex(&f.sha256, 64) {
                    return Err(what(&format!("{}: sha256 is 64 lowercase hex digits", f.name)));
                }
            }
        }
        for u in &self.unsafe_versions {
            Version::parse(&u.version).map_err(|e| Error::Invalid(format!("unsafe_versions: {e}")))?;
            if u.reason.trim().is_empty() || !plain(&u.reason, MAX_REASON, false) {
                return bad(format!("unsafe_versions {}: a reason of one line, at most 300 characters", u.version));
            }
        }
        Ok(())
    }

    /// The canonical bytes 6529 signs: JSON with no space between tokens,
    /// object keys in the order of this crate's types, strings escaped only
    /// where JSON requires it, and a final line break. `release.py` writes
    /// the same bytes; a reader verifies whatever bytes it was given and
    /// never encodes them again.
    pub fn canonical(&self) -> Vec<u8> {
        let mut out = serde_json::to_vec(self).unwrap_or_default();
        out.push(b'\n');
        out
    }

    /// The deadline as Unix seconds.
    pub fn deadline_unix(&self) -> Option<u64> {
        self.deadline.as_deref().and_then(time::parse_utc)
    }

    /// When the list was signed, as Unix seconds.
    pub fn published_unix(&self) -> u64 {
        time::parse_utc(&self.published).unwrap_or(0)
    }

    /// The download page.
    pub fn download_page(&self) -> &str {
        self.download_page.as_deref().unwrap_or(crate::DOWNLOAD_PAGE)
    }

    /// The release named `version`.
    pub fn release(&self, version: &str) -> Option<&Release> {
        self.releases.iter().find(|r| r.version == version)
    }

    /// The reason `version` is listed unsafe, if it is.
    pub fn unsafe_reason(&self, version: &str) -> Option<&str> {
        let v = Version::parse(version).ok()?;
        self.unsafe_versions
            .iter()
            .find(|u| Version::parse(&u.version).is_ok_and(|x| x == v))
            .map(|u| u.reason.as_str())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A list like the first one for 6529 AI's automatic updates.
    pub fn sample() -> Feed {
        Feed {
            format: 1,
            sequence: 1,
            published: "2026-11-17T12:00:00Z".into(),
            download_page: Some("https://6529.io/ai".into()),
            min_supported: Some("0.1.0-rc.3".into()),
            deadline: Some("2026-12-15T00:00:00Z".into()),
            deadline_reason: Some("Releases before 0.1.0-rc.3 have no automatic updates.".into()),
            unsafe_versions: vec![],
            releases: vec![release("0.1.0-rc.3", TEST, 3)],
        }
    }

    pub fn release(version: &str, channel: &str, n: u8) -> Release {
        Release {
            version: version.into(),
            channel: channel.into(),
            severity: None,
            reason: None,
            date: "2026-11-17".into(),
            commit: "a10aa4e53aa578d58335ba89d258bedd46b5c81f".into(),
            software_id: format!("0x{}", crate::hex(&[n; 32])),
            notes: "Automatic updates.\nThe Settings screen.".into(),
            notes_url: Some(format!("https://6529.io/ai/releases#{version}")),
            files: vec![ReleaseFile {
                name: format!("6529-ai-{version}-windows-x64-setup.exe"),
                size: 91_000_000,
                sha256: crate::hex(&[n.wrapping_add(1); 32]),
            }],
        }
    }

    #[test]
    fn a_list_round_trips_through_its_canonical_bytes() {
        let f = sample();
        let bytes = f.canonical();
        assert!(bytes.ends_with(b"}\n"));
        assert_eq!(Feed::parse(&bytes).unwrap(), f);
        let text = String::from_utf8(bytes).unwrap();
        assert!(text.starts_with("{\"format\":1,\"sequence\":1,\"published\":\"2026-11-17T12:00:00Z\","), "{text}");
        let head = format!(
            "\"download_page\":\"{}\",\"min_supported\":\"0.1.0-rc.3\",\"deadline\":\"2026-12-15T00:00:00Z\",\"deadline_reason\":",
            crate::DOWNLOAD_PAGE
        );
        assert!(text.contains(&head), "{text}");
        assert!(!text.contains("unsafe_versions"), "an empty list is left out");
        assert!(text.contains(
            "{\"version\":\"0.1.0-rc.3\",\"channel\":\"test\",\"date\":\"2026-11-17\",\"commit\":\"a10aa4e53aa578d58335ba89d258bedd46b5c81f\",\"software_id\":"
        ));
    }

    /// The validator's chain fields are read past.
    #[test]
    fn unknown_fields_are_ignored_and_another_format_is_refused() {
        let mut v: serde_json::Value = serde_json::from_slice(&sample().canonical()).unwrap();
        v["checkpoints"] = serde_json::json!(["20760:1:0x00"]);
        v["beacon_checkpoint"] = serde_json::json!({"root": "0x00", "slot": 1});
        v["releases"][0]["signature_bundle"] = serde_json::json!("later");
        assert!(Feed::parse(&serde_json::to_vec(&v).unwrap()).is_ok());
        v["format"] = serde_json::json!(2);
        assert_eq!(Feed::parse(&serde_json::to_vec(&v).unwrap()), Err(Error::Format(2)));
        v["format"] = serde_json::json!("6529-ai-releases/1");
        assert!(matches!(Feed::parse(&serde_json::to_vec(&v).unwrap()), Err(Error::Malformed(_))));
        assert!(matches!(Feed::parse(b"not json"), Err(Error::Malformed(_))));
        assert!(matches!(Feed::parse(&vec![b' '; MAX_FEED_BYTES + 1]), Err(Error::TooLarge(_))));
    }

    #[test]
    fn every_rule_is_checked() {
        type Break = (&'static str, Box<dyn Fn(&mut Feed)>);
        let breaks: Vec<Break> = vec![
            ("sequence 0", Box::new(|f| f.sequence = 0)),
            ("published", Box::new(|f| f.published = "2026-11-17".into())),
            ("download page", Box::new(|f| f.download_page = Some("http://6529.io/ai".into()))),
            ("min_supported", Box::new(|f| f.min_supported = Some("next".into()))),
            ("deadline", Box::new(|f| f.deadline = Some("15 Dec".into()))),
            ("deadline without min", Box::new(|f| f.min_supported = None)),
            ("deadline reason", Box::new(|f| f.deadline_reason = Some("two\nlines".into()))),
            (
                "twice",
                Box::new(|f| {
                    let again = f.releases[0].clone();
                    f.releases.push(again);
                }),
            ),
            ("order", Box::new(|f| f.releases.push(release("0.1.1", STABLE, 9)))),
            ("channel", Box::new(|f| f.releases[0].channel = "Test".into())),
            ("severity", Box::new(|f| f.releases[0].severity = Some(String::new()))),
            ("reason", Box::new(|f| f.releases[0].reason = Some("two\nlines".into()))),
            ("long reason", Box::new(|f| f.releases[0].reason = Some("x".repeat(MAX_REASON + 1)))),
            ("date", Box::new(|f| f.releases[0].date = "17 Nov".into())),
            ("commit", Box::new(|f| f.releases[0].commit = "a10aa4e".into())),
            ("software id", Box::new(|f| f.releases[0].software_id = "0x12".into())),
            ("software id case", Box::new(|f| f.releases[0].software_id = format!("0x{}", "AB".repeat(32)))),
            ("notes", Box::new(|f| f.releases[0].notes = "a\u{1b}[31m red".into())),
            ("empty notes", Box::new(|f| f.releases[0].notes = " ".into())),
            ("long notes", Box::new(|f| f.releases[0].notes = "x".repeat(MAX_NOTES + 1))),
            ("notes url", Box::new(|f| f.releases[0].notes_url = Some("javascript:alert(1)".into()))),
            ("no files", Box::new(|f| f.releases[0].files.clear())),
            ("file name", Box::new(|f| f.releases[0].files[0].name = "../x".into())),
            ("dot file", Box::new(|f| f.releases[0].files[0].name = ".x".into())),
            (
                "file twice",
                Box::new(|f| {
                    let again = f.releases[0].files[0].clone();
                    f.releases[0].files.push(again);
                }),
            ),
            ("sha256", Box::new(|f| f.releases[0].files[0].sha256 = "00".into())),
            (
                "unsafe version",
                Box::new(|f| f.unsafe_versions.push(UnsafeVersion { version: "x".into(), reason: "r".into() })),
            ),
            (
                "unsafe reason",
                Box::new(|f| f.unsafe_versions.push(UnsafeVersion { version: "0.1.0".into(), reason: String::new() })),
            ),
        ];
        for (name, b) in breaks {
            let mut f = sample();
            b(&mut f);
            assert!(matches!(Feed::parse(&f.canonical()), Err(Error::Invalid(_))), "{name}");
        }
        let mut two = sample();
        two.releases.insert(0, release("0.1.1", STABLE, 9));
        assert!(Feed::parse(&two.canonical()).is_ok());
        // Notes of exactly 1,000 characters, line breaks included, pass.
        let mut max = sample();
        max.releases[0].notes = format!("{}\n{}", "a".repeat(500), "b".repeat(499));
        assert!(Feed::parse(&max.canonical()).is_ok());
    }

    #[test]
    fn severities_this_build_does_not_know_read_as_urgent() {
        let mut r = release("0.1.1", STABLE, 1);
        assert!(!r.is_urgent());
        r.severity = Some(NORMAL.into());
        assert!(!r.is_urgent());
        r.severity = Some(URGENT.into());
        assert!(r.is_urgent());
        r.severity = Some("critical".into());
        assert!(r.is_urgent());
    }

    #[test]
    fn unsafe_versions_are_matched_by_their_order() {
        let mut f = sample();
        f.unsafe_versions.push(UnsafeVersion { version: "0.1.0-rc.1".into(), reason: "Old.".into() });
        assert_eq!(f.unsafe_reason("0.1.0-rc.1"), Some("Old."));
        assert_eq!(f.unsafe_reason("0.1.0-rc.2"), None);
        assert_eq!(f.unsafe_reason("not a version"), None);
    }
}
