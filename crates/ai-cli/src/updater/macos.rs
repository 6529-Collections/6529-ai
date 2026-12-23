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

fn agent_loaded(code: Option<i32>) -> Result<bool, String> {
    match code {
        Some(0) => Ok(true),
        Some(113) => Ok(false),
        _ => Err("launchctl couldn't confirm whether the service is loaded".into()),
    }
}

fn stop_for_swap(
    keep_stopped: bool,
    mut loaded: impl FnMut() -> Result<bool, String>,
    bootout: impl FnOnce() -> Result<(), String>,
    restore: impl FnOnce() -> Result<(), String>,
    mut pause: impl FnMut(),
) -> Result<(), String> {
    if loaded()? == keep_stopped {
        return Err("the service changed state during the check".into());
    }
    if keep_stopped {
        return Ok(());
    }
    bootout()?;
    for _ in 0..60 {
        match loaded() {
            Ok(false) => return Ok(()),
            Ok(true) => pause(),
            Err(why) => {
                return Err(match restore() {
                    Ok(()) => why,
                    Err(e) => format!("{why}. Couldn't reload the service ({e})"),
                });
            }
        }
    }
    Err("the service didn't stop within a minute".into())
}

fn service_loaded(label: &str) -> Result<bool, String> {
    agent_loaded(run(Command::new("/bin/launchctl").args(["print", &format!("gui/{}/{label}", uid())])).0)
}

fn exchange(a: &Path, b: &Path) -> std::io::Result<()> {
    use rustix::fs::{renameat_with, RenameFlags, CWD};
    renameat_with(CWD, a, CWD, b, RenameFlags::EXCHANGE).map_err(Into::into)
}

/// Only the checked candidate enters the recovery folder. The final exchange
/// leaves the previous app there even if the updater stops at that instant.
fn replace_app(app: &Path, candidate: &Path, previous: &Path) -> std::io::Result<()> {
    let occupied = previous.try_exists()?;
    if occupied {
        exchange(candidate, previous)?;
    } else {
        std::fs::rename(candidate, previous)?;
    }
    if let Err(e) = exchange(previous, app) {
        if occupied {
            exchange(candidate, previous)?;
        } else {
            std::fs::rename(previous, candidate)?;
        }
        return Err(e);
    }
    Ok(())
}

/// Older versions could stop after exchanging the app with new, or after
/// moving the kept app to back. Never clear those folders before recovery.
fn kept_app(update: &Path, mut check: impl FnMut(&Path) -> Result<(), String>) -> Result<PathBuf, String> {
    let mut error = None;
    for folder in ["previous", "back", "new"] {
        let app = update.join(folder).join("6529 AI.app");
        if app.is_dir() {
            match check(&app) {
                Ok(()) => return Ok(app),
                Err(e) => {
                    error.get_or_insert(e);
                }
            }
        }
    }
    Err(error.unwrap_or_else(|| "no copy of the app that ran before".into()))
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
        let folder = home.join("Library/Application Support/6529-ai");
        let (data, _) = super::read_config(&folder.join("6529-ai.toml"), &folder)?;
        let log = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("updater.log")).ok();
        Ok(Mac { dir, data, app, update: base.join("update"), home, team, start: Instant::now(), log: Mutex::new(log) })
    }

    fn config(&self) -> PathBuf {
        self.home.join("Library/Application Support/6529-ai/6529-ai.toml")
    }

    fn agent_plist(&self, label: &str) -> PathBuf {
        self.home.join(format!("Library/LaunchAgents/{label}.plist"))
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

    fn stop_agent(&self, label: &str, keep_stopped: bool) -> Result<(), String> {
        stop_for_swap(
            keep_stopped,
            || service_loaded(label),
            || {
                let job = format!("gui/{}/{label}", uid());
                let (code, _, err) = run(Command::new("/bin/launchctl").args(["bootout", &job]));
                if code != Some(0) {
                    return Err(format!("launchctl bootout failed ({})", err.trim()));
                }
                Ok(())
            },
            // A failed probe leaves the agent's state unknown. Never force a running service to restart here.
            || self.bootstrap(label),
            || std::thread::sleep(std::time::Duration::from_secs(1)),
        )
    }

    fn bootstrap(&self, label: &str) -> Result<(), String> {
        let (code, _, err) = run(Command::new("/bin/launchctl")
            .arg("bootstrap")
            .arg(format!("gui/{}", uid()))
            .arg(self.agent_plist(label)));
        if code != Some(0) {
            return Err(format!("launchctl bootstrap: {}", err.trim()));
        }
        Ok(())
    }

    fn start_agent(&self, label: &str) {
        if let Err(e) = self.bootstrap(label) {
            self.log(&e);
            let _ = run(Command::new("/bin/launchctl").args(["kickstart", "-k", &format!("gui/{}/{label}", uid())]));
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

    fn swap(&self, slot: &Path, candidate: Option<&Path>, keep_stopped: bool) -> RunEnd {
        if let Err(why) = self.stop_agent(AGENT, keep_stopped) {
            return RunEnd::Later(why);
        }
        let swapped = match candidate {
            Some(new) => replace_app(&self.app, new, slot),
            None => exchange(slot, &self.app),
        };
        if !keep_stopped {
            self.start_agent(AGENT);
        }
        if let Err(e) = swapped {
            return RunEnd::Failed(format!("couldn't trade the apps in place: {e}"));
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
    fn config_update(&self) -> Result<super::UpdateConfig, String> {
        super::current_config(&self.config(), &self.home.join("Library/Application Support/6529-ai"), &self.data)
    }
    fn data(&self) -> &Path {
        &self.data
    }
    fn installed(&self) -> Result<Installed, String> {
        let exe = self.app.join("Contents/Resources/6529-ai/bin/6529-ai");
        let (_, out, _) = run(Command::new(&exe).arg("--version"));
        let version = version_of(&out).ok_or_else(|| format!("{} --version names no release", exe.display()))?;
        let m = std::fs::metadata(&exe).map_err(|e| e.to_string())?;
        Ok(Installed { version, file_id: format!("{}:{}:{}", m.len(), m.mtime(), m.ino()) })
    }
    fn copy_data(&self, rel: &Path, to: &Path, max: u64) -> Result<u64, String> {
        fsx::copy(&self.data, rel, to, max)
    }
    fn system_check(&self, file: &Path, _version: &str) -> Result<(), String> {
        disk_image_check(file)
    }
    fn stopped(&self) -> bool {
        service_loaded(AGENT) == Ok(false)
    }
    fn crashed(&self) -> bool {
        let (code, out, _) = run(Command::new("/bin/launchctl").args(["print", &format!("gui/{}/{AGENT}", uid())]));
        code == Some(0)
            && !out.lines().any(|l| l.trim().starts_with("pid = "))
            && out.lines().any(|l| {
                l.trim().strip_prefix("last exit code = ").and_then(|c| c.parse::<i32>().ok()).is_some_and(|c| c != 0)
            })
    }
    fn stage_package(&self, file: &Path) -> Result<Option<super::StagedApp>, String> {
        // A killed updater can leave a mounted image behind. Each attempt
        // owns a fresh mountpoint and never detaches an earlier mount.
        let work = self.dir.join("work");
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        let mnt = work.join(format!("mount-{}-{}", std::process::id(), stamp.as_nanos()));
        let new_dir = self.update.join("copying");
        if let Err(e) = std::fs::remove_dir_all(&new_dir) {
            if e.kind() != std::io::ErrorKind::NotFound {
                return Err(format!("couldn't clear the temporary copy: {e}"));
            }
        }
        if let Err(e) = std::fs::create_dir_all(&new_dir) {
            return Err(format!("couldn't make {}: {e}", new_dir.display()));
        }
        std::fs::create_dir(&mnt).map_err(|e| format!("couldn't create a disk image mountpoint: {e}"))?;
        let (code, _, err) = run(Command::new("/usr/bin/hdiutil")
            .args(["attach", "-nobrowse", "-readonly", "-noautoopen", "-mountpoint"])
            .arg(&mnt)
            .arg(file));
        if code != Some(0) {
            let _ = std::fs::remove_dir(&mnt);
            return Err(format!("couldn't open the disk image: {}", err.trim()));
        }
        let new_app = new_dir.join("6529 AI.app");
        let (code, _, err) = run(Command::new("/usr/bin/ditto").arg(mnt.join("6529 AI.app")).arg(&new_app));
        let (detached, _, detach_err) = run(Command::new("/usr/bin/hdiutil").args(["detach", "-force"]).arg(&mnt));
        if detached == Some(0) {
            let _ = std::fs::remove_dir(&mnt);
        }
        if code != Some(0) {
            let _ = std::fs::remove_dir_all(&new_dir);
            if err.contains("No space") {
                return Err(format!("this computer's disk is full ({})", err.trim()));
            }
            return Err(format!("couldn't copy the app out of the disk image: {}", err.trim()));
        }
        let staged = super::StagedApp(new_app);
        if detached != Some(0) {
            return Err(format!("couldn't detach the disk image: {}", detach_err.trim()));
        }
        Ok(Some(staged))
    }
    fn install_package(&self, file: &Path, version: &str, keep_stopped: bool) -> RunEnd {
        if let Err(e) = self.check_app(file, version) {
            return RunEnd::Failed(format!("the new app fails its check: {e}"));
        }
        let previous = self.update.join("previous");
        let slot = previous.join("6529 AI.app");
        if let Err(e) = std::fs::create_dir_all(&previous) {
            return RunEnd::Failed(format!("couldn't prepare the recovery folder: {e}"));
        }
        self.swap(&slot, Some(file), keep_stopped)
    }
    fn go_back(&self, _kept: Option<&Path>, version: &str, keep_stopped: bool) -> RunEnd {
        match kept_app(&self.update, |app| self.check_app(app, version)) {
            Ok(app) => self.swap(&app, None, keep_stopped),
            Err(e) => RunEnd::Failed(format!("couldn't find a checked copy of {version}: {e}")),
        }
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
        use std::os::unix::fs::OpenOptionsExt;
        // A custom data folder can live on another volume. Keep the final
        // rename in the config's own folder and never overwrite a backup.
        let config = self.config();
        let tmp = config.with_extension(format!("toml.{}.{}.tmp", std::process::id(), self.now()));
        let mut source = std::fs::File::open(from).map_err(|e| format!("couldn't open the saved config: {e}"))?;
        let mut dest = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)
            .map_err(|e| format!("couldn't create a temporary config: {e}"))?;
        let result = std::io::copy(&mut source, &mut dest)
            .and_then(|_| dest.sync_all())
            .and_then(|()| std::fs::rename(&tmp, &config));
        if let Err(e) = result {
            let _ = std::fs::remove_file(tmp);
            return Err(format!("couldn't put the config back: {e}"));
        }
        Ok(())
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

#[cfg(test)]
mod tests;
