//! The updater, `6529-ai-cli update install-ready` (`docs/updates.md`,
//! section 8): run by the system about every 15 minutes, it installs the
//! release the service downloaded once every check passes, watches it, and
//! goes back to the release before when it doesn't run properly.
//!
//! It never downloads, and trusts nothing the service wrote but as a
//! pointer: the list's signature and its post-quantum co-signature are
//! checked with the keys built into this program, its sequence against the
//! updater's own floor, and the file's size, SHA-256 and code signature on
//! the updater's own copy. [`run`] is the same on every system; [`Sys`] is
//! what differs, and the tests drive [`run`] with a stand-in.

pub mod ask;
pub mod deps;
pub mod fsx;
#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(windows)]
pub mod windows;

use std::path::{Path, PathBuf};

use ai_releases::records::{
    self, DebPackage, Gap, Install, Outcome, Ready, Refused, Settings, UpdaterResult, UpdaterStatus, When,
    RECORD_FORMAT,
};
use ai_releases::words::{self, BackWhy, NoBack};
use ai_releases::{assess, Build, Feed, Held, Version};
use serde::{Deserialize, Serialize};

/// The installed release, as the updater finds it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Installed {
    /// Its version, from its service's `--version`.
    pub version: String,
    /// The main program's file: size, modification time and, on Linux and
    /// the Mac, its inode. Another file means it was installed again.
    pub file_id: String,
}

/// How an installer run ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunEnd {
    /// Installed.
    Done,
    /// Installed, and the system needs a restart to finish.
    #[cfg_attr(not(any(windows, test)), allow(dead_code))]
    RestartNeeded,
    /// Not installed, for a passing reason that doesn't count as a try:
    /// another install held the system's installer.
    Later(String),
    /// A failed try, and why.
    Failed(String),
    /// The disk is full: a failed try, and the next waits an hour.
    #[cfg_attr(windows, allow(dead_code))]
    DiskFull(String),
}

/// What differs from one system to another.
pub trait Sys {
    /// The keys a list is checked with, its signature's and its
    /// co-signature's: `ai_releases::TRUSTED`.
    fn keys(&self) -> ai_releases::Trust<'static> {
        ai_releases::TRUSTED
    }
    /// This install's kind, and the `.deb`'s package.
    fn install(&self) -> (Install, Option<DebPackage>);
    /// The updater's own folder.
    fn dir(&self) -> &Path;
    /// The config's `[update] check` and `auto`, as the config file says.
    fn config_switches(&self) -> (bool, bool);
    /// The config's `[update] channel`.
    fn config_channel(&self) -> Option<String>;
    /// The installed release.
    fn installed(&self) -> Result<Installed, String>;
    /// Reads a file below the data folder with no link followed.
    fn read_data(&self, rel: &Path, max: u64) -> Result<Vec<u8>, String>;
    /// Copies a file below the data folder into `to`, with no link
    /// followed.
    fn copy_data(&self, rel: &Path, to: &Path, max: u64) -> Result<u64, String>;
    /// The system's own check of a package, for release `version`.
    fn system_check(&self, file: &Path, version: &str) -> Result<(), String>;
    /// What a package needs of the system, as one list of relations split
    /// by commas: a `.deb`'s `Pre-Depends` and `Depends`. Empty where the
    /// installer brings what it needs.
    fn depends(&self, _file: &Path) -> Result<String, String> {
        Ok(String::new())
    }
    /// The relations in `depends` that nothing installed meets.
    fn unmet(&self, _depends: &str) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }
    /// Whether the person stopped the service.
    fn stopped(&self) -> bool;
    /// Installs a package; `keep_stopped` keeps the service stopped.
    fn install_package(&self, file: &Path, version: &str, keep_stopped: bool) -> RunEnd;
    /// Goes back to `version` with its kept package (Windows, Linux) or
    /// app (the Mac).
    fn go_back(&self, kept: Option<&Path>, version: &str, keep_stopped: bool) -> RunEnd;
    /// Asks the running service for its gap and version, as `run/api.json`
    /// names it. None when it doesn't answer.
    fn ask(&self) -> Option<Gap>;
    /// Copies the config before an install, for going back. None when
    /// there is none.
    fn keep_config(&self, to: &Path) -> Result<bool, String>;
    /// Puts the kept config back.
    fn restore_config(&self, from: &Path) -> Result<(), String>;
    /// Unix seconds.
    fn now(&self) -> u64;
    /// Seconds on a clock that never goes back.
    fn mono(&self) -> u64;
    /// Waits.
    fn sleep(&self, secs: u64);
    /// An ID of this boot of the computer.
    fn boot_id(&self) -> String;
    /// A line in `updater.log`.
    fn log(&self, line: &str);
}

/// Where the updater is.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    #[default]
    Idle,
    /// The installer runs, or ran and the watch hasn't begun.
    Installing,
    /// Windows needs a restart to finish installing.
    Restart,
    /// The new release runs; the updater watches it.
    Probation,
}

/// `state.json` in the updater's folder.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    pub format: u32,
    #[serde(default)]
    pub phase: Phase,
    /// The release before, while installing or watching.
    #[serde(default)]
    pub from: String,
    /// The release installing or watched.
    #[serde(default)]
    pub to: String,
    /// The installed file's SHA-256.
    #[serde(default)]
    pub to_sha256: String,
    /// Failed tries of `to`.
    #[serde(default)]
    pub tries: u32,
    /// The service was stopped by the person when the install began.
    #[serde(default)]
    pub stopped: bool,
    /// The config was kept before the install.
    #[serde(default)]
    pub config_kept: bool,
    /// When the probation ends, Unix seconds.
    #[serde(default)]
    pub probation_until: u64,
    /// When the new release started, Unix seconds.
    #[serde(default)]
    pub started_at: u64,
    /// The models the release before served, ready, when the install began.
    #[serde(default)]
    pub models: Vec<String>,
    /// Silent runs in a row on probation.
    #[serde(default)]
    pub silent: u32,
    /// The last run, Unix seconds, and its boot.
    #[serde(default)]
    pub last_run: u64,
    #[serde(default)]
    pub last_boot: String,
    /// The release that was ready, and since when: a normal release waits
    /// 24 hours for a safe gap.
    #[serde(default)]
    pub ready_version: String,
    #[serde(default)]
    pub ready_since: u64,
    /// The highest list sequence verified.
    #[serde(default)]
    pub floor: u64,
    /// Releases not installed again by themselves.
    #[serde(default)]
    pub refused: Vec<Refused>,
    /// The installed release noted last, and its file.
    #[serde(default)]
    pub seen: Option<Installed>,
    /// No install before this time (a full disk), Unix seconds.
    #[serde(default)]
    pub not_before: u64,
    /// A release whose package needs what the system lacks: nothing
    /// installs until the system has it.
    #[serde(default)]
    pub lacking: Option<Lacking>,
}

/// A release's package, and the relations of its `Pre-Depends` and
/// `Depends` that nothing installed met when the updater last checked.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lacking {
    pub version: String,
    pub sha256: String,
    pub relations: Vec<String>,
}

const STATE_FILE: &str = "state.json";
const LIST_FILE: &str = "releases.envelope";
const WATCH_SECS: u64 = 10 * 60;
const HEALTHY_SECS: u64 = 2 * 60;
const LOOK_SECS: u64 = 10;
const PROBATION_SECS: u64 = 24 * 3600;
const MODEL_SECS: u64 = 30 * 60;
const SILENT_GAP_SECS: u64 = 40 * 60;
const MAX_TRIES: u32 = 3;

fn kept(sys: &dyn Sys) -> PathBuf {
    sys.dir().join("kept")
}

fn work(sys: &dyn Sys) -> PathBuf {
    sys.dir().join("work")
}

fn shown(sys: &dyn Sys) -> PathBuf {
    sys.dir().join("shown")
}

fn write_json<T: Serialize>(path: &Path, v: &T) -> Result<(), String> {
    let mut bytes = serde_json::to_vec_pretty(v).map_err(|e| e.to_string())?;
    bytes.push(b'\n');
    let tmp = path.with_extension("new");
    std::fs::write(&tmp, &bytes).map_err(|e| format!("couldn't write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("couldn't write {}: {e}", path.display()))
}

fn load_state(sys: &dyn Sys) -> State {
    let p = sys.dir().join(STATE_FILE);
    let s: Option<State> = std::fs::read(&p).ok().and_then(|b| serde_json::from_slice(&b).ok());
    let mut s = s.unwrap_or_default();
    // A state file that can't be read doesn't lower the floor: the kept
    // list's sequence is the least it can be.
    if let Some(h) = kept_list(sys) {
        s.floor = s.floor.max(h.feed.sequence);
    }
    s.format = RECORD_FORMAT;
    s
}

fn kept_list(sys: &dyn Sys) -> Option<Held> {
    let bytes = std::fs::read(kept(sys).join(LIST_FILE)).ok()?;
    let h = Held::from_envelope(&bytes, sys.keys()).ok()?;
    (!records::list_in_future(h.feed.published_unix(), sys.now())).then_some(h)
}

/// The newest list verified: the service's when it verifies and its
/// sequence is at least the floor, else the one kept. A newer one is kept.
fn newest_list(sys: &dyn Sys, st: &mut State) -> Result<Held, String> {
    let theirs = sys
        .read_data(Path::new("update/releases.envelope"), ai_releases::envelope::MAX_ENVELOPE_BYTES as u64)
        .and_then(|b| Held::from_envelope(&b, sys.keys()).map_err(|e| e.to_string()))
        .and_then(|h| {
            if records::list_in_future(h.feed.published_unix(), sys.now()) {
                Err(words::LIST_IN_FUTURE.to_string())
            } else {
                Ok(h)
            }
        });
    // Restoring a folder can leave an older, correctly signed list beside
    // a newer state.json. Neither copy can take us below that floor.
    let ours = kept_list(sys).filter(|h| h.feed.sequence >= st.floor);
    match theirs {
        Ok(h) if h.feed.sequence >= st.floor && ours.as_ref().is_none_or(|o| h.feed.sequence >= o.feed.sequence) => {
            if let Some(o) = ours.filter(|o| o.feed.sequence == h.feed.sequence) {
                if o.feed != h.feed {
                    return Err("two different release lists have the same sequence".into());
                }
                return Ok(o);
            }
            let path = kept(sys).join(LIST_FILE);
            let tmp = path.with_extension("new");
            std::fs::write(&tmp, h.envelope())
                .and_then(|()| std::fs::rename(&tmp, &path))
                .map_err(|e| format!("couldn't keep the release list: {e}"))?;
            st.floor = h.feed.sequence;
            Ok(h)
        }
        Ok(h) => {
            let Some(o) = ours else {
                return Err("the service's release list is older than the one this updater checked".into());
            };
            sys.log(&format!(
                "the service's release list (sequence {}) is below the floor {}; using the one kept",
                h.feed.sequence, st.floor
            ));
            Ok(o)
        }
        Err(e) => {
            if ours.is_none() {
                return Err(format!("no release list that verifies: {e}"));
            }
            sys.log(&format!("the service's release list doesn't verify ({e}); using the one kept"));
            ours.ok_or_else(|| e.clone())
        }
    }
}

/// The result of one run, for the tests.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ran {
    Nothing,
    Waiting(String),
    Blocked(String),
    Result(Outcome, String),
    Probation,
}

/// One run of the updater.
///
/// # Errors
///
/// What stopped the run before it could write its status.
pub fn run(sys: &dyn Sys) -> Result<Ran, String> {
    for d in [sys.dir().to_path_buf(), kept(sys), work(sys), shown(sys)] {
        std::fs::create_dir_all(&d).map_err(|e| format!("couldn't make {}: {e}", d.display()))?;
    }
    let mut st = load_state(sys);
    let now = sys.now();
    let boot = sys.boot_id();
    let mut status = UpdaterStatus {
        format: RECORD_FORMAT,
        at_unix: now,
        updater: env!("CARGO_PKG_VERSION").to_string(),
        phase: "idle".into(),
        ..Default::default()
    };
    let ran = step(sys, &mut st, &mut status, now, &boot);
    // The release in place as the run ends: an install or a way back
    // changed it.
    if let Ok(i) = sys.installed() {
        status.installed = Some(i.version);
    }
    st.last_run = now;
    st.last_boot = boot;
    status.list_sequence = st.floor;
    status.refused = st.refused.last().cloned();
    // The phase the run ends in; the ones it passed through, such as a way
    // back, were written as they began.
    status.phase = match st.phase {
        Phase::Idle => "idle",
        Phase::Installing => "installing",
        Phase::Restart => "installing",
        Phase::Probation => "probation",
    }
    .into();
    status.to = (st.phase != Phase::Idle).then(|| st.to.clone());
    if st.phase == Phase::Probation {
        status.probation_until = Some(st.probation_until);
    }
    write_json(&sys.dir().join(STATE_FILE), &st)?;
    write_json(&shown(sys).join("status.json"), &status)?;
    let ran = ran?;
    match &ran {
        Ran::Waiting(w) => sys.log(&format!("waiting: {w}")),
        Ran::Blocked(b) => sys.log(&format!("blocked: {b}")),
        Ran::Result(o, line) => sys.log(&format!("{o:?}: {line}")),
        Ran::Probation | Ran::Nothing => {}
    }
    Ok(ran)
}

fn result(sys: &dyn Sys, st: &State, outcome: Outcome, line: String, from: &str, to: &str) -> Ran {
    let r = UpdaterResult {
        format: RECORD_FORMAT,
        outcome,
        line: line.clone(),
        from: from.to_string(),
        to: to.to_string(),
        at_unix: sys.now(),
        list_sequence: st.floor,
    };
    if let Err(e) = write_json(&shown(sys).join("result.json"), &r) {
        sys.log(&format!("couldn't write result.json: {e}"));
    }
    Ran::Result(outcome, line)
}

fn refuse(st: &mut State, version: &str, sha256: Option<String>, outcome: Outcome) {
    st.refused.retain(|r| r.version != version);
    st.refused.push(Refused { version: version.to_string(), sha256, outcome });
    // Keep the last few; older ones name releases long gone.
    let n = st.refused.len();
    if n > 16 {
        st.refused.drain(..n - 16);
    }
}

fn is_refused(st: &State, version: &str, sha256: &str) -> Option<Outcome> {
    st.refused
        .iter()
        .find(|r| r.version == version && r.sha256.as_deref().is_none_or(|s| s == sha256))
        .map(|r| r.outcome)
}

fn older(a: &str, b: &str) -> bool {
    matches!((Version::parse(a), Version::parse(b)), (Ok(a), Ok(b)) if a < b)
}

fn step(sys: &dyn Sys, st: &mut State, status: &mut UpdaterStatus, now: u64, boot: &str) -> Result<Ran, String> {
    let installed = sys.installed()?;
    status.installed = Some(installed.version.clone());
    // A release put back or installed again by hand.
    if let Some(seen) = st.seen.clone() {
        if st.phase == Phase::Idle || st.phase == Phase::Probation {
            if older(&installed.version, &seen.version) {
                sys.log(&format!(
                    "{} was installed by hand over {}; {} isn't installed again by itself",
                    installed.version, seen.version, seen.version
                ));
                refuse(st, &seen.version, None, Outcome::ByHand);
                st.phase = Phase::Idle;
            } else if installed.version == seen.version && installed.file_id != seen.file_id {
                // What the person installed stays: a probation ends.
                sys.log(&format!("{} was installed again by hand", installed.version));
                refuse(st, &installed.version, None, Outcome::Reinstalled);
                st.phase = Phase::Idle;
            } else if installed.version != seen.version && st.phase == Phase::Idle {
                // Another release installed by hand: the refusal of
                // releases over one installed again ends.
                st.refused.retain(|r| r.outcome != Outcome::Reinstalled);
            }
        }
    }
    st.seen = Some(installed.clone());

    let page: Settings = sys
        .read_data(Path::new("update.json"), 4096)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let (cfg_check, cfg_auto) = sys.config_switches();
    let (check, auto) = records::in_force(cfg_check, cfg_auto, page);

    let floor_before = st.floor;
    let held = match newest_list(sys, st) {
        Ok(h) => h,
        Err(e) => {
            if st.phase == Phase::Probation {
                return probation(sys, st, status, None, now, boot);
            }
            return Ok(Ran::Waiting(e));
        }
    };
    // Said once a list: which key co-signed it. A list counts only once
    // its co-signature verifies (docs/updates.md, section 3.5).
    if held.feed.sequence > floor_before {
        sys.log(&format!(
            "release list {}: {}",
            held.feed.sequence,
            ai_releases::pq::check(&held.json, sys.keys().pq).words()
        ));
    }

    match st.phase {
        Phase::Installing => return resume(sys, st, status, &held.feed, &installed),
        Phase::Restart => {
            if installed.version == st.to {
                sys.log(&format!("{} is installed after Windows' restart", st.to));
                st.phase = Phase::Installing;
                return resume(sys, st, status, &held.feed, &installed);
            }
            if boot != st.last_boot {
                // Windows started again and the release before still runs.
                st.phase = Phase::Idle;
                st.tries += 1;
                sys.log(&format!("{} didn't finish installing at Windows' restart", st.to));
            } else {
                status.needs = Some(words::restart_windows(&st.to));
                return Ok(Ran::Blocked(words::restart_windows(&st.to)));
            }
        }
        Phase::Probation => {
            if !(check && auto) {
                sys.log("automatic updates are off: the probation ends");
                st.phase = Phase::Idle;
            } else {
                let a = assess(&held.feed, &Build { version: &installed.version, channel: None });
                if !a.is_urgent() {
                    return probation(sys, st, status, Some(&held.feed), now, boot);
                }
                sys.log("an urgent release or an unsafe running version cuts the probation short");
                st.phase = Phase::Idle;
            }
        }
        Phase::Idle => {}
    }

    if !(check && auto) {
        return Ok(Ran::Nothing);
    }
    if let Some(why) = records::list_time_error(held.feed.published_unix(), now) {
        status.blocked = Some(why.into());
        return Ok(Ran::Blocked(why.into()));
    }
    if now < st.not_before {
        status.blocked = Some(words::DISK_FULL.into());
        return Ok(Ran::Blocked(words::DISK_FULL.into()));
    }
    let channel = sys.config_channel();
    let a = assess(&held.feed, &Build { version: &installed.version, channel: channel.as_deref() });
    let Some(latest) = a.latest.clone().filter(|_| a.newer) else { return Ok(Ran::Nothing) };
    if !ai_releases::may_install(&held.feed, &latest.version) {
        return Ok(Ran::Waiting(words::not_by_itself(&latest.version)));
    }
    let (kind, deb) = sys.install();
    let Some(name) = records::file_name(kind, deb, &latest.version) else { return Ok(Ran::Nothing) };
    let Some(file) = latest.file(&name).cloned() else {
        return Ok(Ran::Waiting(words::no_file(&latest.version)));
    };
    // What the service downloaded, as a pointer.
    let ready: Option<Ready> =
        sys.read_data(Path::new("update/ready.json"), 4096).ok().and_then(|b| serde_json::from_slice(&b).ok());
    let Some(ready) = ready.filter(|r| r.version == latest.version) else {
        return Ok(Ran::Waiting(format!("the service hasn't downloaded {} yet", latest.version)));
    };
    if ready.name != file.name || ready.size != file.size || ready.sha256 != file.sha256 {
        return Ok(Ran::Waiting(format!("the service's download of {} isn't the file the list names", latest.version)));
    }
    // Update now asked within the last hour.
    let now_asked = ready.now && now.saturating_sub(ready.now_at) < 3600;
    if let Some(o) = is_refused(st, &latest.version, &file.sha256) {
        let by_hand = matches!(o, Outcome::ByHand | Outcome::Reinstalled);
        if !(by_hand && now_asked) {
            return Ok(Ran::Waiting(words::refused(o, &latest.version)));
        }
        st.refused.retain(|r| r.version != latest.version && r.outcome != Outcome::Reinstalled);
    }
    if st.refused.iter().any(|r| r.outcome == Outcome::Reinstalled) && !now_asked {
        return Ok(Ran::Waiting(words::refused(Outcome::Reinstalled, &latest.version)));
    }
    // What the package lacked last time, asked again without a copy; the
    // install checks the whole package again once it is there.
    if let Some(l) = st.lacking.clone() {
        if l.version != latest.version || l.sha256 != file.sha256 {
            st.lacking = None;
        } else {
            match sys.unmet(&l.relations.join(", ")) {
                Ok(left) if !left.is_empty() => {
                    return Ok(lacking(
                        sys,
                        st,
                        status,
                        &installed,
                        &latest.version,
                        &file.sha256,
                        left,
                        sys.stopped(),
                    ));
                }
                Ok(_) => {
                    sys.log(&format!("{} has what it needs now: {}", latest.version, l.relations.join(", ")));
                    st.lacking = None;
                }
                Err(e) => sys.log(&format!("couldn't check what {} needs: {e}", latest.version)),
            }
        }
    }
    if st.ready_version != latest.version {
        st.ready_version = latest.version.clone();
        st.ready_since = now;
    }
    // The gap.
    let stopped = sys.stopped();
    let gap = sys.ask();
    if !stopped && !now_asked {
        match &gap {
            Some(g) => match records::when_to_install(g.gap, a.is_urgent(), false, st.ready_since, now) {
                When::Now => {}
                When::VoteWindow => {
                    let w = "It installs once 6529 AI is idle, after 01:30 UTC.".to_string();
                    status.waiting_for = Some(w.clone());
                    return Ok(Ran::Waiting(w));
                }
                When::Wait => {
                    let w = "It installs once 6529 AI is idle.".to_string();
                    status.waiting_for = Some(w.clone());
                    return Ok(Ran::Waiting(w));
                }
            },
            None => {
                if records::in_vote_window(now) {
                    return Ok(Ran::Waiting("the validator's vote window".into()));
                }
                // A service that doesn't answer has no request to protect,
                // once it has been silent an hour.
                if now.saturating_sub(st.ready_since) < 3600 {
                    return Ok(Ran::Waiting("6529 AI doesn't answer; the updater waits an hour".into()));
                }
            }
        }
    }
    install(sys, st, status, &held, &installed, &latest.version, &file, gap.as_ref(), stopped)
}

#[allow(clippy::too_many_arguments)]
fn install(
    sys: &dyn Sys,
    st: &mut State,
    status: &mut UpdaterStatus,
    held: &Held,
    installed: &Installed,
    to: &str,
    file: &ai_releases::ReleaseFile,
    gap: Option<&Gap>,
    stopped: bool,
) -> Result<Ran, String> {
    // The copy is what installs.
    let copy = work(sys).join(&file.name);
    let _ = std::fs::remove_file(&copy);
    match sys.copy_data(&Path::new("update/download").join(&file.name), &copy, file.size) {
        Ok(n) if n == file.size => {}
        Ok(n) => return Ok(Ran::Waiting(format!("the service's file of {to} has {n} bytes, not {}", file.size))),
        Err(e) if e.contains("No space") || e.contains("disk is full") => {
            status.blocked = Some(words::DISK_FULL.into());
            return Ok(Ran::Blocked(words::DISK_FULL.into()));
        }
        Err(e) => return Ok(Ran::Waiting(e)),
    }
    let sum = sha256_file(&copy).map_err(|e| format!("couldn't read {}: {e}", copy.display()))?;
    if sum != file.sha256 {
        let _ = std::fs::remove_file(&copy);
        return Ok(Ran::Waiting(format!("the service's file of {to} doesn't match the list's SHA-256")));
    }
    if let Err(e) = sys.system_check(&copy, to) {
        let _ = std::fs::remove_file(&copy);
        sys.log(&format!("{to}'s package fails the system's check: {e}"));
        refuse(st, to, Some(file.sha256.clone()), Outcome::Failed);
        let line = words::failed(to, &e, &installed.version, stopped, None);
        return Ok(result(sys, st, Outcome::Failed, line, &installed.version, to));
    }
    // dpkg -i doesn't fetch what a package needs, and leaves one that
    // lacks something unpacked, with the service down: nothing installs
    // until the system has it. Not a refusal: the next run, or Update
    // now, installs it once the person has added it.
    match sys.depends(&copy).and_then(|d| sys.unmet(&d)) {
        Ok(left) if left.is_empty() => st.lacking = None,
        Ok(left) => {
            let _ = std::fs::remove_file(&copy);
            return Ok(lacking(sys, st, status, installed, to, &file.sha256, left, stopped));
        }
        Err(e) => {
            let _ = std::fs::remove_file(&copy);
            return Ok(Ran::Waiting(format!("couldn't check what {to} needs: {e}")));
        }
    }
    // The way back: the release before's own package, checked as a new one.
    keep_way_back(sys, &held.feed, &installed.version);
    st.config_kept = sys.keep_config(&kept(sys).join("config-before")).unwrap_or_else(|e| {
        sys.log(&format!("couldn't keep the config: {e}"));
        false
    });
    st.models = gap
        .map(|g| g.models.iter().filter(|m| m.state == "ready").map(|m| m.model.clone()).collect())
        .unwrap_or_default();
    st.phase = Phase::Installing;
    st.from = installed.version.clone();
    st.to = to.to_string();
    st.to_sha256 = file.sha256.clone();
    st.stopped = stopped;
    st.silent = 0;
    write_json(&sys.dir().join(STATE_FILE), &*st)?;
    status.phase = "installing".into();
    status.to = Some(to.to_string());
    let _ = write_json(&shown(sys).join("status.json"), &*status);
    sys.log(&format!("installing {to} over {}", installed.version));
    match sys.install_package(&copy, to, stopped) {
        RunEnd::Done => {
            // Kept for the next update's way back.
            let _ = std::fs::remove_dir_all(kept(sys).join("installed"));
            let _ = std::fs::create_dir_all(kept(sys).join("installed"));
            let _ = std::fs::copy(&copy, kept(sys).join("installed").join(&file.name));
            let now_installed = sys.installed().unwrap_or_else(|_| installed.clone());
            st.seen = Some(now_installed);
            resume(sys, st, status, &held.feed, &sys.installed()?)
        }
        RunEnd::RestartNeeded => {
            st.phase = Phase::Restart;
            status.needs = Some(words::restart_windows(to));
            Ok(Ran::Blocked(words::restart_windows(to)))
        }
        RunEnd::Later(why) => {
            st.phase = Phase::Idle;
            Ok(Ran::Waiting(why))
        }
        end @ (RunEnd::DiskFull(_) | RunEnd::Failed(_)) => {
            let (full, why) = match end {
                RunEnd::DiskFull(w) => (true, w),
                RunEnd::Failed(w) => (false, w),
                _ => unreachable!("matched above"),
            };
            st.phase = Phase::Idle;
            st.tries += 1;
            if full {
                st.not_before = sys.now() + 3600;
            }
            restore_config_if_kept(sys, st);
            let back_up = st.stopped || watch(sys, &installed.version, HEALTHY_SECS);
            // Three tries of one release, as updates.md says: a failure can
            // pass, as a file another program held, and a later dpkg -i
            // configures a package an earlier one left unpacked.
            let again = if st.tries >= MAX_TRIES {
                refuse(st, to, Some(file.sha256.clone()), Outcome::Failed);
                None
            } else if full {
                Some("in an hour")
            } else {
                Some("within 15 minutes")
            };
            let line = if back_up {
                words::failed(to, &why, &installed.version, st.stopped, again)
            } else {
                words::failed_not_back_up(to, &installed.version)
            };
            Ok(result(sys, st, Outcome::Failed, line, &installed.version, to))
        }
    }
}

/// A release whose package needs `relations`, which nothing installed meets.
/// The status names the step for the person; the result is written once
/// for each new set, so a closed notice stays closed.
#[allow(clippy::too_many_arguments)]
fn lacking(
    sys: &dyn Sys,
    st: &mut State,
    status: &mut UpdaterStatus,
    installed: &Installed,
    to: &str,
    sha256: &str,
    relations: Vec<String>,
    stopped: bool,
) -> Ran {
    let packages: Vec<String> = relations.iter().map(|r| deps::package_of(r)).collect();
    let line = words::lacks_packages(to, &packages, &installed.version, stopped);
    status.needs = Some(line.clone());
    let now = Lacking { version: to.to_string(), sha256: sha256.to_string(), relations };
    let new = st.lacking.as_ref() != Some(&now);
    sys.log(&format!("{to} needs {}, which nothing installed here meets; nothing installs", now.relations.join(", ")));
    st.lacking = Some(now);
    if new {
        result(sys, st, Outcome::Failed, line, &installed.version, to)
    } else {
        Ran::Blocked(line)
    }
}

fn restore_config_if_kept(sys: &dyn Sys, st: &State) -> bool {
    if !st.config_kept {
        return false;
    }
    match sys.restore_config(&kept(sys).join("config-before")) {
        Ok(()) => true,
        Err(e) => {
            sys.log(&format!("couldn't put the config back: {e}"));
            false
        }
    }
}

/// Keeps the release before's package for going back: the service's
/// way-back download or the copy the updater installed last time, checked
/// against the list and the system's check.
fn keep_way_back(sys: &dyn Sys, feed: &Feed, version: &str) {
    let (kind, deb) = sys.install();
    if kind == Install::Mac {
        return;
    }
    let Some(name) = records::file_name(kind, deb, version) else { return };
    let Some(f) = feed.release(version).and_then(|r| r.file(&name)).cloned() else {
        sys.log(&format!("the list names no file of {version} for this computer: no way back"));
        return;
    };
    let dir = kept(sys).join("way-back");
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::create_dir_all(&dir);
    let to = dir.join(&name);
    let mine = kept(sys).join("installed").join(&name);
    let ok = |p: &Path| sha256_file(p).is_ok_and(|s| s == f.sha256) && sys.system_check(p, version).is_ok();
    if mine.is_file() && std::fs::copy(&mine, &to).is_ok() && ok(&to) {
        return;
    }
    if sys.copy_data(&Path::new("update/way-back").join(&name), &to, f.size).is_ok() && ok(&to) {
        return;
    }
    let _ = std::fs::remove_file(&to);
    sys.log(&format!("no way back to {version}: no {} of {version} is kept on this computer", what_of(kind)));
}

/// What a release's file for going back is called on this system.
fn what_of(kind: Install) -> &'static str {
    if kind == Install::Windows {
        "installer"
    } else {
        "package"
    }
}

fn way_back_file(sys: &dyn Sys, feed: &Feed, version: &str) -> Option<PathBuf> {
    let (kind, deb) = sys.install();
    let name = records::file_name(kind, deb, version)?;
    let f = feed.release(version)?.file(&name)?.clone();
    let p = kept(sys).join("way-back").join(&name);
    (sha256_file(&p).ok()? == f.sha256 && sys.system_check(&p, version).is_ok()).then_some(p)
}

/// Watches the service: it must answer as `version` for `need` seconds in
/// a row, from one run, within 10 minutes.
fn watch(sys: &dyn Sys, version: &str, need: u64) -> bool {
    let start = sys.mono();
    let mut since: Option<(u64, u32)> = None;
    while sys.mono().saturating_sub(start) <= WATCH_SECS {
        let t = sys.mono();
        match sys.ask() {
            Some(g) if g.version == version => match since {
                Some((t0, pid)) if pid == g.pid => {
                    if t.saturating_sub(t0) >= need {
                        return true;
                    }
                }
                _ => since = Some((t, g.pid)),
            },
            _ => since = None,
        }
        sys.sleep(LOOK_SECS);
    }
    false
}

/// After the installer: the watch, then the probation or going back.
fn resume(
    sys: &dyn Sys,
    st: &mut State,
    status: &mut UpdaterStatus,
    feed: &Feed,
    installed: &Installed,
) -> Result<Ran, String> {
    let (from, to) = (st.from.clone(), st.to.clone());
    if installed.version != to {
        if installed.version == from {
            // The install didn't happen: a failed try.
            st.phase = Phase::Idle;
            st.tries += 1;
            let again = if st.tries >= MAX_TRIES {
                refuse(st, &to, Some(st.to_sha256.clone()), Outcome::Failed);
                None
            } else {
                Some("within 15 minutes")
            };
            let line = words::failed(&to, "it didn't install", &from, st.stopped, again);
            return Ok(result(sys, st, Outcome::Failed, line, &from, &to));
        }
        // A third release, installed by hand meanwhile: it stays.
        sys.log(&format!("{} was installed by hand while {to} installed", installed.version));
        st.phase = Phase::Idle;
        return Ok(Ran::Nothing);
    }
    st.tries = 0;
    if st.stopped {
        st.phase = Phase::Idle;
        return Ok(result(sys, st, Outcome::Updated, words::updated(&to), &from, &to));
    }
    status.phase = "watching".into();
    status.to = Some(to.clone());
    let _ = write_json(&shown(sys).join("status.json"), &*status);
    if watch(sys, &to, HEALTHY_SECS) {
        let now = sys.now();
        st.phase = Phase::Probation;
        st.started_at = now;
        st.probation_until = now + PROBATION_SECS;
        st.silent = 0;
        status.phase = "probation".into();
        return Ok(result(sys, st, Outcome::Updated, words::updated(&to), &from, &to));
    }
    go_back(sys, st, status, feed, BackWhy::Watch)
}

fn go_back(
    sys: &dyn Sys,
    st: &mut State,
    status: &mut UpdaterStatus,
    feed: &Feed,
    why: BackWhy,
) -> Result<Ran, String> {
    // The list can expire during the watch, a restart or probation.
    // Keep the pending recovery until a fresh list authorizes it.
    if let Some(why) = records::list_time_error(feed.published_unix(), sys.now()) {
        status.blocked = Some(why.into());
        return Ok(Ran::Blocked(why.into()));
    }
    let (from, to) = (st.from.clone(), st.to.clone());
    st.phase = Phase::Idle;
    refuse(st, &to, Some(st.to_sha256.clone()), Outcome::RolledBack);
    // Said at once, so the release before, once it runs, doesn't fetch
    // the refused one again while its watch lasts.
    status.phase = "installing".into();
    status.to = Some(from.clone());
    status.refused = st.refused.last().cloned();
    let _ = write_json(&shown(sys).join("status.json"), &*status);
    if !ai_releases::assess::adjacent(feed, &from, &to) {
        refuse(st, &to, Some(st.to_sha256.clone()), Outcome::Failed);
        return Ok(result(sys, st, Outcome::Failed, words::no_back(&to, &from, &NoBack::Between), &from, &to));
    }
    if !ai_releases::may_go_back(feed, &from, &to) || sys.installed()?.version != to {
        refuse(st, &to, Some(st.to_sha256.clone()), Outcome::Failed);
        return Ok(result(sys, st, Outcome::Failed, words::no_back(&to, &from, &NoBack::NotAllowed), &from, &to));
    }
    let (kind, _) = sys.install();
    let pkg = if kind == Install::Mac { None } else { way_back_file(sys, feed, &from) };
    if kind != Install::Mac && pkg.is_none() {
        refuse(st, &to, Some(st.to_sha256.clone()), Outcome::Failed);
        let line = words::no_back(&to, &from, &NoBack::NoCopy(what_of(kind)));
        return Ok(result(sys, st, Outcome::Failed, line, &from, &to));
    }
    let settings_back = restore_config_if_kept(sys, st);
    sys.log(&format!("going back from {to} to {from}"));
    match sys.go_back(pkg.as_deref(), &from, st.stopped) {
        RunEnd::Done => {
            restore_config_if_kept(sys, st);
            if let Ok(i) = sys.installed() {
                st.seen = Some(i);
            }
            if !st.stopped && !watch(sys, &from, HEALTHY_SECS) {
                return Ok(result(
                    sys,
                    st,
                    Outcome::Failed,
                    words::no_back(&to, &from, &NoBack::NotBackUp),
                    &from,
                    &to,
                ));
            }
            let mut line = words::rolled_back(&to, &from, &why);
            if settings_back {
                line = format!("{line} {}", words::settings_back(&to));
            }
            Ok(result(sys, st, Outcome::RolledBack, line, &from, &to))
        }
        RunEnd::RestartNeeded => {
            let line = format!("{} {}", words::rolled_back(&to, &from, &why), words::restart_windows(&from));
            Ok(result(sys, st, Outcome::RolledBack, line, &from, &to))
        }
        RunEnd::Later(e) | RunEnd::Failed(e) | RunEnd::DiskFull(e) => {
            Ok(result(sys, st, Outcome::Failed, words::no_back(&to, &from, &NoBack::Failed(e)), &from, &to))
        }
    }
}

/// One run on probation: the release must answer, and the models served
/// before must start.
fn probation(
    sys: &dyn Sys,
    st: &mut State,
    status: &mut UpdaterStatus,
    feed: Option<&Feed>,
    now: u64,
    boot: &str,
) -> Result<Ran, String> {
    if now >= st.probation_until {
        sys.log(&format!("{} passed its probation", st.to));
        st.phase = Phase::Idle;
        return Ok(Ran::Nothing);
    }
    status.phase = "probation".into();
    if sys.stopped() {
        st.silent = 0;
        return Ok(Ran::Probation);
    }
    if now.saturating_sub(st.last_run) > SILENT_GAP_SECS || boot != st.last_boot {
        st.silent = 0;
    }
    let mut answer = None;
    for i in 0..3 {
        if let Some(g) = sys.ask().filter(|g| g.version == st.to) {
            answer = Some(g);
            break;
        }
        if i < 2 {
            sys.sleep(60);
        }
    }
    let Some(feed) = feed else { return Ok(Ran::Probation) };
    let Some(g) = answer else {
        st.silent += 1;
        sys.log(&format!("{} didn't answer ({} run(s) in a row)", st.to, st.silent));
        if st.silent >= 2 {
            return go_back(sys, st, status, feed, BackWhy::Silent);
        }
        return Ok(Ran::Probation);
    };
    st.silent = 0;
    // A model the release before served must start again within 30
    // minutes. One the person removed since doesn't count.
    let late = now.saturating_sub(st.started_at) >= MODEL_SECS;
    let models = st.models.clone();
    for m in &models {
        let Some(state) = g.models.iter().find(|x| &x.model == m).map(|x| x.state.as_str()) else { continue };
        if state == "failed" || (late && state != "ready" && state != "unhealthy") {
            sys.log(&format!("{} couldn't start {m} (its engine is {state})", st.to));
            return go_back(sys, st, status, feed, BackWhy::Model(m.clone()));
        }
    }
    Ok(Ran::Probation)
}

/// The config's `[update]`, as far as the updater reads it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct ConfigUpdate {
    #[serde(default = "yes")]
    pub check: bool,
    #[serde(default = "yes")]
    pub auto: bool,
    #[serde(default)]
    pub channel: Option<String>,
}

fn yes() -> bool {
    true
}

impl Default for ConfigUpdate {
    fn default() -> Self {
        ConfigUpdate { check: true, auto: true, channel: None }
    }
}

/// `[update]` of a config's text; the defaults when it has none or can't
/// be read. Keys the updater doesn't use are passed over.
pub fn config_update(text: &str) -> ConfigUpdate {
    #[derive(Deserialize)]
    struct Whole {
        #[serde(default)]
        update: Option<ConfigUpdate>,
    }
    toml::from_str::<Whole>(text).ok().and_then(|w| w.update).unwrap_or_default()
}

/// The config's `data_dir`, when it names one.
#[cfg_attr(windows, allow(dead_code))]
pub fn config_data_dir(text: &str) -> Option<PathBuf> {
    #[derive(Deserialize)]
    struct Whole {
        #[serde(default)]
        data_dir: Option<PathBuf>,
    }
    toml::from_str::<Whole>(text).ok().and_then(|w| w.data_dir).filter(|d| d.is_absolute())
}

/// The SHA-256 of a file, in lowercase hex.
pub fn sha256_file(path: &Path) -> std::io::Result<String> {
    use sha2::Digest;
    use std::io::Read;
    let mut f = std::fs::File::open(path)?;
    let mut h = sha2::Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(ai_releases::hex(&h.finalize()))
}

/// The version a `6529-ai --version` line names.
pub fn version_of(output: &str) -> Option<String> {
    let first = output.lines().next()?.trim();
    let v = first.strip_prefix("6529-ai ")?.trim();
    Version::parse(v).ok().map(|_| v.to_string())
}

/// What Inno Setup's exit code means for the updater (`docs/updates.md`,
/// section 8.2).
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub fn inno_outcome(code: Option<i32>) -> RunEnd {
    match code {
        Some(0) => RunEnd::Done,
        Some(3010) => RunEnd::RestartNeeded,
        Some(7) => RunEnd::Later("Setup couldn't prepare to install, as when another program holds a file".into()),
        Some(2 | 5) => RunEnd::Failed(format!("Setup stopped before it finished (code {})", code.unwrap_or(0))),
        Some(c) => RunEnd::Failed(format!("Setup ended with code {c}")),
        None => RunEnd::Failed("Setup was ended by a signal".into()),
    }
}

/// What a failed `dpkg -i` means, from its words (in English, as the
/// updater runs it with `LC_ALL=C`).
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
pub fn dpkg_outcome(code: Option<i32>, stderr: &str) -> RunEnd {
    if code == Some(0) {
        return RunEnd::Done;
    }
    let last = stderr.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
    if stderr.contains("dpkg frontend lock")
        || stderr.contains("dpkg status database is locked")
        || stderr.contains("lock-frontend")
    {
        RunEnd::Later("another program holds dpkg's lock".into())
    } else if stderr.contains("No space left on device") {
        RunEnd::DiskFull(format!("this computer's disk is full ({last})"))
    } else {
        RunEnd::Failed(format!("dpkg ended with code {}: {last}", code.unwrap_or(-1)))
    }
}

/// What `spctl -a -t open --context context:primary-signature -v` says of
/// a disk image, as the Mac updater's check (`docs/updates.md`, section
/// 8.4): accepted, with Gatekeeper's source "Notarized Developer ID".
/// spctl is part of every macOS and accepts a stapled ticket without the
/// network. It writes "FILE: accepted" or "FILE: rejected", then
/// "source=...", to its standard error; the line returned names the
/// source, not the file's path.
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
pub fn gatekeeper_outcome(code: Option<i32>, stdout: &str, stderr: &str) -> Result<(), String> {
    let text = format!("{stdout}\n{stderr}");
    let source = text.lines().find_map(|l| l.trim().strip_prefix("source=")).map(str::trim);
    match (code, source) {
        (Some(0), Some("Notarized Developer ID")) => Ok(()),
        (Some(0), s) => Err(format!(
            "Gatekeeper accepts its disk image, but not as notarized: {}",
            s.unwrap_or("it names no source")
        )),
        (Some(c), s) => Err(format!(
            "Gatekeeper refuses its disk image (spctl ended with code {c}): {}",
            s.unwrap_or("it names no source")
        )),
        (None, _) => Err(format!("spctl didn't run: {}", stderr.trim())),
    }
}

/// A line for `updater.log`, with any word that looks like a sign-in link
/// or a token taken out: testers post these lines in public.
pub fn log_safe(line: &str) -> String {
    line.split_whitespace()
        .map(|w| if w.contains("token=") || w.contains("/login?") { "[link removed]" } else { w })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
pub(crate) mod tests;
