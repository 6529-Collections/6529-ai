//! The updater in the Mac app (`docs/updates.md`, section 8.4): the
//! LaunchAgent `io.6529.ai.updater` runs the app's own command line as you,
//! every 15 minutes and at login. It checks the disk image's notarization
//! with Gatekeeper, copies the app out, checks the app's signature, bundle ID,
//! Developer ID team and release, then trades it for the app in place in
//! one step, keeping the app it replaced for going back.

use std::io::Write;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::Instant;

use ai_releases::records::{DebPackage, Gap, Install};

use super::{fsx, log_safe, version_of, Installed, RunEnd, Sys};

const BUNDLE_ID: &str = "io.6529.ai.app";
const AGENT: &str = "io.6529.ai";
/// The menu bar icon's LaunchAgent, which runs the app's program.
const MENU_AGENT: &str = "io.6529.ai.menu";

/// The updater on this Mac.
pub struct Mac {
    dir: PathBuf,
    data: PathBuf,
    /// The app in place, `.../6529 AI.app`.
    app: PathBuf,
    /// `~/Library/Application Support/6529 AI/update`.
    update: PathBuf,
    home: PathBuf,
    team: String,
    start: Instant,
    log: Mutex<Option<std::fs::File>>,
}

fn run(cmd: &mut Command) -> (Option<i32>, String, String) {
    match cmd.env("LC_ALL", "C").output() {
        Ok(o) => (
            o.status.code(),
            String::from_utf8_lossy(&o.stdout).into_owned(),
            String::from_utf8_lossy(&o.stderr).into_owned(),
        ),
        Err(e) => (None, String::new(), format!("couldn't run {:?}: {e}", cmd.get_program())),
    }
}

/// The updater's check of a disk image, as Gatekeeper checks a download:
/// `spctl` must accept it as "Notarized Developer ID". Only spctl, which
/// every Mac has and which reads a stapled ticket with no network. `xcrun
/// stapler validate` needs Xcode's command line tools and Apple's
/// CloudKit; without either it failed on a stapled disk image, and Macs
/// without the tools refused every release from 0.1.0-rc.5 to 0.1.0-rc.8.
pub fn disk_image_check(file: &Path) -> Result<(), String> {
    let (code, out, err) = run(Command::new("/usr/sbin/spctl")
        .args(["-a", "-t", "open", "--context", "context:primary-signature", "-v"])
        .arg(file));
    super::gatekeeper_outcome(code, &out, &err)
}

/// The Developer ID team an app is signed by, from `codesign -dv`.
fn team_of(app: &Path) -> Option<String> {
    let (_, out, err) = run(Command::new("/usr/bin/codesign").args(["-dv", "--verbose=2"]).arg(app));
    format!("{out}\n{err}")
        .lines()
        .find_map(|l| l.strip_prefix("TeamIdentifier="))
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty() && t != "not set")
}

fn uid() -> u32 {
    rustix::process::getuid().as_raw()
}

impl Mac {
    /// The updater of the app this program is in.
    ///
    /// # Errors
    ///
    /// This program isn't inside a signed 6529 AI app.
    pub fn open() -> Result<Mac, String> {
        let exe = std::env::current_exe().map_err(|e| format!("couldn't find this program: {e}"))?;
        let app = exe
            .ancestors()
            .find(|p| p.extension().is_some_and(|e| e == "app"))
            .map(Path::to_path_buf)
            .ok_or("the updater runs from inside 6529 AI.app")?;
        let home = std::env::var_os("HOME").map(PathBuf::from).ok_or("HOME is not set")?;
        let base = home.join("Library/Application Support/6529 AI");
        let dir = base.join("updater");
        std::fs::create_dir_all(&dir).map_err(|e| format!("couldn't make {}: {e}", dir.display()))?;
        let team = team_of(&app)
            .ok_or("the app in place carries no Developer ID team, so nothing can be checked against it")?;
        let data = super::config_data_dir(
            &std::fs::read_to_string(home.join("Library/Application Support/6529-ai/6529-ai.toml")).unwrap_or_default(),
        )
        .unwrap_or_else(|| home.join("Library/Application Support/6529-ai"));
        let log = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("updater.log")).ok();
        Ok(Mac { dir, data, app, update: base.join("update"), home, team, start: Instant::now(), log: Mutex::new(log) })
    }

    fn config(&self) -> PathBuf {
        self.data.join("6529-ai.toml")
    }

    fn agent_plist(&self) -> PathBuf {
        self.home.join(format!("Library/LaunchAgents/{AGENT}.plist"))
    }

    /// The checks an app passes before it runs: its signature, bundle ID,
    /// team, and the release it is.
    fn check_app(&self, app: &Path, version: &str) -> Result<(), String> {
        let (code, _, err) = run(Command::new("/usr/bin/codesign").args(["--verify", "--deep", "--strict"]).arg(app));
        if code != Some(0) {
            return Err(format!("codesign refuses it: {}", err.trim()));
        }
        let (_, id, _) = run(Command::new("/usr/libexec/PlistBuddy")
            .args(["-c", "Print :CFBundleIdentifier"])
            .arg(app.join("Contents/Info.plist")));
        if id.trim() != BUNDLE_ID {
            return Err(format!("its bundle ID is {}, not {BUNDLE_ID}", id.trim()));
        }
        match team_of(app) {
            Some(t) if t == self.team => {}
            other => {
                return Err(format!(
                    "its Developer ID team is {}, not {}",
                    other.unwrap_or_else(|| "none".into()),
                    self.team
                ))
            }
        }
        let exe = app.join("Contents/Resources/6529-ai/bin/6529-ai");
        let (_, out, _) = run(Command::new(&exe).arg("--version"));
        match version_of(&out) {
            Some(v) if v == version => Ok(()),
            other => Err(format!("it is {}, not {version}", other.unwrap_or_else(|| "no release".into()))),
        }
    }

    fn stop_agent(&self) {
        let _ = run(Command::new("/bin/launchctl").args(["bootout", &format!("gui/{}/{AGENT}", uid())]));
        for _ in 0..60 {
            if !self.loaded() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
    }

    fn start_agent(&self) {
        let (code, _, err) =
            run(Command::new("/bin/launchctl").arg("bootstrap").arg(format!("gui/{}", uid())).arg(self.agent_plist()));
        if code != Some(0) {
            self.log(&format!("launchctl bootstrap: {}", err.trim()));
            let _ = run(Command::new("/bin/launchctl").args(["kickstart", "-k", &format!("gui/{}/{AGENT}", uid())]));
        }
    }

    /// The menu bar icon runs the program of the app it started from,
    /// which the trade moved aside: it starts again from the app in place.
    /// An icon you quit stays quit.
    fn restart_menu(&self) {
        let job = format!("gui/{}/{MENU_AGENT}", uid());
        let (_, out, _) = run(Command::new("/bin/launchctl").args(["print", &job]));
        if out.lines().any(|l| l.trim() == "state = running") {
            let (code, _, err) = run(Command::new("/bin/launchctl").args(["kickstart", "-k", &job]));
            if code != Some(0) {
                self.log(&format!("couldn't start the menu bar icon again: {}", err.trim()));
            }
        }
    }

    fn loaded(&self) -> bool {
        run(Command::new("/bin/launchctl").args(["print", &format!("gui/{}/{AGENT}", uid())])).0 == Some(0)
    }

    /// Trades `new` and the app in place in one step, then keeps the app it
    /// replaced in `update/previous`.
    fn swap(&self, new: &Path, keep_stopped: bool) -> RunEnd {
        let was_running = self.loaded();
        self.stop_agent();
        let swapped = rustix::fs::renameat_with(
            rustix::fs::CWD,
            new,
            rustix::fs::CWD,
            &self.app,
            rustix::fs::RenameFlags::EXCHANGE,
        );
        if let Err(e) = swapped {
            if was_running && !keep_stopped {
                self.start_agent();
            }
            return RunEnd::Failed(format!("couldn't trade the apps in place: {e}"));
        }
        // `new` now holds the app that ran.
        let prev = self.update.join("previous");
        let _ = std::fs::remove_dir_all(&prev);
        let _ = std::fs::create_dir_all(&prev);
        if let Err(e) = std::fs::rename(new, prev.join("6529 AI.app")) {
            self.log(&format!("couldn't keep the app that ran: {e}"));
        }
        if !keep_stopped {
            self.start_agent();
        }
        self.restart_menu();
        RunEnd::Done
    }
}

impl Sys for Mac {
    fn install(&self) -> (Install, Option<DebPackage>) {
        (Install::Mac, None)
    }
    fn dir(&self) -> &Path {
        &self.dir
    }
    fn config_switches(&self) -> (bool, bool) {
        let u = super::config_update(&std::fs::read_to_string(self.config()).unwrap_or_default());
        (u.check, u.auto)
    }
    fn config_channel(&self) -> Option<String> {
        super::config_update(&std::fs::read_to_string(self.config()).unwrap_or_default()).channel
    }
    fn installed(&self) -> Result<Installed, String> {
        let exe = self.app.join("Contents/Resources/6529-ai/bin/6529-ai");
        let (_, out, _) = run(Command::new(&exe).arg("--version"));
        let version = version_of(&out).ok_or_else(|| format!("{} --version names no release", exe.display()))?;
        let m = std::fs::metadata(&exe).map_err(|e| e.to_string())?;
        Ok(Installed { version, file_id: format!("{}:{}:{}", m.len(), m.mtime(), m.ino()) })
    }
    fn read_data(&self, rel: &Path, max: u64) -> Result<Vec<u8>, String> {
        fsx::read(&self.data, rel, max)
    }
    fn copy_data(&self, rel: &Path, to: &Path, max: u64) -> Result<u64, String> {
        fsx::copy(&self.data, rel, to, max)
    }
    fn system_check(&self, file: &Path, _version: &str) -> Result<(), String> {
        disk_image_check(file)
    }
    fn stopped(&self) -> bool {
        !self.loaded()
    }
    fn install_package(&self, file: &Path, version: &str, keep_stopped: bool) -> RunEnd {
        let mnt = self.dir.join("work/mnt");
        let new_dir = self.update.join("new");
        let _ = std::fs::remove_dir_all(&new_dir);
        if let Err(e) = std::fs::create_dir_all(&new_dir).and_then(|_| std::fs::create_dir_all(&mnt)) {
            return RunEnd::Failed(format!("couldn't make {}: {e}", new_dir.display()));
        }
        let (code, _, err) = run(Command::new("/usr/bin/hdiutil")
            .args(["attach", "-nobrowse", "-readonly", "-noautoopen", "-mountpoint"])
            .arg(&mnt)
            .arg(file));
        if code != Some(0) {
            return RunEnd::Failed(format!("couldn't open the disk image: {}", err.trim()));
        }
        let new_app = new_dir.join("6529 AI.app");
        let (code, _, err) = run(Command::new("/usr/bin/ditto").arg(mnt.join("6529 AI.app")).arg(&new_app));
        let _ = run(Command::new("/usr/bin/hdiutil").args(["detach", "-force"]).arg(&mnt));
        if code != Some(0) {
            let _ = std::fs::remove_dir_all(&new_dir);
            if err.contains("No space") {
                return RunEnd::DiskFull(format!("this computer's disk is full ({})", err.trim()));
            }
            return RunEnd::Failed(format!("couldn't copy the app out of the disk image: {}", err.trim()));
        }
        if let Err(e) = self.check_app(&new_app, version) {
            let _ = std::fs::remove_dir_all(&new_dir);
            return RunEnd::Failed(format!("the new app fails its check: {e}"));
        }
        self.swap(&new_app, keep_stopped)
    }
    fn go_back(&self, _kept: Option<&Path>, version: &str, keep_stopped: bool) -> RunEnd {
        let prev = self.update.join("previous/6529 AI.app");
        if !prev.is_dir() {
            return RunEnd::Failed("no copy of the app that ran before".into());
        }
        if let Err(e) = self.check_app(&prev, version) {
            return RunEnd::Failed(format!("the app kept fails its check: {e}"));
        }
        // Moved aside first, so the swap's leftover lands in previous/.
        let back = self.update.join("back");
        let _ = std::fs::remove_dir_all(&back);
        let _ = std::fs::create_dir_all(&back);
        let staged = back.join("6529 AI.app");
        if let Err(e) = std::fs::rename(&prev, &staged) {
            return RunEnd::Failed(format!("couldn't stage the app kept: {e}"));
        }
        self.swap(&staged, keep_stopped)
    }
    fn ask(&self) -> Option<Gap> {
        super::ask::ask(&|rel, max| fsx::read(&self.data, rel, max))
    }
    fn keep_config(&self, to: &Path) -> Result<bool, String> {
        if !self.config().is_file() {
            return Ok(false);
        }
        std::fs::copy(self.config(), to).map_err(|e| format!("couldn't copy the config: {e}"))?;
        Ok(true)
    }
    fn restore_config(&self, from: &Path) -> Result<(), String> {
        let tmp = self.data.join("6529-ai.toml.back");
        std::fs::copy(from, &tmp).map_err(|e| format!("couldn't write {}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, self.config()).map_err(|e| format!("couldn't put the config back: {e}"))
    }
    fn now(&self) -> u64 {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
    }
    fn mono(&self) -> u64 {
        self.start.elapsed().as_secs()
    }
    fn sleep(&self, secs: u64) {
        std::thread::sleep(std::time::Duration::from_secs(secs));
    }
    fn boot_id(&self) -> String {
        run(Command::new("/usr/sbin/sysctl").args(["-n", "kern.boottime"])).1.trim().to_string()
    }
    fn log(&self, line: &str) {
        let stamp = ai_releases::time::format_utc(self.now());
        let line = format!("{stamp} {}\n", log_safe(line));
        eprint!("{line}");
        if let Some(f) = self.log.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            let _ = f.write_all(line.as_bytes());
        }
    }
}
