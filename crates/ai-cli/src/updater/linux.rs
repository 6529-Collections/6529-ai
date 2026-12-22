//! The updater for the Linux `.deb` (`docs/updates.md`, section 8.3):
//! `6529-ai-update.timer` and `6529-ai-update.path` run it as root. It
//! installs with `dpkg -i` the checked `.deb` of the package installed, and
//! keeps its state in `/var/lib/6529-ai-updater`.

use std::io::Write;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::Instant;

use ai_releases::records::{DebPackage, Gap, Install};

use super::{deps, dpkg_outcome, fsx, log_safe, version_of, Installed, RunEnd, Sys};

const PROGRAMS: &str = "/opt/6529-ai";
const CONFIG: &str = "/etc/6529-ai/6529-ai.toml";
const DATA: &str = "/var/lib/6529-ai";
const DIR: &str = "/var/lib/6529-ai-updater";

/// The updater on this computer.
pub struct Deb {
    dir: PathBuf,
    data: PathBuf,
    package: DebPackage,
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

/// dpkg's programs that read packages and what is installed: on `PATH`, or
/// in a folder of stand-ins for the tests.
struct Dpkg {
    bin: Option<PathBuf>,
}

impl Dpkg {
    const SYSTEM: Dpkg = Dpkg { bin: None };

    fn cmd(&self, name: &str) -> Command {
        match &self.bin {
            Some(b) => Command::new(b.join(name)),
            None => Command::new(name),
        }
    }

    /// `file`'s `Pre-Depends` and `Depends`, as one list.
    fn depends(&self, file: &Path) -> Result<String, String> {
        let (code, out, err) = run(self.cmd("dpkg-deb").arg("-f").arg(file).args(["Pre-Depends", "Depends"]));
        if code != Some(0) {
            return Err(format!("dpkg-deb can't read it: {}", err.trim()));
        }
        Ok(deps::relations(&out))
    }

    /// The relations in `depends` that nothing installed meets. dpkg
    /// compares the versions.
    fn unmet(&self, depends: &str) -> Result<Vec<String>, String> {
        if depends.trim().is_empty() {
            return Ok(Vec::new());
        }
        let (code, out, err) = run(self.cmd("dpkg-query").args(["-W", "-f", deps::QUERY_FORMAT]));
        if code != Some(0) {
            return Err(format!("dpkg-query failed: {}", err.trim()));
        }
        let have = deps::installed(&out);
        // 1 is "doesn't hold"; what dpkg can't compare is its to judge at
        // the install.
        let holds =
            |a: &str, op: &str, b: &str| run(self.cmd("dpkg").args(["--compare-versions", a, op, b])).0 != Some(1);
        Ok(deps::unmet(depends, &have, &holds))
    }
}

impl Deb {
    /// The updater, once it runs as root on a `.deb` install.
    ///
    /// # Errors
    ///
    /// Not root, or no `.deb` of 6529 AI installed.
    pub fn open() -> Result<Deb, String> {
        if !rustix::process::geteuid().is_root() {
            return Err(
                "the updater runs as root from 6529-ai-update.service: run sudo systemctl start 6529-ai-update.service"
                    .into(),
            );
        }
        // The package of this program's own architecture: its file alone
        // is what this install updates from.
        let Some(package) = DebPackage::installed(Path::new("/var/lib/dpkg/info"), std::env::consts::ARCH) else {
            return Err("dpkg must list one package that owns the 6529 AI service. Update this install by hand.".into());
        };
        let dir = PathBuf::from(DIR);
        std::fs::create_dir_all(&dir).map_err(|e| format!("couldn't make {DIR}: {e}"))?;
        // The service may read shown/ alone.
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o711));
        for (sub, mode) in [("work", 0o700), ("kept", 0o700), ("shown", 0o755)] {
            let p = dir.join(sub);
            std::fs::create_dir_all(&p).map_err(|e| format!("couldn't make {}: {e}", p.display()))?;
            let _ = std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode));
        }
        let meta = std::fs::symlink_metadata(&dir).map_err(|e| e.to_string())?;
        if meta.uid() != 0 || !meta.is_dir() || meta.mode() & 0o022 != 0 {
            return Err(format!("{DIR} must be a folder of root's that no other account may change"));
        }
        let (data, _) = super::read_config(Path::new(CONFIG), Path::new(DATA))?;
        let log = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("updater.log")).ok();
        Ok(Deb { dir, data, package, start: Instant::now(), log: Mutex::new(log) })
    }

    fn dpkg_i(&self, file: &Path, keep_stopped: bool) -> RunEnd {
        let (code, _, err) = run(Command::new("dpkg").arg("-i").arg(file).env("DEBIAN_FRONTEND", "noninteractive"));
        let end = dpkg_outcome(code, &err);
        self.log(&format!("dpkg -i {} ended with {code:?}", file.display()));
        if keep_stopped && matches!(end, RunEnd::Done) {
            let _ = run(Command::new("systemctl").args(["stop", "6529-ai.service"]));
        }
        end
    }
}

impl Sys for Deb {
    fn install(&self) -> (Install, Option<DebPackage>) {
        (Install::Deb, Some(self.package))
    }
    fn dir(&self) -> &Path {
        &self.dir
    }
    fn config_update(&self) -> Result<super::UpdateConfig, String> {
        super::current_config(Path::new(CONFIG), Path::new(DATA), &self.data)
    }
    fn data(&self) -> &Path {
        &self.data
    }
    fn installed(&self) -> Result<Installed, String> {
        if DebPackage::installed(Path::new("/var/lib/dpkg/info"), std::env::consts::ARCH) != Some(self.package) {
            return Err("The installed 6529 AI package changed during the check.".into());
        }
        let exe = Path::new(PROGRAMS).join("bin/6529-ai");
        let out =
            Command::new(&exe).arg("--version").output().map_err(|e| format!("couldn't run {}: {e}", exe.display()))?;
        let version = version_of(&String::from_utf8_lossy(&out.stdout))
            .ok_or_else(|| format!("{} --version names no release", exe.display()))?;
        let m = std::fs::metadata(&exe).map_err(|e| e.to_string())?;
        Ok(Installed { version, file_id: format!("{}:{}:{}", m.len(), m.mtime(), m.ino()) })
    }
    fn copy_data(&self, rel: &Path, to: &Path, max: u64) -> Result<u64, String> {
        fsx::copy(&self.data, rel, to, max)
    }
    /// The SHA-256 is the check; dpkg-deb must name this package, its
    /// architecture and the version.
    fn system_check(&self, file: &Path, version: &str) -> Result<(), String> {
        let (code, out, err) =
            run(Command::new("dpkg-deb").arg("-f").arg(file).args(["Package", "Version", "Architecture"]));
        if code != Some(0) {
            return Err(format!("dpkg-deb can't read it: {}", err.trim()));
        }
        self.package.check_control(&out, version)
    }
    fn depends(&self, file: &Path) -> Result<String, String> {
        Dpkg::SYSTEM.depends(file)
    }
    fn unmet(&self, depends: &str) -> Result<Vec<String>, String> {
        Dpkg::SYSTEM.unmet(depends)
    }
    fn stopped(&self) -> bool {
        let (_, out, _) = run(Command::new("systemctl").args(["is-active", "6529-ai.service"]));
        // "failed" is a crash, not a stop.
        out.trim() == "inactive"
    }
    fn crashed(&self) -> bool {
        let (code, out, _) =
            run(Command::new("systemctl").args(["show", "6529-ai.service", "--property=ActiveState,SubState,MainPID"]));
        code == Some(0)
            && out.lines().any(|line| line == "MainPID=0")
            && out.lines().any(|line| matches!(line, "ActiveState=failed" | "SubState=auto-restart"))
    }
    fn install_package(&self, file: &Path, _version: &str, keep_stopped: bool) -> RunEnd {
        self.dpkg_i(file, keep_stopped)
    }
    fn go_back(&self, kept: Option<&Path>, _version: &str, keep_stopped: bool) -> RunEnd {
        match kept {
            Some(k) => self.dpkg_i(k, keep_stopped),
            None => RunEnd::Failed("no .deb of the release before".into()),
        }
    }
    fn ask(&self) -> Option<Gap> {
        super::ask::ask(&|rel, max| fsx::read(&self.data, rel, max))
    }
    fn keep_config(&self, to: &Path) -> Result<bool, String> {
        let Some(bytes) = self.deb_config() else { return Ok(false) };
        let mut copy = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(to)
            .map_err(|e| format!("couldn't create a copy of the config: {e}"))?;
        copy.write_all(&bytes).map_err(|e| format!("couldn't copy the config: {e}"))?;
        Ok(true)
    }
    fn deb_config(&self) -> Option<Vec<u8>> {
        std::fs::read(CONFIG).ok()
    }
    fn restore_config(&self, _from: &Path) -> Result<(), String> {
        Err("The Debian updater leaves the current settings in place.".into())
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
        std::fs::read_to_string("/proc/sys/kernel/random/boot_id").unwrap_or_default().trim().to_string()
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
mod tests {
    //! The dependency check with stand-ins for `dpkg-deb`, `dpkg-query` and
    //! `dpkg` in a folder of the test's own, as the `.deb`'s script tests
    //! do. The stand-ins record their calls in `calls.log`.

    use super::*;

    fn stub(bin: &Path, name: &str, body: &str) {
        let path = bin.join(name);
        let script = format!("#!/bin/sh\necho \"{name} $*\" >> \"$(dirname \"$0\")/calls.log\"\n{body}\n");
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// A folder of stand-ins: `dpkg-deb -f` prints `control`, `dpkg-query`
    /// prints `installed` (or fails when it is None), and
    /// `dpkg --compare-versions A ge B` holds for the pairs "A B" in
    /// `newer`.
    fn system(tag: &str, control: &str, installed: Option<&str>, newer: &[&str]) -> Dpkg {
        let d = std::env::temp_dir().join(format!("ai-updater-deps-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("control"), control).unwrap();
        stub(&d, "dpkg-deb", "[ \"$1\" = -f ] || exit 2\ncat \"$(dirname \"$0\")/control\"");
        match installed {
            Some(i) => {
                std::fs::write(d.join("installed"), i).unwrap();
                stub(&d, "dpkg-query", "cat \"$(dirname \"$0\")/installed\"");
            }
            None => stub(&d, "dpkg-query", "echo 'dpkg-query: error: the database is locked' >&2; exit 2"),
        }
        let cases: String = newer.iter().map(|p| format!("  \"{p}\") exit 0 ;;\n")).collect();
        let compare = format!(
            "[ \"$1\" = --compare-versions ] || exit 2\n[ \"$3\" = ge ] || exit 2\ncase \"$2 $4\" in\n{cases}esac\nexit 1"
        );
        stub(&d, "dpkg", &compare);
        Dpkg { bin: Some(d) }
    }

    fn calls(d: &Dpkg) -> String {
        std::fs::read_to_string(d.bin.as_ref().unwrap().join("calls.log")).unwrap_or_default()
    }

    const CONTROL: &str =
        "Depends: libc6 (>= 2.34), libstdc++6, libgcc-s1, debconf (>= 0.5) | debconf-2.0,\n passwd, acl\n";

    const STOCK: &str = "libc6\tinstall ok installed\t2.39-0ubuntu8.6\t\n\
                         libstdc++6\tinstall ok installed\t14.2.0-4ubuntu2~24.04\t\n\
                         libgcc-s1\tinstall ok installed\t14.2.0-4ubuntu2~24.04\t\n\
                         debconf\tinstall ok installed\t1.5.86ubuntu1\tdebconf-2.0\n\
                         passwd\tinstall ok installed\t1:4.13+dfsg1-4ubuntu3.2\t\n";

    #[test]
    fn a_server_without_acl_lacks_it_and_nothing_else() {
        let d = system("no-acl", CONTROL, Some(STOCK), &["2.39-0ubuntu8.6 2.34", "1.5.86ubuntu1 0.5"]);
        let file = Path::new("/nowhere/6529-ai_0.1.0~rc.6_amd64.deb");
        let depends = d.depends(file).unwrap();
        assert_eq!(depends, "libc6 (>= 2.34), libstdc++6, libgcc-s1, debconf (>= 0.5) | debconf-2.0, passwd, acl");
        assert_eq!(d.unmet(&depends).unwrap(), ["acl"]);
        let seen = calls(&d);
        assert!(seen.contains("dpkg-deb -f /nowhere/6529-ai_0.1.0~rc.6_amd64.deb Pre-Depends Depends"), "{seen}");
        assert!(seen.contains("dpkg --compare-versions 2.39-0ubuntu8.6 ge 2.34"), "{seen}");
        // Once acl is there.
        let with_acl = format!("{STOCK}acl\tinstall ok installed\t2.3.2-1build1\t\n");
        let d = system("acl", CONTROL, Some(&with_acl), &["2.39-0ubuntu8.6 2.34", "1.5.86ubuntu1 0.5"]);
        assert!(d.unmet(&d.depends(file).unwrap()).unwrap().is_empty());
    }

    #[test]
    fn an_old_library_is_unmet_as_dpkg_compares_it() {
        let old = STOCK.replace("2.39-0ubuntu8.6", "2.31-13");
        let d = system("old-libc", "Depends: libc6 (>= 2.34), passwd\n", Some(&old), &[]);
        assert_eq!(d.unmet(&d.depends(Path::new("x.deb")).unwrap()).unwrap(), ["libc6 (>= 2.34)"]);
    }

    /// The system's own dpkg, where there is one: a package `dpkg-deb`
    /// builds here, checked against what is installed.
    #[test]
    fn the_systems_dpkg_reads_a_package_and_what_is_installed() {
        if !Path::new("/usr/bin/dpkg-query").exists() || !Path::new("/usr/bin/dpkg-deb").exists() {
            return;
        }
        let d = std::env::temp_dir().join(format!("ai-updater-deps-real-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("pkg/DEBIAN")).unwrap();
        std::fs::set_permissions(d.join("pkg/DEBIAN"), std::fs::Permissions::from_mode(0o755)).unwrap();
        let control = "Package: ai-updater-test\nVersion: 1.0\nArchitecture: all\nMaintainer: Tests\n\
                       Depends: dpkg (>= 1.0), ai-updater-no-such-package (>= 1) | ai-updater-nor-this,\n libc6\n\
                       Description: a test package\n";
        std::fs::write(d.join("pkg/DEBIAN/control"), control).unwrap();
        let deb = d.join("t.deb");
        let (code, _, err) =
            run(Command::new("dpkg-deb").args(["--root-owner-group", "--build"]).arg(d.join("pkg")).arg(&deb));
        assert_eq!(code, Some(0), "{err}");
        let depends = Dpkg::SYSTEM.depends(&deb).unwrap();
        assert_eq!(depends, "dpkg (>= 1.0), ai-updater-no-such-package (>= 1) | ai-updater-nor-this, libc6");
        assert_eq!(Dpkg::SYSTEM.unmet(&depends).unwrap(), ["ai-updater-no-such-package (>= 1) | ai-updater-nor-this"]);
        assert!(Dpkg::SYSTEM.unmet("dpkg (>= 1.0), libc6 (>= 2.0)").unwrap().is_empty());
        assert_eq!(Dpkg::SYSTEM.unmet("dpkg (>= 999)").unwrap(), ["dpkg (>= 999)"]);
        for flavor in DebPackage::ALL {
            let control = format!(
                "Package: {}\nVersion: 0.1.0~rc.12\nArchitecture: {}\nMaintainer: Tests\nDescription: a test package\n",
                flavor.package(),
                flavor.arch()
            );
            std::fs::write(d.join("pkg/DEBIAN/control"), control).unwrap();
            let (code, _, err) =
                run(Command::new("dpkg-deb").args(["--root-owner-group", "--build"]).arg(d.join("pkg")).arg(&deb));
            assert_eq!(code, Some(0), "{err}");
            let (code, fields, err) =
                run(Command::new("dpkg-deb").arg("-f").arg(&deb).args(["Package", "Version", "Architecture"]));
            assert_eq!(code, Some(0), "{err}");
            for installed in DebPackage::ALL {
                assert_eq!(installed.check_control(&fields, "0.1.0-rc.12").is_ok(), installed == flavor, "{fields}");
            }
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_check_that_cant_run_says_why() {
        let d = system("locked", CONTROL, None, &[]);
        let e = d.unmet("acl").unwrap_err();
        assert!(e.contains("the database is locked"), "{e}");
        // No Depends: dpkg-query isn't asked.
        assert!(d.unmet("").unwrap().is_empty());
        let d = Dpkg { bin: Some(std::env::temp_dir().join("ai-updater-deps-none-here")) };
        assert!(d.depends(Path::new("x.deb")).is_err());
    }
}
