//! The sandbox helper: a root process that runs sessions' sandboxes for a
//! service that doesn't run as root.
//!
//! The Linux packages run the service as the system user `ai6529`. That
//! user can't make network namespaces, loop mounts or cgroups, and can't
//! run `runsc`. The helper, `6529-ai sandbox-helper`, runs as root with a
//! bounded set of capabilities, and takes the fixed set of requests in
//! [`Request`] on a Unix socket that only the service's group reaches. It
//! checks each request against its own config, never the caller's word:
//! images only from its own images folder, limits within its own, a
//! session range this machine's network leaves free, and session addresses
//! only in that range. It builds every command and sandbox config itself,
//! from those checked values, so the service can't name a host path to
//! mount or a program to run. The service then uses a [`RemoteBackend`] as
//! it would a backend of its own.
//!
//! Each connection carries one request and its answer. Each is one line of
//! JSON, followed by the raw bytes the line announces: a command's input
//! and output, or a checkpoint's tar.

use std::collections::BTreeMap;
use std::io;
use std::net::SocketAddrV4;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use ai_types::Offer;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};

use crate::backend::{Backend, ExecOutput, ExecRequest, GuestStatus, SleepInfo, SleepRecord, WakeInfo};
use crate::error::HostError;
use crate::gpu::GpuDevice;
use crate::net::{SessionNet, SessionRange};
use crate::runner::{execute, Runner};
use crate::spec::{Limits, SessionId, SessionSpec};
use crate::workspace::{self, Checkpoint};
use crate::{hostnet, privileged, BoxFuture};

/// Raised when the requests or their answers change, so a service and a
/// helper from different releases refuse each other plainly. 3 added the
/// container image requests.
pub const PROTOCOL: u32 = 3;

/// The socket the Linux packages' helper listens on.
pub const DEFAULT_SOCKET: &str = "/run/6529-ai-sandbox/sandbox.sock";

/// The longest request line: a session's spec, with a certificate bundle
/// under TLS recording, fits many times over.
const MAX_LINE: usize = 4 << 20;
/// The most input one command takes.
const MAX_STDIN: u64 = 16 << 20;
/// The longest one command may run, as the API allows.
const MAX_EXEC: Duration = Duration::from_secs(3600);

/// The image the helper makes of this computer's own programs, read-only:
/// a folder in its images folder by this name.
pub const HOST_IMAGE: &str = "this-computer";
const HOST_IMAGE_MARK: &str = ".6529-ai-host-image";

/// What the service asks the helper.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    /// The protocol, and which offers the helper runs, with their bounds.
    Hello,
    /// Ends whatever sessions a run before left, then puts up the
    /// sessions' network in `range`: the proxy's address on its interface,
    /// and the firewall.
    NetUp {
        range: SessionRange,
        proxy: SocketAddrV4,
    },
    /// Ends every session and takes the network down.
    NetDown,
    /// The images sessions can boot.
    Images,
    /// Makes a session's sandbox. `restore_bytes` of a checkpoint's tar
    /// follow the line when the workspace starts from one.
    Create {
        offer: Offer,
        spec: Box<SessionSpec>,
        net: SessionNet,
        #[serde(default)]
        restore_bytes: Option<u64>,
    },
    Start {
        id: SessionId,
    },
    /// `stdin_bytes` of the command's input follow the line.
    Exec {
        id: SessionId,
        argv: Vec<String>,
        #[serde(default)]
        env: BTreeMap<String, String>,
        #[serde(default)]
        cwd: Option<String>,
        #[serde(default)]
        timeout_ms: Option<u64>,
        #[serde(default)]
        stdin_bytes: u64,
    },
    Checkpoint {
        id: SessionId,
    },
    Status {
        id: SessionId,
    },
    Stop {
        id: SessionId,
    },
    Destroy {
        id: SessionId,
    },
    /// Puts a running session to sleep.
    Sleep {
        id: SessionId,
    },
    /// Wakes one generation of a sleeping session, once.
    Wake {
        id: SessionId,
        generation: u32,
    },
    /// The sessions asleep in the helper's folders, which it takes up.
    Asleep,
    /// The name of the image `offer`'s backend boots that the helper made
    /// from the container image `digest` names, or null.
    OciImage {
        offer: Offer,
        digest: String,
    },
    /// Makes an image for `offer`'s backend from a container image. After
    /// the line come the document `reference`'s digest names,
    /// `named_bytes` long; when that is an index, the manifest it lists for
    /// this processor, `manifest_bytes` long; then each layer the manifest
    /// lists, in order, at its size. The helper checks every digest itself.
    ImportOci {
        offer: Offer,
        reference: String,
        named_bytes: u64,
        #[serde(default)]
        manifest_bytes: Option<u64>,
    },
}

/// The helper's answer: `ok` with what the request asked for, and `bytes`
/// of raw data after the line; or the error.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reply {
    Ok {
        #[serde(default)]
        body: Value,
        #[serde(default)]
        bytes: u64,
    },
    Error(WireError),
}

/// A [`HostError`] as it crosses the socket.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireError {
    pub kind: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<i32>,
}

impl From<&HostError> for WireError {
    fn from(e: &HostError) -> Self {
        let (kind, message, command, code) = match e {
            HostError::NotSupported(m) => ("not_supported", m.clone(), None, None),
            HostError::Invalid(m) => ("invalid", m.clone(), None, None),
            HostError::UnknownSession(id) => ("unknown_session", id.clone(), None, None),
            HostError::Command { command, code, stderr } => ("command", stderr.clone(), Some(command.clone()), *code),
            HostError::Timeout(m) => ("timeout", m.clone(), None, None),
            HostError::Io(e) => ("io", e.to_string(), None, None),
            HostError::WrongState { .. } | HostError::Protocol(_) => ("protocol", e.to_string(), None, None),
        };
        WireError { kind: kind.into(), message, command, code }
    }
}

impl From<WireError> for HostError {
    fn from(w: WireError) -> Self {
        match w.kind.as_str() {
            "not_supported" => HostError::NotSupported(w.message),
            "invalid" => HostError::Invalid(w.message),
            "unknown_session" => HostError::UnknownSession(w.message),
            "command" => HostError::Command { command: w.command.unwrap_or_default(), code: w.code, stderr: w.message },
            "timeout" => HostError::Timeout(w.message),
            "io" => HostError::Io(io::Error::other(format!("the sandbox helper: {}", w.message))),
            _ => HostError::Protocol(format!("the sandbox helper: {}", w.message)),
        }
    }
}

const SESSION_MARK: &str = ".6529-ai-session";

/// Claim only a folder we created. Never adopt an existing folder by name.
pub fn create_session_dir(sessions: &Path, id: &SessionId) -> io::Result<()> {
    std::fs::create_dir_all(sessions)?;
    let dir = sessions.join(id.as_str());
    std::fs::create_dir(&dir)?;
    let path = dir.join(SESSION_MARK);
    let result = std::fs::File::create_new(&path).and_then(|mut file| {
        let written = std::io::Write::write_all(&mut file, id.as_str().as_bytes());
        if written.is_err() {
            drop(file);
            let _ = std::fs::remove_file(&path);
        }
        written
    });
    if result.is_err() {
        let _ = std::fs::remove_dir(dir);
    }
    result
}

// A backend can refuse a session before making any files. Release only
// that empty reservation. Leave partial work for the normal cleanup.
fn release_empty_session(sessions: &Path, id: &SessionId) {
    let dir = sessions.join(id.as_str());
    if !dir.symlink_metadata().is_ok_and(|m| m.is_dir()) || !owns_session_dir(&dir, id) {
        return;
    }
    let Ok(mut entries) = std::fs::read_dir(&dir) else { return };
    if entries.all(|e| e.is_ok_and(|entry| entry.file_name() == SESSION_MARK)) {
        drop(entries);
        let _ = std::fs::remove_file(dir.join(SESSION_MARK));
        let _ = std::fs::remove_dir(dir);
    }
}

/// Older folders without a marker need manual review.
pub fn owns_session_dir(dir: &Path, id: &SessionId) -> bool {
    let marker = dir.join(SESSION_MARK);
    marker.symlink_metadata().is_ok_and(|m| m.is_file() && m.len() == id.as_str().len() as u64)
        && std::fs::read(marker).is_ok_and(|bytes| bytes == id.as_str().as_bytes())
}

/// One offer the helper runs, as `Hello` reports it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OfferBounds {
    pub offer: Offer,
    /// "gvisor" or "firecracker".
    pub backend: String,
    pub max: Limits,
    pub max_sessions: usize,
    /// The folder its images are in.
    pub images: PathBuf,
    /// The GPUs its sessions may have, when its config grants any and the
    /// driver passed runsc's check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu: Option<GpuBounds>,
    /// Why it grants no GPU though its config asks it to, such as a driver
    /// runsc doesn't support.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_error: Option<String>,
    /// What the backend says of how it runs sessions, for the Provider
    /// page ([`Backend::readiness`]). A helper from before it sends none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    /// Why the backend runs no session here, when it can't.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused: Option<String>,
    /// Why it runs no session for another computer
    /// ([`Backend::network_refusal`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network_refused: Option<String>,
}

/// The GPUs an offer's sessions may have, and the driver they run on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GpuBounds {
    pub driver: String,
    pub devices: Vec<GpuDevice>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    pub protocol: u32,
    pub version: String,
    pub offers: Vec<OfferBounds>,
    /// Which start of the helper answers: new each time it starts. A
    /// helper that starts again has ended every session but the sleeping
    /// ones, and its network is down, so the service that sees another
    /// value puts the network up again and drops those sessions. A helper
    /// from before it sends none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub instance: String,
}

/// An image a session can boot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ImageInfo {
    /// Its name in the images folder, which a session's `image.path` gives.
    pub name: String,
    /// "folder" for gVisor, "ext4" for Firecracker.
    pub kind: String,
    /// `sha256:` and the SHA-256 of the image's files as a checkpoint's
    /// tar lays them out, or for this computer's programs of its release
    /// and package list. See [`list_images`].
    pub digest: String,
    /// Bytes of the image's files: the tar's size.
    pub bytes: u64,
    /// Whether it is this computer's own programs, read-only.
    pub host: bool,
    /// For an image made from a container image, the reference it was
    /// made from, with its digest. `digest` is then that digest, and
    /// `bytes` the bytes of the files its layers wrote.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub oci: Option<String>,
}

// --- Framing. -----------------------------------------------------------------------

/// Reads one line, at most [`MAX_LINE`] bytes, without its newline.
async fn read_line<R: AsyncRead + Unpin>(r: &mut BufReader<R>) -> io::Result<Vec<u8>> {
    let mut line = Vec::new();
    let mut limited = (&mut *r).take(MAX_LINE as u64 + 1);
    limited.read_until(b'\n', &mut line).await?;
    if line.last() != Some(&b'\n') {
        let why = if line.len() > MAX_LINE { "a line too long" } else { "the connection closed before a whole line" };
        return Err(io::Error::new(io::ErrorKind::InvalidData, why));
    }
    line.pop();
    Ok(line)
}

async fn write_line<W: AsyncWrite + Unpin, T: Serialize>(w: &mut W, value: &T) -> io::Result<()> {
    let mut line = serde_json::to_vec(value).map_err(io::Error::other)?;
    line.push(b'\n');
    w.write_all(&line).await
}

/// Reads exactly `n` bytes into memory.
async fn read_exact_vec<R: AsyncRead + Unpin>(r: &mut R, n: u64) -> io::Result<Vec<u8>> {
    let mut buf = Vec::with_capacity(n.min(1 << 20) as usize);
    let got = (&mut *r).take(n).read_to_end(&mut buf).await?;
    if got as u64 != n {
        return Err(io::Error::new(io::ErrorKind::UnexpectedEof, format!("{got} of {n} bytes came")));
    }
    Ok(buf)
}

/// Copies exactly `n` bytes into `file`, and returns their SHA-256.
async fn copy_exact<R: AsyncRead + Unpin>(r: &mut R, n: u64, file: &Path) -> io::Result<String> {
    let mut out = tokio::fs::File::create(file).await?;
    let mut hasher = Sha256::new();
    let mut left = n;
    let mut chunk = vec![0u8; 1 << 16];
    while left > 0 {
        let want = chunk.len().min(left as usize);
        let got = r.read(&mut chunk[..want]).await?;
        if got == 0 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, format!("{} of {n} bytes came", n - left)));
        }
        hasher.update(&chunk[..got]);
        out.write_all(&chunk[..got]).await?;
        left -= got as u64;
    }
    out.sync_all().await?;
    Ok(workspace::hex(&hasher.finalize()))
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn invalid(why: impl Into<String>) -> HostError {
    HostError::Invalid(why.into())
}

// --- The helper's side. ---------------------------------------------------------------

/// One offer the helper runs, from its own config.
pub struct HelperOffer {
    pub sessions: PathBuf,
    pub backend: Arc<dyn Backend>,
    pub max: Limits,
    pub max_sessions: usize,
    /// Images sessions may boot: folders for gVisor, ext4 files for
    /// Firecracker. Nothing outside it boots.
    pub images: PathBuf,
    /// The GPUs its sessions may have. None grants none.
    pub gpu: Option<GpuBounds>,
    /// Why `gpu` is None though the config asks for GPU grants.
    pub gpu_error: Option<String>,
}

pub struct HelperConfig {
    pub offers: BTreeMap<Offer, HelperOffer>,
    /// The session range the config names. Left out, the helper takes one
    /// of [`SessionRange::CANDIDATES`] that this machine's network leaves
    /// free.
    pub session_network: Option<SessionRange>,
    /// The proxy address the config names in `[offers.internet_access]`
    /// `listen`, which sessions then reach in place of the range's own.
    pub proxy_listen: Option<SocketAddrV4>,
    /// Runs the network and firewall commands, as root.
    pub runner: Arc<dyn Runner>,
    /// The helper's own folder for checkpoints in transit and the
    /// firewall's ruleset. Only root reads it.
    pub work: PathBuf,
}

#[derive(Default)]
struct State {
    /// The range and proxy address the network is up in.
    net: Option<(SessionRange, SocketAddrV4)>,
    /// Every session the helper holds, with its offer and network.
    sessions: BTreeMap<SessionId, (Offer, SessionNet)>,
    /// Those of them that sleep. They keep their slots, count against no
    /// offer's `max_sessions`, and outlive a network up or down and a
    /// restart of the helper.
    asleep: std::collections::BTreeSet<SessionId>,
}

impl State {
    /// How many of `offer`'s sessions run, or are being made.
    fn running(&self, offer: Offer) -> usize {
        self.sessions.iter().filter(|(id, (o, _))| *o == offer && !self.asleep.contains(*id)).count()
    }
}

/// Who connected, as the socket reports them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Peer {
    pub uid: u32,
    pub gid: u32,
}

pub struct Helper {
    cfg: HelperConfig,
    state: Mutex<State>,
    /// Serializes `NetUp` and `NetDown`, which end every session.
    net_lock: tokio::sync::Mutex<()>,
    version: String,
    /// [`Hello::instance`]: this process's ID and the time it made this.
    instance: String,
    /// One container image import at a time.
    imports: tokio::sync::Mutex<()>,
}

impl Helper {
    pub fn new(cfg: HelperConfig, version: &str) -> Helper {
        let nanos =
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        Helper {
            cfg,
            state: Mutex::new(State::default()),
            net_lock: tokio::sync::Mutex::new(()),
            version: version.into(),
            instance: format!("{}-{nanos}", std::process::id()),
            imports: tokio::sync::Mutex::new(()),
        }
    }

    pub fn hello(&self) -> Hello {
        let offers = self
            .cfg
            .offers
            .iter()
            .map(|(&offer, o)| {
                let (notes, refused) = match o.backend.readiness() {
                    Ok(notes) => (notes, None),
                    Err(why) => (Vec::new(), Some(why)),
                };
                OfferBounds {
                    offer,
                    backend: o.backend.name().to_string(),
                    max: o.max,
                    max_sessions: o.max_sessions,
                    images: o.images.clone(),
                    gpu: o.gpu.clone(),
                    gpu_error: o.gpu_error.clone(),
                    notes,
                    refused,
                    network_refused: o.backend.network_refusal(),
                }
            })
            .collect();
        Hello { protocol: PROTOCOL, version: self.version.clone(), offers, instance: self.instance.clone() }
    }

    /// Answers one connection: reads a request, does it, writes the answer.
    pub async fn handle<S: AsyncRead + AsyncWrite + Unpin + Send>(&self, stream: S) {
        let (r, mut w) = tokio::io::split(stream);
        let mut r = BufReader::new(r);
        let answer = match read_line(&mut r).await {
            Ok(line) => match serde_json::from_slice::<Request>(&line) {
                Ok(req) => self.dispatch(req, &mut r).await,
                Err(e) => Err(invalid(format!("the sandbox helper can't read the request: {e}"))),
            },
            Err(e) => Err(HostError::Protocol(format!("reading the request: {e}"))),
        };
        let result = match answer {
            Ok(Answer { body, data }) => {
                let bytes = data.len();
                match write_line(&mut w, &Reply::Ok { body, bytes }).await {
                    Ok(()) => data.send(&mut w).await,
                    Err(e) => Err(e),
                }
            }
            Err(e) => write_line(&mut w, &Reply::Error(WireError::from(&e))).await,
        };
        if let Err(e) = result.and(w.flush().await) {
            log::debug!("the sandbox helper's answer didn't reach the service: {e}");
        }
    }

    async fn dispatch<R: AsyncRead + Unpin>(&self, req: Request, r: &mut R) -> Result<Answer, HostError> {
        match req {
            Request::Hello => Answer::json(&self.hello()),
            Request::NetUp { range, proxy } => {
                self.net_up(range, proxy).await?;
                Answer::empty()
            }
            Request::NetDown => {
                self.net_down().await;
                Answer::empty()
            }
            Request::Images => {
                let mut all = Vec::new();
                for o in self.cfg.offers.values() {
                    let kind = image_kind(o.backend.name());
                    for image in list_images(&o.images, kind).await? {
                        if !all.iter().any(|i: &ImageInfo| i.name == image.name) {
                            all.push(image);
                        }
                    }
                }
                Answer::json(&all)
            }
            Request::Create { offer, spec, net, restore_bytes } => {
                self.create(offer, *spec, net, restore_bytes, r).await?;
                Answer::empty()
            }
            Request::Start { id } => {
                self.backend_of(&id)?.start(&id).await?;
                Answer::empty()
            }
            Request::Exec { id, argv, env, cwd, timeout_ms, stdin_bytes } => {
                let backend = self.backend_of(&id)?;
                if stdin_bytes > MAX_STDIN {
                    return Err(invalid(format!("a command takes at most {MAX_STDIN} bytes of input")));
                }
                let stdin = read_exact_vec(r, stdin_bytes).await?;
                if argv.is_empty() {
                    return Err(invalid("argv is empty"));
                }
                let timeout = timeout_ms.map(Duration::from_millis).unwrap_or(MAX_EXEC).min(MAX_EXEC);
                let req = ExecRequest { argv, env, cwd, stdin, timeout: Some(timeout) };
                let out = backend.exec(&id, &req).await?;
                Ok(Answer::exec(out))
            }
            Request::Checkpoint { id } => {
                let backend = self.backend_of(&id)?;
                // A folder for each session: two sessions with the same
                // files give tars of one name, and each is deleted once sent.
                let dir = self.cfg.work.join("checkpoints").join(id.as_str());
                tokio::fs::create_dir_all(&dir).await?;
                let cp = backend.checkpoint(&id, &dir).await?;
                Ok(Answer { body: json!({ "sha256": cp.sha256, "bytes": cp.bytes }), data: Data::File(cp.path) })
            }
            Request::Status { id } => Answer::json(&self.backend_of(&id)?.status(&id).await?),
            Request::Stop { id } => {
                self.backend_of(&id)?.stop(&id).await?;
                Answer::empty()
            }
            Request::Destroy { id } => {
                self.destroy(&id).await?;
                Answer::empty()
            }
            Request::Sleep { id } => {
                let info = self.backend_of(&id)?.sleep(&id).await?;
                lock(&self.state).asleep.insert(id);
                Answer::json(&info)
            }
            Request::Wake { id, generation } => Answer::json(&self.wake(&id, generation).await?),
            Request::Asleep => Answer::json(&self.adopt_asleep().await),
            Request::OciImage { offer, digest } => {
                let o = self.offer(offer)?;
                let digest = crate::oci::Digest::parse(&digest).map_err(invalid)?;
                let found = crate::oci::find(&o.images, &digest, image_kind(o.backend.name())).map(|(name, _)| name);
                Answer::json(&found)
            }
            Request::ImportOci { offer, reference, named_bytes, manifest_bytes } => {
                Answer::json(&self.import_oci(offer, &reference, named_bytes, manifest_bytes, r).await?)
            }
        }
    }

    fn offer(&self, offer: Offer) -> Result<&HelperOffer, HostError> {
        self.cfg.offers.get(&offer).ok_or_else(|| {
            HostError::NotSupported(format!("the sandbox helper's config runs no {} offer", crate::offer_name(offer)))
        })
    }

    /// Receives a container image, checks it, and makes the image `offer`'s
    /// backend boots in that offer's images folder, as root, so its files
    /// keep their owners. The limits are the helper's own: its offer's
    /// largest workspace. One import runs at a time.
    async fn import_oci<R: AsyncRead + Unpin>(
        &self,
        offer: Offer,
        reference: &str,
        named_bytes: u64,
        manifest_bytes: Option<u64>,
        r: &mut R,
    ) -> Result<String, HostError> {
        use crate::oci;
        let o = self.offer(offer)?;
        let reference = oci::Reference::parse(reference).map_err(invalid)?;
        for n in std::iter::once(named_bytes).chain(manifest_bytes) {
            if n > oci::MAX_DOCUMENT_BYTES {
                return Err(invalid(format!(
                    "an image manifest of {n} bytes; the most is {}",
                    oci::MAX_DOCUMENT_BYTES
                )));
            }
        }
        let named = read_exact_vec(r, named_bytes).await?;
        let manifest = match manifest_bytes {
            Some(n) => Some(read_exact_vec(r, n).await?),
            None => None,
        };
        let limits = oci::ImportLimits::from_disk(o.max.disk_bytes);
        let verified = oci::verify(&reference, &named, manifest.as_deref(), &limits).map_err(invalid)?;
        let _one = self.imports.lock().await;
        let dir = self.cfg.work.join("oci").join(reference.digest.hex());
        let _ = tokio::fs::remove_dir_all(&dir).await;
        tokio::fs::create_dir_all(&dir).await?;
        // The layers land in the helper's own folder first.
        #[cfg(unix)]
        {
            let layers: u64 = verified.manifest.layers.iter().map(|l| l.size).sum();
            oci::room_for(&dir, layers.saturating_add(1 << 30))?;
        }
        let result = async {
            let mut files = Vec::new();
            for (i, (layer, compression)) in verified.manifest.layers.iter().zip(&verified.compressions).enumerate() {
                let path = dir.join(i.to_string());
                let got = copy_exact(r, layer.size, &path).await?;
                if format!("sha256:{got}") != layer.digest {
                    return Err(invalid(format!("layer {} came with another SHA-256 than its digest", i + 1)));
                }
                files.push(oci::LayerFile { path, compression: *compression });
            }
            import_now(o, &reference, &verified, files, limits).await
        }
        .await;
        let _ = tokio::fs::remove_dir_all(&dir).await;
        result
    }

    /// Takes up the sessions asleep in each offer's backend, those a run
    /// before put to sleep included, and returns their records.
    async fn adopt_asleep(&self) -> Vec<SleepRecord> {
        let mut all = Vec::new();
        for (&offer, o) in &self.cfg.offers {
            let found = match o.backend.asleep().await {
                Ok(found) => found,
                Err(e) => {
                    log::warn!("the {} offer's sleeping sessions can't be listed: {e}", crate::offer_name(offer));
                    continue;
                }
            };
            let mut state = lock(&self.state);
            for r in found {
                let id = r.spec.id.clone();
                let clash = state.sessions.iter().find(|(other, (_, n))| **other != id && n.index == r.net.index);
                if let Some((other, _)) = clash {
                    log::warn!(
                        "session {id} sleeps in slot {}, which session {other} holds; it can't wake until that one ends",
                        r.net.index
                    );
                    continue;
                }
                state.sessions.entry(id.clone()).or_insert((offer, r.net.clone()));
                state.asleep.insert(id);
                all.push(r);
            }
        }
        all
    }

    /// Wakes a sleeping session in its own slot, which must be one of the
    /// range the network is up in, while its offer has room.
    async fn wake(&self, id: &SessionId, generation: u32) -> Result<WakeInfo, HostError> {
        if !lock(&self.state).sessions.contains_key(id) {
            self.adopt_asleep().await;
        }
        let backend = self.backend_of(id)?;
        {
            let state = lock(&self.state);
            let (range, proxy) = state.net.ok_or_else(|| invalid("the sessions' network is down; NetUp first"))?;
            let (offer, net) =
                state.sessions.get(id).cloned().ok_or_else(|| HostError::UnknownSession(id.to_string()))?;
            if !state.asleep.contains(id) {
                return Err(invalid(format!("session {id} runs; it isn't asleep")));
            }
            if net != SessionNet::for_index(range, net.index, proxy) {
                return Err(invalid(format!(
                    "session {id} slept with the address {}, outside the sessions' range {range} now",
                    net.guest_ip
                )));
            }
            let most = self.cfg.offers.get(&offer).map(|o| o.max_sessions).unwrap_or(0);
            if state.running(offer) >= most {
                return Err(invalid(format!(
                    "the {} offer runs at most {most} sessions here",
                    crate::offer_name(offer)
                )));
            }
        }
        let woke = backend.wake(id, generation).await;
        if woke.is_ok() || !matches!(backend.status(id).await, Ok(GuestStatus::Asleep)) {
            lock(&self.state).asleep.remove(id);
        }
        woke
    }

    fn backend_of(&self, id: &SessionId) -> Result<Arc<dyn Backend>, HostError> {
        let offer = lock(&self.state).sessions.get(id).map(|(o, _)| *o);
        let offer = offer.ok_or_else(|| HostError::UnknownSession(id.to_string()))?;
        self.cfg.offers.get(&offer).map(|o| o.backend.clone()).ok_or_else(|| HostError::UnknownSession(id.to_string()))
    }

    /// The range and proxy a `NetUp` may name: the config's range, or one
    /// this machine's network leaves free, and that range's proxy address
    /// or the config's `listen`.
    async fn check_range(&self, range: SessionRange, proxy: SocketAddrV4) -> Result<(), HostError> {
        match self.cfg.session_network {
            Some(r) if r != range => {
                return Err(invalid(format!("the sessions' range is {r}, as the helper's config names; not {range}")))
            }
            Some(_) => {}
            None => {
                if !SessionRange::CANDIDATES.contains(&range) {
                    return Err(invalid(format!("{range} is not one of the ranges sessions take")));
                }
                let host = hostnet::read(self.cfg.runner.as_ref()).await.map_err(invalid)?;
                let clashes = host.clashes(range);
                if let Some(c) = clashes.first() {
                    return Err(invalid(format!("{range} {c}; this machine's network uses it")));
                }
            }
        }
        if proxy != range.proxy() && Some(proxy) != self.cfg.proxy_listen {
            return Err(invalid(format!("sessions in {range} reach the proxy at {}, not {proxy}", range.proxy())));
        }
        Ok(())
    }

    pub async fn net_up(&self, range: SessionRange, proxy: SocketAddrV4) -> Result<(), HostError> {
        let _guard = self.net_lock.lock().await;
        self.check_range(range, proxy).await?;
        self.end_all().await;
        let runner = self.cfg.runner.as_ref();
        let _ = execute(runner, &privileged::host_down()).await;
        std::fs::create_dir_all(&self.cfg.work)?;
        let ruleset = self.cfg.work.join("ai6529.nft").to_string_lossy().into_owned();
        if let Err(e) = execute(runner, &privileged::host_up(proxy, &ruleset)).await {
            let _ = execute(runner, &privileged::host_down()).await;
            return Err(e);
        }
        lock(&self.state).net = Some((range, proxy));
        log::info!("sessions' network up in {range}; their only way out is {proxy}");
        let asleep = self.adopt_asleep().await;
        if !asleep.is_empty() {
            log::info!("{} sessions sleep here and keep their slots", asleep.len());
        }
        Ok(())
    }

    /// Ends every running session and takes the network down: at the
    /// service's request, and when the helper stops. Sleeping sessions stay
    /// on the disk, for a wake once the network is up again.
    pub async fn net_down(&self) {
        let _guard = self.net_lock.lock().await;
        self.end_all().await;
        let _ = execute(self.cfg.runner.as_ref(), &privileged::host_down()).await;
        if lock(&self.state).net.take().is_some() {
            log::info!("sessions' network down");
        }
    }

    /// Ends every session but those asleep.
    async fn end_all(&self) {
        let ids: Vec<SessionId> = {
            let state = lock(&self.state);
            state.sessions.keys().filter(|id| !state.asleep.contains(*id)).cloned().collect()
        };
        for id in ids {
            if let Err(e) = self.destroy(&id).await {
                log::warn!("session {id}: could not end it cleanly: {e}");
            }
        }
    }

    async fn destroy(&self, id: &SessionId) -> Result<(), HostError> {
        let backend = self.backend_of(id)?;
        let result = backend.destroy(id).await;
        let mut state = lock(&self.state);
        state.sessions.remove(id);
        state.asleep.remove(id);
        result
    }

    /// Checks a create against the helper's own config, then makes the
    /// sandbox. Every path and address the sandbox uses comes from here.
    async fn create<R: AsyncRead + Unpin>(
        &self,
        offer: Offer,
        mut spec: SessionSpec,
        net: SessionNet,
        restore_bytes: Option<u64>,
        r: &mut R,
    ) -> Result<(), HostError> {
        let o = self.cfg.offers.get(&offer).ok_or_else(|| {
            HostError::NotSupported(format!("the sandbox helper's config runs no {} offer", crate::offer_name(offer)))
        })?;
        spec.validate()?;
        check_limits(&spec.limits, &o.max)?;
        check_gpu(&spec, o, offer)?;
        let kind = image_kind(o.backend.name());
        if spec.image.oci.is_some() {
            // An image from a container image boots by the digest it was
            // made from, which its record names, whatever path the service
            // sent.
            let digest = crate::oci::Digest::parse(&spec.image.digest).map_err(invalid)?;
            let (name, _) = crate::oci::find(&o.images, &digest, kind).ok_or_else(|| {
                invalid(format!("the sandbox helper has made no image from {digest}; import it first"))
            })?;
            spec.image.path = name;
        }
        spec.image.path = image_path(&o.images, &spec.image.path, kind)?;
        {
            let mut state = lock(&self.state);
            let (range, proxy) = state.net.ok_or_else(|| invalid("the sessions' network is down; NetUp first"))?;
            if net.index >= SessionNet::SLOTS || net != SessionNet::for_index(range, net.index, proxy) {
                return Err(invalid(format!("session {}'s network isn't slot {} of {range}", spec.id, net.index)));
            }
            if state.sessions.contains_key(&spec.id) {
                return Err(invalid(format!("a session {} already runs", spec.id)));
            }
            if state.sessions.values().any(|(_, n)| n.index == net.index) {
                return Err(invalid(format!("another session has slot {} of {range}", net.index)));
            }
            if state.running(offer) >= o.max_sessions {
                return Err(invalid(format!(
                    "the {} offer runs at most {} sessions here",
                    crate::offer_name(offer),
                    o.max_sessions
                )));
            }
            state.sessions.insert(spec.id.clone(), (offer, net.clone()));
        }
        let result = self.create_with(o, &spec, &net, restore_bytes, r).await;
        if result.is_err() {
            lock(&self.state).sessions.remove(&spec.id);
        }
        result
    }

    async fn create_with<R: AsyncRead + Unpin>(
        &self,
        o: &HelperOffer,
        spec: &SessionSpec,
        net: &SessionNet,
        restore_bytes: Option<u64>,
        r: &mut R,
    ) -> Result<(), HostError> {
        let tar = match restore_bytes {
            Some(n) => {
                let most = workspace::max_checkpoint_bytes(spec.limits.disk_bytes);
                if n > most {
                    return Err(invalid(format!("a checkpoint of {n} bytes is over this session's most, {most}")));
                }
                let dir = self.cfg.work.join("restores");
                tokio::fs::create_dir_all(&dir).await?;
                let path = dir.join(format!("{}.tar", spec.id));
                if let Err(e) = copy_exact(r, n, &path).await {
                    let _ = tokio::fs::remove_file(&path).await;
                    return Err(e.into());
                }
                Some(path)
            }
            None => None,
        };
        let result = match create_session_dir(&o.sessions, &spec.id) {
            Ok(()) => {
                let created = o.backend.create(spec, net, tar.as_deref()).await;
                if created.is_err() {
                    release_empty_session(&o.sessions, &spec.id);
                }
                created
            }
            Err(e) => Err(e.into()),
        };
        if let Some(path) = tar {
            let _ = tokio::fs::remove_file(path).await;
        }
        result
    }
}

/// Makes the image of `kind` from checked layers, in a blocking task.
async fn import_now(
    o: &HelperOffer,
    reference: &crate::oci::Reference,
    verified: &crate::oci::Verified,
    files: Vec<crate::oci::LayerFile>,
    limits: crate::oci::ImportLimits,
) -> Result<String, HostError> {
    let mut record = verified.record(reference);
    let (images, kind) = (o.images.clone(), image_kind(o.backend.name()));
    #[cfg(unix)]
    {
        let made = tokio::task::spawn_blocking(move || {
            crate::oci::import(&images, kind, &mut record, &files, &limits, crate::oci::Owners::Required)
        })
        .await
        .map_err(|e| HostError::Io(io::Error::other(e)))??;
        log::info!("made the image {made} from {reference}");
        Ok(made)
    }
    #[cfg(not(unix))]
    {
        let _ = (images, kind, &mut record, files, limits);
        Err(HostError::NotSupported(format!("the image {reference} can't be made here: that needs Linux")))
    }
}

/// Readers read one after another, as one stream.
struct Concat {
    sources: Vec<Box<dyn AsyncRead + Unpin + Send>>,
    at: usize,
}

impl AsyncRead for Concat {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<io::Result<()>> {
        loop {
            let at = self.at;
            let Some(source) = self.sources.get_mut(at) else { return std::task::Poll::Ready(Ok(())) };
            let before = buf.filled().len();
            match std::pin::Pin::new(source).poll_read(cx, buf) {
                std::task::Poll::Ready(Ok(())) if buf.filled().len() == before && buf.remaining() > 0 => {
                    self.at += 1;
                }
                other => return other,
            }
        }
    }
}

/// The bytes that follow an answer's line.
enum Data {
    None,
    Memory(Vec<u8>),
    /// A file the helper made, deleted once sent.
    File(PathBuf),
}

impl Data {
    fn len(&self) -> u64 {
        match self {
            Data::None => 0,
            Data::Memory(b) => b.len() as u64,
            Data::File(p) => std::fs::metadata(p).map(|m| m.len()).unwrap_or(0),
        }
    }

    async fn send<W: AsyncWrite + Unpin>(self, w: &mut W) -> io::Result<()> {
        match self {
            Data::None => Ok(()),
            Data::Memory(b) => w.write_all(&b).await,
            Data::File(p) => {
                let sent = match tokio::fs::File::open(&p).await {
                    Ok(mut f) => tokio::io::copy(&mut f, w).await.map(|_| ()),
                    Err(e) => Err(e),
                };
                let _ = tokio::fs::remove_file(&p).await;
                sent
            }
        }
    }
}

struct Answer {
    body: Value,
    data: Data,
}

impl Answer {
    fn empty() -> Result<Answer, HostError> {
        Ok(Answer { body: Value::Null, data: Data::None })
    }

    fn json<T: Serialize>(v: &T) -> Result<Answer, HostError> {
        let body = serde_json::to_value(v).map_err(|e| HostError::Protocol(e.to_string()))?;
        Ok(Answer { body, data: Data::None })
    }

    fn exec(out: ExecOutput) -> Answer {
        let body = json!({ "code": out.code, "stdout_bytes": out.stdout.len() });
        let mut data = out.stdout;
        data.extend_from_slice(&out.stderr);
        Answer { body, data: Data::Memory(data) }
    }
}

fn check_limits(asked: &Limits, max: &Limits) -> Result<(), HostError> {
    let over = |what: &str, got: u64, most: u64| {
        Err(invalid(format!("limits: {what} {got} is over the sandbox helper's most, {most}")))
    };
    if asked.cpu_millis > max.cpu_millis {
        return over("cpu_millis", asked.cpu_millis.into(), max.cpu_millis.into());
    }
    if asked.memory_bytes > max.memory_bytes {
        return over("memory_bytes", asked.memory_bytes, max.memory_bytes);
    }
    if asked.disk_bytes > max.disk_bytes {
        return over("disk_bytes", asked.disk_bytes, max.disk_bytes);
    }
    if asked.pids > max.pids {
        return over("pids", asked.pids.into(), max.pids.into());
    }
    Ok(())
}

/// Refuses a GPU the helper's own config doesn't give `offer`'s sessions.
/// Who may ask for one is the service's to check; the helper doesn't know
/// whether a session came from the network.
fn check_gpu(spec: &SessionSpec, o: &HelperOffer, offer: Offer) -> Result<(), HostError> {
    let Some(grant) = &spec.gpu else { return Ok(()) };
    let name = crate::offer_name(offer);
    let Some(bounds) = &o.gpu else {
        let why = o.gpu_error.as_deref().map(|e| format!(": {e}")).unwrap_or_default();
        return Err(invalid(format!("the sandbox helper's config gives the {name} offer's sessions no GPU{why}")));
    };
    if !bounds.devices.iter().any(|d| d.uuid.eq_ignore_ascii_case(&grant.uuid)) {
        return Err(invalid(format!(
            "the sandbox helper's config doesn't give GPU {} ({}) to the {name} offer's sessions",
            grant.index, grant.uuid
        )));
    }
    Ok(())
}

/// "folder" or "ext4": what a backend boots.
pub fn image_kind(backend: &str) -> &'static str {
    if matches!(backend, "firecracker" | "vz" | "openvmm") {
        "ext4"
    } else {
        "folder"
    }
}

/// The image's real path, which must be inside `images` and of the kind
/// the backend boots. Relative paths are read from `images`.
pub fn image_path(images: &Path, given: &str, kind: &str) -> Result<String, HostError> {
    let root = std::fs::canonicalize(images)
        .map_err(|e| invalid(format!("the images folder {} can't be read: {e}", images.display())))?;
    let given_path = Path::new(given);
    let full = if given_path.is_absolute() { given_path.to_path_buf() } else { root.join(given_path) };
    let full = std::fs::canonicalize(&full).map_err(|e| invalid(format!("no image at {}: {e}", full.display())))?;
    if !full.starts_with(&root) || full == root {
        return Err(invalid(format!("images must be inside {}", root.display())));
    }
    let meta = std::fs::metadata(&full)?;
    let fits = match kind {
        "ext4" => meta.is_file(),
        _ => meta.is_dir(),
    };
    if !fits {
        let want = if kind == "ext4" { "an ext4 file" } else { "a folder" };
        return Err(invalid(format!("{} is not {want}, which this offer's backend boots", full.display())));
    }
    Ok(full.to_string_lossy().into_owned())
}

/// The images in `dir` a backend of `kind` boots, by name, each with its
/// digest: the SHA-256 of its files as a checkpoint's tar lays them out,
/// so the same files give the same digest anywhere. For the image of this
/// computer's own programs it is the SHA-256 of `/etc/os-release` and the
/// package list, `/var/lib/dpkg/status`, where they are: the programs
/// themselves are too many to hash at each listing. Hidden entries are
/// left out.
pub async fn list_images(dir: &Path, kind: &str) -> Result<Vec<ImageInfo>, HostError> {
    let (dir, kind) = (dir.to_path_buf(), kind.to_string());
    tokio::task::spawn_blocking(move || list_images_now(&dir, &kind))
        .await
        .map_err(|e| HostError::Io(io::Error::other(e)))?
}

fn list_images_now(dir: &Path, kind: &str) -> Result<Vec<ImageInfo>, HostError> {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    let mut names: Vec<String> = entries
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| !n.starts_with('.'))
        .collect();
    names.sort();
    let mut out = Vec::new();
    for name in names {
        let path = dir.join(&name);
        let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
        let host = meta.is_dir() && path.join(HOST_IMAGE_MARK).is_file();
        // An image made from a container image: its record names the
        // digest it was made from, and its files aren't hashed again.
        let made = match (kind, meta.is_dir(), meta.is_file()) {
            ("folder", true, _) | ("ext4", _, true) => crate::oci::read_record(dir, &name),
            _ => None,
        };
        if let Some(record) = made {
            let (digest, bytes, oci) = (record.digest, record.bytes, Some(record.reference));
            out.push(ImageInfo { name, kind: kind.to_string(), digest, bytes, host: false, oci });
            continue;
        }
        let (digest, bytes) = match (kind, meta.is_dir(), meta.is_file()) {
            ("folder", true, _) if host => (host_digest(), 0),
            ("folder", true, _) => {
                let sink = HashSink::default();
                let sink = workspace::write_tar_to(&path, sink)?;
                (sink.digest(), sink.bytes)
            }
            ("ext4", _, true) => ext4_digest(&path, &meta)?,
            _ => continue,
        };
        out.push(ImageInfo { name, kind: kind.to_string(), digest, bytes, host, oci: None });
    }
    Ok(out)
}

/// The digests of ext4 images hashed before, by path, size and change
/// time: an image of 400 MB takes a second or more to hash, and the page
/// lists the images each time it shows its Sessions section.
static EXT4_DIGESTS: Mutex<BTreeMap<PathBuf, KnownDigest>> = Mutex::new(BTreeMap::new());

/// An image's size, its change time and its digest.
type KnownDigest = (u64, Option<std::time::SystemTime>, String);

fn ext4_digest(path: &Path, meta: &std::fs::Metadata) -> io::Result<(String, u64)> {
    let modified = meta.modified().ok();
    if let Some((len, when, digest)) = lock(&EXT4_DIGESTS).get(path) {
        if *len == meta.len() && *when == modified && modified.is_some() {
            return Ok((digest.clone(), *len));
        }
    }
    let mut f = std::fs::File::open(path)?;
    let mut sink = HashSink::default();
    io::copy(&mut f, &mut sink)?;
    let digest = sink.digest();
    lock(&EXT4_DIGESTS).insert(path.to_path_buf(), (sink.bytes, modified, digest.clone()));
    Ok((digest, sink.bytes))
}

#[derive(Default)]
struct HashSink {
    hasher: Sha256,
    bytes: u64,
}

impl HashSink {
    fn digest(&self) -> String {
        format!("sha256:{}", workspace::hex(&self.hasher.clone().finalize()))
    }
}

impl io::Write for HashSink {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.hasher.update(buf);
        self.bytes += buf.len() as u64;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn host_digest() -> String {
    let mut h = Sha256::new();
    for f in ["/etc/os-release", "/var/lib/dpkg/status"] {
        h.update(f.as_bytes());
        h.update(std::fs::read(f).unwrap_or_default());
    }
    format!("sha256:{}", workspace::hex(&h.finalize()))
}

/// The folders and files of this computer's root that the image of its
/// own programs takes, read-only, where this computer has them. Its
/// `/etc` is the image's own, with only these from the computer's: no
/// password file, keys or other secrets the computer keeps there.
pub const HOST_BINDS: [&str; 9] = [
    "/usr",
    "/etc/alternatives",
    "/etc/ssl/certs",
    "/etc/ld.so.cache",
    "/etc/ld.so.conf",
    "/etc/ld.so.conf.d",
    "/etc/localtime",
    "/etc/services",
    "/etc/protocols",
];

/// The top-level folders a computer with a merged `/usr` links into it.
const USR_LINKS: [&str; 6] = ["bin", "sbin", "lib", "lib32", "lib64", "libx32"];

/// Makes or reuses the image of this computer's own programs in
/// `images`: a small root folder whose `/usr` and the files in
/// [`HOST_BINDS`] the gVisor backend mounts read-only from the computer.
/// It needs a merged `/usr`, where `/bin` and the other top-level program
/// folders are links into `/usr`, as on Ubuntu 22.04 and Debian 12 and
/// later. Returns its path, or None where the computer's layout doesn't
/// fit or `images` already holds a folder of that name that isn't one.
pub fn make_host_image(images: &Path) -> io::Result<Option<PathBuf>> {
    let merged = USR_LINKS.iter().all(|d| match std::fs::read_link(Path::new("/").join(d)) {
        Ok(target) => target == Path::new("usr").join(d) || target == Path::new("/usr").join(d),
        Err(_) => !Path::new("/").join(d).exists(),
    });
    if !merged || !Path::new("/usr/bin").is_dir() {
        return Ok(None);
    }
    host_image_in(images)
}

const HOST_IMAGE_READY: &str =
    "This computer's programs, read-only: the sandbox helper mounts /usr and a few files of /etc here.\n";

fn host_image_in(images: &Path) -> io::Result<Option<PathBuf>> {
    let root = images.join(HOST_IMAGE);
    std::fs::create_dir_all(images)?;
    // Another offer may already be running sessions from this folder.
    // Only the caller that created it can write into it.
    match std::fs::create_dir(&root) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            let marker = root.join(HOST_IMAGE_MARK);
            let ready = root.symlink_metadata()?.is_dir()
                && marker.symlink_metadata().is_ok_and(|m| m.is_file() && m.len() == HOST_IMAGE_READY.len() as u64)
                && std::fs::read(marker).is_ok_and(|bytes| bytes == HOST_IMAGE_READY.as_bytes());
            return Ok(ready.then_some(root));
        }
        Err(e) => return Err(e),
    }
    for d in [
        "usr",
        "etc/ssl/certs",
        "etc/alternatives",
        "etc/ld.so.conf.d",
        "tmp",
        "workspace",
        "proc",
        "dev",
        "sys",
        "root",
    ] {
        std::fs::create_dir_all(root.join(d))?;
    }
    #[cfg(unix)]
    for d in USR_LINKS {
        if Path::new("/").join(d).exists() {
            std::os::unix::fs::symlink(Path::new("usr").join(d), root.join(d))?;
        }
    }
    for f in ["etc/ld.so.cache", "etc/ld.so.conf", "etc/localtime", "etc/services", "etc/protocols"] {
        std::fs::write(root.join(f), b"")?;
    }
    std::fs::write(
        root.join("etc/passwd"),
        "root:x:0:0:root:/root:/bin/sh\nagent:x:1000:1000:agent:/workspace:/bin/sh\n",
    )?;
    std::fs::write(root.join("etc/group"), "root:x:0:\nagent:x:1000:\n")?;
    std::fs::write(root.join("etc/hosts"), "127.0.0.1 localhost\n::1 localhost ip6-localhost ip6-loopback\n")?;
    std::fs::write(root.join("etc/hostname"), "session\n")?;
    #[cfg(unix)]
    std::os::unix::fs::symlink("../usr/lib/os-release", root.join("etc/os-release"))?;
    readable_by_all(&root)?;
    std::fs::write(root.join(HOST_IMAGE_MARK), HOST_IMAGE_READY)?;
    Ok(Some(root))
}

/// Folders 0755 and files 0644, whatever the process's umask: a session's
/// user, 1000 unless asked otherwise, reads its root through them.
fn readable_by_all(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            if kind.is_dir() {
                readable_by_all(&entry.path())?;
            } else if kind.is_file() {
                std::fs::set_permissions(entry.path(), std::fs::Permissions::from_mode(0o644))?;
            }
        }
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755))?;
    }
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}

/// Serves the helper on `listener` until the task is dropped. Each
/// connection runs on its own task, so a long command doesn't hold up the
/// others. A peer that is neither root nor in the socket folder's group is
/// refused before it is read, though the folder's permissions keep it out
/// already.
#[cfg(unix)]
pub async fn serve(helper: Arc<Helper>, listener: tokio::net::UnixListener, group: u32) {
    loop {
        let (stream, _) = match listener.accept().await {
            Ok(s) => s,
            Err(e) => {
                log::warn!("the sandbox helper's socket: {e}");
                tokio::time::sleep(Duration::from_millis(200)).await;
                continue;
            }
        };
        let peer = match stream.peer_cred() {
            Ok(c) => Peer { uid: c.uid(), gid: c.gid() },
            Err(e) => {
                log::warn!("the sandbox helper can't tell who connected, and refuses them: {e}");
                continue;
            }
        };
        if !allowed(peer, group) {
            log::warn!("the sandbox helper refused user {} of group {}, outside group {group}", peer.uid, peer.gid);
            continue;
        }
        let helper = helper.clone();
        tokio::spawn(async move { helper.handle(stream).await });
    }
}

/// Whether the helper answers a peer: root, or one in `group`.
pub fn allowed(peer: Peer, group: u32) -> bool {
    peer.uid == 0 || peer.gid == group
}

// --- The service's side. --------------------------------------------------------------

/// A bidirectional byte stream to the helper.
pub trait Duplex: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Duplex for T {}

/// Opens a connection to the helper: its Unix socket, or in tests an
/// in-memory pipe.
pub trait Connector: Send + Sync {
    fn connect(&self) -> BoxFuture<'_, io::Result<Box<dyn Duplex>>>;
}

/// The helper's Unix socket.
pub struct SocketConnector(pub PathBuf);

impl Connector for SocketConnector {
    fn connect(&self) -> BoxFuture<'_, io::Result<Box<dyn Duplex>>> {
        Box::pin(async move {
            #[cfg(unix)]
            {
                let s = tokio::net::UnixStream::connect(&self.0).await.map_err(|e| {
                    io::Error::new(e.kind(), format!("the sandbox helper's socket {}: {e}", self.0.display()))
                })?;
                Ok(Box::new(s) as Box<dyn Duplex>)
            }
            #[cfg(not(unix))]
            {
                Err(io::Error::new(io::ErrorKind::Unsupported, format!("{} needs Linux", self.0.display())))
            }
        })
    }
}

/// The service's end of the protocol.
#[derive(Clone)]
pub struct HelperClient {
    connector: Arc<dyn Connector>,
}

impl HelperClient {
    pub fn new(connector: Arc<dyn Connector>) -> HelperClient {
        HelperClient { connector }
    }

    pub fn socket(path: impl Into<PathBuf>) -> HelperClient {
        HelperClient::new(Arc::new(SocketConnector(path.into())))
    }

    /// Sends one request and `send` bytes after it, and reads the answer's
    /// line. Returns the body, and the stream positioned at the answer's
    /// bytes with their count.
    async fn call(
        &self,
        req: &Request,
        send: Option<&mut (dyn AsyncRead + Unpin + Send)>,
    ) -> Result<(Value, u64, BufReader<Box<dyn Duplex>>), HostError> {
        let mut stream = self.connector.connect().await?;
        write_line(&mut stream, req).await?;
        if let Some(src) = send {
            if let Err(e) = tokio::io::copy(src, &mut stream).await {
                // The helper may refuse before it has read every byte, and
                // close; its answer says why, where the send says only that
                // it was cut off. A send that failed here, at its source,
                // closes its half, so the helper sees the bytes end early
                // and answers.
                let _ = stream.shutdown().await;
                let mut r = BufReader::new(stream);
                if let Ok(line) = read_line(&mut r).await {
                    if let Ok(Reply::Error(w)) = serde_json::from_slice::<Reply>(&line) {
                        return Err(w.into());
                    }
                }
                return Err(e.into());
            }
            // A source that ended short of what the line announced leaves
            // the helper waiting for the rest; the closed half ends that.
            stream.flush().await?;
            let _ = stream.shutdown().await;
        }
        stream.flush().await?;
        let mut r = BufReader::new(stream);
        let line =
            read_line(&mut r).await.map_err(|e| HostError::Protocol(format!("reading the helper's answer: {e}")))?;
        let reply: Reply = serde_json::from_slice(&line)
            .map_err(|e| HostError::Protocol(format!("the sandbox helper's answer can't be read: {e}")))?;
        match reply {
            Reply::Ok { body, bytes } => Ok((body, bytes, r)),
            Reply::Error(w) => Err(w.into()),
        }
    }

    async fn call_json<T: serde::de::DeserializeOwned>(&self, req: &Request) -> Result<T, HostError> {
        let (body, _, _) = self.call(req, None).await?;
        serde_json::from_value(body).map_err(|e| HostError::Protocol(format!("the sandbox helper's answer: {e}")))
    }

    pub async fn hello(&self) -> Result<Hello, HostError> {
        let hello: Hello = self.call_json(&Request::Hello).await?;
        if hello.protocol != PROTOCOL {
            return Err(HostError::NotSupported(format!(
                "the sandbox helper speaks protocol {} and this service {PROTOCOL}; install one release of both",
                hello.protocol
            )));
        }
        Ok(hello)
    }

    pub async fn net_up(&self, range: SessionRange, proxy: SocketAddrV4) -> Result<(), HostError> {
        self.call(&Request::NetUp { range, proxy }, None).await.map(|_| ())
    }

    pub async fn net_down(&self) -> Result<(), HostError> {
        self.call(&Request::NetDown, None).await.map(|_| ())
    }

    pub async fn images(&self) -> Result<Vec<ImageInfo>, HostError> {
        self.call_json(&Request::Images).await
    }

    /// The image the helper made for `offer` from the container image
    /// `digest` names, if it made one.
    pub async fn oci_image(&self, offer: Offer, digest: &crate::oci::Digest) -> Result<Option<String>, HostError> {
        self.call_json(&Request::OciImage { offer, digest: digest.to_string() }).await
    }

    /// Sends a container image to the helper, which checks it and makes the
    /// image `offer`'s backend boots: `named`, what the reference's digest
    /// names; `manifest`, when that is an index; and the layers' files, in
    /// the manifest's order. Returns the image's name.
    pub async fn import_oci(
        &self,
        offer: Offer,
        reference: &crate::oci::Reference,
        named: Vec<u8>,
        manifest: Option<Vec<u8>>,
        layers: &[PathBuf],
    ) -> Result<String, HostError> {
        let req = Request::ImportOci {
            offer,
            reference: reference.to_string(),
            named_bytes: named.len() as u64,
            manifest_bytes: manifest.as_ref().map(|m| m.len() as u64),
        };
        let mut sources: Vec<Box<dyn AsyncRead + Unpin + Send>> = vec![Box::new(io::Cursor::new(named))];
        if let Some(m) = manifest {
            sources.push(Box::new(io::Cursor::new(m)));
        }
        for path in layers {
            sources.push(Box::new(tokio::fs::File::open(path).await?));
        }
        let mut all = Concat { sources, at: 0 };
        let (body, _, _) = self.call(&req, Some(&mut all)).await?;
        serde_json::from_value(body).map_err(|e| HostError::Protocol(format!("the sandbox helper's answer: {e}")))
    }

    /// A backend for `offer` that runs its sessions in the helper.
    /// `name` is the backend the helper runs it on.
    pub fn backend(&self, offer: Offer, name: &str) -> RemoteBackend {
        RemoteBackend {
            client: self.clone(),
            offer,
            name: if name == "firecracker" { "firecracker" } else { "gvisor" },
            network_refused: None,
        }
    }
}

/// A backend whose sandboxes the helper runs.
pub struct RemoteBackend {
    client: HelperClient,
    offer: Offer,
    name: &'static str,
    network_refused: Option<String>,
}

impl RemoteBackend {
    /// The backend, refusing sessions from the network for the reason the
    /// helper's hello gave.
    pub fn refusing_network(self, why: Option<String>) -> RemoteBackend {
        RemoteBackend { network_refused: why, ..self }
    }
}

impl RemoteBackend {
    async fn simple(&self, req: Request) -> Result<(), HostError> {
        self.client.call(&req, None).await.map(|_| ())
    }
}

impl Backend for RemoteBackend {
    fn name(&self) -> &'static str {
        self.name
    }

    fn network_refusal(&self) -> Option<String> {
        self.network_refused.clone()
    }

    fn create<'a>(
        &'a self,
        spec: &'a SessionSpec,
        net: &'a SessionNet,
        restore_from: Option<&'a Path>,
    ) -> BoxFuture<'a, Result<(), HostError>> {
        Box::pin(async move {
            let mut file = match restore_from {
                Some(p) => Some(tokio::fs::File::open(p).await?),
                None => None,
            };
            let restore_bytes = match &file {
                Some(f) => Some(f.metadata().await?.len()),
                None => None,
            };
            let req =
                Request::Create { offer: self.offer, spec: Box::new(spec.clone()), net: net.clone(), restore_bytes };
            let send = file.as_mut().map(|f| f as &mut (dyn AsyncRead + Unpin + Send));
            self.client.call(&req, send).await.map(|_| ())
        })
    }

    fn start<'a>(&'a self, id: &'a SessionId) -> BoxFuture<'a, Result<(), HostError>> {
        Box::pin(self.simple(Request::Start { id: id.clone() }))
    }

    fn exec<'a>(&'a self, id: &'a SessionId, req: &'a ExecRequest) -> BoxFuture<'a, Result<ExecOutput, HostError>> {
        Box::pin(async move {
            let call = Request::Exec {
                id: id.clone(),
                argv: req.argv.clone(),
                env: req.env.clone(),
                cwd: req.cwd.clone(),
                timeout_ms: req.timeout.map(|t| t.as_millis() as u64),
                stdin_bytes: req.stdin.len() as u64,
            };
            let mut stdin = &req.stdin[..];
            let (body, bytes, mut r) = self.client.call(&call, Some(&mut stdin)).await?;
            let code = body.get("code").and_then(Value::as_i64).and_then(|c| i32::try_from(c).ok());
            let split = body.get("stdout_bytes").and_then(Value::as_u64).unwrap_or(bytes).min(bytes);
            let mut out = read_exact_vec(&mut r, bytes).await?;
            let stderr = out.split_off(split as usize);
            Ok(ExecOutput { code, stdout: out, stderr })
        })
    }

    fn checkpoint<'a>(
        &'a self,
        id: &'a SessionId,
        checkpoints: &'a Path,
    ) -> BoxFuture<'a, Result<Checkpoint, HostError>> {
        Box::pin(async move {
            let (body, bytes, mut r) = self.client.call(&Request::Checkpoint { id: id.clone() }, None).await?;
            let said = body.get("sha256").and_then(Value::as_str).unwrap_or_default().to_string();
            tokio::fs::create_dir_all(checkpoints).await?;
            let tmp = checkpoints.join(format!(".helper-{id}-{}.tar", std::process::id()));
            let sha256 = match copy_exact(&mut r, bytes, &tmp).await {
                Ok(s) => s,
                Err(e) => {
                    let _ = tokio::fs::remove_file(&tmp).await;
                    return Err(e.into());
                }
            };
            if sha256 != said {
                let _ = tokio::fs::remove_file(&tmp).await;
                return Err(HostError::Protocol(format!(
                    "the checkpoint from the sandbox helper hashes to {sha256}, not the {said} it named"
                )));
            }
            let path = checkpoints.join(format!("{sha256}.tar"));
            tokio::fs::rename(&tmp, &path).await?;
            Ok(Checkpoint { sha256, bytes, path })
        })
    }

    fn status<'a>(&'a self, id: &'a SessionId) -> BoxFuture<'a, Result<GuestStatus, HostError>> {
        Box::pin(async move { self.client.call_json(&Request::Status { id: id.clone() }).await })
    }

    fn stop<'a>(&'a self, id: &'a SessionId) -> BoxFuture<'a, Result<(), HostError>> {
        Box::pin(self.simple(Request::Stop { id: id.clone() }))
    }

    fn destroy<'a>(&'a self, id: &'a SessionId) -> BoxFuture<'a, Result<(), HostError>> {
        Box::pin(self.simple(Request::Destroy { id: id.clone() }))
    }

    fn sleep<'a>(&'a self, id: &'a SessionId) -> BoxFuture<'a, Result<SleepInfo, HostError>> {
        Box::pin(async move { self.client.call_json(&Request::Sleep { id: id.clone() }).await })
    }

    fn wake<'a>(&'a self, id: &'a SessionId, generation: u32) -> BoxFuture<'a, Result<WakeInfo, HostError>> {
        Box::pin(async move { self.client.call_json(&Request::Wake { id: id.clone(), generation }).await })
    }

    fn asleep(&self) -> BoxFuture<'_, Result<Vec<SleepRecord>, HostError>> {
        Box::pin(async move { self.client.call_json(&Request::Asleep).await })
    }

    /// A session's cgroup, which the helper or runsc made, is readable by
    /// anyone, so the service reads it itself. Under Firecracker's jailer
    /// it is named after the session's jail.
    fn cpu_usage_us(&self, id: &SessionId) -> Option<u64> {
        match self.name {
            "gvisor" => privileged::cgroup_cpu_usage_us(id.as_str()),
            "firecracker" => privileged::cgroup_cpu_usage_us(id.as_str())
                .or_else(|| privileged::cgroup_cpu_usage_us(&crate::jailer::session_jail_id(id))),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::fake::FakeBackend;
    use crate::net::DEFAULT_PROXY;
    use crate::runner::fake::FakeRunner;

    const MIB: u64 = 1 << 20;

    /// Connects to a helper in this process through an in-memory pipe.
    struct InMemory(Arc<Helper>);

    impl Connector for InMemory {
        fn connect(&self) -> BoxFuture<'_, io::Result<Box<dyn Duplex>>> {
            let (client, server) = tokio::io::duplex(1 << 16);
            let helper = self.0.clone();
            tokio::spawn(async move { helper.handle(server).await });
            Box::pin(async move { Ok(Box::new(client) as Box<dyn Duplex>) })
        }
    }

    fn temp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ai-host-helper-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    struct Setup {
        helper: Arc<Helper>,
        fake: Arc<FakeBackend>,
        runner: Arc<FakeRunner>,
        client: HelperClient,
        dir: PathBuf,
    }

    fn setup(tag: &str) -> Setup {
        setup_with(tag, Limits { cpu_millis: 2000, memory_bytes: 2048 * MIB, disk_bytes: 4096 * MIB, pids: 512 })
    }

    fn setup_with(tag: &str, max: Limits) -> Setup {
        let dir = temp(tag);
        std::fs::create_dir_all(dir.join("images/rootfs/bin")).unwrap();
        std::fs::write(dir.join("images/rootfs/bin/sh"), "#!").unwrap();
        std::fs::write(dir.join("images/disk.ext4"), "ext4").unwrap();
        let fake = Arc::new(FakeBackend::default());
        let runner = Arc::new(FakeRunner::default());
        let mut offers = BTreeMap::new();
        offers.insert(
            Offer::Vm,
            HelperOffer {
                sessions: dir.join("sessions"),
                backend: fake.clone(),
                max,
                max_sessions: 2,
                images: dir.join("images"),
                gpu: None,
                gpu_error: None,
            },
        );
        let cfg = HelperConfig {
            offers,
            session_network: Some(SessionRange::DEFAULT),
            proxy_listen: None,
            runner: runner.clone(),
            work: dir.join("work"),
        };
        let helper = Arc::new(Helper::new(cfg, "test"));
        let client = HelperClient::new(Arc::new(InMemory(helper.clone())));
        Setup { helper, fake, runner, client, dir }
    }

    fn spec(id: &str, image: &str) -> SessionSpec {
        let mut s: SessionSpec = crate::fixtures::spec();
        s.id = SessionId::new(id).unwrap();
        s.image.path = image.into();
        s.limits = Limits { cpu_millis: 1000, memory_bytes: 512 * MIB, disk_bytes: 256 * MIB, pids: 128 };
        s
    }

    fn net(index: u16) -> SessionNet {
        SessionNet::for_index(SessionRange::DEFAULT, index, DEFAULT_PROXY)
    }

    /// Each start of the helper answers with its own instance, which the
    /// service compares to tell that the helper started again. A hello
    /// from a helper before it, with none, still reads.
    #[tokio::test]
    async fn each_start_of_the_helper_says_which_it_is() {
        let (a, b) = (setup("instance-a"), setup("instance-b"));
        let (first, second) = (a.client.hello().await.unwrap(), b.client.hello().await.unwrap());
        assert!(!first.instance.is_empty());
        assert_ne!(first.instance, second.instance);
        assert_eq!(a.client.hello().await.unwrap().instance, first.instance, "the same start answers the same");
        let old: Hello =
            serde_json::from_value(json!({"protocol": PROTOCOL, "version": "0.1.0-rc.8", "offers": []})).unwrap();
        assert_eq!(old.instance, "");
        // The started helper holds none of the sessions the one before
        // ran: it answers a destroy with "no session".
        let gone = b.client.backend(Offer::Vm, "fake").destroy(&SessionId::new("ran-before").unwrap()).await;
        assert!(matches!(gone, Err(HostError::UnknownSession(_))), "{gone:?}");
    }

    #[tokio::test]
    async fn hello_names_the_offers_and_their_bounds() {
        let s = setup("hello");
        let hello = s.client.hello().await.unwrap();
        assert_eq!(hello.protocol, PROTOCOL);
        assert_eq!(hello.offers.len(), 1);
        assert_eq!((hello.offers[0].offer, hello.offers[0].backend.as_str()), (Offer::Vm, "fake"));
        assert_eq!(hello.offers[0].max_sessions, 2);
        assert_eq!((hello.offers[0].gpu.as_ref(), hello.offers[0].gpu_error.as_ref()), (None, None));
    }

    #[test]
    fn a_gpu_the_helpers_config_doesnt_give_is_refused() {
        let device = |index: u32| GpuDevice {
            index,
            uuid: format!("GPU-{index}"),
            name: "NVIDIA L4".into(),
            memory_bytes: 23034 << 20,
            minor: index,
            mig: false,
        };
        let max = Limits { cpu_millis: 2000, memory_bytes: 2048 * MIB, disk_bytes: 4096 * MIB, pids: 512 };
        let mut o = HelperOffer {
            sessions: PathBuf::from("/sessions"),
            backend: Arc::new(FakeBackend::default()),
            max,
            max_sessions: 2,
            images: PathBuf::from("/images"),
            gpu: None,
            gpu_error: Some("this computer's NVIDIA driver is 575.51.02".into()),
        };
        let mut s = spec("g", "rootfs");
        check_gpu(&s, &o, Offer::Vm).unwrap();
        s.gpu = Some(crate::gpu::GpuGrant::of(&device(1), "580.95.05"));
        let e = check_gpu(&s, &o, Offer::Vm).unwrap_err().to_string();
        assert!(e.contains("gives the vm offer's sessions no GPU: this computer's NVIDIA driver is 575.51.02"), "{e}");
        o.gpu = Some(GpuBounds { driver: "580.95.05".into(), devices: vec![device(0)] });
        let e = check_gpu(&s, &o, Offer::Vm).unwrap_err().to_string();
        assert!(e.contains("doesn't give GPU 1 (GPU-1)"), "{e}");
        o.gpu.as_mut().unwrap().devices.push(device(1));
        check_gpu(&s, &o, Offer::Vm).unwrap();
        // The bounds cross the socket in Hello.
        let b = OfferBounds {
            offer: Offer::Vm,
            backend: "gvisor".into(),
            max,
            max_sessions: 2,
            images: PathBuf::from("/images"),
            gpu: o.gpu.clone(),
            gpu_error: None,
            notes: vec!["each VM's Firecracker runs under its jailer".into()],
            refused: None,
            network_refused: Some("no jailer".into()),
        };
        let back: OfferBounds = serde_json::from_str(&serde_json::to_string(&b).unwrap()).unwrap();
        assert_eq!(back, b);
    }

    #[tokio::test]
    async fn a_session_runs_end_to_end_through_the_socket() {
        let s = setup("e2e");
        s.client.net_up(SessionRange::DEFAULT, DEFAULT_PROXY).await.unwrap();
        let lines = s.runner.lines();
        assert!(lines.iter().any(|l| l.starts_with("nft -f ")), "{lines:?}");
        let b = s.client.backend(Offer::Vm, "gvisor");
        assert_eq!(b.name(), "gvisor");
        let sp = spec("work-1", "rootfs");
        b.create(&sp, &net(0), None).await.unwrap();
        b.start(&sp.id).await.unwrap();
        let mut req = ExecRequest::new(["cat"]);
        req.stdin = b"echoed back".to_vec();
        let out = b.exec(&sp.id, &req).await.unwrap();
        // The fake echoes stdin as stdout.
        assert_eq!((out.code, &out.stdout[..], &out.stderr[..]), (Some(0), &b"echoed back"[..], &b""[..]));
        assert_eq!(b.status(&sp.id).await.unwrap(), GuestStatus::Running);
        b.stop(&sp.id).await.unwrap();
        b.destroy(&sp.id).await.unwrap();
        assert_eq!(s.fake.calls(), ["create", "start", "exec cat", "status", "stop", "destroy"]);
        // A destroyed session is gone from the helper.
        let e = b.start(&sp.id).await.unwrap_err();
        assert!(matches!(e, HostError::UnknownSession(_)), "{e}");
    }

    #[tokio::test]
    async fn the_helper_rewrites_the_image_path_to_its_own_folder() {
        let s = setup("image");
        s.client.net_up(SessionRange::DEFAULT, DEFAULT_PROXY).await.unwrap();
        let b = s.client.backend(Offer::Vm, "gvisor");
        let outside = s.dir.join("elsewhere");
        std::fs::create_dir_all(&outside).unwrap();
        let cases = [
            (outside.to_string_lossy().into_owned(), "inside"),
            ("../elsewhere".to_string(), "inside"),
            (".".to_string(), "inside"),
            ("missing".to_string(), "no image"),
            ("disk.ext4".to_string(), "not a folder"),
        ];
        for (path, want) in cases {
            let e = b.create(&spec("bad", &path), &net(0), None).await.unwrap_err().to_string();
            assert!(e.contains(want), "{path}: wanted {want:?} in {e}");
        }
        assert!(s.fake.calls().is_empty(), "nothing was made");
        let canonical = std::fs::canonicalize(s.dir.join("images/rootfs")).unwrap();
        assert_eq!(image_path(&s.dir.join("images"), "rootfs", "folder").unwrap(), canonical.to_string_lossy());
    }

    #[tokio::test]
    async fn a_failed_create_releases_only_an_empty_reservation() {
        let s = setup("retry");
        s.client.net_up(SessionRange::DEFAULT, DEFAULT_PROXY).await.unwrap();
        let backend = s.client.backend(Offer::Vm, "gvisor");
        s.fake.fail("create");
        let session = spec("retry", "rootfs");
        for _ in 0..2 {
            assert!(backend.create(&session, &net(0), None).await.is_err());
        }
        assert_eq!(s.fake.calls(), ["create", "create"]);
        let sessions = s.dir.join("sessions");
        create_session_dir(&sessions, &session.id).unwrap();
        let dir = sessions.join("retry");
        std::fs::write(dir.join("workspace.ext4"), b"keep").unwrap();
        release_empty_session(&sessions, &session.id);
        assert!(owns_session_dir(&dir, &session.id));
        assert_eq!(std::fs::read(dir.join("workspace.ext4")).unwrap(), b"keep");
    }

    #[tokio::test]
    async fn limits_slots_and_counts_are_the_helpers_own() {
        let s = setup("limits");
        let b = s.client.backend(Offer::Vm, "gvisor");
        let e = b.create(&spec("early", "rootfs"), &net(0), None).await.unwrap_err().to_string();
        assert!(e.contains("network is down"), "{e}");
        s.client.net_up(SessionRange::DEFAULT, DEFAULT_PROXY).await.unwrap();

        let mut big = spec("big", "rootfs");
        big.limits.memory_bytes = 4096 * MIB;
        let e = b.create(&big, &net(0), None).await.unwrap_err().to_string();
        assert!(e.contains("memory_bytes 4294967296 is over the sandbox helper's most"), "{e}");

        // An address outside the range, or one that isn't the slot's.
        let mut wrong = net(1);
        wrong.guest_ip = "192.0.2.2".parse().unwrap();
        let e = b.create(&spec("addr", "rootfs"), &wrong, None).await.unwrap_err().to_string();
        assert!(e.contains("isn't slot 1"), "{e}");
        let other = SessionNet::for_index("172.30.0.0/16".parse().unwrap(), 1, DEFAULT_PROXY);
        assert!(b.create(&spec("addr", "rootfs"), &other, None).await.is_err());

        b.create(&spec("a", "rootfs"), &net(0), None).await.unwrap();
        let e = b.create(&spec("a", "rootfs"), &net(1), None).await.unwrap_err().to_string();
        assert!(e.contains("already runs"), "{e}");
        let e = b.create(&spec("b", "rootfs"), &net(0), None).await.unwrap_err().to_string();
        assert!(e.contains("another session has slot 0"), "{e}");
        b.create(&spec("b", "rootfs"), &net(1), None).await.unwrap();
        let e = b.create(&spec("c", "rootfs"), &net(2), None).await.unwrap_err().to_string();
        assert!(e.contains("at most 2 sessions"), "{e}");

        // The hosting offer isn't in this helper's config.
        let h = s.client.backend(Offer::Hosting, "gvisor");
        let e = h.create(&spec("h", "rootfs"), &net(3), None).await.unwrap_err();
        assert!(matches!(e, HostError::NotSupported(_)), "{e}");
    }

    #[tokio::test]
    async fn net_up_takes_only_its_range_and_ends_what_ran() {
        let s = setup("net");
        let e = s.client.net_up("172.30.0.0/16".parse().unwrap(), DEFAULT_PROXY).await.unwrap_err().to_string();
        assert!(e.contains("as the helper's config names"), "{e}");
        let e = s.client.net_up(SessionRange::DEFAULT, "192.0.2.1:3128".parse().unwrap()).await.unwrap_err();
        assert!(e.to_string().contains("reach the proxy at 10.65.255.254:3128"), "{e}");
        s.client.net_up(SessionRange::DEFAULT, DEFAULT_PROXY).await.unwrap();
        let b = s.client.backend(Offer::Vm, "gvisor");
        b.create(&spec("left", "rootfs"), &net(0), None).await.unwrap();
        // A service that starts again finds nothing of the run before.
        s.client.net_up(SessionRange::DEFAULT, DEFAULT_PROXY).await.unwrap();
        assert_eq!(s.fake.calls(), ["create", "destroy"]);
        s.client.net_down().await.unwrap();
        assert!(s.runner.lines().last().unwrap().starts_with("ip link del ai6529-proxy"));
    }

    #[tokio::test]
    async fn a_checkpoint_and_a_restore_cross_the_socket_whole() {
        let s = setup("tars");
        s.client.net_up(SessionRange::DEFAULT, DEFAULT_PROXY).await.unwrap();
        let b = s.client.backend(Offer::Vm, "gvisor");
        let tar = s.dir.join("from.tar");
        std::fs::write(&tar, vec![7u8; 300_000]).unwrap();
        b.create(&spec("r", "rootfs"), &net(0), Some(&tar)).await.unwrap();
        assert!(!s.dir.join("work/restores/r.tar").exists(), "the helper's copy is gone");

        // The fake writes no file for its checkpoint; the helper's answer
        // then carries no bytes and the hash can't match.
        let out = s.dir.join("out");
        let e = b.checkpoint(&SessionId::new("r").unwrap(), &out).await.unwrap_err().to_string();
        assert!(e.contains("hashes to"), "{e}");

        // A real file goes across and keeps its hash.
        let data = b"a workspace's tar".repeat(10_000);
        let sha = workspace::hex(&Sha256::digest(&data));
        let (client, server) = tokio::io::duplex(1 << 12);
        let path = s.dir.join("cp.tar");
        std::fs::write(&path, &data).unwrap();
        let send = tokio::spawn(async move {
            let mut w = server;
            let answer = Answer { body: json!({ "sha256": sha }), data: Data::File(path) };
            let bytes = answer.data.len();
            write_line(&mut w, &Reply::Ok { body: answer.body, bytes }).await.unwrap();
            answer.data.send(&mut w).await.unwrap();
        });
        let mut r = BufReader::new(client);
        let line = read_line(&mut r).await.unwrap();
        let Reply::Ok { body, bytes } = serde_json::from_slice(&line).unwrap() else { panic!() };
        let got = copy_exact(&mut r, bytes, &s.dir.join("got.tar")).await.unwrap();
        assert_eq!(got, body["sha256"].as_str().unwrap());
        send.await.unwrap();
        assert!(!s.dir.join("cp.tar").exists(), "the helper deletes its copy once sent");
    }

    /// A container image crosses to the helper whole, and the helper checks
    /// each digest itself: the named document's, then each layer's, before
    /// it makes anything.
    #[tokio::test]
    async fn container_images_cross_whole_and_every_digest_is_checked_again() {
        use crate::oci;
        // A small disk limit, so the import's room check asks for little
        // more than 1 GiB.
        let s =
            setup_with("oci", Limits { cpu_millis: 2000, memory_bytes: 2048 * MIB, disk_bytes: 64 * MIB, pids: 512 });
        let mut b = tar::Builder::new(Vec::new());
        let mut h = tar::Header::new_ustar();
        h.set_entry_type(tar::EntryType::Regular);
        h.set_mode(0o644);
        h.set_size(5);
        b.append_data(&mut h, "etc/hostname", &b"test\n"[..]).unwrap();
        let layer = b.into_inner().unwrap();
        let manifest = json!({
            "schemaVersion": 2,
            "mediaType": oci::OCI_MANIFEST,
            "config": {"mediaType": "application/vnd.oci.image.config.v1+json",
                       "digest": format!("sha256:{}", "c".repeat(64)), "size": 2},
            "layers": [{"mediaType": "application/vnd.oci.image.layer.v1.tar",
                        "digest": oci::sha256(&layer).to_string(), "size": layer.len()}],
        })
        .to_string()
        .into_bytes();
        let reference = oci::Reference::parse(&format!("example.com/x@{}", oci::sha256(&manifest))).unwrap();
        let good = s.dir.join("layer.tar");
        std::fs::write(&good, &layer).unwrap();
        let mut flipped = layer.clone();
        flipped[600] ^= 1;
        let bad = s.dir.join("flipped.tar");
        std::fs::write(&bad, &flipped).unwrap();
        let work = s.dir.join("work/oci").join(reference.digest.hex());
        assert_eq!(s.client.oci_image(Offer::Vm, &reference.digest).await.unwrap(), None);

        // A document past 4 MiB is refused before it is read.
        let (mut raw, server) = tokio::io::duplex(1 << 12);
        let helper = s.helper.clone();
        tokio::spawn(async move { helper.handle(server).await });
        let line =
            json!({"op": "import_oci", "offer": "vm", "reference": reference.to_string(), "named_bytes": 5 << 20});
        raw.write_all(format!("{line}\n").as_bytes()).await.unwrap();
        let reply: Reply = serde_json::from_slice(&read_line(&mut BufReader::new(raw)).await.unwrap()).unwrap();
        let Reply::Error(w) = reply else { panic!("a 5 MiB manifest was taken") };
        assert!(w.message.contains("an image manifest of"), "{w:?}");

        // The named document must hash to the reference's digest.
        let other = reference.with_digest(oci::Digest::from_hex(&"d".repeat(64)).unwrap());
        let e = s
            .client
            .import_oci(Offer::Vm, &other, manifest.clone(), None, std::slice::from_ref(&good))
            .await
            .unwrap_err();
        assert!(e.to_string().contains("another SHA-256"), "{e}");

        // A layer whose bytes changed, at the same size, is refused.
        let e = s.client.import_oci(Offer::Vm, &reference, manifest.clone(), None, &[bad]).await.unwrap_err();
        assert!(e.to_string().contains("layer 1 came with another SHA-256"), "{e}");
        assert!(!work.exists(), "the helper deletes what it received");

        // Whole and matching, it reaches the import: as root it makes the
        // image; otherwise the import refuses, since it can't set owners.
        let made = s.client.import_oci(Offer::Vm, &reference, manifest, None, &[good]).await;
        #[cfg(unix)]
        if oci::keeps_owners() {
            let name = made.unwrap();
            assert_eq!(name, format!("oci-{}", reference.digest.hex()));
            assert_eq!(std::fs::read(s.dir.join("images").join(&name).join("etc/hostname")).unwrap(), b"test\n");
            assert_eq!(s.client.oci_image(Offer::Vm, &reference.digest).await.unwrap(), Some(name));
        } else {
            let e = made.unwrap_err().to_string();
            assert!(e.contains("is made as root"), "{e}");
        }
        #[cfg(not(unix))]
        assert!(made.unwrap_err().to_string().contains("needs Linux"));
        assert!(!work.exists(), "the helper deletes what it received");
    }

    #[tokio::test]
    async fn bad_requests_are_refused_plainly() {
        let s = setup("bad");
        for (line, want) in [
            ("{\"op\":\"format_disk\"}\n", "unknown variant"),
            ("{\"op\":\"start\",\"id\":\"../etc\"}\n", "session ID"),
            ("{\"op\":\"start\",\"id\":\"x\",\"extra\":1}\n", "unknown field"),
            ("not json\n", "can't read the request"),
        ] {
            let (mut client, server) = tokio::io::duplex(1 << 12);
            let h = s.helper.clone();
            tokio::spawn(async move { h.handle(server).await });
            client.write_all(line.as_bytes()).await.unwrap();
            let mut r = BufReader::new(client);
            let reply: Reply = serde_json::from_slice(&read_line(&mut r).await.unwrap()).unwrap();
            let Reply::Error(w) = reply else { panic!("{line} was answered") };
            assert!(w.message.contains(want), "{line}: {w:?}");
        }
        let e = s.client.backend(Offer::Vm, "gvisor").start(&SessionId::new("nobody").unwrap()).await.unwrap_err();
        assert!(matches!(e, HostError::UnknownSession(_)));
    }

    #[tokio::test]
    async fn image_and_file_digests_are_the_known_answers() {
        let dir = temp("known-answers");
        for (input, want) in crate::fixtures::sha256_answers() {
            let mut sink = HashSink::default();
            io::copy(&mut &input[..], &mut sink).unwrap();
            assert_eq!((sink.digest(), sink.bytes), (format!("sha256:{want}"), input.len() as u64));
            let file = dir.join("copy");
            let got = copy_exact(&mut &input[..], input.len() as u64, &file).await.unwrap();
            assert_eq!(got, want);
            assert_eq!(std::fs::read(&file).unwrap(), input);
        }
    }

    #[test]
    fn errors_keep_their_kind_across_the_socket() {
        let cases = [
            HostError::Invalid("x".into()),
            HostError::NotSupported("y".into()),
            HostError::UnknownSession("s".into()),
            HostError::Timeout("t".into()),
            HostError::Command { command: "runsc start".into(), code: Some(2), stderr: "no".into() },
        ];
        for e in cases {
            let back = HostError::from(WireError::from(&e));
            assert_eq!(back.to_string(), e.to_string());
        }
    }

    #[test]
    fn only_root_and_the_group_get_in() {
        assert!(allowed(Peer { uid: 0, gid: 0 }, 997));
        assert!(allowed(Peer { uid: 998, gid: 997 }, 997));
        assert!(!allowed(Peer { uid: 1000, gid: 1000 }, 997));
    }

    #[tokio::test]
    async fn images_are_listed_with_their_digests() {
        let s = setup("list");
        let folders = list_images(&s.dir.join("images"), "folder").await.unwrap();
        assert_eq!(folders.len(), 1);
        assert_eq!((folders[0].name.as_str(), folders[0].kind.as_str()), ("rootfs", "folder"));
        assert!(folders[0].digest.starts_with("sha256:") && folders[0].digest.len() == 71);
        // The same files give the same digest.
        let again = list_images(&s.dir.join("images"), "folder").await.unwrap();
        assert_eq!(folders[0].digest, again[0].digest);
        std::fs::write(s.dir.join("images/rootfs/bin/sh"), "changed").unwrap();
        let changed = list_images(&s.dir.join("images"), "folder").await.unwrap();
        assert_ne!(folders[0].digest, changed[0].digest);
        let files = list_images(&s.dir.join("images"), "ext4").await.unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].digest, format!("sha256:{}", workspace::hex(&Sha256::digest(b"ext4"))));
        assert!(list_images(&s.dir.join("none"), "folder").await.unwrap().is_empty());
        let both = s.client.images().await.unwrap();
        assert_eq!(both.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(), ["rootfs"]);
    }

    #[test]
    fn a_second_offer_leaves_the_first_offers_image_in_place() {
        let dir = temp("shared-host");
        let root = dir.join(HOST_IMAGE);
        std::fs::create_dir(&root).unwrap();
        let held = root.join("in-use");
        std::fs::write(&held, b"first offer").unwrap();
        let marker = root.join(HOST_IMAGE_MARK);
        assert_eq!(host_image_in(&dir).unwrap(), None);
        std::fs::write(&marker, b"unfinished").unwrap();
        assert_eq!(host_image_in(&dir).unwrap(), None);
        std::fs::write(&marker, HOST_IMAGE_READY).unwrap();
        for _ in 0..2 {
            assert_eq!(host_image_in(&dir).unwrap().as_ref(), Some(&root));
            assert_eq!(std::fs::read(&held).unwrap(), b"first offer");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_host_image_is_a_skeleton_of_links_and_a_few_files() {
        let dir = temp("hostimg");
        let Some(root) = make_host_image(&dir).unwrap() else { return };
        assert!(root.join(HOST_IMAGE_MARK).is_file());
        assert_eq!(std::fs::read_link(root.join("bin")).unwrap(), Path::new("usr/bin"));
        assert!(std::fs::read_to_string(root.join("etc/passwd")).unwrap().contains("agent:x:1000"));
        assert!(!root.join("etc/shadow").exists());
        // A session's user reads it under any umask the helper runs with.
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(root.join("etc")).unwrap().permissions().mode() & 0o777, 0o755);
        assert_eq!(std::fs::metadata(root.join("etc/passwd")).unwrap().permissions().mode() & 0o777, 0o644);
        // A second start must keep the directory a running session holds.
        use std::os::unix::fs::MetadataExt;
        let held = std::fs::File::open(&root).unwrap();
        assert_eq!(make_host_image(&dir).unwrap().as_ref(), Some(&root));
        assert_eq!(held.metadata().unwrap().ino(), root.metadata().unwrap().ino());
        std::fs::remove_file(root.join(HOST_IMAGE_MARK)).unwrap();
        assert!(make_host_image(&dir).unwrap().is_none());
    }
}
