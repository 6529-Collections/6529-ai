//! Release names and their order (`docs/updates.md`, section 2.2).
//!
//! A version is `MAJOR.MINOR.PATCH`, optionally followed by `-` and a
//! pre-release such as `rc.5`, ordered as Semantic Versioning 2.0.0 orders
//! them: `0.1.0-rc.4 < 0.1.0-rc.10 < 0.1.0 < 0.1.1-rc.1 < 0.1.1`. A
//! release candidate is below the release it leads to. Numeric parts compare
//! as numbers, other parts as ASCII, and a numeric part is below a
//! non-numeric one. Build metadata (`+...`) is not used and is refused.

use std::cmp::Ordering;
use std::fmt;

/// One dot-separated part of a pre-release.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Part {
    Number(u64),
    Text(String),
}

impl Ord for Part {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Part::Number(a), Part::Number(b)) => a.cmp(b),
            (Part::Number(_), Part::Text(_)) => Ordering::Less,
            (Part::Text(_), Part::Number(_)) => Ordering::Greater,
            (Part::Text(a), Part::Text(b)) => a.cmp(b),
        }
    }
}

impl PartialOrd for Part {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// A release number.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Version {
    major: u64,
    minor: u64,
    patch: u64,
    pre: Vec<Part>,
    text: String,
}

impl Version {
    /// Parses `0.1.0` or `0.1.0-rc.5`.
    ///
    /// # Errors
    ///
    /// What is wrong with it.
    pub fn parse(s: &str) -> Result<Self, String> {
        let bad = |why: &str| format!("version {s:?}: {why}");
        if s.len() > 64 {
            return Err(bad("longer than 64 characters"));
        }
        if s.contains('+') {
            return Err(bad("build metadata (+...) is not used"));
        }
        let (core, pre) = match s.split_once('-') {
            Some((c, p)) => (c, Some(p)),
            None => (s, None),
        };
        let nums: Vec<&str> = core.split('.').collect();
        if nums.len() != 3 {
            return Err(bad("MAJOR.MINOR.PATCH"));
        }
        let mut n = [0u64; 3];
        for (i, part) in nums.iter().enumerate() {
            n[i] = number(part).ok_or_else(|| bad("each of MAJOR, MINOR, PATCH is a number without leading zeros"))?;
        }
        let mut parts = Vec::new();
        if let Some(p) = pre {
            for id in p.split('.') {
                if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
                    return Err(bad("a pre-release is dot-separated parts of letters, digits and hyphens"));
                }
                if id.bytes().all(|b| b.is_ascii_digit()) {
                    parts.push(Part::Number(number(id).ok_or_else(|| bad("a numeric part has no leading zeros"))?));
                } else {
                    parts.push(Part::Text(id.to_string()));
                }
            }
        }
        Ok(Version { major: n[0], minor: n[1], patch: n[2], pre: parts, text: s.to_string() })
    }

    /// Whether it is a pre-release (a release candidate).
    pub fn is_pre_release(&self) -> bool {
        !self.pre.is_empty()
    }

    /// The text it was parsed from.
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// `0.0.0`, below every release.
    pub fn zero() -> Self {
        Version { major: 0, minor: 0, patch: 0, pre: Vec::new(), text: "0.0.0".into() }
    }
}

/// A decimal number without leading zeros.
fn number(s: &str) -> Option<u64> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) || (s.len() > 1 && s.starts_with('0')) {
        return None;
    }
    s.parse().ok()
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch).cmp(&(other.major, other.minor, other.patch)).then_with(|| {
            match (self.pre.is_empty(), other.pre.is_empty()) {
                (true, true) => Ordering::Equal,
                // A pre-release is below its release.
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => self.pre.cmp(&other.pre),
            }
        })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    #[test]
    fn release_candidates_come_before_their_release() {
        let ordered = [
            "0.0.9",
            "0.1.0-alpha",
            "0.1.0-rc.1",
            "0.1.0-rc.2",
            "0.1.0-rc.3",
            "0.1.0-rc.3.1",
            "0.1.0-rc.3.2",
            "0.1.0-rc.4",
            "0.1.0-rc.5",
            "0.1.0-rc.9",
            "0.1.0-rc.9.1",
            "0.1.0-rc.10",
            "0.1.0-rc.10.1",
            "0.1.0-rc.11",
            "0.1.0-rc.12",
            "0.1.0-rc.13",
            "0.1.0-rc.14",
            "0.1.0-rc.15",
            "0.1.0",
            "0.1.1-rc.1",
            "0.1.1",
            "0.1.10",
            "0.2.0",
            "1.0.0-rc.1",
            "1.0.0",
        ];
        for w in ordered.windows(2) {
            assert!(v(w[0]) < v(w[1]), "{} < {}", w[0], w[1]);
            assert!(v(w[1]) > v(w[0]));
        }
        assert_eq!(v("0.1.0-rc.5"), v("0.1.0-rc.5"));
        assert!(v("0.1.0-rc.5").is_pre_release());
        assert!(!v("0.1.0").is_pre_release());
        // Semantic Versioning's own example.
        let semver =
            ["1.0.0-alpha", "1.0.0-alpha.1", "1.0.0-alpha.beta", "1.0.0-beta", "1.0.0-beta.2", "1.0.0-beta.11"];
        for w in semver.windows(2) {
            assert!(v(w[0]) < v(w[1]), "{} < {}", w[0], w[1]);
        }
        assert!(v("1.0.0-rc.1") < v("1.0.0"));
    }

    #[test]
    fn malformed_versions_are_refused() {
        for bad in [
            "",
            "0.1",
            "0.1.0.1",
            "v0.1.0",
            "01.1.0",
            "0.1.0-",
            "0.1.0-rc..1",
            "0.1.0-rc.01",
            "0.1.0+abc",
            "0.1.x",
            "0.1.0-r c",
        ] {
            assert!(Version::parse(bad).is_err(), "{bad:?}");
        }
        assert_eq!(v("0.1.0-rc.5").to_string(), "0.1.0-rc.5");
    }
}
