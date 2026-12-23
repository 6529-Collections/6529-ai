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
    self, DebPackage, Gap, Install, Outcome, Ready, Refused, Settings, UpdateConfig, UpdaterResult, UpdaterStatus,
    When, RECORD_FORMAT,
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
    /// Windows copied the files but could not set up the service or updater.
    #[cfg_attr(not(any(windows, test)), allow(dead_code))]
    RegistrationFailed,
    /// Not installed, for a passing reason that doesn't count as a try:
    /// another install held the system's installer.
    Later(String),
    /// A failed try, and why.
    Failed(String),
    /// The disk is full: a failed try, and the next waits an hour.
    #[cfg_attr(windows, allow(dead_code))]
    DiskFull(String),
}

/// An unpacked app in the disposable copying folder. Cancellation drops
/// the temporary copy even when a final check defers the install.
pub struct StagedApp(PathBuf);

impl Drop for StagedApp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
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
    /// The settings from the same config as the service.
    fn config_update(&self) -> Result<UpdateConfig, String>;
    /// The data folder for this installation.
    fn data(&self) -> &Path;
    /// The installed release.
    fn installed(&self) -> Result<Installed, String>;
    /// Reads a file below the data folder with no link followed.
    fn read_data(&self, rel: &Path, max: u64) -> Result<Vec<u8>, String> {
        fsx::read(self.data(), rel, max)
    }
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
    /// Unpack a disk image before the last checks of work and preferences.
    fn stage_package(&self, _file: &Path) -> Result<Option<StagedApp>, String> {
        Ok(None)
    }
    /// Whether the person stopped the service.
    fn stopped(&self) -> bool;
    /// The system confirms that the service failed and no process runs.
    /// A missing or unreadable gap reply alone doesn't establish this.
    fn crashed(&self) -> bool;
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
    /// The live Debian settings, for checking the saved bytes before dpkg runs.
    fn deb_config(&self) -> Option<Vec<u8>> {
        None
    }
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
    /// A recovery is in progress. The restored release still has to answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovering: Option<BackWhy>,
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
    /// The updater can put this copy back automatically.
    #[serde(default)]
    pub config_kept: bool,
    /// Debian keeps a private copy for the operator to check by hand.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_before_sha256: Option<String>,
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
    /// A failed probation check deferred recovery before the installer ran.
    #[serde(default)]
    pub retry_health_check: bool,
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
    /// First unanswered probe in this run of missed probes.
    #[serde(default)]
    pub silent_since: Option<u64>,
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

/// On Linux, rename alone doesn't make a file or its directory entry durable.
fn sync_linux(path: &Path) -> std::io::Result<()> {
    #[cfg(target_os = "linux")]
    std::fs::File::open(path)?.sync_all()?;
    #[cfg(not(target_os = "linux"))]
    let _ = path;
    Ok(())
}

fn replace_file(tmp: &Path, path: &Path) -> std::io::Result<()> {
    sync_linux(tmp)?;
    std::fs::rename(tmp, path)?;
    if let Some(parent) = path.parent() {
        sync_linux(parent)?;
    }
    Ok(())
}

fn write_json<T: Serialize>(path: &Path, v: &T) -> Result<(), String> {
    let mut bytes = serde_json::to_vec_pretty(v).map_err(|e| e.to_string())?;
    bytes.push(b'\n');
    let tmp = path.with_extension("new");
    std::fs::write(&tmp, &bytes).map_err(|e| format!("couldn't write {}: {e}", tmp.display()))?;
    replace_file(&tmp, path).map_err(|e| format!("couldn't write {}: {e}", path.display()))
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
                .and_then(|()| replace_file(&tmp, &path))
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

struct RunLock(std::fs::File);

impl Drop for RunLock {
    fn drop(&mut self) {
        // A process forked by another thread can still hold a copy of the
        // descriptor. Release the lock as soon as this run finishes.
        let _ = self.0.unlock();
    }
}

/// A second updater must leave the first one's state and staged files alone.
/// The OS drops this lock on process exit. Keep the file so the next process
/// always locks the same file, including after an interrupted install.
fn lock_run(dir: &Path) -> std::io::Result<Option<RunLock>> {
    lock_file(&dir.join("run.lock"))
}

fn lock_file(path: &Path) -> std::io::Result<Option<RunLock>> {
    let file = std::fs::OpenOptions::new().write(true).create(true).truncate(false).open(path)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(RunLock(file))),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(e)) => Err(e),
    }
}

/// The final gap probe closes admission until the installer returns.
/// Only the updater writes here. The service needs read access alone.
fn close_admission(sys: &dyn Sys) -> Result<RunLock, String> {
    let path = shown(sys).join(records::ADMISSION_LOCK);
    // Only this empty file must be readable under a restrictive umask.
    // Leave the other files and the service's write permissions alone.
    #[cfg(target_os = "linux")]
    match std::fs::File::create_new(&path) {
        Ok(file) => {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(std::fs::Permissions::from_mode(0o644))
                .map_err(|e| format!("couldn't let the service read the admission lock: {e}"))?;
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(format!("couldn't create the admission lock: {e}")),
    }
    lock_file(&path)
        .map_err(|e| format!("couldn't lock admission for the update: {e}"))?
        .ok_or_else(|| "Another update holds the admission lock.".to_string())
}

/// Older services answer the activity check but cannot stop taking new work.
fn waiting_for_drain(status: &mut UpdaterStatus) -> Ran {
    let line = "6529 AI couldn't pause new requests. Stop the service or choose Update now to interrupt work.";
    status.needs = Some(line.into());
    Ran::Waiting(line.into())
}

/// One run of the updater.
///
/// # Errors
///
/// What stopped the run before it could write its status.
pub fn run(sys: &dyn Sys) -> Result<Ran, String> {
    std::fs::create_dir_all(sys.dir()).map_err(|e| format!("couldn't make the updater folder: {e}"))?;
    let Some(_lock) = lock_run(sys.dir()).map_err(|e| format!("couldn't lock the updater folder: {e}"))? else {
        return Ok(Ran::Waiting("Another updater is already running.".into()));
    };
    for d in [kept(sys), work(sys), shown(sys)] {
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
    let awaiting_restart = st.phase == Phase::Restart && !st.last_boot.is_empty();
    let ran = step(sys, &mut st, &mut status, now, &boot);
    // The release in place as the run ends: an install or a way back
    // changed it.
    if let Ok(i) = sys.installed() {
        status.installed = Some(i.version);
    }
    st.last_run = now;
    // Keep the original boot if a run after the restart must wait for a list.
    if !awaiting_restart || st.phase != Phase::Restart {
        st.last_boot = boot;
    }
    status.list_sequence = st.floor;
    if st.recovering.is_none() {
        status.refused = st.refused.last().cloned();
    }
    // The phase the run ends in; the ones it passed through, such as a way
    // back, were written as they began.
    status.phase = match st.phase {
        Phase::Idle => "idle",
        Phase::Installing => "installing",
        Phase::Restart => "installing",
        Phase::Probation => "probation",
    }
    .into();
    status.to = (st.phase != Phase::Idle).then(|| pending_version(&st).to_string());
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

fn preferences(sys: &dyn Sys) -> Result<UpdateConfig, String> {
    let mut cfg = sys.config_update()?;
    let page: Settings = match fsx::read_optional(sys.data(), Path::new("update.json"), records::SETTINGS_LIMIT) {
        Ok(None) => Settings::default(),
        Ok(Some(b)) => serde_json::from_slice(&b).map_err(|_| records::SETTINGS_ERROR)?,
        Err(_) => return Err(records::SETTINGS_ERROR.into()),
    };
    (cfg.check, cfg.auto) = records::in_force(cfg.check, cfg.auto, page);
    Ok(cfg)
}

fn waiting_for_settings(status: &mut UpdaterStatus, why: String) -> Ran {
    status.blocked = Some(why.clone());
    Ran::Blocked(why)
}

fn read_ready(sys: &dyn Sys) -> Option<Ready> {
    let bytes = sys.read_data(Path::new("update/ready.json"), 4096).ok()?;
    serde_json::from_slice::<Ready>(&bytes).ok().filter(|r| r.format == RECORD_FORMAT)
}

fn asked_now(ready: &Ready, now: u64) -> bool {
    ready.now && now.checked_sub(ready.now_at).is_some_and(|age| age < 3600)
}

fn pending_version(st: &State) -> &str {
    if st.recovering.is_some() {
        &st.from
    } else {
        &st.to
    }
}

fn restart_needed(st: &State, status: &mut UpdaterStatus) -> Ran {
    let line = words::restart_windows(pending_version(st));
    status.needs = Some(line.clone());
    Ran::Blocked(line)
}

fn step(sys: &dyn Sys, st: &mut State, status: &mut UpdaterStatus, now: u64, boot: &str) -> Result<Ran, String> {
    if sys.install().0 == Install::Deb {
        // An older updater could record a copy before its bytes reached
        // disk. Never replay it or its undo file over the live settings.
        st.config_kept = false;
    }
    if st.phase == Phase::Restart && (boot.is_empty() || st.last_boot.is_empty() || boot == st.last_boot) {
        return Ok(restart_needed(st, status));
    }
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
            } else if installed.version != seen.version {
                // Another release installed by hand: the refusal of
                // releases over one installed again ends.
                st.refused.retain(|r| r.outcome != Outcome::Reinstalled);
                st.phase = Phase::Idle;
            }
        }
    }
    if st.recovering.is_none() {
        st.seen = Some(installed.clone());
    }

    let config = preferences(sys);
    let enabled = config.as_ref().is_ok_and(|c| c.check && c.auto);
    if !enabled || boot != st.last_boot || now.saturating_sub(st.last_run) > SILENT_GAP_SECS {
        st.silent_since = None;
    }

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

    if matches!(st.phase, Phase::Installing | Phase::Restart) {
        // Finish interrupted work before considering a new installation.
        st.last_boot = boot.to_string();
        if let Some(why) = st.recovering.take() {
            return Ok(check_recovery(sys, st, status, &why, &installed));
        }
        st.phase = Phase::Installing;
        if installed.version == st.to && sys.install().0 == Install::Deb {
            if let Err(e) = recover_installed_deb(sys, st, &held.feed) {
                // A missing future rollback file must not skip this release's health check.
                sys.log(&format!("couldn't recover the installed package for {}: {e}", st.to));
            }
        }
        return resume(sys, st, status, &held.feed, &installed);
    }
    let config = match config {
        Ok(cfg) => cfg,
        Err(e) => return Ok(waiting_for_settings(status, e)),
    };
    let a = assess(&held.feed, &Build { version: &installed.version, channel: config.channel.as_deref() });
    if st.phase == Phase::Probation {
        if !enabled {
            sys.log("automatic updates are off: the probation ends");
            st.phase = Phase::Idle;
        } else {
            if !a.is_urgent() {
                return probation(sys, st, status, Some(&held.feed), now, boot);
            }
            sys.log("an urgent release or an unsafe running version cuts the probation short");
            st.phase = Phase::Idle;
        }
    }

    if !enabled {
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
    let Some(ready) = read_ready(sys).filter(|r| r.version == latest.version) else {
        return Ok(Ran::Waiting(format!("the service hasn't downloaded {} yet", latest.version)));
    };
    if ready.name != file.name || ready.size != file.size || ready.sha256 != file.sha256 {
        return Ok(Ran::Waiting(format!("the service's download of {} isn't the file the list names", latest.version)));
    }
    // Update now asked within the last hour.
    let now_asked = asked_now(&ready, now);
    if let Some(o) = is_refused(st, &latest.version, &file.sha256) {
        let by_hand = matches!(o, Outcome::ByHand | Outcome::Reinstalled);
        if !(by_hand && now_asked) {
            return Ok(Ran::Waiting(words::refused(o, &latest.version)));
        }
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
        st.silent_since = None;
    }
    if let Err(wait) = gap_for_install(sys, st, status, &ready, a.is_urgent()) {
        return Ok(wait);
    }
    install(sys, st, status, &held, &installed, &ready, &file, a.is_urgent(), &config)
}

/// An install or a recovery can spend minutes checking files or watching
/// the service. Check the list again before changing anything.
fn still_current(sys: &dyn Sys, st: &mut State, status: &mut UpdaterStatus, feed: &Feed) -> Result<(), Ran> {
    if newest_list(sys, st).map_err(Ran::Waiting)?.feed != *feed {
        return Err(Ran::Waiting("The release list changed during the check.".into()));
    }
    if let Some(why) = records::list_time_error(feed.published_unix(), sys.now()) {
        status.blocked = Some(why.into());
        return Err(Ran::Blocked(why.into()));
    }
    Ok(())
}

/// Ask before copying a large installer and again before running it.
fn gap_for_install(
    sys: &dyn Sys,
    st: &mut State,
    status: &mut UpdaterStatus,
    ready: &Ready,
    urgent: bool,
) -> Result<(bool, Option<Gap>), Ran> {
    let stopped = sys.stopped();
    let gap = sys.ask();
    let now = sys.now();
    if gap.is_some() || stopped {
        st.silent_since = None;
    }
    let kind = gap.as_ref().map_or(records::GapKind::Safe, |g| g.gap);
    let asked = asked_now(ready, now);
    let why = match records::when_to_install(kind, urgent, asked, st.ready_since, now) {
        When::VoteWindow => "It installs once 6529 AI is idle, after 01:30 UTC.",
        When::Wait => "It installs once 6529 AI is idle.",
        When::Now
            if !asked
                && !stopped
                && gap.is_none()
                && now.saturating_sub(*st.silent_since.get_or_insert(now)) < 3600 =>
        {
            "6529 AI doesn't answer. The updater waits an hour."
        }
        When::Now => return Ok((stopped, gap)),
    };
    status.waiting_for = Some(why.into());
    Err(Ran::Waiting(why.into()))
}

/// A check that defers or fails must leave room for the next download.
struct WorkCopy<'a>(&'a Path);

impl Drop for WorkCopy<'_> {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(self.0);
    }
}

#[allow(clippy::too_many_arguments)]
fn install(
    sys: &dyn Sys,
    st: &mut State,
    status: &mut UpdaterStatus,
    held: &Held,
    installed: &Installed,
    ready: &Ready,
    file: &ai_releases::ReleaseFile,
    urgent: bool,
    config: &UpdateConfig,
) -> Result<Ran, String> {
    let to = ready.version.as_str();
    // The copy is what installs.
    let copy = work(sys).join(&file.name);
    let _ = std::fs::remove_file(&copy);
    let _cleanup = WorkCopy(&copy);
    match sys.copy_data(&Path::new("update/download").join(&file.name), &copy, file.size) {
        Ok(n) if n == file.size => {}
        Ok(n) => return Ok(Ran::Waiting(format!("the service's file of {to} has {n} bytes, not {}", file.size))),
        Err(e) if e.contains("No space") || e.contains("disk is full") => {
            status.blocked = Some(words::DISK_FULL.into());
            return Ok(Ran::Blocked(words::DISK_FULL.into()));
        }
        Err(e) => return Ok(Ran::Waiting(e)),
    }
    if !matches_release(&copy, file).map_err(|e| format!("couldn't read {}: {e}", copy.display()))? {
        return Ok(Ran::Waiting(format!("the service's file of {to} doesn't match the list's SHA-256")));
    }
    if let Err(e) = sys.system_check(&copy, to) {
        sys.log(&format!("{to}'s package fails the system's check: {e}"));
        refuse(st, to, Some(file.sha256.clone()), Outcome::Failed);
        let line = words::failed(to, &e, &installed.version, sys.stopped(), None);
        return Ok(result(sys, st, Outcome::Failed, line, &installed.version, to));
    }
    // dpkg -i doesn't fetch what a package needs, and leaves one that
    // lacks something unpacked, with the service down: nothing installs
    // until the system has it. Not a refusal: the next run, or Update
    // now, installs it once the person has added it.
    match sys.depends(&copy).and_then(|d| sys.unmet(&d)) {
        Ok(left) if left.is_empty() => st.lacking = None,
        Ok(left) => {
            return Ok(lacking(sys, st, status, installed, to, &file.sha256, left, sys.stopped()));
        }
        Err(e) => {
            return Ok(Ran::Waiting(format!("couldn't check what {to} needs: {e}")));
        }
    }
    // The way back: the release before's own package, checked as a new one.
    let saved = keep_way_back(sys, &held.feed, &installed.version)
        .map_err(|e| format!("couldn't save the previous package: {e}"))?;
    if sys.install().0 == Install::Deb {
        // Leave a durable, checked copy for recovery even if dpkg finishes
        // immediately before a shutdown, before we move the file into kept/.
        sync_linux(&copy)
            .and_then(|()| sync_linux(&work(sys)))
            .map_err(|e| format!("couldn't save the package before installing: {e}"))?;
    }
    let staged = match sys.stage_package(&copy) {
        Ok(app) => app,
        Err(e) if e.contains("No space") || e.contains("disk is full") => {
            status.blocked = Some(words::DISK_FULL.into());
            return Ok(Ran::Blocked(words::DISK_FULL.into()));
        }
        Err(e) => return Ok(Ran::Waiting(e)),
    };
    // Copying and checking both packages can take long enough for the
    // person to change settings, install by hand or start more work.
    if let Err(wait) = still_current(sys, st, status, &held.feed) {
        return Ok(wait);
    }
    let before = kept(sys).join("config-before");
    let deb = sys.install().0 == Install::Deb;
    let staged_config = before.with_extension("new");
    let _config_cleanup = if deb { Some(WorkCopy(&staged_config)) } else { None };
    if deb {
        let _ = std::fs::remove_file(&staged_config);
    }
    if !matches!(sys.keep_config(if deb { &staged_config } else { &before }), Ok(true)) {
        return Ok(waiting_for_settings(status, "Couldn't keep a copy of 6529-ai.toml.".into()));
    }
    let admission = close_admission(sys)?;
    let asked_before = asked_now(ready, sys.now());
    let (stopped, gap) = match gap_for_install(sys, st, status, ready, urgent) {
        Ok(pair) => pair,
        Err(wait) => return Ok(wait),
    };
    if sys.installed()? != *installed || read_ready(sys).as_ref() != Some(ready) || sys.stopped() != stopped {
        return Ok(Ran::Waiting("The install or its download changed during the check.".into()));
    }
    match preferences(sys) {
        Ok(current) if !(current.check && current.auto) => return Ok(Ran::Nothing),
        Ok(current) if &current != config => {
            return Ok(Ran::Waiting("The update settings changed during the check.".into()))
        }
        Ok(_) => {}
        Err(e) => return Ok(waiting_for_settings(status, e)),
    }
    let cleared = match &gap {
        Some(g) if g.version != installed.version => return Ok(waiting_for_drain(status)),
        Some(g) => g.draining,
        None => stopped || sys.crashed(),
    };
    let now = sys.now();
    let requested = asked_now(ready, now);
    if asked_before && !requested {
        return Ok(Ran::Waiting("Update now expired during the check.".into()));
    }
    if !requested && !cleared {
        return Ok(waiting_for_drain(status));
    }
    if !requested && records::in_vote_window(now) {
        return Ok(Ran::Waiting("It installs once 6529 AI is idle, after 01:30 UTC.".into()));
    }
    if let Some(why) = records::list_time_error(held.feed.published_unix(), now) {
        status.blocked = Some(why.into());
        return Ok(Ran::Blocked(why.into()));
    }
    // A normal skip also has no automatic rollback, even with a saved
    // package. Do not insist on a forbidden fallback for an urgent move
    // or to get off a release the signed list no longer permits.
    if sys.install().0 == Install::Deb && !requested {
        let allowed = ai_releases::may_go_back(&held.feed, &installed.version, to);
        let intervention = urgent || !ai_releases::may_install(&held.feed, &installed.version);
        if (allowed && !saved) || (!allowed && !intervention) {
            let line = format!(
                "6529 AI cannot automatically go back to {}. Before updating, back up your settings and data. \
                 Then choose Update now or install the matching Debian package by hand.",
                installed.version
            );
            status.needs = Some(line.clone());
            return Ok(Ran::Blocked(line));
        }
    }
    if !requested
        && (st.refused.iter().any(|r| r.outcome == Outcome::Reinstalled) || is_refused(st, to, &file.sha256).is_some())
    {
        return Ok(Ran::Waiting("Update now expired during the check.".into()));
    }
    // Publish the snapshot only for the install about to run. The .deb
    // keeps existing settings and can append session defaults. We cannot
    // attribute a later change to the installer or to the operator.
    st.config_before_sha256 = if deb {
        let bytes = std::fs::read(&staged_config).map_err(|e| format!("couldn't read the saved settings: {e}"))?;
        if bytes.is_empty() || sys.deb_config().as_deref() != Some(bytes.as_slice()) {
            return Ok(Ran::Waiting("The settings changed during the check.".into()));
        }
        replace_file(&staged_config, &before)
            .map_err(|e| format!("couldn't save the settings before installing: {e}"))?;
        Some(ai_releases::sha256_hex(&bytes))
    } else {
        None
    };
    st.config_kept = !deb;
    if requested {
        st.refused.retain(|r| r.version != to && r.outcome != Outcome::Reinstalled);
    }
    if st.to != to || st.to_sha256 != file.sha256 {
        st.tries = 0;
    }
    st.models = gap
        .as_ref()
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
    let package = staged.as_ref().map_or(copy.as_path(), |app| app.0.as_path());
    let end = sys.install_package(package, to, stopped);
    drop(admission);
    drop(staged);
    match end {
        RunEnd::RegistrationFailed => {
            // The old program may already be gone. Do not use the ordinary
            // retry path or let a stopped service count as a healthy install.
            st.phase = Phase::Idle;
            refuse(st, to, Some(file.sha256.clone()), Outcome::Failed);
            st.seen = sys.installed().ok();
            write_json(&sys.dir().join(STATE_FILE), &*st)?;
            if !stopped && st.seen.as_ref().is_some_and(|i| i.version == to) {
                let recovery = go_back(sys, st, status, &held.feed, BackWhy::Watch)?;
                if matches!(&recovery, Ran::Result(..)) || st.phase == Phase::Restart {
                    return Ok(recovery);
                }
            }
            Ok(registration_failed(sys, st, status))
        }
        RunEnd::Done | RunEnd::RestartNeeded => {
            // Kept for the next update's way back.
            if let Err(e) = keep_installed(sys, &copy, &file.name) {
                sys.log(&format!("couldn't keep the installed package for {to}: {e}"));
            }
            if end == RunEnd::RestartNeeded {
                st.phase = Phase::Restart;
                return Ok(restart_needed(st, status));
            }
            let now_installed = sys.installed()?;
            st.seen = Some(now_installed.clone());
            resume(sys, st, status, &held.feed, &now_installed)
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

fn keep_installed(sys: &dyn Sys, copy: &Path, name: &str) -> std::io::Result<()> {
    let dir = kept(sys).join("installed");
    if dir.try_exists()? {
        std::fs::remove_dir_all(&dir)?;
    }
    std::fs::create_dir_all(&dir)?;
    let dest = dir.join(name);
    if std::fs::rename(copy, &dest).is_err() {
        std::fs::copy(copy, &dest)?;
    }
    sync_linux(&dest)?;
    sync_linux(&dir)?;
    sync_linux(&kept(sys))
}

/// RC12 clears way-back before looking for its own package on the next
/// update. The service may already have replaced its download. Give the
/// checked file a second name without using space the installer needs.
fn keep_restored_package(sys: &dyn Sys, package: &Path) -> std::io::Result<()> {
    let dir = kept(sys).join("installed");
    std::fs::create_dir_all(&dir)?;
    let dest = dir.join(package.file_name().ok_or(std::io::ErrorKind::InvalidInput)?);
    let tmp = dir.join("restored.new");
    let _cleanup = WorkCopy(&tmp);
    if tmp.try_exists()? {
        std::fs::remove_file(&tmp)?;
    }
    std::fs::hard_link(package, &tmp)?;
    replace_file(&tmp, &dest)?;
    sync_linux(&kept(sys))
}

/// RC12 can lose its post-dpkg copy when power is cut during the watch.
/// Check the exact signed file and install identity before rebuilding it.
fn recover_installed_deb(sys: &dyn Sys, st: &State, feed: &Feed) -> Result<(), String> {
    let (kind, deb) = sys.install();
    let name = records::file_name(kind, deb, &st.to).ok_or("unknown package")?;
    let file = feed.release(&st.to).and_then(|r| r.file(&name)).ok_or("package no longer listed")?;
    if file.sha256 != st.to_sha256 {
        return Err("the signed package has changed".into());
    }
    let valid = |path: &Path| matches_release(path, file).unwrap_or(false) && sys.system_check(path, &st.to).is_ok();
    let copy = work(sys).join(&name);
    let _cleanup = WorkCopy(&copy);
    if valid(&kept(sys).join("installed").join(&name)) {
        return Ok(());
    }
    if !valid(&copy) {
        let _ = std::fs::remove_file(&copy);
        sys.copy_data(&Path::new("update/download").join(&name), &copy, file.size)?;
        if !valid(&copy) {
            return Err("no checked copy remains".into());
        }
    }
    keep_installed(sys, &copy, &name).map_err(|e| e.to_string())
}

/// Keeps the release before's package for going back: the service's
/// way-back download or the copy the updater installed last time, checked
/// against the list and the system's check.
fn keep_way_back(sys: &dyn Sys, feed: &Feed, version: &str) -> std::io::Result<bool> {
    let (kind, deb) = sys.install();
    if kind == Install::Mac {
        return Ok(false);
    }
    let Some(name) = records::file_name(kind, deb, version) else { return Ok(false) };
    let Some(f) = feed.release(version).and_then(|r| r.file(&name)).cloned() else {
        sys.log(&format!("the list names no file of {version} for this computer: no way back"));
        return Ok(false);
    };
    let dir = kept(sys).join("way-back");
    let to = dir.join(&name);
    let mine = kept(sys).join("installed").join(&name);
    let ok = |p: &Path| matches_release(p, &f).unwrap_or(false) && sys.system_check(p, version).is_ok();
    // Following a rollback this may already be the only checked copy.
    if !ok(&to) {
        if dir.try_exists()? {
            std::fs::remove_dir_all(&dir)?;
        }
        std::fs::create_dir_all(&dir)?;
        let copied = mine.is_file() && std::fs::copy(&mine, &to).is_ok() && ok(&to);
        if !copied {
            let _ = std::fs::remove_file(&to);
            if sys.copy_data(&Path::new("update/way-back").join(&name), &to, f.size).is_err() || !ok(&to) {
                let _ = std::fs::remove_file(&to);
                sys.log(&format!(
                    "no way back to {version}: no {} of {version} is kept on this computer",
                    what_of(kind)
                ));
                return Ok(false);
            }
        }
    }
    sync_linux(&to)?;
    sync_linux(&dir)?;
    sync_linux(&kept(sys))?;
    Ok(true)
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
    (matches_release(&p, &f).ok()? && sys.system_check(&p, version).is_ok()).then_some(p)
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
        st.retry_health_check = false;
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
    st.retry_health_check = st.phase == Phase::Probation;
    let (from, to) = (st.from.clone(), st.to.clone());
    if !ai_releases::assess::adjacent(feed, &from, &to) {
        return Ok(recovery_failed(sys, st, NoBack::Between));
    }
    if !ai_releases::may_go_back(feed, &from, &to) {
        return Ok(recovery_failed(sys, st, NoBack::NotAllowed));
    }
    let (kind, _) = sys.install();
    let pkg = if kind == Install::Mac { None } else { way_back_file(sys, feed, &from) };
    if let Err(wait) = still_current(sys, st, status, feed) {
        return Ok(wait);
    }
    let current = sys.installed()?;
    if current.version != to || st.seen.as_ref().is_some_and(|seen| seen != &current) {
        return Ok(recovery_failed(sys, st, NoBack::NotAllowed));
    }
    if kind != Install::Mac && pkg.is_none() {
        return Ok(recovery_failed(sys, st, NoBack::NoCopy(what_of(kind))));
    }
    let admission = close_admission(sys)?;
    let busy = sys.ask().map_or_else(
        || !sys.crashed(),
        |g| {
            // A stalled model cannot veto its own recovery. Protect any
            // other model, request or hosted session still running.
            let stalled = matches!(&why, BackWhy::Model(name)
            if g.why.as_deref() == Some(records::MODEL_STARTING)
                && !g.models.iter().any(|m| &m.model != name
                    && matches!(m.state.as_str(), "preparing" | "starting" | "restarting")));
            !g.draining || g.version != to || (g.gap == records::GapKind::Busy && !stalled)
        },
    );
    let config = match preferences(sys) {
        Ok(cfg) => cfg,
        Err(e) => return Ok(waiting_for_settings(status, e)),
    };
    if !(config.check && config.auto) || sys.stopped() {
        st.phase = Phase::Idle;
        return Ok(Ran::Nothing);
    }
    if busy || records::in_vote_window(sys.now()) {
        let wait = "Going back waits until work finishes and the vote window ends.";
        status.waiting_for = Some(wait.into());
        return Ok(Ran::Waiting(wait.into()));
    }
    if let Some(path) = pkg.as_deref() {
        // A failure here must leave the original available for recovery now.
        if let Err(e) = keep_restored_package(sys, path) {
            sys.log(&format!("couldn't keep the {} for {from} for the next update: {e}", what_of(kind)));
        }
    }
    // Keep the current settings too. If the installer can't start, the
    // release that stays must have the settings it was running with.
    let saved = if st.config_kept {
        let after = kept(sys).join("config-after");
        if after.exists() {
            std::fs::remove_file(&after).map_err(|e| format!("couldn't replace the saved settings: {e}"))?;
        }
        sys.keep_config(&after)?
    } else {
        false
    };
    // Persist the refusal before the installer runs. Even an older
    // updater that knows nothing about recovery must leave this file
    // alone after an interruption or a restart.
    let prior_phase = std::mem::replace(&mut st.phase, Phase::Installing);
    let prior_refused = st.refused.clone();
    st.recovering = Some(why.clone());
    refuse(st, &to, Some(st.to_sha256.clone()), Outcome::Failed);
    write_json(&sys.dir().join(STATE_FILE), &*st)?;
    if saved {
        restore_config_if_kept(sys, st);
    }
    status.phase = "going_back".into();
    status.to = Some(from.clone());
    let _ = write_json(&shown(sys).join("status.json"), &*status);
    sys.log(&format!("going back from {to} to {from}"));
    let end = sys.go_back(pkg.as_deref(), &from, st.stopped);
    drop(admission);
    match end {
        RunEnd::RegistrationFailed => Ok(registration_failed(sys, st, status)),
        RunEnd::Done => Ok(check_recovery(sys, st, status, &why, &sys.installed()?)),
        RunEnd::RestartNeeded => {
            st.phase = Phase::Restart;
            Ok(restart_needed(st, status))
        }
        RunEnd::Later(e) => {
            undo_config_restore(sys, st)?;
            st.phase = prior_phase;
            st.refused = prior_refused;
            st.recovering = None;
            Ok(Ran::Waiting(e))
        }
        RunEnd::Failed(e) | RunEnd::DiskFull(e) => {
            if sys.installed().is_ok_and(|i| i == current) {
                undo_config_restore(sys, st)?;
            }
            Ok(recovery_failed(sys, st, NoBack::Failed(e)))
        }
    }
}

fn registration_failed(sys: &dyn Sys, st: &mut State, status: &mut UpdaterStatus) -> Ran {
    st.phase = Phase::Idle;
    st.recovering = None;
    st.seen = sys.installed().ok();
    status.waiting_for = None;
    let line = "Setup copied files but couldn't register the 6529 AI service or updater. \
                Check Task Scheduler and run Setup again as an administrator.";
    status.needs = Some(line.into());
    result(sys, st, Outcome::Failed, line.into(), &st.from, &st.to)
}

fn undo_config_restore(sys: &dyn Sys, st: &State) -> Result<(), String> {
    let after = kept(sys).join("config-after");
    if st.config_kept && after.is_file() {
        sys.restore_config(&after)?;
        let _ = std::fs::remove_file(after);
    }
    Ok(())
}

fn recovery_failed(sys: &dyn Sys, st: &mut State, why: NoBack) -> Ran {
    st.phase = Phase::Idle;
    st.recovering = None;
    let to = st.to.clone();
    refuse(st, &to, Some(st.to_sha256.clone()), Outcome::Failed);
    result(sys, st, Outcome::Failed, words::no_back(&to, &st.from, &why), &st.from, &to)
}

fn check_recovery(
    sys: &dyn Sys,
    st: &mut State,
    status: &mut UpdaterStatus,
    why: &BackWhy,
    installed: &Installed,
) -> Ran {
    let (from, to) = (st.from.clone(), st.to.clone());
    st.phase = Phase::Idle;
    st.recovering = None;
    if installed.version != from {
        if installed.version == to && st.seen.as_ref() == Some(installed) {
            if let Err(e) = undo_config_restore(sys, st) {
                sys.log(&e);
            }
        }
        return recovery_failed(sys, st, NoBack::NotBackUp);
    }
    let settings_back = preferences(sys).is_ok_and(|c| c.check && c.auto) && restore_config_if_kept(sys, st);
    if st.config_kept {
        let _ = std::fs::remove_file(kept(sys).join("config-after"));
    }
    st.seen = Some(installed.clone());
    // Stop the restored service from fetching the same file during its watch.
    refuse(st, &to, Some(st.to_sha256.clone()), Outcome::RolledBack);
    status.phase = "going_back".into();
    status.to = Some(from.clone());
    status.installed = Some(from.clone());
    status.refused = st.refused.last().cloned();
    let _ = write_json(&shown(sys).join("status.json"), &*status);
    if !watch(sys, &from, HEALTHY_SECS) {
        return recovery_failed(sys, st, NoBack::NotBackUp);
    }
    let mut line = words::rolled_back(&to, &from, why);
    if settings_back {
        line = format!("{line} {}", words::settings_back(&to));
    }
    result(sys, st, Outcome::RolledBack, line, &from, &to)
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
    if now >= st.probation_until && !st.retry_health_check {
        sys.log(&format!("{} passed its probation", st.to));
        st.phase = Phase::Idle;
        return Ok(Ran::Nothing);
    }
    status.phase = "probation".into();
    if sys.stopped() {
        st.silent = 0;
        st.retry_health_check = false;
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
    st.retry_health_check = false;
    Ok(Ran::Probation)
}

/// The installer writes the config before it enables the updater.
fn read_config(path: &Path, default_data: &Path) -> Result<(PathBuf, UpdateConfig), String> {
    #[derive(Deserialize)]
    struct Whole {
        #[serde(default)]
        update: UpdateConfig,
        data_dir: Option<PathBuf>,
    }
    let text = std::fs::read_to_string(path).map_err(|_| "Can't read 6529-ai.toml. Check its permissions.")?;
    let cfg = toml::from_str::<Whole>(&text).map_err(|_| "Check the settings in 6529-ai.toml.")?;
    cfg.update.check().map_err(|_| "Check the update settings in 6529-ai.toml.")?;
    let data =
        cfg.data_dir.map_or_else(|| default_data.to_path_buf(), |p| path.parent().unwrap_or(Path::new(".")).join(p));
    Ok((data, cfg.update))
}

fn current_config(path: &Path, default_data: &Path, data: &Path) -> Result<UpdateConfig, String> {
    let (current, update) = read_config(path, default_data)?;
    if current != data {
        return Err("The data folder changed during the check.".into());
    }
    Ok(update)
}

fn matches_release(path: &Path, file: &ai_releases::ReleaseFile) -> std::io::Result<bool> {
    let record = updater_6529::Artifact { size: file.size, sha256: &file.sha256 };
    record.matches(std::fs::File::open(path)?)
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
        Some(20) => RunEnd::RegistrationFailed,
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
