//! Checkpoints to IPFS, suspend and resume, against stand-ins: a Kubo RPC
//! API that adds, pins and cats from a map of blocks, and a backend that
//! keeps each session's workspace in a folder and checkpoints and restores
//! it with ai-host's own tar code. No sandbox runs; gVisor needs Linux and
//! root.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::convert::Infallible;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use ai_api::offers::{EgressOffer, HostBackend, HostOffer, IpfsOffer};
use ai_api::{serve_local, ApiState, Mode, Offers, Running};
use ai_egress::{Egress, EgressConfig, ProviderPolicy};
use ai_engines::{Engines, SupervisorOptions};
use ai_host::{
    Backend, BoxFuture, Checkpoint, ExecOutput, ExecRequest, GuestStatus, HostError, Limits, SessionId, SessionNet,
    SessionRange, SessionSpec, SleepInfo,
};
use ai_storage::proof::{cid_for, RAW};
use ai_storage::{KuboClient, Pinner, Serving};
use ai_store::Store;
use ai_types::{Offer, OfferState};
use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response};
use hyper_util::rt::TokioIo;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::net::TcpListener;

const OWNER: &str = "owner-token-for-suspend-tests";

/// The key in the owner's data folder that this computer's checkpoints are
/// encrypted under. Hosts that share it stand for the owner's computers
/// that were given the same `keys/checkpoint.key`.
const OWNER_KEY: [u8; 32] = [0x42; 32];

/// A checkpoint's own key, as the host derives it from the owner's key.
fn file_key(owner: &[u8; 32], sha256: &str) -> [u8; 32] {
    ai_net::session::checkpoint_file_key(owner, &ai_keys::hex::decode_fixed::<32>(sha256).unwrap())
}

struct Env {
    api: String,
    client: reqwest::Client,
    _running: Running,
}

async fn setup(offers: Arc<Offers>) -> Env {
    let engines = Engines::new(SupervisorOptions::default()).unwrap();
    let store = Arc::new(Store::open_in_memory().unwrap());
    let state = ApiState::with_offers(engines, store, OWNER.into(), Mode::Local, offers, None).unwrap();
    let running = serve_local(state, 0).await.unwrap();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    Env { api: format!("http://127.0.0.1:{}", running.port), client, _running: running }
}

impl Env {
    async fn get(&self, path: &str) -> (u16, Value) {
        let r = self.client.get(format!("{}{path}", self.api)).bearer_auth(OWNER).send().await.unwrap();
        (r.status().as_u16(), r.json().await.unwrap_or(Value::Null))
    }

    async fn post(&self, path: &str, body: Value) -> (u16, Value) {
        let r = self.client.post(format!("{}{path}", self.api)).bearer_auth(OWNER).json(&body).send().await.unwrap();
        (r.status().as_u16(), r.json().await.unwrap_or(Value::Null))
    }

    async fn delete(&self, path: &str) -> (u16, Value) {
        let r = self.client.delete(format!("{}{path}", self.api)).bearer_auth(OWNER).send().await.unwrap();
        (r.status().as_u16(), r.json().await.unwrap_or(Value::Null))
    }
}

fn temp_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ai-api-suspend-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn sha256_hex(data: &[u8]) -> String {
    Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

// A Kubo RPC stand-in: each added file is one raw block.

#[derive(Default)]
struct KuboState {
    blocks: HashMap<String, Vec<u8>>,
    pins: BTreeSet<String>,
    /// Each command with its query, in order.
    seen: Vec<String>,
}

async fn fake_kubo(state: Arc<Mutex<KuboState>>) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((s, _)) = listener.accept().await else { return };
            let st = state.clone();
            tokio::spawn(async move {
                let svc = service_fn(move |req| kubo_answer(req, st.clone()));
                let _ = http1::Builder::new().serve_connection(TokioIo::new(s), svc).await;
            });
        }
    });
    addr
}

async fn kubo_answer(req: Request<Incoming>, st: Arc<Mutex<KuboState>>) -> Result<Response<Full<Bytes>>, Infallible> {
    let path = req.uri().path().trim_start_matches("/api/v0/").to_string();
    let raw_query = req.uri().query().unwrap_or("").to_string();
    let query: HashMap<String, String> =
        raw_query.split('&').filter_map(|kv| kv.split_once('=').map(|(k, v)| (k.to_string(), v.to_string()))).collect();
    let body = req.into_body().collect().await.map(|b| b.to_bytes()).unwrap_or_default();
    let arg = query.get("arg").cloned().unwrap_or_default();
    let mut s = st.lock().unwrap();
    s.seen.push(format!("{path}?{raw_query}"));
    let ok = |v: Value| Response::new(Full::new(Bytes::from(v.to_string())));
    let fail = |msg: &str| {
        let mut r = Response::new(Full::new(Bytes::from(json!({"Message": msg, "Code": 0}).to_string())));
        *r.status_mut() = hyper::StatusCode::INTERNAL_SERVER_ERROR;
        r
    };
    Ok(match path.as_str() {
        "id" => ok(json!({"ID": "12D3KooWFakeKuboForSuspendTests"})),
        "add" => {
            let start = body.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
            let end = body.windows(4).rposition(|w| w == b"\r\n--").unwrap();
            let data = body[start..end].to_vec();
            let cid = cid_for(RAW, &data).to_string();
            if query.get("pin").map(String::as_str) == Some("true") {
                s.pins.insert(cid.clone());
            }
            let size = data.len().to_string();
            s.blocks.insert(cid.clone(), data);
            ok(json!({"Name": "file", "Hash": cid, "Size": size}))
        }
        "cat" | "block/get" => match s.blocks.get(&arg) {
            Some(b) => Response::new(Full::new(Bytes::from(b.clone()))),
            None => fail("block was not found locally (offline): ipld: could not find"),
        },
        "pin/add" => {
            s.pins.insert(arg.clone());
            ok(json!({"Pins": [arg]}))
        }
        "pin/ls" if arg.is_empty() => {
            let keys: serde_json::Map<String, Value> =
                s.pins.iter().map(|p| (p.clone(), json!({"Type": "recursive"}))).collect();
            ok(json!({"Keys": keys}))
        }
        "pin/ls" if s.pins.contains(&arg) => ok(json!({"Keys": {arg: {"Type": "recursive"}}})),
        "pin/ls" => fail(&format!("path '{arg}' is not pinned")),
        "dag/stat" => {
            let n = s.blocks.get(&arg).map(|b| b.len()).unwrap_or(0);
            ok(json!({"TotalSize": n, "UniqueBlocks": 1}))
        }
        _ => fail("unknown command"),
    })
}

fn ipfs_offer(addr: SocketAddr, limit: u64) -> Arc<IpfsOffer> {
    let client = KuboClient::new(addr);
    let pinner = Pinner::open(client.clone(), limit, None).unwrap();
    let serving = Serving { gateway: "127.0.0.1:45080".parse().unwrap(), local_content_only: true };
    Arc::new(IpfsOffer { client, pinner, serving, announce: false, peer: None, filestore: false })
}

// A backend whose sessions are folders: `exec write NAME TEXT` writes a
// file in the workspace, and checkpoints and restores use ai-host's tar
// code, the same as gVisor's.

struct TarBackend {
    root: PathBuf,
    calls: Mutex<Vec<String>>,
}

impl TarBackend {
    fn new(root: PathBuf) -> Arc<TarBackend> {
        Arc::new(TarBackend { root, calls: Mutex::new(vec![]) })
    }
    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
    fn call(&self, what: String) {
        self.calls.lock().unwrap().push(what);
    }
    fn workspace(&self, id: &SessionId) -> PathBuf {
        self.root.join(id.as_str())
    }
}

impl Backend for TarBackend {
    fn name(&self) -> &'static str {
        "tar"
    }
    fn create<'a>(
        &'a self,
        spec: &'a SessionSpec,
        _: &'a SessionNet,
        restore: Option<&'a Path>,
    ) -> BoxFuture<'a, Result<(), HostError>> {
        Box::pin(async move {
            self.call(format!("create {} {}", spec.id, restore.is_some()));
            let ws = self.workspace(&spec.id);
            let _ = std::fs::remove_dir_all(&ws);
            std::fs::create_dir_all(&ws)?;
            match restore {
                Some(tar) => {
                    ai_host::workspace::restore(tar, &ws, false).map_err(|e| HostError::Invalid(e.to_string()))
                }
                None => Ok(std::fs::write(ws.join("README"), "a new workspace")?),
            }
        })
    }
    fn start<'a>(&'a self, id: &'a SessionId) -> BoxFuture<'a, Result<(), HostError>> {
        Box::pin(async move {
            self.call(format!("start {id}"));
            Ok(())
        })
    }
    fn exec<'a>(&'a self, id: &'a SessionId, req: &'a ExecRequest) -> BoxFuture<'a, Result<ExecOutput, HostError>> {
        Box::pin(async move {
            self.call(format!("exec {id} {}", req.argv.join(" ")));
            if let [cmd, name, text] = req.argv.as_slice() {
                if cmd == "write" {
                    std::fs::write(self.workspace(id).join(name), text)?;
                }
            }
            Ok(ExecOutput { code: Some(0), stdout: vec![], stderr: vec![] })
        })
    }
    fn checkpoint<'a>(&'a self, id: &'a SessionId, dir: &'a Path) -> BoxFuture<'a, Result<Checkpoint, HostError>> {
        Box::pin(async move {
            self.call(format!("checkpoint {id}"));
            Ok(ai_host::workspace::checkpoint(&self.workspace(id), dir)?)
        })
    }
    fn status<'a>(&'a self, _: &'a SessionId) -> BoxFuture<'a, Result<GuestStatus, HostError>> {
        Box::pin(async { Ok(GuestStatus::Running) })
    }
    fn stop<'a>(&'a self, id: &'a SessionId) -> BoxFuture<'a, Result<(), HostError>> {
        Box::pin(async move {
            self.call(format!("stop {id}"));
            Ok(())
        })
    }
    fn destroy<'a>(&'a self, id: &'a SessionId) -> BoxFuture<'a, Result<(), HostError>> {
        Box::pin(async move {
            self.call(format!("destroy {id}"));
            let _ = std::fs::remove_dir_all(self.workspace(id));
            Ok(())
        })
    }
    /// A sleep keeps the workspace where it is.
    fn sleep<'a>(&'a self, id: &'a SessionId) -> BoxFuture<'a, Result<SleepInfo, HostError>> {
        Box::pin(async move {
            self.call(format!("sleep {id}"));
            Ok(SleepInfo {
                generation: 1,
                slept_ms: 0,
                disk_bytes: 0,
                memory_bytes: 0,
                memory_kept_bytes: 0,
                took_ms: 0,
            })
        })
    }
}

fn max_limits() -> Limits {
    Limits { cpu_millis: 2000, memory_bytes: 1 << 30, disk_bytes: 1 << 30, pids: 512 }
}

/// The internet access proxy on a loopback port.
async fn egress(dir: &Path) -> Arc<EgressOffer> {
    let mut config = EgressConfig::new(dir.join("egress"));
    config.provider = ProviderPolicy { refuse_non_public: false, ..ProviderPolicy::default() };
    let egress = Egress::new(config).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let listen = listener.local_addr().unwrap();
    let e = egress.clone();
    tokio::spawn(async move { e.serve(listener).await });
    Arc::new(EgressOffer { egress, listen, sessions_listen: None })
}

/// One host: the VM offer on a tar backend in `dir`, with its checkpoints
/// in `dir/host/checkpoints`, internet access, and IPFS on `kubo` unless
/// it is `None`.
struct Host {
    env: Env,
    offers: Arc<Offers>,
    backend: Arc<TarBackend>,
    dir: PathBuf,
}

async fn host(dir: &Path, kubo: Option<Arc<IpfsOffer>>) -> Host {
    host_with_key(dir, kubo, OWNER_KEY).await
}

/// A host whose owner's checkpoints are encrypted under `owner_key`.
async fn host_with_key(dir: &Path, kubo: Option<Arc<IpfsOffer>>, owner_key: [u8; 32]) -> Host {
    std::fs::create_dir_all(dir.join("images").join("rootfs")).unwrap();
    let egress = egress(dir).await;
    let SocketAddr::V4(proxy) = egress.listen else { panic!("an IPv4 proxy") };
    let backend = TarBackend::new(dir.join("workspaces"));
    let mut backends = BTreeMap::new();
    let vm = HostBackend {
        helper: None,
        backend: backend.clone(),
        max: max_limits(),
        images: dir.join("images"),
        max_sessions: 4,
    };
    backends.insert(Offer::Vm, vm);
    let checkpoints = dir.join("host").join("checkpoints");
    let host = Arc::new(HostOffer::new(backends, checkpoints, SessionRange::DEFAULT, proxy).with_owner_key(owner_key));
    let offers = Offers::new();
    offers.set_state(Offer::Vm, OfferState::Running { detail: None });
    offers.set_host(Some(host));
    offers.set_egress(Some(egress));
    if let Some(ipfs) = kubo {
        offers.set_state(Offer::Ipfs, OfferState::Running { detail: None });
        offers.set_ipfs(Some(ipfs));
    }
    let env = setup(offers.clone()).await;
    Host { env, offers, backend, dir: dir.to_path_buf() }
}

fn create(id: &str) -> Value {
    json!({
        "id": id,
        "kind": "work",
        "image": {"digest": format!("sha256:{}", "0".repeat(64)), "path": "rootfs"},
        "process": {"argv": ["sleep", "3600"], "env": {"TASK": "fix the tests"}},
        "limits": {"cpu_millis": 1000, "memory_bytes": 268435456, "disk_bytes": 134217728, "pids": 64},
        "policy": {"allow": ["example.com"]},
    })
}

/// What a resume sends: the suspended session's spec, and its checkpoint.
fn resume_body(s: &Value, with_cid: bool) -> Value {
    let spec = &s["spec"];
    let mut restore = json!({"sha256": s["checkpoint"]["sha256"]});
    if with_cid {
        restore["cid"] = s["checkpoint"]["cid"].clone();
    }
    json!({
        "id": spec["id"],
        "kind": spec["kind"],
        "image": spec["image"],
        "process": spec["process"],
        "limits": spec["limits"],
        "policy": s["policy"],
        "restoreFrom": restore,
    })
}

fn tars_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .map(|r| r.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    names.sort();
    names
}

#[tokio::test]
async fn a_checkpoint_goes_to_ipfs_and_its_record_names_the_cid() {
    let dir = temp_dir("checkpoint-ipfs");
    let kubo = Arc::new(Mutex::new(KuboState::default()));
    let ipfs = ipfs_offer(fake_kubo(kubo.clone()).await, 1_000_000);
    let h = host(&dir, Some(ipfs.clone())).await;
    let (status, v) = h.env.post("/ai/v1/vm/sessions", create("w-1")).await;
    assert_eq!(status, 201, "{v}");

    let (status, cp) = h.env.post("/ai/v1/vm/sessions/w-1/checkpoint", json!({})).await;
    assert_eq!(status, 200, "{cp}");
    let tar =
        std::fs::read(dir.join("host").join("checkpoints").join(format!("{}.tar", cp["sha256"].as_str().unwrap())));
    let tar = tar.unwrap();
    let sha = cp["sha256"].as_str().unwrap();
    assert_eq!(sha, sha256_hex(&tar));
    // What went to Kubo is the tar encrypted with its own key: the CID is
    // what the stand-in computes for those bytes, the way Kubo computes it
    // for a file of one block.
    assert_eq!(cp["stored"], "ipfs");
    let cid = cp["cid"].as_str().unwrap();
    let sealed = kubo.lock().unwrap().blocks.get(cid).cloned().unwrap();
    assert_eq!(cid, cid_for(RAW, &sealed).to_string());
    assert!(sealed.starts_with(ai_api::checkpoint_cipher::MAGIC));
    assert!(!sealed.windows(15).any(|w| w == b"a new workspace"), "the workspace's text isn't in the clear");
    assert!(!sealed.windows(64).any(|w| w == sha.as_bytes()), "nor is the tar's SHA-256");
    assert_eq!(ai_api::checkpoint_cipher::open(&sealed, &file_key(&OWNER_KEY, sha)).unwrap(), tar);
    assert!(ai_api::checkpoint_cipher::open(&sealed, &file_key(&[0x43; 32], sha)).is_err(), "no other key opens it");
    assert!(cp["local_reason"].is_null());
    let seen = kubo.lock().unwrap().seen.clone();
    let add = seen.iter().find(|c| c.starts_with("add?")).unwrap();
    for want in ["cid-version=1", "raw-leaves=true", "chunker=size-1048576", "hash=sha2-256", "pin=false"] {
        assert!(add.split(['?', '&']).any(|p| p == want), "{want} missing from {add}");
    }
    // Pinned once, through the pin list and its limit.
    assert!(kubo.lock().unwrap().pins.contains(cp["cid"].as_str().unwrap()));
    let pins = ipfs.pinner.list();
    assert_eq!(pins.records().len(), 1);
    assert_eq!(pins.records()[0].requested_by, "checkpoint of session w-1");
    assert_eq!(ipfs.pinner.free_bytes(), 1_000_000 - sealed.len() as u64);
    assert!(
        !tars_in(&dir.join("host").join("checkpoints-new"))
            .iter()
            .any(|f| f.ends_with(".tar") || f.starts_with(".seal")),
        "nothing is left staged"
    );

    let (_, v) = h.env.get("/ai/v1/vm/sessions/w-1").await;
    assert_eq!(v["record"]["checkpoints"][0]["cid"], cp["cid"]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn with_ipfs_off_or_full_a_checkpoint_stays_local_and_says_why() {
    let dir = temp_dir("checkpoint-local");
    let h = host(&dir, None).await;
    let (status, v) = h.env.post("/ai/v1/vm/sessions", create("w-1")).await;
    assert_eq!(status, 201, "{v}");
    let (status, cp) = h.env.post("/ai/v1/vm/sessions/w-1/checkpoint", json!({})).await;
    assert_eq!(status, 200, "{cp}");
    assert_eq!(
        (cp["stored"].as_str(), cp["cid"].as_str(), cp["local_reason"].as_str()),
        (Some("local"), None, Some("the IPFS offer is off"))
    );
    assert!(tars_in(&dir.join("host").join("checkpoints")).contains(&format!("{}.tar", cp["sha256"].as_str().unwrap())));

    // IPFS on, with less room under its limit than the tar needs.
    let kubo = Arc::new(Mutex::new(KuboState::default()));
    h.offers.set_ipfs(Some(ipfs_offer(fake_kubo(kubo.clone()).await, 100)));
    let (status, cp) = h.env.post("/ai/v1/vm/sessions/w-1/checkpoint", json!({})).await;
    assert_eq!(status, 200, "{cp}");
    assert_eq!(cp["stored"], "local");
    let why = cp["local_reason"].as_str().unwrap();
    assert!(why.contains("storage limit leaves 100 free"), "{why}");
    assert!(kubo.lock().unwrap().seen.is_empty(), "nothing went to Kubo");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn suspend_frees_the_sandbox_and_keeps_a_record() {
    let dir = temp_dir("suspend");
    let kubo = Arc::new(Mutex::new(KuboState::default()));
    let h = host(&dir, Some(ipfs_offer(fake_kubo(kubo.clone()).await, 1_000_000))).await;
    let (status, v) = h.env.post("/ai/v1/vm/sessions", create("w-1")).await;
    assert_eq!(status, 201, "{v}");
    let (status, _) =
        h.env.post("/ai/v1/vm/sessions/w-1/exec", json!({"argv": ["write", "notes.txt", "step 3"]})).await;
    assert_eq!(status, 200);

    let (status, s) = h.env.post("/ai/v1/vm/sessions/w-1/suspend", json!({})).await;
    assert_eq!(status, 200, "{s}");
    assert_eq!((s["id"].as_str(), s["offer"].as_str()), (Some("w-1"), Some("vm")));
    assert_eq!(s["spec"]["process"]["argv"], json!(["sleep", "3600"]));
    assert_eq!(s["spec"]["process"]["env"]["TASK"], "fix the tests");
    assert_eq!(s["spec"]["limits"]["disk_bytes"], 134217728);
    assert_eq!(s["policy"]["allow"], json!(["example.com"]));
    assert_eq!(s["checkpoint"]["sha256"].as_str().unwrap().len(), 64);
    assert_eq!(s["checkpoint"]["stored"], "ipfs");
    assert!(s["checkpoint"]["cid"].as_str().unwrap().starts_with("bafk"), "{s}");
    assert!(s["suspendedMs"].as_u64().unwrap() > 1_700_000_000_000);
    assert_eq!(s["record"]["egress"]["records"], 0, "the egress records' head");
    assert_eq!(s["record"]["egress"]["sha256"].as_str().unwrap().len(), 64);

    // Stopped before the checkpoint, so nothing wrote after it; then ended.
    assert_eq!(
        h.backend.calls(),
        [
            "create w-1 false",
            "start w-1",
            "exec w-1 write notes.txt step 3",
            "stop w-1",
            "checkpoint w-1",
            "destroy w-1"
        ]
    );
    assert!(!h.backend.workspace(&SessionId::new("w-1").unwrap()).exists(), "the workspace is gone");
    let (status, _) = h.env.get("/ai/v1/vm/sessions/w-1").await;
    assert_eq!(status, 404);
    let (_, v) = h.env.get("/ai/v1/offers").await;
    assert_eq!(v["host"]["vmSessions"], 0, "the sandbox is freed");
    let (status, v) = h.env.get("/ai/v1/egress/sessions/w-1").await;
    assert!(status == 404 || v["active"] == false, "its proxy access ended: {status} {v}");
    assert_eq!(s["spec"]["image"]["path"], "rootfs", "as a create request names it");

    let (status, list) = h.env.get("/ai/v1/vm/suspended").await;
    assert_eq!(status, 200);
    assert_eq!(list["data"].as_array().unwrap().len(), 1);
    assert_eq!(list["data"][0], s);
    assert!(dir.join("host").join("suspended").join("w-1.json").is_file());

    // The ID stays the suspended session's: no fresh session takes it, and
    // nobody gets proxy credentials under it.
    let (status, v) = h.env.post("/ai/v1/vm/sessions", create("w-1")).await;
    assert_eq!((status, v["error"]["code"].as_str()), (409, Some("suspended")), "{v}");
    let (status, _) = h.env.post("/ai/v1/egress/sessions", json!({"id": "w-1"})).await;
    assert_eq!(status, 409);
    // A suspended session can't be suspended again.
    let (status, _) = h.env.post("/ai/v1/vm/sessions/w-1/suspend", json!({})).await;
    assert_eq!(status, 404);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn resume_from_a_cid_with_the_right_sha256_restores_the_workspace() {
    let dir = temp_dir("resume");
    let kubo = Arc::new(Mutex::new(KuboState::default()));
    let addr = fake_kubo(kubo.clone()).await;
    let h = host(&dir.join("a"), Some(ipfs_offer(addr, 1_000_000))).await;
    h.env.post("/ai/v1/vm/sessions", create("w-1")).await;
    h.env.post("/ai/v1/vm/sessions/w-1/exec", json!({"argv": ["write", "notes.txt", "step 3"]})).await;
    let (_, s) = h.env.post("/ai/v1/vm/sessions/w-1/suspend", json!({})).await;
    let sha = s["checkpoint"]["sha256"].as_str().unwrap().to_string();

    // Another host, which has never seen the tar, fetches it by its CID.
    let other = host(&dir.join("b"), Some(ipfs_offer(addr, 1_000_000))).await;
    let (status, v) = other.env.post("/ai/v1/vm/sessions", resume_body(&s, true)).await;
    assert_eq!(status, 201, "{v}");
    let ws = other.backend.workspace(&SessionId::new("w-1").unwrap());
    assert_eq!(std::fs::read_to_string(ws.join("notes.txt")).unwrap(), "step 3");
    assert_eq!(std::fs::read_to_string(ws.join("README")).unwrap(), "a new workspace");
    let from = &v["record"]["restored_from"];
    assert_eq!((from["sha256"].as_str(), from["cid"].as_str()), (Some(sha.as_str()), s["checkpoint"]["cid"].as_str()));
    assert!(from["suspended"].is_null() && from["egress"].is_null(), "that host suspended nothing: {from}");
    assert_eq!(tars_in(&other.dir.join("host").join("checkpoints")), [format!("{sha}.tar")]);
    assert!(kubo.lock().unwrap().seen.iter().any(|c| c.starts_with("cat?")));

    // The host that suspended it resumes it from IPFS too, once its own
    // copy is gone, and the records link up.
    std::fs::remove_file(h.dir.join("host").join("checkpoints").join(format!("{sha}.tar"))).unwrap();
    let (status, v) = h.env.post("/ai/v1/vm/sessions", resume_body(&s, true)).await;
    assert_eq!(status, 201, "{v}");
    let from = &v["record"]["restored_from"];
    assert_eq!(from["suspended"], "w-1");
    assert_eq!(from["egress"], s["record"]["egress"], "the earlier head carries over");
    assert_eq!(from["cid"], s["checkpoint"]["cid"]);
    let ws = h.backend.workspace(&SessionId::new("w-1").unwrap());
    assert_eq!(std::fs::read_to_string(ws.join("notes.txt")).unwrap(), "step 3");
    // The proxy goes on with the suspended run's records, after the same head.
    let (status, e) = h.env.get("/ai/v1/egress/sessions/w-1").await;
    assert_eq!((status, e["active"].as_bool()), (200, Some(true)), "{e}");
    assert_eq!(e["head"], s["record"]["egress"]);
    let (_, list) = h.env.get("/ai/v1/vm/suspended").await;
    assert_eq!(list["data"], json!([]), "the record is used up");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_host_with_another_owners_key_needs_the_checkpoints_key() {
    let dir = temp_dir("other-owner");
    let kubo = Arc::new(Mutex::new(KuboState::default()));
    let addr = fake_kubo(kubo.clone()).await;
    let h = host(&dir.join("a"), Some(ipfs_offer(addr, 1_000_000))).await;
    h.env.post("/ai/v1/vm/sessions", create("w-1")).await;
    h.env.post("/ai/v1/vm/sessions/w-1/exec", json!({"argv": ["write", "notes.txt", "mine"]})).await;
    let (_, s) = h.env.post("/ai/v1/vm/sessions/w-1/suspend", json!({})).await;
    let sha = s["checkpoint"]["sha256"].as_str().unwrap().to_string();

    // Anyone who learns the CID gets only the encrypted file: a computer
    // whose owner has another key can't open it.
    let other = host_with_key(&dir.join("b"), Some(ipfs_offer(addr, 1_000_000)), [0x99; 32]).await;
    let (status, v) = other.env.post("/ai/v1/vm/sessions", resume_body(&s, true)).await;
    assert_eq!(status, 400, "{v}");
    assert!(v["error"]["message"].as_str().unwrap().contains("doesn't open with the checkpoint's key"), "{v}");
    assert!(other.backend.calls().is_empty(), "no sandbox was made");
    assert!(tars_in(&other.dir.join("host").join("checkpoints")).is_empty());

    // With the checkpoint's own key, which opens it alone, it restores.
    let mut body = resume_body(&s, true);
    body["restoreFrom"]["key"] = json!(ai_keys::hex::encode(&file_key(&OWNER_KEY, &sha)));
    let (status, v) = other.env.post("/ai/v1/vm/sessions", body).await;
    assert_eq!(status, 201, "{v}");
    let ws = other.backend.workspace(&SessionId::new("w-1").unwrap());
    assert_eq!(std::fs::read_to_string(ws.join("notes.txt")).unwrap(), "mine");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_wrong_sha256_is_refused_before_anything_unpacks() {
    let dir = temp_dir("wrong-sha");
    let kubo = Arc::new(Mutex::new(KuboState::default()));
    let addr = fake_kubo(kubo.clone()).await;
    let h = host(&dir.join("a"), Some(ipfs_offer(addr, 1_000_000))).await;
    h.env.post("/ai/v1/vm/sessions", create("w-1")).await;
    let (_, s) = h.env.post("/ai/v1/vm/sessions/w-1/suspend", json!({})).await;

    let other = host(&dir.join("b"), Some(ipfs_offer(addr, 1_000_000))).await;
    let sha = s["checkpoint"]["sha256"].as_str().unwrap();
    let mut body = resume_body(&s, true);
    body["restoreFrom"]["sha256"] = json!("ab".repeat(32));
    // The key comes from the SHA-256 named, so a wrong one doesn't open it.
    let (status, v) = other.env.post("/ai/v1/vm/sessions", body.clone()).await;
    assert_eq!(status, 400, "{v}");
    let msg = v["error"]["message"].as_str().unwrap();
    assert!(msg.contains("doesn't open with the checkpoint's key"), "{msg}");
    assert!(msg.ends_with("nothing was unpacked"), "{msg}");
    // Given the right key, the tar opens, and its SHA-256 is checked.
    body["restoreFrom"]["key"] = json!(ai_keys::hex::encode(&file_key(&OWNER_KEY, sha)));
    let (status, v) = other.env.post("/ai/v1/vm/sessions", body).await;
    assert_eq!(status, 400, "{v}");
    let msg = v["error"]["message"].as_str().unwrap();
    assert!(msg.contains(&format!("opens to a tar with SHA-256 {sha}, not {}", "ab".repeat(32))), "{msg}");
    assert!(msg.ends_with("nothing was unpacked"), "{msg}");
    assert!(other.backend.calls().is_empty(), "no sandbox was made: {:?}", other.backend.calls());
    assert!(tars_in(&other.dir.join("host").join("checkpoints")).is_empty(), "the fetched file is gone");
    assert!(tars_in(&other.dir.join("host").join("checkpoints-new")).is_empty(), "from staging too");

    // A malformed hash or CID is refused before any fetch.
    for (restore, words) in [
        (json!({"sha256": "abc"}), "64 hex digits"),
        (json!({"sha256": "ab".repeat(32), "cid": "not a cid"}), "is not a CID"),
        (json!({"sha256": "ab".repeat(32), "key": "short"}), "restoreFrom.key is the checkpoint's key"),
        (json!({"sha256": "ab".repeat(32)}), "give its CID"),
    ] {
        let mut body = resume_body(&s, true);
        body["restoreFrom"] = restore;
        let (status, v) = other.env.post("/ai/v1/vm/sessions", body).await;
        assert_eq!(status, 400, "{v}");
        assert!(v["error"]["message"].as_str().unwrap().contains(words), "{v}");
    }
    assert!(other.backend.calls().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

/// A tar of one file whose name is written as given, "../" and all, which
/// no tar library will write.
fn raw_tar(name: &str, data: &[u8]) -> Vec<u8> {
    let mut h = [0u8; 512];
    h[..name.len()].copy_from_slice(name.as_bytes());
    h[100..107].copy_from_slice(b"0000644");
    h[108..115].copy_from_slice(b"0001750");
    h[116..123].copy_from_slice(b"0001750");
    h[124..135].copy_from_slice(format!("{:011o}", data.len()).as_bytes());
    h[136..147].copy_from_slice(b"00000000000");
    h[156] = b'0';
    h[257..263].copy_from_slice(b"ustar\0");
    h[263..265].copy_from_slice(b"00");
    h[148..156].copy_from_slice(b"        ");
    let sum: u32 = h.iter().map(|&b| u32::from(b)).sum();
    h[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
    let mut out = h.to_vec();
    out.extend_from_slice(data);
    out.resize(out.len().div_ceil(512) * 512, 0);
    out.extend_from_slice(&[0u8; 1024]);
    out
}

#[tokio::test]
async fn a_tar_with_a_path_outside_the_workspace_is_refused() {
    let dir = temp_dir("escape");
    let kubo = Arc::new(Mutex::new(KuboState::default()));
    let addr = fake_kubo(kubo.clone()).await;
    let h = host(&dir, Some(ipfs_offer(addr, 1_000_000))).await;
    let evil = raw_tar("../escaped.txt", b"owned");
    let sha = sha256_hex(&evil);
    let sealed = ai_api::checkpoint_cipher::seal(&evil, &file_key(&OWNER_KEY, &sha)).unwrap();
    let cid = cid_for(RAW, &sealed).to_string();
    kubo.lock().unwrap().blocks.insert(cid.clone(), sealed);

    let mut body = create("w-9");
    body["restoreFrom"] = json!({"sha256": sha, "cid": cid});
    let (status, v) = h.env.post("/ai/v1/vm/sessions", body.clone()).await;
    assert_eq!(status, 400, "{v}");
    let msg = v["error"]["message"].as_str().unwrap();
    assert!(msg.contains("\"../escaped.txt\" leaves the workspace"), "{msg}");
    assert!(h.backend.calls().is_empty(), "no sandbox was made");
    assert!(!dir.join("workspaces").join("escaped.txt").exists() && !dir.join("escaped.txt").exists());

    // The same tar, now in this host's checkpoints folder under its hash,
    // is refused the same way.
    body["restoreFrom"] = json!({"sha256": sha});
    let (status, v) = h.env.post("/ai/v1/vm/sessions", body).await;
    assert_eq!(status, 400, "{v}");
    assert!(v["error"]["message"].as_str().unwrap().contains("leaves the workspace"), "{v}");
    assert!(h.backend.calls().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn with_ipfs_off_suspend_keeps_a_local_checkpoint_and_resumes_from_it() {
    let dir = temp_dir("local");
    let h = host(&dir, None).await;
    h.env.post("/ai/v1/vm/sessions", create("w-1")).await;
    h.env.post("/ai/v1/vm/sessions/w-1/exec", json!({"argv": ["write", "notes.txt", "kept here"]})).await;
    let (status, s) = h.env.post("/ai/v1/vm/sessions/w-1/suspend", json!({})).await;
    assert_eq!(status, 200, "{s}");
    assert_eq!(
        (s["checkpoint"]["stored"].as_str(), s["checkpoint"]["cid"].as_str(), s["checkpoint"]["local_reason"].as_str()),
        (Some("local"), None, Some("the IPFS offer is off"))
    );
    let (status, v) = h.env.post("/ai/v1/vm/sessions", resume_body(&s, false)).await;
    assert_eq!(status, 201, "{v}");
    let from = &v["record"]["restored_from"];
    assert_eq!((from["cid"].as_str(), from["suspended"].as_str()), (None, Some("w-1")));
    let ws = h.backend.workspace(&SessionId::new("w-1").unwrap());
    assert_eq!(std::fs::read_to_string(ws.join("notes.txt")).unwrap(), "kept here");

    // A tar that is on no host here, and no IPFS to fetch it with.
    let mut body = create("w-2");
    body["restoreFrom"] = json!({"sha256": "cd".repeat(32), "cid": cid_for(RAW, b"elsewhere").to_string()});
    let (status, v) = h.env.post("/ai/v1/vm/sessions", body).await;
    assert_eq!((status, v["error"]["code"].as_str()), (503, Some("offer_unavailable")), "{v}");
    assert!(v["error"]["message"].as_str().unwrap().contains("needs the ipfs offer"), "{v}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_forgotten_record_frees_its_id_and_keeps_the_checkpoint() {
    let dir = temp_dir("forget");
    let h = host(&dir, None).await;
    h.env.post("/ai/v1/vm/sessions", create("w-1")).await;
    let (_, s) = h.env.post("/ai/v1/vm/sessions/w-1/suspend", json!({})).await;
    let (status, v) = h.env.delete("/ai/v1/vm/suspended/w-1").await;
    assert_eq!((status, &v), (200, &s));
    let (status, _) = h.env.delete("/ai/v1/vm/suspended/w-1").await;
    assert_eq!(status, 404);
    let tar = format!("{}.tar", s["checkpoint"]["sha256"].as_str().unwrap());
    assert!(tars_in(&dir.join("host").join("checkpoints")).contains(&tar), "the checkpoint stays");
    let (status, v) = h.env.post("/ai/v1/vm/sessions", create("w-1")).await;
    assert_eq!(status, 201, "the ID is free again: {v}");
    assert!(v["record"]["restored_from"].is_null());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn an_id_that_differs_only_in_case_from_a_session_here_is_refused() {
    let dir = temp_dir("case");
    let h = host(&dir, None).await;
    let refused = |v: &Value, twin: &str| {
        let message = v["error"]["message"].as_str().unwrap_or_default();
        message.contains(&format!("differs from session {twin}'s only in case"))
    };
    let (status, v) = h.env.post("/ai/v1/vm/sessions", create("w-case")).await;
    assert_eq!(status, 201, "{v}");
    h.env.post("/ai/v1/vm/sessions/w-case/exec", json!({"argv": ["write", "note", "first"]})).await;

    // While it runs. On a Mac's or Windows' volume the twin would take its
    // folder, so the running session's files must stay as they are.
    let (status, v) = h.env.post("/ai/v1/vm/sessions", create("W-Case")).await;
    assert!(status == 400 && refused(&v, "w-case"), "{status} {v}");
    let note = h.backend.workspace(&SessionId::new("w-case").unwrap()).join("note");
    assert_eq!(std::fs::read_to_string(&note).unwrap(), "first");

    // While it is suspended, under a new ID and as a resume.
    let (status, s) = h.env.post("/ai/v1/vm/sessions/w-case/suspend", json!({})).await;
    assert_eq!(status, 200, "{s}");
    let (status, v) = h.env.post("/ai/v1/vm/sessions", create("w-CASE")).await;
    assert!(status == 400 && refused(&v, "w-case"), "{status} {v}");
    let mut twin_resume = resume_body(&s, false);
    twin_resume["id"] = json!("W-CASE");
    let (status, v) = h.env.post("/ai/v1/vm/sessions", twin_resume).await;
    assert!(status == 400 && refused(&v, "w-case"), "{status} {v}");
    let (status, v) = h.env.post("/ai/v1/vm/sessions", resume_body(&s, false)).await;
    assert_eq!(status, 201, "it resumes under its own ID: {v}");

    // While it sleeps.
    let (_, v) = h.env.post("/ai/v1/vm/sessions/w-case/stop", json!({})).await;
    assert!(v["ended_ms"].is_u64(), "{v}");
    let mut sleepy = create("w-nap");
    sleepy["sleep"] = json!({});
    let (status, v) = h.env.post("/ai/v1/vm/sessions", sleepy).await;
    assert_eq!(status, 201, "{v}");
    let (status, v) = h.env.post("/ai/v1/vm/sessions/w-nap/sleep", json!({})).await;
    assert_eq!(status, 200, "{v}");
    let (status, v) = h.env.post("/ai/v1/vm/sessions", create("W-NAP")).await;
    assert!(status == 400 && refused(&v, "w-nap"), "{status} {v}");
    assert!(!h.backend.calls().iter().any(|c| c.starts_with("create W-")), "{:?}", h.backend.calls());

    // Once the session ends, its ID is free in any case.
    let (status, v) = h.env.post("/ai/v1/vm/sessions", create("W-Case")).await;
    assert_eq!(status, 201, "{v}");
    let _ = std::fs::remove_dir_all(&dir);
}
