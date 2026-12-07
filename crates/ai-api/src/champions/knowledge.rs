//! A champion's knowledge stores: what it accepted as knowledge, kept
//! apart from the raw inputs it read, and each version published on IPFS
//! as one root with `manifest.json` at its top.
//!
//! - `docs/` holds the accepted documents, each naming its sources.
//! - `raw/` holds what the champion read, in store 0 only. A runner never
//!   loads it as knowledge.
//! - `log/` holds the champion's posts, one file a UTC day, in its first
//!   public store, else store 0.
//!
//! An encrypted store's files, all but the manifest, are sealed with
//! XChaCha20-Poly1305 under a key derived from the champion's wallet, so
//! whoever holds the wallet's passphrase, the founder, reads them. Each
//! file is its own 24-byte random nonce and the sealed bytes, bound to the
//! champion, the store and the path. Its manifest lists only paths, sizes
//! and the sealed bytes' SHA-256; titles and sources are in the sealed
//! `private.json`.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::str::FromStr;

use ai_keys::Address;
use ai_storage::unixfs::{self, Entry};
use chacha20poly1305::aead::generic_array::GenericArray;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::XChaCha20Poly1305;
use cid::Cid;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

/// The manifest's format.
pub const MANIFEST_FORMAT: &str = "6529-ai-knowledge/1";
/// The cipher an encrypted store names.
pub const CIPHER: &str = "xchacha20-poly1305";
/// The most documents a store keeps, raw inputs store 0 keeps, and days of
/// posts the log keeps.
pub const MAX_DOCS: usize = 500;
pub const MAX_RAW: usize = 200;
pub const MAX_LOG_DAYS: usize = 120;
/// The longest accepted document and raw input, in bytes.
pub const MAX_DOC_BYTES: usize = 16 << 10;
pub const MAX_RAW_BYTES: usize = 64 << 10;

/// What a store needs of IPFS: add a file, put a directory's block, pin a
/// root and let go of an old one. [`super::Champions`] gives it the Kubo
/// that the IPFS offer runs.
pub trait Blocks: Send + Sync {
    /// Adds one file, unpinned: its CID and cumulative size.
    fn add<'a>(&'a self, name: &'a str, data: &'a [u8]) -> BoxFut<'a, Result<(Cid, u64), String>>;
    /// Puts one dag-pb block.
    fn put_dir<'a>(&'a self, block: &'a [u8]) -> BoxFut<'a, Result<(), String>>;
    /// Pins a root for `by`.
    fn pin<'a>(&'a self, cid: Cid, by: &'a str) -> BoxFut<'a, Result<(), String>>;
    /// Lets go of a root `by` pinned.
    fn unpin<'a>(&'a self, cid: Cid, by: &'a str) -> BoxFut<'a, Result<(), String>>;
}

pub type BoxFut<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A source the champion read: an address and the SHA-256 of the text
/// read there, with an ID that every store's documents cite it by.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceEntry {
    pub id: u32,
    pub url: String,
    pub retrieved_ms: u64,
    pub sha256: String,
    pub trusted: bool,
}

/// A file of a store.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileEntry {
    pub path: String,
    /// The plain text's bytes and SHA-256.
    pub bytes: u64,
    pub sha256: String,
    /// The title of a document, empty for others.
    #[serde(default)]
    pub title: String,
    /// The sources a document or raw input came from.
    #[serde(default)]
    pub sources: Vec<u32>,
    pub added_ms: u64,
    /// Once added to IPFS: the stored file's CID, size and SHA-256, which
    /// differ from the plain text's in an encrypted store.
    #[serde(default)]
    pub cid: Option<String>,
    #[serde(default)]
    pub stored_bytes: u64,
    #[serde(default)]
    pub stored_sha256: String,
}

/// One store, as `stores/<index>/store.json` keeps it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoreBook {
    pub index: u8,
    pub name: String,
    pub encrypted: bool,
    /// The last version published, 0 before the first.
    pub version: u32,
    pub root: Option<String>,
    pub manifest_sha256: Option<String>,
    pub size: u64,
    pub published_ms: u64,
    pub docs: Vec<FileEntry>,
    pub raw: Vec<FileEntry>,
    pub log: Vec<FileEntry>,
    /// Changed since the last version.
    pub dirty: bool,
}

/// A version published.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Published {
    pub version: u32,
    pub root: Cid,
    pub size: u64,
    pub manifest_sha256: [u8; 32],
}

fn sha_hex(b: &[u8]) -> String {
    ai_keys::hex::encode(&Sha256::digest(b))
}

/// The associated data a sealed file is bound to.
fn aad(champion: &Address, store: u8, path: &str) -> Vec<u8> {
    format!("{MANIFEST_FORMAT}|{champion}|{store}|{path}").into_bytes()
}

/// Seals `plain` for `path` of store `store`: a random 24-byte nonce, then
/// the ciphertext and its tag.
///
/// # Errors
///
/// No randomness, or the cipher failed.
pub fn seal(key: &[u8; 32], champion: &Address, store: u8, path: &str, plain: &[u8]) -> Result<Vec<u8>, String> {
    let nonce = ai_store::random_bytes(24);
    if nonce.len() != 24 {
        return Err("no randomness for a nonce".into());
    }
    let cipher = XChaCha20Poly1305::new(GenericArray::from_slice(key));
    let a = aad(champion, store, path);
    let sealed = cipher
        .encrypt(GenericArray::from_slice(&nonce), Payload { msg: plain, aad: &a })
        .map_err(|_| "sealing failed".to_string())?;
    let mut out = nonce;
    out.extend_from_slice(&sealed);
    Ok(out)
}

/// Opens a file [`seal`] made.
///
/// # Errors
///
/// Another key, path, store or champion, or bytes changed.
pub fn open(key: &[u8; 32], champion: &Address, store: u8, path: &str, sealed: &[u8]) -> Result<Vec<u8>, String> {
    if sealed.len() < 24 + 16 {
        return Err("too short to be sealed".into());
    }
    let cipher = XChaCha20Poly1305::new(GenericArray::from_slice(key));
    let a = aad(champion, store, path);
    cipher
        .decrypt(GenericArray::from_slice(&sealed[..24]), Payload { msg: &sealed[24..], aad: &a })
        .map_err(|_| "it doesn't open with this key".to_string())
}

/// The UTC day of a time, as `YYYY-MM-DD`.
pub fn day_text(ms: u64) -> String {
    let days = (ms / 86_400_000) as i64;
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    format!("{:04}-{:02}-{:02}", if m <= 2 { y + 1 } else { y }, m, d)
}

/// A time as RFC 3339 in UTC, to the second.
pub fn time_text(ms: u64) -> String {
    let s = ms / 1000;
    let (h, mi, se) = ((s / 3600) % 24, (s / 60) % 60, s % 60);
    format!("{}T{h:02}:{mi:02}:{se:02}Z", day_text(ms))
}

/// A store's folder on disk.
pub struct StoreDir {
    dir: PathBuf,
}

impl StoreDir {
    pub fn new(champion_dir: &Path, index: u8) -> StoreDir {
        StoreDir { dir: champion_dir.join("stores").join(index.to_string()) }
    }

    fn book_path(&self) -> PathBuf {
        self.dir.join("store.json")
    }

    fn file_path(&self, path: &str) -> PathBuf {
        self.dir.join("files").join(path)
    }

    /// The store's book, or a new one for `index`.
    ///
    /// # Errors
    ///
    /// A book that can't be read or doesn't parse.
    pub fn load(&self, index: u8, name: &str, encrypted: bool) -> Result<StoreBook, String> {
        match std::fs::read(self.book_path()) {
            Ok(b) => serde_json::from_slice(&b).map_err(|e| format!("store {index}'s book: {e}")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                Ok(StoreBook { index, name: name.to_string(), encrypted, ..StoreBook::default() })
            }
            Err(e) => Err(format!("store {index}'s book: {e}")),
        }
    }

    /// Writes the book.
    ///
    /// # Errors
    ///
    /// The file can't be written.
    pub fn save(&self, book: &StoreBook) -> Result<(), String> {
        let bytes = serde_json::to_vec_pretty(book).map_err(|e| e.to_string())?;
        ai_keys::files::write_private(&self.book_path(), &bytes).map_err(|e| format!("store {}: {e}", book.index))
    }

    /// Writes one file's plain bytes.
    fn write(&self, path: &str, bytes: &[u8]) -> Result<(), String> {
        ai_keys::files::write_private(&self.file_path(path), bytes).map_err(|e| format!("{path}: {e}"))
    }

    /// Reads one file's plain bytes.
    ///
    /// # Errors
    ///
    /// The file is gone or can't be read.
    pub fn read(&self, path: &str) -> Result<Vec<u8>, String> {
        std::fs::read(self.file_path(path)).map_err(|e| format!("{path}: {e}"))
    }

    /// Adds an accepted document: its path is the next number.
    ///
    /// # Errors
    ///
    /// The store is full, the text too long, or the file can't be written.
    pub fn add_doc(
        &self,
        book: &mut StoreBook,
        title: &str,
        text: &str,
        sources: Vec<u32>,
        now: u64,
    ) -> Result<String, String> {
        if book.docs.len() >= MAX_DOCS {
            return Err(format!("store {} holds {MAX_DOCS} documents already", book.index));
        }
        let title: String = title.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(120).collect();
        let body = format!("# {title}\n\n{}\n", text.trim());
        if body.len() > MAX_DOC_BYTES {
            return Err(format!("a document is at most {} KiB", MAX_DOC_BYTES >> 10));
        }
        let n = book.docs.len() + 1;
        let path = format!("docs/{n:04}.md");
        self.write(&path, body.as_bytes())?;
        book.docs.push(FileEntry {
            path: path.clone(),
            bytes: body.len() as u64,
            sha256: sha_hex(body.as_bytes()),
            title,
            sources,
            added_ms: now,
            cid: None,
            stored_bytes: 0,
            stored_sha256: String::new(),
        });
        book.dirty = true;
        Ok(path)
    }

    /// Keeps a raw input under its SHA-256. The oldest go once there are
    /// [`MAX_RAW`]; earlier versions on IPFS still hold them.
    ///
    /// # Errors
    ///
    /// The file can't be written.
    pub fn add_raw(&self, book: &mut StoreBook, source: u32, text: &str, now: u64) -> Result<String, String> {
        let bytes = &text.as_bytes()[..text.len().min(MAX_RAW_BYTES)];
        let sha = sha_hex(bytes);
        let path = format!("raw/{}.txt", &sha[..32]);
        if !book.raw.iter().any(|r| r.path == path) {
            self.write(&path, bytes)?;
            book.raw.push(FileEntry {
                path: path.clone(),
                bytes: bytes.len() as u64,
                sha256: sha,
                title: String::new(),
                sources: vec![source],
                added_ms: now,
                cid: None,
                stored_bytes: 0,
                stored_sha256: String::new(),
            });
            while book.raw.len() > MAX_RAW {
                let gone = book.raw.remove(0);
                let _ = std::fs::remove_file(self.file_path(&gone.path));
            }
            book.dirty = true;
        }
        Ok(path)
    }

    /// Adds a post to the day's log file.
    ///
    /// # Errors
    ///
    /// The file can't be read or written.
    pub fn add_post(&self, book: &mut StoreBook, text: &str, now: u64) -> Result<String, String> {
        let path = format!("log/{}.md", day_text(now));
        let mut body = match self.read(&path) {
            Ok(b) if book.log.iter().any(|l| l.path == path) => b,
            _ => format!("# {}\n", day_text(now)).into_bytes(),
        };
        body.extend_from_slice(format!("\n## {}\n\n{}\n", time_text(now), text.trim()).as_bytes());
        self.write(&path, &body)?;
        let entry = FileEntry {
            path: path.clone(),
            bytes: body.len() as u64,
            sha256: sha_hex(&body),
            title: String::new(),
            sources: Vec::new(),
            added_ms: now,
            cid: None,
            stored_bytes: 0,
            stored_sha256: String::new(),
        };
        match book.log.iter_mut().find(|l| l.path == path) {
            Some(l) => *l = entry,
            None => book.log.push(entry),
        }
        while book.log.len() > MAX_LOG_DAYS {
            let gone = book.log.remove(0);
            let _ = std::fs::remove_file(self.file_path(&gone.path));
        }
        book.dirty = true;
        Ok(path)
    }

    /// Adds each file not on IPFS yet, sealed in an encrypted store.
    async fn add_files(
        &self,
        blocks: &dyn Blocks,
        champion: &Address,
        key: Option<&[u8; 32]>,
        index: u8,
        files: &mut [FileEntry],
    ) -> Result<(), String> {
        for f in files.iter_mut().filter(|f| f.cid.is_none()) {
            let plain = self.read(&f.path)?;
            let stored = match key {
                Some(k) => seal(k, champion, index, &f.path, &plain)?,
                None => plain,
            };
            let name = f.path.rsplit('/').next().unwrap_or(&f.path);
            let (cid, _) = blocks.add(name, &stored).await?;
            f.cid = Some(cid.to_string());
            f.stored_bytes = stored.len() as u64;
            f.stored_sha256 = sha_hex(&stored);
        }
        Ok(())
    }
}

fn dir_of(files: &[FileEntry], prefix: &str) -> Result<Option<unixfs::Directory>, String> {
    if files.is_empty() {
        return Ok(None);
    }
    let mut entries = Vec::with_capacity(files.len());
    for f in files {
        let cid = Cid::from_str(f.cid.as_deref().ok_or("a file without its CID")?).map_err(|e| e.to_string())?;
        let name = f.path.strip_prefix(prefix).ok_or("a file outside its folder")?.to_string();
        entries.push(Entry { name, cid, size: f.stored_bytes });
    }
    unixfs::directory(entries).map(Some)
}

/// The manifest of a store's next version.
pub fn manifest(
    book: &StoreBook,
    champion: &Address,
    version: u32,
    sources: &[SourceEntry],
    embedding: Option<&Value>,
) -> Value {
    let doc = |f: &FileEntry| {
        if book.encrypted {
            json!({ "path": f.path, "type": "application/octet-stream", "bytes": f.stored_bytes, "sha256": f.stored_sha256, "sources": [] })
        } else {
            json!({ "path": f.path, "type": "text/markdown", "bytes": f.bytes, "sha256": f.sha256, "sources": f.sources })
        }
    };
    let cited: std::collections::BTreeSet<u32> =
        book.docs.iter().chain(book.raw.iter()).flat_map(|f| f.sources.iter().copied()).collect();
    let listed: Vec<Value> = if book.encrypted {
        Vec::new()
    } else {
        sources
            .iter()
            .filter(|s| cited.contains(&s.id))
            .map(|s| {
                json!({
                    "id": s.id, "kind": "url", "ref": s.url, "retrieved": time_text(s.retrieved_ms),
                    "sha256": s.sha256, "trusted": s.trusted,
                })
            })
            .collect()
    };
    let mut m = json!({
        "format": MANIFEST_FORMAT,
        "champion": champion.to_string(),
        "store": book.index,
        "version": version,
        "previous": book.root,
        "encryption": if book.encrypted {
            json!({
                "cipher": CIPHER,
                "nonce": "the first 24 bytes of each file",
                "aad": format!("{MANIFEST_FORMAT}|<champion>|<store>|<path>"),
            })
        } else {
            Value::Null
        },
        "documents": book.docs.iter().map(doc).collect::<Vec<_>>(),
        "sources": listed,
    });
    if !book.raw.is_empty() {
        m["raw"] = json!("raw/");
    }
    if !book.log.is_empty() {
        m["log"] = json!("log/");
    }
    if book.encrypted {
        m["private"] = json!("private.json");
    }
    if let Some(e) = embedding {
        m["index"] = e.clone();
    }
    m
}

/// What an encrypted store keeps sealed: each document's title, plain
/// size and hash, and the sources its files cite.
fn private_part(book: &StoreBook, sources: &[SourceEntry]) -> Value {
    let cited: std::collections::BTreeSet<u32> =
        book.docs.iter().chain(book.raw.iter()).flat_map(|f| f.sources.iter().copied()).collect();
    json!({
        "documents": book.docs.iter().map(|f| json!({
            "path": f.path, "title": f.title, "bytes": f.bytes, "sha256": f.sha256, "sources": f.sources,
        })).collect::<Vec<_>>(),
        "sources": sources.iter().filter(|s| cited.contains(&s.id)).map(|s| json!({
            "id": s.id, "kind": "url", "ref": s.url, "retrieved": time_text(s.retrieved_ms),
            "sha256": s.sha256, "trusted": s.trusted,
        })).collect::<Vec<_>>(),
    })
}

/// Publishes the store's next version: adds its new files, builds its
/// folders and the root, pins the root and lets go of the last one.
///
/// # Errors
///
/// IPFS refused a step, or an encrypted store has no key.
pub async fn publish(
    sd: &StoreDir,
    book: &mut StoreBook,
    blocks: &dyn Blocks,
    champion: &Address,
    key: Option<&[u8; 32]>,
    sources: &[SourceEntry],
    now: u64,
) -> Result<Published, String> {
    let key = match (book.encrypted, key) {
        (true, None) => return Err("an encrypted store needs its key, which the unlocked wallet gives".into()),
        (true, k) => k,
        (false, _) => None,
    };
    let index = book.index;
    let mut docs = std::mem::take(&mut book.docs);
    let mut raw = std::mem::take(&mut book.raw);
    let mut log = std::mem::take(&mut book.log);
    let r = async {
        sd.add_files(blocks, champion, key, index, &mut docs).await?;
        sd.add_files(blocks, champion, key, index, &mut raw).await?;
        sd.add_files(blocks, champion, key, index, &mut log).await?;
        Ok::<(), String>(())
    }
    .await;
    book.docs = docs;
    book.raw = raw;
    book.log = log;
    // The CIDs found so far are kept, so a retry adds only the rest.
    sd.save(book)?;
    r?;
    let version = book.version + 1;
    let man = manifest(book, champion, version, sources, None);
    let man_bytes = serde_json::to_vec_pretty(&man).map_err(|e| e.to_string())?;
    let manifest_sha256: [u8; 32] = Sha256::digest(&man_bytes).into();
    let (man_cid, man_size) = blocks.add("manifest.json", &man_bytes).await?;
    let mut top = vec![Entry { name: "manifest.json".into(), cid: man_cid, size: man_size }];
    let mut dirs = Vec::new();
    for (name, files) in [("docs", &book.docs), ("raw", &book.raw), ("log", &book.log)] {
        if let Some(d) = dir_of(files, &format!("{name}/"))? {
            top.push(Entry { name: name.into(), cid: d.cid, size: d.size });
            dirs.push(d);
        }
    }
    if let Some(k) = key {
        let plain = serde_json::to_vec(&private_part(book, sources)).map_err(|e| e.to_string())?;
        let sealed = seal(k, champion, index, "private.json", &plain)?;
        let (cid, size) = blocks.add("private.json", &sealed).await?;
        top.push(Entry { name: "private.json".into(), cid, size });
    }
    let root = unixfs::directory(top)?;
    for d in &dirs {
        blocks.put_dir(&d.block).await?;
    }
    blocks.put_dir(&root.block).await?;
    let by = format!("champion {champion}");
    blocks.pin(root.cid, &by).await?;
    if let Some(old) = book.root.as_deref().and_then(|c| Cid::from_str(c).ok()) {
        if old != root.cid {
            if let Err(e) = blocks.unpin(old, &by).await {
                log::info!("champion {champion}: store {index}: the last root stays pinned: {e}");
            }
        }
    }
    book.version = version;
    book.root = Some(root.cid.to_string());
    book.manifest_sha256 = Some(ai_keys::hex::encode(&manifest_sha256));
    book.size = root.size;
    book.published_ms = now;
    book.dirty = false;
    sd.save(book)?;
    Ok(Published { version, root: root.cid, size: root.size, manifest_sha256 })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::collections::{BTreeMap, BTreeSet};
    use std::sync::Mutex;

    /// Blocks in memory, as Kubo would hold them.
    #[derive(Default)]
    pub(crate) struct MemBlocks {
        pub files: Mutex<BTreeMap<String, Vec<u8>>>,
        pub dirs: Mutex<BTreeMap<String, Vec<u8>>>,
        pub pins: Mutex<BTreeSet<String>>,
    }

    impl Blocks for MemBlocks {
        fn add<'a>(&'a self, _name: &'a str, data: &'a [u8]) -> BoxFut<'a, Result<(Cid, u64), String>> {
            Box::pin(async move {
                let cid = ai_storage::proof::cid_for(ai_storage::proof::RAW, data);
                self.files.lock().unwrap().insert(cid.to_string(), data.to_vec());
                Ok((cid, data.len() as u64))
            })
        }
        fn put_dir<'a>(&'a self, block: &'a [u8]) -> BoxFut<'a, Result<(), String>> {
            Box::pin(async move {
                let cid = ai_storage::proof::cid_for(ai_storage::proof::DAG_PB, block);
                self.dirs.lock().unwrap().insert(cid.to_string(), block.to_vec());
                Ok(())
            })
        }
        fn pin<'a>(&'a self, cid: Cid, _by: &'a str) -> BoxFut<'a, Result<(), String>> {
            Box::pin(async move {
                self.pins.lock().unwrap().insert(cid.to_string());
                Ok(())
            })
        }
        fn unpin<'a>(&'a self, cid: Cid, _by: &'a str) -> BoxFut<'a, Result<(), String>> {
            Box::pin(async move {
                self.pins.lock().unwrap().remove(&cid.to_string());
                Ok(())
            })
        }
    }

    impl MemBlocks {
        /// The file at `path` under directory `root`.
        pub(crate) fn get(&self, root: &str, path: &str) -> Option<Vec<u8>> {
            let mut cid = root.to_string();
            for part in path.split('/') {
                let block = self.dirs.lock().unwrap().get(&cid)?.clone();
                let node = ai_storage::dagpb::decode(&block).ok()?;
                cid = node.links.iter().find(|l| l.name.as_deref() == Some(part))?.cid.to_string();
            }
            self.files.lock().unwrap().get(&cid).cloned()
        }
    }

    pub(crate) fn temp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ai-api-champions-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn src(id: u32, trusted: bool) -> SourceEntry {
        SourceEntry { id, url: format!("https://example.org/{id}"), retrieved_ms: 1, sha256: "ab".into(), trusted }
    }

    #[test]
    fn days_and_times_are_utc() {
        assert_eq!(day_text(0), "1970-01-01");
        assert_eq!(day_text(1_796_556_443_000), "2026-12-06");
        assert_eq!(time_text(951_782_400_000 + 3_723_000), "2000-02-29T01:02:03Z");
        assert_eq!(day_text(4_107_542_400_000), "2100-03-01");
    }

    #[test]
    fn a_sealed_file_opens_only_where_it_was_sealed() {
        let (key, me) = ([9u8; 32], Address([1; 20]));
        let s = seal(&key, &me, 1, "docs/0001.md", b"secret").unwrap();
        assert_eq!(open(&key, &me, 1, "docs/0001.md", &s).unwrap(), b"secret");
        assert!(open(&[8; 32], &me, 1, "docs/0001.md", &s).is_err(), "another key");
        assert!(open(&key, &me, 2, "docs/0001.md", &s).is_err(), "another store");
        assert!(open(&key, &me, 1, "docs/0002.md", &s).is_err(), "another path");
        assert!(open(&key, &Address([2; 20]), 1, "docs/0001.md", &s).is_err(), "another champion");
        assert_ne!(seal(&key, &me, 1, "docs/0001.md", b"secret").unwrap(), s, "a fresh nonce each time");
    }

    #[tokio::test]
    async fn a_public_store_publishes_its_documents_raw_inputs_and_log() {
        let dir = temp("public");
        let sd = StoreDir::new(&dir, 0);
        let mut book = sd.load(0, "notes", false).unwrap();
        let me = Address([7; 20]);
        sd.add_raw(&mut book, 1, "what the page said", 10).unwrap();
        let path = sd.add_doc(&mut book, "A fact", "The fact, in full.", vec![1], 10).unwrap();
        sd.add_post(&mut book, "First post.", 1_796_556_443_000).unwrap();
        sd.add_post(&mut book, "Second post.", 1_796_556_444_000).unwrap();
        assert_eq!(book.log.len(), 1, "one file a day");
        let blocks = MemBlocks::default();
        let p = publish(&sd, &mut book, &blocks, &me, None, &[src(1, true), src(2, false)], 20).await.unwrap();
        assert_eq!(p.version, 1);
        let root = p.root.to_string();
        let man: Value = serde_json::from_slice(&blocks.get(&root, "manifest.json").unwrap()).unwrap();
        assert_eq!(man["format"], MANIFEST_FORMAT);
        assert_eq!(man["version"], 1);
        assert_eq!(man["previous"], Value::Null);
        assert_eq!(man["documents"][0]["path"], path);
        assert_eq!(man["documents"][0]["sources"], json!([1]));
        assert_eq!(man["sources"].as_array().unwrap().len(), 1, "only the sources cited");
        assert_eq!(man["raw"], "raw/");
        assert_eq!(<[u8; 32]>::from(Sha256::digest(blocks.get(&root, "manifest.json").unwrap())), p.manifest_sha256);
        assert!(String::from_utf8(blocks.get(&root, &path).unwrap()).unwrap().contains("The fact, in full."));
        let log = String::from_utf8(blocks.get(&root, "log/2026-12-06.md").unwrap()).unwrap();
        assert!(log.contains("First post.") && log.contains("Second post."));
        assert!(blocks.pins.lock().unwrap().contains(&root));
        // The next version names the last, and only the new root stays pinned.
        sd.add_doc(&mut book, "Another", "More.", vec![1], 30).unwrap();
        let p2 = publish(&sd, &mut book, &blocks, &me, None, &[src(1, true)], 40).await.unwrap();
        assert_eq!(p2.version, 2);
        let man2: Value = serde_json::from_slice(&blocks.get(&p2.root.to_string(), "manifest.json").unwrap()).unwrap();
        assert_eq!(man2["previous"], root);
        assert_eq!(*blocks.pins.lock().unwrap(), BTreeSet::from([p2.root.to_string()]));
        // The book survives a reload.
        assert_eq!(sd.load(0, "notes", false).unwrap(), book);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn an_encrypted_store_shows_nothing_but_sizes_and_paths() {
        let dir = temp("sealed");
        let sd = StoreDir::new(&dir, 1);
        let mut book = sd.load(1, "private", true).unwrap();
        let me = Address([7; 20]);
        let key = [3u8; 32];
        let path = sd.add_doc(&mut book, "A secret title", "A secret text.", vec![4], 10).unwrap();
        let blocks = MemBlocks::default();
        assert!(publish(&sd, &mut book, &blocks, &me, None, &[], 20).await.is_err(), "no key");
        let p = publish(&sd, &mut book, &blocks, &me, Some(&key), &[src(4, true)], 20).await.unwrap();
        let root = p.root.to_string();
        let man_bytes = blocks.get(&root, "manifest.json").unwrap();
        let man_text = String::from_utf8(man_bytes).unwrap();
        assert!(!man_text.contains("secret") && !man_text.contains("example.org"), "{man_text}");
        let man: Value = serde_json::from_str(&man_text).unwrap();
        assert_eq!(man["encryption"]["cipher"], CIPHER);
        assert_eq!(man["private"], "private.json");
        let sealed = blocks.get(&root, &path).unwrap();
        assert_eq!(man["documents"][0]["sha256"], sha_hex(&sealed));
        assert!(String::from_utf8(open(&key, &me, 1, &path, &sealed).unwrap()).unwrap().contains("A secret text."));
        let private = open(&key, &me, 1, "private.json", &blocks.get(&root, "private.json").unwrap()).unwrap();
        let private: Value = serde_json::from_slice(&private).unwrap();
        assert_eq!(private["documents"][0]["title"], "A secret title");
        assert_eq!(private["sources"][0]["ref"], "https://example.org/4");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stores_keep_at_most_their_limits() {
        let dir = temp("limits");
        let sd = StoreDir::new(&dir, 0);
        let mut book = sd.load(0, "notes", false).unwrap();
        for i in 0..(MAX_RAW + 3) {
            sd.add_raw(&mut book, 1, &format!("input {i}"), i as u64).unwrap();
        }
        assert_eq!(book.raw.len(), MAX_RAW);
        let before = book.raw.len();
        sd.add_raw(&mut book, 1, &format!("input {}", MAX_RAW + 2), 0).unwrap();
        assert_eq!(book.raw.len(), before, "the same input is kept once");
        assert!(sd.add_doc(&mut book, "t", &"x".repeat(MAX_DOC_BYTES), vec![], 0).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
