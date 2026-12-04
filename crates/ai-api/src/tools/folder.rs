//! A folder the person picks for a chat: the model lists and reads the
//! files in it, and writes and deletes them once the page has the
//! person's yes.
//!
//! Every path the model gives is relative to the folder. A path that is
//! absolute, holds `..`, a drive, a `:` or a device name such as `CON` is
//! refused before the disk is touched. The path is then resolved with its
//! links, and refused unless it stays in the folder, and out of the data
//! folder.
//!
//! A write goes to a new file under a random name, made without following
//! a link, then renamed over the target. On Linux and macOS it goes
//! through the target's folder opened once, whose real path is checked
//! again. The limit: another program on this computer that swaps a folder
//! for a link between the check and a read, a deletion, or a write on
//! Windows can lead it out.

use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::quote;

/// The most entries one listing gives.
pub const MAX_ENTRIES: usize = 500;
/// The most bytes of a file read; a longer file is read up to it.
pub const MAX_READ_BYTES: usize = 1 << 20;
/// The most characters of a file's text in one answer.
pub const PART_CHARS: usize = 12_000;
/// The most bytes one write carries.
pub const MAX_WRITE_BYTES: usize = 1 << 20;
/// The most folders the person may pick.
pub const MAX_FOLDERS: usize = 64;

/// A folder the person picked, as `tools.json` keeps it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct PickedFolder {
    pub id: String,
    /// The folder as the person gave it, made absolute and resolved.
    pub path: String,
    pub added_at: u64,
    /// The folder's identity when it was picked ([`folder_identity`]). A
    /// folder that takes its path later, through a rename or a link in its
    /// parent, isn't the one picked, and the tools refuse it until the
    /// person picks the folder again. A pick an earlier release kept has
    /// none until the service reads it at its start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(skip))]
    pub identity: Option<String>,
}

/// Why a folder call failed.
#[derive(Debug, PartialEq, Eq)]
pub enum FolderError {
    /// The request itself is wrong; the disk wasn't touched.
    Invalid(String),
    /// The path leads out of the folder, or into the data folder.
    Outside(String),
    NotFound(String),
    /// The disk refused: permissions, a full disk, a file in use.
    Failed(String),
}

/// `POST /ai/v1/tools/folders`.
#[derive(Debug, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PickFolderBody {
    pub path: String,
    /// Make the folder when it is missing: only inside the place for
    /// chats' folders.
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    pub create: Option<bool>,
}

/// `POST /ai/v1/tools/folder/list`, `.../read`, `.../peek` and
/// `.../delete`: the folder by its ID, and a path in it.
#[derive(Debug, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FolderPathBody {
    pub folder: String,
    /// Relative to the folder; the folder itself when left out.
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    pub path: Option<String>,
    /// Where in a file's text to start reading, in characters.
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    pub start: Option<u64>,
}

/// `POST /ai/v1/tools/folder/write`.
#[derive(Debug, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FolderWriteBody {
    pub folder: String,
    pub path: String,
    pub content: String,
}

/// One entry of a listing.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct FolderEntry {
    pub name: String,
    /// `file`, `folder` or `link`.
    pub kind: &'static str,
    pub bytes: u64,
}

/// A listing, a file's text, a write or a delete, with what the model
/// gets.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct FolderReply {
    /// The path, relative to the folder, with `/` between its parts.
    pub path: String,
    /// The listing's entries, for a listing.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub entries: Option<Vec<FolderEntry>>,
    /// This part of the file's text, for a read.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub text: Option<String>,
    /// For a read with more text: where the next part starts.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub next_start: Option<u64>,
    /// The file's size in bytes, before a write or delete or as read.
    pub bytes: u64,
    /// For a write: whether the file is new.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub created: Option<bool>,
    pub for_model: String,
}

/// `POST /ai/v1/tools/folder/peek`: a file whole, for the page to show a
/// change before the person allows it. The model never gets it.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct PeekReply {
    pub path: String,
    pub exists: bool,
    /// The file's text, up to 1 MiB, or null for a file that isn't text.
    pub text: Option<String>,
    pub bytes: u64,
}

/// Checks a path the model gave and splits it into plain names. Empty for
/// the folder itself, when `root_ok`.
pub fn parts(path: &str, root_ok: bool) -> Result<Vec<String>, FolderError> {
    let invalid = |why: &str| Err(FolderError::Invalid(format!("the path {path:?} {why}")));
    if path.len() > 1024 {
        return invalid("is over 1,024 characters");
    }
    if path.contains('\0') {
        return invalid("holds a NUL character");
    }
    let trimmed = path.trim();
    if trimmed.starts_with('/') || trimmed.starts_with('\\') || Path::new(trimmed).is_absolute() {
        return invalid("is absolute; give it relative to the chat's folder, such as notes/todo.txt");
    }
    let mut out = Vec::new();
    for name in trimmed.split(['/', '\\']) {
        match name {
            "" | "." => continue,
            ".." => return invalid("leads out of the chat's folder with .."),
            _ => {}
        }
        if name.contains(':') {
            return invalid("holds a ':', which names a drive or a stream on Windows");
        }
        if name.chars().any(char::is_control) {
            return invalid("holds a control character");
        }
        let stem = name.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
        let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
            || ((stem.starts_with("COM") || stem.starts_with("LPT"))
                && stem.len() == 4
                && stem.as_bytes()[3].is_ascii_digit());
        if device {
            return invalid("names a device on Windows");
        }
        out.push(name.to_string());
    }
    if out.is_empty() && !root_ok {
        return invalid("names no file");
    }
    // Belt and braces: whatever split above missed, Path must agree.
    let joined: PathBuf = out.iter().collect();
    if joined.components().any(|c| !matches!(c, Component::Normal(_))) {
        return invalid("isn't a plain path inside the chat's folder");
    }
    Ok(out)
}

/// The picked folder's resolved root, while it is the folder that was
/// picked: one with another identity in its place is refused.
pub fn root_of(folder: &PickedFolder) -> Result<PathBuf, FolderError> {
    let root = std::fs::canonicalize(&folder.path).map_err(|e| {
        FolderError::NotFound(format!("the chat's folder {} can't be opened: {e}; pick it again", folder.path))
    })?;
    if let Some(picked) = &folder.identity {
        if folder_identity(&root).as_ref() != Some(picked) {
            return Err(FolderError::Outside(format!(
                "{} isn't the folder picked for this chat any more: another folder took its place, or it moved; \
                 pick it again",
                folder.path
            )));
        }
    }
    Ok(root)
}

/// What tells a folder from another that takes its path later: the device
/// and the inode on Unix, the volume's serial number and the file index on
/// Windows. None where they can't be read.
pub fn folder_identity(dir: &Path) -> Option<String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let m = std::fs::metadata(dir).ok()?;
        Some(format!("{}:{}", m.dev(), m.ino()))
    }
    #[cfg(windows)]
    {
        let handle = winapi_util::Handle::from_path_any(dir).ok()?;
        let info = winapi_util::file::information(&handle).ok()?;
        Some(format!("{:x}:{:x}", info.volume_serial_number(), info.file_index()))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = dir;
        None
    }
}

/// Whether `p` is `dir` or inside it, once both are resolved.
fn within(p: &Path, dir: &Path) -> bool {
    p.starts_with(dir)
}

/// Where `names` leads in `root`, with links resolved. The target must
/// exist unless `missing_ok`; then the deepest part that exists is
/// resolved, and the rest is joined to it. Refused when it leads out of
/// `root`, or into `data`, the data folder.
pub fn resolve(root: &Path, names: &[String], data: Option<&Path>, missing_ok: bool) -> Result<PathBuf, FolderError> {
    let shown = names.join("/");
    let outside = || {
        FolderError::Outside(format!(
            "{shown} leads out of the chat's folder, through a link; the tools reach only the folder"
        ))
    };
    let mut existing = root.to_path_buf();
    let mut rest: Vec<&String> = Vec::new();
    for (i, n) in names.iter().enumerate() {
        let next = existing.join(n);
        match std::fs::symlink_metadata(&next) {
            Ok(_) => existing = next,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                rest = names[i..].iter().collect();
                break;
            }
            Err(e) => return Err(FolderError::Failed(format!("cannot read {shown}: {e}"))),
        }
    }
    if !rest.is_empty() && !missing_ok {
        return Err(FolderError::NotFound(format!("{shown} isn't in the chat's folder")));
    }
    let resolved = std::fs::canonicalize(&existing).map_err(|e| match e.kind() {
        // A link whose target is missing.
        std::io::ErrorKind::NotFound => FolderError::NotFound(format!("{shown} is a link to nothing")),
        _ => FolderError::Failed(format!("cannot read {shown}: {e}")),
    })?;
    if !within(&resolved, root) {
        return Err(outside());
    }
    let mut target = resolved;
    for n in rest {
        target.push(n);
    }
    if let Some(data) = data.and_then(|d| std::fs::canonicalize(d).ok()) {
        if within(&target, &data) || (within(&data, &target) && target != root) {
            return Err(FolderError::Outside(format!(
                "{shown} is in 6529 AI's data folder, which holds its keys; the tools never reach it"
            )));
        }
    }
    Ok(target)
}

/// The folder's name and the path, for the source line the model reads.
fn source(folder: &PickedFolder, shown: &str) -> String {
    let name = Path::new(&folder.path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if shown.is_empty() {
        format!("the chat's folder {name}")
    } else {
        format!("{shown} in the chat's folder {name}")
    }
}

/// The entries of a folder in the chat's folder.
pub fn list(folder: &PickedFolder, path: &str, data: Option<&Path>) -> Result<FolderReply, FolderError> {
    let root = root_of(folder)?;
    let names = parts(path, true)?;
    let dir = resolve(&root, &names, data, false)?;
    let shown = names.join("/");
    let read = std::fs::read_dir(&dir).map_err(|e| FolderError::Failed(format!("cannot list {shown}: {e}")))?;
    let mut entries = Vec::new();
    let mut more = false;
    let data_dir = data.and_then(|d| std::fs::canonicalize(d).ok());
    for e in read.flatten() {
        if entries.len() >= MAX_ENTRIES {
            more = true;
            break;
        }
        let name = e.file_name().to_string_lossy().into_owned();
        if data_dir.as_deref().is_some_and(|d| e.path().canonicalize().is_ok_and(|p| p == d)) {
            continue;
        }
        let Ok(meta) = std::fs::symlink_metadata(e.path()) else { continue };
        let kind = if meta.file_type().is_symlink() {
            "link"
        } else if meta.is_dir() {
            "folder"
        } else {
            "file"
        };
        entries.push(FolderEntry { name, kind, bytes: if meta.is_file() { meta.len() } else { 0 } });
    }
    entries.sort_by(|a, b| (a.kind != "folder").cmp(&(b.kind != "folder")).then_with(|| a.name.cmp(&b.name)));
    let mut text = String::new();
    for e in &entries {
        match e.kind {
            "folder" => text.push_str(&format!("{}/\n", e.name)),
            "link" => text.push_str(&format!("{} (link)\n", e.name)),
            _ => text.push_str(&format!("{} ({} bytes)\n", e.name, e.bytes)),
        }
    }
    if entries.is_empty() {
        text.push_str("(empty)\n");
    }
    if more {
        text.push_str(&format!("... and more: the listing stops at {MAX_ENTRIES} entries.\n"));
    }
    let for_model = quote::for_model("list_files", &source(folder, &shown), text.trim_end());
    Ok(FolderReply {
        path: shown,
        entries: Some(entries),
        text: None,
        next_start: None,
        bytes: 0,
        created: None,
        for_model,
    })
}

/// A file's bytes, up to `limit`, and its size.
fn read_capped(path: &Path, limit: usize) -> Result<(Vec<u8>, u64), std::io::Error> {
    use std::io::Read;
    let f = std::fs::File::open(path)?;
    let size = f.metadata()?.len();
    let mut bytes = Vec::new();
    f.take(limit as u64).read_to_end(&mut bytes)?;
    Ok((bytes, size))
}

/// Text, when the bytes read as UTF-8 with no NUL.
fn as_text(bytes: &[u8], cut: bool) -> Option<String> {
    if bytes.contains(&0) {
        return None;
    }
    match std::str::from_utf8(bytes) {
        Ok(s) => Some(s.to_string()),
        // A cut can split a character at the end.
        Err(e) if cut && bytes.len() - e.valid_up_to() < 4 => {
            Some(String::from_utf8_lossy(&bytes[..e.valid_up_to()]).into_owned())
        }
        Err(_) => None,
    }
}

/// A file's text, from `start`.
pub fn read(folder: &PickedFolder, path: &str, start: u64, data: Option<&Path>) -> Result<FolderReply, FolderError> {
    let root = root_of(folder)?;
    let names = parts(path, false)?;
    let file = resolve(&root, &names, data, false)?;
    let shown = names.join("/");
    if file.is_dir() {
        return Err(FolderError::Invalid(format!("{shown} is a folder; list it with list_files")));
    }
    let (bytes, size) =
        read_capped(&file, MAX_READ_BYTES).map_err(|e| FolderError::Failed(format!("cannot read {shown}: {e}")))?;
    let cut = size > MAX_READ_BYTES as u64;
    let text = as_text(&bytes, cut).ok_or_else(|| {
        FolderError::Invalid(format!("{shown} isn't text ({size} bytes); read_file reads UTF-8 text"))
    })?;
    let total = text.chars().count() as u64;
    let start = start.min(total);
    let part: String = text.chars().skip(start as usize).take(PART_CHARS).collect();
    let end = start + part.chars().count() as u64;
    let next_start = (end < total).then_some(end);
    let mut quoted = String::new();
    if start > 0 || next_start.is_some() {
        quoted.push_str(&format!("Characters {start} to {end} of {total}.\n"));
    }
    if cut {
        quoted.push_str(&format!("The file is {size} bytes; only its first 1 MiB was read.\n"));
    }
    if !quoted.is_empty() {
        quoted.push('\n');
    }
    quoted.push_str(if part.is_empty() { "(The file is empty.)" } else { &part });
    let mut for_model = quote::for_model("read_file", &source(folder, &shown), &quoted);
    if let Some(n) = next_start {
        for_model.push_str(&format!("\nThe file goes on: call read_file with start {n} for the next part."));
    }
    Ok(FolderReply { path: shown, entries: None, text: Some(part), next_start, bytes: size, created: None, for_model })
}

/// A file whole, for the page's view of a change.
pub fn peek(folder: &PickedFolder, path: &str, data: Option<&Path>) -> Result<PeekReply, FolderError> {
    let root = root_of(folder)?;
    let names = parts(path, false)?;
    let shown = names.join("/");
    let file = resolve(&root, &names, data, true)?;
    if !file.exists() {
        return Ok(PeekReply { path: shown, exists: false, text: None, bytes: 0 });
    }
    if file.is_dir() {
        return Err(FolderError::Invalid(format!("{shown} is a folder")));
    }
    let (bytes, size) =
        read_capped(&file, MAX_READ_BYTES).map_err(|e| FolderError::Failed(format!("cannot read {shown}: {e}")))?;
    Ok(PeekReply { path: shown, exists: true, text: as_text(&bytes, size > MAX_READ_BYTES as u64), bytes: size })
}

/// Writes a text file, making the folders it needs inside the chat's
/// folder. The page has asked the person first.
pub fn write(
    folder: &PickedFolder,
    path: &str,
    content: &str,
    data: Option<&Path>,
) -> Result<FolderReply, FolderError> {
    if content.len() > MAX_WRITE_BYTES {
        return Err(FolderError::Invalid(format!(
            "the content is {} bytes; write_file writes at most 1 MiB",
            content.len()
        )));
    }
    let root = root_of(folder)?;
    let names = parts(path, false)?;
    let shown = names.join("/");
    let target = resolve(&root, &names, data, true)?;
    if target.is_dir() {
        return Err(FolderError::Invalid(format!("{shown} is a folder")));
    }
    let created = !target.exists();
    let before = std::fs::metadata(&target).map(|m| m.len()).unwrap_or(0);
    let parent = target.parent().ok_or_else(|| FolderError::Invalid(format!("{shown} has no folder")))?;
    std::fs::create_dir_all(parent)
        .map_err(|e| FolderError::Failed(format!("cannot make the folder for {shown}: {e}")))?;
    // The parent made above must still be inside the folder.
    let made =
        std::fs::canonicalize(parent).map_err(|e| FolderError::Failed(format!("cannot read {shown}'s folder: {e}")))?;
    if !within(&made, &root) {
        return Err(FolderError::Outside(format!("{shown} leads out of the chat's folder")));
    }
    let name = target.file_name().ok_or_else(|| FolderError::Invalid(format!("{shown} names no file")))?;
    let data = data.and_then(|d| std::fs::canonicalize(d).ok());
    match write_new(&root, &made, data.as_deref(), name, content.as_bytes()) {
        Ok(()) => {}
        Err(WriteFailed::Outside) => {
            return Err(FolderError::Outside(format!("{shown} leads out of the chat's folder")));
        }
        Err(WriteFailed::Io(e)) => return Err(FolderError::Failed(format!("cannot write {shown}: {e}"))),
    }
    share_dirs(&root, &made);
    let what = if created { "made" } else { "replaced" };
    let for_model = format!("write_file {what} {shown} in the chat's folder: {} bytes.", content.len());
    Ok(FolderReply {
        path: shown,
        entries: None,
        text: None,
        next_start: None,
        bytes: before,
        created: Some(created),
        for_model,
    })
}

/// Deletes a file. The page has asked the person first.
pub fn delete(folder: &PickedFolder, path: &str, data: Option<&Path>) -> Result<FolderReply, FolderError> {
    let root = root_of(folder)?;
    let names = parts(path, false)?;
    let shown = names.join("/");
    let target = resolve(&root, &names, data, false)?;
    // A link goes, not what it points to.
    let link = root.join(names.iter().collect::<PathBuf>());
    let is_link = std::fs::symlink_metadata(&link).is_ok_and(|m| m.file_type().is_symlink());
    if !is_link && target.is_dir() {
        return Err(FolderError::Invalid(format!("{shown} is a folder; delete_file deletes files")));
    }
    let bytes = std::fs::metadata(&target).map(|m| m.len()).unwrap_or(0);
    std::fs::remove_file(if is_link { &link } else { &target })
        .map_err(|e| FolderError::Failed(format!("cannot delete {shown}: {e}")))?;
    let for_model = format!("delete_file deleted {shown} from the chat's folder.");
    Ok(FolderReply { path: shown, entries: None, text: None, next_start: None, bytes, created: None, for_model })
}

/// Why [`write_new`] wrote nothing.
#[derive(Debug)]
enum WriteFailed {
    /// The folder, once opened, is outside the chat's folder or in the
    /// data folder.
    Outside,
    Io(std::io::Error),
}

impl From<std::io::Error> for WriteFailed {
    fn from(e: std::io::Error) -> Self {
        WriteFailed::Io(e)
    }
}

/// A name for the file a write goes to before it takes the target's
/// name: random, so no one can know it ahead.
fn temp_name() -> String {
    let random: String = ai_store::random_bytes(16).iter().map(|b| format!("{b:02x}")).collect();
    format!(".6529-ai-write-{random}.tmp")
}

/// Writes `bytes` to `name` in `dir`, a folder in `root`: to a new file
/// under a random name, made with create_new and without following a link,
/// then renamed over `name`. `data` is the data folder, resolved.
///
/// On Linux and macOS `dir` is opened once, without following a link, and
/// the real path of what opened is checked to be in `root` and out of
/// `data`. The file is made, written and renamed through that handle. In a
/// shared folder the file gets mode 0660 on its own handle, before it has
/// its name, so the people in the group can change what the service wrote.
#[cfg(unix)]
fn write_new(
    root: &Path,
    dir: &Path,
    data: Option<&Path>,
    name: &std::ffi::OsStr,
    bytes: &[u8],
) -> Result<(), WriteFailed> {
    use rustix::fs::{AtFlags, Mode, OFlags};

    let folder = open_dir(dir)?;
    let real = real_path(&folder, dir)?;
    let target = real.join(name);
    if !within(&real, root) || data.is_some_and(|d| within(&target, d)) {
        return Err(WriteFailed::Outside);
    }
    let tmp = temp_name();
    let made = rustix::fs::openat(
        &folder,
        tmp.as_str(),
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::from_raw_mode(0o666),
    )
    .map_err(std::io::Error::from)?;
    let written = fill_and_rename(std::fs::File::from(made), bytes, shared(root), || {
        rustix::fs::renameat(&folder, tmp.as_str(), &folder, name).map_err(std::io::Error::from)
    });
    if written.is_err() {
        let _ = rustix::fs::unlinkat(&folder, tmp.as_str(), AtFlags::empty());
    }
    written.map_err(WriteFailed::Io)
}

/// As on Unix, by path: a new file under a random name, made with
/// create_new and opening a reparse point itself rather than what it
/// points to, then renamed over `name`.
#[cfg(windows)]
fn write_new(
    root: &Path,
    dir: &Path,
    data: Option<&Path>,
    name: &std::ffi::OsStr,
    bytes: &[u8],
) -> Result<(), WriteFailed> {
    use std::os::windows::fs::OpenOptionsExt;

    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    if !within(dir, root) || data.is_some_and(|d| within(&dir.join(name), d)) {
        return Err(WriteFailed::Outside);
    }
    let tmp = dir.join(temp_name());
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&tmp)?;
    let written = fill_and_rename(file, bytes, false, || std::fs::rename(&tmp, dir.join(name)));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written.map_err(WriteFailed::Io)
}

/// Writes `bytes` to the new `file`, gives it mode 0660 when `shared`,
/// syncs and closes it, then gives it its name with `rename`.
fn fill_and_rename(
    mut file: std::fs::File,
    bytes: &[u8],
    shared: bool,
    rename: impl FnOnce() -> std::io::Result<()>,
) -> std::io::Result<()> {
    use std::io::Write as _;
    file.write_all(bytes)?;
    if shared {
        share_file(&file)?;
    }
    file.sync_all()?;
    drop(file);
    rename()
}

/// Mode 0660 on an open file, for a shared folder.
#[cfg(unix)]
fn share_file(file: &std::fs::File) -> std::io::Result<()> {
    rustix::fs::fchmod(file, rustix::fs::Mode::from_raw_mode(0o660)).map_err(std::io::Error::from)
}

#[cfg(not(unix))]
fn share_file(_: &std::fs::File) -> std::io::Result<()> {
    Ok(())
}

/// `dir` opened as a folder, without following a link in its last part.
#[cfg(unix)]
fn open_dir(dir: &Path) -> std::io::Result<std::os::fd::OwnedFd> {
    use rustix::fs::{Mode, OFlags};
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    rustix::fs::open(dir, flags, Mode::empty()).map_err(std::io::Error::from)
}

/// Where the folder `fd` is, as the system names it now, whatever links
/// led to it. `opened` is the path it was opened by.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn real_path(fd: &std::os::fd::OwnedFd, _opened: &Path) -> std::io::Result<PathBuf> {
    use std::os::fd::AsRawFd;
    std::fs::read_link(format!("/proc/self/fd/{}", fd.as_raw_fd()))
}

#[cfg(target_vendor = "apple")]
fn real_path(fd: &std::os::fd::OwnedFd, _opened: &Path) -> std::io::Result<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let path = rustix::fs::getpath(fd)?;
    Ok(PathBuf::from(std::ffi::OsStr::from_bytes(path.as_bytes())))
}

/// Elsewhere the folder's real path can't be read, so nothing is written.
#[cfg(all(unix, not(any(target_os = "linux", target_os = "android", target_vendor = "apple"))))]
fn real_path(_fd: &std::os::fd::OwnedFd, _opened: &Path) -> std::io::Result<PathBuf> {
    Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "this system can't tell where an open folder is"))
}

/// Whether `root` is shared: its group may write, and it is setgid, as
/// the place for chats' folders on Linux is.
#[cfg(unix)]
fn shared(root: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(root).is_ok_and(|m| m.permissions().mode() & 0o2070 == 0o2070)
}

/// Gives `dir` and each folder between it and `root` mode 2770, when
/// `root` is shared, so the people in the group can change what the
/// service made. Each folder is opened without following a link, and
/// changed only when its real path is the one expected.
#[cfg(unix)]
fn share_dirs(root: &Path, dir: &Path) {
    if !shared(root) {
        return;
    }
    let mut d = dir.to_path_buf();
    while d != root && d.starts_with(root) {
        if let Ok(fd) = open_dir(&d) {
            if real_path(&fd, &d).is_ok_and(|real| real == d) {
                let _ = rustix::fs::fchmod(&fd, rustix::fs::Mode::from_raw_mode(0o2770));
            }
        }
        if !d.pop() {
            break;
        }
    }
}

#[cfg(not(unix))]
fn share_dirs(_: &Path, _: &Path) {}

/// Makes a folder for a chat inside `place`, the place for chats'
/// folders, when it is missing. Refused anywhere else.
pub fn make_in_place(path: &str, place: &Path) -> Result<(), FolderError> {
    let given = Path::new(path.trim());
    let place = std::fs::canonicalize(place).map_err(|e| {
        FolderError::NotFound(format!("the place for chats' folders, {}, can't be opened: {e}", place.display()))
    })?;
    let parent =
        given.parent().ok_or_else(|| FolderError::Invalid(format!("{} has no folder above it", given.display())))?;
    let parent = std::fs::canonicalize(parent)
        .map_err(|e| FolderError::NotFound(format!("{} can't be opened: {e}", parent.display())))?;
    let name = given.file_name().ok_or_else(|| FolderError::Invalid(format!("{} names no folder", given.display())))?;
    if !within(&parent, &place) {
        return Err(FolderError::Invalid(format!(
            "a folder is made only in the place for chats' folders, {}; make one elsewhere yourself",
            shown_path(&place)
        )));
    }
    let names = parts(&name.to_string_lossy(), false)?;
    let target = parent.join(&names[0]);
    std::fs::create_dir_all(&target)
        .map_err(|e| FolderError::Failed(format!("cannot make {}: {e}", target.display())))?;
    share_dirs(&place, &target);
    Ok(())
}

/// Checks a folder the person picks: an absolute path to a folder that
/// exists, that isn't the root of a disk, the home folder itself, or in
/// the data folder or holding it.
pub fn check_pick(path: &str, data: Option<&Path>) -> Result<PathBuf, FolderError> {
    let given = path.trim();
    if given.is_empty() {
        return Err(FolderError::Invalid("give the folder's full path".into()));
    }
    if !Path::new(given).is_absolute() {
        return Err(FolderError::Invalid(format!(
            "{given:?} isn't a full path; give it from the start, such as {}",
            example()
        )));
    }
    let resolved =
        std::fs::canonicalize(given).map_err(|e| FolderError::NotFound(format!("{given} can't be opened: {e}")))?;
    if !resolved.is_dir() {
        return Err(FolderError::Invalid(format!("{given} isn't a folder")));
    }
    if resolved.parent().is_none() {
        return Err(FolderError::Invalid(format!("{given} is a whole disk; pick a folder for this chat's work")));
    }
    if home().and_then(|h| std::fs::canonicalize(h).ok()).is_some_and(|h| h == resolved) {
        return Err(FolderError::Invalid(format!(
            "{given} is your home folder, which holds keys and the like; pick a folder for this chat's work"
        )));
    }
    if let Some(data) = data.and_then(|d| std::fs::canonicalize(d).ok()) {
        if within(&resolved, &data) || within(&data, &resolved) {
            return Err(FolderError::Outside(format!(
                "{given} is or holds 6529 AI's data folder, which holds its keys; pick another folder"
            )));
        }
    }
    Ok(resolved)
}

fn home() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from)
}

fn example() -> &'static str {
    if cfg!(windows) {
        "C:\\Users\\you\\Documents\\project"
    } else {
        "/home/you/project"
    }
}

/// A folder path as the page shows it: without Windows' `\\?\` prefix.
pub fn shown_path(p: &Path) -> String {
    let s = p.to_string_lossy();
    s.strip_prefix(r"\\?\").unwrap_or(&s).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_plain_names_inside_the_folder() {
        assert_eq!(parts("notes/todo.txt", false).unwrap(), ["notes", "todo.txt"]);
        assert_eq!(parts("./a\\b/./c", false).unwrap(), ["a", "b", "c"]);
        assert_eq!(parts("", true).unwrap(), Vec::<String>::new());
        assert_eq!(parts(".", true).unwrap(), Vec::<String>::new());
        for (bad, words) in [
            ("", "names no file"),
            ("/etc/passwd", "is absolute"),
            ("\\Windows", "is absolute"),
            ("../secret", "leads out"),
            ("a/../../b", "leads out"),
            ("C:\\x", if cfg!(windows) { "is absolute" } else { "':'" }),
            ("C:x", "':'"),
            ("file.txt:stream", "':'"),
            ("CON", "device"),
            ("nul.txt", "device"),
            ("sub/COM1.log", "device"),
            ("a\u{0}b", "NUL"),
            ("a\nb", "control"),
        ] {
            match parts(bad, false) {
                Err(FolderError::Invalid(m)) => assert!(m.contains(words), "{bad:?}: {m}"),
                other => panic!("{bad:?}: {other:?}"),
            }
        }
        assert!(parts("COM10", false).is_ok(), "only COM1 to COM9 are devices");
        assert!(parts("console.txt", false).is_ok());
    }

    fn temp_dir(name: &str) -> PathBuf {
        let random: String = ai_store::random_bytes(6).iter().map(|b| format!("{b:02x}")).collect();
        let d = std::env::temp_dir().join(format!("ai-api-folder-{name}-{random}"));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::canonicalize(&d).unwrap()
    }

    fn picked(root: &Path) -> PickedFolder {
        let identity = folder_identity(root);
        PickedFolder { id: "f1".into(), path: root.to_string_lossy().into_owned(), added_at: 0, identity }
    }

    /// A link to a file at `at`, or false where this account may not make
    /// one, as on Windows without the right to.
    fn link_file(target: &Path, at: &Path) -> bool {
        #[cfg(unix)]
        return std::os::unix::fs::symlink(target, at).is_ok();
        #[cfg(windows)]
        return std::os::windows::fs::symlink_file(target, at).is_ok();
    }

    /// The names in `dir`, sorted.
    fn names_in(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> =
            std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        names
    }

    /// Someone who may write in the folder puts a link where a write's
    /// temporary file used to go, a name made from the service's process
    /// ID. The write never opens it.
    #[test]
    fn a_write_never_follows_a_link_someone_put_in_the_folder() {
        let (root, outside) = (temp_dir("root"), temp_dir("private"));
        let private = outside.join("private.json");
        std::fs::write(&private, "the service's own").unwrap();
        let planted = root.join(format!(".notes.txt.6529-ai-{}.tmp", std::process::id()));
        if !link_file(&private, &planted) {
            eprintln!("skipped: this account can't make links");
            return;
        }
        let reply = write(&picked(&root), "notes.txt", "approved text", None).unwrap();
        assert_eq!(reply.created, Some(true));
        assert_eq!(std::fs::read_to_string(&private).unwrap(), "the service's own");
        let written = root.join("notes.txt");
        assert!(!std::fs::symlink_metadata(&written).unwrap().file_type().is_symlink());
        assert_eq!(std::fs::read_to_string(&written).unwrap(), "approved text");
        let planted_name = planted.file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(names_in(&root), [planted_name, "notes.txt".to_string()], "no temporary file is left");

        // Replacing a file works the same way.
        let reply = write(&picked(&root), "notes.txt", "second", None).unwrap();
        assert_eq!(reply.created, Some(false));
        assert_eq!(std::fs::read_to_string(&written).unwrap(), "second");
        assert_eq!(std::fs::read_to_string(&private).unwrap(), "the service's own");
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&outside);
    }

    #[test]
    fn each_write_goes_through_a_temporary_file_of_its_own() {
        let a = temp_name();
        assert!(a.starts_with(".6529-ai-write-") && a.ends_with(".tmp"), "{a}");
        assert_ne!(a, temp_name());
    }

    /// A folder swapped for a link after the path was checked: the write
    /// goes through the folder as it opens, and the real path of that is
    /// checked again.
    #[cfg(unix)]
    #[test]
    fn a_write_checks_the_folder_it_opened() {
        let (root, outside) = (temp_dir("opened"), temp_dir("elsewhere"));
        std::fs::create_dir(outside.join("sub")).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("link")).unwrap();
        let name = std::ffi::OsStr::new("x.txt");

        // The link itself is never opened as the folder.
        assert!(matches!(write_new(&root, &root.join("link"), None, name, b"x"), Err(WriteFailed::Io(_))));
        // A folder reached through it is, and is found outside.
        assert!(matches!(write_new(&root, &root.join("link/sub"), None, name, b"x"), Err(WriteFailed::Outside)));
        assert!(names_in(&outside.join("sub")).is_empty(), "nothing was written there");
        // The data folder, even inside the chat's folder, is refused.
        std::fs::create_dir(root.join("keys")).unwrap();
        let keys = std::fs::canonicalize(root.join("keys")).unwrap();
        assert!(matches!(write_new(&root, &keys, Some(&keys), name, b"x"), Err(WriteFailed::Outside)));
        // The folder itself works.
        write_new(&root, &root, None, name, b"x").unwrap();
        assert_eq!(std::fs::read(root.join("x.txt")).unwrap(), b"x");
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&outside);
    }

    /// In a shared folder the file has mode 0660 once it has its name, and
    /// a folder made for it 2770.
    #[cfg(unix)]
    #[test]
    fn a_shared_folder_gets_shared_modes() {
        use std::os::unix::fs::PermissionsExt;
        let root = temp_dir("shared");
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o2770)).unwrap();
        write(&picked(&root), "day1/plan.txt", "plan", None).unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o7777;
        assert_eq!(mode(&root.join("day1")), 0o2770);
        assert_eq!(mode(&root.join("day1/plan.txt")), 0o660);
        let _ = std::fs::remove_dir_all(&root);
    }
}
