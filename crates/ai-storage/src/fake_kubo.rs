//! A stand-in for Kubo's RPC API on a loopback port, for tests. It answers
//! the commands this crate uses in the shapes Kubo uses, from an in-memory
//! block store. Started with a secret, it refuses a call without
//! `Authorization: Bearer <secret>` as Kubo does under `API.Authorizations`:
//! HTTP 403 and a line of plain text.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::convert::Infallible;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cid::Cid;
use http_body_util::{BodyExt, Full};
use hyper::body::{Bytes, Incoming};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use serde_json::json;

use crate::dagpb::{self, PbLink, PbNode};
use crate::proof::{cid_for, DAG_PB, RAW};
use crate::rpc::KuboClient;

/// A folder under the system's temporary folder, removed when dropped.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("ai-storage-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        TempDir(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[derive(Clone, Debug)]
pub struct Seen {
    pub method: String,
    pub path: String,
    pub query: String,
    pub content_type: String,
    /// A multipart body's first part's headers.
    pub part_head: String,
    /// The `Authorization` header, or "" without one.
    pub authorization: String,
}

#[derive(Default)]
struct State {
    blocks: HashMap<Cid, Vec<u8>>,
    pins: BTreeSet<Cid>,
    requests: Vec<Seen>,
    repo_size: u64,
    storage_max: u64,
    hang: bool,
    /// Calls must carry `Bearer <secret>`.
    secret: Option<String>,
}

/// The stand-in's answer to a call whose credential `API.Authorizations`
/// doesn't list: HTTP 403 with this line of plain text, the form Kubo's
/// own refusal takes.
pub const ACCESS_DENIED: &str =
    "Kubo RPC Access Denied: provide a valid authorization token as API.Authorizations defines";

pub struct FakeKubo {
    addr: SocketAddr,
    state: Arc<Mutex<State>>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for FakeKubo {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl FakeKubo {
    pub const PEER_ID: &'static str = "12D3KooWFakeFakeFakeFakeFakeFakeFakeFakeFakeFake";

    pub async fn start() -> FakeKubo {
        FakeKubo::start_as(None).await
    }

    /// A stand-in that takes only calls carrying `Bearer <secret>`.
    pub async fn start_with_secret(secret: &str) -> FakeKubo {
        FakeKubo::start_as(Some(secret.to_string())).await
    }

    async fn start_as(secret: Option<String>) -> FakeKubo {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let state = Arc::new(Mutex::new(State { storage_max: 10_000_000_000, secret, ..State::default() }));
        let shared = state.clone();
        let task = tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else { return };
                let state = shared.clone();
                tokio::spawn(async move {
                    let service = service_fn(move |req| handle(state.clone(), req));
                    let _ = http1::Builder::new().serve_connection(TokioIo::new(stream), service).await;
                });
            }
        });
        FakeKubo { addr, state, task }
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn client(&self) -> KuboClient {
        KuboClient::new(self.addr)
    }

    pub fn requests(&self) -> Vec<Seen> {
        self.state.lock().unwrap().requests.clone()
    }

    pub fn put_raw(&self, data: &[u8]) -> Cid {
        let cid = cid_for(RAW, data);
        self.state.lock().unwrap().blocks.insert(cid, data.to_vec());
        cid
    }

    pub fn put_node(&self, node: &PbNode) -> Cid {
        let bytes = dagpb::encode(node);
        let cid = cid_for(DAG_PB, &bytes);
        self.state.lock().unwrap().blocks.insert(cid, bytes);
        cid
    }

    /// A UnixFS-shaped file: raw leaves under one dag-pb root.
    pub fn put_file(&self, chunks: &[&[u8]]) -> (Cid, Vec<Cid>) {
        let leaves: Vec<Cid> = chunks.iter().map(|c| self.put_raw(c)).collect();
        let links = leaves
            .iter()
            .zip(chunks)
            .map(|(cid, c)| PbLink { cid: *cid, name: None, tsize: Some(c.len() as u64) })
            .collect();
        (self.put_node(&PbNode { links, data: Some(vec![8, 2]) }), leaves)
    }

    pub fn remove_block(&self, cid: &Cid) {
        self.state.lock().unwrap().blocks.remove(cid);
    }

    pub fn is_pinned(&self, cid: &Cid) -> bool {
        self.state.lock().unwrap().pins.contains(cid)
    }

    pub fn set_repo(&self, size: u64, max: u64) {
        let mut s = self.state.lock().unwrap();
        s.repo_size = size;
        s.storage_max = max;
    }

    pub fn set_hang(&self, hang: bool) {
        self.state.lock().unwrap().hang = hang;
    }
}

fn query_map(query: &str) -> HashMap<String, String> {
    query.split('&').filter_map(|kv| kv.split_once('=')).map(|(k, v)| (k.to_string(), percent_decode(v))).collect()
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 3 <= bytes.len() {
            if let Ok(b) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap()
}

fn ok_json(v: serde_json::Value) -> Response<Full<Bytes>> {
    Response::new(Full::new(Bytes::from(v.to_string())))
}

fn kubo_error(status: StatusCode, message: String) -> Response<Full<Bytes>> {
    let body = json!({ "Message": message, "Code": 0, "Type": "error" }).to_string();
    let mut r = Response::new(Full::new(Bytes::from(body)));
    *r.status_mut() = status;
    r
}

/// The DAG under `root` in Kubo's `refs --unique` order, root first.
fn walk(blocks: &HashMap<Cid, Vec<u8>>, root: &Cid) -> Result<Vec<Cid>, Cid> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut stack = vec![*root];
    while let Some(cid) = stack.pop() {
        if !seen.insert(cid) {
            continue;
        }
        let bytes = blocks.get(&cid).ok_or(cid)?;
        out.push(cid);
        if cid.codec() == DAG_PB {
            let node = dagpb::decode(bytes).unwrap();
            stack.extend(node.links.iter().rev().map(|l| l.cid));
        }
    }
    Ok(out)
}

fn not_found(cid: &Cid) -> Response<Full<Bytes>> {
    kubo_error(
        StatusCode::INTERNAL_SERVER_ERROR,
        format!("block was not found locally (offline): ipld: could not find {cid}"),
    )
}

async fn handle(state: Arc<Mutex<State>>, req: Request<Incoming>) -> Result<Response<Full<Bytes>>, Infallible> {
    let method = req.method().to_string();
    let path = req.uri().path().to_string();
    let query = req.uri().query().unwrap_or("").to_string();
    let header = |name: &str| req.headers().get(name).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    let content_type = header("content-type");
    let authorization = header("authorization");
    let body = req.into_body().collect().await.map(|b| b.to_bytes()).unwrap_or_default();
    let part_head = match body.windows(4).position(|w| w == b"\r\n\r\n") {
        Some(end) if content_type.starts_with("multipart/") => String::from_utf8_lossy(&body[..end]).into_owned(),
        _ => String::new(),
    };
    let (hang, allowed) = {
        let mut s = state.lock().unwrap();
        let allowed = s.secret.as_ref().is_none_or(|secret| authorization == format!("Bearer {secret}"));
        s.requests.push(Seen {
            method: method.clone(),
            path: path.clone(),
            query: query.clone(),
            content_type,
            part_head,
            authorization,
        });
        (s.hang, allowed)
    };
    // The credential is checked before the command, `version` included.
    if !allowed {
        let mut r = Response::new(Full::new(Bytes::from(format!("{ACCESS_DENIED}\n"))));
        *r.status_mut() = StatusCode::FORBIDDEN;
        return Ok(r);
    }
    if hang {
        tokio::time::sleep(Duration::from_secs(3600)).await;
    }
    if method != "POST" {
        return Ok(kubo_error(StatusCode::METHOD_NOT_ALLOWED, "405 - Method Not Allowed".into()));
    }
    let q = query_map(&query);
    // A multiaddr for swarm/connect, a CID for the rest.
    let arg = q.get("arg").and_then(|a| Cid::from_str(a).ok());
    let mut s = state.lock().unwrap();
    let cmd = path.trim_start_matches("/api/v0/");
    let resp = match cmd {
        "version" => ok_json(json!({ "Version": "0.38.1", "Commit": "", "Repo": "18", "System": "amd64/linux" })),
        "id" => ok_json(json!({
            "ID": FakeKubo::PEER_ID,
            "Addresses": [format!("/ip4/198.51.100.4/tcp/4001/p2p/{}", FakeKubo::PEER_ID)],
        })),
        "swarm/peers" => ok_json(json!({
            "Peers": [
                { "Addr": "/ip4/198.51.100.5/tcp/4001", "Peer": "12D3KooWPeerOne" },
                { "Addr": "/ip4/198.51.100.6/udp/4001/quic-v1", "Peer": "12D3KooWPeerTwo" },
            ],
        })),
        "bitswap/stat" => ok_json(json!({
            "ProvideBufLen": 0, "Wantlist": [], "Peers": [], "BlocksReceived": 2, "DataReceived": 2048,
            "BlocksSent": 3, "DataSent": 3072, "DupBlksReceived": 0, "DupDataReceived": 0, "MessagesReceived": 4,
        })),
        "stats/bw" => ok_json(json!({ "TotalIn": 10000, "TotalOut": 20000, "RateIn": 1.5, "RateOut": 2.5 })),
        "repo/gc" => {
            // Every block no pin reaches goes, one line each.
            let mut kept = HashSet::new();
            for pin in s.pins.clone() {
                kept.extend(walk(&s.blocks, &pin).unwrap_or_default());
            }
            let gone: Vec<Cid> = s.blocks.keys().filter(|c| !kept.contains(*c)).copied().collect();
            let lines: String = gone
                .iter()
                .map(|c| {
                    s.blocks.remove(c);
                    format!(
                        "{}
",
                        json!({ "Key": { "/": c.to_string() } })
                    )
                })
                .collect();
            Response::new(Full::new(Bytes::from(lines)))
        }
        "add" => {
            let text = body.as_ref();
            let start = text.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
            let end = text.windows(4).rposition(|w| w == b"\r\n--").unwrap();
            let data = &text[start..end];
            let cid = cid_for(RAW, data);
            if q.get("only-hash").map(String::as_str) != Some("true") {
                s.blocks.insert(cid, data.to_vec());
            }
            if q.get("pin").map(String::as_str) == Some("true") {
                s.pins.insert(cid);
            }
            let line = json!({ "Name": "file", "Hash": cid.to_string(), "Size": data.len().to_string() });
            Response::new(Full::new(Bytes::from(format!("{line}\n"))))
        }
        "block/put" => {
            let text = body.as_ref();
            let start = text.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
            let end = text.windows(4).rposition(|w| w == b"\r\n--").unwrap();
            let data = &text[start..end];
            let codec = if q.get("cid-codec").map(String::as_str) == Some("dag-pb") { DAG_PB } else { RAW };
            let cid = cid_for(codec, data);
            s.blocks.insert(cid, data.to_vec());
            ok_json(json!({ "Key": cid.to_string(), "Size": data.len() }))
        }
        "pin/add" => {
            let cid = arg.unwrap();
            match walk(&s.blocks, &cid) {
                Ok(_) => {
                    s.pins.insert(cid);
                    ok_json(json!({ "Pins": [cid.to_string()] }))
                }
                Err(missing) => not_found(&missing),
            }
        }
        "pin/rm" => {
            let cid = arg.unwrap();
            if s.pins.remove(&cid) {
                ok_json(json!({ "Pins": [cid.to_string()] }))
            } else {
                kubo_error(StatusCode::INTERNAL_SERVER_ERROR, "not pinned or pinned indirectly".into())
            }
        }
        "pin/ls" => match arg {
            Some(cid) if !s.pins.contains(&cid) => {
                kubo_error(StatusCode::INTERNAL_SERVER_ERROR, format!("path '{cid}' is not pinned"))
            }
            Some(cid) => ok_json(json!({ "Keys": { cid.to_string(): { "Type": "recursive", "Name": "" } } })),
            None => {
                let keys: serde_json::Map<String, serde_json::Value> =
                    s.pins.iter().map(|c| (c.to_string(), json!({ "Type": "recursive", "Name": "" }))).collect();
                ok_json(json!({ "Keys": keys }))
            }
        },
        "block/get" => {
            let cid = arg.unwrap();
            match s.blocks.get(&cid) {
                Some(b) => Response::new(Full::new(Bytes::from(b.clone()))),
                None => not_found(&cid),
            }
        }
        "cat" => {
            let cid = arg.unwrap();
            match walk(&s.blocks, &cid) {
                // A file's bytes are its raw leaves, in order.
                Ok(all) => {
                    let data: Vec<u8> =
                        all.iter().filter(|c| c.codec() == RAW).flat_map(|c| s.blocks[c].iter().copied()).collect();
                    let from = q.get("offset").map_or(0, |o| o.parse::<usize>().unwrap()).min(data.len());
                    Response::new(Full::new(Bytes::from(data[from..].to_vec())))
                }
                Err(missing) => not_found(&missing),
            }
        }
        "block/stat" => {
            let cid = arg.unwrap();
            match s.blocks.get(&cid) {
                Some(b) => ok_json(json!({ "Key": cid.to_string(), "Size": b.len() })),
                None => not_found(&cid),
            }
        }
        "refs" => {
            let cid = arg.unwrap();
            match walk(&s.blocks, &cid) {
                Ok(all) => {
                    let lines: String =
                        all[1..].iter().map(|c| format!("{}\n", json!({ "Ref": c.to_string(), "Err": "" }))).collect();
                    Response::new(Full::new(Bytes::from(lines)))
                }
                Err(missing) => not_found(&missing),
            }
        }
        "dag/stat" => {
            let cid = arg.unwrap();
            match walk(&s.blocks, &cid) {
                Ok(all) => {
                    let size: usize = all.iter().map(|c| s.blocks[c].len()).sum();
                    ok_json(json!({
                        "UniqueBlocks": all.len(),
                        "TotalSize": size,
                        "SharedSize": 0,
                        "Ratio": 1.0,
                        "DagStats": [{ "Cid": { "/": cid.to_string() }, "Size": size, "NumBlocks": all.len() }],
                    }))
                }
                Err(missing) => not_found(&missing),
            }
        }
        "repo/stat" => {
            if q.contains_key("size-only") {
                ok_json(json!({ "RepoSize": s.repo_size, "StorageMax": s.storage_max }))
            } else {
                ok_json(json!({
                    "RepoSize": s.repo_size,
                    "StorageMax": s.storage_max,
                    "NumObjects": s.blocks.len(),
                    "RepoPath": "/fake",
                    "Version": "fs-repo@18",
                }))
            }
        }
        "shutdown" => ok_json(json!({})),
        "swarm/connect" => {
            let addr = q.get("arg").cloned().unwrap_or_default();
            if addr.contains("/p2p/") {
                ok_json(json!({ "Strings": [format!("connect {addr} success")] }))
            } else {
                kubo_error(StatusCode::INTERNAL_SERVER_ERROR, format!("{addr}: no peer ID in the address"))
            }
        }
        _ => kubo_error(StatusCode::NOT_FOUND, "unknown command".into()),
    };
    Ok(resp)
}
