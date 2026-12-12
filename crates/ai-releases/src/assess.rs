//! What a list says to a running build (`docs/updates.md`, sections 2.3 to
//! 2.5).
//!
//! **Which build am I.** Each 6529 AI release is compiled with its own
//! version, so a build finds itself in the list by it. Its entry gives its
//! channel. A build the list doesn't name goes by its version: the test
//! channel when it is a pre-release, else stable. `[update] channel` in the
//! config replaces the channel either way.
//!
//! **What it is offered.** A build hears of its own channel and of stable.
//! The newest release offered is the latest; it is newer when its version
//! is above the build's. An urgent release anywhere above the build makes
//! the update urgent, even when a later normal release followed it.

use crate::feed::{Feed, Release, STABLE, TEST};
use crate::version::Version;

/// The running build.
#[derive(Clone, Copy, Debug)]
pub struct Build<'a> {
    /// The version compiled in (`0.1.0-rc.3`).
    pub version: &'a str,
    /// `[update] channel`, which replaces the build's channel.
    pub channel: Option<&'a str>,
}

/// An urgent release above the build.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Urgent {
    /// Its version.
    pub version: String,
    /// Why, as the list says.
    pub reason: Option<String>,
}

/// What the list says to the build, in one word.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Nothing newer, and this build isn't listed unsafe.
    Current,
    /// A newer release is out.
    Available,
    /// This build is listed unsafe, or a newer release is urgent.
    Urgent,
}

impl Verdict {
    /// The word the status uses: `CURRENT`, `AVAILABLE` or `URGENT`.
    pub fn as_str(self) -> &'static str {
        match self {
            Verdict::Current => "CURRENT",
            Verdict::Available => "AVAILABLE",
            Verdict::Urgent => "URGENT",
        }
    }
}

/// What a list says to one build.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Assessment {
    /// The build's version.
    pub current: String,
    /// The list names this build's version.
    pub listed: bool,
    /// The channel this build follows besides stable.
    pub channel: String,
    /// The newest release offered to this build.
    pub latest: Option<Release>,
    /// The latest is above this build.
    pub newer: bool,
    /// The newest urgent release above this build.
    pub urgent: Option<Urgent>,
    /// This build's version is listed unsafe: why.
    pub unsafe_reason: Option<String>,
    /// This build is below the list's `min_supported`: when it stops being
    /// supported (Unix seconds).
    pub deadline_unix: Option<u64>,
}

impl Assessment {
    /// Urgent when this build is listed unsafe or a newer release is
    /// urgent, Available when a newer one is out, else Current.
    pub fn verdict(&self) -> Verdict {
        if self.unsafe_reason.is_some() || (self.newer && self.urgent.is_some()) {
            Verdict::Urgent
        } else if self.newer {
            Verdict::Available
        } else {
            Verdict::Current
        }
    }

    /// Whether the update is urgent: an urgent release above this build,
    /// or this build listed unsafe.
    pub fn is_urgent(&self) -> bool {
        self.verdict() == Verdict::Urgent
    }
}

/// The releases offered on `channel`: its own and stable, newest first.
pub fn offered<'f>(feed: &'f Feed, channel: &str) -> Vec<&'f Release> {
    let mut v: Vec<&Release> = feed.releases.iter().filter(|r| r.channel == STABLE || r.channel == channel).collect();
    v.sort_by_key(|r| std::cmp::Reverse(r.version()));
    v
}

/// The channel a build follows: `[update] channel`, else its own entry's,
/// else test for a pre-release and stable otherwise.
pub fn channel_of(feed: Option<&Feed>, build: &Build<'_>) -> String {
    if let Some(c) = build.channel {
        return c.to_string();
    }
    if let Some(r) = feed.and_then(|f| f.release(build.version)) {
        return r.channel.clone();
    }
    let pre = Version::parse(build.version).is_ok_and(|v| v.is_pre_release());
    if pre { TEST } else { STABLE }.to_string()
}

/// Whether the updater may install `version` by `feed`: never a version
/// the list marks unsafe, nor one below its `min_supported`. Such a release
/// is offered through the download page alone.
pub fn may_install(feed: &Feed, version: &str) -> bool {
    let Ok(v) = Version::parse(version) else { return false };
    feed.unsafe_reason(version).is_none()
        && feed.min_supported.as_deref().is_none_or(|m| Version::parse(m).is_ok_and(|m| v >= m))
}

/// Whether a computer running `current` may go back to `version`, the
/// release it ran before: listed, not `current`, not listed unsafe, not
/// below `min_supported`, and adjacent ([`adjacent`]). Once a build
/// requires both signatures it cannot go back to one that trusts ECDSA alone.
pub fn may_go_back(feed: &Feed, version: &str, current: &str) -> bool {
    let (Ok(target), Ok(running), Ok(first)) =
        (Version::parse(version), Version::parse(current), Version::parse("0.1.0-rc.12"))
    else {
        return false;
    };
    // A restored state file can name two releases from before this
    // updater. Neither version in that file sets the minimum.
    target < running
        && target >= first
        && feed.release(version).is_some()
        && may_install(feed, version)
        && adjacent(feed, version, current)
}

/// Whether nothing the list names lies between `a` and `b`: no release and
/// no unsafe version. Two adjacent releases read each other's data folder;
/// two further apart may not.
pub fn adjacent(feed: &Feed, a: &str, b: &str) -> bool {
    let (Ok(a), Ok(b)) = (Version::parse(a), Version::parse(b)) else { return false };
    let (lo, hi) = if a < b { (a, b) } else { (b, a) };
    let between = |v: &str| Version::parse(v).is_ok_and(|v| v > lo && v < hi);
    !feed.releases.iter().any(|r| between(&r.version)) && !feed.unsafe_versions.iter().any(|u| between(&u.version))
}

/// What `feed` says to `build`.
pub fn assess(feed: &Feed, build: &Build<'_>) -> Assessment {
    let channel = channel_of(Some(feed), build);
    let listed = feed.release(build.version).is_some();
    let cur = Version::parse(build.version).ok();
    let above = |r: &Release| cur.as_ref().is_none_or(|c| r.version() > *c);
    let offered = offered(feed, &channel);
    let latest = offered.first().map(|r| (*r).clone());
    let newer = latest.as_ref().is_some_and(above);
    let urgent = offered
        .iter()
        .find(|r| r.is_urgent() && above(r))
        .map(|r| Urgent { version: r.version.clone(), reason: r.reason.clone() });
    let unsafe_reason = feed.unsafe_reason(build.version).map(str::to_string);
    let below_min = feed.min_supported.as_deref().and_then(|m| Version::parse(m).ok()).zip(cur.as_ref());
    let deadline_unix = below_min.filter(|(min, c)| *c < min).and_then(|_| feed.deadline_unix());
    Assessment {
        current: build.version.to_string(),
        listed,
        channel,
        latest,
        newer,
        urgent,
        unsafe_reason,
        deadline_unix,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feed::tests::{release, sample};
    use crate::feed::{UnsafeVersion, URGENT as URGENT_WORD};

    fn build(v: &str) -> Build<'_> {
        Build { version: v, channel: None }
    }

    #[test]
    fn a_build_finds_itself_by_its_version() {
        let mut f = sample();
        f.releases.insert(0, release("0.1.0-rc.4", TEST, 4));
        let a = assess(&f, &build("0.1.0-rc.3"));
        assert_eq!((a.current.as_str(), a.listed, a.channel.as_str()), ("0.1.0-rc.3", true, TEST));
        assert_eq!(a.latest.as_ref().map(|r| r.version.as_str()), Some("0.1.0-rc.4"));
        assert!(a.newer);
        assert_eq!(a.verdict(), Verdict::Available);
        let b = assess(&f, &build("0.1.0-rc.4"));
        assert_eq!((b.newer, b.verdict()), (false, Verdict::Current));
    }

    #[test]
    fn a_release_candidate_follows_test_and_a_release_stable() {
        let mut f = sample();
        // A development build of 0.1.0-rc.9 the list doesn't name.
        let a = assess(&f, &build("0.1.0-rc.9"));
        assert_eq!((a.listed, a.channel.as_str(), a.newer), (false, TEST, false));
        // 0.1.0 compiled from source: stable, and rc.3 isn't offered.
        let b = assess(&f, &build("0.1.0"));
        assert_eq!((b.channel.as_str(), b.latest.clone()), (STABLE, None));
        f.releases.insert(0, release("0.1.1", STABLE, 7));
        assert!(assess(&f, &build("0.1.0")).newer);
        // A test build hears of stable releases too.
        assert_eq!(assess(&f, &build("0.1.0-rc.3")).latest.unwrap().version, "0.1.1");
    }

    #[test]
    fn the_configs_channel_replaces_the_builds() {
        let mut f = sample();
        f.releases.insert(0, release("0.1.0-rc.3.1", "endtoend", 31));
        // A build on test never hears of an endtoend release.
        assert!(!assess(&f, &build("0.1.0-rc.3")).newer);
        let e2e = Build { version: "0.1.0-rc.3", channel: Some("endtoend") };
        let a = assess(&f, &e2e);
        assert_eq!((a.channel.as_str(), a.latest.unwrap().version.as_str()), ("endtoend", "0.1.0-rc.3.1"));
        // rc.3 itself is on test, which an endtoend build doesn't follow.
        f.releases.remove(0);
        assert_eq!(assess(&f, &e2e).latest, None);
        // A channel nobody follows is never offered.
        f.releases.insert(0, release("0.2.0", "nightly", 10));
        assert_eq!(assess(&f, &build("0.1.0-rc.3")).latest.unwrap().version, "0.1.0-rc.3");
    }

    #[test]
    fn an_urgent_release_above_the_build_makes_the_update_urgent() {
        let mut f = sample();
        let mut fix = release("0.1.0-rc.4", TEST, 4);
        fix.severity = Some(URGENT_WORD.into());
        fix.reason = Some("Fixes a crash when a model is removed.".into());
        f.releases.insert(0, fix);
        f.releases.insert(0, release("0.1.0-rc.5", TEST, 5));
        let a = assess(&f, &build("0.1.0-rc.3"));
        assert_eq!(a.latest.as_ref().unwrap().version, "0.1.0-rc.5");
        assert_eq!(
            a.urgent,
            Some(Urgent {
                version: "0.1.0-rc.4".into(),
                reason: Some("Fixes a crash when a model is removed.".into())
            })
        );
        assert_eq!(a.verdict(), Verdict::Urgent);
        let b = assess(&f, &build("0.1.0-rc.4"));
        assert_eq!((b.urgent.clone(), b.verdict()), (None, Verdict::Available));
    }

    #[test]
    fn an_unsafe_version_is_urgent_even_with_nothing_newer() {
        let mut f = sample();
        f.unsafe_versions.push(UnsafeVersion { version: "0.1.0-rc.3".into(), reason: "It leaks a token.".into() });
        let a = assess(&f, &build("0.1.0-rc.3"));
        assert_eq!(a.unsafe_reason.as_deref(), Some("It leaks a token."));
        assert!(!a.newer);
        assert_eq!(a.verdict(), Verdict::Urgent);
        assert_eq!(assess(&f, &build("0.1.0-rc.4")).unsafe_reason, None);
    }

    #[test]
    fn a_build_below_min_supported_gets_the_deadline() {
        let f = sample();
        let a = assess(&f, &build("0.1.0-rc.2"));
        assert_eq!(a.deadline_unix, crate::time::parse_utc("2026-12-15T00:00:00Z"));
        assert_eq!(assess(&f, &build("0.1.0-rc.3")).deadline_unix, None);
    }

    #[test]
    fn recovery_keeps_the_requirement_for_both_signatures() {
        let mut f = sample();
        f.releases = vec![release("0.1.0-rc.12", TEST, 12), release("0.1.0-rc.11", TEST, 11)];
        assert!(!may_go_back(&f, "0.1.0-rc.11", "0.1.0-rc.12"));
        f.releases.push(release("0.1.0-rc.10", TEST, 10));
        assert!(!may_go_back(&f, "0.1.0-rc.10", "0.1.0-rc.11"));
        assert!(!may_go_back(&f, "0.1.0-rc.12", "0.1.0-rc.11"));
        assert!(may_go_back(&f, "0.1.0-rc.12", "0.1.0-rc.13"));
    }

    #[test]
    fn install_and_go_back_follow_the_lists_rules() {
        let mut f = sample();
        f.min_supported = None;
        f.deadline = None;
        f.releases = vec![release("0.1.0-rc.12", TEST, 12)];
        f.releases.insert(0, release("0.1.0-rc.12.1", TEST, 31));
        assert!(may_install(&f, "0.1.0-rc.12.1") && !may_install(&f, "not a version"));
        assert!(may_go_back(&f, "0.1.0-rc.12", "0.1.0-rc.12.1"));
        assert!(!may_go_back(&f, "0.1.0-rc.12.1", "0.1.0-rc.12.1"), "never to itself");
        assert!(!may_go_back(&f, "0.1.0-rc.2", "0.1.0-rc.12.1"), "not a release the list doesn't name");
        // A release between the two.
        f.releases.insert(0, release("0.1.0-rc.13", TEST, 4));
        assert!(!may_go_back(&f, "0.1.0-rc.12", "0.1.0-rc.13"));
        assert!(may_go_back(&f, "0.1.0-rc.12.1", "0.1.0-rc.13"));
        // An unsafe version between the two, unlisted.
        f.unsafe_versions.push(UnsafeVersion { version: "0.1.0-rc.12.5".into(), reason: "Broken.".into() });
        assert!(!may_go_back(&f, "0.1.0-rc.12.1", "0.1.0-rc.13"));
        f.unsafe_versions.clear();
        // Below min_supported, or unsafe: neither.
        f.min_supported = Some("0.1.0-rc.13".into());
        assert!(!may_go_back(&f, "0.1.0-rc.12.1", "0.1.0-rc.13"));
        assert!(!may_install(&f, "0.1.0-rc.12.1"));
        f.min_supported = None;
        f.unsafe_versions.push(UnsafeVersion { version: "0.1.0-rc.12.1".into(), reason: "Broken.".into() });
        assert!(!may_go_back(&f, "0.1.0-rc.12.1", "0.1.0-rc.13"));
        assert!(!may_install(&f, "0.1.0-rc.12.1"));
    }
}
