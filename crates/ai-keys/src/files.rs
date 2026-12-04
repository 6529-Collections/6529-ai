//! Files only their owner reads: the serving key, the sign-in link and the
//! account's drafts and authorizations.
//!
//! Copied from the 6529 validator (Apache-2.0) and changed for 6529 AI.
//! `crates/ai-keys/copied.tsv` names the source file and commit, and what
//! changed.

use std::io::Write;
use std::path::{Path, PathBuf};

/// Writes `bytes` to `path` through a temporary file, 0600 on Unix (the
/// data folder's permissions on Windows).
pub fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = path.parent().map(PathBuf::from).unwrap_or_default();
    create_private_dir(&dir)?;
    let tmp = temporary(path, &dir);
    {
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// Writes `bytes` to `path` as [`write_private`] does, but never over a
/// file already there: Ok(false) then, and the file is left as it was. The
/// whole file appears at once, through a hard link, so a reader never sees
/// half of it.
pub fn write_private_new(path: &Path, bytes: &[u8]) -> std::io::Result<bool> {
    let dir = path.parent().map(PathBuf::from).unwrap_or_default();
    create_private_dir(&dir)?;
    let tmp = temporary(path, &dir);
    let _ = std::fs::remove_file(&tmp);
    {
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    let linked = std::fs::hard_link(&tmp, path);
    let _ = std::fs::remove_file(&tmp);
    match linked {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(e),
    }
}

/// A temporary name beside `path` that no other process uses.
fn temporary(path: &Path, dir: &Path) -> PathBuf {
    dir.join(format!(".{}.{}.tmp", path.file_name().and_then(|n| n.to_str()).unwrap_or("f"), std::process::id()))
}

/// Makes `dir`, 0700 on Unix.
pub fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(dir)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ai-keys-files-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn the_file_is_the_users_alone() {
        let dir = temp("private");
        let f = dir.join("run").join("login-url");
        write_private(&f, b"http://127.0.0.1:27183/login?token=ab\n").unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap().trim(), "http://127.0.0.1:27183/login?token=ab");
        write_private(&f, b"second\n").unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "second\n", "a later write replaces it");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&f).unwrap().permissions().mode() & 0o777, 0o600);
            assert_eq!(std::fs::metadata(dir.join("run")).unwrap().permissions().mode() & 0o777, 0o700);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_new_file_never_replaces_one_already_there() {
        let dir = temp("new");
        let f = dir.join("keys").join("serving.key");
        assert!(write_private_new(&f, b"first").unwrap());
        assert!(!write_private_new(&f, b"second").unwrap());
        assert_eq!(std::fs::read(&f).unwrap(), b"first");
        let left: Vec<_> = std::fs::read_dir(dir.join("keys")).unwrap().flatten().collect();
        assert_eq!(left.len(), 1, "no temporary file stays behind");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&f).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
