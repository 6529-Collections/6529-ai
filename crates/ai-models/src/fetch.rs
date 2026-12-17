//! Downloads a model's files from their pinned URLs, over HTTPS or plain
//! HTTP to this machine's loopback, with resume, and keeps a file only when
//! its size and SHA-256 match the pin.
//!
//! One connection to a model host is slow, so a file of
//! [`SEGMENT_MIN_BYTES`] or more downloads in segments, each over its own
//! range request, all at once. Each segment writes at its own offset in the
//! one partial file, and a sidecar beside it records how far each got, so a
//! restart resumes every segment where it stopped. A server that answers a
//! range with anything but that range gets the single stream instead.
//!
//! A file with mirrors tries each URL in turn when one fails or sends wrong
//! bytes. A [`StreamSource`], such as a local Kubo, takes the place of the
//! URLs: the file then comes as one stream that resumes at an offset.

use std::borrow::Cow;
use std::fmt;
use std::fmt::Write as _;
use std::future::Future;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use ai_types::{ModelDescriptor, ModelFile};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use tokio::sync::{watch, RwLock};
use tokio::task::JoinSet;

use crate::catalog::{folder_key, is_loopback_http, is_safe_file_name};

/// The name of a model's folder: its ID, a catalog ID or a registry name,
/// which may hold `:`. On Windows `:` becomes `%3A`, which no ID can hold:
/// there a name such as `D:` or `C:x` is a drive's path, and joining it to
/// the models folder would leave the folder, and NTFS refuses `:` in any
/// other place in a name.
pub fn folder_name(id: &str) -> Cow<'_, str> {
    if cfg!(windows) && id.contains(':') {
        Cow::Owned(id.replace(':', "%3A"))
    } else {
        Cow::Borrowed(id)
    }
}

/// A file at least this big downloads in segments.
pub const SEGMENT_MIN_BYTES: u64 = 1 << 30;

/// Range requests at once for a large file, unless set.
pub const DEFAULT_CONNECTIONS: usize = 8;

/// A segment gathers this much before writing it to disk.
const WRITE_BLOCK: usize = 1 << 20;

/// A future a [`StreamSource`] returns.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Somewhere other than a URL that serves a pinned file's bytes, such as
/// the local Kubo, which reads them from the IPFS network by CID.
pub trait StreamSource: Send + Sync {
    /// Opens `file` at byte `offset`: the stream gives the rest of the
    /// file. The fetcher checks the size and SHA-256 itself, so a source
    /// need not. A source that can no longer supply the file returns
    /// `SourceRefused`. A network failure returns `Http` for a retry.
    fn open<'a>(&'a self, file: &'a ModelFile, offset: u64) -> BoxFuture<'a, Result<Box<dyn ByteStream>, FetchError>>;

    /// What the source is, for logs: "Kubo".
    fn name(&self) -> &str;
}

/// One file's bytes as a [`StreamSource`] sends them.
pub trait ByteStream: Send {
    /// The next piece, or `None` at the end.
    fn next(&mut self) -> BoxFuture<'_, Result<Option<Vec<u8>>, String>>;
}

/// Whether the fetcher may use `url`: HTTPS, or plain HTTP to this
/// machine's loopback, such as a local IPFS gateway.
pub fn url_allowed(url: &str) -> bool {
    url.starts_with("https://") || is_loopback_http(url)
}

#[derive(Debug)]
pub enum FetchError {
    NotHttps(String),
    /// The download would leave less free space than the reserve.
    DiskBudget {
        needed: u64,
        free: u64,
        reserve: u64,
    },
    /// The file's size or SHA-256 differs from the pin; it was deleted.
    Mismatch {
        file: String,
        reason: String,
    },
    /// The source now refuses this file. Retrying the transfer won't help.
    SourceRefused(String),
    Http(String),
    Io(String),
}

impl fmt::Display for FetchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FetchError::NotHttps(url) => {
                write!(f, "refusing a URL that is neither HTTPS nor plain HTTP to this machine's loopback: {url}")
            }
            FetchError::DiskBudget { needed, free, reserve } => write!(
                f,
                "not enough disk: the download needs {} and would leave {} free, under the {} reserve",
                gb(*needed),
                gb(free.saturating_sub(*needed)),
                gb(*reserve)
            ),
            FetchError::Mismatch { file, reason } => write!(f, "{file} does not match its pin ({reason}); deleted"),
            FetchError::SourceRefused(m) => f.write_str(m),
            FetchError::Http(m) => write!(f, "download failed: {m}"),
            FetchError::Io(m) => write!(f, "disk error: {m}"),
        }
    }
}

impl std::error::Error for FetchError {}

fn io_err(context: &str, path: &Path, e: std::io::Error) -> FetchError {
    FetchError::Io(format!("{context} {}: {e}", path.display()))
}

/// "12.3 GB", for messages.
pub fn gb(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / 1e9)
}

/// The bytes free for this user on the disk that holds `path`: the space
/// the disk reserve is checked against.
pub fn available_space(path: &Path) -> std::io::Result<u64> {
    fs4::available_space(path)
}

/// How far a file's download has come.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Progress {
    pub file: String,
    pub done: u64,
    pub total: u64,
}

pub struct Fetcher {
    client: reqwest::Client,
    models_dir: PathBuf,
    reserve_bytes: u64,
    https_only: bool,
    attempts: u32,
    retry_delay: Duration,
    /// While this holds true, downloads wait.
    pause: Option<watch::Receiver<bool>>,
    /// Range requests at once for one large file; 1 is a single stream.
    connections: usize,
    /// A file at least this big downloads in segments.
    segment_min_bytes: u64,
    /// How often segment progress is saved and reported.
    save_every: Duration,
}

impl Fetcher {
    /// A fetcher that keeps models under `models_dir`, one folder per model,
    /// and refuses any download that would leave less than `reserve_bytes`
    /// free on that disk.
    pub fn new(models_dir: PathBuf, reserve_bytes: u64) -> Result<Fetcher, FetchError> {
        Fetcher::build(models_dir, reserve_bytes, true)
    }

    fn build(models_dir: PathBuf, reserve_bytes: u64, https_only: bool) -> Result<Fetcher, FetchError> {
        let policy = reqwest::redirect::Policy::custom(move |attempt| {
            // Hugging Face redirects to its CDN; a redirect to plain HTTP
            // would let anyone on the path swap the bytes before the hash
            // check and waste the download. A loopback gateway is reached
            // over plain HTTP, but never by a redirect.
            if https_only && attempt.url().scheme() != "https" {
                attempt.error("a redirect left HTTPS")
            } else if attempt.previous().len() >= 10 {
                attempt.error("more than 10 redirects")
            } else {
                attempt.follow()
            }
        });
        // `ensure` checks each URL with `url_allowed`, which lets plain HTTP
        // reach loopback only; the client itself takes both schemes.
        let client = crate::tls::internet_client()
            .map_err(FetchError::Http)?
            .redirect(policy)
            .connect_timeout(Duration::from_secs(30))
            // A stalled transfer fails and resumes rather than hanging.
            .read_timeout(Duration::from_secs(120))
            .user_agent(concat!("6529-ai/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|e| FetchError::Http(e.to_string()))?;
        Ok(Fetcher {
            client,
            models_dir,
            reserve_bytes,
            https_only,
            attempts: 5,
            retry_delay: Duration::from_secs(2),
            pause: None,
            connections: DEFAULT_CONNECTIONS,
            segment_min_bytes: SEGMENT_MIN_BYTES,
            save_every: Duration::from_secs(1),
        })
    }

    /// Downloads each file of [`SEGMENT_MIN_BYTES`] or more over `n` range
    /// requests at once; 1 keeps every file to one stream.
    pub fn with_connections(mut self, n: usize) -> Fetcher {
        self.connections = n.max(1);
        self
    }

    /// Downloads in segments each file of `bytes` or more, in place of
    /// [`SEGMENT_MIN_BYTES`]: for a server that sends each request slowly,
    /// such as an IPFS gateway reading blocks one at a time.
    pub fn with_segment_min_bytes(mut self, bytes: u64) -> Fetcher {
        self.segment_min_bytes = bytes.max(1);
        self
    }

    /// Tries each URL, or a stream source, `attempts` times in all after a
    /// network error, waiting `delay` and then twice as long each time. The
    /// default is 5 tries from 2 seconds.
    pub fn with_retry(mut self, attempts: u32, delay: Duration) -> Fetcher {
        self.attempts = attempts.max(1);
        self.retry_delay = delay;
        self
    }

    /// Whether `file` downloads in segments.
    fn segmented(&self, file: &ModelFile) -> bool {
        self.connections > 1 && file.bytes >= self.segment_min_bytes.max(self.connections as u64)
    }

    /// Pauses downloads while `paused` holds true, as the validator's
    /// pressure signal asks (spec 1.7): no download starts, and one under
    /// way stops reading, so the server stops sending, until it turns
    /// false. A connection that drops meanwhile resumes from the partial
    /// file.
    pub fn with_pause(mut self, paused: watch::Receiver<bool>) -> Fetcher {
        self.pause = Some(paused);
        self
    }

    async fn wait_while_paused(&self, file: &str) {
        let Some(rx) = &self.pause else { return };
        let mut rx = rx.clone();
        if *rx.borrow_and_update() {
            log::info!("{file}: download paused while the validator is under pressure");
            // A dropped sender means no more pauses.
            let _ = rx.wait_for(|paused| !*paused).await;
            log::info!("{file}: download resumed");
        }
    }

    /// Logs when the pause signal turns, for a download whose segments wait
    /// quietly.
    fn note_pause(&self, paused: &mut bool, file: &str) {
        let now = self.pause.as_ref().is_some_and(|rx| *rx.borrow());
        if now != *paused {
            *paused = now;
            if now {
                log::info!("{file}: download paused while the validator is under pressure");
            } else {
                log::info!("{file}: download resumed");
            }
        }
    }

    /// The folder that holds a model's files: [`folder_name`] of its ID,
    /// inside the models folder.
    pub fn model_dir(&self, id: &str) -> PathBuf {
        self.models_dir.join(folder_name(id).as_ref())
    }

    /// Makes sure every file of `model` is on disk and matches its pin,
    /// downloading what is missing from its URLs. Returns the model's
    /// folder.
    pub async fn ensure(
        &self,
        model: &ModelDescriptor,
        progress: &(dyn Fn(&Progress) + Send + Sync),
    ) -> Result<PathBuf, FetchError> {
        self.ensure_with(model, None, progress).await
    }

    /// As [`Fetcher::ensure`], with each missing file read from `source`
    /// instead of its URLs.
    pub async fn ensure_from(
        &self,
        model: &ModelDescriptor,
        source: &dyn StreamSource,
        progress: &(dyn Fn(&Progress) + Send + Sync),
    ) -> Result<PathBuf, FetchError> {
        self.ensure_with(model, Some(source), progress).await
    }

    /// Whether every file of `model` is on disk with its pinned size and
    /// the marker its last check left. It hashes nothing, so it is cheap
    /// enough for a listing; [`Fetcher::ensure`] is the check that counts.
    pub fn is_on_disk(&self, model: &ModelDescriptor) -> bool {
        let dir = self.model_dir(&model.id);
        model.files.iter().all(|f| match std::fs::metadata(dir.join(&f.name)) {
            Ok(meta) if meta.len() == f.bytes => {
                read_small(&marker_path(&dir, f)).is_ok_and(|m| m.trim() == marker_text(f, &meta))
            }
            _ => false,
        })
    }

    /// The files of `model` that are not on disk, or were there and
    /// differed from their pins, which deletes them. A file that matches
    /// stays as it is.
    pub async fn missing<'m>(&self, model: &'m ModelDescriptor) -> Result<Vec<&'m ModelFile>, FetchError> {
        let dir = self.model_dir(&model.id);
        let mut missing = Vec::new();
        let mut names = std::collections::HashSet::new();
        for file in &model.files {
            if !is_safe_file_name(&file.name) {
                return Err(FetchError::Io(format!("{:?} is not a plain file name", file.name)));
            }
            if !names.insert(folder_key(&file.name)) {
                return Err(FetchError::Io(format!("{} is listed twice, in one case or another", file.name)));
            }
            if !self.check_existing(&dir, file).await? {
                missing.push(file);
            }
        }
        Ok(missing)
    }

    async fn ensure_with(
        &self,
        model: &ModelDescriptor,
        source: Option<&dyn StreamSource>,
        progress: &(dyn Fn(&Progress) + Send + Sync),
    ) -> Result<PathBuf, FetchError> {
        let dir = self.model_dir(&model.id);
        tokio::fs::create_dir_all(&dir).await.map_err(|e| io_err("cannot create", &dir, e))?;

        if source.is_none() && self.https_only {
            let mut urls = model.files.iter().flat_map(|f| std::iter::once(&f.url).chain(&f.mirrors));
            // An empty URL is a file the catalog says is here already.
            if let Some(url) = urls.find(|u| !u.is_empty() && !url_allowed(u)) {
                return Err(FetchError::NotHttps(url.clone()));
            }
        }
        let missing = self.missing(model).await?;
        if missing.is_empty() {
            return Ok(dir);
        }

        let mut needed = 0;
        for file in &missing {
            needed += file.bytes - self.have(&dir, file).await;
        }
        let free = fs4::available_space(&dir).map_err(|e| io_err("cannot read the free space of", &dir, e))?;
        if free < needed.saturating_add(self.reserve_bytes) {
            return Err(FetchError::DiskBudget { needed, free, reserve: self.reserve_bytes });
        }

        for file in missing {
            match source {
                Some(src) => self.download_stream(&dir, file, src, progress).await?,
                None => self.download(&dir, file, progress).await?,
            }
        }
        Ok(dir)
    }

    /// True when the file is on disk and matches. A file that is there but
    /// differs is deleted.
    async fn check_existing(&self, dir: &Path, file: &ModelFile) -> Result<bool, FetchError> {
        let path = dir.join(&file.name);
        let meta = match tokio::fs::metadata(&path).await {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(io_err("cannot read", &path, e)),
        };
        if meta.len() == file.bytes {
            if read_marker(dir, file).await.as_deref() == Some(marker_text(file, &meta).as_str()) {
                return Ok(true);
            }
            log::info!("checking the SHA-256 of {}", path.display());
            if hash_file(&path, u64::MAX).await? == file.sha256 {
                write_marker(dir, file).await;
                return Ok(true);
            }
        }
        log::warn!("{} does not match its pin; deleting it", path.display());
        remove(&path).await;
        remove(&marker_path(dir, file)).await;
        Ok(false)
    }

    /// Bytes of `file` already on disk that its download will keep.
    async fn have(&self, dir: &Path, file: &ModelFile) -> u64 {
        match read_sidecar(dir, file).await {
            Sidecar::Missing => part_len(dir, file).await.min(file.bytes),
            Sidecar::Invalid => 0,
            Sidecar::Valid(segs) if !self.segmented(file) => prefix(&segs),
            Sidecar::Valid(segs) if segs.len() == self.connections => fetched(&segs),
            Sidecar::Valid(_) => 0,
        }
    }

    /// Downloads `file` from its URL, then from each mirror in turn while
    /// one fails or sends wrong bytes. A partial file carries over from one
    /// URL to the next: each serves the same bytes, or the hash fails.
    async fn download(
        &self,
        dir: &Path,
        file: &ModelFile,
        progress: &(dyn Fn(&Progress) + Send + Sync),
    ) -> Result<(), FetchError> {
        if file.url.is_empty() {
            return Err(FetchError::Io(format!(
                "{} is not in {}, and the catalog gives no URL to fetch it from; put the file there",
                file.name,
                dir.display()
            )));
        }
        let urls: Vec<&String> = std::iter::once(&file.url).chain(&file.mirrors).collect();
        for (i, url) in urls.iter().enumerate() {
            let from: Cow<'_, ModelFile> = if i == 0 {
                Cow::Borrowed(file)
            } else {
                Cow::Owned(ModelFile { url: (*url).clone(), mirrors: Vec::new(), ..file.clone() })
            };
            match self.download_from(dir, &from, progress).await {
                Err(e @ (FetchError::Http(_) | FetchError::Mismatch { .. })) if i + 1 < urls.len() => {
                    log::warn!("{}: {e}; trying {}", file.name, urls[i + 1]);
                }
                done => return done,
            }
        }
        Ok(())
    }

    async fn download_from(
        &self,
        dir: &Path,
        file: &ModelFile,
        progress: &(dyn Fn(&Progress) + Send + Sync),
    ) -> Result<(), FetchError> {
        if self.segmented(file) {
            self.wait_while_paused(&file.name).await;
            match self.download_segments(dir, file, progress).await? {
                Segmented::Done => return Ok(()),
                Segmented::Fallback(why) => log::warn!("{}: {why}; downloading it in one stream", file.name),
            }
        }
        segments_to_prefix(dir, file).await?;
        let mut attempt = 0;
        loop {
            attempt += 1;
            self.wait_while_paused(&file.name).await;
            match self.download_once(dir, file, progress).await {
                Ok(()) => return Ok(()),
                // Network trouble resumes from the partial file; a mismatch
                // or a full disk won't fix itself.
                Err(e @ FetchError::Http(_)) if attempt < self.attempts => {
                    let wait = self.retry_delay * 2u32.saturating_pow(attempt - 1);
                    log::warn!("{}: {e}; retrying in {} s", file.name, wait.as_secs());
                    tokio::time::sleep(wait).await;
                }
                Err(e) => return Err(e),
            }
        }
    }

    async fn download_once(
        &self,
        dir: &Path,
        file: &ModelFile,
        progress: &(dyn Fn(&Progress) + Send + Sync),
    ) -> Result<(), FetchError> {
        let part = part_path(dir, file);
        let mut offset = part_len(dir, file).await;
        if offset > file.bytes {
            remove(&part).await;
            offset = 0;
        }

        let mut hasher = if offset > 0 { hash_prefix(&part, offset).await? } else { Sha256::new() };
        let mut done = offset;

        if offset < file.bytes {
            let mut request = self.client.get(&file.url);
            if offset > 0 {
                request = request.header(reqwest::header::RANGE, format!("bytes={offset}-"));
            }
            let mut response = request.send().await.map_err(|e| FetchError::Http(e.to_string()))?;
            let status = response.status();
            let mut out = if status == reqwest::StatusCode::PARTIAL_CONTENT && offset > 0 {
                let range =
                    response.headers().get(reqwest::header::CONTENT_RANGE).and_then(|v| v.to_str().ok()).unwrap_or("");
                if !range.starts_with(&format!("bytes {offset}-")) {
                    remove(&part).await;
                    return Err(FetchError::Http(format!("the server resumed at the wrong place ({range})")));
                }
                tokio::fs::OpenOptions::new().append(true).open(&part).await
            } else if status == reqwest::StatusCode::OK {
                // The server ignored the range: start over.
                hasher = Sha256::new();
                done = 0;
                tokio::fs::File::create(&part).await
            } else if status == reqwest::StatusCode::RANGE_NOT_SATISFIABLE {
                remove(&part).await;
                return Err(FetchError::Http("the server refused to resume; starting over".into()));
            } else {
                return Err(FetchError::Http(format!("HTTP {status} from {}", file.url)));
            }
            .map_err(|e| io_err("cannot write", &part, e))?;

            if let Some(len) = response.content_length() {
                if done + len != file.bytes {
                    drop(out);
                    remove(&part).await;
                    return Err(FetchError::Mismatch {
                        file: file.name.clone(),
                        reason: format!("the server has {} bytes, the pin says {}", done + len, file.bytes),
                    });
                }
            }

            loop {
                self.wait_while_paused(&file.name).await;
                let Some(chunk) = response.chunk().await.map_err(|e| FetchError::Http(e.to_string()))? else {
                    break;
                };
                done += chunk.len() as u64;
                if done > file.bytes {
                    drop(out);
                    remove(&part).await;
                    return Err(FetchError::Mismatch {
                        file: file.name.clone(),
                        reason: format!("longer than the pinned {} bytes", file.bytes),
                    });
                }
                hasher.update(&chunk);
                out.write_all(&chunk).await.map_err(|e| io_err("cannot write", &part, e))?;
                progress(&Progress { file: file.name.clone(), done, total: file.bytes });
            }
            out.sync_all().await.map_err(|e| io_err("cannot write", &part, e))?;
            if done < file.bytes {
                return Err(FetchError::Http(format!("the transfer stopped at {done} of {} bytes", file.bytes)));
            }
        }

        let digest = hex(&hasher.finalize());
        if digest != file.sha256 {
            remove(&part).await;
            return Err(FetchError::Mismatch { file: file.name.clone(), reason: format!("SHA-256 is {digest}") });
        }
        let path = dir.join(&file.name);
        tokio::fs::rename(&part, &path).await.map_err(|e| io_err("cannot rename", &part, e))?;
        write_marker(dir, file).await;
        progress(&Progress { file: file.name.clone(), done: file.bytes, total: file.bytes });
        Ok(())
    }

    /// Downloads `file` from `src` as one stream that resumes from the
    /// partial file, and tries again after a failure as a URL does.
    async fn download_stream(
        &self,
        dir: &Path,
        file: &ModelFile,
        src: &dyn StreamSource,
        progress: &(dyn Fn(&Progress) + Send + Sync),
    ) -> Result<(), FetchError> {
        // A download left in segments by a URL carries over as its prefix.
        segments_to_prefix(dir, file).await?;
        let mut attempt = 0;
        loop {
            attempt += 1;
            self.wait_while_paused(&file.name).await;
            match self.stream_once(dir, file, src, progress).await {
                Ok(()) => return Ok(()),
                Err(e @ FetchError::Http(_)) if attempt < self.attempts => {
                    let wait = self.retry_delay * 2u32.saturating_pow(attempt - 1);
                    log::warn!("{}: {e}; retrying in {} s", file.name, wait.as_secs());
                    tokio::time::sleep(wait).await;
                }
                Err(e) => return Err(e),
            }
        }
    }

    async fn stream_once(
        &self,
        dir: &Path,
        file: &ModelFile,
        src: &dyn StreamSource,
        progress: &(dyn Fn(&Progress) + Send + Sync),
    ) -> Result<(), FetchError> {
        let part = part_path(dir, file);
        let mut done = part_len(dir, file).await;
        if done > file.bytes {
            remove(&part).await;
            done = 0;
        }
        let mut hasher = if done > 0 { hash_prefix(&part, done).await? } else { Sha256::new() };
        if done < file.bytes {
            let failed = |e: String| FetchError::Http(format!("{}: {e}", src.name()));
            let mut stream = src.open(file, done).await?;
            let mut out = tokio::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&part)
                .await
                .map_err(|e| io_err("cannot write", &part, e))?;
            loop {
                self.wait_while_paused(&file.name).await;
                let chunk = match stream.next().await {
                    Ok(Some(chunk)) => chunk,
                    Ok(None) => break,
                    Err(e) => {
                        // What came before the break stays for the retry.
                        out.sync_all().await.map_err(|e| io_err("cannot write", &part, e))?;
                        return Err(failed(e));
                    }
                };
                done += chunk.len() as u64;
                if done > file.bytes {
                    drop(out);
                    remove(&part).await;
                    return Err(FetchError::Mismatch {
                        file: file.name.clone(),
                        reason: format!("longer than the pinned {} bytes", file.bytes),
                    });
                }
                hasher.update(&chunk);
                out.write_all(&chunk).await.map_err(|e| io_err("cannot write", &part, e))?;
                progress(&Progress { file: file.name.clone(), done, total: file.bytes });
            }
            out.sync_all().await.map_err(|e| io_err("cannot write", &part, e))?;
            if done < file.bytes {
                return Err(failed(format!("the stream stopped at {done} of {} bytes", file.bytes)));
            }
        }
        let digest = hex(&hasher.finalize());
        if digest != file.sha256 {
            remove(&part).await;
            return Err(FetchError::Mismatch { file: file.name.clone(), reason: format!("SHA-256 is {digest}") });
        }
        let path = dir.join(&file.name);
        tokio::fs::rename(&part, &path).await.map_err(|e| io_err("cannot rename", &part, e))?;
        write_marker(dir, file).await;
        progress(&Progress { file: file.name.clone(), done: file.bytes, total: file.bytes });
        Ok(())
    }

    /// Downloads `file` in segments, each over its own range request, then
    /// hashes the whole file. Segments retry on their own; one that keeps
    /// failing fails the file. A server that does not honour a range sends
    /// the file back to the single stream.
    async fn download_segments(
        &self,
        dir: &Path,
        file: &ModelFile,
        progress: &(dyn Fn(&Progress) + Send + Sync),
    ) -> Result<Segmented, FetchError> {
        let part = part_path(dir, file);
        let n = self.connections;
        let segs = match read_sidecar(dir, file).await {
            Sidecar::Valid(segs) if segs.len() == n => segs,
            Sidecar::Missing => {
                // A prefix left by the single stream carries over.
                let mut have = part_len(dir, file).await;
                if have > file.bytes {
                    remove(&part).await;
                    have = 0;
                }
                layout(file.bytes, n, have)
            }
            _ => {
                log::info!("{}: the saved segments do not fit {n} segments of this pin; starting over", file.name);
                remove(&part).await;
                layout(file.bytes, n, 0)
            }
        };
        // The sidecar first: without it the partial file reads as a plain
        // prefix, which it no longer is once it has its full length.
        write_sidecar(dir, file, &segs).await?;
        let out = tokio::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(&part)
            .await
            .map_err(|e| io_err("cannot write", &part, e))?;
        out.set_len(file.bytes).await.map_err(|e| io_err("cannot write", &part, e))?;

        let next: Arc<[AtomicU64]> = segs.iter().map(|s| AtomicU64::new(s.next)).collect();
        let writes = Arc::new(RwLock::new(()));
        let mut tasks = JoinSet::new();
        for (index, s) in segs.iter().enumerate().filter(|(_, s)| s.next < s.end) {
            let job = SegmentJob {
                client: self.client.clone(),
                url: file.url.clone(),
                part: part.clone(),
                name: file.name.clone(),
                size: file.bytes,
                end: s.end,
                index,
                next: next.clone(),
                pause: self.pause.clone(),
                attempts: self.attempts,
                retry_delay: self.retry_delay,
                writes: writes.clone(),
            };
            tasks.spawn(job.run());
        }
        if !tasks.is_empty() {
            let left = file.bytes - fetched(&segs);
            log::info!("{}: fetching {} over {} range requests at once", file.name, gb(left), tasks.len());
        }

        let now = || -> Vec<Segment> {
            segs.iter().zip(next.iter()).map(|(s, at)| Segment { next: at.load(Ordering::SeqCst), ..*s }).collect()
        };
        let mut saved = segs.clone();
        let mut paused = false;
        let ended = loop {
            let stop = match tokio::time::timeout(self.save_every, tasks.join_next()).await {
                Ok(None) => Some(Ok(())),
                Ok(Some(Ok(Ok(())))) | Err(_) => None,
                Ok(Some(Ok(Err(end)))) => Some(Err(end)),
                Ok(Some(Err(e))) => {
                    Some(Err(SegmentEnd::Failed(FetchError::Io(format!("{}: a segment stopped: {e}", file.name)))))
                }
            };
            if let Some(stop) = stop {
                break stop;
            }
            self.note_pause(&mut paused, &file.name);
            let segs_now = now();
            if segs_now != saved {
                save_segments(dir, file, &out, &segs_now).await?;
                let done = fetched(&segs_now);
                // The last report comes once the file checks out.
                if done < file.bytes {
                    progress(&Progress { file: file.name.clone(), done, total: file.bytes });
                }
                saved = segs_now;
            }
        };
        tasks.abort_all();
        while tasks.join_next().await.is_some() {}
        // A write handed to the blocking pool finishes even when its task is
        // aborted; wait for any such write before the last save.
        let _quiet = writes.write().await;
        let segs_now = now();

        match ended {
            Ok(()) => {}
            Err(SegmentEnd::Failed(e @ FetchError::Mismatch { .. })) => {
                drop(out);
                remove(&part).await;
                remove(&sidecar_path(dir, file)).await;
                return Err(e);
            }
            Err(end) => {
                // Keep what came, for the next try or for the single stream.
                if let Err(e) = save_segments(dir, file, &out, &segs_now).await {
                    log::warn!("{}: {e}", file.name);
                }
                return match end {
                    SegmentEnd::Fallback(why) => Ok(Segmented::Fallback(why)),
                    SegmentEnd::Failed(e) => Err(e),
                };
            }
        }

        // Every byte is on disk; saved, a restart only hashes again.
        if segs_now != saved {
            save_segments(dir, file, &out, &segs_now).await?;
        }
        drop(out);
        log::info!("checking the SHA-256 of {}", part.display());
        let size = tokio::fs::metadata(&part).await.map_err(|e| io_err("cannot read", &part, e))?.len();
        let digest = hash_file(&part, u64::MAX).await?;
        if size != file.bytes || digest != file.sha256 {
            remove(&part).await;
            remove(&sidecar_path(dir, file)).await;
            let reason = if size != file.bytes {
                format!("{size} bytes, the pin says {}", file.bytes)
            } else {
                format!("SHA-256 is {digest}")
            };
            return Err(FetchError::Mismatch { file: file.name.clone(), reason });
        }
        // Without the sidecar a whole partial file reads as complete, which
        // it now is.
        remove(&sidecar_path(dir, file)).await;
        let path = dir.join(&file.name);
        tokio::fs::rename(&part, &path).await.map_err(|e| io_err("cannot rename", &part, e))?;
        write_marker(dir, file).await;
        progress(&Progress { file: file.name.clone(), done: file.bytes, total: file.bytes });
        Ok(Segmented::Done)
    }
}

/// How a download in segments ended, when it did not fail.
enum Segmented {
    Done,
    /// The server did not honour a range; the reason.
    Fallback(String),
}

/// Why a segment stopped for good.
enum SegmentEnd {
    /// The server did not honour the range: the file goes to the single
    /// stream.
    Fallback(String),
    Failed(FetchError),
}

/// How one request for a segment ended, short of all its bytes.
enum Attempt {
    Retry(String),
    End(SegmentEnd),
}

fn fallback(why: String) -> Attempt {
    Attempt::End(SegmentEnd::Fallback(why))
}

/// One segment's download, run as a task of its own with its own handle on
/// the partial file. It records its progress in `next[index]` after each
/// write.
struct SegmentJob {
    client: reqwest::Client,
    url: String,
    part: PathBuf,
    name: String,
    /// The whole file's pinned size.
    size: u64,
    /// Where this segment ends, exclusive.
    end: u64,
    index: usize,
    next: Arc<[AtomicU64]>,
    pause: Option<watch::Receiver<bool>>,
    attempts: u32,
    retry_delay: Duration,
    /// Each write holds a read lock until it is on disk.
    writes: Arc<RwLock<()>>,
}

impl SegmentJob {
    fn next(&self) -> u64 {
        self.next[self.index].load(Ordering::SeqCst)
    }

    async fn run(self) -> Result<(), SegmentEnd> {
        let out = tokio::fs::OpenOptions::new()
            .write(true)
            .open(&self.part)
            .await
            .map_err(|e| SegmentEnd::Failed(io_err("cannot write", &self.part, e)))?;
        let out = Arc::new(out.into_std().await);
        let mut failures = 0;
        loop {
            wait_unpaused(self.pause.as_ref()).await;
            let before = self.next();
            let why = match self.fetch(&out).await {
                Ok(()) => return Ok(()),
                Err(Attempt::End(end)) => return Err(end),
                Err(Attempt::Retry(why)) => why,
            };
            // Failures count only while no bytes come.
            failures = if self.next() > before { 1 } else { failures + 1 };
            let what = format!("{}: bytes {}-{}", self.name, self.next(), self.end - 1);
            if failures >= self.attempts {
                return Err(SegmentEnd::Failed(FetchError::Http(format!("{what}: {why}; giving up"))));
            }
            let wait = self.retry_delay * 2u32.saturating_pow(failures - 1);
            log::warn!("{what}: {why}; retrying in {} s", wait.as_secs());
            tokio::time::sleep(wait).await;
        }
    }

    /// One range request for the rest of the segment.
    async fn fetch(&self, out: &Arc<std::fs::File>) -> Result<(), Attempt> {
        let from = self.next();
        let last = self.end - 1;
        let mut response = self
            .client
            .get(&self.url)
            .header(reqwest::header::RANGE, format!("bytes={from}-{last}"))
            .send()
            .await
            .map_err(|e| Attempt::Retry(e.to_string()))?;
        let status = response.status();
        if status == reqwest::StatusCode::OK || status == reqwest::StatusCode::RANGE_NOT_SATISFIABLE {
            return Err(fallback(format!("the server answered {status} to a range request")));
        }
        if status != reqwest::StatusCode::PARTIAL_CONTENT {
            return Err(Attempt::Retry(format!("HTTP {status} from {}", self.url)));
        }
        let range = response.headers().get(reqwest::header::CONTENT_RANGE).and_then(|v| v.to_str().ok()).unwrap_or("");
        match content_range(range, from, last, self.size) {
            RangeCheck::Matches => {}
            RangeCheck::OtherSize(size) => {
                return Err(Attempt::End(SegmentEnd::Failed(FetchError::Mismatch {
                    file: self.name.clone(),
                    reason: format!("the server has {size} bytes, the pin says {}", self.size),
                })))
            }
            RangeCheck::Wrong => return Err(fallback(format!("the server sent {range:?} for bytes {from}-{last}"))),
        }
        if response.content_length().is_some_and(|len| len != self.end - from) {
            return Err(fallback(format!("the server's length does not match bytes {from}-{last}")));
        }

        let mut pos = from;
        let mut buf = Vec::with_capacity(WRITE_BLOCK);
        let broke = loop {
            wait_unpaused(self.pause.as_ref()).await;
            match response.chunk().await {
                Ok(Some(chunk)) => {
                    if pos + (buf.len() + chunk.len()) as u64 > self.end {
                        return Err(fallback(format!("the server sent more than bytes {from}-{last}")));
                    }
                    buf.extend_from_slice(&chunk);
                    if buf.len() >= WRITE_BLOCK {
                        pos =
                            self.write(out, pos, std::mem::replace(&mut buf, Vec::with_capacity(WRITE_BLOCK))).await?;
                    }
                }
                Ok(None) => break None,
                Err(e) => break Some(e.to_string()),
            }
        };
        // What came before a broken connection is kept.
        if !buf.is_empty() {
            pos = self.write(out, pos, buf).await?;
        }
        match broke {
            Some(why) => Err(Attempt::Retry(why)),
            None if pos < self.end => {
                Err(Attempt::Retry(format!("the transfer stopped at {pos}, short of bytes {from}-{last}")))
            }
            None => Ok(()),
        }
    }

    /// Writes `buf` at `pos` and records the segment as that far along.
    async fn write(&self, out: &Arc<std::fs::File>, pos: u64, buf: Vec<u8>) -> Result<u64, Attempt> {
        let guard = self.writes.clone().read_owned().await;
        let f = out.clone();
        let len = buf.len() as u64;
        let written = tokio::task::spawn_blocking(move || {
            let _guard = guard;
            let mut w: &std::fs::File = &f;
            w.seek(SeekFrom::Start(pos))?;
            w.write_all(&buf)
        })
        .await;
        let failed = match written {
            Ok(Ok(())) => {
                self.next[self.index].store(pos + len, Ordering::SeqCst);
                return Ok(pos + len);
            }
            Ok(Err(e)) => io_err("cannot write", &self.part, e),
            Err(e) => FetchError::Io(e.to_string()),
        };
        Err(Attempt::End(SegmentEnd::Failed(failed)))
    }
}

async fn wait_unpaused(pause: Option<&watch::Receiver<bool>>) {
    let Some(rx) = pause else { return };
    // A dropped sender means no more pauses.
    let _ = rx.clone().wait_for(|paused| !*paused).await;
}

enum RangeCheck {
    Matches,
    /// The range is right but the server's file has another size.
    OtherSize(u64),
    Wrong,
}

/// Checks a Content-Range header against bytes `first..=last` of a file of
/// `size` bytes.
fn content_range(header: &str, first: u64, last: u64, size: u64) -> RangeCheck {
    let Some((range, total)) = header.trim().strip_prefix("bytes ").and_then(|r| r.split_once('/')) else {
        return RangeCheck::Wrong;
    };
    if range != format!("{first}-{last}") {
        return RangeCheck::Wrong;
    }
    match total.parse::<u64>() {
        Ok(t) if t == size => RangeCheck::Matches,
        Ok(t) => RangeCheck::OtherSize(t),
        Err(_) if total == "*" => RangeCheck::Matches,
        Err(_) => RangeCheck::Wrong,
    }
}

/// Bytes `start..end` of a file downloaded in segments, of which
/// `start..next` are on disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Segment {
    start: u64,
    end: u64,
    next: u64,
}

/// A `bytes`-long file split `n` ways in near-equal segments, each as far
/// along as a plain prefix of `have` bytes takes it.
fn layout(bytes: u64, n: usize, have: u64) -> Vec<Segment> {
    let cut = |k: usize| (u128::from(bytes) * k as u128 / n as u128) as u64;
    (0..n)
        .map(|k| {
            let (start, end) = (cut(k), cut(k + 1));
            Segment { start, end, next: have.clamp(start, end) }
        })
        .collect()
}

/// Bytes on disk across the segments.
fn fetched(segs: &[Segment]) -> u64 {
    segs.iter().map(|s| s.next - s.start).sum()
}

/// Bytes on disk from the file's start up to its first gap.
fn prefix(segs: &[Segment]) -> u64 {
    segs.iter().find(|s| s.next < s.end).map_or_else(|| segs.last().map_or(0, |s| s.end), |s| s.next)
}

/// The sidecar beside a partial file downloaded in segments. While it is
/// there, the partial file has its full length and holds the bytes the
/// sidecar lists; without it, the partial file is a plain prefix.
fn sidecar_path(dir: &Path, file: &ModelFile) -> PathBuf {
    dir.join(format!("{}.segments", file.name))
}

/// The sidecar's first line ties it to the pin: a new size or hash starts
/// over. Each further line is one segment: start, end and how far it got.
fn sidecar_text(file: &ModelFile, segs: &[Segment]) -> String {
    let mut text = format!("6529-ai segments v1 {} {}\n", file.bytes, file.sha256);
    for s in segs {
        let _ = writeln!(text, "{} {} {}", s.start, s.end, s.next);
    }
    text
}

enum Sidecar {
    Missing,
    /// Unreadable, for another pin, not the layout for its count, or beside
    /// a partial file that is missing or too long.
    Invalid,
    Valid(Vec<Segment>),
}

/// The most of a sidecar or a marker the fetcher reads. It writes far
/// less: a marker is one line, and a sidecar a line for each of at most
/// 64 segments, under 5 KiB.
const MAX_BOOKKEEPING_BYTES: u64 = 64 * 1024;

/// Reads a file the fetcher keeps for its own work, refusing one longer
/// than any it writes.
fn read_small(path: &Path) -> std::io::Result<String> {
    let mut text = String::new();
    std::fs::File::open(path)?.take(MAX_BOOKKEEPING_BYTES + 1).read_to_string(&mut text)?;
    if text.len() as u64 > MAX_BOOKKEEPING_BYTES {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "longer than the fetcher writes"));
    }
    Ok(text)
}

async fn read_sidecar(dir: &Path, file: &ModelFile) -> Sidecar {
    let path = sidecar_path(dir, file);
    let text = match tokio::task::spawn_blocking(move || read_small(&path)).await {
        Ok(Ok(t)) => t,
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => return Sidecar::Missing,
        _ => return Sidecar::Invalid,
    };
    let part_fits = matches!(tokio::fs::metadata(part_path(dir, file)).await, Ok(m) if m.len() <= file.bytes);
    match parse_sidecar(&text, file) {
        Some(segs) if part_fits => Sidecar::Valid(segs),
        _ => Sidecar::Invalid,
    }
}

fn parse_sidecar(text: &str, file: &ModelFile) -> Option<Vec<Segment>> {
    let mut lines = text.lines();
    let mut head = sidecar_text(file, &[]);
    head.pop();
    if lines.next()? != head {
        return None;
    }
    let mut segs = Vec::new();
    for line in lines {
        let mut nums = line.split(' ').map(|w| w.parse::<u64>().ok());
        let (Some(Some(start)), Some(Some(end)), Some(Some(next)), None) =
            (nums.next(), nums.next(), nums.next(), nums.next())
        else {
            return None;
        };
        segs.push(Segment { start, end, next });
    }
    let fits = layout(file.bytes, segs.len(), 0)
        .iter()
        .zip(&segs)
        .all(|(want, s)| s.start == want.start && s.end == want.end && (s.start..=s.end).contains(&s.next));
    (!segs.is_empty() && fits).then_some(segs)
}

/// Writes the sidecar through a temporary file, so a crash leaves the old
/// one or the new one whole.
async fn write_sidecar(dir: &Path, file: &ModelFile, segs: &[Segment]) -> Result<(), FetchError> {
    let path = sidecar_path(dir, file);
    let tmp = dir.join(format!("{}.segments.tmp", file.name));
    let mut f = tokio::fs::File::create(&tmp).await.map_err(|e| io_err("cannot write", &tmp, e))?;
    f.write_all(sidecar_text(file, segs).as_bytes()).await.map_err(|e| io_err("cannot write", &tmp, e))?;
    f.sync_all().await.map_err(|e| io_err("cannot write", &tmp, e))?;
    drop(f);
    tokio::fs::rename(&tmp, &path).await.map_err(|e| io_err("cannot rename", &tmp, e))
}

/// Saves how far the segments got. `segs` was read before this call and the
/// partial file's data is synced first, so the sidecar never claims bytes
/// the disk may not have.
async fn save_segments(
    dir: &Path,
    file: &ModelFile,
    out: &tokio::fs::File,
    segs: &[Segment],
) -> Result<(), FetchError> {
    out.sync_data().await.map_err(|e| io_err("cannot write", &part_path(dir, file), e))?;
    write_sidecar(dir, file, segs).await
}

/// Turns a partial file left in segments into the plain prefix the single
/// stream resumes from: the bytes before its first gap.
async fn segments_to_prefix(dir: &Path, file: &ModelFile) -> Result<(), FetchError> {
    let part = part_path(dir, file);
    let (have, count) = match read_sidecar(dir, file).await {
        Sidecar::Missing => return Ok(()),
        Sidecar::Invalid => (0, 0),
        Sidecar::Valid(segs) => (prefix(&segs).min(part_len(dir, file).await), segs.len()),
    };
    if have > 0 {
        // The sidecar shrinks to the prefix before the file does, so a crash
        // between the two leaves them in agreement.
        write_sidecar(dir, file, &layout(file.bytes, count, have)).await?;
        let f = tokio::fs::OpenOptions::new()
            .write(true)
            .open(&part)
            .await
            .map_err(|e| io_err("cannot write", &part, e))?;
        f.set_len(have).await.map_err(|e| io_err("cannot write", &part, e))?;
        f.sync_all().await.map_err(|e| io_err("cannot write", &part, e))?;
    } else {
        remove(&part).await;
    }
    remove(&sidecar_path(dir, file)).await;
    Ok(())
}

fn part_path(dir: &Path, file: &ModelFile) -> PathBuf {
    dir.join(format!("{}.part", file.name))
}

async fn part_len(dir: &Path, file: &ModelFile) -> u64 {
    tokio::fs::metadata(part_path(dir, file)).await.map(|m| m.len()).unwrap_or(0)
}

/// A file next to each verified model file records its hash, size and
/// modification time, so a restart doesn't re-hash hundreds of gigabytes. Any
/// change to the size or time sends the file back through the full check.
fn marker_path(dir: &Path, file: &ModelFile) -> PathBuf {
    dir.join(format!("{}.verified", file.name))
}

fn marker_text(file: &ModelFile, meta: &std::fs::Metadata) -> String {
    let mtime = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_nanos());
    match mtime {
        Some(ns) => format!("{} {} {ns}", file.sha256, file.bytes),
        // Without a modification time there is nothing to trust; a value that
        // never matches forces the full check.
        None => String::from("unknown"),
    }
}

async fn read_marker(dir: &Path, file: &ModelFile) -> Option<String> {
    let path = marker_path(dir, file);
    tokio::task::spawn_blocking(move || read_small(&path)).await.ok()?.ok().map(|s| s.trim().to_string())
}

async fn write_marker(dir: &Path, file: &ModelFile) {
    let Ok(meta) = tokio::fs::metadata(dir.join(&file.name)).await else { return };
    let _ = tokio::fs::write(marker_path(dir, file), marker_text(file, &meta)).await;
}

async fn remove(path: &Path) {
    let _ = tokio::fs::remove_file(path).await;
}

/// SHA-256 of the first `limit` bytes of a file, as lowercase hex.
async fn hash_file(path: &Path, limit: u64) -> Result<String, FetchError> {
    Ok(hex(&hash_prefix(path, limit).await?.finalize()))
}

/// The hasher state after the first `limit` bytes of a file. Hashing is CPU
/// work, so it runs off the async threads.
async fn hash_prefix(path: &Path, limit: u64) -> Result<Sha256, FetchError> {
    let p = path.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let f = std::fs::File::open(&p).map_err(|e| io_err("cannot read", &p, e))?;
        let mut reader = f.take(limit);
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; 1 << 20];
        loop {
            let n = reader.read(&mut buf).map_err(|e| io_err("cannot read", &p, e))?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
        }
        Ok(hasher)
    })
    .await
    .map_err(|e| FetchError::Io(e.to_string()))?
}

/// Lowercase hex.
pub fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push(DIGITS[usize::from(b >> 4)] as char);
        s.push(DIGITS[usize::from(b & 15)] as char);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use ai_types::{Engine, Modality};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use tokio::io::AsyncReadExt;
    use tokio::net::{TcpListener, TcpStream};

    impl Fetcher {
        /// Plain HTTP, for the fake server below; tests have no network.
        fn for_tests(models_dir: PathBuf, reserve: u64) -> Fetcher {
            let mut f = Fetcher::build(models_dir, reserve, false).unwrap();
            f.retry_delay = Duration::from_millis(10);
            f.save_every = Duration::from_millis(20);
            f
        }

        /// Splits every file `n` ways, however small.
        fn in_segments(mut self, n: usize) -> Fetcher {
            self.connections = n;
            self.segment_min_bytes = 1;
            self
        }
    }

    /// How the fake server answers.
    #[derive(Clone, Copy, Default)]
    struct Behaviour {
        /// Cut the first transfer short after this many bytes.
        cut_first_after: Option<usize>,
        /// Cut the first range that starts at `.0` short after `.1` bytes.
        cut_at: Option<(usize, usize)>,
        /// Answer every request with 200 and the whole body.
        ignore_range: bool,
        /// Answer a range with a Content-Range one byte off.
        wrong_range: bool,
        /// Hold the first `gather` requests until all of them have come
        /// (or 5 s pass), so they are open at once.
        gather: usize,
    }

    /// A tiny HTTP server that serves one body, honours Range (open or
    /// closed) unless told not to, can cut a transfer short, and serves
    /// connections at once.
    struct FakeServer {
        url: String,
        requests: Arc<AtomicUsize>,
        /// Each request's range: "" for none, "S" for "S-", "S-E" for "S-E".
        ranges: Arc<Mutex<Vec<String>>>,
        /// The most connections open at once.
        max_open: Arc<AtomicUsize>,
    }

    #[derive(Clone)]
    struct Shared {
        body: Arc<Vec<u8>>,
        how: Behaviour,
        requests: Arc<AtomicUsize>,
        ranges: Arc<Mutex<Vec<String>>>,
        open: Arc<AtomicUsize>,
        max_open: Arc<AtomicUsize>,
        cut_used: Arc<AtomicBool>,
    }

    async fn fake_server(body: Vec<u8>, cut_first_after: Option<usize>) -> FakeServer {
        fake_server_with(body, Behaviour { cut_first_after, ..Behaviour::default() }).await
    }

    async fn fake_server_with(body: Vec<u8>, how: Behaviour) -> FakeServer {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/model.bin", listener.local_addr().unwrap());
        let shared = Shared {
            body: Arc::new(body),
            how,
            requests: Arc::new(AtomicUsize::new(0)),
            ranges: Arc::new(Mutex::new(Vec::new())),
            open: Arc::new(AtomicUsize::new(0)),
            max_open: Arc::new(AtomicUsize::new(0)),
            cut_used: Arc::new(AtomicBool::new(false)),
        };
        let server = FakeServer {
            url,
            requests: shared.requests.clone(),
            ranges: shared.ranges.clone(),
            max_open: shared.max_open.clone(),
        };
        tokio::spawn(async move {
            loop {
                let Ok((sock, _)) = listener.accept().await else { return };
                let n = shared.requests.fetch_add(1, Ordering::SeqCst);
                let open = shared.open.fetch_add(1, Ordering::SeqCst) + 1;
                shared.max_open.fetch_max(open, Ordering::SeqCst);
                let s = shared.clone();
                tokio::spawn(async move {
                    serve_one(sock, n, &s).await;
                    s.open.fetch_sub(1, Ordering::SeqCst);
                });
            }
        });
        server
    }

    async fn serve_one(mut sock: TcpStream, n: usize, s: &Shared) {
        let mut head = Vec::new();
        let mut byte = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            if sock.read(&mut byte).await.unwrap_or(0) == 0 {
                break;
            }
            head.push(byte[0]);
        }
        let head = String::from_utf8_lossy(&head).to_lowercase();
        let range = head.lines().find_map(|l| l.strip_prefix("range: bytes=")).and_then(|r| {
            let (a, b) = r.trim().split_once('-')?;
            Some((a.parse::<usize>().ok()?, b.parse::<usize>().ok()))
        });
        s.ranges.lock().unwrap().push(match range {
            Some((a, Some(b))) => format!("{a}-{b}"),
            Some((a, None)) => a.to_string(),
            None => String::new(),
        });
        let how = s.how;
        if n < how.gather {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
            while s.ranges.lock().unwrap().len() < how.gather && tokio::time::Instant::now() < deadline {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }
        let len = s.body.len();
        let (reply, from, to) = match range {
            Some((a, b)) if !how.ignore_range && a < len => {
                let to = b.map_or(len, |b| (b + 1).min(len));
                let off = usize::from(how.wrong_range);
                let reply = format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {}-{}/{len}\r\nConnection: close\r\n\r\n",
                    to - a,
                    a + off,
                    to - 1 + off
                );
                (reply, a, to)
            }
            _ => (format!("HTTP/1.1 200 OK\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n"), 0, len),
        };
        let mut payload = &s.body[from..to];
        if n == 0 {
            if let Some(cut) = how.cut_first_after {
                payload = &payload[..cut];
            }
        }
        if let Some((at, cut)) = how.cut_at {
            if range.is_some() && from == at && !s.cut_used.swap(true, Ordering::SeqCst) {
                payload = &payload[..cut];
            }
        }
        let _ = sock.write_all(reply.as_bytes()).await;
        let _ = sock.write_all(payload).await;
        let _ = sock.shutdown().await;
    }

    fn model(url: &str, body: &[u8]) -> ModelDescriptor {
        ModelDescriptor {
            id: "m".into(),
            engine: Engine::LlamaCpp,
            modality: Modality::Chat,
            license: "MIT".into(),
            files: vec![ModelFile {
                name: "model.bin".into(),
                url: url.into(),
                mirrors: Vec::new(),
                sha256: hex(&Sha256::digest(body)),
                bytes: body.len() as u64,
                role: "model".into(),
            }],
        }
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ai-models-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn body() -> Vec<u8> {
        (0..200_000u32).map(|i| (i * 7 % 251) as u8).collect()
    }

    fn quiet(_: &Progress) {}

    /// The ranges `n` segments of the test body ask for.
    fn segment_ranges(n: usize) -> Vec<String> {
        layout(body().len() as u64, n, 0).iter().map(|s| format!("{}-{}", s.start, s.end - 1)).collect()
    }

    fn sorted(mut v: Vec<String>) -> Vec<String> {
        v.sort();
        v
    }

    /// Bytes asked for by closed ranges such as "S-E".
    fn bytes_asked(ranges: &[String]) -> u64 {
        ranges
            .iter()
            .map(|r| {
                let (a, b) = r.split_once('-').unwrap();
                b.parse::<u64>().unwrap() + 1 - a.parse::<u64>().unwrap()
            })
            .sum()
    }

    fn leftovers(model_dir: &Path) -> Vec<String> {
        ["model.bin.part", "model.bin.segments", "model.bin.segments.tmp"]
            .into_iter()
            .filter(|f| model_dir.join(f).exists())
            .map(String::from)
            .collect()
    }

    #[tokio::test]
    async fn a_file_with_no_url_is_used_when_there_and_never_fetched() {
        let dir = temp_dir("no-url");
        let f = Fetcher::for_tests(dir.clone(), 0);
        let body = body();
        let m = model("", &body);
        let missing = f.ensure(&m, &quiet).await.unwrap_err().to_string();
        assert!(missing.contains("model.bin is not in") && missing.contains("put the file there"), "{missing}");
        let model_dir = f.model_dir("m");
        std::fs::create_dir_all(&model_dir).unwrap();
        std::fs::write(model_dir.join("model.bin"), &body).unwrap();
        assert_eq!(f.ensure(&m, &quiet).await.unwrap(), model_dir);
        assert!(model_dir.join("model.bin.verified").exists(), "its SHA-256 was checked");
        // A file that differs from its pin is deleted, as any is, and asked for again.
        std::fs::write(model_dir.join("model.bin"), vec![0u8; body.len()]).unwrap();
        std::fs::remove_file(model_dir.join("model.bin.verified")).unwrap();
        assert!(f.ensure(&m, &quiet).await.is_err());
        assert!(!model_dir.join("model.bin").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_model_named_like_a_drive_stays_in_the_models_folder() {
        let dir = temp_dir("drive-name");
        let f = Fetcher::for_tests(dir.clone(), 0);
        for id in ["Q:", "Q:x", "q:..", "qwen3:4b", "a@b:c"] {
            let d = f.model_dir(id);
            assert_eq!(d.parent(), Some(dir.as_path()), "{id} gives {}", d.display());
            assert!(d.file_name().is_some_and(|n| !n.is_empty()), "{id}");
        }
        assert_eq!(folder_name("qwen3-4b"), "qwen3-4b");
        // Whoever writes the index names the model. On Windows `Q:x` is a
        // path on drive Q; the files must land in the models folder.
        let body = body();
        let server = fake_server(body.clone(), None).await;
        let mut m = model(&server.url, &body);
        m.id = "Q:x".into();
        let got = f.ensure(&m, &quiet).await.unwrap();
        assert!(got.starts_with(&dir), "{}", got.display());
        assert_eq!(std::fs::read(got.join("model.bin")).unwrap(), body);
    }

    #[tokio::test]
    async fn a_large_file_downloads_in_segments_at_once() {
        let body = body();
        let server = fake_server_with(body.clone(), Behaviour { gather: 8, ..Behaviour::default() }).await;
        let dir = temp_dir("segments");
        let f = Fetcher::for_tests(dir.clone(), 0).in_segments(8);
        let seen = Mutex::new(Vec::new());
        let record = |p: &Progress| seen.lock().unwrap().push(p.done);
        let model_dir = f.ensure(&model(&server.url, &body), &record).await.unwrap();
        assert_eq!(std::fs::read(model_dir.join("model.bin")).unwrap(), body);
        assert_eq!(sorted(server.ranges.lock().unwrap().clone()), sorted(segment_ranges(8)));
        assert_eq!(server.max_open.load(Ordering::SeqCst), 8, "all eight segments at once");
        assert_eq!(leftovers(&model_dir), Vec::<String>::new());
        assert!(model_dir.join("model.bin.verified").exists());
        // Progress sums the segments, never goes back, and ends whole.
        let seen = seen.into_inner().unwrap();
        assert!(seen.windows(2).all(|w| w[0] <= w[1]), "{seen:?}");
        assert_eq!(seen.last(), Some(&(body.len() as u64)));
        // The marker vouches for it afterwards: no request.
        f.ensure(&model(&server.url, &body), &quiet).await.unwrap();
        assert_eq!(server.requests.load(Ordering::SeqCst), 8);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_cut_segment_resumes_from_its_own_offset() {
        let body = body();
        // Segment 3 of 8 is bytes 75000-99999.
        let how = Behaviour { cut_at: Some((75_000, 7_000)), ..Behaviour::default() };
        let server = fake_server_with(body.clone(), how).await;
        let dir = temp_dir("segment-cut");
        let f = Fetcher::for_tests(dir.clone(), 0).in_segments(8);
        let model_dir = f.ensure(&model(&server.url, &body), &quiet).await.unwrap();
        assert_eq!(std::fs::read(model_dir.join("model.bin")).unwrap(), body);
        let mut want = segment_ranges(8);
        want.push("82000-99999".into());
        assert_eq!(sorted(server.ranges.lock().unwrap().clone()), sorted(want));
        assert_eq!(leftovers(&model_dir), Vec::<String>::new());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_second_run_resumes_each_segment_from_the_sidecar() {
        let body = body();
        let how = Behaviour { cut_at: Some((75_000, 7_000)), gather: 8, ..Behaviour::default() };
        let server = fake_server_with(body.clone(), how).await;
        let dir = temp_dir("segment-sidecar");
        let m = model(&server.url, &body);
        // The first run gives up at the first cut.
        let mut first = Fetcher::for_tests(dir.clone(), 0).in_segments(8);
        first.attempts = 1;
        let e = first.ensure(&m, &quiet).await.unwrap_err();
        assert!(matches!(e, FetchError::Http(_)), "{e}");
        assert!(e.to_string().contains("model.bin: bytes 82000-99999"), "{e}");
        let model_dir = first.model_dir("m");
        assert!(!model_dir.join("model.bin").exists());
        let Sidecar::Valid(saved) = read_sidecar(&model_dir, &m.files[0]).await else { panic!("no usable sidecar") };
        assert_eq!(saved.len(), 8);
        assert_eq!(saved[3].next, 82_000, "the cut segment kept the 7000 bytes it got");
        let missing = body.len() as u64 - fetched(&saved);
        let before = server.ranges.lock().unwrap().len();
        assert_eq!(before, 8);

        // The second run asks only for what the sidecar says is missing.
        Fetcher::for_tests(dir.clone(), 0).in_segments(8).ensure(&m, &quiet).await.unwrap();
        assert_eq!(std::fs::read(model_dir.join("model.bin")).unwrap(), body);
        let again = server.ranges.lock().unwrap()[before..].to_vec();
        assert!(again.contains(&"82000-99999".to_string()), "{again:?}");
        assert!(!again.contains(&"75000-99999".to_string()), "{again:?}");
        assert_eq!(bytes_asked(&again), missing, "{again:?}");
        assert_eq!(leftovers(&model_dir), Vec::<String>::new());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_sidecar_for_another_segment_count_starts_over() {
        let body = body();
        // Segment 1 of 4 is bytes 50000-99999.
        let how = Behaviour { cut_at: Some((50_000, 5_000)), gather: 4, ..Behaviour::default() };
        let server = fake_server_with(body.clone(), how).await;
        let dir = temp_dir("segment-count");
        let m = model(&server.url, &body);
        let mut first = Fetcher::for_tests(dir.clone(), 0).in_segments(4);
        first.attempts = 1;
        first.ensure(&m, &quiet).await.unwrap_err();
        let model_dir = first.model_dir("m");
        assert!(matches!(read_sidecar(&model_dir, &m.files[0]).await, Sidecar::Valid(s) if s.len() == 4));
        let before = server.ranges.lock().unwrap().len();
        Fetcher::for_tests(dir.clone(), 0).in_segments(8).ensure(&m, &quiet).await.unwrap();
        assert_eq!(std::fs::read(model_dir.join("model.bin")).unwrap(), body);
        let again = server.ranges.lock().unwrap()[before..].to_vec();
        assert_eq!(sorted(again), sorted(segment_ranges(8)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn the_single_stream_resumes_segments_from_their_first_gap() {
        let body = body();
        // Segment 0 stops at 9000; whatever the others got lies past a gap.
        let how = Behaviour { cut_at: Some((0, 9_000)), gather: 8, ..Behaviour::default() };
        let server = fake_server_with(body.clone(), how).await;
        let dir = temp_dir("segment-prefix");
        let m = model(&server.url, &body);
        let mut first = Fetcher::for_tests(dir.clone(), 0).in_segments(8);
        first.attempts = 1;
        first.ensure(&m, &quiet).await.unwrap_err();
        let before = server.ranges.lock().unwrap().len();
        // One connection now: the file resumes as one stream at 9000.
        let f = Fetcher::for_tests(dir.clone(), 0).with_connections(1);
        let model_dir = f.ensure(&m, &quiet).await.unwrap();
        assert_eq!(std::fs::read(model_dir.join("model.bin")).unwrap(), body);
        assert_eq!(server.ranges.lock().unwrap()[before..], ["9000"]);
        assert_eq!(leftovers(&model_dir), Vec::<String>::new());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_server_that_ignores_range_gets_the_single_stream() {
        for (tag, how) in [
            ("ignore", Behaviour { ignore_range: true, gather: 8, ..Behaviour::default() }),
            ("wrong", Behaviour { wrong_range: true, gather: 8, ..Behaviour::default() }),
        ] {
            let body = body();
            let server = fake_server_with(body.clone(), how).await;
            let dir = temp_dir(&format!("segment-{tag}"));
            let f = Fetcher::for_tests(dir.clone(), 0).in_segments(8);
            let model_dir = f.ensure(&model(&server.url, &body), &quiet).await.unwrap();
            assert_eq!(std::fs::read(model_dir.join("model.bin")).unwrap(), body, "{tag}");
            let ranges = server.ranges.lock().unwrap().clone();
            assert_eq!(ranges.len(), 9, "{tag}: {ranges:?}");
            assert_eq!(sorted(ranges[..8].to_vec()), sorted(segment_ranges(8)), "{tag}");
            assert_eq!(ranges[8], "", "{tag}: then the whole file in one request");
            assert_eq!(leftovers(&model_dir), Vec::<String>::new(), "{tag}");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[tokio::test]
    async fn a_wrong_hash_deletes_a_file_downloaded_in_segments() {
        let body = body();
        let server = fake_server(body.clone(), None).await;
        let dir = temp_dir("segment-mismatch");
        let f = Fetcher::for_tests(dir.clone(), 0).in_segments(8);
        let mut m = model(&server.url, &body);
        m.files[0].sha256 = "0".repeat(64);
        let e = f.ensure(&m, &quiet).await.unwrap_err();
        assert!(matches!(e, FetchError::Mismatch { .. }), "{e}");
        let model_dir = f.model_dir("m");
        assert!(!model_dir.join("model.bin").exists());
        assert_eq!(leftovers(&model_dir), Vec::<String>::new());
        assert_eq!(server.requests.load(Ordering::SeqCst), 8);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn small_files_take_the_single_stream() {
        let body = body();
        let n = body.len() as u64;
        // (tag, connections, smallest file in segments, in segments?)
        for (tag, connections, min_bytes, segmented) in [
            ("default", DEFAULT_CONNECTIONS, SEGMENT_MIN_BYTES, false),
            ("under", 8, n + 1, false),
            ("one", 1, 1, false),
            ("at", 8, n, true),
        ] {
            let server = fake_server(body.clone(), None).await;
            let dir = temp_dir(&format!("small-{tag}"));
            let f = Fetcher::for_tests(dir.clone(), 0).with_connections(connections).with_segment_min_bytes(min_bytes);
            let model_dir = f.ensure(&model(&server.url, &body), &quiet).await.unwrap();
            assert_eq!(std::fs::read(model_dir.join("model.bin")).unwrap(), body, "{tag}");
            let ranges = server.ranges.lock().unwrap().clone();
            if segmented {
                assert_eq!(sorted(ranges), sorted(segment_ranges(8)), "{tag}");
            } else {
                assert_eq!(ranges, [""], "{tag}");
            }
            assert_eq!(leftovers(&model_dir), Vec::<String>::new(), "{tag}");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[tokio::test]
    async fn a_sidecar_is_trusted_only_for_its_own_pin_and_layout() {
        let dir = temp_dir("sidecar-pin");
        let m = model("http://127.0.0.1:9/model.bin", &body());
        let file = &m.files[0];
        assert!(matches!(read_sidecar(&dir, file).await, Sidecar::Missing));
        std::fs::write(part_path(&dir, file), b"").unwrap();
        let segs = layout(file.bytes, 4, 30_000);
        assert_eq!(segs[0], Segment { start: 0, end: 50_000, next: 30_000 });
        assert_eq!(segs[1], Segment { start: 50_000, end: 100_000, next: 50_000 });
        write_sidecar(&dir, file, &segs).await.unwrap();
        assert!(matches!(read_sidecar(&dir, file).await, Sidecar::Valid(s) if s == segs));
        assert_eq!(prefix(&segs), 30_000);
        let mut other = file.clone();
        other.bytes += 1;
        assert!(matches!(read_sidecar(&dir, &other).await, Sidecar::Invalid));
        let mut other = file.clone();
        other.sha256 = "0".repeat(64);
        assert!(matches!(read_sidecar(&dir, &other).await, Sidecar::Invalid));
        let side = sidecar_path(&dir, file);
        for bad in [
            sidecar_text(file, &segs).replace("50000 100000 50000", "50000 100001 50000"),
            sidecar_text(file, &segs).replace("0 50000 30000", "0 50000 50001"),
            sidecar_text(file, &segs[..3]),
            sidecar_text(file, &[]),
        ] {
            std::fs::write(&side, &bad).unwrap();
            assert!(matches!(read_sidecar(&dir, file).await, Sidecar::Invalid), "trusted:\n{bad}");
        }
        // A partial file longer than the pin is not one to resume.
        std::fs::write(&side, sidecar_text(file, &segs)).unwrap();
        std::fs::write(part_path(&dir, file), vec![0u8; body().len() + 1]).unwrap();
        assert!(matches!(read_sidecar(&dir, file).await, Sidecar::Invalid));
        // A sidecar or a marker longer than the fetcher writes isn't read.
        let long = format!("{}{}", sidecar_text(file, &segs), "x".repeat(MAX_BOOKKEEPING_BYTES as usize));
        std::fs::write(&side, &long).unwrap();
        assert_eq!(read_small(&side).unwrap_err().kind(), std::io::ErrorKind::InvalidData);
        std::fs::write(&side, &long[..MAX_BOOKKEEPING_BYTES as usize]).unwrap();
        assert!(read_small(&side).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The fetcher refuses a model whose files would share a name on a Mac
    /// or Windows, or would be its own bookkeeping, before it writes.
    #[tokio::test]
    async fn a_model_whose_file_names_clash_is_refused_before_any_write() {
        let dir = temp_dir("name-clash");
        let f = Fetcher::for_tests(dir.clone(), 0);
        for second in ["MODEL.BIN", "model.bin.segments", "Model.Bin.Part"] {
            let mut m = model("http://127.0.0.1:9/model.bin", &body());
            let mut other = m.files[0].clone();
            other.name = second.into();
            m.files.push(other);
            assert!(f.missing(&m).await.is_err(), "{second}");
            assert!(!f.model_dir("m").join("model.bin").exists());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn content_range_must_be_the_range_asked_for() {
        assert!(matches!(content_range("bytes 10-19/100", 10, 19, 100), RangeCheck::Matches));
        assert!(matches!(content_range("bytes 10-19/*", 10, 19, 100), RangeCheck::Matches));
        assert!(matches!(content_range("bytes 10-19/101", 10, 19, 100), RangeCheck::OtherSize(101)));
        for wrong in ["bytes 11-20/100", "bytes 10-18/100", "bytes 0-99/100", "", "bytes 10-19", "items 10-19/100"] {
            assert!(matches!(content_range(wrong, 10, 19, 100), RangeCheck::Wrong), "{wrong}");
        }
    }

    #[tokio::test]
    async fn downloads_checks_and_then_keeps_the_file() {
        let body = body();
        let server = fake_server(body.clone(), None).await;
        let dir = temp_dir("fresh");
        let f = Fetcher::for_tests(dir.clone(), 0);
        let m = model(&server.url, &body);
        let model_dir = f.ensure(&m, &quiet).await.unwrap();
        assert_eq!(std::fs::read(model_dir.join("model.bin")).unwrap(), body);
        assert!(!model_dir.join("model.bin.part").exists());
        assert_eq!(server.requests.load(Ordering::SeqCst), 1);
        // The second time the marker vouches for the file: no request.
        f.ensure(&m, &quiet).await.unwrap();
        assert_eq!(server.requests.load(Ordering::SeqCst), 1);
        // Without the marker the file is hashed again, still no request.
        std::fs::remove_file(model_dir.join("model.bin.verified")).unwrap();
        f.ensure(&m, &quiet).await.unwrap();
        assert_eq!(server.requests.load(Ordering::SeqCst), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn resumes_a_cut_transfer_with_a_range_request() {
        let body = body();
        let server = fake_server(body.clone(), Some(70_000)).await;
        let dir = temp_dir("resume");
        let f = Fetcher::for_tests(dir.clone(), 0);
        let model_dir = f.ensure(&model(&server.url, &body), &quiet).await.unwrap();
        assert_eq!(std::fs::read(model_dir.join("model.bin")).unwrap(), body);
        let ranges = server.ranges.lock().unwrap().clone();
        assert_eq!(ranges, vec!["".to_string(), "70000".to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_wrong_hash_is_refused_and_deleted() {
        let body = body();
        let server = fake_server(body.clone(), None).await;
        let dir = temp_dir("mismatch");
        let f = Fetcher::for_tests(dir.clone(), 0);
        let mut m = model(&server.url, &body);
        m.files[0].sha256 = "0".repeat(64);
        let e = f.ensure(&m, &quiet).await.unwrap_err();
        assert!(matches!(e, FetchError::Mismatch { .. }), "{e}");
        let model_dir = f.model_dir("m");
        assert!(!model_dir.join("model.bin").exists());
        assert!(!model_dir.join("model.bin.part").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_size_the_server_disagrees_with_is_refused() {
        let body = body();
        let server = fake_server(body.clone(), None).await;
        let dir = temp_dir("size");
        let f = Fetcher::for_tests(dir.clone(), 0);
        let mut m = model(&server.url, &body);
        m.files[0].bytes -= 1;
        let e = f.ensure(&m, &quiet).await.unwrap_err();
        assert!(matches!(e, FetchError::Mismatch { .. }), "{e}");
        assert!(!f.model_dir("m").join("model.bin.part").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_damaged_file_on_disk_is_replaced() {
        let body = body();
        let server = fake_server(body.clone(), None).await;
        let dir = temp_dir("damaged");
        let f = Fetcher::for_tests(dir.clone(), 0);
        let model_dir = f.model_dir("m");
        std::fs::create_dir_all(&model_dir).unwrap();
        let mut bad = body.clone();
        bad[5] ^= 1;
        std::fs::write(model_dir.join("model.bin"), &bad).unwrap();
        f.ensure(&model(&server.url, &body), &quiet).await.unwrap();
        assert_eq!(std::fs::read(model_dir.join("model.bin")).unwrap(), body);
        assert_eq!(server.requests.load(Ordering::SeqCst), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn the_disk_reserve_stops_a_download_before_it_starts() {
        let body = body();
        let server = fake_server(body.clone(), None).await;
        let dir = temp_dir("budget");
        let f = Fetcher::for_tests(dir.clone(), u64::MAX / 2);
        let e = f.ensure(&model(&server.url, &body), &quiet).await.unwrap_err();
        assert!(matches!(e, FetchError::DiskBudget { .. }), "{e}");
        assert_eq!(server.requests.load(Ordering::SeqCst), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_paused_download_waits_until_resumed() {
        let body = body();
        let server = fake_server(body.clone(), None).await;
        let dir = temp_dir("paused");
        let (pause, paused) = watch::channel(true);
        let f = Arc::new(Fetcher::for_tests(dir.clone(), 0).with_pause(paused));
        let m = model(&server.url, &body);
        let task = {
            let f = f.clone();
            tokio::spawn(async move { f.ensure(&m, &quiet).await })
        };
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(server.requests.load(Ordering::SeqCst), 0, "nothing starts while paused");
        assert!(!task.is_finished());
        pause.send(false).unwrap();
        let model_dir = tokio::time::timeout(Duration::from_secs(10), task).await.unwrap().unwrap().unwrap();
        assert_eq!(std::fs::read(model_dir.join("model.bin")).unwrap(), body);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_paused_download_in_segments_waits_until_resumed() {
        let body = body();
        let server = fake_server(body.clone(), None).await;
        let dir = temp_dir("paused-segments");
        let (pause, paused) = watch::channel(true);
        let f = Arc::new(Fetcher::for_tests(dir.clone(), 0).in_segments(8).with_pause(paused));
        let m = model(&server.url, &body);
        let task = {
            let f = f.clone();
            tokio::spawn(async move { f.ensure(&m, &quiet).await })
        };
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(server.requests.load(Ordering::SeqCst), 0, "nothing starts while paused");
        assert!(!task.is_finished());
        pause.send(false).unwrap();
        let model_dir = tokio::time::timeout(Duration::from_secs(10), task).await.unwrap().unwrap().unwrap();
        assert_eq!(std::fs::read(model_dir.join("model.bin")).unwrap(), body);
        assert_eq!(server.requests.load(Ordering::SeqCst), 8);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn plain_http_is_refused_except_to_loopback() {
        let dir = temp_dir("https");
        let f = Fetcher::new(dir.clone(), 0).unwrap();
        let e = f.ensure(&model("http://example.com/model.bin", b"x"), &quiet).await.unwrap_err();
        assert!(matches!(e, FetchError::NotHttps(_)), "{e}");
        let mut m = model("https://example.com/model.bin", b"x");
        m.files[0].mirrors = vec!["http://198.51.100.7/model.bin".into()];
        let e = f.ensure(&m, &quiet).await.unwrap_err();
        assert!(matches!(e, FetchError::NotHttps(ref u) if u.contains("198.51.100.7")), "{e}");
        // A gateway on this machine's loopback is reached over plain HTTP.
        let body = body();
        let server = fake_server(body.clone(), None).await;
        let model_dir = f.ensure(&model(&server.url, &body), &quiet).await.unwrap();
        assert_eq!(std::fs::read(model_dir.join("model.bin")).unwrap(), body);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A port nothing listens on.
    fn closed_url() -> String {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://{}/model.bin", l.local_addr().unwrap())
    }

    #[tokio::test]
    async fn a_url_that_fails_gives_way_to_its_mirror() {
        let body = body();
        let server = fake_server(body.clone(), None).await;
        let dir = temp_dir("mirror-down");
        let f = Fetcher::for_tests(dir.clone(), 0);
        let mut m = model(&closed_url(), &body);
        m.files[0].mirrors = vec![server.url.clone()];
        let model_dir = f.ensure(&m, &quiet).await.unwrap();
        assert_eq!(std::fs::read(model_dir.join("model.bin")).unwrap(), body);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_url_that_sends_wrong_bytes_gives_way_to_its_mirror() {
        let body = body();
        let mut wrong = body.clone();
        wrong[1000] ^= 1;
        let liar = fake_server(wrong, None).await;
        let honest = fake_server(body.clone(), None).await;
        let dir = temp_dir("mirror-wrong");
        let f = Fetcher::for_tests(dir.clone(), 0);
        let mut m = model(&liar.url, &body);
        m.files[0].mirrors = vec![honest.url.clone()];
        let model_dir = f.ensure(&m, &quiet).await.unwrap();
        assert_eq!(std::fs::read(model_dir.join("model.bin")).unwrap(), body);
        assert_eq!(honest.requests.load(Ordering::SeqCst), 1, "the mirror started over");
        // With no mirror left, the mismatch is the answer, and nothing stays.
        let dir2 = temp_dir("mirror-none");
        let f = Fetcher::for_tests(dir2.clone(), 0);
        let e = f.ensure(&model(&liar.url, &body), &quiet).await.unwrap_err();
        assert!(matches!(e, FetchError::Mismatch { .. }), "{e}");
        assert_eq!(leftovers(&f.model_dir("m")), Vec::<String>::new());
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&dir2);
    }

    /// A stream source from memory that can break off its first stream
    /// after some bytes, and records the offset of each open.
    struct MemorySource {
        body: Vec<u8>,
        cut_first_after: Option<usize>,
        opened: Mutex<Vec<u64>>,
    }

    struct MemoryStream {
        rest: Vec<u8>,
        /// Bytes to send before failing, if it fails.
        fail_after: Option<usize>,
        sent: usize,
    }

    impl ByteStream for MemoryStream {
        fn next(&mut self) -> BoxFuture<'_, Result<Option<Vec<u8>>, String>> {
            Box::pin(async move {
                if self.fail_after.is_some_and(|n| self.sent >= n) {
                    return Err("connection reset".into());
                }
                if self.rest.is_empty() {
                    return Ok(None);
                }
                let mut take = self.rest.len().min(7_000);
                if let Some(n) = self.fail_after {
                    take = take.min(n - self.sent);
                }
                let chunk: Vec<u8> = self.rest.drain(..take).collect();
                self.sent += chunk.len();
                Ok(Some(chunk))
            })
        }
    }

    impl StreamSource for MemorySource {
        fn open<'a>(&'a self, _: &'a ModelFile, offset: u64) -> BoxFuture<'a, Result<Box<dyn ByteStream>, FetchError>> {
            Box::pin(async move {
                let first = {
                    let mut opened = self.opened.lock().unwrap();
                    opened.push(offset);
                    opened.len() == 1
                };
                let fail_after = if first { self.cut_first_after } else { None };
                let rest = self.body[offset as usize..].to_vec();
                Ok(Box::new(MemoryStream { rest, fail_after, sent: 0 }) as Box<dyn ByteStream>)
            })
        }

        fn name(&self) -> &str {
            "memory"
        }
    }

    #[tokio::test]
    async fn a_stream_source_resumes_at_its_offset() {
        let body = body();
        let src = MemorySource { body: body.clone(), cut_first_after: Some(50_000), opened: Mutex::new(Vec::new()) };
        let dir = temp_dir("stream");
        // Its URL is never asked: the source takes its place.
        let f = Fetcher::for_tests(dir.clone(), 0);
        let model_dir = f.ensure_from(&model(&closed_url(), &body), &src, &quiet).await.unwrap();
        assert_eq!(std::fs::read(model_dir.join("model.bin")).unwrap(), body);
        assert_eq!(*src.opened.lock().unwrap(), [0, 50_000]);
        assert!(model_dir.join("model.bin.verified").exists());
        // Checked once, the file needs no source again.
        f.ensure_from(&model(&closed_url(), &body), &src, &quiet).await.unwrap();
        assert_eq!(src.opened.lock().unwrap().len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_stream_with_wrong_bytes_is_refused_and_deleted() {
        let body = body();
        let mut wrong = body.clone();
        wrong[7] ^= 1;
        let src = MemorySource { body: wrong, cut_first_after: None, opened: Mutex::new(Vec::new()) };
        let dir = temp_dir("stream-wrong");
        let f = Fetcher::for_tests(dir.clone(), 0);
        let e = f.ensure_from(&model(&closed_url(), &body), &src, &quiet).await.unwrap_err();
        assert!(matches!(e, FetchError::Mismatch { .. }), "{e}");
        assert_eq!(leftovers(&f.model_dir("m")), Vec::<String>::new());
        assert!(!f.model_dir("m").join("model.bin").exists());
        // One byte short of the pin is refused too, after its retries.
        let short = MemorySource { body: body[1..].to_vec(), cut_first_after: None, opened: Mutex::new(Vec::new()) };
        let e = f.ensure_from(&model(&closed_url(), &body), &short, &quiet).await.unwrap_err();
        assert!(e.to_string().contains("the stream stopped at"), "{e}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hex_is_lowercase() {
        assert_eq!(hex(&[0x00, 0xab, 0xff]), "00abff");
    }
}
