//! The release check's files in the data folder (`docs/updates.md`,
//! sections 4.3 and 7.1). Each file is written to a temporary file beside
//! it, flushed, and renamed over the old one, so a crash leaves the old
//! file or the new one, whole.

use std::io::Write;
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

/// `update/` in the data folder.
pub fn dir(data: &Path) -> PathBuf {
    data.join("update")
}

/// The held list.
pub fn envelope_path(data: &Path) -> PathBuf {
    dir(data).join("releases.envelope")
}

/// The page's switches, beside the other choices the page keeps.
pub fn settings_path(data: &Path) -> PathBuf {
    data.join("update.json")
}

/// Defaults apply only when the person has never saved a choice.
pub(super) fn read_settings(data: &Path) -> Result<ai_releases::records::Settings, &'static str> {
    use ai_releases::records::{Settings, SETTINGS_ERROR, SETTINGS_LIMIT};
    let path = settings_path(data);
    let meta = match std::fs::symlink_metadata(&path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && data.is_dir() => return Ok(Settings::default()),
        Err(_) => return Err(SETTINGS_ERROR),
    };
    if !meta.is_file() || meta.len() > SETTINGS_LIMIT {
        return Err(SETTINGS_ERROR);
    }
    let bytes = std::fs::read(path).map_err(|_| SETTINGS_ERROR)?;
    if bytes.len() as u64 > SETTINGS_LIMIT {
        return Err(SETTINGS_ERROR);
    }
    serde_json::from_slice(&bytes).map_err(|_| SETTINGS_ERROR)
}

/// The automatic download's wait, kept on disk.
pub fn auto_path(data: &Path) -> PathBuf {
    dir(data).join("auto.json")
}

/// What the page closed, and the release that ran last.
pub fn seen_path(data: &Path) -> PathBuf {
    dir(data).join("seen.json")
}

/// The file the updater installs, once downloaded and checked.
pub fn ready_path(data: &Path) -> PathBuf {
    dir(data).join("ready.json")
}

/// Downloads and their parts.
pub fn download_dir(data: &Path) -> PathBuf {
    dir(data).join("download")
}

/// The running release's own file, for going back.
pub fn way_back_dir(data: &Path) -> PathBuf {
    dir(data).join("way-back")
}

/// When the running release's own file is downloaded, for going back.
pub fn way_back_plan_path(data: &Path) -> PathBuf {
    dir(data).join("way-back-plan.json")
}

/// Checked notes, `VERSION.md`.
pub fn notes_dir(data: &Path) -> PathBuf {
    dir(data).join("notes")
}

/// Update now's mark for the Linux updater's path unit.
pub fn now_mark(data: &Path) -> PathBuf {
    dir(data).join("now")
}

/// Writes `bytes` to `path` in one step: a temporary file beside it,
/// flushed to disk, then renamed over it.
///
/// # Errors
///
/// The write's, as the operating system gives it.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension(format!("{}.new", path.extension().and_then(|e| e.to_str()).unwrap_or("tmp")));
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// Writes a record as JSON in one step.
///
/// # Errors
///
/// As [`write_atomic`].
pub fn write_json<T: Serialize>(path: &Path, value: &T) -> std::io::Result<()> {
    let mut bytes = serde_json::to_vec_pretty(value).map_err(std::io::Error::other)?;
    bytes.push(b'\n');
    write_atomic(path, &bytes)
}

/// Reads a JSON record of at most 64 KiB; `None` when it is missing,
/// larger or not the record.
pub fn read_json<T: DeserializeOwned>(path: &Path) -> Option<T> {
    let meta = std::fs::metadata(path).ok()?;
    if meta.len() > 64 * 1024 {
        return None;
    }
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// `auto.json`: the automatic download's random time, kept so a restart
/// keeps it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutoRecord {
    /// The release the time is for.
    pub version: String,
    /// The SHA-256 of the file the failures below are of.
    #[serde(default)]
    pub sha256: String,
    /// When the service first held a list offering it, Unix seconds.
    pub first_seen: u64,
    /// When the download starts, Unix seconds.
    pub download_at: u64,
    /// Failed attempts in a row.
    #[serde(default)]
    pub failures: u32,
    /// The next try after a failure, Unix seconds.
    #[serde(default)]
    pub retry_at: u64,
    /// The download failed for good, and why: a file that didn't match
    /// twice.
    #[serde(default)]
    pub failed: Option<String>,
}

/// `way-back-plan.json`: the random time the running release's own file is
/// downloaded at, drawn when a list held first named it the newest.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WayBackPlan {
    /// The running release.
    pub version: String,
    /// Its file's SHA-256, as that list names it.
    pub sha256: String,
    /// When the download starts, Unix seconds.
    pub at: u64,
}

/// `seen.json`: what the page closed, and the release that ran last.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeenRecord {
    /// The updater's result closed, by its time.
    #[serde(default)]
    pub result_at: u64,
    /// The release that ran when the service last started.
    #[serde(default)]
    pub ran: Option<String>,
    /// What's new still to show, for this release.
    #[serde(default)]
    pub whats_new: Option<String>,
}

/// `download/partial.json`: which file the part on disk is of.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Partial {
    pub version: String,
    pub name: String,
    pub size: u64,
    pub sha256: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_write_replaces_the_file_whole() {
        let dir = std::env::temp_dir().join(format!("ai-update-store-{}", std::process::id()));
        let p = dir.join("update").join("auto.json");
        write_json(&p, &AutoRecord { version: "v".into(), ..Default::default() }).unwrap();
        let back: AutoRecord = read_json(&p).unwrap();
        assert_eq!(back.version, "v");
        write_atomic(&p, b"not json").unwrap();
        assert_eq!(read_json::<AutoRecord>(&p), None);
        assert!(!p.with_extension("json.new").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
