//! The files and answers the service and the updater pass each other
//! (`docs/updates.md`, sections 7 and 8), and the rules both apply: which
//! file this install updates from, the validator's vote window, the
//! download's wait, the list's age and the safe gap.
//!
//! Everything the service writes is a pointer to the updater, which checks
//! it again against the signed list.

use serde::{Deserialize, Serialize};

/// The format every record here writes.
pub const RECORD_FORMAT: u32 = 1;

/// How this install updates by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Install {
    /// Inno Setup's installer, in `C:\Program Files\6529 AI`.
    Windows,
    /// The Mac app.
    Mac,
    /// The Linux `.deb`.
    Deb,
}

impl Install {
    /// The word the status uses.
    pub fn as_str(self) -> &'static str {
        match self {
            Install::Windows => "windows",
            Install::Mac => "mac",
            Install::Deb => "deb",
        }
    }
}

/// The package flavor of a `.deb` install: its package and architecture.
/// An install updates from its own flavor's file alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DebPackage {
    /// `6529-ai` on x86_64.
    CpuAmd64,
    /// `6529-ai-cuda` on x86_64.
    CudaAmd64,
    /// `6529-ai` on arm64.
    CpuArm64,
    /// `6529-ai-cuda` on arm64.
    CudaArm64,
}

impl DebPackage {
    /// Every flavor.
    pub const ALL: [DebPackage; 4] =
        [DebPackage::CpuAmd64, DebPackage::CudaAmd64, DebPackage::CpuArm64, DebPackage::CudaArm64];

    /// The flavor with CUDA or not, for arm64 or x86_64.
    pub fn of(cuda: bool, arm64: bool) -> DebPackage {
        match (cuda, arm64) {
            (false, false) => DebPackage::CpuAmd64,
            (true, false) => DebPackage::CudaAmd64,
            (false, true) => DebPackage::CpuArm64,
            (true, true) => DebPackage::CudaArm64,
        }
    }

    /// dpkg's name of the package.
    pub fn package(self) -> &'static str {
        match self {
            DebPackage::CudaAmd64 | DebPackage::CudaArm64 => "6529-ai-cuda",
            DebPackage::CpuAmd64 | DebPackage::CpuArm64 => "6529-ai",
        }
    }

    /// dpkg's architecture.
    pub fn arch(self) -> &'static str {
        match self {
            DebPackage::CpuArm64 | DebPackage::CudaArm64 => "arm64",
            DebPackage::CpuAmd64 | DebPackage::CudaAmd64 => "amd64",
        }
    }

    /// The flavor installed here, as dpkg's records in `info`
    /// (`/var/lib/dpkg/info`) name its package, for a program built for
    /// arm64 or x86_64. dpkg names a package's record `NAME.list`, or
    /// `NAME:ARCH.list` once more than one architecture is configured.
    /// A removed package can leave a list behind when the person switches
    /// between CPU and CUDA. Exactly one package must own the service.
    pub fn installed(info: &std::path::Path, architecture: &str) -> Option<DebPackage> {
        let arm64 = match architecture {
            "x86_64" => false,
            "aarch64" => true,
            _ => return None,
        };
        updater_6529::unique([Self::of(false, arm64), Self::of(true, arm64)], |p| {
            let name = p.package();
            [format!("{name}.list"), format!("{name}:{}.list", p.arch())].iter().any(|file| {
                std::fs::read_to_string(info.join(file))
                    .is_ok_and(|list| list.lines().any(|line| line == "/opt/6529-ai/bin/6529-ai"))
            })
        })
    }

    /// Checks a `.deb`'s control fields, as `dpkg-deb -f FILE Package
    /// Version Architecture` prints them: this flavor's package and
    /// architecture, and release `version` (`0.1.0~rc.3` for
    /// `0.1.0-rc.3`).
    ///
    /// # Errors
    ///
    /// What the file is instead.
    pub fn check_control(self, fields: &str, version: &str) -> Result<(), String> {
        use updater_6529::Debian;
        let actual = Debian::parse(fields).ok_or("The package needs one name, version and architecture.")?;
        let want = version.replacen('-', "~", 1);
        let expected = Debian { package: self.package(), architecture: self.arch(), version: &want };
        if actual != expected {
            return Err(format!(
                "it is {} {} for {}, not {} {want} for {}",
                actual.package,
                actual.version,
                actual.architecture,
                self.package(),
                self.arch()
            ));
        }
        Ok(())
    }
}

/// This computer's file of release `version` (`docs/updates.md`, section
/// 2.7).
pub fn file_name(install: Install, deb: Option<DebPackage>, version: &str) -> Option<String> {
    match (install, deb) {
        (Install::Windows, _) => Some(format!("6529-ai-{version}-windows-x64-setup.exe")),
        (Install::Mac, _) => Some(format!("6529-ai-{version}-macos-arm64.dmg")),
        (Install::Deb, Some(p)) => Some(format!("{}_{version}_{}.deb", p.package(), p.arch())),
        (Install::Deb, None) => None,
    }
}

/// `update/ready.json` in the data folder: the file the service downloaded
/// and checked, for the updater to install.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ready {
    /// [`RECORD_FORMAT`].
    pub format: u32,
    /// The release.
    pub version: String,
    /// The file's name, in `update/download/`.
    pub name: String,
    /// Its size.
    pub size: u64,
    /// Its SHA-256.
    pub sha256: String,
    /// Update now asked for it: install at once, whatever the gap.
    #[serde(default)]
    pub now: bool,
    /// When Update now asked, Unix seconds.
    #[serde(default)]
    pub now_at: u64,
}

/// `update/way-back.json`: the running release's own file, downloaded once
/// for going back on Windows and the `.deb`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WayBack {
    /// [`RECORD_FORMAT`].
    pub format: u32,
    /// The release.
    pub version: String,
    /// The file's name, in `update/way-back/`.
    pub name: String,
    /// Its size.
    pub size: u64,
    /// Its SHA-256.
    pub sha256: String,
}

/// `[update]` in the config.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateConfig {
    /// Fetch the list.
    #[serde(default = "yes")]
    pub check: bool,
    /// Download and install newer releases by themselves.
    #[serde(default = "yes")]
    pub auto: bool,
    /// Where the list is.
    #[serde(default = "default_url")]
    pub url: String,
    /// The channel this computer follows, in place of the build's.
    #[serde(default)]
    pub channel: Option<String>,
}

fn yes() -> bool {
    true
}

fn default_url() -> String {
    crate::DEFAULT_URL.to_string()
}

impl Default for UpdateConfig {
    fn default() -> Self {
        UpdateConfig { check: true, auto: true, url: default_url(), channel: None }
    }
}

impl UpdateConfig {
    /// The config's rules.
    ///
    /// # Errors
    ///
    /// The first one broken, in a line for the log.
    pub fn check(&self) -> Result<(), String> {
        if !crate::feed_url_ok(&self.url) {
            return Err(format!("[update] url {:?} must be an https:// address", self.url));
        }
        if let Some(c) = &self.channel {
            if c.is_empty() || c.len() > 16 || !c.bytes().all(|b| b.is_ascii_lowercase()) {
                return Err(format!("[update] channel {c:?} must be a short lowercase word, such as test or stable"));
            }
        }
        Ok(())
    }
}

/// Largest settings file accepted by both the service and the updater.
pub const SETTINGS_LIMIT: u64 = 4096;

/// Shown when the service or updater cannot read the saved settings.
pub const SETTINGS_ERROR: &str = "Updates paused. Check update.json in the data folder and restart 6529 AI.";

fn saved_switch<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<bool>, D::Error> {
    bool::deserialize(d).map(Some)
}

/// `update.json` in the data folder: the page's switches, which win over
/// the config's `[update]`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    /// Check for new releases.
    #[serde(default, deserialize_with = "saved_switch", skip_serializing_if = "Option::is_none")]
    pub check: Option<bool>,
    /// Install updates automatically.
    #[serde(default, deserialize_with = "saved_switch", skip_serializing_if = "Option::is_none")]
    pub auto: Option<bool>,
}

/// The settings in force: the page's over the config's.
pub fn in_force(config_check: bool, config_auto: bool, page: Settings) -> (bool, bool) {
    (page.check.unwrap_or(config_check), page.auto.unwrap_or(config_auto))
}

/// An outcome of the updater's.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Outcome {
    /// Installed, and it answered as the new release.
    Updated,
    /// It went back to the release before.
    RolledBack,
    /// It didn't install, or couldn't go back.
    Failed,
    /// A release put back by hand: the newer one isn't installed again by
    /// itself.
    ByHand,
    /// The running release was installed again by hand: no newer release
    /// installs by itself until Update now.
    Reinstalled,
}

/// A release the updater refuses to install by itself, and why.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Refused {
    /// The release.
    pub version: String,
    /// The SHA-256 of its file for this install, when known: a new file of
    /// the same version is tried again.
    #[serde(default)]
    pub sha256: Option<String>,
    /// Why.
    pub outcome: Outcome,
}

/// `shown/status.json` in the updater's folder, written on every run.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdaterStatus {
    /// [`RECORD_FORMAT`].
    pub format: u32,
    /// When this run wrote it, Unix seconds.
    pub at_unix: u64,
    /// The updater's own version.
    pub updater: String,
    /// `idle`, `installing`, `watching`, `probation` or `going_back`.
    pub phase: String,
    /// The installed release, as the updater found it.
    #[serde(default)]
    pub installed: Option<String>,
    /// The release it installs or watches.
    #[serde(default)]
    pub to: Option<String>,
    /// What a ready release waits for, in the page's words.
    #[serde(default)]
    pub waiting_for: Option<String>,
    /// What stops automatic updates, in the page's words.
    #[serde(default)]
    pub blocked: Option<String>,
    /// A step only the person can take, in the page's words: restart.
    #[serde(default)]
    pub needs: Option<String>,
    /// The release it refuses, and why.
    #[serde(default)]
    pub refused: Option<Refused>,
    /// When the probation ends, Unix seconds.
    #[serde(default)]
    pub probation_until: Option<u64>,
    /// The sequence of the newest list it verified.
    #[serde(default)]
    pub list_sequence: u64,
}

/// `shown/result.json`: the updater's last result.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdaterResult {
    /// [`RECORD_FORMAT`].
    pub format: u32,
    /// What happened.
    pub outcome: Outcome,
    /// The line the page shows.
    pub line: String,
    /// The release before.
    pub from: String,
    /// The release it installed or tried.
    pub to: String,
    /// When, Unix seconds.
    pub at_unix: u64,
    /// The sequence of the list that allowed it.
    pub list_sequence: u64,
}

/// The service opens this file in the updater's read-only `shown` folder.
pub const ADMISSION_LOCK: &str = "admission.lock";

/// `GET /ai/v1/update/gap`: whether a restart now is safe, and the little
/// else the updater reads of the running service.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Gap {
    /// The version that runs.
    pub version: String,
    /// The service's process ID.
    pub pid: u32,
    /// This service saw the updater's lock and has stopped taking new work.
    /// Earlier services report only their activity.
    #[serde(default)]
    pub draining: bool,
    /// `safe`, `idle` or `busy` ([`GapKind`]).
    pub gap: GapKind,
    /// What holds it, in a few words, when not safe.
    #[serde(default)]
    pub why: Option<String>,
    /// Each model the service serves and its engine's state.
    #[serde(default)]
    pub models: Vec<ModelState>,
    /// The service's clock, Unix seconds.
    pub now_unix: u64,
    /// When the service started, Unix seconds.
    pub started_unix: u64,
}

/// A model the service serves and its engine's state (`ready`, `starting`,
/// `preparing`, `failed` and the rest of ai-engines' words).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelState {
    /// The model's name.
    pub model: String,
    /// Its engine's state.
    pub state: String,
}

/// The safe gap (`docs/updates.md`, section 7.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GapKind {
    /// No request in flight or in the last 5 minutes, nothing downloading
    /// or starting.
    Safe,
    /// Nothing in flight, but a request started within the last 5 minutes.
    Idle,
    /// A request in flight, a model downloading or starting, or a live session.
    Busy,
}

/// A model start alone can be the reason to go back on probation.
pub const MODEL_STARTING: &str = "a model is downloading or starting";

/// How long a request keeps the gap from being safe after it starts.
pub const QUIET_SECS: u64 = 5 * 60;

/// The longest a normal release waits for a safe gap before it takes an
/// idle one.
pub const GAP_PATIENCE_SECS: u64 = 24 * 3600;

/// Whether `now` (Unix seconds) is in the 6529 validator's vote window,
/// 23:00 to 01:30 UTC, when nothing downloads or installs: 6529 AI often
/// runs beside a validator.
pub fn in_vote_window(now: u64) -> bool {
    let s = now % 86_400;
    !(3600 + 30 * 60..23 * 3600).contains(&s)
}

/// The end of the vote window `now` is in, or `now` outside it.
pub fn after_vote_window(now: u64) -> u64 {
    if !in_vote_window(now) {
        return now;
    }
    let day = now - now % 86_400;
    let end_today = day + 3600 + 30 * 60;
    if now < end_today {
        end_today
    } else {
        end_today + 86_400
    }
}

/// When the updater may install, by the gap's kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum When {
    /// Install now.
    Now,
    /// Wait: the gap isn't one this release may take.
    Wait,
    /// Wait for the vote window to end.
    VoteWindow,
}

/// The rule of `docs/updates.md`, section 7.3: Update now installs at once;
/// an urgent release takes an idle or safe gap; a normal release a safe
/// gap, or an idle one once it has waited 24 hours since `ready_since`.
/// Nothing installs in the vote window but Update now.
pub fn when_to_install(gap: GapKind, urgent: bool, now_asked: bool, ready_since: u64, now: u64) -> When {
    if now_asked {
        return When::Now;
    }
    if in_vote_window(now) {
        return When::VoteWindow;
    }
    let patient_enough = now.saturating_sub(ready_since) >= GAP_PATIENCE_SECS;
    match gap {
        GapKind::Safe => When::Now,
        GapKind::Idle if urgent || patient_enough => When::Now,
        _ => When::Wait,
    }
}

/// The download's wait after the service first holds a list that offers a
/// release: 30 minutes to 12 hours, or up to 30 minutes for an urgent one.
/// `pick` is a random number; the time is kept on disk.
pub fn download_at(first_seen: u64, urgent: bool, pick: u64) -> u64 {
    let (lo, hi) = if urgent { (0, 30 * 60) } else { (30 * 60, 12 * 3600) };
    let at = first_seen + lo + pick % (hi - lo + 1);
    after_vote_window(at)
}

/// A list published more than this long ago installs nothing.
pub const FRESH_SECS: u64 = 30 * 86_400;

/// Allow five minutes for the publisher's clock to lead this computer's.
pub fn list_in_future(published: u64, now: u64) -> bool {
    published > now.saturating_add(300)
}

/// Why a list cannot authorize an install or a return to an older release.
pub fn list_time_error(published: u64, now: u64) -> Option<&'static str> {
    if list_in_future(published, now) {
        Some(crate::words::LIST_IN_FUTURE)
    } else if now.saturating_sub(published) > FRESH_SECS {
        Some(crate::words::LIST_TOO_OLD)
    } else {
        None
    }
}

/// A list published more than this long ago never says "You're on the
/// newest release."
pub const STALE_SECS: u64 = 90 * 86_400;

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: u64 = 20_774 * 86_400;

    #[test]
    fn publication_time_has_both_limits() {
        assert_eq!(list_time_error(DAY + 300, DAY), None);
        assert_eq!(list_time_error(DAY + 301, DAY), Some(crate::words::LIST_IN_FUTURE));
        assert_eq!(list_time_error(DAY - FRESH_SECS, DAY), None);
        assert_eq!(list_time_error(DAY - FRESH_SECS - 1, DAY), Some(crate::words::LIST_TOO_OLD));
    }

    #[test]
    fn each_install_has_its_file() {
        let v = "0.1.0-rc.3";
        assert_eq!(file_name(Install::Windows, None, v).unwrap(), "6529-ai-0.1.0-rc.3-windows-x64-setup.exe");
        assert_eq!(file_name(Install::Mac, None, v).unwrap(), "6529-ai-0.1.0-rc.3-macos-arm64.dmg");
        assert_eq!(file_name(Install::Deb, Some(DebPackage::CpuAmd64), v).unwrap(), "6529-ai_0.1.0-rc.3_amd64.deb");
        assert_eq!(
            file_name(Install::Deb, Some(DebPackage::CudaAmd64), v).unwrap(),
            "6529-ai-cuda_0.1.0-rc.3_amd64.deb"
        );
        assert_eq!(file_name(Install::Deb, Some(DebPackage::CpuArm64), v).unwrap(), "6529-ai_0.1.0-rc.3_arm64.deb");
        assert_eq!(
            file_name(Install::Deb, Some(DebPackage::CudaArm64), v).unwrap(),
            "6529-ai-cuda_0.1.0-rc.3_arm64.deb"
        );
        assert_eq!(file_name(Install::Deb, None, v), None);
    }

    /// Each pair of an installed flavor and another flavor's `.deb`: the
    /// install finds its own flavor in dpkg's records, names its own file
    /// alone, and refuses every other flavor's package.
    #[test]
    fn each_deb_flavor_updates_from_its_own_package_alone() {
        let v = "0.1.0-rc.4";
        let control =
            |p: DebPackage| format!("Package: {}\nVersion: 0.1.0~rc.4\nArchitecture: {}\n", p.package(), p.arch());
        let root = std::env::temp_dir().join(format!("ai-releases-deb-{}", std::process::id()));
        for mine in DebPackage::ALL {
            let arm64 = mine.arch() == "arm64";
            let arch = if arm64 { "aarch64" } else { "x86_64" };
            for record in [format!("{}.list", mine.package()), format!("{}:{}.list", mine.package(), mine.arch())] {
                let info = root.join("info");
                let _ = std::fs::remove_dir_all(&info);
                std::fs::create_dir_all(&info).unwrap();
                assert_eq!(DebPackage::installed(&info, arch), None, "no record: a .tar.gz install");
                let owner = "/opt/6529-ai/bin/6529-ai\n";
                let other = info.join(format!("{}.list", DebPackage::of(mine.package() == "6529-ai", arm64).package()));
                std::fs::write(&other, "/opt/6529-ai/bin/6529-ai-cli\n").unwrap();
                assert_eq!(DebPackage::installed(&info, arch), None);
                std::fs::write(info.join(&record), owner).unwrap();
                assert_eq!(DebPackage::installed(&info, arch), Some(mine), "{record}");
                assert_eq!(DebPackage::installed(&info, "riscv64"), None);
                std::fs::write(&other, owner).unwrap();
                assert_eq!(DebPackage::installed(&info, arch), None, "both packages claim the service");
            }
            assert_eq!(DebPackage::of(mine.package() == "6529-ai-cuda", arm64), mine);
            let my_file = file_name(Install::Deb, Some(mine), v).unwrap();
            for other in DebPackage::ALL {
                let other_file = file_name(Install::Deb, Some(other), v).unwrap();
                let checked = mine.check_control(&control(other), v);
                if other == mine {
                    assert_eq!(other_file, my_file);
                    assert_eq!(checked, Ok(()));
                } else {
                    assert_ne!(other_file, my_file, "{mine:?} must not take {other_file}");
                    let e = checked.expect_err("another flavor's package is refused");
                    assert!(e.contains(&format!("not {} 0.1.0~rc.4 for {}", mine.package(), mine.arch())), "{e}");
                }
            }
            assert!(mine.check_control(&control(mine).repeat(2), v).is_err());
            assert!(mine.check_control(&control(mine).replace("0.1.0~rc.4", "0.1.0~rc.3"), v).is_err());
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_vote_window_is_23_to_01_30_utc() {
        assert!(!in_vote_window(DAY + 22 * 3600 + 3599));
        assert!(in_vote_window(DAY + 23 * 3600));
        assert!(in_vote_window(DAY));
        assert!(in_vote_window(DAY + 3600 + 1799));
        assert!(!in_vote_window(DAY + 3600 + 1800));
        assert_eq!(after_vote_window(DAY + 23 * 3600 + 5), DAY + 86_400 + 5400);
        assert_eq!(after_vote_window(DAY + 60), DAY + 5400);
        assert_eq!(after_vote_window(DAY + 12 * 3600), DAY + 12 * 3600);
    }

    #[test]
    fn the_gap_decides_when_to_install() {
        let noon = DAY + 12 * 3600;
        assert_eq!(when_to_install(GapKind::Safe, false, false, noon, noon), When::Now);
        assert_eq!(when_to_install(GapKind::Idle, false, false, noon, noon), When::Wait);
        assert_eq!(when_to_install(GapKind::Idle, false, false, noon - GAP_PATIENCE_SECS, noon), When::Now);
        assert_eq!(when_to_install(GapKind::Busy, false, false, noon - 2 * GAP_PATIENCE_SECS, noon), When::Wait);
        assert_eq!(when_to_install(GapKind::Idle, true, false, noon, noon), When::Now);
        assert_eq!(when_to_install(GapKind::Busy, true, false, noon, noon), When::Wait);
        assert_eq!(when_to_install(GapKind::Busy, false, true, noon, noon), When::Now);
        let late = DAY + 23 * 3600 + 60;
        assert_eq!(when_to_install(GapKind::Safe, true, false, late, late), When::VoteWindow);
        assert_eq!(when_to_install(GapKind::Busy, false, true, late, late), When::Now);
    }

    #[test]
    fn the_download_waits_half_an_hour_to_twelve_hours() {
        let t = DAY + 6 * 3600;
        assert_eq!(download_at(t, false, 0), t + 1800);
        assert_eq!(download_at(t, false, 12 * 3600 - 1800), t + 12 * 3600);
        assert_eq!(download_at(t, true, 0), t);
        assert_eq!(download_at(t, true, 1800), t + 1800);
        for pick in [1, 999, 123_456_789, u64::MAX] {
            let at = download_at(t, false, pick);
            assert!((t + 1800..=t + 12 * 3600).contains(&at), "{pick}");
        }
        // A time in the vote window moves to its end.
        let evening = DAY + 22 * 3600 + 59 * 60;
        assert_eq!(download_at(evening, false, 0), DAY + 86_400 + 5400);
    }

    #[test]
    fn the_page_wins_over_the_config() {
        assert_eq!(in_force(true, true, Settings::default()), (true, true));
        assert_eq!(in_force(true, true, Settings { check: None, auto: Some(false) }), (true, false));
        assert_eq!(in_force(false, false, Settings { check: Some(true), auto: Some(true) }), (true, true));
        let s: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(s, Settings::default());
    }

    #[test]
    fn records_read_back() {
        let r = Ready {
            format: 1,
            version: "0.1.0-rc.3.1".into(),
            name: "x.deb".into(),
            size: 9,
            sha256: "00".repeat(32),
            now: false,
            now_at: 0,
        };
        let back: Ready = serde_json::from_slice(&serde_json::to_vec(&r).unwrap()).unwrap();
        assert_eq!(back, r);
        let g: Gap = serde_json::from_str(
            r#"{"version":"0.1.0-rc.3","pid":7,"gap":"idle","models":[{"model":"m","state":"ready"}],"now_unix":1,"started_unix":0,"later":true}"#,
        )
        .unwrap();
        assert_eq!(g.gap, GapKind::Idle);
        assert!(!g.draining, "a legacy reply never acknowledges the lock");
        assert_eq!(serde_json::to_string(&Outcome::RolledBack).unwrap(), "\"ROLLED_BACK\"");
    }
}
