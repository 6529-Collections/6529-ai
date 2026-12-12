//! The words of each update state and result (`docs/updates.md`, sections
//! 5 and 6): the 6529 release standard's U1 to U15, with "6529 AI" where
//! the standard says `{self}`, and the 6529 validator's lines for the
//! updater's results. The page, the command line and the updater all show
//! these strings, so each says the same thing in the same words.

use crate::time::{clock, date_time};
use crate::Version;

/// How 6529 AI names itself in a sentence.
pub const SELF: &str = "6529 AI";

/// Where people download releases by hand, as a sentence names it.
pub const SITE: &str = "6529.io/ai";

/// The short label of the indicator in the page's tab bar (the standard's
/// R53), or none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Label {
    /// U1.
    UpToDate,
    /// U4, U6.
    UpdateAvailable,
    /// U5.
    UrgentUpdate,
    /// U7 to U9.
    Updating,
    /// U11.
    UpdateFailed,
    /// U12, U15.
    NeedsYou,
}

impl Label {
    /// The label's words.
    pub fn text(self) -> &'static str {
        match self {
            Label::UpToDate => "Up to date",
            Label::UpdateAvailable => "Update available",
            Label::UrgentUpdate => "Urgent update",
            Label::Updating => "Updating",
            Label::UpdateFailed => "Update failed",
            Label::NeedsYou => "Needs you",
        }
    }
}

/// U1.
pub fn up_to_date(checked: u64, now: u64) -> String {
    format!("You're on the newest release. Checked {}.", clock(checked, now))
}

/// U2.
pub const NOT_CHECKED: &str = "Not checked yet.";

/// U3, with the reason in plain words.
pub fn couldnt_check(why: &str) -> String {
    format!("Couldn't check for updates. {} {SELF} keeps working.", sentence(why))
}

/// U3's reason when the list held is more than 90 days old.
pub const LIST_OUT_OF_DATE: &str = "6529's release list on this computer is out of date";

/// U4.
pub fn available(v: &str) -> String {
    format!("{v} is available.")
}

/// U5: the reason, and the deadline when one applies to this build.
pub fn urgent(v: &str, reason: Option<&str>, deadline: Option<u64>) -> String {
    let mut s = format!("{v} is an urgent update.");
    if let Some(r) = reason.filter(|r| !r.trim().is_empty()) {
        s.push(' ');
        s.push_str(&sentence(r));
    }
    if let Some(d) = deadline {
        s.push_str(&format!(" Install it before {}.", date_time(d)));
    }
    s
}

/// U6.
pub fn waiting(v: &str, at: u64, now: u64) -> String {
    format!("{SELF} downloads {v} by itself at about {}.", clock(at, now))
}

/// U7: the bytes so far, the size, and the minutes left once known.
pub fn downloading(v: &str, done: u64, size: u64, minutes_left: Option<u64>) -> String {
    let mb = |b: u64| b.div_ceil(1_000_000);
    let mut s = format!("Downloading {v}: {} MB of {} MB", mb(done).min(mb(size)), mb(size));
    match minutes_left {
        Some(0 | 1) => s.push_str(", about a minute left."),
        Some(n) => s.push_str(&format!(", about {n} minutes left.")),
        None => s.push('.'),
    }
    s
}

/// What a downloaded release waits for, the second sentence of U8.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReadyWhen {
    /// The safe gap: something runs here now.
    Gap,
    /// Nothing holds it.
    Soon,
    /// The validator's vote window.
    VoteWindow,
    /// The updater's own words.
    Updater(String),
}

/// U8.
pub fn ready(v: &str, when: &ReadyWhen) -> String {
    let then = match when {
        ReadyWhen::Gap => "It installs once 6529 AI is idle.".to_string(),
        ReadyWhen::Soon => "It installs within 15 minutes.".to_string(),
        ReadyWhen::VoteWindow => "It installs once 6529 AI is idle, after 01:30 UTC.".to_string(),
        ReadyWhen::Updater(w) => sentence(w),
    };
    format!("{v} is ready to install. {then}")
}

/// U9, while the installer runs.
pub fn installing(v: &str) -> String {
    format!("Installing {v}.")
}

/// U9, while the updater watches the new release.
pub fn checking(v: &str) -> String {
    format!("Checking that {v} runs properly. The check takes up to 10 minutes.")
}

/// U10.
pub fn updated(v: &str) -> String {
    format!("Updated to {v}.")
}

/// Detail after U10 while the models served before load again.
pub const MODELS_STARTING: &str = "Models are starting.";

/// While the updater keeps an eye on a release it installed.
pub fn probation(v: &str, until: u64, now: u64) -> String {
    format!("{v} is installed. {SELF} watches it until about {}.", clock(until, now))
}

/// Why the updater went back from a release it installed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BackWhy {
    /// It didn't answer in the watch.
    Watch,
    /// It stopped answering in the probation.
    Silent,
    /// It couldn't start a model the release before served.
    Model(String),
}

/// U11: went back.
pub fn rolled_back(v: &str, prev: &str, why: &BackWhy) -> String {
    match why {
        BackWhy::Watch => format!("{v} didn't run properly, so {SELF} went back to {prev}."),
        BackWhy::Silent => format!("{v} stopped answering, so {SELF} went back to {prev}."),
        BackWhy::Model(m) => format!("{v} couldn't start {m}, which {prev} served, so {SELF} went back to {prev}."),
    }
}

/// U11: couldn't be installed. `stopped`: you had stopped 6529 AI, so it
/// "still has" the release before. `again`: when the updater tries `v`
/// again, as "within 15 minutes"; `None` once it won't.
pub fn failed(v: &str, why: &str, prev: &str, stopped: bool, again: Option<&str>) -> String {
    let runs = if stopped { "still has" } else { "still runs" };
    let next = match again {
        Some(when) => format!("tries {v} again {when}"),
        None => "installs the next release by itself".to_string(),
    };
    format!("{v} couldn't be installed: {}. {SELF} {runs} {prev}, and {next}.", lower_end(why))
}

/// U11: the `.deb` of `v` needs `packages`, which this computer lacks, so
/// nothing was installed. Update now installs it once they are there; the
/// updater's next run does too.
pub fn lacks_packages(v: &str, packages: &[String], prev: &str, stopped: bool) -> String {
    let runs = if stopped { "still has" } else { "still runs" };
    let named = match packages {
        [one] => format!("the package {one}"),
        [rest @ .., last] => format!("the packages {} and {last}", rest.join(", ")),
        [] => "packages".to_string(),
    };
    format!(
        "{v} needs {named}: run sudo apt install {}, then Update now. {SELF} {runs} {prev} until then.",
        packages.join(" ")
    )
}

/// U11: couldn't be installed, and the release before didn't answer after.
pub fn failed_not_back_up(v: &str, prev: &str) -> String {
    format!(
        "{v} couldn't be installed, and {prev} didn't answer within 10 minutes after it. If {SELF} isn't running \
         now, restart this computer, and if it still doesn't start, install the newest release from {SITE}."
    )
}

/// Why going back didn't happen or didn't work.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NoBack {
    /// Releases came out between the two.
    Between,
    /// The updater or the list rules it out, or the installed release changed.
    NotAllowed,
    /// No checked copy of the release before's file: its installer on
    /// Windows, its package on Linux.
    NoCopy(&'static str),
    /// Going back failed, and why.
    Failed(String),
    /// It went back, and the release before didn't answer.
    NotBackUp,
}

/// U11: the release didn't run properly, and the updater couldn't go back.
pub fn no_back(v: &str, prev: &str, why: &NoBack) -> String {
    let next = format!("Install the next release from {SITE} once it's out.");
    match why {
        NoBack::Between => format!(
            "{v} didn't run properly, and {SELF} can't go back to {prev} by itself: releases came out between the \
             two. This computer stays on {v}. {next}"
        ),
        NoBack::NotAllowed => {
            let reason = match (Version::parse(prev), Version::parse("0.1.0-rc.12")) {
                (Ok(previous), Ok(first)) if previous < first => {
                    "Releases before 0.1.0-rc.12 can accept updates without a post-quantum signature."
                }
                _ => {
                    "The release list may set a higher minimum, mark the previous release unsafe or leave it out. \
                     A different release may already be installed."
                }
            };
            format!(
                "{v} didn't run properly. The updater can't restore {prev}. {reason} \
                 Install the newest release from {SITE} now."
            )
        }
        NoBack::NoCopy(what) => format!(
            "{v} didn't run properly, and going back to {prev} failed: no {what} of {prev} is kept on this computer, \
             and {SELF} hasn't downloaded it. {next}"
        ),
        NoBack::Failed(why) => {
            format!("{v} didn't run properly, and going back to {prev} failed: {}. {next}", lower_end(why))
        }
        NoBack::NotBackUp => format!(
            "{v} didn't run properly, and {prev} didn't answer within 10 minutes after it. If {SELF} isn't running \
             now, restart this computer, and if it still doesn't start, install the newest release from {SITE}."
        ),
    }
}

/// The sentence after a result whose way back put the config back.
pub fn settings_back(v: &str) -> String {
    format!("Settings changed since {v} was installed are back as they were.")
}

/// U12: this release is listed unsafe, the reason and one step.
pub fn unsafe_release(current: &str, reason: &str, step: &str) -> String {
    format!("{current} is listed as unsafe. {} {}", sentence(reason), sentence(step))
}

/// U12's step while automatic updates install the newer release.
pub fn unsafe_step_auto(v: &str) -> String {
    format!("{SELF} installs {v} by itself.")
}

/// U12's step with a newer release to install by hand.
pub fn unsafe_step_install(v: &str, update_now: bool) -> String {
    if update_now {
        format!("Install {v} with Update now.")
    } else {
        format!("Install {v} from {SITE}.")
    }
}

/// U12's step with no newer release yet.
pub fn unsafe_step_wait() -> String {
    format!("A fixed release isn't out yet. Check {SITE} for it.")
}

/// U13.
pub const AUTO_OFF: &str = "Automatic updates are off (Settings).";

/// Beside U13, while the check is off.
pub const CHECK_OFF: &str = "Checking for new releases is off (Settings).";

/// Under the switch while the check is off.
pub const NEEDS_CHECK: &str = "Updates can't install by themselves while Check for new releases is off.";

/// The switch's words, on.
pub const AUTO_ON_WORDS: &str = "When 6529 releases an update, 6529 AI installs it by itself while it is idle, \
                                 answering no request and loading no model, and goes back to this release if the new \
                                 one doesn't start.";

/// The switch's words, off.
pub const AUTO_OFF_WORDS: &str = "You install each update yourself, with Update now or from 6529.io/ai.";

/// U14: what stops automatic updates, and what to do.
pub fn cant_install(why: &str) -> String {
    format!("Updates don't install by themselves now. {}", sentence(why))
}

/// U14's reason on Windows when 6529 AI isn't in its own Program Files
/// folder.
pub const NO_UPDATER_WINDOWS: &str = "The automatic updater isn't set up on this computer. The installer sets it up \
                                      when 6529 AI is in its own folder in Program Files. Install it there again from \
                                      6529.io/ai.";

/// U14's reason when the updater isn't set up here at all.
pub const NO_UPDATER: &str = "The automatic updater isn't set up on this computer. Install 6529 AI again from \
                              6529.io/ai.";

/// U14's reason on a Mac whose account can't replace the app.
pub const MAC_CANT_REPLACE: &str = "This Mac account can't replace 6529 AI in Applications. Install each update from \
                                    6529.io/ai, with an administrator's name and password.";

/// U14's reason when the list held is more than 30 days old.
pub const LIST_TOO_OLD: &str = "6529's release list on this computer is more than 30 days old. Install the update \
                                from 6529.io/ai.";

/// The list's date is too far ahead to use.
pub const LIST_IN_FUTURE: &str = "The release list is dated more than five minutes ahead. Check this computer's clock.";

/// U14's reason when the disk is full.
pub const DISK_FULL: &str = "This computer's disk is full. Free some space. The updater tries again within an hour.";

/// U14's reason when dpkg has an install it didn't finish.
pub const DPKG_UNFINISHED: &str = "An earlier package install on this computer didn't finish. Run sudo dpkg \
                                   --configure -a in a terminal, and the update then installs by itself.";

/// U15 when the updater hasn't run for an hour: on a Mac it runs only
/// while you are logged in.
pub fn restart_to_install(mac: bool) -> &'static str {
    if mac {
        "Log in again or restart this Mac to install it."
    } else {
        "Restart this computer to install it."
    }
}

/// The sentence after U15's step when the updater hasn't run for an hour.
pub const UPDATER_SILENT: &str = "Updates install from a separate program that hasn't run here for an hour.";

/// U15 when Windows needs a restart to finish.
pub fn restart_windows(v: &str) -> String {
    format!("Restart Windows to finish installing {v}.")
}

/// A newer release the updater refuses by itself, and why (`IDLE`).
pub fn refused(outcome: crate::records::Outcome, v: &str) -> String {
    use crate::records::Outcome;
    match outcome {
        Outcome::RolledBack => format!(
            "{SELF} went back from {v}, so it doesn't install it by itself. The next release installs by itself once \
             it's out."
        ),
        Outcome::Failed => format!("{v} didn't install here, so {SELF} doesn't try it again by itself."),
        Outcome::ByHand => format!("You went back from {v}, so it doesn't install by itself. Update now installs it."),
        Outcome::Reinstalled => format!(
            "{SELF} was installed again by hand here, so {v} doesn't install by itself. Update now installs it, and \
             then updates install by themselves again."
        ),
        Outcome::Updated => String::new(),
    }
}

/// A newer release the list has no file of for this computer.
pub fn no_file(v: &str) -> String {
    format!("6529's list has no file of {v} for this computer, so it doesn't install by itself.")
}

/// A newer release the updater may not install by itself: below
/// `min_supported`, or listed unsafe.
pub fn not_by_itself(v: &str) -> String {
    format!("{v} doesn't install by itself here. Download it from {SITE}.")
}

/// An install that updates by hand (the standard's R50).
pub const BY_HAND_INSTALL: &str = "This install updates by hand: download each release from 6529.io/ai.";

/// A line as a sentence: a capital first and a full stop last.
fn sentence(t: &str) -> String {
    let t = t.trim();
    let mut out: String = match t.chars().next() {
        Some(c) => c.to_uppercase().chain(t.chars().skip(1)).collect(),
        None => String::new(),
    };
    if !out.is_empty() && !out.ends_with(['.', '!', '?']) {
        out.push('.');
    }
    out
}

/// A reason inside a sentence: no full stop at its end.
fn lower_end(t: &str) -> &str {
    t.trim().trim_end_matches('.')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::records::Outcome;
    use crate::time::parse_utc;

    #[test]
    fn no_back_says_why_and_where_to_reinstall() {
        assert_eq!(
            no_back("0.1.0-rc.12", "0.1.0-rc.11", &NoBack::NotAllowed),
            "0.1.0-rc.12 didn't run properly. The updater can't restore 0.1.0-rc.11. \
             Releases before 0.1.0-rc.12 can accept updates without a post-quantum signature. \
             Install the newest release from 6529.io/ai now."
        );
        assert_eq!(
            no_back("0.1.0-rc.13", "0.1.0-rc.12", &NoBack::NotAllowed),
            "0.1.0-rc.13 didn't run properly. The updater can't restore 0.1.0-rc.12. \
             The release list may set a higher minimum, mark the previous release unsafe or leave it out. \
             A different release may already be installed. Install the newest release from 6529.io/ai now."
        );
    }

    #[test]
    fn the_states_read_as_the_standard_writes_them() {
        let now = parse_utc("2026-11-17T12:00:00Z").unwrap();
        assert_eq!(up_to_date(now - 60, now), "You're on the newest release. Checked 11:59 UTC.");
        assert_eq!(
            couldnt_check("the release list at 6529.io answered HTTP 503"),
            "Couldn't check for updates. The release list at 6529.io answered HTTP 503. 6529 AI keeps working."
        );
        assert_eq!(available("0.1.0-rc.4"), "0.1.0-rc.4 is available.");
        assert_eq!(
            urgent("0.1.0-rc.4", Some("Fixes a crash"), parse_utc("2026-12-15T00:00:00Z")),
            "0.1.0-rc.4 is an urgent update. Fixes a crash. Install it before 15 Dec 2026, 00:00 UTC."
        );
        assert_eq!(urgent("0.1.0-rc.4", None, None), "0.1.0-rc.4 is an urgent update.");
        assert_eq!(
            waiting("0.1.0-rc.4", now + 3 * 3600, now),
            "6529 AI downloads 0.1.0-rc.4 by itself at about 15:00 UTC."
        );
        assert_eq!(
            downloading("0.1.0-rc.4", 42_000_000, 94_000_000, Some(9)),
            "Downloading 0.1.0-rc.4: 42 MB of 94 MB, about 9 minutes left."
        );
        assert_eq!(downloading("v", 0, 94_000_000, None), "Downloading v: 0 MB of 94 MB.");
        assert_eq!(
            ready("0.1.0-rc.4", &ReadyWhen::Gap),
            "0.1.0-rc.4 is ready to install. It installs once 6529 AI is idle."
        );
        assert_eq!(
            ready("0.1.0-rc.4", &ReadyWhen::Soon),
            "0.1.0-rc.4 is ready to install. It installs within 15 minutes."
        );
        assert_eq!(installing("0.1.0-rc.4"), "Installing 0.1.0-rc.4.");
        assert_eq!(updated("0.1.0-rc.4"), "Updated to 0.1.0-rc.4.");
        assert_eq!(
            unsafe_release("0.1.0-rc.3", "It leaks a token", &unsafe_step_auto("0.1.0-rc.4")),
            "0.1.0-rc.3 is listed as unsafe. It leaks a token. 6529 AI installs 0.1.0-rc.4 by itself."
        );
        assert_eq!(cant_install(DISK_FULL).split(". ").next(), Some("Updates don't install by themselves now"));
        assert_eq!(restart_to_install(true), "Log in again or restart this Mac to install it.");
        assert_eq!(restart_windows("0.1.0-rc.4"), "Restart Windows to finish installing 0.1.0-rc.4.");
    }

    #[test]
    fn the_results_read_as_the_validators() {
        assert_eq!(
            rolled_back("0.1.0-rc.3.2", "0.1.0-rc.3.1", &BackWhy::Watch),
            "0.1.0-rc.3.2 didn't run properly, so 6529 AI went back to 0.1.0-rc.3.1."
        );
        assert_eq!(
            rolled_back("v2", "v1", &BackWhy::Model("qwen3-4b".into())),
            "v2 couldn't start qwen3-4b, which v1 served, so 6529 AI went back to v1."
        );
        assert_eq!(
            failed("v2", "Setup.exe ended with code 4.", "v1", false, None),
            "v2 couldn't be installed: Setup.exe ended with code 4. 6529 AI still runs v1, and installs the next release by itself."
        );
        assert_eq!(
            failed("v2", "Setup.exe ended with code 4.", "v1", false, Some("within 15 minutes")),
            "v2 couldn't be installed: Setup.exe ended with code 4. 6529 AI still runs v1, and tries v2 again within 15 minutes."
        );
        assert!(failed("v2", "x", "v1", true, None).contains("still has v1"));
        assert_eq!(
            lacks_packages("v2", &["acl".into()], "v1", false),
            "v2 needs the package acl: run sudo apt install acl, then Update now. 6529 AI still runs v1 until then."
        );
        assert_eq!(
            lacks_packages("v2", &["acl".into(), "libc6".into(), "passwd".into()], "v1", true),
            "v2 needs the packages acl, libc6 and passwd: run sudo apt install acl libc6 passwd, then Update now. \
             6529 AI still has v1 until then."
        );
        assert!(no_back("v2", "v1", &NoBack::Between).contains("releases came out between the two"));
        assert_eq!(
            no_back("v2", "v1", &NoBack::NoCopy("installer")),
            "v2 didn't run properly, and going back to v1 failed: no installer of v1 is kept on this computer, and \
             6529 AI hasn't downloaded it. Install the next release from 6529.io/ai once it's out."
        );
        assert!(
            no_back("v2", "v1", &NoBack::Failed("dpkg ended with 1.".into())).contains("failed: dpkg ended with 1.")
        );
        assert_eq!(refused(Outcome::Updated, "v"), "");
        assert!(refused(Outcome::Reinstalled, "v2").starts_with("6529 AI was installed again by hand here"));
    }

    #[test]
    fn labels_are_the_standards() {
        let all = [
            Label::UpToDate,
            Label::UpdateAvailable,
            Label::UrgentUpdate,
            Label::Updating,
            Label::UpdateFailed,
            Label::NeedsYou,
        ];
        let texts: Vec<&str> = all.iter().map(|l| l.text()).collect();
        assert_eq!(
            texts,
            ["Up to date", "Update available", "Urgent update", "Updating", "Update failed", "Needs you"]
        );
    }

    #[test]
    fn no_line_holds_an_em_dash_or_an_exclamation_mark() {
        for line in [
            AUTO_ON_WORDS,
            AUTO_OFF_WORDS,
            NO_UPDATER_WINDOWS,
            MAC_CANT_REPLACE,
            LIST_TOO_OLD,
            DISK_FULL,
            DPKG_UNFINISHED,
            BY_HAND_INSTALL,
        ] {
            assert!(!line.contains('\u{2014}') && !line.contains('!') && !line.contains("  "), "{line}");
        }
    }
}
