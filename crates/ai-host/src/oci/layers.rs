//! Unpacking a container image's layers into a root folder.
//!
//! Each layer is a tar, compressed with gzip or zstd or not at all. They
//! go in order, bottom first, each over the last. A file named
//! `.wh.<name>` in a layer deletes `<name>` from the layers below it, and
//! `.wh..wh..opq` in a folder deletes everything the layers below put in
//! that folder (OCI's image layout calls these whiteouts).
//!
//! The layers are untrusted, so every entry keeps the rules a checkpoint's
//! restore keeps (`workspace::restore`), and those a layer needs besides:
//! - a file, a folder, a symlink or a hard link, and nothing else: a
//!   device, a pipe or a sparse file fails the whole image;
//! - a relative path, without `..`: an absolute path fails it;
//! - no entry under a symlink, a whiteout included, since writing there
//!   would follow the link out of the root;
//! - a hard link only to a file or symlink already in the root, reached
//!   through real folders;
//! - setuid and setgid bits dropped, and no extended attributes, so no
//!   file in the image runs as its owner or carries file capabilities.
//!
//! Each layer is read twice. The first pass reads every header, checks
//! these rules and finds the whiteouts, before the layer writes anything.
//! The deletions then apply to what the layers below left, and the second
//! pass writes the layer's entries. Both passes count the bytes they
//! decompress against [`ImportLimits::max_tar_bytes`], so a small layer
//! that decompresses without end stops at that limit.

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Component, Path, PathBuf};

use super::ImportLimits;

/// How a layer's tar is compressed, from its media type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Compression {
    None,
    Gzip,
    Zstd,
}

impl Compression {
    /// The compression a layer's media type names. Foreign and
    /// non-distributable layers, whose bytes come from elsewhere than the
    /// registry, are refused.
    pub fn of(media_type: &str) -> Result<Compression, String> {
        match media_type {
            "application/vnd.oci.image.layer.v1.tar" => Ok(Compression::None),
            "application/vnd.oci.image.layer.v1.tar+gzip" | "application/vnd.docker.image.rootfs.diff.tar.gzip" => {
                Ok(Compression::Gzip)
            }
            "application/vnd.oci.image.layer.v1.tar+zstd" => Ok(Compression::Zstd),
            t if t.contains("nondistributable") || t.contains("foreign") => {
                Err(format!("its media type {t:?} is a foreign layer's, whose bytes come from elsewhere"))
            }
            t => Err(format!(
                "its media type {:?} is not a layer's that 6529 AI reads",
                t.chars().take(100).collect::<String>()
            )),
        }
    }
}

/// A layer on disk, checked against its digest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LayerFile {
    pub path: PathBuf,
    pub compression: Compression,
}

/// What the layers held: their entries, whiteouts included, and the bytes
/// of their regular files.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Unpacked {
    pub entries: u64,
    pub bytes: u64,
    /// The bytes all the layers' tars decompressed to, in one pass.
    pub tar_bytes: u64,
}

fn refuse(why: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why)
}

/// Counts what passes through and stops at `left`.
struct Budget<R> {
    inner: R,
    left: u64,
    used: u64,
    most: u64,
}

impl<R: Read> Read for Budget<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        if n as u64 > self.left {
            return Err(refuse(format!(
                "the image's layers decompress to more than {} bytes, the most this offer takes",
                self.most
            )));
        }
        self.left -= n as u64;
        self.used += n as u64;
        Ok(n)
    }
}

type ZstdFrame<R> =
    ruzstd::decoding::StreamingDecoder<io::Chain<io::Cursor<[u8; 4]>, R>, ruzstd::decoding::FrameDecoder>;

/// zstd's frames, one after another until the input ends: ruzstd's
/// decoder reads one. Skippable frames, which hold no data, are passed
/// over.
struct ZstdFrames<R: BufRead> {
    frame: Option<ZstdFrame<R>>,
}

impl<R: BufRead> ZstdFrames<R> {
    fn new(input: R) -> io::Result<ZstdFrames<R>> {
        Ok(ZstdFrames { frame: next_frame(input)? })
    }
}

/// The next data frame in `input`, or none at its end. Each frame starts
/// with a magic number, read whole here, wherever the input's buffer ends.
fn next_frame<R: BufRead>(mut input: R) -> io::Result<Option<ZstdFrame<R>>> {
    loop {
        let mut magic = [0u8; 4];
        let mut got = 0;
        while got < 4 {
            match input.read(&mut magic[got..])? {
                0 => break,
                n => got += n,
            }
        }
        if got == 0 {
            return Ok(None);
        }
        if got < 4 {
            return Err(refuse("a layer's zstd stream ends inside a frame's magic number".into()));
        }
        // A skippable frame: a magic number from 0x184D2A50 to 0x184D2A5F,
        // then its length, little-endian.
        if u32::from_le_bytes(magic) & 0xffff_fff0 == 0x184d_2a50 {
            let mut len = [0u8; 4];
            input.read_exact(&mut len)?;
            let len = u64::from(u32::from_le_bytes(len));
            if io::copy(&mut (&mut input).take(len), &mut io::sink())? != len {
                return Err(refuse("a layer's zstd stream ends inside a skippable frame".into()));
            }
            continue;
        }
        return ruzstd::decoding::StreamingDecoder::new(io::Cursor::new(magic).chain(input))
            .map(Some)
            .map_err(|e| refuse(format!("a layer's zstd stream: {e}")));
    }
}

impl<R: BufRead> Read for ZstdFrames<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            let Some(frame) = self.frame.as_mut() else { return Ok(0) };
            let n = frame.read(buf)?;
            if n > 0 || buf.is_empty() {
                return Ok(n);
            }
            let (_, input) = self.frame.take().map(|f| f.into_inner().into_inner()).expect("a frame");
            self.frame = next_frame(input)?;
        }
    }
}

/// Opens a layer's tar, decompressed and counted against `left` bytes.
fn open(layer: &LayerFile, left: u64, most: u64) -> io::Result<Budget<Box<dyn Read>>> {
    let file = BufReader::with_capacity(1 << 16, File::open(&layer.path)?);
    let inner: Box<dyn Read> = match layer.compression {
        Compression::None => Box::new(file),
        Compression::Gzip => Box::new(flate2::bufread::MultiGzDecoder::new(file)),
        Compression::Zstd => Box::new(ZstdFrames::new(file)?),
    };
    Ok(Budget { inner, left, used: 0, most })
}

/// An entry's path made relative, without `.` parts. Empty for the root.
pub(crate) fn clean(path: &Path) -> Result<PathBuf, String> {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::Normal(p) => out.push(p),
            Component::RootDir | Component::Prefix(_) => {
                return Err(format!("the layer entry {:?} has an absolute path", path.display().to_string()))
            }
            Component::ParentDir => {
                return Err(format!("the layer entry {:?} leaves the image's root with ..", path.display().to_string()))
            }
        }
    }
    Ok(out)
}

/// What an entry does to the root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Act {
    /// The root itself, `./`: nothing to write.
    Root,
    /// Deletes this path from the layers below.
    Whiteout(PathBuf),
    /// Deletes everything the layers below put in this folder.
    Opaque(PathBuf),
    /// Writes this path.
    Write(PathBuf),
}

/// The rules for one entry, from its header alone.
pub(crate) fn act(kind: tar::EntryType, path: &Path) -> Result<Option<Act>, String> {
    if kind == tar::EntryType::XGlobalHeader {
        return Ok(None);
    }
    let rel = clean(path)?;
    let name = path.display().to_string();
    let allowed = matches!(
        kind,
        tar::EntryType::Regular | tar::EntryType::Directory | tar::EntryType::Symlink | tar::EntryType::Link
    );
    if !allowed {
        let what = match kind {
            tar::EntryType::Char | tar::EntryType::Block => "a device".to_string(),
            tar::EntryType::Fifo => "a pipe".to_string(),
            tar::EntryType::GNUSparse => "a sparse file".to_string(),
            other => format!("of tar type {:?}", other.as_byte() as char),
        };
        return Err(format!(
            "the layer entry {name:?} is {what}; an image's layers hold only files, folders, symlinks and hard links"
        ));
    }
    let Some(file) = rel.file_name() else {
        return if kind == tar::EntryType::Directory {
            Ok(Some(Act::Root))
        } else {
            Err(format!("the layer entry {name:?} would replace the image's root"))
        };
    };
    let Some(file) = file.to_str() else {
        if file.to_string_lossy().starts_with(".wh.") {
            return Err(format!("the layer entry {name:?} is a whiteout whose name is not UTF-8"));
        }
        return Ok(Some(Act::Write(rel)));
    };
    let parent = rel.parent().map(Path::to_path_buf).unwrap_or_default();
    if file == ".wh..wh..opq" {
        return Ok(Some(Act::Opaque(parent)));
    }
    if file.starts_with(".wh..wh.") {
        return Err(format!("the layer entry {name:?} is a whiteout of a kind this layout doesn't have"));
    }
    if let Some(gone) = file.strip_prefix(".wh.") {
        if gone.is_empty() || gone == "." || gone == ".." || gone.contains('/') {
            return Err(format!("the layer entry {name:?} is a whiteout that names no file"));
        }
        if kind != tar::EntryType::Regular {
            return Err(format!("the layer entry {name:?} is a whiteout that is not a plain file"));
        }
        return Ok(Some(Act::Whiteout(parent.join(gone))));
    }
    Ok(Some(Act::Write(rel)))
}

/// What the first pass found in one layer.
#[derive(Default)]
struct Survey {
    whiteouts: Vec<PathBuf>,
    opaque: Vec<PathBuf>,
    entries: u64,
    bytes: u64,
}

/// What the layers below left of the limits, for the next layer's survey.
struct Left {
    /// Decompressed bytes.
    tar: u64,
    entries: u64,
    /// Regular files' bytes.
    bytes: u64,
}

/// The first pass. Every entry counts against the entries left, whiteouts
/// and opaque markers too, since the survey keeps each of those in memory,
/// and the limit holds at each header, not at the layer's end.
fn survey(layer: &LayerFile, left: &Left, limits: &ImportLimits) -> io::Result<(Survey, u64)> {
    let mut reader = open(layer, left.tar, limits.max_tar_bytes())?;
    let mut s = Survey::default();
    {
        let mut archive = tar::Archive::new(&mut reader);
        for entry in archive.entries()? {
            let entry = entry?;
            let kind = entry.header().entry_type();
            let path = entry.path()?.into_owned();
            let Some(what) = act(kind, &path).map_err(refuse)? else { continue };
            s.entries += 1;
            if s.entries > left.entries {
                return Err(refuse(format!(
                    "the image's layers hold more than {} entries, the most this offer takes",
                    limits.max_entries()
                )));
            }
            match what {
                Act::Root => {}
                Act::Whiteout(p) => s.whiteouts.push(p),
                Act::Opaque(p) => s.opaque.push(p),
                Act::Write(_) => {
                    if kind == tar::EntryType::Link {
                        let target = entry
                            .link_name()?
                            .ok_or_else(|| refuse(format!("the hard link {:?} names no file", path.display())))?;
                        if clean(&target).map_err(refuse)?.as_os_str().is_empty() {
                            return Err(refuse(format!("the hard link {:?} names the image's root", path.display())));
                        }
                    }
                    if kind == tar::EntryType::Regular {
                        s.bytes += entry.size();
                        if s.bytes > left.bytes {
                            return Err(refuse(format!(
                                "the image's layers write more than {} bytes of files, this offer's most (its \
                                 session.disk_mb)",
                                limits.max_bytes
                            )));
                        }
                    }
                }
            }
        }
    }
    // Read to the end, so bytes after the tar's end count too.
    io::copy(&mut reader, &mut io::sink())?;
    Ok((s, reader.used))
}

/// The kind of what is at `path`, without following a link.
enum Found {
    Missing,
    Dir,
    Link,
    Other,
}

fn look(path: &Path) -> io::Result<Found> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_symlink() => Ok(Found::Link),
        Ok(m) if m.is_dir() => Ok(Found::Dir),
        Ok(_) => Ok(Found::Other),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Found::Missing),
        Err(e) => Err(e),
    }
}

/// Checks that every folder above `rel` is a real folder under `root`,
/// and makes those that are missing when `make`. Returns false when one
/// is missing and `make` is off. A symlink or a file on the way fails.
fn parents(root: &Path, rel: &Path, make: bool) -> io::Result<bool> {
    let Some(parent) = rel.parent() else { return Ok(true) };
    let mut at = root.to_path_buf();
    for part in parent.components() {
        at.push(part);
        match look(&at)? {
            Found::Dir => {}
            Found::Missing if make => fs::create_dir(&at)?,
            Found::Missing => return Ok(false),
            Found::Link => {
                return Err(refuse(format!(
                    "the layer entry {:?} is under the symlink {:?}",
                    rel.display(),
                    at.strip_prefix(root).unwrap_or(&at).display()
                )))
            }
            Found::Other => {
                return Err(refuse(format!(
                    "the layer entry {:?} is under {:?}, which is not a folder",
                    rel.display(),
                    at.strip_prefix(root).unwrap_or(&at).display()
                )))
            }
        }
    }
    Ok(true)
}

/// Whether `rel` and every folder above it are real folders under `root`,
/// looked at without following a link.
fn real_folders(root: &Path, rel: &Path) -> io::Result<bool> {
    let mut at = root.to_path_buf();
    for part in rel.components() {
        at.push(part);
        if !matches!(look(&at)?, Found::Dir) {
            return Ok(false);
        }
    }
    Ok(true)
}

fn remove_any(path: &Path) -> io::Result<()> {
    match look(path)? {
        Found::Missing => Ok(()),
        Found::Dir => fs::remove_dir_all(path),
        Found::Link | Found::Other => fs::remove_file(path),
    }
}

/// Applies one layer's whiteouts to what the layers below left.
fn delete(root: &Path, s: &Survey) -> io::Result<()> {
    for dir in &s.opaque {
        // The folder's own parents must be real folders. The folder itself
        // may be a file a layer below wrote, which this layer replaces, and
        // then it has nothing to clear.
        if !parents(root, dir, false)? {
            continue;
        }
        let at = root.join(dir);
        if !matches!(look(&at)?, Found::Dir) {
            continue;
        }
        for child in fs::read_dir(&at)? {
            remove_any(&child?.path())?;
        }
    }
    for gone in &s.whiteouts {
        if parents(root, gone, false)? {
            remove_any(&root.join(gone))?;
        }
    }
    Ok(())
}

/// The second pass: writes one layer's entries.
fn write(
    layer: &LayerFile,
    root: &Path,
    owners: bool,
    left: u64,
    most: u64,
    folders: &mut Vec<(PathBuf, u64)>,
) -> io::Result<()> {
    let mut reader = open(layer, left, most)?;
    write_entries(&mut reader, root, owners, folders)?;
    io::copy(&mut reader, &mut io::sink())?;
    Ok(())
}

fn write_entries<R: Read>(
    reader: &mut R,
    root: &Path,
    owners: bool,
    folders: &mut Vec<(PathBuf, u64)>,
) -> io::Result<()> {
    let mut archive = tar::Archive::new(reader);
    archive.set_preserve_permissions(true);
    archive.set_preserve_mtime(true);
    archive.set_preserve_ownerships(owners);
    archive.set_unpack_xattrs(false);
    archive.set_overwrite(true);
    archive.set_mask(0o6000);
    for entry in archive.entries()? {
        let mut entry = entry?;
        let kind = entry.header().entry_type();
        let path = entry.path()?.into_owned();
        let Some(Act::Write(rel)) = act(kind, &path).map_err(refuse)? else { continue };
        parents(root, &rel, true)?;
        let at = root.join(&rel);
        match look(&at)? {
            Found::Dir if kind == tar::EntryType::Directory => {}
            Found::Missing => {}
            _ => remove_any(&at)?,
        }
        if kind == tar::EntryType::Link {
            let target = entry.link_name()?.map(|t| t.into_owned()).unwrap_or_default();
            let target = clean(&target).map_err(refuse)?;
            if !parents(root, &target, false)? {
                return Err(refuse(format!(
                    "the hard link {:?} names {:?}, which isn't in the image",
                    rel.display(),
                    target.display()
                )));
            }
            if matches!(look(&root.join(&target))?, Found::Missing | Found::Dir) {
                return Err(refuse(format!(
                    "the hard link {:?} names {:?}, which is no file in the image",
                    rel.display(),
                    target.display()
                )));
            }
        }
        // unpack_in checks the path again: it refuses `..` and, through the
        // canonical path of the entry's folder and of a hard link's target,
        // anything outside the root.
        if !entry.unpack_in(root)? {
            return Err(refuse(format!("the layer entry {:?} leaves the image's root", rel.display())));
        }
        if kind == tar::EntryType::Directory {
            folders.push((rel, entry.header().mtime()?));
        }
    }
    Ok(())
}

/// Unpacks `layers`, bottom first, into `root`, which must not exist yet.
/// With `owners`, files keep the owners their headers give, which needs
/// root; otherwise they belong to whoever runs this. On an error the
/// caller deletes `root`.
pub fn unpack(layers: &[LayerFile], root: &Path, owners: bool, limits: &ImportLimits) -> io::Result<Unpacked> {
    fs::create_dir(root)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(root, fs::Permissions::from_mode(0o755))?;
    }
    let most = limits.max_tar_bytes();
    let mut done = Unpacked::default();
    let mut folders = Vec::new();
    for (i, layer) in layers.iter().enumerate() {
        // Each layer gets what the layers below left of each limit.
        let left = Left {
            tar: most.saturating_sub(done.tar_bytes),
            entries: limits.max_entries().saturating_sub(done.entries),
            bytes: limits.max_bytes.saturating_sub(done.bytes),
        };
        let (s, used) =
            survey(layer, &left, limits).map_err(|e| io::Error::new(e.kind(), format!("layer {}: {e}", i + 1)))?;
        done.entries += s.entries;
        done.bytes += s.bytes;
        done.tar_bytes += used;
        delete(root, &s).map_err(|e| io::Error::new(e.kind(), format!("layer {}: {e}", i + 1)))?;
        write(layer, root, owners, left.tar, most, &mut folders)
            .map_err(|e| io::Error::new(e.kind(), format!("layer {}: {e}", i + 1)))?;
    }
    // A folder's time last, since each file made in it changes it again.
    // A folder a later layer deleted or replaced, or one under something
    // that is no longer a real folder, is skipped: setting it would follow
    // a link, or fail.
    let mut seen = BTreeSet::new();
    for (rel, mtime) in folders.into_iter().rev() {
        // A time past what the system's clock holds is left unset.
        let when = std::time::UNIX_EPOCH.checked_add(std::time::Duration::from_secs(mtime));
        if let Some(when) = when.filter(|_| seen.insert(rel.clone())) {
            if real_folders(root, &rel)? {
                crate::workspace::set_folder_mtime(&root.join(&rel), when)?;
            }
        }
    }
    Ok(done)
}
