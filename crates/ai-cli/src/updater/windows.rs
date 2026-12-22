//! The updater on Windows (`docs/updates.md`, section 8.2): the scheduled
//! task `\6529 AI\Update` runs it as SYSTEM from its own copy in
//! `C:\Program Files\6529 AI Updater`. It installs with 6529 AI's signed
//! Inno Setup installer, run silently, and keeps its state in
//! `%ProgramData%\6529-ai-updater`, which only SYSTEM and the
//! administrators may change.

use std::io::Write;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::Instant;

use ai_releases::records::{DebPackage, Gap, Install};

use super::{fsx, inno_outcome, log_safe, version_of, Installed, RunEnd, Sys};

/// SYSTEM's SID.
const SYSTEM: &str = "S-1-5-18";
/// The administrators' SID.
const ADMINS: &str = "S-1-5-32-544";
/// The signer a package must carry.
pub const SIGNER: &str = "6529 Collection LLC";

/// `install.json`, which `share\service.ps1` writes when it sets the
/// updater up: whose data folder the service uses.
#[derive(serde::Deserialize)]
struct InstallRecord {
    data_dir: PathBuf,
}

/// The updater on this computer.
pub struct Win {
    dir: PathBuf,
    data: PathBuf,
    app: PathBuf,
    start: Instant,
    log: Mutex<Option<std::fs::File>>,
}

fn powershell_dir() -> PathBuf {
    let root = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    root.join(r"System32\WindowsPowerShell\v1.0")
}

/// Runs a PowerShell script, with `arg` in the environment variable
/// `AI6529_ARG` so no path is quoted into the script.
fn ps(script: &str, arg: &str) -> Result<String, String> {
    let dir = powershell_dir();
    let out = Command::new(dir.join("powershell.exe"))
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", script])
        // PowerShell 7 can pass an incompatible Microsoft.PowerShell.Security
        // module to Windows PowerShell. Use the system modules for this child.
        .env("PSModulePath", dir.join("Modules"))
        .env("AI6529_ARG", arg)
        .output()
        .map_err(|e| format!("couldn't run PowerShell: {e}"))?;
    if !out.status.success() {
        return Err(format!("PowerShell ended with {}: {}", out.status, String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

#[test]
fn windows_powershell_loads_the_system_checks() {
    let commands = ps(
        "$ErrorActionPreference = 'Stop'; \
         (Get-Command Get-Acl,Get-AuthenticodeSignature,Get-ScheduledTask,Get-CimInstance).Count",
        "",
    );
    assert_eq!(commands.as_deref(), Ok("4"));
}

/// Whether only SYSTEM and the administrators own and may change `dir`.
fn dir_is_ours(dir: &Path) -> Result<(), String> {
    // Allowed entries for anyone else that carry a right to write, delete
    // or change the folder's permissions: write data, append, write
    // extended attributes, delete children, write attributes, delete,
    // change permissions, take ownership.
    let script = "$a = Get-Acl -LiteralPath $env:AI6529_ARG; \
        $o = $a.GetOwner([Security.Principal.SecurityIdentifier]).Value; \
        $bad = @($a.Access | Where-Object { $_.AccessControlType -eq 'Allow' -and (([int]$_.FileSystemRights) -band 0x000D0156) } | \
          ForEach-Object { $_.IdentityReference.Translate([Security.Principal.SecurityIdentifier]).Value } | \
          Where-Object { $_ -ne 'S-1-5-18' -and $_ -ne 'S-1-5-32-544' }); \
        \"$o|$($bad -join ',')\"";
    let out = ps(script, &dir.to_string_lossy())?;
    let (owner, others) = out.split_once('|').unwrap_or((&out, ""));
    if owner != SYSTEM && owner != ADMINS {
        return Err(format!("{} is owned by {owner}, not SYSTEM or the administrators", dir.display()));
    }
    if !others.is_empty() {
        return Err(format!("{} may be changed by {others}", dir.display()));
    }
    Ok(())
}

impl Win {
    /// The updater, once it runs as SYSTEM and its folder passes its check.
    ///
    /// # Errors
    ///
    /// Not SYSTEM, or a folder another account may change.
    pub fn open() -> Result<Win, String> {
        let me = ps("[Security.Principal.WindowsIdentity]::GetCurrent().User.Value", "")?;
        if me != SYSTEM {
            return Err("the updater runs as SYSTEM from its scheduled task: run schtasks /Run /TN \"\\6529 AI\\Update\" in PowerShell opened as administrator".into());
        }
        let pf = std::env::var_os("ProgramFiles").map(PathBuf::from).ok_or("ProgramFiles is not set")?;
        let pd = std::env::var_os("ProgramData").map(PathBuf::from).ok_or("ProgramData is not set")?;
        let dir = pd.join("6529-ai-updater");
        dir_is_ours(&dir)?;
        let record: InstallRecord = serde_json::from_slice(
            &std::fs::read(dir.join("install.json")).map_err(|e| format!("couldn't read install.json: {e}"))?,
        )
        .map_err(|e| format!("install.json is not the installer's record: {e}"))?;
        let log = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("updater.log")).ok();
        Ok(Win { dir, data: record.data_dir, app: pf.join("6529 AI"), start: Instant::now(), log: Mutex::new(log) })
    }

    fn config(&self) -> PathBuf {
        self.app.join("6529-ai.toml")
    }

    fn setup(&self, file: &Path, keep_stopped: bool, version: &str) -> RunEnd {
        let log = self.dir.join(format!("setup-{version}.log"));
        self.log(&format!("running {} quietly; its log is {}", file.display(), log.display()));
        let status = Command::new(file)
            .args(["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/RESTARTEXITCODE=3010", "/SP-"])
            .arg(format!("/LOG={}", log.display()))
            .arg(format!("/NOSTART={}", u8::from(keep_stopped)))
            .status();
        match status {
            Ok(s) => {
                self.log(&format!("Setup ended with code {:?}", s.code()));
                inno_outcome(s.code())
            }
            Err(e) => RunEnd::Failed(format!("couldn't run Setup: {e}")),
        }
    }
}

impl Sys for Win {
    fn install(&self) -> (Install, Option<DebPackage>) {
        (Install::Windows, None)
    }
    fn dir(&self) -> &Path {
        &self.dir
    }
    fn config_update(&self) -> Result<super::UpdateConfig, String> {
        super::current_config(&self.config(), &self.data, &self.data)
    }
    fn data(&self) -> &Path {
        &self.data
    }
    fn installed(&self) -> Result<Installed, String> {
        let exe = self.app.join("bin").join("6529-ai.exe");
        let out =
            Command::new(&exe).arg("--version").output().map_err(|e| format!("couldn't run {}: {e}", exe.display()))?;
        let version = version_of(&String::from_utf8_lossy(&out.stdout))
            .ok_or_else(|| format!("{} --version names no release", exe.display()))?;
        let m = std::fs::metadata(&exe).map_err(|e| e.to_string())?;
        Ok(Installed { version, file_id: format!("{}:{}:{}", m.len(), m.last_write_time(), m.creation_time()) })
    }
    fn copy_data(&self, rel: &Path, to: &Path, max: u64) -> Result<u64, String> {
        fsx::copy(&self.data, rel, to, max)
    }
    fn system_check(&self, file: &Path, _version: &str) -> Result<(), String> {
        let out = ps(
            "$s = Get-AuthenticodeSignature -LiteralPath $env:AI6529_ARG; \"$($s.Status)|$($s.SignerCertificate.Subject)\"",
            &file.to_string_lossy(),
        )?;
        let (status, subject) = out.split_once('|').unwrap_or((&out, ""));
        if status != "Valid" {
            return Err(format!("its Authenticode signature is {status}"));
        }
        let cn = subject.split(", ").find_map(|p| p.strip_prefix("CN=")).unwrap_or("").trim_matches('"');
        if cn != SIGNER {
            return Err(format!("its signer is {cn}, not {SIGNER}"));
        }
        Ok(())
    }
    fn stopped(&self) -> bool {
        let out = ps(
            "$t = Get-ScheduledTask -TaskPath '\\6529 AI\\' -TaskName 'Service' -ErrorAction SilentlyContinue; \
             if (-not $t) { 'none' } else { $i = $t | Get-ScheduledTaskInfo; \"$($t.State)|$($i.LastTaskResult)\" }",
            "",
        )
        .unwrap_or_default();
        let (state, last) = out.split_once('|').unwrap_or((&out, ""));
        // 267014 (0x41306): the task was ended, by its End or Stop.
        state == "Disabled" || (state == "Ready" && last == "267014")
    }
    fn crashed(&self) -> bool {
        ps(
            "$t = Get-ScheduledTask -TaskPath '\\6529 AI\\' -TaskName 'Service' -ErrorAction Stop; \
             $i = $t | Get-ScheduledTaskInfo -ErrorAction Stop; \
             if ($t.State -eq 'Ready' -and $i.LastTaskResult -ne 0 -and $i.LastTaskResult -ne 267014) { 'failed' }",
            "",
        )
        .is_ok_and(|s| s == "failed")
    }
    fn install_package(&self, file: &Path, version: &str, keep_stopped: bool) -> RunEnd {
        self.setup(file, keep_stopped, version)
    }
    fn go_back(&self, kept: Option<&Path>, version: &str, keep_stopped: bool) -> RunEnd {
        match kept {
            Some(k) => self.setup(k, keep_stopped, version),
            None => RunEnd::Failed("no installer of the release before".into()),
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
        let tmp = self.app.join("6529-ai.toml.back");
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
        ps("(Get-CimInstance Win32_OperatingSystem).LastBootUpTime.ToUniversalTime().ToString('o')", "")
            .unwrap_or_default()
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
