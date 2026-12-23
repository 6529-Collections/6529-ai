//! How this install updates (`docs/updates.md`, sections 2.7 and 8): by
//! itself on Windows in its own Program Files folder, from the Mac app and
//! from the Linux `.deb`, else by hand. Also where the updater keeps the
//! files the service shows, and how Update now starts the updater.

use std::path::{Path, PathBuf};

use ai_releases::records::{DebPackage, Install};
use ai_releases::words;

/// What the service knows of the install it runs from.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Here {
    /// How it updates by itself; none for an install that updates by hand.
    pub install: Option<Install>,
    /// The `.deb`'s package.
    pub deb: Option<DebPackage>,
    /// Why the updater can't install here, in the page's words (U14).
    pub blocked: Option<String>,
    /// The updater's folder, which holds `shown/status.json` and
    /// `shown/result.json`.
    pub updater_dir: Option<PathBuf>,
}

impl Here {
    /// This computer's file of `version`.
    pub fn file_name(&self, version: &str) -> Option<String> {
        ai_releases::records::file_name(self.install?, self.deb, version)
    }

    /// Whether the service downloads its own release's file for going back.
    pub fn keeps_way_back(&self) -> bool {
        matches!(self.install, Some(Install::Windows | Install::Deb))
    }
}

/// The install the program at `exe` belongs to.
pub fn detect(exe: &Path) -> Here {
    #[cfg(windows)]
    {
        windows(
            exe,
            &std::env::var_os("ProgramFiles").map(PathBuf::from),
            &std::env::var_os("ProgramData").map(PathBuf::from),
        )
    }
    #[cfg(target_os = "linux")]
    {
        linux(exe, Path::new("/"))
    }
    #[cfg(target_os = "macos")]
    {
        mac(exe, std::env::var_os("HOME").map(PathBuf::from).as_deref())
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        let _ = exe;
        Here::default()
    }
}

/// Windows: `PROGRAM FILES\6529 AI\bin\6529-ai.exe`, with the updater's
/// copy in `PROGRAM FILES\6529 AI Updater`. An install in another folder
/// has no updater.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn windows(exe: &Path, program_files: &Option<PathBuf>, program_data: &Option<PathBuf>) -> Here {
    let Some(app) =
        exe.parent().filter(|b| b.file_name().is_some_and(|n| n.eq_ignore_ascii_case("bin"))).and_then(Path::parent)
    else {
        return Here::default();
    };
    if !app.join("share").join("service.ps1").is_file() {
        // A development build: no installer put it here.
        return Here::default();
    }
    let own = program_files.as_ref().is_some_and(|pf| same_path(app, &pf.join("6529 AI")));
    let updater = program_files.as_ref().map(|pf| pf.join("6529 AI Updater").join("6529-ai-updater.exe"));
    let blocked = if !own || !updater.as_ref().is_some_and(|u| updater_there(std::fs::metadata(u))) {
        Some(words::NO_UPDATER_WINDOWS.to_string())
    } else {
        None
    };
    Here {
        install: Some(Install::Windows),
        deb: None,
        blocked,
        updater_dir: program_data.as_ref().map(|d| d.join("6529-ai-updater")),
    }
}

/// Whether the updater's program is there, from what reading its
/// attributes gave. Its folder lets only SYSTEM and the administrators in
/// (`share\service.ps1`), and the service runs with a normal user's token
/// (`lower.rs`), so Windows refuses to read even the file's attributes:
/// that refusal means the file is there.
#[cfg_attr(not(windows), allow(dead_code))]
fn updater_there(meta: std::io::Result<std::fs::Metadata>) -> bool {
    match meta {
        Ok(m) => m.is_file(),
        Err(e) => e.kind() == std::io::ErrorKind::PermissionDenied,
    }
}

fn same_path(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| p.to_string_lossy().trim_end_matches(['\\', '/']).to_ascii_lowercase().replace('/', "\\");
    norm(a) == norm(b)
}

/// Linux: `/opt/6529-ai/bin/6529-ai` that dpkg's record names. `root` is
/// `/`, or a test's folder.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn linux(exe: &Path, root: &Path) -> Here {
    if exe != Path::new("/opt/6529-ai/bin/6529-ai") && exe != root.join("opt/6529-ai/bin/6529-ai") {
        return Here::default();
    }
    // install.sh from the .tar.gz leaves no dpkg record: updates by hand.
    let Some(deb) = DebPackage::installed(&root.join("var/lib/dpkg/info"), std::env::consts::ARCH) else {
        return Here::default();
    };
    let timer = ["lib/systemd/system", "usr/lib/systemd/system"]
        .iter()
        .any(|d| root.join(d).join("6529-ai-update.timer").is_file());
    Here {
        install: Some(Install::Deb),
        deb: Some(deb),
        blocked: (!timer).then(|| words::NO_UPDATER.to_string()),
        updater_dir: Some(root.join("var/lib/6529-ai-updater")),
    }
}

/// macOS: `X.app/Contents/Resources/6529-ai/bin/6529-ai`, with the
/// updater's LaunchAgent in `~/Library/LaunchAgents`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn mac(exe: &Path, home: Option<&Path>) -> Here {
    let Some(app) = app_of(exe) else { return Here::default() };
    let Some(home) = home else { return Here::default() };
    let agent = home.join("Library/LaunchAgents/io.6529.ai.updater.plist");
    let blocked = if !agent.is_file() {
        Some(words::NO_UPDATER.to_string())
    } else if !can_replace(&app) {
        Some(words::MAC_CANT_REPLACE.to_string())
    } else {
        None
    };
    Here {
        install: Some(Install::Mac),
        deb: None,
        blocked,
        updater_dir: Some(home.join("Library/Application Support/6529 AI/updater")),
    }
}

/// The app bundle that holds `exe`.
pub fn app_of(exe: &Path) -> Option<PathBuf> {
    let bin = exe.parent()?;
    let tree = bin.parent()?;
    let resources = tree.parent()?;
    let contents = resources.parent()?;
    let app = contents.parent()?;
    let ok = bin.file_name()? == "bin"
        && tree.file_name()? == "6529-ai"
        && resources.file_name()? == "Resources"
        && contents.file_name()? == "Contents"
        && app.extension().is_some_and(|e| e == "app");
    ok.then(|| app.to_path_buf())
}

/// Whether this account can trade the app for a new one: it may write the
/// app's folder and the folder it is in.
fn can_replace(app: &Path) -> bool {
    #[cfg(unix)]
    {
        use rustix::fs::{access, Access};
        let w = |p: &Path| access(p, Access::WRITE_OK).is_ok();
        w(app) && app.parent().is_some_and(w)
    }
    #[cfg(not(unix))]
    {
        let _ = app;
        false
    }
}

/// Starts the updater now, for Update now. A run only checks again, so a
/// start that does nothing costs nothing.
///
/// # Errors
///
/// Why the updater couldn't be started; it then runs within 15 minutes.
pub fn kick_updater(here: &Here, data: &Path) -> Result<(), String> {
    match here.install {
        Some(Install::Windows) => {
            let schtasks = std::env::var_os("SystemRoot")
                .map(|r| PathBuf::from(r).join("System32").join("schtasks.exe"))
                .unwrap_or_else(|| PathBuf::from("schtasks.exe"));
            run(std::process::Command::new(schtasks).args(["/Run", "/TN", "\\6529 AI\\Update"]))
        }
        Some(Install::Deb) => {
            // 6529-ai-update.path watches this file.
            let mark = super::store::now_mark(data);
            super::store::write_atomic(&mark, now_text().as_bytes())
                .map_err(|e| format!("couldn't write {}: {e}", mark.display()))
        }
        Some(Install::Mac) => {
            #[cfg(unix)]
            {
                let uid = rustix::process::getuid().as_raw();
                run(std::process::Command::new("/bin/launchctl")
                    .args(["kickstart", &format!("gui/{uid}/io.6529.ai.updater")]))
            }
            #[cfg(not(unix))]
            {
                Err("not a Mac".into())
            }
        }
        None => Err("this install updates by hand".into()),
    }
}

fn now_text() -> String {
    format!("{}\n", super::now_unix())
}

fn run(cmd: &mut std::process::Command) -> Result<(), String> {
    let out = cmd.output().map_err(|e| format!("couldn't run {:?}: {e}", cmd.get_program()))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "{:?} ended with {}: {}",
            cmd.get_program(),
            out.status,
            String::from_utf8_lossy(&out.stderr).trim().chars().take(200).collect::<String>()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_updates_by_itself_only_in_its_own_program_files_folder() {
        let root = std::env::temp_dir().join(format!("ai-update-win-{}", std::process::id()));
        let pf = root.join("Program Files");
        let app = pf.join("6529 AI");
        std::fs::create_dir_all(app.join("share")).unwrap();
        std::fs::create_dir_all(app.join("bin")).unwrap();
        std::fs::write(app.join("share").join("service.ps1"), "").unwrap();
        let exe = app.join("bin").join("6529-ai.exe");
        let pd = Some(root.join("ProgramData"));
        let h = windows(&exe, &Some(pf.clone()), &pd);
        assert_eq!(h.install, Some(Install::Windows));
        assert_eq!(h.blocked.as_deref(), Some(words::NO_UPDATER_WINDOWS), "no updater copy yet");
        std::fs::create_dir_all(pf.join("6529 AI Updater")).unwrap();
        std::fs::write(pf.join("6529 AI Updater").join("6529-ai-updater.exe"), "").unwrap();
        let h = windows(&exe, &Some(pf.clone()), &pd);
        assert_eq!((h.install, h.blocked.clone()), (Some(Install::Windows), None));
        assert_eq!(h.file_name("0.1.0-rc.3").unwrap(), "6529-ai-0.1.0-rc.3-windows-x64-setup.exe");
        assert!(h.keeps_way_back());
        // Another folder: no updater.
        let elsewhere = windows(&exe, &Some(root.join("Other")), &pd);
        assert_eq!(elsewhere.blocked.as_deref(), Some(words::NO_UPDATER_WINDOWS));
        // A development build.
        assert_eq!(windows(&root.join("target").join("release").join("6529-ai.exe"), &Some(pf), &pd), Here::default());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_updater_this_account_may_not_read_is_there() {
        use std::io::{Error, ErrorKind};
        let root = std::env::temp_dir().join(format!("ai-update-there-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let exe = root.join("6529-ai-updater.exe");
        std::fs::write(&exe, "").unwrap();
        assert!(updater_there(std::fs::metadata(&exe)));
        assert!(!updater_there(std::fs::metadata(&root)), "a folder by that name isn't the updater");
        assert!(!updater_there(std::fs::metadata(root.join("none.exe"))));
        // The service's normal user token reading the updater's private
        // folder: Windows says access is denied.
        assert!(updater_there(Err(Error::from(ErrorKind::PermissionDenied))));
        assert!(!updater_there(Err(Error::from(ErrorKind::NotFound))));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn linux_updates_by_itself_from_the_deb_alone() {
        let root = std::env::temp_dir().join(format!("ai-update-linux-{}", std::process::id()));
        let exe = root.join("opt/6529-ai/bin/6529-ai");
        std::fs::create_dir_all(root.join("var/lib/dpkg/info")).unwrap();
        // install.sh from the .tar.gz leaves no dpkg record.
        assert_eq!(linux(&exe, &root), Here::default());
        std::fs::write(root.join("var/lib/dpkg/info/6529-ai-cuda.list"), "/opt/6529-ai/bin/6529-ai\n").unwrap();
        if !matches!(std::env::consts::ARCH, "aarch64" | "x86_64") {
            assert_eq!(linux(&exe, &root), Here::default());
            let _ = std::fs::remove_dir_all(root);
            return;
        }
        // The CUDA package of this program's own architecture.
        let (cuda, arch) = if cfg!(target_arch = "aarch64") {
            (DebPackage::CudaArm64, "arm64")
        } else {
            (DebPackage::CudaAmd64, "amd64")
        };
        let h = linux(&exe, &root);
        assert_eq!((h.install, h.deb), (Some(Install::Deb), Some(cuda)));
        assert_eq!(h.blocked.as_deref(), Some(words::NO_UPDATER));
        std::fs::create_dir_all(root.join("lib/systemd/system")).unwrap();
        std::fs::write(root.join("lib/systemd/system/6529-ai-update.timer"), "").unwrap();
        assert_eq!(linux(&exe, &root).blocked, None);
        assert_eq!(linux(&exe, &root).file_name("0.1.0-rc.3").unwrap(), format!("6529-ai-cuda_0.1.0-rc.3_{arch}.deb"));
        assert_eq!(linux(&root.join("x/6529-ai"), &root), Here::default());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_mac_app_is_found_from_its_program() {
        assert_eq!(
            app_of(Path::new("/Applications/6529 AI.app/Contents/Resources/6529-ai/bin/6529-ai")),
            Some(PathBuf::from("/Applications/6529 AI.app"))
        );
        assert_eq!(app_of(Path::new("/opt/6529-ai/bin/6529-ai")), None);
        let h = mac(
            Path::new("/Applications/6529 AI.app/Contents/Resources/6529-ai/bin/6529-ai"),
            Some(Path::new("/nowhere")),
        );
        assert_eq!((h.install, h.blocked.as_deref()), (Some(Install::Mac), Some(words::NO_UPDATER)));
    }
}
