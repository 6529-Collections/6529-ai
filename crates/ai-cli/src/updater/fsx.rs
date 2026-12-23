//! Reading what the service wrote, with no link followed
//! (`docs/updates.md`, sections 8.2 and 8.3).
//!
//! The service runs as a user, and its data folder is that user's, so
//! anything in it may be a link or a junction placed to make the updater,
//! which runs as SYSTEM or root, read another file. Each folder from the
//! data folder down, and the file itself, is opened without following a
//! link, and refused when it is one. The folders' handles stay open, without
//! sharing deletion on Windows, until the read ends, so no folder on the
//! way can be renamed or swapped meanwhile.

use std::io::Read;
use std::path::{Component, Path};

/// Reads `rel`, a path below `base`, at most `max` bytes. `base` itself is
/// the data folder the updater was told of, and is opened the same way.
///
/// # Errors
///
/// A link or junction on the way, a file larger than `max`, or the read's
/// own error.
pub fn read(base: &Path, rel: &Path, max: u64) -> Result<Vec<u8>, String> {
    read_optional(base, rel, max)?.ok_or_else(|| format!("{} is missing", rel.display()))
}

/// Only a missing file in an open folder may supply a default.
pub(super) fn read_optional(base: &Path, rel: &Path, max: u64) -> Result<Option<Vec<u8>>, String> {
    let Some(mut f) = open(base, rel)? else { return Ok(None) };
    let mut out = Vec::new();
    (&mut f.0).take(max + 1).read_to_end(&mut out).map_err(|e| format!("couldn't read {}: {e}", rel.display()))?;
    if out.len() as u64 > max {
        return Err(format!("{} is larger than {max} bytes", rel.display()));
    }
    Ok(Some(out))
}

/// Copies `rel` below `base` to `to`, a file in the updater's own folder,
/// at most `max` bytes.
///
/// # Errors
///
/// As [`read`], and the write's.
pub fn copy(base: &Path, rel: &Path, to: &Path, max: u64) -> Result<u64, String> {
    let mut f = open(base, rel)?.ok_or_else(|| format!("{} is missing", rel.display()))?;
    let mut out = std::fs::File::create(to).map_err(|e| format!("couldn't write {}: {e}", to.display()))?;
    let n = std::io::copy(&mut (&mut f.0).take(max + 1), &mut out)
        .map_err(|e| format!("couldn't copy {}: {e}", rel.display()))?;
    if n > max {
        drop(out);
        let _ = std::fs::remove_file(to);
        return Err(format!("{} is larger than {max} bytes", rel.display()));
    }
    out.sync_all().map_err(|e| format!("couldn't write {}: {e}", to.display()))?;
    Ok(n)
}

/// An open file, with the folders above it held open.
pub struct Opened(pub std::fs::File, #[allow(dead_code)] Vec<std::fs::File>);

fn parts(rel: &Path) -> Result<Vec<&std::ffi::OsStr>, String> {
    let mut out = Vec::new();
    for c in rel.components() {
        match c {
            Component::Normal(n) => out.push(n),
            _ => return Err(format!("{} is not a plain path below the data folder", rel.display())),
        }
    }
    if out.is_empty() {
        return Err("no file named".into());
    }
    Ok(out)
}

#[cfg(windows)]
fn open(base: &Path, rel: &Path) -> Result<Option<Opened>, String> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
    // Read and write may be shared; deletion, and so a rename, may not.
    const SHARE_READ_WRITE: u32 = 0x1 | 0x2;
    let names = parts(rel)?;
    let mut held = Vec::new();
    let mut path = base.to_path_buf();
    let open_one = |p: &Path, dir: bool| -> Result<Option<std::fs::File>, String> {
        let f = match std::fs::OpenOptions::new()
            .read(true)
            .share_mode(SHARE_READ_WRITE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | if dir { FILE_FLAG_BACKUP_SEMANTICS } else { 0 })
            .open(p)
        {
            Ok(f) => f,
            Err(e) if !dir && e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("couldn't open {}: {e}", p.display())),
        };
        let attrs = f.metadata().map_err(|e| format!("couldn't read {}: {e}", p.display()))?.file_attributes();
        if attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(format!("{} is a link or a junction, which the updater doesn't follow", p.display()));
        }
        if (attrs & FILE_ATTRIBUTE_DIRECTORY != 0) != dir {
            return Err(format!("{} is not a {}", p.display(), if dir { "folder" } else { "file" }));
        }
        Ok(Some(f))
    };
    held.push(open_one(&path, true)?.ok_or("missing data folder")?);
    for (i, n) in names.iter().enumerate() {
        path.push(n);
        let last = i + 1 == names.len();
        let Some(f) = open_one(&path, !last)? else { return Ok(None) };
        if last {
            return Ok(Some(Opened(f, held)));
        }
        held.push(f);
    }
    Err("no file named".into())
}

#[cfg(unix)]
fn open(base: &Path, rel: &Path) -> Result<Option<Opened>, String> {
    use rustix::fs::{openat, Mode, OFlags, CWD};
    let names = parts(rel)?;
    let dir_flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mut dir = openat(CWD, base, dir_flags, Mode::empty())
        .map_err(|e| format!("couldn't open {} without following a link: {e}", base.display()))?;
    let mut held = Vec::new();
    for (i, n) in names.iter().enumerate() {
        let last = i + 1 == names.len();
        let flags =
            if last { OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK } else { dir_flags };
        let fd = match openat(&dir, *n, flags, Mode::empty()) {
            Ok(fd) => fd,
            Err(rustix::io::Errno::NOENT) if last => return Ok(None),
            Err(e) => return Err(format!("couldn't open {} without following a link: {e}", rel.display())),
        };
        if last {
            let f = std::fs::File::from(fd);
            let meta = f.metadata().map_err(|e| format!("couldn't read {}: {e}", rel.display()))?;
            if !meta.is_file() {
                return Err(format!("{} is not a file", rel.display()));
            }
            held.push(std::fs::File::from(dir));
            return Ok(Some(Opened(f, held)));
        }
        held.push(std::fs::File::from(std::mem::replace(&mut dir, fd)));
    }
    Err("no file named".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plain_file_reads_and_a_path_out_is_refused() {
        let base = std::env::temp_dir().join(format!("ai-fsx-{}", std::process::id()));
        std::fs::create_dir_all(base.join("update")).unwrap();
        std::fs::write(base.join("update").join("ready.json"), b"{}").unwrap();
        assert_eq!(read(&base, Path::new("update/ready.json"), 10).unwrap(), b"{}");
        assert!(read(&base, Path::new("update/ready.json"), 1).unwrap_err().contains("larger"));
        assert!(read(&base, Path::new("../x"), 10).is_err());
        assert!(read(&base, Path::new("update"), 10).is_err(), "a folder is not a file");
        let to = base.join("copy");
        assert_eq!(copy(&base, Path::new("update/ready.json"), &to, 10).unwrap(), 2);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_on_the_way_is_refused() {
        let base = std::env::temp_dir().join(format!("ai-fsx-link-{}", std::process::id()));
        std::fs::create_dir_all(&base).unwrap();
        std::fs::write(base.join("secret"), b"s").unwrap();
        std::os::unix::fs::symlink(base.join("secret"), base.join("ready.json")).unwrap();
        std::os::unix::fs::symlink(&base, base.join("update")).unwrap();
        assert!(read(&base, Path::new("ready.json"), 10).is_err());
        assert!(read(&base, Path::new("update/secret"), 10).is_err());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(windows)]
    #[test]
    fn a_junction_on_the_way_is_refused() {
        let base = std::env::temp_dir().join(format!("ai-fsx-junction-{}", std::process::id()));
        let target = base.join("elsewhere");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("ready.json"), b"{}").unwrap();
        let link = base.join("update");
        let made = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(&link)
            .arg(&target)
            .output()
            .is_ok_and(|o| o.status.success());
        if made {
            let e = read(&base, Path::new("update/ready.json"), 10).unwrap_err();
            assert!(e.contains("link or a junction"), "{e}");
        }
        assert_eq!(read(&base, Path::new("elsewhere/ready.json"), 10).unwrap(), b"{}");
        let _ = std::fs::remove_dir_all(&base);
    }
}
