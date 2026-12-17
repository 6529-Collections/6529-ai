//! The Linux guest that VM and hosting sessions boot on a Mac, on Windows,
//! and on x86_64 Linux where Firecracker runs them with no kernel of the
//! config's own.
//!
//! The app packages don't carry it. 6529 publishes it on IPFS, in one
//! folder with its source and licenses, and this build accepts only the
//! archive whose SHA-256, size and CID `pins/guest.tsv` gave it when it
//! was built. The first time the person turns sessions on, the page says
//! what downloads and asks first. The service then fetches the archive by
//! its CID as a registry model's files come: through Kubo while the IPFS
//! offer runs, and otherwise, or when Kubo fails, through `[registry]`'s
//! gateways. It keeps the archive only when its size and SHA-256 match,
//! unpacks it into the data folder's `guest/`, checking each file against
//! its own pin, and deletes the archive. Kubo doesn't pin it, so this
//! computer doesn't offer it to others, though Kubo serves the blocks it
//! read to any peer that asks until its next garbage collection.
//!
//! A build that pins another guest fetches that one the next time
//! sessions start, without asking again, and removes the old one.

use std::collections::{BTreeSet, HashMap};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::str::FromStr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use ai_models::{FetchError, Fetcher, Progress};
use ai_types::{Engine, Modality, ModelDescriptor, ModelFile};
use cid::Cid;
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::offers::IpfsOffer;
use crate::registry::{kubo_answers, FetchVia, KuboSource, Registry, KUBO_START_WAIT};

/// `pins/guest.tsv` as it was when this program was built.
pub const PINS_TSV: &str = include_str!("../../../pins/guest.tsv");

/// The most a guest archive's `manifest.txt` may hold.
const MANIFEST_MAX_BYTES: u64 = 1 << 20;

/// The folder of the data folder that holds the guest.
pub fn guest_dir(data: &Path) -> PathBuf {
    data.join("guest")
}

/// Where the archive downloads to, inside [`guest_dir`]: the fetcher's
/// models folder.
pub fn download_dir(data: &Path) -> PathBuf {
    guest_dir(data).join("download")
}

/// A size as the page writes one, in units of 1,000 bytes: "74.6 MB",
/// "484 MB", "0 bytes".
pub fn size_text(bytes: u64) -> String {
    if bytes < 1000 {
        return format!("{bytes} bytes");
    }
    let units = ["KB", "MB", "GB", "TB"];
    let (mut value, mut unit) = (bytes as f64 / 1000.0, 0);
    while unit < units.len() - 1 && value >= 999.5 {
        value /= 1000.0;
        unit += 1;
    }
    if value >= 99.95 {
        format!("{value:.0} {}", units[unit])
    } else {
        format!("{value:.1} {}", units[unit])
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The processor a guest is built for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GuestArch {
    /// Windows, and Linux with Firecracker.
    X86_64,
    /// A Mac with Apple silicon.
    Arm64,
}

impl GuestArch {
    /// This program's processor, or None for one no guest is built for.
    pub fn this_build() -> Option<GuestArch> {
        if cfg!(target_arch = "x86_64") {
            Some(GuestArch::X86_64)
        } else if cfg!(target_arch = "aarch64") {
            Some(GuestArch::Arm64)
        } else {
            None
        }
    }

    /// The rows of pins/guest.tsv: the archive's, the kernel's and the
    /// image's, and the kernel's name inside the archive.
    fn rows(self) -> (&'static str, &'static str, &'static str, &'static str) {
        match self {
            GuestArch::X86_64 => ("6529-ai-guest-x86_64.tar.zst", "vmlinux", "vmlinux", "rootfs.ext4"),
            GuestArch::Arm64 => ("6529-ai-guest-arm64.tar.zst", "Image-arm64", "Image", "rootfs-arm64.ext4"),
        }
    }
}

/// One pinned file: its name, SHA-256 in lowercase hex, and size.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PinnedFile {
    pub name: String,
    pub sha256: String,
    pub bytes: u64,
}

/// The guest this build accepts, for one processor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GuestPin {
    pub arch: GuestArch,
    /// The kernel's Linux release, such as "6.18.63".
    pub linux: String,
    /// The archive 6529 publishes, and its CID.
    pub archive: PinnedFile,
    pub archive_cid: String,
    /// The kernel and the image inside it, under their names there.
    pub kernel: PinnedFile,
    pub rootfs: PinnedFile,
    /// The folder 6529 publishes: both archives, their source and the
    /// licenses, and its size.
    pub folder_cid: String,
    pub folder_bytes: u64,
    /// The source alone, `source/` in that folder, and its size.
    pub source_cid: String,
    pub source_bytes: u64,
}

impl GuestPin {
    /// The guest for `arch` in `tsv`, the text of pins/guest.tsv.
    pub fn parse(tsv: &str, arch: GuestArch) -> Result<GuestPin, String> {
        let mut lines = tsv.lines();
        let header: Vec<&str> = lines.next().ok_or("pins/guest.tsv is empty")?.split('\t').collect();
        let col = |name: &str| {
            header.iter().position(|h| *h == name).ok_or_else(|| format!("pins/guest.tsv has no {name} column"))
        };
        let (name_c, release_c, sha_c, bytes_c, cid_c) =
            (col("name")?, col("release")?, col("sha256")?, col("bytes")?, col("cid")?);
        let rows: Vec<Vec<&str>> = lines.filter(|l| !l.trim().is_empty()).map(|l| l.split('\t').collect()).collect();
        let row = |name: &str| {
            rows.iter()
                .find(|r| r.get(name_c) == Some(&name))
                .ok_or_else(|| format!("pins/guest.tsv has no row {name}"))
        };
        let field = |name: &str, c: usize| -> Result<String, String> {
            let v = row(name)?.get(c).copied().unwrap_or("").trim();
            if v.is_empty() || v == "-" {
                return Err(format!("pins/guest.tsv's row {name} has no {}", header[c]));
            }
            Ok(v.to_string())
        };
        let bytes = |name: &str| -> Result<u64, String> {
            field(name, bytes_c)?.parse().map_err(|_| format!("pins/guest.tsv's row {name}: bytes is not a number"))
        };
        let file = |row_name: &str, member: &str| -> Result<PinnedFile, String> {
            let sha256 = field(row_name, sha_c)?;
            if sha256.len() != 64 || !sha256.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
                return Err(format!("pins/guest.tsv's row {row_name}: {sha256:?} is no SHA-256 in lowercase hex"));
            }
            Ok(PinnedFile { name: member.to_string(), sha256, bytes: bytes(row_name)? })
        };
        let cid = |name: &str| -> Result<String, String> {
            let c = field(name, cid_c)?;
            Cid::from_str(&c).map_err(|e| format!("pins/guest.tsv's row {name}: {c:?} is no CID: {e}"))?;
            Ok(c)
        };
        let (archive_row, kernel_row, kernel_name, rootfs_row) = arch.rows();
        Ok(GuestPin {
            arch,
            linux: field("linux", release_c)?,
            archive: file(archive_row, archive_row)?,
            archive_cid: cid(archive_row)?,
            kernel: file(kernel_row, kernel_name)?,
            rootfs: file(rootfs_row, "rootfs.ext4")?,
            folder_cid: cid("guest-folder")?,
            folder_bytes: bytes("guest-folder")?,
            source_cid: cid("guest-source")?,
            source_bytes: bytes("guest-source")?,
        })
    }

    /// The guest of this build's processor, from the pins it was built
    /// with.
    pub fn this_build() -> Result<GuestPin, String> {
        let arch = GuestArch::this_build().ok_or("no Linux guest is built for this processor")?;
        GuestPin::parse(PINS_TSV, arch)
    }

    /// What the guest takes on disk, unpacked.
    pub fn unpacked_bytes(&self) -> u64 {
        self.kernel.bytes + self.rootfs.bytes
    }

    /// The name of its folder in [`guest_dir`]: the first 16 hex digits of
    /// the archive's SHA-256.
    pub fn id(&self) -> &str {
        &self.archive.sha256[..16]
    }
}

/// Where a guest stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "lowercase")]
pub enum GuestState {
    /// Not on this computer.
    Missing,
    /// Downloading.
    Fetching,
    /// Downloaded and checked, and being unpacked and checked again.
    Unpacking,
    Ready,
    /// The last fetch failed; `reason` says why.
    Failed,
}

/// The guest's files on disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GuestFiles {
    /// The folder's name in [`guest_dir`], [`GuestPin::id`].
    pub id: String,
    pub kernel: PathBuf,
    pub rootfs: PathBuf,
    pub rootfs_bytes: u64,
}

/// `GET` and `POST /ai/v1/guest`, and `guest` in `GET /ai/v1/offers`: the
/// guest this build accepts, and where it stands.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GuestView {
    pub state: GuestState,
    /// Whether the person agreed to download it, on the page or with
    /// `POST /ai/v1/guest`. Once they have, a build that pins another
    /// guest fetches it the next time sessions start.
    pub accepted: bool,
    /// The kernel's Linux release, such as "6.18.63".
    pub linux: String,
    /// The archive: its name, size, SHA-256 and CID.
    pub archive: String,
    pub archive_bytes: u64,
    pub sha256: String,
    pub cid: String,
    /// What it takes on disk, unpacked.
    pub unpacked_bytes: u64,
    /// How much of the archive is on disk, while it downloads.
    pub done_bytes: u64,
    /// Where it comes from, while it downloads.
    pub via: Option<FetchVia>,
    /// Why the last fetch failed, while `state` is failed.
    pub reason: Option<String>,
    /// The folder 6529 publishes it in, with its source and licenses.
    pub folder_cid: String,
    /// That folder through the first of `[registry]`'s gateways; null with
    /// none.
    pub folder_url: Option<String>,
    /// The size of its source in that folder.
    pub source_bytes: u64,
}

#[derive(Clone, Debug)]
struct Status {
    state: GuestState,
    done: u64,
    via: Option<FetchVia>,
    reason: Option<String>,
}

/// The guest this build accepts, on this computer.
pub struct Guest {
    pin: GuestPin,
    dir: PathBuf,
    fetcher: Fetcher,
    status: Mutex<Status>,
    /// One fetch at a time.
    one: tokio::sync::Mutex<()>,
    /// Fetches begun, so a caller that waited for another's fetch takes
    /// its outcome instead of starting one more.
    begun: AtomicU64,
}

impl Guest {
    /// The guest `pin` names, kept in `data`'s [`guest_dir`]. `fetcher`
    /// downloads into [`download_dir`].
    pub fn new(pin: GuestPin, data: &Path, fetcher: Fetcher) -> Guest {
        let guest = Guest {
            pin,
            dir: guest_dir(data),
            fetcher,
            status: Mutex::new(Status { state: GuestState::Missing, done: 0, via: None, reason: None }),
            one: tokio::sync::Mutex::new(()),
            begun: AtomicU64::new(0),
        };
        if guest.ready().is_some() {
            lock(&guest.status).state = GuestState::Ready;
        }
        guest
    }

    pub fn pin(&self) -> &GuestPin {
        &self.pin
    }

    fn home(&self) -> PathBuf {
        self.dir.join(self.pin.id())
    }

    /// The guest's files, when they are on disk whole: the marker the last
    /// unpacking left names this pin, and each file has its pinned size.
    /// It hashes nothing; the unpacking did.
    pub fn ready(&self) -> Option<GuestFiles> {
        let home = self.home();
        let marker = std::fs::read_to_string(home.join("ready")).ok()?;
        if marker.trim() != self.pin.archive.sha256 {
            return None;
        }
        let kernel = home.join(&self.pin.kernel.name);
        let rootfs = home.join(&self.pin.rootfs.name);
        let size = |p: &Path| std::fs::metadata(p).map(|m| m.len()).ok();
        (size(&kernel) == Some(self.pin.kernel.bytes) && size(&rootfs) == Some(self.pin.rootfs.bytes))
            .then(|| GuestFiles { id: self.pin.id().to_string(), kernel, rootfs, rootfs_bytes: self.pin.rootfs.bytes })
    }

    fn accepted_path(&self) -> PathBuf {
        self.dir.join("accepted")
    }

    /// Whether the person agreed to download the guest.
    pub fn accepted(&self) -> bool {
        self.accepted_path().is_file()
    }

    /// Keeps the person's agreement to download the guest, and this one's
    /// replacements, in the data folder.
    pub fn accept(&self) -> Result<(), String> {
        std::fs::create_dir_all(&self.dir).map_err(|e| format!("cannot make {}: {e}", self.dir.display()))?;
        let path = self.accepted_path();
        std::fs::write(
            &path,
            "The person agreed, on the page or through POST /ai/v1/guest, to download the Linux guest that 6529 \
             publishes for 6529 AI's sessions. Delete this file to be asked again.\n",
        )
        .map_err(|e| format!("cannot write {}: {e}", path.display()))
    }

    /// Where the guest stands, for the page; `gateways` are `[registry]`'s.
    pub fn view(&self, gateways: &[String]) -> GuestView {
        let s = self.status();
        GuestView {
            state: s.state,
            accepted: self.accepted(),
            linux: self.pin.linux.clone(),
            archive: self.pin.archive.name.clone(),
            archive_bytes: self.pin.archive.bytes,
            sha256: self.pin.archive.sha256.clone(),
            cid: self.pin.archive_cid.clone(),
            unpacked_bytes: self.pin.unpacked_bytes(),
            done_bytes: s.done,
            via: s.via,
            reason: s.reason,
            folder_cid: self.pin.folder_cid.clone(),
            folder_url: gateways.first().map(|g| format!("{g}/ipfs/{}/", self.pin.folder_cid)),
            source_bytes: self.pin.source_bytes,
        }
    }

    fn status(&self) -> Status {
        let mut s = lock(&self.status).clone();
        // Files that went since the last look, or came another way.
        if s.state == GuestState::Ready && self.ready().is_none() {
            s.state = GuestState::Missing;
        }
        s
    }

    fn set(&self, change: impl FnOnce(&mut Status)) {
        change(&mut lock(&self.status));
    }

    /// Shows the guest as downloading, before a task fetches it, unless it
    /// is on disk or a fetch runs already.
    pub fn begin(&self) {
        if self.ready().is_some() {
            return;
        }
        self.set(|s| {
            if !matches!(s.state, GuestState::Fetching | GuestState::Unpacking) {
                *s = Status { state: GuestState::Fetching, done: 0, via: None, reason: None };
            }
        });
    }

    /// What a session offer that waits for the guest says meanwhile.
    pub fn progress_words(&self) -> String {
        let s = self.status();
        let total = size_text(self.pin.archive.bytes);
        match s.state {
            GuestState::Fetching => {
                let via = match s.via {
                    Some(FetchVia::Kubo) => " through Kubo",
                    Some(FetchVia::Gateway) => " through the gateways",
                    None => "",
                };
                format!("downloading the Linux guest{via}: {} of {total}", size_text(s.done))
            }
            GuestState::Unpacking => "checking and unpacking the Linux guest".into(),
            _ => "getting the Linux guest ready".into(),
        }
    }

    /// Why a session offer can't start before the person agrees to the
    /// download.
    pub fn not_accepted_words(&self) -> String {
        format!(
            "sessions need the Linux guest, a {} download that 6529 publishes apart from the app, with its source; \
             turn sessions on in the page's Provider screen, which says what it holds and asks first, or send POST \
             /ai/v1/guest to agree and download it",
            size_text(self.pin.archive.bytes)
        )
    }

    /// Makes sure the guest is on disk, downloading and unpacking it when
    /// it isn't, and returns its files. Two calls wait for each other: one
    /// that waited for another's fetch takes its outcome.
    pub async fn ensure(
        &self,
        registry: Option<&Registry>,
        ipfs: Option<Arc<IpfsOffer>>,
    ) -> Result<GuestFiles, String> {
        let seen = self.begun.load(Ordering::SeqCst);
        let _one = self.one.lock().await;
        if let Some(files) = self.ready() {
            self.set(|s| *s = Status { state: GuestState::Ready, done: 0, via: None, reason: None });
            self.remove_old();
            return Ok(files);
        }
        if self.begun.load(Ordering::SeqCst) != seen {
            if let Some(reason) = lock(&self.status).reason.clone() {
                return Err(reason);
            }
        }
        self.begun.fetch_add(1, Ordering::SeqCst);
        self.set(|s| *s = Status { state: GuestState::Fetching, done: 0, via: None, reason: None });
        match self.fetch_and_unpack(registry, ipfs).await {
            Ok(files) => {
                self.set(|s| *s = Status { state: GuestState::Ready, done: 0, via: None, reason: None });
                log::info!(
                    "the Linux guest {} is in {}; its kernel and image match their pins",
                    self.pin.archive.name,
                    self.home().display()
                );
                self.remove_old();
                Ok(files)
            }
            Err(reason) => {
                log::error!("{reason}");
                self.set(|s| {
                    s.state = GuestState::Failed;
                    s.reason = Some(reason.clone());
                });
                Err(reason)
            }
        }
    }

    /// The archive as the fetcher downloads it: one file, from each
    /// gateway's URL for its CID.
    fn descriptor(&self, gateways: &[String]) -> ModelDescriptor {
        let mut urls = gateways.iter().map(|g| format!("{g}/ipfs/{}", self.pin.archive_cid));
        ModelDescriptor {
            id: self.pin.id().to_string(),
            engine: Engine::LlamaCpp,
            modality: Modality::Chat,
            license: "GPL-2.0-only AND others".into(),
            files: vec![ModelFile {
                name: self.pin.archive.name.clone(),
                url: urls.next().unwrap_or_default(),
                mirrors: urls.collect(),
                sha256: self.pin.archive.sha256.clone(),
                bytes: self.pin.archive.bytes,
                role: "guest".into(),
            }],
        }
    }

    async fn fetch_and_unpack(
        &self,
        registry: Option<&Registry>,
        ipfs: Option<Arc<IpfsOffer>>,
    ) -> Result<GuestFiles, String> {
        let gateways = registry.map(|r| r.settings().gateways.clone()).unwrap_or_default();
        let model = self.descriptor(&gateways);
        let report = |p: &Progress| self.set(|s| s.done = p.done);
        let mut fetched = false;
        if let Some(ipfs) = ipfs.as_deref() {
            let answers = match registry {
                Some(r) => r.connect_peers(&ipfs.client).await,
                None => kubo_answers(&ipfs.client, KUBO_START_WAIT).await,
            };
            if !answers {
                log::warn!("the Linux guest: Kubo's API did not answer within {} s", KUBO_START_WAIT.as_secs());
            } else {
                let _blocks = ipfs.client.hold_blocks().await;
                let cid = Cid::from_str(&self.pin.archive_cid).map_err(|e| format!("the guest's pin: {e}"))?;
                let peers = registry.map(Registry::kubo_peers).unwrap_or_default();
                let source =
                    KuboSource::of(ipfs.client.clone(), HashMap::from([(self.pin.archive.name.clone(), cid)]), peers);
                if !gateways.is_empty() && !source.finds(&model.files[0]).await {
                    log::warn!("the Linux guest: Kubo found no copy of {}; fetching it through the gateways", cid);
                } else {
                    self.set(|s| s.via = Some(FetchVia::Kubo));
                    match self.fetcher.ensure_from(&model, &source, &report).await {
                        Ok(_) => fetched = true,
                        Err(e @ FetchError::Http(_)) if !gateways.is_empty() => {
                            log::warn!("the Linux guest, through Kubo: {e}; trying the gateways");
                        }
                        Err(e) => return Err(fetch_failed(&e)),
                    }
                }
            }
        }
        if !fetched {
            if gateways.is_empty() {
                return Err(if ipfs.is_some() {
                    "the Linux guest didn't download: Kubo couldn't fetch it, and [registry] in the config names no \
                     gateways. Check that this computer is online, then try again"
                        .to_string()
                } else {
                    "the Linux guest can't download: the IPFS offer is off, and [registry] in the config names no \
                     gateways; turn IPFS on, or add gateways to [registry], then try again"
                        .to_string()
                });
            }
            self.set(|s| s.via = Some(FetchVia::Gateway));
            self.fetcher.ensure(&model, &report).await.map_err(|e| fetch_failed(&e))?;
        }

        self.set(|s| s.state = GuestState::Unpacking);
        let folder = self.fetcher.model_dir(&model.id);
        let archive = folder.join(&self.pin.archive.name);
        let home = self.home();
        let tmp = self.dir.join(format!("{}.unpack", self.pin.id()));
        let pin = self.pin.clone();
        let unpacked = {
            let (archive, tmp) = (archive.clone(), tmp.clone());
            tokio::task::spawn_blocking(move || {
                let _ = std::fs::remove_dir_all(&tmp);
                std::fs::create_dir_all(&tmp).map_err(|e| format!("cannot make {}: {e}", tmp.display()))?;
                unpack(&archive, &tmp, &pin)
            })
            .await
            .map_err(|e| format!("the Linux guest's unpacking stopped: {e}"))?
        };
        // Either way the archive goes: unpacked, it is no longer needed,
        // and an archive that didn't unpack is no use.
        let _ = std::fs::remove_dir_all(&folder);
        if let Err(e) = unpacked {
            let _ = std::fs::remove_dir_all(&tmp);
            return Err(format!(
                "the Linux guest's archive matched its SHA-256 but didn't unpack, so it was deleted: {e}. Try again, \
                 and tell 6529 if it fails the same way"
            ));
        }
        let _ = std::fs::remove_dir_all(&home);
        std::fs::rename(&tmp, &home)
            .map_err(|e| format!("cannot move {} to {}: {e}", tmp.display(), home.display()))?;
        let marker = home.join("ready");
        std::fs::write(&marker, format!("{}\n", self.pin.archive.sha256))
            .map_err(|e| format!("cannot write {}: {e}", marker.display()))?;
        self.ready().ok_or_else(|| format!("the Linux guest in {} is not whole after unpacking", home.display()))
    }

    /// Deletes every other guest in [`guest_dir`]: the ones earlier builds
    /// pinned, their downloads, and unpackings left over. This guest's
    /// partial download stays, so the next fetch resumes it. One that
    /// can't go now, such as a file Windows holds open, goes at the next
    /// start.
    pub fn remove_old(&self) {
        let guest_like = |name: &str| name.len() == 16 && name.bytes().all(|b| b.is_ascii_hexdigit());
        let mut old = Vec::new();
        for (dir, downloads) in [(self.dir.clone(), false), (self.dir.join("download"), true)] {
            let Ok(entries) = std::fs::read_dir(&dir) else { continue };
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                let path = entry.path();
                if path.is_dir()
                    && name != self.pin.id()
                    && (guest_like(&name) || (!downloads && name.ends_with(".unpack")))
                {
                    old.push(path);
                }
            }
        }
        for path in old {
            match std::fs::remove_dir_all(&path) {
                Ok(()) => log::info!("removed {}, which this build of 6529 AI doesn't use", path.display()),
                Err(e) => log::warn!(
                    "cannot remove {}, which this build doesn't use: {e}; trying again at the next start",
                    path.display()
                ),
            }
        }
    }
}

/// What the page and the log say when the download fails, and what to do.
fn fetch_failed(e: &FetchError) -> String {
    match e {
        FetchError::Http(_) | FetchError::NotHttps(_) => {
            format!("the Linux guest didn't download: {e}. Check that this computer is online, then try again")
        }
        FetchError::Mismatch { .. } => format!(
            "the Linux guest that came differs from the one this build of 6529 AI accepts: {e}. Try again later, and \
             tell 6529 if it happens again"
        ),
        FetchError::DiskBudget { .. } => {
            format!("the Linux guest didn't download: {e}. Free some disk space, then try again")
        }
        FetchError::SourceRefused(_) => e.to_string(),
        FetchError::Io(_) => format!("the Linux guest couldn't be saved: {e}"),
    }
}

/// Unpacks the guest archive at `archive` into `into`, an empty folder.
/// Each file in it must be the kernel, the image or `manifest.txt`, once,
/// a plain file of its pinned size, and hash to its pinned SHA-256; the
/// manifest has no pin and holds at most 1 MiB. Anything else stops it.
pub fn unpack(archive: &Path, into: &Path, pin: &GuestPin) -> Result<(), String> {
    let file = std::fs::File::open(archive).map_err(|e| format!("cannot open {}: {e}", archive.display()))?;
    let zstd = ruzstd::decoding::StreamingDecoder::new(std::io::BufReader::new(file))
        .map_err(|e| format!("{} is no zstd archive: {e}", archive.display()))?;
    let mut tar = tar::Archive::new(zstd);
    let mut seen = BTreeSet::new();
    let entries = tar.entries().map_err(|e| format!("cannot read the tar: {e}"))?;
    for entry in entries {
        let mut entry = entry.map_err(|e| format!("cannot read the tar: {e}"))?;
        let path = entry.path().map_err(|e| format!("a name in the tar: {e}"))?.into_owned();
        let name = plain_name(&path)
            .ok_or_else(|| format!("the tar holds {}, which is no plain file name", path.display()))?;
        if !entry.header().entry_type().is_file() {
            return Err(format!("the tar's {name} is not a plain file"));
        }
        let want: Option<&PinnedFile> = if name == pin.kernel.name {
            Some(&pin.kernel)
        } else if name == pin.rootfs.name {
            Some(&pin.rootfs)
        } else if name == "manifest.txt" {
            None
        } else {
            return Err(format!("the tar holds {name}, which the guest's pins don't name"));
        };
        if !seen.insert(name.clone()) {
            return Err(format!("the tar holds {name} twice"));
        }
        let size = entry.header().size().map_err(|e| format!("the tar's {name}: {e}"))?;
        match want {
            Some(p) if size != p.bytes => {
                return Err(format!("the tar's {name} has {size} bytes; its pin says {}", p.bytes))
            }
            None if size > MANIFEST_MAX_BYTES => {
                return Err(format!("the tar's {name} has {size} bytes, more than {MANIFEST_MAX_BYTES}"))
            }
            _ => {}
        }
        let dest = into.join(&name);
        let mut out = std::fs::File::create(&dest).map_err(|e| unpack_io(&dest, e))?;
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; 1 << 20];
        let mut total = 0u64;
        loop {
            let n = entry.read(&mut buf).map_err(|e| format!("the tar's {name}: {e}"))?;
            if n == 0 {
                break;
            }
            total += n as u64;
            hasher.update(&buf[..n]);
            out.write_all(&buf[..n]).map_err(|e| unpack_io(&dest, e))?;
        }
        out.sync_all().map_err(|e| unpack_io(&dest, e))?;
        if total != size {
            return Err(format!("the tar's {name} ended after {total} of {size} bytes"));
        }
        if let Some(p) = want {
            let got = ai_models::fetch::hex(&hasher.finalize());
            if got != p.sha256 {
                return Err(format!("the tar's {name} has SHA-256 {got}; its pin says {}", p.sha256));
            }
        }
    }
    for p in [&pin.kernel, &pin.rootfs] {
        if !seen.contains(&p.name) {
            return Err(format!("the tar holds no {}", p.name));
        }
    }
    Ok(())
}

/// `path`'s name when it is one plain name, as `name` or `./name`.
fn plain_name(path: &Path) -> Option<String> {
    let mut parts = path.components().filter(|c| !matches!(c, Component::CurDir));
    match (parts.next(), parts.next()) {
        (Some(Component::Normal(n)), None) => n.to_str().map(str::to_string),
        _ => None,
    }
}

fn unpack_io(path: &Path, e: std::io::Error) -> String {
    if e.kind() == std::io::ErrorKind::StorageFull {
        format!("not enough disk space for {}: free some, then try again", path.display())
    } else {
        format!("cannot write {}: {e}", path.display())
    }
}

#[cfg(test)]
#[path = "guest_tests.rs"]
mod tests;
