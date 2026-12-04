//! How local programs find the service and check it is the real one (spec
//! 2.1): `run/api.json` with the URL and the owner token, the port kept in
//! `ui/port.json`, and the identity answer.

use std::fmt;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;

/// The local API's version, in `run/api.json`.
pub const API_VERSION: u32 = 1;
/// Spec 2.1: drawn from this range, below Windows' dynamic ports; the
/// validator draws from 20,000 to 39,999.
pub const PORT_RANGE: std::ops::RangeInclusive<u16> = 40_000..=49_151;
const IDENTITY_LABEL: &[u8] = b"6529-ai identity v1";

/// The contents of `run/api.json`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiInfo {
    pub url: String,
    pub token: String,
    pub pid: u32,
    pub api: u32,
}

impl fmt::Debug for ApiInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ApiInfo")
            .field("url", &self.url)
            .field("token", &"[redacted]")
            .field("pid", &self.pid)
            .field("api", &self.api)
            .finish()
    }
}

/// A new owner token: 32 random bytes in base32, new each run.
pub fn new_owner_token() -> String {
    ai_store::random_base32(32)
}

pub fn api_info_path(data_dir: &Path) -> PathBuf {
    data_dir.join("run").join("api.json")
}

/// Writes `run/api.json` so only its owner can read it, replacing any old one
/// in one step so a reader never sees half a file.
pub fn write_api_info(data_dir: &Path, info: &ApiInfo) -> io::Result<PathBuf> {
    let run = data_dir.join("run");
    create_private_dir(&run)?;
    let path = api_info_path(data_dir);
    let tmp = run.join("api.json.tmp");
    // A leftover temporary file keeps its old mode; start fresh.
    let _ = std::fs::remove_file(&tmp);
    {
        let mut f = private_file(&tmp)?;
        f.write_all(&serde_json::to_vec_pretty(info).map_err(io::Error::other)?)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, &path)?;
    Ok(path)
}

pub fn read_api_info(data_dir: &Path) -> io::Result<ApiInfo> {
    let path = api_info_path(data_dir);
    let text = std::fs::read(&path)
        .map_err(|e| io::Error::new(e.kind(), format!("cannot read {}: {e}; is 6529-ai running?", path.display())))?;
    serde_json::from_slice(&text).map_err(|e| io::Error::other(format!("{} is damaged: {e}", path.display())))
}

/// Removes `run/api.json` if this process wrote it.
pub fn remove_api_info(data_dir: &Path) {
    if read_api_info(data_dir).is_ok_and(|i| i.pid == std::process::id()) {
        let _ = std::fs::remove_file(api_info_path(data_dir));
    }
}

#[cfg(unix)]
fn create_private_dir(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
}

#[cfg(not(unix))]
fn create_private_dir(dir: &Path) -> io::Result<()> {
    std::fs::create_dir_all(dir)
}

#[cfg(unix)]
fn private_file(path: &Path) -> io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)
}

// On Windows the file takes the data folder's ACL. The service makes that
// folder readable by its own user, SYSTEM and Administrators at each start
// (`make_data_folder_private`); a file of its own ACL would need
// SetNamedSecurityInfoW, which takes unsafe code.
#[cfg(not(unix))]
fn private_file(path: &Path) -> io::Result<std::fs::File> {
    std::fs::OpenOptions::new().write(true).create_new(true).open(path)
}

#[derive(Serialize, Deserialize)]
struct PortFile {
    port: u16,
}

/// The local port: drawn once from 40,000 to 49,151 and kept in
/// `ui/port.json`, so bookmarks and clients keep working across restarts.
pub fn local_port(data_dir: &Path) -> io::Result<u16> {
    let path = data_dir.join("ui").join("port.json");
    if let Ok(text) = std::fs::read(&path) {
        if let Ok(p) = serde_json::from_slice::<PortFile>(&text) {
            if PORT_RANGE.contains(&p.port) {
                return Ok(p.port);
            }
        }
    }
    let span = u32::from(PORT_RANGE.end() - PORT_RANGE.start()) + 1;
    let port = (0..64)
        .map(|_| {
            let r = ai_store::random_bytes(4);
            let n = u32::from_le_bytes([r[0], r[1], r[2], r[3]]) % span;
            PORT_RANGE.start() + n as u16
        })
        .find(|&p| std::net::TcpListener::bind(("127.0.0.1", p)).is_ok())
        .ok_or_else(|| io::Error::other("no free port between 40000 and 49151"))?;
    std::fs::create_dir_all(data_dir.join("ui"))?;
    std::fs::write(&path, serde_json::to_vec(&PortFile { port }).map_err(io::Error::other)?)?;
    Ok(port)
}

/// Makes the data folder `dir` readable by the user this program runs as,
/// SYSTEM and the Administrators group only, on Windows. A file there takes
/// its folder's permissions, and a folder outside the user's profile, such
/// as one under `C:\ProgramData` or on another drive, lets every user of
/// the machine read it: the serving key, the owner token and the secrets
/// with it. The folder stops inheriting its parent's permissions, and what
/// it holds takes its new ones. It runs `whoami` and `icacls`, since
/// setting an ACL through the Windows API would need unsafe code. On other
/// systems it does nothing: each secret file there is 0600 already.
///
/// # Errors
///
/// `whoami` or `icacls` failed, as on a file system without ACLs.
pub fn make_data_folder_private(dir: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        windows_private(dir)
    }
    #[cfg(not(windows))]
    {
        let _ = dir;
        Ok(())
    }
}

#[cfg(windows)]
fn windows_private(dir: &Path) -> io::Result<()> {
    use std::process::Command;
    let fail = |what: &str, out: &std::process::Output| {
        io::Error::other(format!(
            "{what} failed ({}): {}",
            out.status,
            String::from_utf8_lossy(&out.stderr).trim().chars().take(300).collect::<String>()
        ))
    };
    // The SID, not the name: names are localized, and a domain's can clash
    // with a local one's.
    let out = Command::new("whoami").args(["/user", "/fo", "csv", "/nh"]).output()?;
    if !out.status.success() {
        return Err(fail("whoami /user", &out));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let sid = text
        .trim()
        .rsplit(',')
        .next()
        .map(|s| s.trim().trim_matches('"').to_string())
        .filter(|s| s.starts_with("S-1-") && s.bytes().all(|b| b.is_ascii_digit() || b == b'-' || b == b'S'))
        .ok_or_else(|| io::Error::other(format!("whoami gave no SID: {}", text.trim())))?;
    std::fs::create_dir_all(dir)?;
    let full = |who: &str| format!("*{who}:(OI)(CI)F");
    let out = Command::new("icacls")
        .arg(dir)
        .args(["/inheritance:r", "/grant:r"])
        // The user, SYSTEM and the Administrators group.
        .args([full(&sid), full("S-1-5-18"), full("S-1-5-32-544")])
        // Users, Everyone and Authenticated Users, in case the folder holds
        // an entry of its own for one of them.
        .args(["/remove:g", "*S-1-5-32-545", "*S-1-1-0", "*S-1-5-11", "/q"])
        .output()?;
    if !out.status.success() {
        return Err(fail("icacls", &out));
    }
    Ok(())
}

/// The data folder when none is given: `AI_6529_DATA`, else the platform's
/// per-user application data folder.
pub fn default_data_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("AI_6529_DATA").filter(|d| !d.is_empty()) {
        return PathBuf::from(d);
    }
    let env = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    let base = if cfg!(windows) {
        env("LOCALAPPDATA").or_else(|| env("APPDATA"))
    } else if cfg!(target_os = "macos") {
        env("HOME").map(|h| h.join("Library").join("Application Support"))
    } else {
        env("XDG_DATA_HOME").or_else(|| env("HOME").map(|h| h.join(".local").join("share")))
    };
    base.map(|b| b.join("6529-ai")).unwrap_or_else(|| PathBuf::from("6529-ai-data"))
}

pub fn hmac_sha256(key: &[u8], data: &[&[u8]]) -> [u8; 32] {
    let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(key).expect("HMAC takes a key of any length");
    for d in data {
        mac.update(d);
    }
    mac.finalize().into_bytes().into()
}

/// Spec 2.1: HMAC-SHA256 keyed with the owner token over
/// "6529-ai identity v1" || 0x00 || challenge, in hex. A client that gets a
/// different answer is talking to an impostor and sends nothing.
pub fn identity_hmac(token: &str, challenge: &[u8; 32]) -> String {
    ai_models::hex(&hmac_sha256(token.as_bytes(), &[IDENTITY_LABEL, &[0], challenge]))
}

/// 64 hex digits into 32 bytes.
pub fn parse_challenge(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, pair) in s.as_bytes().chunks(2).enumerate() {
        let hi = (pair[0] as char).to_digit(16)?;
        let lo = (pair[1] as char).to_digit(16)?;
        out[i] = (hi * 16 + lo) as u8;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ai-api-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn hmac_matches_rfc_4231_case_2() {
        let mac = hmac_sha256(b"Jefe", &[b"what do ya want ", b"for nothing?"]);
        assert_eq!(ai_models::hex(&mac), "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843");
    }

    #[test]
    fn identity_covers_label_separator_and_challenge() {
        let challenge = [7u8; 32];
        let mut data = b"6529-ai identity v1".to_vec();
        data.push(0);
        data.extend_from_slice(&challenge);
        let want = ai_models::hex(&hmac_sha256(b"tok", &[&data]));
        assert_eq!(identity_hmac("tok", &challenge), want);
        assert_ne!(identity_hmac("other", &challenge), want);
    }

    #[test]
    fn challenges_are_64_hex_digits() {
        let hex = "00ff".repeat(16);
        assert_eq!(parse_challenge(&hex).unwrap()[1], 0xff);
        assert!(parse_challenge("00").is_none());
        assert!(parse_challenge(&"zz".repeat(32)).is_none());
    }

    #[test]
    fn owner_tokens_are_52_base32_characters() {
        let t = new_owner_token();
        assert_eq!(t.len(), 52);
        assert_ne!(t, new_owner_token());
    }

    #[test]
    fn api_json_round_trips_and_is_private() {
        let dir = temp("info");
        let info = ApiInfo { url: "http://127.0.0.1:40001".into(), token: "t".into(), pid: std::process::id(), api: 1 };
        let path = write_api_info(&dir, &info).unwrap();
        assert_eq!(read_api_info(&dir).unwrap(), info);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        write_api_info(&dir, &info).unwrap();
        assert!(!format!("{info:?}").contains("\"t\""));
        remove_api_info(&dir);
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_port_is_drawn_once_and_kept() {
        let dir = temp("port");
        let p = local_port(&dir).unwrap();
        assert!(PORT_RANGE.contains(&p));
        assert_eq!(local_port(&dir).unwrap(), p);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What `icacls` lists on `path`. It names accounts in the system's
    /// language, so the checks below hold on an English Windows.
    #[cfg(windows)]
    fn acl(path: &Path) -> String {
        let out = std::process::Command::new("icacls").arg(path).output().unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    #[cfg(windows)]
    #[test]
    fn a_data_folder_others_could_read_becomes_the_users_alone() {
        let dir = temp("acl");
        std::fs::create_dir_all(&dir).unwrap();
        // As a folder under C:\ProgramData or on another drive is: every
        // user of the machine may read what it holds.
        let out = std::process::Command::new("icacls").arg(&dir).args(["/grant", "*S-1-5-32-545:(OI)(CI)R"]).output();
        assert!(out.unwrap().status.success());
        let info = ApiInfo { url: "http://127.0.0.1:40001".into(), token: "t".into(), pid: 1, api: 1 };
        let token = write_api_info(&dir, &info).unwrap();
        assert!(acl(&token).contains("BUILTIN\\Users"), "the test starts where Users read the token: {}", acl(&token));

        make_data_folder_private(&dir).unwrap();
        for p in [dir.clone(), token.clone()] {
            let a = acl(&p);
            assert!(!a.contains("BUILTIN\\Users") && !a.contains("S-1-5-32-545"), "{a}");
            assert!(!a.contains("Everyone") && !a.contains("Authenticated Users"), "{a}");
        }
        // The user still reads it, and a file written later takes the same.
        assert_eq!(read_api_info(&dir).unwrap(), info);
        let later = dir.join("keys").join("serving.key");
        ai_keys::files::write_private(&later, b"secret").unwrap();
        assert!(!acl(&later).contains("BUILTIN\\Users"), "{}", acl(&later));
        make_data_folder_private(&dir).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
