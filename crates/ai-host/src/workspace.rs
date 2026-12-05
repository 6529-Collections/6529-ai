//! Workspaces: each session's persistent volume, its checkpoints and its
//! restores.
//!
//! The volume is an ext4 image the size of the disk limit. A checkpoint is
//! a tar of the files in it, named by its SHA-256 and kept on this host.
//! ai-api also adds it to IPFS when the IPFS offer runs. A restore unpacks
//! a checkpoint and builds a fresh image from it with `mkfs.ext4 -d`,
//! which needs no root, so a session can resume on either backend. The
//! unpacking keeps each file's owner, which does need root.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::runner::{HostCommand, Step};
use crate::spec::SessionSpec;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Checkpoint {
    pub sha256: String,
    pub bytes: u64,
    /// Where this host keeps it: `<checkpoints>/<sha256>.tar`.
    pub path: PathBuf,
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The SHA-256 of all that `r` gives, in hex, and how many bytes it gave.
/// sha2 0.11's hasher is no `io::Write`, so `io::copy` writes through a
/// [`HashingWriter`] that keeps nothing.
pub(crate) fn sha256_of(mut r: impl io::Read) -> io::Result<(String, u64)> {
    let mut w = HashingWriter { inner: io::sink(), hasher: Sha256::new(), bytes: 0 };
    io::copy(&mut r, &mut w)?;
    Ok((hex(&w.hasher.finalize()), w.bytes))
}

struct HashingWriter<W> {
    inner: W,
    hasher: Sha256,
    bytes: u64,
}

impl<W: Write> Write for HashingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.hasher.update(&buf[..n]);
        self.bytes += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// The largest tar a workspace of `disk_bytes` can give. Each file adds a
/// header and up to a block of padding to its bytes, and ext4 holds at
/// most one file per 16 KiB, so twice the disk and 64 MiB is more than any
/// workspace needs. A Firecracker guest writes its own checkpoint, and a
/// session with root in the guest could send more, so the host stops
/// there.
pub fn max_checkpoint_bytes(disk_bytes: u64) -> u64 {
    disk_bytes.saturating_mul(2).saturating_add(64 << 20)
}

static TMP: AtomicU64 = AtomicU64::new(0);

/// Writes a tar of everything under `dir` into `checkpoints`, named by its
/// hash. Entries go in sorted order, so the same files with the same
/// metadata give the same bytes and the same hash. Sockets, pipes and
/// devices are left out: they don't survive a move to another host.
pub fn checkpoint(dir: &Path, checkpoints: &Path) -> io::Result<Checkpoint> {
    fs::create_dir_all(checkpoints)?;
    let tmp = checkpoints.join(format!(".tmp-{}-{}.tar", std::process::id(), TMP.fetch_add(1, Ordering::Relaxed)));
    let result = write_tar(dir, &tmp);
    let (sha256, bytes) = match result {
        Ok(x) => x,
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
    };
    let path = checkpoints.join(format!("{sha256}.tar"));
    if path.exists() {
        fs::remove_file(&tmp)?;
    } else {
        fs::rename(&tmp, &path)?;
    }
    Ok(Checkpoint { sha256, bytes, path })
}

fn write_tar(dir: &Path, out: &Path) -> io::Result<(String, u64)> {
    let file = File::create(out)?;
    let writer = HashingWriter { inner: BufWriter::new(file), hasher: Sha256::new(), bytes: 0 };
    let mut writer = write_tar_to(dir, writer)?;
    writer.flush()?;
    writer.inner.into_inner().map_err(|e| e.into_error())?.sync_all()?;
    Ok((hex(&writer.hasher.finalize()), writer.bytes))
}

/// Writes the tar [`checkpoint`] keeps, of everything under `dir`, to
/// `out`, and returns `out` once the tar is finished. The guest agent in a
/// Firecracker VM writes its checkpoints with this too, so the same files
/// give the same bytes on either backend.
///
/// Each folder is followed by its contents, sorted by the bytes of their
/// names. A name is kept as the file system gives it, so a name that is
/// not UTF-8 is its own entry.
///
/// Whoever owns the files can change them while the tar is written, and
/// the sandbox helper writes a gVisor session's checkpoint as root. So on
/// Unix the walk opens `dir` once, holds a handle to each folder in it,
/// and opens each entry from its folder's handle without following a
/// symlink. What goes into the tar is the object it opened, never
/// a path joined again: a symlink goes in as a link, and a folder renamed
/// meanwhile is still read through its handle. An entry that turns into
/// something else between its look and its open fails the tar, and one
/// deleted meanwhile is left out.
pub fn write_tar_to<W: Write>(dir: &Path, out: W) -> io::Result<W> {
    walk(dir, out, &mut |_| {})
}

/// [`write_tar_to`], calling `between` with each entry's path in the tar
/// after the walk looks at the entry and before it opens it. Tests change
/// the files there.
#[cfg(unix)]
fn walk<W: Write>(dir: &Path, out: W, between: &mut dyn FnMut(&Path)) -> io::Result<W> {
    use rustix::fs::{openat, readlinkat, statat, AtFlags, FileType, Mode, OFlags, CWD};
    use std::os::unix::ffi::OsStrExt;

    let mut builder = tar::Builder::new(out);
    builder.mode(tar::HeaderMode::Complete);
    let root = openat(CWD, dir, OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC, Mode::empty())
        .map_err(|e| at(dir, e.into()))?;
    let mut stack = vec![Folder::list(root, PathBuf::new())?];
    while let Some(folder) = stack.last_mut() {
        let Some(name) = folder.names.pop() else {
            stack.pop();
            continue;
        };
        let rel = folder.rel.join(&name);
        let look = match statat(&folder.fd, name.as_os_str(), AtFlags::SYMLINK_NOFOLLOW) {
            Ok(look) => look,
            Err(rustix::io::Errno::NOENT) => continue,
            Err(e) => return Err(at(&rel, e.into())),
        };
        between(&rel);
        match FileType::from_raw_mode(look.st_mode) {
            FileType::Directory => {
                let Some(fd) = open_entry(&folder.fd, &name, &rel, OFlags::DIRECTORY, &look)? else { continue };
                let file = File::from(fd);
                let mut header = tar::Header::new_gnu();
                header.set_metadata_in_mode(&file.metadata()?, tar::HeaderMode::Complete);
                builder.append_data(&mut header, &rel, io::empty())?;
                stack.push(Folder::list(file.into(), rel)?);
            }
            FileType::RegularFile => {
                let Some(fd) = open_entry(&folder.fd, &name, &rel, OFlags::empty(), &look)? else { continue };
                builder.append_file(&rel, &mut File::from(fd))?;
            }
            FileType::Symlink => {
                let target = match readlinkat(&folder.fd, name.as_os_str(), Vec::new()) {
                    Ok(target) => target,
                    Err(rustix::io::Errno::NOENT) => continue,
                    Err(e) => return Err(changed(&rel, e.into())),
                };
                let mut header = link_header(&look)?;
                builder.append_link(&mut header, &rel, std::ffi::OsStr::from_bytes(target.as_bytes()))?;
            }
            // Sockets, pipes and devices.
            _ => {}
        }
    }
    builder.into_inner()
}

/// A folder the walk is in: its handle, its path in the tar, and the names
/// of its entries still to write, last first.
#[cfg(unix)]
struct Folder {
    fd: std::os::fd::OwnedFd,
    rel: PathBuf,
    names: Vec<std::ffi::OsString>,
}

#[cfg(unix)]
impl Folder {
    fn list(fd: std::os::fd::OwnedFd, rel: PathBuf) -> io::Result<Folder> {
        use std::os::unix::ffi::OsStrExt;
        let mut names = Vec::new();
        for entry in rustix::fs::Dir::read_from(&fd).map_err(|e| at(&rel, e.into()))? {
            let entry = entry.map_err(|e| at(&rel, e.into()))?;
            let name = entry.file_name().to_bytes();
            if name != b"." && name != b".." {
                names.push(std::ffi::OsStr::from_bytes(name).to_os_string());
            }
        }
        names.sort_by(|a, b| b.cmp(a));
        Ok(Folder { fd, rel, names })
    }
}

/// Opens the entry `name` of `folder` without following a symlink, and
/// only if it is still the object `look` saw. `None` when it is gone.
#[cfg(unix)]
fn open_entry(
    folder: &std::os::fd::OwnedFd,
    name: &std::ffi::OsStr,
    rel: &Path,
    kind: rustix::fs::OFlags,
    look: &rustix::fs::Stat,
) -> io::Result<Option<std::os::fd::OwnedFd>> {
    use rustix::fs::{fstat, openat, FileType, Mode, OFlags};
    // Without blocking on a pipe or taking a terminal, should one be put
    // in its place.
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::NOCTTY | OFlags::CLOEXEC | kind;
    let fd = match openat(folder, name, flags, Mode::empty()) {
        Ok(fd) => fd,
        Err(rustix::io::Errno::NOENT) => return Ok(None),
        Err(e) => return Err(changed(rel, e.into())),
    };
    let opened = fstat(&fd).map_err(|e| at(rel, e.into()))?;
    let same = (opened.st_dev, opened.st_ino) == (look.st_dev, look.st_ino)
        && FileType::from_raw_mode(opened.st_mode) == FileType::from_raw_mode(look.st_mode);
    if !same {
        return Err(changed(rel, io::Error::from(io::ErrorKind::InvalidData)));
    }
    Ok(Some(fd))
}

/// The header the tar crate makes from a symlink's own metadata with
/// [`tar::HeaderMode::Complete`], so a link written from its look has the
/// bytes it would have had from the tar crate's own walk.
#[cfg(unix)]
// The mode is 16 bits on macOS and 32 on Linux.
#[allow(clippy::useless_conversion)]
fn link_header(look: &rustix::fs::Stat) -> io::Result<tar::Header> {
    let mut header = tar::Header::new_gnu();
    header.set_mtime(look.st_mtime as u64);
    header.set_uid(u64::from(look.st_uid));
    header.set_gid(u64::from(look.st_gid));
    header.set_mode(u32::from(look.st_mode));
    header.set_entry_type(tar::EntryType::Symlink);
    header.set_size(0);
    header.set_device_major(0)?;
    header.set_device_minor(0)?;
    Ok(header)
}

#[cfg(unix)]
fn at(path: &Path, e: io::Error) -> io::Error {
    io::Error::new(e.kind(), format!("{}: {e}", path.display()))
}

#[cfg(unix)]
fn changed(path: &Path, e: io::Error) -> io::Error {
    io::Error::new(e.kind(), format!("{} changed while the checkpoint was written ({e})", path.display()))
}

/// [`write_tar_to`] by path, where there is no `openat`. On Windows only
/// the stand-in VM runners of the tests call it, never a privileged
/// process: a Windows host's checkpoints are written by the guest agent,
/// inside the VM.
#[cfg(not(unix))]
fn walk<W: Write>(dir: &Path, out: W, between: &mut dyn FnMut(&Path)) -> io::Result<W> {
    let mut builder = tar::Builder::new(out);
    builder.mode(tar::HeaderMode::Complete);
    builder.follow_symlinks(false);
    // Children are pushed in reverse so they pop in order.
    let children = |rel: &Path| -> io::Result<Vec<PathBuf>> {
        let mut names: Vec<std::ffi::OsString> =
            fs::read_dir(dir.join(rel))?.map(|e| e.map(|e| e.file_name())).collect::<io::Result<_>>()?;
        names.sort_by(|a, b| b.cmp(a));
        Ok(names.into_iter().map(|name| rel.join(name)).collect())
    };
    let mut stack = children(Path::new(""))?;
    while let Some(rel) = stack.pop() {
        let path = dir.join(&rel);
        let look = match fs::symlink_metadata(&path) {
            Ok(look) => look,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        between(&rel);
        if look.is_dir() {
            builder.append_path_with_name(&path, &rel)?;
            stack.extend(children(&rel)?);
        } else if look.is_file() || look.file_type().is_symlink() {
            builder.append_path_with_name(&path, &rel)?;
        }
    }
    builder.into_inner()
}

fn refuse(why: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why)
}

/// The rules every entry of a checkpoint must keep before anything is
/// unpacked. A checkpoint this host writes holds only files, folders and
/// symlinks, at relative paths, so a tar with anything else came from
/// somewhere else, and the whole tar is refused.
#[derive(Default)]
struct EntryRules {
    /// Every symlink so far. No later entry may sit under one, since
    /// writing there would follow the link out of the workspace.
    links: HashSet<PathBuf>,
}

impl EntryRules {
    /// Whether to unpack the entry: false for one that makes no file.
    fn check(&mut self, kind: tar::EntryType, path: &Path) -> io::Result<bool> {
        // A pax global header, as `git archive` writes, makes no file.
        if kind == tar::EntryType::XGlobalHeader {
            return Ok(false);
        }
        let name = path.display();
        if !(kind.is_file() || kind.is_dir() || kind.is_symlink()) {
            let what = match kind {
                tar::EntryType::Link => "a hard link".to_string(),
                tar::EntryType::Char | tar::EntryType::Block => "a device".to_string(),
                tar::EntryType::Fifo => "a pipe".to_string(),
                tar::EntryType::GNUSparse => "a sparse file".to_string(),
                other => format!("of tar type {:?}", other.as_byte() as char),
            };
            return Err(refuse(format!(
                "checkpoint entry {name:?} is {what}; a checkpoint holds only files, folders and symlinks"
            )));
        }
        let mut clean = PathBuf::new();
        for part in path.components() {
            match part {
                Component::CurDir => {}
                Component::Normal(p) => {
                    if self.links.contains(&clean) && !clean.as_os_str().is_empty() {
                        return Err(refuse(format!(
                            "checkpoint entry {name:?} is under the symlink {:?}",
                            clean.display()
                        )));
                    }
                    clean.push(p);
                }
                _ => return Err(refuse(format!("checkpoint entry {name:?} leaves the workspace"))),
            }
        }
        if kind.is_symlink() {
            self.links.insert(clean);
        }
        Ok(true)
    }
}

/// Reads every entry's header of a checkpoint and refuses it as `restore`
/// would, before anything is unpacked or any sandbox is made.
pub fn check(tar: &Path) -> io::Result<()> {
    let mut archive = tar::Archive::new(File::open(tar)?);
    let mut rules = EntryRules::default();
    for entry in archive.entries_with_seek()? {
        let entry = entry?;
        rules.check(entry.header().entry_type(), &entry.path()?)?;
    }
    Ok(())
}

/// Unpacks a checkpoint into `dir`. A checkpoint comes from inside a
/// session, or from whoever gave its CID, so it is not trusted: an entry
/// that is not a file, folder or symlink, whose path would land outside
/// `dir`, or that sits under a symlink, fails the whole restore. Setuid
/// and setgid bits are dropped, so no file in the staging folder runs as
/// its owner. With `owners`, files keep their owners, which needs root.
pub fn restore(tar: &Path, dir: &Path, owners: bool) -> io::Result<()> {
    restore_reader(BufReader::new(File::open(tar)?), dir, owners)
}

/// [`restore`] from a stream: the guest agent in a VM unpacks the tar the
/// host sends it this way. An entry that breaks a rule fails the restore
/// where it comes, so the entries before it are already unpacked; the
/// caller throws the workspace away on an error.
pub fn restore_reader<R: io::Read>(tar: R, dir: &Path, owners: bool) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let mut archive = tar::Archive::new(tar);
    archive.set_preserve_permissions(true);
    archive.set_preserve_mtime(true);
    archive.set_preserve_ownerships(owners);
    archive.set_unpack_xattrs(false);
    archive.set_overwrite(true);
    archive.set_mask(0o6000);
    let mut rules = EntryRules::default();
    // The tar crate sets the times of files alone. A folder gets its time
    // once everything is unpacked, since each file made in it changes the
    // folder's time again. Without it, a checkpoint of a restored workspace
    // that nobody changed has another hash.
    let mut folders = Vec::new();
    for entry in archive.entries()? {
        let mut entry = entry?;
        let path = entry.path()?.into_owned();
        if !rules.check(entry.header().entry_type(), &path)? {
            continue;
        }
        if !entry.unpack_in(dir)? {
            return Err(refuse(format!("checkpoint entry {:?} leaves the workspace", path.display())));
        }
        if entry.header().entry_type().is_dir() {
            folders.push((dir.join(&path), entry.header().mtime()?));
        }
    }
    for (folder, mtime) in folders {
        // A time past what the system's clock holds is left unset.
        if let Some(when) = UNIX_EPOCH.checked_add(Duration::from_secs(mtime)) {
            set_folder_mtime(&folder, when)?;
        }
    }
    Ok(())
}

/// Sets a folder's modification time, without following a symlink.
pub(crate) fn set_folder_mtime(folder: &Path, mtime: SystemTime) -> io::Result<()> {
    if !fs::symlink_metadata(folder)?.is_dir() {
        return Ok(());
    }
    // Windows opens a folder only with FILE_FLAG_BACKUP_SEMANTICS, and
    // FILE_WRITE_ATTRIBUTES is all that setting a time needs.
    #[cfg(windows)]
    let file = {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_WRITE_ATTRIBUTES: u32 = 0x0100;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        fs::OpenOptions::new()
            .access_mode(FILE_WRITE_ATTRIBUTES)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(folder)?
    };
    // Not through a symlink put there since the look above.
    #[cfg(unix)]
    let file = {
        use rustix::fs::{open, Mode, OFlags};
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        File::from(open(folder, flags, Mode::empty())?)
    };
    #[cfg(not(any(unix, windows)))]
    let file = File::open(folder)?;
    file.set_times(fs::FileTimes::new().set_modified(mtime))
}

/// The steps that make a session's workspace image, empty or from a
/// checkpoint. An empty one needs no root. A restore keeps each file's
/// owner, since `mkfs.ext4 -d` copies owners into the image and the guest's
/// user must still own its files; setting owners needs root.
pub fn image_steps(spec: &SessionSpec, image: &str, staging: &str, restore_from: Option<&str>) -> Vec<Step> {
    let owner = format!("root_owner={}:{}", spec.process.uid, spec.process.gid);
    let mut mkfs = vec!["-q", "-F", "-m", "0", "-L", "workspace", "-E", owner.as_str()];
    let mut steps = vec![Step::SparseFile { path: image.to_string(), bytes: spec.limits.disk_bytes }];
    if let Some(tar) = restore_from {
        steps.push(Step::RemoveDir { path: staging.to_string() });
        steps.push(Step::MkDir { path: staging.to_string() });
        steps.push(Step::Untar { tar: tar.to_string(), dir: staging.to_string(), owners: true });
        mkfs.extend(["-d", staging]);
    }
    mkfs.push(image);
    steps.push(Step::run(HostCommand::new("mkfs.ext4", mkfs)));
    if restore_from.is_some() {
        steps.push(Step::RemoveDir { path: staging.to_string() });
    }
    steps
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ai-host-ws-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn fill(dir: &Path) {
        fs::create_dir_all(dir.join("src/deep")).unwrap();
        fs::write(dir.join("README"), "hello").unwrap();
        fs::write(dir.join("src/main.rs"), "fn main() {}").unwrap();
        fs::write(dir.join("src/deep/data.bin"), vec![7u8; 100_000]).unwrap();
        fs::create_dir_all(dir.join("empty")).unwrap();
        fs::write(dir.join(format!("{}.txt", "n".repeat(120))), "long name").unwrap();
    }

    #[test]
    fn checkpoint_and_restore_round_trip() {
        let root = temp_dir("roundtrip");
        let ws = root.join("ws");
        fill(&ws);
        // Folders from long before the restore, so one that came back with
        // the time of the restore gives another checkpoint every time.
        let then = UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        for folder in ["src/deep", "src", "empty"] {
            set_folder_mtime(&ws.join(folder), then).unwrap();
            assert_eq!(fs::metadata(ws.join(folder)).unwrap().modified().unwrap(), then);
        }
        let cp = checkpoint(&ws, &root.join("checkpoints")).unwrap();
        assert_eq!(cp.path, root.join("checkpoints").join(format!("{}.tar", cp.sha256)));
        assert_eq!(cp.bytes, fs::metadata(&cp.path).unwrap().len());
        let data = fs::read(&cp.path).unwrap();
        assert_eq!(hex(&Sha256::digest(&data)), cp.sha256);

        let back = root.join("back");
        restore(&cp.path, &back, false).unwrap();
        assert_eq!(fs::read_to_string(back.join("README")).unwrap(), "hello");
        assert_eq!(fs::read(back.join("src/deep/data.bin")).unwrap(), vec![7u8; 100_000]);
        assert!(back.join("empty").is_dir());
        assert!(back.join(format!("{}.txt", "n".repeat(120))).exists());
        for folder in ["src/deep", "src", "empty"] {
            assert_eq!(fs::metadata(back.join(folder)).unwrap().modified().unwrap(), then, "{folder}");
        }

        // The same files give the same checkpoint, so a second one is the
        // same file under the same name.
        let again = checkpoint(&back, &root.join("checkpoints")).unwrap();
        assert_eq!(again.sha256, cp.sha256);

        // From a stream, as the guest agent unpacks it, the same files.
        let streamed = root.join("streamed");
        restore_reader(&data[..], &streamed, false).unwrap();
        assert_eq!(checkpoint(&streamed, &root.join("checkpoints")).unwrap().sha256, cp.sha256);
    }

    #[test]
    fn a_checkpoint_s_hash_is_the_known_answer() {
        for (input, want) in crate::fixtures::sha256_answers() {
            let mut w = HashingWriter { inner: io::sink(), hasher: Sha256::new(), bytes: 0 };
            io::copy(&mut &input[..], &mut w).unwrap();
            assert_eq!((hex(&w.hasher.finalize()), w.bytes), (want.to_string(), input.len() as u64));
            assert_eq!(sha256_of(&input[..]).unwrap(), (want.to_string(), input.len() as u64));
        }
    }

    #[test]
    fn a_tar_written_elsewhere_is_the_checkpoint_byte_for_byte() {
        let root = temp_dir("elsewhere");
        let ws = root.join("ws");
        fill(&ws);
        let cp = checkpoint(&ws, &root.join("cp")).unwrap();
        let streamed = write_tar_to(&ws, Vec::new()).unwrap();
        assert_eq!(streamed, fs::read(&cp.path).unwrap());
    }

    /// The walk before checkpoints read through handles: the tar crate
    /// reading each path itself. Names here are all UTF-8.
    fn walk_by_path(dir: &Path) -> Vec<u8> {
        let mut builder = tar::Builder::new(Vec::new());
        builder.mode(tar::HeaderMode::Complete);
        builder.follow_symlinks(false);
        let children = |rel: &Path| -> Vec<PathBuf> {
            let mut names: Vec<String> =
                fs::read_dir(dir.join(rel)).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
            names.sort_by(|a, b| b.cmp(a));
            names.into_iter().map(|n| rel.join(n)).collect()
        };
        let mut stack = children(Path::new(""));
        while let Some(rel) = stack.pop() {
            let kind = fs::symlink_metadata(dir.join(&rel)).unwrap().file_type();
            builder.append_path_with_name(dir.join(&rel), &rel).unwrap();
            if kind.is_dir() {
                stack.extend(children(&rel));
            }
        }
        builder.into_inner().unwrap()
    }

    #[test]
    fn an_ordinary_workspace_gives_the_bytes_the_tar_crate_gave() {
        let root = temp_dir("same-bytes");
        let ws = root.join("ws");
        fill(&ws);
        fs::create_dir_all(ws.join("d".repeat(110)).join("inner")).unwrap();
        fs::write(ws.join("d".repeat(110)).join("inner").join("f"), "deep").unwrap();
        // Making a symlink needs a privilege on Windows.
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("src/main.rs", ws.join("link")).unwrap();
            std::os::unix::fs::symlink("t".repeat(150), ws.join("long-target")).unwrap();
            std::os::unix::fs::symlink("/nowhere", ws.join("src/dangling")).unwrap();
        }
        // A checkpoint's hash names it on IPFS and in records, so the same
        // files must still give the same bytes.
        assert_eq!(write_tar_to(&ws, Vec::new()).unwrap(), walk_by_path(&ws));
    }

    /// An entry of a tar: its path's bytes, its type, its link target and
    /// its contents.
    #[cfg(unix)]
    type Entry = (Vec<u8>, tar::EntryType, Vec<u8>, Vec<u8>);

    #[cfg(unix)]
    fn entries_of(tar: &[u8]) -> Vec<Entry> {
        let mut ar = tar::Archive::new(tar);
        ar.entries()
            .unwrap()
            .map(|e| {
                let mut e = e.unwrap();
                let path = e.path_bytes().into_owned();
                let link = e.link_name_bytes().map(|l| l.into_owned()).unwrap_or_default();
                let kind = e.header().entry_type();
                let mut data = Vec::new();
                io::Read::read_to_end(&mut e, &mut data).unwrap();
                (path, kind, link, data)
            })
            .collect()
    }

    /// A workspace in `root/ws`, and beside it a folder the session must
    /// never read, holding `secret.txt`.
    #[cfg(unix)]
    fn workspace_beside_a_secret(root: &Path) -> (PathBuf, PathBuf) {
        let ws = root.join("ws");
        let outside = root.join("outside");
        fs::create_dir_all(&ws).unwrap();
        fs::create_dir_all(outside.join("b")).unwrap();
        fs::write(outside.join("secret.txt"), "host data").unwrap();
        fs::write(outside.join("b").join("secret.txt"), "host data").unwrap();
        (ws, outside)
    }

    #[cfg(unix)]
    fn holds_the_secret(tar: &[u8]) -> bool {
        entries_of(tar).iter().any(|(path, _, _, data)| path.ends_with(b"secret.txt") || data == b"host data")
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_name_that_is_not_utf8_is_its_own_entry_beside_its_lossy_twin() {
        use std::os::unix::ffi::OsStrExt;
        let root = temp_dir("not-utf8");
        let (ws, outside) = workspace_beside_a_secret(&root);
        // A folder named with the byte 0xff, and a symlink named with
        // U+FFFD, which is what that name becomes when read lossily.
        let folder = ws.join(std::ffi::OsStr::from_bytes(b"d\xff"));
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("own.txt"), "mine").unwrap();
        std::os::unix::fs::symlink(&outside, ws.join("d\u{FFFD}")).unwrap();

        let tar = write_tar_to(&ws, Vec::new()).unwrap();
        assert!(!holds_the_secret(&tar), "nothing is read through the symlink");
        let got: Vec<(Vec<u8>, tar::EntryType)> = entries_of(&tar).into_iter().map(|(p, k, _, _)| (p, k)).collect();
        assert_eq!(
            got,
            [
                (b"d\xef\xbf\xbd".to_vec(), tar::EntryType::Symlink),
                (b"d\xff".to_vec(), tar::EntryType::Directory),
                (b"d\xff/own.txt".to_vec(), tar::EntryType::Regular),
            ]
        );

        // And it comes back under its own name.
        let back = root.join("back");
        restore_reader(&tar[..], &back, false).unwrap();
        let name = back.join(std::ffi::OsStr::from_bytes(b"d\xff"));
        assert_eq!(fs::read_to_string(name.join("own.txt")).unwrap(), "mine");
        assert!(fs::symlink_metadata(back.join("d\u{FFFD}")).unwrap().file_type().is_symlink());
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_swapped_for_a_symlink_after_its_listing_goes_in_as_the_link() {
        let root = temp_dir("swap-listed");
        let (ws, outside) = workspace_beside_a_secret(&root);
        fs::write(ws.join("a.txt"), "first").unwrap();
        fs::create_dir_all(ws.join("sub")).unwrap();
        fs::write(ws.join("sub").join("own.txt"), "mine").unwrap();
        // The folder was listed with "sub" a folder; it is a link by the
        // time the walk gets to it.
        let tar = walk(&ws, Vec::new(), &mut |rel| {
            if rel == Path::new("a.txt") {
                fs::rename(ws.join("sub"), root.join("sub-moved")).unwrap();
                std::os::unix::fs::symlink(&outside, ws.join("sub")).unwrap();
            }
        })
        .unwrap();
        assert!(!holds_the_secret(&tar), "nothing is read through the symlink");
        let sub = entries_of(&tar).into_iter().find(|(p, ..)| p == b"sub").unwrap();
        assert_eq!((sub.1, sub.2), (tar::EntryType::Symlink, outside.as_os_str().as_encoded_bytes().to_vec()));
    }

    #[cfg(unix)]
    #[test]
    fn an_entry_swapped_between_its_look_and_its_open_fails_the_tar() {
        let root = temp_dir("swap-opened");
        let (ws, outside) = workspace_beside_a_secret(&root);
        for (name, folder) in [("sub", true), ("file.txt", false)] {
            if folder {
                fs::create_dir_all(ws.join(name)).unwrap();
            } else {
                fs::write(ws.join(name), "mine").unwrap();
            }
            let target = if folder { outside.clone() } else { outside.join("secret.txt") };
            let got = walk(&ws, Vec::new(), &mut |rel| {
                if rel == Path::new(name) {
                    let gone = root.join(format!("{name}-moved"));
                    fs::rename(ws.join(name), gone).unwrap();
                    std::os::unix::fs::symlink(&target, ws.join(name)).unwrap();
                }
            });
            let err = got.unwrap_err().to_string();
            assert!(err.contains("changed while the checkpoint was written"), "{name}: {err}");
            fs::remove_file(ws.join(name)).unwrap();
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_renamed_during_the_walk_is_read_through_its_handle() {
        let root = temp_dir("renamed");
        let (ws, outside) = workspace_beside_a_secret(&root);
        fs::create_dir_all(ws.join("a").join("b")).unwrap();
        fs::write(ws.join("a").join("b").join("own.txt"), "mine").unwrap();
        // Inside "a", "a" itself moves away and a link to a folder with the
        // same inner names takes its place.
        let tar = walk(&ws, Vec::new(), &mut |rel| {
            if rel == Path::new("a/b") {
                fs::rename(ws.join("a"), ws.join("a-moved")).unwrap();
                std::os::unix::fs::symlink(&outside, ws.join("a")).unwrap();
            }
        })
        .unwrap();
        assert!(!holds_the_secret(&tar));
        let got: Vec<(Vec<u8>, Vec<u8>)> = entries_of(&tar).into_iter().map(|(p, _, _, d)| (p, d)).collect();
        assert_eq!(
            got,
            [(b"a".to_vec(), vec![]), (b"a/b".to_vec(), vec![]), (b"a/b/own.txt".to_vec(), b"mine".to_vec())]
        );
    }

    #[test]
    fn entries_come_in_sorted_order() {
        let root = temp_dir("order");
        let ws = root.join("ws");
        fill(&ws);
        let cp = checkpoint(&ws, &root.join("cp")).unwrap();
        let mut ar = tar::Archive::new(File::open(&cp.path).unwrap());
        let names: Vec<String> =
            ar.entries().unwrap().map(|e| e.unwrap().path().unwrap().to_string_lossy().replace('\\', "/")).collect();
        let long = format!("{}.txt", "n".repeat(120));
        assert_eq!(
            names,
            ["README", "empty", &long, "src", "src/deep", "src/deep/data.bin", "src/main.rs"]
                .map(|s| s.to_string())
                .to_vec()
        );
    }

    #[test]
    fn a_checkpoint_that_escapes_is_refused() {
        let root = temp_dir("escape");
        let evil = root.join("evil.tar");
        {
            let mut b = tar::Builder::new(File::create(&evil).unwrap());
            let mut h = tar::Header::new_gnu();
            let data = b"owned";
            h.set_size(data.len() as u64);
            h.set_entry_type(tar::EntryType::Regular);
            h.set_mode(0o644);
            // `set_path` refuses "..", so write the name bytes directly.
            h.as_gnu_mut().unwrap().name[..12].copy_from_slice(b"../outside!!");
            h.set_cksum();
            b.append(&h, &data[..]).unwrap();
            b.finish().unwrap();
        }
        let err = restore(&evil, &root.join("ws"), false).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(!root.join("outside!!").exists());
        assert_eq!(check(&evil).unwrap_err().kind(), io::ErrorKind::InvalidData);
    }

    /// A tar of `entries`, each a type, a name written as given, and for a
    /// link its target.
    fn tar_of(path: &Path, entries: &[(tar::EntryType, &str, &str)]) {
        let mut b = tar::Builder::new(File::create(path).unwrap());
        for (kind, name, target) in entries {
            let mut h = tar::Header::new_gnu();
            let data: &[u8] = if kind.is_file() { b"data" } else { b"" };
            h.set_size(data.len() as u64);
            h.set_entry_type(*kind);
            h.set_mode(if kind.is_dir() { 0o755 } else { 0o644 });
            h.as_gnu_mut().unwrap().name[..name.len()].copy_from_slice(name.as_bytes());
            if !target.is_empty() {
                h.set_link_name(target).unwrap();
            }
            h.set_cksum();
            b.append(&h, data).unwrap();
        }
        b.finish().unwrap();
    }

    /// Appends a GNU header of `kind` named `name`, then `data`, as given:
    /// the builder adds no long name or pax header of its own.
    fn append_raw<W: io::Write>(b: &mut tar::Builder<W>, kind: tar::EntryType, name: &str, data: &[u8]) {
        let mut h = tar::Header::new_gnu();
        h.set_size(data.len() as u64);
        h.set_entry_type(kind);
        h.set_mode(0o644);
        h.as_gnu_mut().unwrap().name[..name.len()].copy_from_slice(name.as_bytes());
        h.set_cksum();
        b.append(&h, data).unwrap();
    }

    /// One pax record, `LEN key=value\n`, where LEN counts the whole record
    /// with its own digits.
    fn pax_record(key: &str, value: &str) -> String {
        let rest = key.len() + value.len() + 3;
        let mut len = rest + 1;
        while len != rest + len.to_string().len() {
            len = rest + len.to_string().len();
        }
        format!("{len} {key}={value}\n")
    }

    #[test]
    fn pax_headers_describe_the_file_after_them() {
        let root = temp_dir("pax");
        // A workspace can hold a tar of its own; it stays one file.
        let inner = {
            let mut b = tar::Builder::new(Vec::new());
            append_raw(&mut b, tar::EntryType::Regular, "inner.txt", b"inside");
            b.into_inner().unwrap()
        };
        let long = format!("{}.tar", "p".repeat(120));
        // A pax header with the file's size, then a GNU long name, then the
        // file: the pax keys belong to the file, after both headers. Then a
        // pax header that names the file after it.
        let tar = {
            let mut b = tar::Builder::new(Vec::new());
            let size = pax_record("size", &inner.len().to_string());
            append_raw(&mut b, tar::EntryType::XHeader, "PaxHeader", size.as_bytes());
            append_raw(&mut b, tar::EntryType::GNULongName, "././@LongLink", format!("{long}\0").as_bytes());
            append_raw(&mut b, tar::EntryType::Regular, "placeholder", &inner);
            let path = pax_record("path", "from-pax.txt");
            append_raw(&mut b, tar::EntryType::XHeader, "PaxHeader", path.as_bytes());
            append_raw(&mut b, tar::EntryType::Regular, "short", b"second");
            append_raw(&mut b, tar::EntryType::Regular, "last.txt", b"last");
            b.into_inner().unwrap()
        };
        let path = root.join("pax.tar");
        fs::write(&path, &tar).unwrap();
        check(&path).unwrap();

        let mut want = vec![
            (long.clone(), inner.clone()),
            ("from-pax.txt".to_string(), b"second".to_vec()),
            ("last.txt".to_string(), b"last".to_vec()),
        ];
        want.sort();
        let files = root.join("from-file");
        restore(&path, &files, false).unwrap();
        let stream = root.join("from-stream");
        restore_reader(&tar[..], &stream, false).unwrap();
        for back in [files, stream] {
            let mut got: Vec<(String, Vec<u8>)> = fs::read_dir(&back)
                .unwrap()
                .map(|e| {
                    let e = e.unwrap();
                    (e.file_name().into_string().unwrap(), fs::read(e.path()).unwrap())
                })
                .collect();
            got.sort();
            assert_eq!(got, want, "{}", back.display());
        }
    }

    #[test]
    fn entries_that_are_not_files_folders_or_symlinks_are_refused() {
        use tar::EntryType as E;
        let root = temp_dir("kinds");
        for (kind, name, words) in [
            (E::Link, "hard", "is a hard link"),
            (E::Char, "tty", "is a device"),
            (E::Block, "sda", "is a device"),
            (E::Fifo, "pipe", "is a pipe"),
        ] {
            let tar = root.join(format!("{name}.tar"));
            tar_of(&tar, &[(E::Regular, "ok.txt", ""), (kind, name, "ok.txt")]);
            let err = check(&tar).unwrap_err();
            assert!(err.to_string().contains(words), "{err}");
            let ws = root.join(format!("ws-{name}"));
            assert!(restore(&tar, &ws, false).unwrap_err().to_string().contains(words));
            assert!(!ws.join(name).exists());
        }
    }

    #[test]
    fn an_absolute_path_or_a_path_under_a_symlink_is_refused() {
        use tar::EntryType as E;
        let root = temp_dir("paths");
        let outside = root.join("outside");
        fs::create_dir_all(&outside).unwrap();

        let abs = root.join("abs.tar");
        tar_of(&abs, &[(E::Regular, "/etc/passwd", "")]);
        assert!(check(&abs).unwrap_err().to_string().contains("leaves the workspace"));
        assert!(restore(&abs, &root.join("ws-abs"), false).is_err());

        // A link out of the workspace, then a file written through it.
        let through = root.join("through.tar");
        tar_of(&through, &[(E::Symlink, "out", "../outside"), (E::Regular, "out/owned", "")]);
        let err = check(&through).unwrap_err();
        assert!(err.to_string().contains("under the symlink"), "{err}");
        assert!(restore(&through, &root.join("ws-through"), false).is_err());
        assert!(!outside.join("owned").exists());

        // A symlink alone is kept as a link, whatever it points at, and
        // "./" before a name is fine.
        let fine = root.join("fine.tar");
        tar_of(&fine, &[(E::Symlink, "out", "../outside"), (E::Regular, "./a.txt", "")]);
        check(&fine).unwrap();
        // Making a symlink needs a privilege on Windows.
        if cfg!(unix) {
            restore(&fine, &root.join("ws-fine"), false).unwrap();
            assert_eq!(fs::read(root.join("ws-fine").join("a.txt")).unwrap(), b"data");
        }
    }

    #[cfg(unix)]
    #[test]
    fn setuid_and_setgid_bits_are_dropped() {
        use std::os::unix::fs::PermissionsExt;
        let root = temp_dir("setuid");
        let tar = root.join("suid.tar");
        {
            let mut b = tar::Builder::new(File::create(&tar).unwrap());
            let mut h = tar::Header::new_gnu();
            h.set_path("tool").unwrap();
            h.set_size(4);
            h.set_entry_type(tar::EntryType::Regular);
            h.set_mode(0o6755);
            h.set_cksum();
            b.append(&h, &b"data"[..]).unwrap();
            b.finish().unwrap();
        }
        restore(&tar, &root.join("ws"), false).unwrap();
        let mode = fs::metadata(root.join("ws").join("tool")).unwrap().permissions().mode();
        assert_eq!(mode & 0o7777, 0o755);
    }

    #[test]
    fn image_steps_restore_through_a_staging_folder() {
        let spec: SessionSpec = crate::fixtures::spec();
        let steps = image_steps(&spec, "/s/workspace.ext4", "/s/staging", Some("/cp/abc.tar"));
        assert_eq!(
            crate::runner::to_shell(&steps),
            "#!/bin/sh\nset -e\n\
             truncate -s 2147483648 /s/workspace.ext4\n\
             rm -rf /s/staging\n\
             mkdir -p /s/staging\n\
             tar -xf /cp/abc.tar -C /s/staging\n\
             mkfs.ext4 -q -F -m 0 -L workspace -E root_owner=1000:1000 -d /s/staging /s/workspace.ext4\n\
             rm -rf /s/staging\n"
        );
    }
}
