//! One icon for each person: the icon's program holds a lock on a file in
//! the data folder while it runs, and a second copy that finds it held
//! ends. On Windows the Start menu's 6529 AI runs a second copy to open
//! the page, which then shows the icon only if none shows yet. On a Mac
//! launchd starts one copy, and the lock keeps a copy started by hand from
//! adding a second icon.

use std::fs::{File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};

/// The lock's file in the data folder.
pub const LOCK: &str = "tray.lock";

/// The data folder 6529-ai-cli reads: `AI_6529_DATA`, else the system's
/// folder for application data. ai-api's `default_data_dir` has the same
/// rule; this crate doesn't link the service's code for it.
pub fn data_dir() -> PathBuf {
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

/// Takes the lock in `dir`, trying again for up to `wait`: the file, held
/// until it is dropped, or none when another copy holds it all that time.
/// The wait covers a copy that is ending: launchd starts the icon again as
/// soon as a crashed copy exits, and on a Mac that has run into a lock the
/// crashed copy still held for a moment.
///
/// # Errors
///
/// The folder or the file can't be made or opened.
pub fn hold_within(dir: &Path, wait: std::time::Duration) -> Result<Option<File>, String> {
    let until = std::time::Instant::now() + wait;
    loop {
        match hold(dir)? {
            Some(f) => return Ok(Some(f)),
            None if std::time::Instant::now() >= until => return Ok(None),
            None => std::thread::sleep(std::time::Duration::from_millis(250)),
        }
    }
}

/// Takes the lock in `dir`: the file, held until it is dropped, or none
/// when another copy holds it.
///
/// # Errors
///
/// The folder or the file can't be made or opened.
pub fn hold(dir: &Path) -> Result<Option<File>, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("couldn't make {}: {e}", dir.display()))?;
    let path = dir.join(LOCK);
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .map_err(|e| format!("couldn't open {}: {e}", path.display()))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(e)) => Err(format!("couldn't lock {}: {e}", path.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_copy_finds_the_lock_held_until_the_first_lets_go() {
        let dir = std::env::temp_dir().join(format!("ai-tray-lock-{}", std::process::id()));
        let first = hold(&dir).unwrap();
        assert!(first.is_some());
        assert!(hold(&dir).unwrap().is_none(), "a second copy runs beside the first");
        drop(first);
        assert!(hold(&dir).unwrap().is_some(), "the lock outlived its holder");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_copy_that_starts_while_another_ends_waits_for_the_lock() {
        let dir = std::env::temp_dir().join(format!("ai-tray-lock-wait-{}", std::process::id()));
        let first = hold(&dir).unwrap().unwrap();
        let t0 = std::time::Instant::now();
        assert!(hold_within(&dir, std::time::Duration::from_millis(600)).unwrap().is_none());
        assert!(t0.elapsed() >= std::time::Duration::from_millis(600));
        let ender = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(400));
            drop(first);
        });
        assert!(hold_within(&dir, std::time::Duration::from_secs(5)).unwrap().is_some());
        ender.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_data_folder_follows_ai_6529_data() {
        // Read only: changing the environment would race the other tests.
        if let Some(d) = std::env::var_os("AI_6529_DATA").filter(|d| !d.is_empty()) {
            assert_eq!(data_dir(), PathBuf::from(d));
        } else {
            assert_eq!(data_dir().file_name().and_then(|n| n.to_str()), Some("6529-ai"));
        }
    }
}
