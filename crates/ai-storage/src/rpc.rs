//! A client for Kubo's RPC API: HTTP POST to `/api/v0/<command>` on the
//! loopback address the node was configured with.
//!
//! The RPC API can do anything to the node, which is why the node listens
//! for it on loopback only, this client never talks to another host, and
//! the service's node takes only calls that carry its secret
//! ([`KuboClient::with_secret`]).

use std::fmt;
use std::io;
use std::net::SocketAddr;
use std::path::Path;
use std::pin::Pin;
use std::str::FromStr;
use std::task::{Context, Poll};
use std::time::Duration;

use cid::Cid;
use http_body_util::combinators::BoxBody;
use http_body_util::{BodyExt, Full};
use hyper::body::{Body, Bytes, Frame, Incoming, SizeHint};
use hyper::header::HeaderValue;
use hyper::{header, Request, Response};
use hyper_util::client::legacy::{connect::HttpConnector, Client};
use hyper_util::rt::TokioExecutor;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, ReadBuf};

use crate::proof::{BlockSource, SourceError, MAX_BLOCK_BYTES};

/// Kubo 0.43.1 pins this empty UnixFS directory even with `init --empty-repo`.
pub(crate) const INITIAL_DIR: &str = "QmUNLLsPACCz1vLxQVkXqqLX5R1X345qqfHbsf67hvA3Nn";

/// Responses other than blocks and streamed lists are small JSON objects;
/// a pin list of a few hundred thousand CIDs still fits.
const MAX_JSON_BYTES: usize = 64 * 1024 * 1024;

/// A request body: small ones whole, a file streamed from disk.
type ReqBody = BoxBody<Bytes, io::Error>;

fn whole(bytes: Bytes) -> ReqBody {
    Full::new(bytes).map_err(|never| match never {}).boxed()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RpcError {
    /// No connection, or the connection broke.
    Transport(String),
    Timeout,
    /// Kubo answered with an error.
    Kubo {
        status: u16,
        message: String,
    },
    /// The response was not what this Kubo command returns.
    Decode(String),
    TooLarge,
}

impl RpcError {
    /// True when Kubo said it does not have a block, as it does for
    /// `block/get` with `offline=true`.
    pub fn is_not_found(&self) -> bool {
        matches!(self, RpcError::Kubo { message, .. }
            if message.contains("not found") || message.contains("could not find"))
    }

    /// True when Kubo refused to unpin or list something that is not
    /// pinned.
    pub fn is_not_pinned(&self) -> bool {
        matches!(self, RpcError::Kubo { message, .. } if message.contains("not pinned"))
    }

    /// True when Kubo refused the call's credential, or its lack of one:
    /// HTTP 403, as Kubo answers, or 401.
    pub fn is_unauthorized(&self) -> bool {
        matches!(self, RpcError::Kubo { status: 401 | 403, .. })
    }
}

impl fmt::Display for RpcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RpcError::Transport(e) => write!(f, "Kubo RPC: {e}"),
            RpcError::Timeout => write!(f, "Kubo RPC: timed out"),
            RpcError::Kubo { status, message } => write!(f, "Kubo RPC: {status}: {message}"),
            RpcError::Decode(e) => write!(f, "Kubo RPC: unexpected response: {e}"),
            RpcError::TooLarge => write!(f, "Kubo RPC: response too large"),
        }
    }
}

impl std::error::Error for RpcError {}

/// What `add` returned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Added {
    pub cid: Cid,
    /// The cumulative size Kubo reports: the file's bytes plus the dag-pb
    /// nodes over them.
    pub size: u64,
}

/// What `repo/stat` returned.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub struct RepoStat {
    /// Bytes the repository uses on disk, pinned or not.
    #[serde(rename = "RepoSize")]
    pub repo_size: u64,
    /// `Datastore.StorageMax`, in bytes.
    #[serde(rename = "StorageMax")]
    pub storage_max: u64,
    #[serde(rename = "NumObjects", default)]
    pub num_objects: u64,
}

/// What the node sent and received since it started.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Traffic {
    /// Blocks handed to peers that asked for them, and their bytes.
    pub blocks_sent: u64,
    pub block_bytes_sent: u64,
    /// Bytes of blocks that came from peers.
    pub block_bytes_received: u64,
    /// Every byte in and out over libp2p, the DHT's included.
    pub total_in: u64,
    pub total_out: u64,
}

/// What `dag/stat` returned for one DAG.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DagSize {
    pub bytes: u64,
    pub blocks: u64,
}

/// A client for one Kubo node's RPC API.
#[derive(Clone, Debug)]
pub struct KuboClient {
    authority: String,
    block_users: std::sync::Arc<tokio::sync::RwLock<()>>,
    offer_stop: Option<tokio::sync::watch::Receiver<bool>>,
    http: Client<HttpConnector, ReqBody>,
    timeout: Duration,
    /// `Bearer <secret>`, sent on every call. Marked sensitive, so the
    /// client's `Debug` output leaves it out.
    auth: Option<HeaderValue>,
}

/// The settings of the `unixfs-v1-2025` profile that `add` takes as
/// options: CIDv1, raw leaves, 1 MiB chunks, SHA2-256.
fn add_query(pin: bool) -> [(&'static str, &'static str); 6] {
    [
        ("cid-version", "1"),
        ("raw-leaves", "true"),
        ("chunker", "size-1048576"),
        ("hash", "sha2-256"),
        ("pin", if pin { "true" } else { "false" }),
        ("progress", "false"),
    ]
}

/// The multipart lines before and after one file's bytes. `abspath` is the
/// file's path on this machine, which Kubo's filestore records in place of
/// the bytes.
fn file_part(boundary: &str, name: &str, abspath: Option<&Path>) -> (String, String) {
    let mut head = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{}\"\r\n",
        encode_component(name)
    );
    if let Some(path) = abspath {
        let text = path.to_string_lossy();
        // Kubo reads `Abspath-Encoded` first and unescapes it, so a path of
        // any characters arrives whole. `Abspath` is for releases that read
        // only that header, and goes in only when it can't break a line.
        head.push_str(&format!("Abspath-Encoded: {}\r\n", encode_component(&text)));
        if text.chars().all(|c| c.is_ascii() && !c.is_ascii_control()) {
            head.push_str(&format!("Abspath: {text}\r\n"));
        }
    }
    head.push_str("Content-Type: application/octet-stream\r\n\r\n");
    (head, format!("\r\n--{boundary}--\r\n"))
}

/// What [`KuboClient::add_from_disk`] has Kubo do with a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AddMode {
    /// Chunk and hash the file and store nothing: `only-hash`. The CID
    /// comes back, and Kubo holds none of the file.
    HashOnly,
    /// Store a copy of the file's blocks in Kubo's own store, so the bytes
    /// are on disk twice: in the file and in Kubo.
    Copy,
    /// Keep the file's blocks as references into the file on disk, in
    /// Kubo's filestore (`nocopy`), so the bytes are stored once, in the
    /// file. Kubo takes references only to files inside the folder that
    /// holds its repository, and reads each block from the file again,
    /// checked against its CID, whenever the block is asked for.
    Reference,
}

/// What `add` answers: one line per file and directory, the file's last.
fn parse_added(out: &[u8]) -> Result<Added, RpcError> {
    #[derive(Deserialize)]
    struct Line {
        #[serde(rename = "Hash")]
        hash: Option<String>,
        #[serde(rename = "Size")]
        size: Option<serde_json::Value>,
    }
    let last = lines(out)
        .filter_map(|l| serde_json::from_slice::<Line>(l).ok())
        .filter(|l| l.hash.is_some())
        .last()
        .ok_or_else(|| RpcError::Decode("add returned no CID".into()))?;
    let cid = parse_cid(last.hash.as_deref().unwrap_or_default())?;
    let size = match last.size {
        Some(serde_json::Value::String(s)) => s.parse().unwrap_or(0),
        Some(serde_json::Value::Number(n)) => n.as_u64().unwrap_or(0),
        _ => 0,
    };
    Ok(Added { cid, size })
}

/// A multipart boundary that nobody can guess, so a file can't end its own
/// part early by holding the boundary. `RandomState` takes its keys from
/// the operating system's random source.
fn unguessable_boundary() -> String {
    use std::collections::hash_map::RandomState;
    use std::hash::BuildHasher;
    let a = RandomState::new().hash_one(0u8);
    let b = RandomState::new().hash_one(1u8);
    format!("6529-ai-{a:016x}{b:016x}")
}

/// A multipart body whose file part comes from disk as it is sent, so an
/// add of a large file never holds the file in memory.
struct FileBody {
    head: Option<Bytes>,
    file: Option<tokio::fs::File>,
    /// Bytes of the file still to send.
    left: u64,
    tail: Option<Bytes>,
    buf: Vec<u8>,
}

impl Body for FileBody {
    type Data = Bytes;
    type Error = io::Error;

    fn poll_frame(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<Frame<Bytes>, io::Error>>> {
        let this = self.get_mut();
        if let Some(head) = this.head.take() {
            return Poll::Ready(Some(Ok(Frame::data(head))));
        }
        if let Some(file) = this.file.as_mut() {
            if this.left > 0 {
                let want = this.buf.len().min(usize::try_from(this.left).unwrap_or(usize::MAX));
                let mut read = ReadBuf::new(&mut this.buf[..want]);
                return match Pin::new(file).poll_read(cx, &mut read) {
                    Poll::Pending => Poll::Pending,
                    Poll::Ready(Err(e)) => Poll::Ready(Some(Err(e))),
                    // The length was promised in Content-Length.
                    Poll::Ready(Ok(())) if read.filled().is_empty() => Poll::Ready(Some(Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "the file got shorter while Kubo was adding it",
                    )))),
                    Poll::Ready(Ok(())) => {
                        this.left -= read.filled().len() as u64;
                        Poll::Ready(Some(Ok(Frame::data(Bytes::copy_from_slice(read.filled())))))
                    }
                };
            }
            this.file = None;
        }
        Poll::Ready(this.tail.take().map(|t| Ok(Frame::data(t))))
    }

    fn is_end_stream(&self) -> bool {
        self.head.is_none() && self.left == 0 && self.tail.is_none()
    }

    fn size_hint(&self) -> SizeHint {
        let len = |b: &Option<Bytes>| b.as_ref().map_or(0, |b| b.len() as u64);
        SizeHint::with_exact(len(&self.head) + self.left + len(&self.tail))
    }
}

/// A file's bytes as Kubo's `cat` streams them.
#[derive(Debug)]
pub struct Cat {
    body: Incoming,
    wait: Duration,
}

impl Cat {
    /// The next piece of the file, or `None` at its end. Fails when nothing
    /// arrives within the client's time limit, so a large file can take as
    /// long as it keeps coming.
    pub async fn chunk(&mut self) -> Result<Option<Bytes>, RpcError> {
        loop {
            let frame = tokio::time::timeout(self.wait, self.body.frame()).await.map_err(|_| RpcError::Timeout)?;
            let Some(frame) = frame else { return Ok(None) };
            let frame = frame.map_err(|e| RpcError::Transport(e.to_string()))?;
            if let Some(trailers) = frame.trailers_ref() {
                stream_error(trailers)?;
            }
            if let Ok(data) = frame.into_data() {
                if !data.is_empty() {
                    return Ok(Some(data));
                }
            }
        }
    }
}

impl KuboClient {
    pub fn new(api: SocketAddr) -> Self {
        let http = Client::builder(TokioExecutor::new()).build_http();
        KuboClient {
            authority: api.to_string(),
            block_users: Default::default(),
            offer_stop: None,
            http,
            timeout: Duration::from_secs(30),
            auth: None,
        }
    }

    /// Sends `Authorization: Bearer <secret>` on every call, as a node whose
    /// `API.Authorizations` names `bearer:<secret>` requires. A secret that
    /// can't go in a header, such as one with a line break, sends none, and
    /// the node then refuses each call with HTTP 403.
    pub fn with_secret(mut self, secret: &str) -> Self {
        self.auth = HeaderValue::from_str(&format!("Bearer {secret}")).ok().map(|mut v| {
            v.set_sensitive(true);
            v
        });
        self
    }

    /// The time limit for calls that take no limit of their own.
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// `version`: the node's Kubo version, for example "0.38.1".
    pub async fn version(&self) -> Result<String, RpcError> {
        #[derive(Deserialize)]
        struct V {
            #[serde(rename = "Version")]
            version: String,
        }
        let v: V = self.json("version", &[], self.timeout).await?;
        Ok(v.version)
    }

    /// `id`: the node's peer ID, which tells this node apart from another
    /// Kubo that happens to answer on the same port.
    pub async fn peer_id(&self) -> Result<String, RpcError> {
        #[derive(Deserialize)]
        struct Id {
            #[serde(rename = "ID")]
            id: String,
        }
        let id: Id = self.json("id", &[], self.timeout).await?;
        Ok(id.id)
    }

    /// `add`: adds bytes as one UnixFS file with the settings of the
    /// `unixfs-v1-2025` profile that `add` takes as options (CIDv1, raw
    /// leaves, 1 MiB chunks, SHA2-256), so the CID is the one other
    /// software computes for the same bytes. The rest of the profile, the
    /// 1024 links per node, comes from the node's config.
    pub async fn add(&self, name: &str, data: &[u8], pin: bool) -> Result<Added, RpcError> {
        // A boundary inside the data would have to contain its own hash.
        let boundary = format!("6529-ai-{}", data_encoding::HEXLOWER.encode(&Sha256::digest(data)[..16]));
        let (head, tail) = file_part(&boundary, name, None);
        let mut body = Vec::with_capacity(head.len() + data.len() + tail.len());
        body.extend_from_slice(head.as_bytes());
        body.extend_from_slice(data);
        body.extend_from_slice(tail.as_bytes());
        let content_type = format!("multipart/form-data; boundary={boundary}");
        let body = Some((content_type, whole(Bytes::from(body))));
        let out = self.call("add", &add_query(pin), body, MAX_JSON_BYTES, self.timeout).await?;
        parse_added(&out)
    }

    /// `add` for `len` bytes of an open file, with the settings of
    /// [`KuboClient::add`]. The file streams from disk as Kubo reads it.
    /// Kubo answers once it has stored every block, so `timeout` covers
    /// the whole file.
    pub async fn add_file(
        &self,
        name: &str,
        file: tokio::fs::File,
        len: u64,
        pin: bool,
        timeout: Duration,
    ) -> Result<Added, RpcError> {
        self.add_stream(name, None, file, len, &add_query(pin), timeout).await
    }

    /// `add` for the file at `abspath` on this machine, open as `file`, of
    /// `len` bytes: CIDv1, raw leaves, 1 MiB chunks, SHA2-256 and at most
    /// `max_links` links a node, which the call sets whatever the node's
    /// config says. Never pinned. `mode` says whether Kubo only computes
    /// the CID, keeps a copy, or keeps the file by reference. `timeout`
    /// covers the whole file.
    pub async fn add_from_disk(
        &self,
        file: tokio::fs::File,
        len: u64,
        abspath: &Path,
        max_links: u32,
        mode: AddMode,
        timeout: Duration,
    ) -> Result<Added, RpcError> {
        let links = max_links.to_string();
        let mut query = vec![
            ("cid-version", "1"),
            ("raw-leaves", "true"),
            ("chunker", "size-1048576"),
            ("hash", "sha2-256"),
            ("max-file-links", links.as_str()),
            ("pin", "false"),
            ("progress", "false"),
        ];
        let reference = match mode {
            AddMode::HashOnly => {
                query.push(("only-hash", "true"));
                None
            }
            AddMode::Copy => None,
            AddMode::Reference => {
                query.push(("nocopy", "true"));
                Some(abspath)
            }
        };
        let name = abspath.file_name().map_or_else(|| "file".into(), |n| n.to_string_lossy().into_owned());
        self.add_stream(&name, reference, file, len, &query, timeout).await
    }

    async fn add_stream(
        &self,
        name: &str,
        abspath: Option<&Path>,
        file: tokio::fs::File,
        len: u64,
        query: &[(&str, &str)],
        timeout: Duration,
    ) -> Result<Added, RpcError> {
        // The file may come from someone else, so the boundary can't be
        // derived from it.
        let boundary = unguessable_boundary();
        let (head, tail) = file_part(&boundary, name, abspath);
        let body = FileBody {
            head: Some(Bytes::from(head)),
            file: Some(file),
            left: len,
            tail: Some(Bytes::from(tail)),
            buf: vec![0; 256 * 1024],
        };
        let content_type = format!("multipart/form-data; boundary={boundary}");
        let out = self.call("add", query, Some((content_type, body.boxed())), MAX_JSON_BYTES, timeout).await?;
        parse_added(&out)
    }

    /// `cat`: a UnixFS file's bytes, from Kubo's store or the IPFS network.
    /// The answer starts once Kubo has the root block, within the client's
    /// time limit. Kubo checks each block it fetches against its CID; the
    /// caller checks the whole file against whatever hash it expects.
    pub async fn cat(&self, cid: &Cid) -> Result<Cat, RpcError> {
        self.cat_from(cid, 0).await
    }

    /// `cat` from byte `offset` of the file to its end, so a download that
    /// broke off resumes where it stopped.
    pub async fn cat_from(&self, cid: &Cid, offset: u64) -> Result<Cat, RpcError> {
        let arg = cid.to_string();
        let offset = offset.to_string();
        let mut query = vec![("arg", arg.as_str()), ("progress", "false")];
        if offset != "0" {
            query.push(("offset", offset.as_str()));
        }
        let resp = tokio::time::timeout(self.timeout, self.send("cat", &query, None))
            .await
            .map_err(|_| RpcError::Timeout)??;
        Ok(Cat { body: resp.into_body(), wait: self.timeout })
    }

    /// `swarm/connect`: dials a peer by its multiaddr, such as
    /// `/ip4/203.0.113.7/tcp/4001/p2p/12D3Koo...`, so content it holds
    /// arrives without a search of the DHT.
    pub async fn swarm_connect(&self, addr: &str) -> Result<(), RpcError> {
        let _: serde_json::Value = self.json("swarm/connect", &[("arg", addr)], self.timeout).await?;
        Ok(())
    }

    /// `pin/add`, recursive. Kubo fetches whatever it does not have, so a
    /// large DAG can take hours: the caller sets the limit.
    pub async fn pin_add(&self, cid: &Cid, timeout: Duration) -> Result<(), RpcError> {
        let arg = cid.to_string();
        let _: serde_json::Value =
            self.json("pin/add", &[("arg", &arg), ("recursive", "true"), ("progress", "false")], timeout).await?;
        Ok(())
    }

    /// `pin/rm`, recursive.
    pub async fn pin_rm(&self, cid: &Cid) -> Result<(), RpcError> {
        let arg = cid.to_string();
        let _: serde_json::Value = self.json("pin/rm", &[("arg", &arg), ("recursive", "true")], self.timeout).await?;
        Ok(())
    }

    /// `pin/ls`: the recursively pinned CIDs.
    pub async fn pin_ls(&self) -> Result<Vec<Cid>, RpcError> {
        #[derive(Deserialize)]
        struct Ls {
            #[serde(rename = "Keys", default)]
            keys: serde_json::Map<String, serde_json::Value>,
        }
        let ls: Ls = self.json("pin/ls", &[("type", "recursive")], self.timeout).await?;
        ls.keys.keys().map(|k| parse_cid(k)).collect()
    }

    /// Whether `cid` is pinned recursively.
    pub async fn is_pinned(&self, cid: &Cid) -> Result<bool, RpcError> {
        let arg = cid.to_string();
        match self.json::<serde_json::Value>("pin/ls", &[("arg", &arg), ("type", "recursive")], self.timeout).await {
            Ok(_) => Ok(true),
            Err(e) if e.is_not_pinned() => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// `block/get`. With `offline`, Kubo answers only from its own store
    /// and says "not found" instead of fetching from the network.
    pub async fn block_get(&self, cid: &Cid, offline: bool) -> Result<Vec<u8>, RpcError> {
        let arg = cid.to_string();
        let query = with_offline(&[("arg", &arg)], offline);
        Ok(self.call("block/get", &query, None, MAX_BLOCK_BYTES, self.timeout).await?.to_vec())
    }

    /// `block/put` of one dag-pb block, unpinned, such as a directory
    /// [`crate::unixfs::directory`] built. Kubo hashes it with SHA2-256 and
    /// answers its CIDv1, which must be the CID computed here.
    pub async fn block_put_dag_pb(&self, block: &[u8]) -> Result<Cid, RpcError> {
        #[derive(Deserialize)]
        struct Put {
            #[serde(rename = "Key")]
            key: String,
        }
        let want = crate::proof::cid_for(crate::proof::DAG_PB, block);
        let boundary = format!("6529-ai-{}", data_encoding::HEXLOWER.encode(&Sha256::digest(block)[..16]));
        let (head, tail) = file_part(&boundary, "block", None);
        let mut body = Vec::with_capacity(head.len() + block.len() + tail.len());
        body.extend_from_slice(head.as_bytes());
        body.extend_from_slice(block);
        body.extend_from_slice(tail.as_bytes());
        let content_type = format!("multipart/form-data; boundary={boundary}");
        let query = [("cid-codec", "dag-pb"), ("mhtype", "sha2-256"), ("pin", "false")];
        let out = self
            .call("block/put", &query, Some((content_type, whole(Bytes::from(body)))), MAX_JSON_BYTES, self.timeout)
            .await?;
        let put: Put = serde_json::from_slice(&out).map_err(|e| RpcError::Decode(format!("block/put: {e}")))?;
        let got = Cid::from_str(&put.key).map_err(|e| RpcError::Decode(format!("block/put: {e}")))?;
        if got != want {
            return Err(RpcError::Decode(format!("block/put answered {got}, not {want}")));
        }
        Ok(got)
    }

    /// `block/stat`: the block's size in bytes.
    pub async fn block_stat(&self, cid: &Cid, offline: bool) -> Result<u64, RpcError> {
        #[derive(Deserialize)]
        struct Stat {
            #[serde(rename = "Size")]
            size: u64,
        }
        let arg = cid.to_string();
        let stat: Stat = self.json("block/stat", &with_offline(&[("arg", &arg)], offline), self.timeout).await?;
        Ok(stat.size)
    }

    /// `refs`, recursive and unique: every CID under `cid`, not counting
    /// `cid` itself, each once. Kubo streams one JSON line per CID; at most
    /// `max` are read, so a huge DAG cannot fill memory.
    pub async fn refs_recursive(&self, cid: &Cid, offline: bool, max: usize) -> Result<Vec<Cid>, RpcError> {
        #[derive(Deserialize)]
        struct Ref {
            #[serde(rename = "Ref", default)]
            r#ref: String,
            #[serde(rename = "Err", default)]
            err: String,
        }
        let arg = cid.to_string();
        let query = with_offline(&[("arg", &arg), ("recursive", "true"), ("unique", "true")], offline);
        let work = async {
            let resp = self.send("refs", &query, None).await?;
            let mut refs = Vec::new();
            let mut pending = Vec::new();
            let mut body = resp.into_body();
            let handle = |line: &[u8], refs: &mut Vec<Cid>| -> Result<(), RpcError> {
                if line.iter().all(u8::is_ascii_whitespace) {
                    return Ok(());
                }
                let r: Ref = serde_json::from_slice(line).map_err(|e| RpcError::Decode(e.to_string()))?;
                if !r.err.is_empty() {
                    return Err(RpcError::Kubo { status: 200, message: r.err });
                }
                if refs.len() >= max {
                    return Err(RpcError::TooLarge);
                }
                refs.push(parse_cid(&r.r#ref)?);
                Ok(())
            };
            while let Some(frame) = body.frame().await {
                let frame = frame.map_err(|e| RpcError::Transport(e.to_string()))?;
                if let Some(trailers) = frame.trailers_ref() {
                    stream_error(trailers)?;
                }
                let Ok(data) = frame.into_data() else { continue };
                pending.extend_from_slice(&data);
                while let Some(nl) = pending.iter().position(|&b| b == b'\n') {
                    let line: Vec<u8> = pending.drain(..=nl).collect();
                    handle(&line, &mut refs)?;
                }
                if pending.len() > 4096 {
                    return Err(RpcError::Decode("a refs line is too long".into()));
                }
            }
            handle(&pending, &mut refs)?;
            Ok(refs)
        };
        tokio::time::timeout(self.timeout, work).await.map_err(|_| RpcError::Timeout)?
    }

    /// `dag/stat`: the DAG's size and block count, each block once.
    pub async fn dag_size(&self, cid: &Cid, offline: bool) -> Result<DagSize, RpcError> {
        // Current Kubo answers {TotalSize, UniqueBlocks, ...}; older
        // releases answered {Size, NumBlocks}. Both are read.
        #[derive(Deserialize)]
        struct Stat {
            #[serde(rename = "TotalSize")]
            total_size: Option<u64>,
            #[serde(rename = "UniqueBlocks")]
            unique_blocks: Option<u64>,
            #[serde(rename = "Size")]
            size: Option<u64>,
            #[serde(rename = "NumBlocks")]
            num_blocks: Option<u64>,
        }
        let arg = cid.to_string();
        let query = with_offline(&[("arg", &arg), ("progress", "false")], offline);
        let out = self.call("dag/stat", &query, None, MAX_JSON_BYTES, self.timeout).await?;
        let last = lines(&out).last().ok_or_else(|| RpcError::Decode("dag/stat returned nothing".into()))?;
        let s: Stat = serde_json::from_slice(last).map_err(|e| RpcError::Decode(e.to_string()))?;
        let bytes = s.total_size.or(s.size).ok_or_else(|| RpcError::Decode("dag/stat without a size".into()))?;
        Ok(DagSize { bytes, blocks: s.unique_blocks.or(s.num_blocks).unwrap_or(0) })
    }

    /// `swarm/peers`: how many peers the node is connected to now.
    pub async fn peer_count(&self) -> Result<usize, RpcError> {
        #[derive(Deserialize)]
        struct Peers {
            #[serde(rename = "Peers", default)]
            peers: Option<Vec<serde_json::Value>>,
        }
        let p: Peers = self.json("swarm/peers", &[], self.timeout).await?;
        Ok(p.peers.map_or(0, |v| v.len()))
    }

    /// `id`: the addresses the node gives other peers, each ending in
    /// `/p2p/<peer ID>`. With `Addresses.NoAnnounce` set, those are left out.
    pub async fn addresses(&self) -> Result<Vec<String>, RpcError> {
        #[derive(Deserialize)]
        struct Id {
            #[serde(rename = "Addresses", default)]
            addresses: Option<Vec<String>>,
        }
        let id: Id = self.json("id", &[], self.timeout).await?;
        Ok(id.addresses.unwrap_or_default())
    }

    /// `bitswap/stat` and `stats/bw`: what the node sent and received since
    /// it started.
    pub async fn traffic(&self) -> Result<Traffic, RpcError> {
        #[derive(Deserialize)]
        struct Bitswap {
            #[serde(rename = "BlocksSent", default)]
            blocks_sent: u64,
            #[serde(rename = "DataSent", default)]
            data_sent: u64,
            #[serde(rename = "DataReceived", default)]
            data_received: u64,
        }
        #[derive(Deserialize)]
        struct Bw {
            #[serde(rename = "TotalIn", default)]
            total_in: u64,
            #[serde(rename = "TotalOut", default)]
            total_out: u64,
        }
        let b: Bitswap = self.json("bitswap/stat", &[], self.timeout).await?;
        let bw: Bw = self.json("stats/bw", &[], self.timeout).await?;
        Ok(Traffic {
            blocks_sent: b.blocks_sent,
            block_bytes_sent: b.data_sent,
            block_bytes_received: b.data_received,
            total_in: bw.total_in,
            total_out: bw.total_out,
        })
    }

    /// Cancel collections and refuse new calls when the service stops this IPFS offer.
    pub fn with_offer_stop(mut self, stop: tokio::sync::watch::Receiver<bool>) -> Self {
        self.offer_stop = Some(stop);
        self
    }

    /// Keep blocks while a download or add uses them. A collection
    /// waiting for a guest download can otherwise begin during an add.
    pub async fn hold_blocks(&self) -> tokio::sync::RwLockReadGuard<'_, ()> {
        self.block_users.read().await
    }

    /// `repo/gc`: removes every block no pin holds, references into files
    /// in the filestore included, so the node no longer has them to hand
    /// out. Returns how many blocks went. Kubo streams one line per block,
    /// and an `Error` line for a block it could not remove.
    pub async fn repo_gc(&self, timeout: Duration) -> Result<u64, RpcError> {
        let Some(mut stop) = self.offer_stop.clone() else {
            return self.collect_blocks(timeout).await;
        };
        tokio::select! {
            biased;
            _ = stop.wait_for(|&stopping| stopping) => Err(RpcError::Transport("IPFS is stopping".into())),
            result = self.collect_blocks(timeout) => result,
        }
    }

    async fn collect_blocks(&self, timeout: Duration) -> Result<u64, RpcError> {
        #[derive(Deserialize)]
        struct Line {
            #[serde(rename = "Error", default)]
            error: String,
        }
        // Give overlapping downloads one timeout period to join a
        // download already in progress. Then queue behind current readers
        // to collect before admitting more downloads.
        // The RPC gets its full timeout once the last reader finishes.
        let waiting = tokio::time::Instant::now();
        let _exclusive = loop {
            if let Ok(guard) = self.block_users.try_write() {
                break guard;
            }
            if waiting.elapsed() >= timeout {
                // A stalled download must not close the queue to readers
                // indefinitely. Let them through and try again.
                if let Ok(guard) = tokio::time::timeout(timeout, self.block_users.write()).await {
                    break guard;
                }
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        };
        let work = async {
            let resp = self.send("repo/gc", &[("stream-errors", "true")], None).await?;
            let mut body = resp.into_body();
            let (mut removed, mut pending) = (0u64, Vec::new());
            let mut handle = |line: &[u8]| -> Result<(), RpcError> {
                if line.iter().all(u8::is_ascii_whitespace) {
                    return Ok(());
                }
                let l: Line = serde_json::from_slice(line).map_err(|e| RpcError::Decode(format!("repo/gc: {e}")))?;
                if !l.error.is_empty() {
                    return Err(RpcError::Kubo { status: 200, message: l.error });
                }
                removed += 1;
                Ok(())
            };
            while let Some(frame) = body.frame().await {
                let frame = frame.map_err(|e| RpcError::Transport(e.to_string()))?;
                if let Some(trailers) = frame.trailers_ref() {
                    stream_error(trailers)?;
                }
                let Ok(data) = frame.into_data() else { continue };
                pending.extend_from_slice(&data);
                while let Some(nl) = pending.iter().position(|&b| b == b'\n') {
                    let line: Vec<u8> = pending.drain(..=nl).collect();
                    handle(&line)?;
                }
                if pending.len() > 64 * 1024 {
                    return Err(RpcError::Decode("a repo/gc line is too long".into()));
                }
            }
            handle(&pending)?;
            Ok(removed)
        };
        tokio::time::timeout(timeout, work).await.map_err(|_| RpcError::Timeout)?
    }

    /// `repo/stat`.
    pub async fn repo_stat(&self) -> Result<RepoStat, RpcError> {
        self.json("repo/stat", &[], self.timeout).await
    }

    /// The bytes the repository uses on disk, without counting objects,
    /// which is slow on a large repository.
    pub async fn storage_used(&self) -> Result<u64, RpcError> {
        let stat: RepoStat = self.json("repo/stat", &[("size-only", "true")], self.timeout).await?;
        Ok(stat.repo_size)
    }

    /// `shutdown`: asks the daemon to stop cleanly. Kubo may close the
    /// connection before answering, so a transport error counts as done.
    pub async fn shutdown(&self) -> Result<(), RpcError> {
        match self.call("shutdown", &[], None, MAX_JSON_BYTES, self.timeout).await {
            Ok(_) | Err(RpcError::Transport(_)) => Ok(()),
            Err(e) => Err(e),
        }
    }

    async fn json<T: serde::de::DeserializeOwned>(
        &self,
        cmd: &str,
        query: &[(&str, &str)],
        timeout: Duration,
    ) -> Result<T, RpcError> {
        let out = self.call(cmd, query, None, MAX_JSON_BYTES, timeout).await?;
        serde_json::from_slice(&out).map_err(|e| RpcError::Decode(format!("{cmd}: {e}")))
    }

    async fn call(
        &self,
        cmd: &str,
        query: &[(&str, &str)],
        body: Option<(String, ReqBody)>,
        limit: usize,
        timeout: Duration,
    ) -> Result<Bytes, RpcError> {
        let work = async {
            let resp = self.send(cmd, query, body).await?;
            read_body(resp.into_body(), limit).await
        };
        tokio::time::timeout(timeout, work).await.map_err(|_| RpcError::Timeout)?
    }

    async fn send(
        &self,
        cmd: &str,
        query: &[(&str, &str)],
        body: Option<(String, ReqBody)>,
    ) -> Result<Response<Incoming>, RpcError> {
        let qs: Vec<String> = query.iter().map(|(k, v)| format!("{k}={}", encode_component(v))).collect();
        let uri = format!("http://{}/api/v0/{cmd}?{}", self.authority, qs.join("&"));
        let mut req = Request::post(uri);
        if let Some(auth) = &self.auth {
            req = req.header(header::AUTHORIZATION, auth.clone());
        }
        let payload = match body {
            Some((content_type, body)) => {
                req = req.header(header::CONTENT_TYPE, content_type);
                body
            }
            None => whole(Bytes::new()),
        };
        let req = req.body(payload).map_err(|e| RpcError::Transport(e.to_string()))?;
        // A collection cancelled by stop can still be running in the old
        // daemon. Readers leaving the queue must not send it new work.
        if self.offer_stop.as_ref().is_some_and(|stop| stop.has_changed().is_err() || *stop.borrow()) {
            return Err(RpcError::Transport("IPFS is stopping".into()));
        }
        let resp = self.http.request(req).await.map_err(|e| RpcError::Transport(e.to_string()))?;
        if resp.status().is_success() {
            return Ok(resp);
        }
        let status = resp.status().as_u16();
        let raw = read_body(resp.into_body(), 64 * 1024).await.unwrap_or_default();
        #[derive(Deserialize)]
        struct KuboErr {
            #[serde(rename = "Message")]
            message: String,
        }
        let message = match serde_json::from_slice::<KuboErr>(&raw) {
            Ok(e) => e.message,
            Err(_) => String::from_utf8_lossy(&raw).trim().to_string(),
        };
        Err(RpcError::Kubo { status, message })
    }
}

/// Kubo reports an error that happens after it started a streamed response
/// in the `X-Stream-Error` trailer.
fn stream_error(trailers: &hyper::HeaderMap) -> Result<(), RpcError> {
    match trailers.get("x-stream-error") {
        Some(v) if !v.is_empty() => {
            Err(RpcError::Kubo { status: 200, message: String::from_utf8_lossy(v.as_bytes()).into_owned() })
        }
        _ => Ok(()),
    }
}

async fn read_body(mut body: Incoming, limit: usize) -> Result<Bytes, RpcError> {
    let mut out = Vec::new();
    while let Some(frame) = body.frame().await {
        let frame = frame.map_err(|e| RpcError::Transport(e.to_string()))?;
        if let Some(trailers) = frame.trailers_ref() {
            stream_error(trailers)?;
        }
        if let Ok(data) = frame.into_data() {
            if out.len() + data.len() > limit {
                return Err(RpcError::TooLarge);
            }
            out.extend_from_slice(&data);
        }
    }
    Ok(Bytes::from(out))
}

fn lines(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    bytes.split(|&b| b == b'\n').filter(|l| !l.iter().all(u8::is_ascii_whitespace))
}

fn parse_cid(text: &str) -> Result<Cid, RpcError> {
    Cid::from_str(text).map_err(|e| RpcError::Decode(format!("{text:?} is not a CID: {e}")))
}

fn with_offline<'a>(query: &[(&'a str, &'a str)], offline: bool) -> Vec<(&'a str, &'a str)> {
    let mut q = query.to_vec();
    if offline {
        q.push(("offline", "true"));
    }
    q
}

/// Percent-encodes everything but RFC 3986's unreserved characters.
fn encode_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Kubo as a [`BlockSource`] for the proof of holding.
#[derive(Clone, Debug)]
pub struct KuboBlocks {
    client: KuboClient,
    offline: bool,
}

impl KuboBlocks {
    /// The host's own store only. A host answering a challenge uses this,
    /// so a lost block is reported rather than fetched from another holder.
    pub fn offline(client: KuboClient) -> Self {
        KuboBlocks { client, offline: true }
    }

    /// The node's store, then the IPFS network: for a verifier walking a
    /// DAG it does not hold.
    pub fn online(client: KuboClient) -> Self {
        KuboBlocks { client, offline: false }
    }
}

impl BlockSource for KuboBlocks {
    async fn block(&self, cid: &Cid) -> Result<Option<Vec<u8>>, SourceError> {
        match self.client.block_get(cid, self.offline).await {
            Ok(data) => Ok(Some(data)),
            Err(e) if e.is_not_found() => Ok(None),
            Err(e) => Err(SourceError(e.to_string())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake_kubo::FakeKubo;
    use crate::proof::{cid_for, RAW};

    // Poll once, without running the collector again while the test sleeps.
    // A late wake then starts a new wait, never races its end.
    async fn pending<F: std::future::Future + Unpin>(f: &mut F) {
        tokio::select! {
            biased;
            _ = f => panic!("the collection ended while a reader held blocks"),
            () = std::future::ready(()) => {}
        }
    }

    #[tokio::test]
    async fn collection_outwaits_a_long_download_and_gets_a_turn_before_new_readers() {
        let fake = FakeKubo::start().await;
        let client = fake.client();
        let reader = client.hold_blocks().await;
        let budget = Duration::from_secs(1);
        let mut gc = Box::pin(client.repo_gc(budget));
        pending(&mut gc).await;
        assert!(client.block_users.try_read().is_ok());
        tokio::time::sleep(budget + Duration::from_millis(50)).await;
        pending(&mut gc).await;
        assert!(client.block_users.try_read().is_err());
        assert!(!fake.requests().iter().any(|r| r.path == "/api/v0/repo/gc"));
        drop(reader);
        tokio::time::timeout(Duration::from_secs(5), gc).await.unwrap().unwrap();
        assert_eq!(fake.requests().iter().filter(|r| r.path == "/api/v0/repo/gc").count(), 1);
        assert!(client.block_users.try_read().is_ok());
    }

    #[tokio::test]
    async fn a_stalled_reader_allows_a_retry_and_stopping_cancels_the_queued_writer() {
        let fake = FakeKubo::start().await;
        let (stop, stopping) = tokio::sync::watch::channel(false);
        let client = fake.client().with_offer_stop(stopping);
        let reader = client.hold_blocks().await;
        let budget = Duration::from_millis(150);
        let mut gc = Box::pin(client.repo_gc(budget));
        pending(&mut gc).await;
        tokio::time::sleep(budget + Duration::from_millis(50)).await;
        pending(&mut gc).await;
        assert!(client.block_users.try_read().is_err());
        tokio::time::sleep(budget + Duration::from_millis(50)).await;
        pending(&mut gc).await;
        assert!(client.block_users.try_read().is_ok());
        tokio::time::sleep(budget + Duration::from_millis(50)).await;
        pending(&mut gc).await;
        assert!(client.block_users.try_read().is_err());
        stop.send(true).unwrap();
        assert!(matches!(tokio::time::timeout(Duration::from_secs(1), gc).await, Ok(Err(RpcError::Transport(_)))));
        assert!(client.block_users.try_read().is_ok());
        drop(reader);
        assert!(!fake.requests().iter().any(|r| r.path == "/api/v0/repo/gc"));
    }

    #[tokio::test]
    async fn stopping_during_collection_refuses_new_calls_from_the_old_offer() {
        let fake = FakeKubo::start().await;
        fake.set_hang(true);
        let (stop, stopping) = tokio::sync::watch::channel(false);
        let client = fake.client().with_offer_stop(stopping);
        let cancel = async {
            while fake.requests().is_empty() {
                tokio::task::yield_now().await;
            }
            assert_eq!(fake.requests()[0].path, "/api/v0/repo/gc");
            assert!(client.block_users.try_read().is_err());
            stop.send_replace(true);
        };
        let run = async { tokio::join!(client.repo_gc(Duration::from_secs(60)), cancel) };
        let (result, ()) = tokio::time::timeout(Duration::from_secs(5), run).await.unwrap();
        assert!(matches!(result, Err(RpcError::Transport(_))));
        fake.set_hang(false);
        let _reader = client.hold_blocks().await;
        assert!(matches!(client.version().await, Err(RpcError::Transport(_))));
        let (sender, closed) = tokio::sync::watch::channel(false);
        drop(sender);
        let disconnected = fake.client().with_offer_stop(closed);
        assert!(matches!(disconnected.version().await, Err(RpcError::Transport(_))));
        assert!(matches!(disconnected.repo_gc(Duration::from_secs(1)).await, Err(RpcError::Transport(_))));
        assert_eq!(fake.requests().len(), 1);
        // The supervisor has its own client for health checks and shutdown.
        assert!(fake.client().version().await.is_ok());
    }

    #[tokio::test]
    async fn calls_are_posts_to_api_v0_with_encoded_args() {
        let fake = FakeKubo::start().await;
        let client = fake.client();
        assert_eq!(client.version().await.unwrap(), "0.38.1");
        assert_eq!(client.peer_id().await.unwrap(), FakeKubo::PEER_ID);
        let seen = fake.requests();
        assert_eq!(seen[0].method, "POST");
        assert_eq!(seen[0].path, "/api/v0/version");
        assert_eq!(seen[1].path, "/api/v0/id");
        assert_eq!(encode_component("a b/c?d"), "a%20b%2Fc%3Fd");
        assert_eq!(seen[0].authorization, "", "a client without a secret sends no credential");
    }

    #[tokio::test]
    async fn calls_carry_the_secret_and_a_call_without_it_is_refused() {
        let secret = "fake-test-value-".repeat(4);
        let fake = FakeKubo::start_with_secret(&secret).await;
        let client = fake.client().with_secret(&secret);
        assert_eq!(client.version().await.unwrap(), "0.38.1");
        let added = client.add("a.txt", b"a", true).await.unwrap();
        assert!(fake.is_pinned(&added.cid));
        let mut cat = client.cat(&added.cid).await.unwrap();
        assert_eq!(cat.chunk().await.unwrap().unwrap().as_ref(), b"a");
        let seen = fake.requests();
        assert_eq!(seen.len(), 3);
        assert!(seen.iter().all(|r| r.authorization == format!("Bearer {secret}")), "{seen:?}");
        assert!(!format!("{client:?}").contains(&secret), "the secret stays out of the client's Debug output");

        // No credential, or another one: Kubo's HTTP 403, for every command.
        let e = fake.client().peer_id().await.unwrap_err();
        assert!(e.is_unauthorized(), "{e}");
        assert!(e.to_string().contains("Access Denied"), "{e}");
        let e = fake.client().with_secret("another").pin_ls().await.unwrap_err();
        assert!(e.is_unauthorized(), "{e}");
        assert_eq!(fake.requests().last().unwrap().authorization, "Bearer another");
        let e = fake.client().with_secret("line\nbreak").version().await.unwrap_err();
        assert!(e.is_unauthorized(), "a secret that can't be a header sends none: {e}");
        assert_eq!(fake.requests().last().unwrap().authorization, "");
    }

    #[tokio::test]
    async fn peers_addresses_traffic_and_garbage_collection_are_read() {
        let fake = FakeKubo::start().await;
        let client = fake.client();
        assert_eq!(client.peer_count().await.unwrap(), 2);
        let addrs = client.addresses().await.unwrap();
        assert_eq!(addrs, [format!("/ip4/198.51.100.4/tcp/4001/p2p/{}", FakeKubo::PEER_ID)]);
        let t = client.traffic().await.unwrap();
        assert_eq!(
            t,
            Traffic {
                blocks_sent: 3,
                block_bytes_sent: 3072,
                block_bytes_received: 2048,
                total_in: 10000,
                total_out: 20000
            }
        );

        // The collection removes what no pin holds, and keeps the rest.
        let kept = client.add("kept.txt", b"kept", true).await.unwrap();
        let dropped = client.add("dropped.txt", b"dropped", false).await.unwrap();
        assert_eq!(client.repo_gc(Duration::from_secs(5)).await.unwrap(), 1);
        assert!(client.block_get(&kept.cid, true).await.is_ok());
        assert!(client.block_get(&dropped.cid, true).await.unwrap_err().is_not_found());
        assert!(fake.requests().iter().any(|r| r.path == "/api/v0/repo/gc" && r.query.contains("stream-errors=true")));
    }

    #[tokio::test]
    async fn add_sends_multipart_and_the_unixfs_profile() {
        let fake = FakeKubo::start().await;
        let client = fake.client();
        let added = client.add("hello world.txt", b"hello world", true).await.unwrap();
        assert_eq!(added.cid, cid_for(RAW, b"hello world"));
        assert_eq!(added.size, 11);
        let req = fake.requests().pop().unwrap();
        assert_eq!(req.path, "/api/v0/add");
        for want in ["cid-version=1", "raw-leaves=true", "chunker=size-1048576", "pin=true"] {
            assert!(req.query.split('&').any(|p| p == want), "{want} missing from {}", req.query);
        }
        assert!(req.content_type.starts_with("multipart/form-data; boundary="));
        assert!(fake.is_pinned(&added.cid));
    }

    #[tokio::test]
    async fn a_file_streams_from_disk_into_add_and_back_out_of_cat() {
        let fake = FakeKubo::start().await;
        let client = fake.client();
        let dir = crate::fake_kubo::TempDir::new("add-file");
        let path = dir.path().join("checkpoint.tar");
        // Larger than one read of the file body, so it goes in pieces.
        let data: Vec<u8> = (0..600_000u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(&path, &data).unwrap();
        let file = tokio::fs::File::open(&path).await.unwrap();
        let added = client.add_file("checkpoint.tar", file, data.len() as u64, false, Duration::from_secs(10)).await;
        let added = added.unwrap();
        assert_eq!(added.cid, cid_for(RAW, &data));
        assert!(!fake.is_pinned(&added.cid), "added without a pin");
        let req = fake.requests().pop().unwrap();
        assert!(req.query.split('&').any(|p| p == "pin=false"), "{}", req.query);
        assert!(req.query.split('&').any(|p| p == "raw-leaves=true"), "{}", req.query);
        assert!(req.content_type.starts_with("multipart/form-data; boundary=6529-ai-"));

        let mut cat = client.cat(&added.cid).await.unwrap();
        let mut back = Vec::new();
        while let Some(chunk) = cat.chunk().await.unwrap() {
            back.extend_from_slice(&chunk);
        }
        assert_eq!(back, data);
        assert!(fake.requests().last().unwrap().query.contains("progress=false"));
    }

    #[tokio::test]
    async fn cat_from_an_offset_gives_the_rest_and_peers_connect() {
        let fake = FakeKubo::start().await;
        let client = fake.client();
        let (root, _) = fake.put_file(&[b"one", b"two", b"three"]);
        let mut cat = client.cat_from(&root, 4).await.unwrap();
        let mut back = Vec::new();
        while let Some(chunk) = cat.chunk().await.unwrap() {
            back.extend_from_slice(&chunk);
        }
        assert_eq!(back, b"wothree");
        assert!(fake.requests().last().unwrap().query.split('&').any(|p| p == "offset=4"));
        client.cat(&root).await.unwrap();
        assert!(!fake.requests().last().unwrap().query.contains("offset"), "offset 0 is left out");

        let peer = "/ip4/203.0.113.7/tcp/4001/p2p/12D3KooWFakeFakeFakeFakeFakeFakeFakeFakeFakeFake";
        client.swarm_connect(peer).await.unwrap();
        let seen = fake.requests().pop().unwrap();
        assert_eq!(seen.path, "/api/v0/swarm/connect");
        assert!(seen.query.contains("arg=%2Fip4%2F203.0.113.7"), "{}", seen.query);
        assert!(client.swarm_connect("/ip4/203.0.113.7/tcp/4001").await.is_err());
    }

    #[tokio::test]
    async fn cat_joins_a_files_leaves_and_reports_a_missing_block() {
        let fake = FakeKubo::start().await;
        let client = fake.client();
        let (root, leaves) = fake.put_file(&[b"one", b"two", b"three"]);
        let mut cat = client.cat(&root).await.unwrap();
        let mut back = Vec::new();
        while let Some(chunk) = cat.chunk().await.unwrap() {
            back.extend_from_slice(&chunk);
        }
        assert_eq!(back, b"onetwothree");
        fake.remove_block(&leaves[1]);
        let e = client.cat(&root).await.unwrap_err();
        assert!(e.is_not_found(), "{e}");
    }

    #[tokio::test]
    async fn a_file_on_disk_is_hashed_alone_or_added_by_reference() {
        let fake = FakeKubo::start().await;
        let client = fake.client();
        let dir = crate::fake_kubo::TempDir::new("add-disk");
        // A name that needs escaping, and one character outside ASCII.
        let path = dir.path().join("model 1+é.gguf");
        let data: Vec<u8> = (0..300_000u32).map(|i| (i % 253) as u8).collect();
        std::fs::write(&path, &data).unwrap();
        let open = || async { tokio::fs::File::open(&path).await.unwrap() };
        let len = data.len() as u64;
        let wait = Duration::from_secs(10);

        let hashed = client.add_from_disk(open().await, len, &path, 174, AddMode::HashOnly, wait).await.unwrap();
        assert_eq!(hashed.cid, cid_for(RAW, &data));
        let req = fake.requests().pop().unwrap();
        for want in ["only-hash=true", "max-file-links=174", "cid-version=1", "raw-leaves=true", "pin=false"] {
            assert!(req.query.split('&').any(|p| p == want), "{want} missing from {}", req.query);
        }
        assert!(!req.query.contains("nocopy"), "{}", req.query);
        assert!(!req.part_head.contains("Abspath"), "a hash needs no path: {}", req.part_head);
        assert!(fake.requests().iter().all(|r| r.path != "/api/v0/block/get"));
        let e = client.block_get(&hashed.cid, true).await.unwrap_err();
        assert!(e.is_not_found(), "Kubo stores nothing for a hash: {e}");

        let added = client.add_from_disk(open().await, len, &path, 1024, AddMode::Reference, wait).await.unwrap();
        assert_eq!(added.cid, hashed.cid);
        let req = fake.requests().pop().unwrap();
        assert!(req.query.split('&').any(|p| p == "nocopy=true"), "{}", req.query);
        assert!(req.query.split('&').any(|p| p == "max-file-links=1024"), "{}", req.query);
        assert!(!fake.is_pinned(&added.cid), "added without a pin");
        let encoded = req.part_head.lines().find_map(|l| l.strip_prefix("Abspath-Encoded: ")).unwrap();
        assert_eq!(encoded, encode_component(&path.to_string_lossy()));
        assert!(encoded.contains("%2B") && encoded.contains("%20"), "{encoded}");
        // The plain header only for a path in printable ASCII.
        assert!(!req.part_head.contains("\r\nAbspath: "), "{}", req.part_head);
        let plain = dir.path().join("plain.gguf");
        std::fs::write(&plain, b"plain").unwrap();
        let f = tokio::fs::File::open(&plain).await.unwrap();
        client.add_from_disk(f, 5, &plain, 174, AddMode::Reference, wait).await.unwrap();
        let head = fake.requests().pop().unwrap().part_head;
        // The temporary folder's own path may hold other characters.
        if plain.to_string_lossy().is_ascii() {
            assert!(head.contains(&format!("\r\nAbspath: {}", plain.display())), "{head}");
        }

        // A copy sends no path and asks for no reference.
        let f = tokio::fs::File::open(&plain).await.unwrap();
        let copied = client.add_from_disk(f, 5, &plain, 174, AddMode::Copy, wait).await.unwrap();
        let req = fake.requests().pop().unwrap();
        assert!(!req.query.contains("nocopy") && !req.query.contains("only-hash"), "{}", req.query);
        assert!(req.query.split('&').any(|p| p == "pin=false"), "{}", req.query);
        assert!(!req.part_head.contains("Abspath"), "{}", req.part_head);
        assert_eq!(client.block_get(&copied.cid, true).await.unwrap(), b"plain");
    }

    #[tokio::test]
    async fn a_file_that_shrinks_while_it_is_added_fails() {
        let fake = FakeKubo::start().await;
        let dir = crate::fake_kubo::TempDir::new("add-short");
        let path = dir.path().join("short.tar");
        std::fs::write(&path, b"only ten b").unwrap();
        let file = tokio::fs::File::open(&path).await.unwrap();
        let e = fake.client().add_file("short.tar", file, 20, false, Duration::from_secs(10)).await.unwrap_err();
        assert!(matches!(e, RpcError::Transport(_)), "{e}");
    }

    #[test]
    fn boundaries_differ_each_time() {
        let (a, b) = (unguessable_boundary(), unguessable_boundary());
        assert_ne!(a, b);
        assert_eq!(a.len(), "6529-ai-".len() + 32);
    }

    #[tokio::test]
    async fn pins_add_list_and_remove() {
        let fake = FakeKubo::start().await;
        let client = fake.client();
        let cid = fake.put_raw(b"some content");
        assert!(!client.is_pinned(&cid).await.unwrap());
        client.pin_add(&cid, Duration::from_secs(5)).await.unwrap();
        assert!(client.is_pinned(&cid).await.unwrap());
        assert_eq!(client.pin_ls().await.unwrap(), vec![cid]);
        client.pin_rm(&cid).await.unwrap();
        assert!(client.pin_ls().await.unwrap().is_empty());
        let again = client.pin_rm(&cid).await.unwrap_err();
        assert!(again.is_not_pinned(), "{again}");
    }

    #[tokio::test]
    async fn blocks_refs_and_sizes() {
        let fake = FakeKubo::start().await;
        let client = fake.client();
        let (root, leaves) = fake.put_file(&[b"one", b"two", b"three"]);
        let root_bytes = client.block_get(&root, true).await.unwrap();
        assert_eq!(cid_for(crate::proof::DAG_PB, &root_bytes), root);
        assert_eq!(client.block_stat(&leaves[2], true).await.unwrap(), 5);
        assert_eq!(client.refs_recursive(&root, true, 100).await.unwrap(), leaves);
        assert_eq!(client.refs_recursive(&root, true, 2).await, Err(RpcError::TooLarge));
        let size = client.dag_size(&root, true).await.unwrap();
        assert_eq!(size, DagSize { bytes: root_bytes.len() as u64 + 11, blocks: 4 });

        let absent = cid_for(RAW, b"absent");
        let e = client.block_get(&absent, true).await.unwrap_err();
        assert!(e.is_not_found(), "{e}");
        assert_eq!(KuboBlocks::offline(client.clone()).block(&absent).await, Ok(None));
        let q = fake.requests().pop().unwrap().query;
        assert!(q.contains("offline=true"), "{q}");
    }

    #[tokio::test]
    async fn repo_stat_and_storage_used() {
        let fake = FakeKubo::start().await;
        fake.set_repo(1234, 10_000);
        let client = fake.client();
        let stat = client.repo_stat().await.unwrap();
        assert_eq!((stat.repo_size, stat.storage_max), (1234, 10_000));
        assert_eq!(client.storage_used().await.unwrap(), 1234);
        assert!(fake.requests().pop().unwrap().query.contains("size-only=true"));
    }

    #[tokio::test]
    async fn errors_carry_kubos_message() {
        let fake = FakeKubo::start().await;
        let client = fake.client();
        let e = client.json::<serde_json::Value>("no/such/command", &[], Duration::from_secs(5)).await.unwrap_err();
        assert_eq!(e, RpcError::Kubo { status: 404, message: "unknown command".into() });
        fake.set_hang(true);
        let slow = client.clone().with_timeout(Duration::from_millis(200));
        assert_eq!(slow.version().await, Err(RpcError::Timeout));
    }

    #[tokio::test]
    async fn a_host_answers_through_kubo_offline() {
        use crate::proof::{answer, verify, AnswerError, Challenge, Verdict};
        let fake = FakeKubo::start().await;
        let (root, leaves) = fake.put_file(&[b"alpha", b"beta", b"gamma", b"delta"]);
        let host = KuboBlocks::offline(fake.client());
        let challenge = Challenge { blocks: 5, ..Challenge::new(root, [3; 32]) };
        let a = answer(&challenge, &host).await.unwrap();
        assert_eq!(a.blocks.len(), 5);
        let verifier = KuboBlocks::online(fake.client());
        let verdict = verify(&challenge, &a, Duration::from_millis(10), &verifier).await;
        assert_eq!(verdict.unwrap(), Verdict::Held);

        fake.remove_block(&leaves[1]);
        assert_eq!(answer(&challenge, &host).await, Err(AnswerError::Missing(leaves[1])));
    }

    #[tokio::test]
    async fn a_closed_port_is_a_transport_error() {
        let addr = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap()
        };
        let e = KuboClient::new(addr).version().await.unwrap_err();
        assert!(matches!(e, RpcError::Transport(_)), "{e}");
    }
    #[tokio::test]
    async fn a_directory_put_as_a_block_lists_and_pins_its_files() {
        let kubo = FakeKubo::start().await;
        let c = kubo.client();
        let a = c.add("a.md", b"alpha", false).await.unwrap();
        let dir =
            crate::unixfs::directory(vec![crate::unixfs::Entry { name: "a.md".into(), cid: a.cid, size: a.size }])
                .unwrap();
        assert_eq!(c.block_put_dag_pb(&dir.block).await.unwrap(), dir.cid);
        c.pin_add(&dir.cid, Duration::from_secs(5)).await.unwrap();
        assert!(c.is_pinned(&dir.cid).await.unwrap());
        assert_eq!(c.refs_recursive(&dir.cid, true, 10).await.unwrap(), vec![a.cid]);
    }
}
