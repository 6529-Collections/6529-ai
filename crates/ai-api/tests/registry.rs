//! The interim registry's routes, against stand-ins: an IPFS HTTP gateway
//! and a Kubo RPC API, each serving blocks from a map. No network.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::convert::Infallible;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ai_api::network_offers::NetworkHold;
use ai_api::offers::IpfsOffer;
use ai_api::registry::{
    IndexRef, LicenseHere, Registry, RegistrySettings, ServeAsk, ServeFuture, ServeRefused, ServeSwitch, ADDING_TO_KUBO,
};
use ai_api::{serve_local, ApiState, Mode, Offers, Running};
use ai_engines::{Engines, SupervisorOptions};
use ai_keys::serving::ServingKey;
use ai_models::registry::{
    raw_cid, sha256_hex, Conditions, Index, IndexEntry, License, Manifest, ManifestFile, Runtime, RuntimeEngine,
    Territories, APPLIES_TO, INDEX_SCHEMA, MANIFEST_SCHEMA, TERRITORIES_BIT,
};
use ai_models::Fetcher;
use ai_net::{IpfsPeer, Keypair, Net, NetConfig, NetServices, NetworkId, Policy, ProviderSetup, Timing};
use ai_storage::{KuboClient, Pinner, Serving};
use ai_store::Store;
use bytes::Bytes;
use http_body_util::Full;
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response};
use hyper_util::rt::TokioIo;
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tokio::sync::Semaphore;

const OWNER: &str = "owner-token-for-registry-tests";

fn temp_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ai-api-registry-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Bytes that differ from one test file to the next.
fn data(seed: u8, len: usize) -> Vec<u8> {
    (0..len).map(|i| (i as u32 * 31 + u32::from(seed)) as u8).collect()
}

/// A CID of a dag-pb root, for a file of more than one block: the test
/// gateways serve it by this name, and the manifest pins its SHA-256.
const BIG_CID: &str = "bafybeigiyp3ywgu7r4d7hhh6wz6a3y2vhi33djfbvmlvw2cgdu2rordkte";

/// A registry of two models: `chat`, a llama.cpp model of one weights file
/// and a license, and `picture`, a stable-diffusion.cpp model whose
/// weights are 1.2 MiB, under [`BIG_CID`].
struct Fixture {
    /// Every block a gateway or Kubo serves, by CID.
    blocks: HashMap<String, Vec<u8>>,
    index_cid: String,
    index_bytes: Vec<u8>,
    files: HashMap<String, Vec<u8>>,
}

fn file(path: &str, role: &str, bytes: &[u8], cid: &str) -> ManifestFile {
    ManifestFile {
        path: path.into(),
        role: role.into(),
        bytes: bytes.len() as u64,
        sha256: sha256_hex(bytes),
        cid: cid.into(),
        git_sha1: None,
        source: None,
    }
}

fn manifest(name: &str, engine: &str, outputs: &[&str], files: Vec<ManifestFile>, roles: &[(&str, &str)]) -> Manifest {
    Manifest {
        schema: MANIFEST_SCHEMA.into(),
        name: name.into(),
        publisher: None,
        family: None,
        version: None,
        release_date: None,
        architecture: None,
        parameters: None,
        context_length: None,
        languages: vec![],
        inputs: vec!["text".into()],
        outputs: outputs.iter().map(|o| o.to_string()).collect(),
        engines: vec![engine.into()],
        format: "GGUF".into(),
        quantization: None,
        files,
        conversion: None,
        license: License {
            spdx: Some("MIT".into()),
            name: None,
            class: "permissive".into(),
            url: None,
            text_sha256: None,
            text_cid: None,
            conditions: Conditions {
                bits: 1,
                limits: vec![],
                territories: None,
                display: None,
                notify: None,
                use_restrictions_sha256: None,
                applies_to: APPLIES_TO.into(),
                summary: "Every copy carries the license and the model's notices.".into(),
            },
        },
        runtime: Runtime {
            engines: vec![RuntimeEngine {
                engine: engine.into(),
                min_version: None,
                args: vec![],
                file_roles: roles.iter().map(|(p, r)| (p.to_string(), r.to_string())).collect::<BTreeMap<_, _>>(),
            }],
            requires_model_code: false,
        },
    }
}

impl Fixture {
    fn new() -> Fixture {
        Fixture::with(None)
    }

    /// The registry with `chat` under a license that excludes `excluded`
    /// from `applies_to`, as Tencent Hunyuan's does.
    fn restricted(excluded: &[&str], applies_to: &[&str]) -> Fixture {
        Fixture::with(Some(Territories {
            excluded: excluded.iter().map(|s| s.to_string()).collect(),
            applies_to: applies_to.iter().map(|s| s.to_string()).collect(),
        }))
    }

    fn with(territories: Option<Territories>) -> Fixture {
        let mut blocks = HashMap::new();
        let mut files = HashMap::new();
        let mut put = |name: &str, bytes: Vec<u8>, cid: Option<&str>| -> String {
            let cid = cid.map_or_else(|| raw_cid(&bytes), str::to_string);
            files.insert(name.to_string(), bytes.clone());
            blocks.insert(cid.clone(), bytes);
            cid
        };
        let weights = data(1, 300_000);
        let license = b"MIT License, for a test.".to_vec();
        let big = data(2, 1_250_000);
        let c1 = put("chat.gguf", weights.clone(), None);
        let c2 = put("LICENSE", license.clone(), None);
        let c3 = put("picture.safetensors", big.clone(), Some(BIG_CID));
        let mut chat = manifest(
            "Chat",
            "llama.cpp",
            &["text"],
            vec![file("chat.gguf", "weights", &weights, &c1), file("LICENSE", "license", &license, &c2)],
            &[("chat.gguf", "model")],
        );
        if let Some(t) = territories {
            chat.license.class = "conditional".into();
            chat.license.conditions.bits |= TERRITORIES_BIT;
            chat.license.conditions.territories = Some(t);
        }
        let picture = manifest(
            "Picture",
            "stable-diffusion.cpp",
            &["image"],
            vec![file("picture.safetensors", "weights", &big, &c3)],
            &[("picture.safetensors", "model")],
        );
        let mut entries = Vec::new();
        for (name, m) in [("chat", &chat), ("picture", &picture)] {
            let bytes = m.to_bytes().unwrap();
            let cid = raw_cid(&bytes);
            entries.push(IndexEntry {
                name: name.into(),
                kind: "model".into(),
                files_cid: BIG_CID.into(),
                cid_profile: 2,
                manifest_cid: cid.clone(),
                manifest_sha256: sha256_hex(&bytes),
                inputs: m.inputs.clone(),
                outputs: m.outputs.clone(),
                engines: m.engines.clone(),
                license_class: m.license.class.clone(),
                conditions: m.license.conditions.bits,
                total_bytes: m.total_bytes(),
            });
            blocks.insert(cid, bytes);
        }
        let index_bytes = Index { schema: INDEX_SCHEMA.into(), models: entries }.to_bytes().unwrap();
        let index_cid = raw_cid(&index_bytes);
        blocks.insert(index_cid.clone(), index_bytes.clone());
        Fixture { blocks, index_cid, index_bytes, files }
    }

    fn cid_of(&self, file: &str) -> String {
        let bytes = &self.files[file];
        self.blocks.iter().find(|(_, b)| *b == bytes).map(|(c, _)| c.clone()).unwrap()
    }
}

// An IPFS HTTP gateway: `GET /ipfs/<cid>`, with ranges.

#[derive(Default)]
struct GatewayState {
    blocks: HashMap<String, Vec<u8>>,
    /// Each request's path.
    seen: Vec<String>,
}

async fn serve<F>(answer: F) -> SocketAddr
where
    F: Fn(Request<Incoming>) -> Response<Full<Bytes>> + Send + Sync + 'static,
{
    serve_on(TcpListener::bind("127.0.0.1:0").await.unwrap(), answer)
}

fn serve_on<F>(listener: TcpListener, answer: F) -> SocketAddr
where
    F: Fn(Request<Incoming>) -> Response<Full<Bytes>> + Send + Sync + 'static,
{
    let addr = listener.local_addr().unwrap();
    let answer = Arc::new(answer);
    tokio::spawn(async move {
        loop {
            let Ok((s, _)) = listener.accept().await else { return };
            let a = answer.clone();
            tokio::spawn(async move {
                let svc = service_fn(move |req| {
                    let a = a.clone();
                    async move { Ok::<_, Infallible>(a(req)) }
                });
                let _ = http1::Builder::new().serve_connection(TokioIo::new(s), svc).await;
            });
        }
    });
    addr
}

fn status(code: u16, body: impl Into<Bytes>) -> Response<Full<Bytes>> {
    let mut r = Response::new(Full::new(body.into()));
    *r.status_mut() = hyper::StatusCode::from_u16(code).unwrap();
    r
}

async fn gateway(state: Arc<Mutex<GatewayState>>) -> String {
    let addr = serve(move |req| {
        let path = req.uri().path().to_string();
        let mut s = state.lock().unwrap();
        s.seen.push(path.clone());
        let Some(body) = path.strip_prefix("/ipfs/").and_then(|cid| s.blocks.get(cid)).cloned() else {
            return status(404, "not found");
        };
        let range = req.headers().get("range").and_then(|v| v.to_str().ok()).and_then(|r| r.strip_prefix("bytes="));
        match range.and_then(|r| r.split_once('-')) {
            Some((a, b)) => {
                let a: usize = a.parse().unwrap();
                let b: usize = b.parse::<usize>().map_or(body.len(), |b| b + 1).min(body.len());
                let mut r = status(206, body[a..b].to_vec());
                let cr = format!("bytes {a}-{}/{}", b - 1, body.len());
                r.headers_mut().insert("content-range", cr.parse().unwrap());
                r
            }
            None => status(200, body),
        }
    })
    .await;
    format!("http://{addr}")
}

// A Kubo RPC API: each CID one block, read whole by `cat`.

#[derive(Default)]
struct KuboState {
    blocks: HashMap<String, Vec<u8>>,
    pins: BTreeSet<String>,
    seen: Vec<String>,
    /// The next `cat` of this CID sends only this many bytes.
    cut_cat: Option<(String, usize)>,
    /// How many `swarm/connect` calls fail before one gets through.
    refuse_connects: usize,
    /// Until then every call fails, as before Kubo's API is up.
    starting: Option<std::time::Instant>,
    /// The CID `add` gives bytes of this SHA-256, in place of their raw
    /// block's.
    add_cids: HashMap<String, String>,
    /// Each `add`, in order.
    adds: Vec<Add>,
    /// While set, each call of this command waits for a permit before
    /// Kubo answers it.
    gate: Option<(&'static str, Arc<Semaphore>)>,
    /// How many calls reached the gate.
    held: usize,
}

/// One `add`: its query, the CID it answered, and the path its
/// `Abspath-Encoded` header named.
#[derive(Clone, Debug)]
struct Add {
    query: String,
    cid: String,
    abspath: Option<String>,
}

impl Add {
    fn has(&self, pair: &str) -> bool {
        self.query.split('&').any(|p| p == pair)
    }
}

/// `%XX` escapes undone.
fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let (mut out, mut i) = (Vec::new(), 0);
    while i < b.len() {
        match (b[i], s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok())) {
            (b'%', Some(x)) => {
                out.push(x);
                i += 3;
            }
            (c, _) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8(out).unwrap()
}

/// Kubo's RPC API reads request bodies, so it is served apart from the
/// gateway's stand-in, which answers from the request's head alone.
async fn kubo(state: Arc<Mutex<KuboState>>) -> SocketAddr {
    use http_body_util::BodyExt;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((s, _)) = listener.accept().await else { return };
            let st = state.clone();
            tokio::spawn(async move {
                let svc = service_fn(move |req: Request<Incoming>| {
                    let st = st.clone();
                    async move {
                        let path = req.uri().path().trim_start_matches("/api/v0/").to_string();
                        let raw = req.uri().query().unwrap_or("").to_string();
                        let body = req.into_body().collect().await.map(|b| b.to_bytes()).unwrap_or_default();
                        // A held call waits here until the test lets it through.
                        let gate = st.lock().unwrap().gate.clone().filter(|(cmd, _)| *cmd == path).map(|(_, g)| g);
                        if let Some(gate) = gate {
                            st.lock().unwrap().held += 1;
                            drop(gate.acquire().await.unwrap());
                        }
                        Ok::<_, Infallible>(kubo_answer(&st, &path, &raw, &body))
                    }
                });
                let _ = http1::Builder::new().serve_connection(TokioIo::new(s), svc).await;
            });
        }
    });
    addr
}

fn kubo_answer(state: &Mutex<KuboState>, path: &str, raw: &str, body: &[u8]) -> Response<Full<Bytes>> {
    let q: HashMap<String, String> =
        raw.split('&').filter_map(|kv| kv.split_once('=')).map(|(k, v)| (k.to_string(), unescape(v))).collect();
    let arg = q.get("arg").cloned().unwrap_or_default();
    let mut s = state.lock().unwrap();
    s.seen.push(format!("{path}?{raw}"));
    let ok = |v: Value| status(200, v.to_string());
    let fail = |msg: &str| status(500, json!({"Message": msg, "Code": 0}).to_string());
    if s.starting.is_some_and(|t| std::time::Instant::now() < t) {
        return status(503, "starting");
    }
    match path {
        "add" => {
            let Some(start) = body.windows(4).position(|w| w == b"\r\n\r\n").map(|p| p + 4) else {
                return fail("no file in the request");
            };
            let end = body.windows(4).rposition(|w| w == b"\r\n--").unwrap_or(body.len());
            let head = String::from_utf8_lossy(&body[..start]).into_owned();
            let data = body[start..end].to_vec();
            let cid = s.add_cids.get(&sha256_hex(&data)).cloned().unwrap_or_else(|| raw_cid(&data));
            let abspath = head.lines().find_map(|l| l.strip_prefix("Abspath-Encoded: ")).map(unescape);
            s.adds.push(Add { query: raw.to_string(), cid: cid.clone(), abspath });
            if q.get("only-hash").map(String::as_str) != Some("true") {
                s.blocks.insert(cid.clone(), data.clone());
            }
            ok(json!({"Name": "file", "Hash": cid, "Size": data.len().to_string()}))
        }
        "id" => ok(json!({
            "ID": "12D3KooWFakeKuboForRegistryTests",
            "Addresses": ["/ip4/198.51.100.8/tcp/4001/p2p/12D3KooWFakeKuboForRegistryTests"],
        })),
        "version" => ok(json!({"Version": "0.43.1"})),
        "swarm/peers" => ok(json!({"Peers": [{"Addr": "/ip4/198.51.100.9/tcp/4001", "Peer": "12D3KooWOther"}]})),
        "bitswap/stat" => ok(json!({"BlocksSent": 5, "DataSent": 5000, "DataReceived": 300})),
        "stats/bw" => ok(json!({"TotalIn": 9000, "TotalOut": 12000, "RateIn": 0.0, "RateOut": 0.0})),
        "repo/gc" => {
            // Every block no pin names goes; each CID is one block here.
            let gone: Vec<String> = s.blocks.keys().filter(|c| !s.pins.contains(*c)).cloned().collect();
            for c in &gone {
                s.blocks.remove(c);
            }
            let lines: String = gone.iter().map(|c| format!("{}\n", json!({"Key": {"/": c}}))).collect();
            status(200, lines)
        }
        "swarm/connect" if s.refuse_connects > 0 => {
            s.refuse_connects -= 1;
            fail("failure: dial backoff")
        }
        "swarm/connect" => ok(json!({"Strings": [format!("connect {arg} success")]})),
        "cat" => match s.blocks.get(&arg).cloned() {
            Some(b) => {
                let from = q.get("offset").map_or(0, |o| o.parse::<usize>().unwrap());
                let mut to = b.len();
                if s.cut_cat.as_ref().is_some_and(|(cid, _)| *cid == arg) {
                    to = s.cut_cat.take().unwrap().1;
                }
                status(200, b[from..to].to_vec())
            }
            None => fail("block was not found locally (offline): ipld: could not find"),
        },
        "block/stat" => match s.blocks.get(&arg) {
            Some(b) => ok(json!({"Key": arg, "Size": b.len()})),
            None => fail("block was not found locally (offline): ipld: could not find"),
        },
        "block/get" => match s.blocks.get(&arg) {
            Some(b) => status(200, b.clone()),
            None => fail("block was not found locally (offline): ipld: could not find"),
        },
        "pin/add" => {
            s.pins.insert(arg.clone());
            ok(json!({"Pins": [arg]}))
        }
        "pin/rm" if s.pins.remove(&arg) => ok(json!({"Pins": [arg]})),
        "pin/rm" => fail("not pinned or pinned indirectly"),
        "pin/ls" if arg.is_empty() => {
            let keys: serde_json::Map<String, Value> =
                s.pins.iter().map(|c| (c.clone(), json!({"Type": "recursive"}))).collect();
            ok(json!({"Keys": keys}))
        }
        "pin/ls" if s.pins.contains(&arg) => ok(json!({"Keys": {arg: {"Type": "recursive"}}})),
        "pin/ls" => fail(&format!("path '{arg}' is not pinned")),
        "dag/stat" => {
            let n = s.blocks.get(&arg).map_or(0, Vec::len);
            ok(json!({"TotalSize": n, "UniqueBlocks": 1}))
        }
        _ => fail("unknown command"),
    }
}

fn ipfs_offer(addr: SocketAddr, limit: u64) -> Arc<IpfsOffer> {
    ipfs_offer_with(addr, limit, false)
}

fn ipfs_offer_with(addr: SocketAddr, limit: u64, filestore: bool) -> Arc<IpfsOffer> {
    let client = KuboClient::new(addr);
    let pinner = Pinner::open(client.clone(), limit, None).unwrap();
    let serving = Serving { gateway: "127.0.0.1:45080".parse().unwrap(), local_content_only: true };
    Arc::new(IpfsOffer { client, pinner, serving, announce: false, peer: None, filestore })
}

/// Records each serve switch and answers yes, or, for a model bigger than
/// `budget` that the ask doesn't force, that it doesn't fit.
#[derive(Default)]
struct Switch {
    calls: Mutex<Vec<(String, bool)>>,
    asks: Mutex<Vec<ServeAsk>>,
    budget: Option<u64>,
}

impl ServeSwitch for Switch {
    fn serve(&self, name: &str, ask: ServeAsk) -> ServeFuture<'_> {
        self.asks.lock().unwrap().push(ask);
        if let Some(budget) = self.budget.filter(|&b| ask.on && !ask.force && ask.bytes > b) {
            let why = format!("it needs about {} bytes, and this Mac gives models about {budget}", ask.bytes);
            return Box::pin(async move { Err(ServeRefused::DoesNotFit(why)) });
        }
        self.calls.lock().unwrap().push((name.to_string(), ask.on));
        Box::pin(async { Ok(()) })
    }
}

struct Env {
    api: String,
    client: reqwest::Client,
    offers: Arc<Offers>,
    registry: Arc<Registry>,
    state: Arc<ApiState>,
    dir: PathBuf,
    _running: Running,
}

async fn setup(tag: &str, index: IndexRef, gateways: Vec<String>) -> Env {
    setup_in(tag, index, gateways, &[]).await
}

/// [`setup`] for a computer whose config states `territory`.
async fn setup_in(tag: &str, index: IndexRef, gateways: Vec<String>, territory: &[&str]) -> Env {
    let dir = temp_dir(tag);
    let fetcher = Fetcher::new(dir.join("registry"), 0).unwrap().with_retry(2, Duration::from_millis(10));
    let settings = RegistrySettings {
        index,
        gateways,
        peers: vec!["/ip4/203.0.113.7/tcp/4001/p2p/12D3KooWFakeOrigin".into()],
        territory: territory.iter().map(|s| s.to_string()).collect(),
    };
    let registry = Arc::new(Registry::new(settings, Arc::new(fetcher), Arc::new(Semaphore::new(2))).unwrap());
    let offers = Offers::new();
    offers.set_registry(Some(registry.clone()));
    let engines = Engines::new(SupervisorOptions::default()).unwrap();
    let store = Arc::new(Store::open_in_memory().unwrap());
    let state =
        ApiState::with_offers(engines, store, OWNER.into(), Mode::Local, offers.clone(), Some(dir.clone())).unwrap();
    let running = serve_local(state.clone(), 0).await.unwrap();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    Env { api: format!("http://127.0.0.1:{}", running.port), client, offers, registry, state, dir, _running: running }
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

    /// Starts a fetch and waits until it ends; returns the model as the
    /// API then shows it.
    async fn fetch(&self, name: &str) -> Value {
        let (code, v) = self.post(&format!("/ai/v1/registry/{name}/fetch"), json!({})).await;
        assert_eq!(code, 202, "{v}");
        for _ in 0..500 {
            let (_, v) = self.get(&format!("/ai/v1/registry/{name}")).await;
            if v["fetch"]["state"] != "fetching" {
                return v;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("the fetch of {name} did not end");
    }

    /// Waits until the files of `name` that a fetch left are no longer
    /// being added to Kubo; returns the model as the API then shows it.
    async fn added(&self, name: &str) -> Value {
        for _ in 0..500 {
            let (_, v) = self.get(&format!("/ai/v1/registry/{name}")).await;
            if v["fetch"]["detail"] != ADDING_TO_KUBO {
                return v;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("the files of {name} were still being added to Kubo");
    }

    /// The pins taken for the IPFS offer: each CID and who asked.
    fn pins(&self) -> Vec<(String, String)> {
        let list = self.offers.ipfs().unwrap().pinner.list();
        let mut pins: Vec<(String, String)> =
            list.records().iter().map(|p| (p.cid.to_string(), p.requested_by.clone())).collect();
        pins.sort();
        pins
    }

    /// The absolute path of a registry model's file, as Kubo is given it.
    fn path(&self, model: &str, name: &str) -> String {
        std::path::absolute(self.dir.join("registry").join(model).join(name)).unwrap().to_string_lossy().into_owned()
    }

    fn file(&self, model: &str, name: &str) -> Option<Vec<u8>> {
        std::fs::read(self.dir.join("registry").join(model).join(name)).ok()
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn gateway_with(f: &Fixture) -> Arc<Mutex<GatewayState>> {
    Arc::new(Mutex::new(GatewayState { blocks: f.blocks.clone(), seen: vec![] }))
}

#[tokio::test]
async fn the_registry_lists_its_models_by_kind_output_and_served() {
    let f = Fixture::new();
    let gw = gateway(gateway_with(&f)).await;
    let env = setup("list", IndexRef::Cid(f.index_cid.clone()), vec![gw]).await;
    let (code, v) = env.get("/ai/v1/registry").await;
    assert_eq!(code, 200, "{v}");
    assert_eq!(v["index"], f.index_cid);
    let names: Vec<&str> = v["data"].as_array().unwrap().iter().map(|m| m["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["chat", "picture"]);
    let chat = &v["data"][0];
    assert_eq!(chat["outputs"], json!(["text"]));
    assert_eq!(chat["licenseClass"], "permissive");
    assert_eq!(chat["totalBytes"], 300_000 + 24);
    assert_eq!(
        (chat["served"].clone(), chat["onDisk"].clone(), chat["fetch"].clone()),
        (json!(false), json!(false), Value::Null)
    );

    let (_, v) = env.get("/ai/v1/registry?output=image").await;
    assert_eq!(v["data"].as_array().unwrap().len(), 1);
    assert_eq!(v["data"][0]["name"], "picture");
    let (_, v) = env.get("/ai/v1/registry?kind=model&served=true").await;
    assert!(v["data"].as_array().unwrap().is_empty());
    let (_, v) = env.get("/ai/v1/registry?served=false").await;
    assert_eq!(v["data"].as_array().unwrap().len(), 2);
    for bad in ["kind=checkpoint", "output=smell", "served=maybe"] {
        let (code, v) = env.get(&format!("/ai/v1/registry?{bad}")).await;
        assert_eq!(code, 400, "{bad}: {v}");
    }
    let (code, v) = env.get("/ai/v1/registry/nonesuch").await;
    assert_eq!((code, v["error"]["code"].as_str()), (404, Some("model_not_found")));
    let (_, v) = env.get("/ai/v1/registry/chat").await;
    assert_eq!(v["title"], "Chat");
    assert_eq!(v["license"], "MIT");
    assert_eq!(v["files"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn a_model_fetches_through_a_gateway_and_each_file_is_checked() {
    let f = Fixture::new();
    let state = gateway_with(&f);
    // The first gateway has nothing; the second has every block.
    let empty = gateway(Arc::new(Mutex::new(GatewayState::default()))).await;
    let gw = gateway(state.clone()).await;
    let env = setup("gateway", IndexRef::Cid(f.index_cid.clone()), vec![empty, gw]).await;
    let v = env.fetch("chat").await;
    assert_eq!(v["fetch"]["state"], "fetched", "{v}");
    assert_eq!(v["fetch"]["via"], "gateway");
    assert_eq!(v["fetch"]["pinned"], false);
    assert_eq!(v["fetch"]["doneBytes"], v["totalBytes"]);
    assert_eq!(v["onDisk"], true);
    assert_eq!(env.file("chat", "chat.gguf").unwrap(), f.files["chat.gguf"]);
    assert_eq!(env.file("chat", "LICENSE").unwrap(), f.files["LICENSE"]);
    // The list sees it on disk, after a restart too: the markers say so.
    let (_, list) = env.get("/ai/v1/registry").await;
    assert_eq!(list["data"][0]["onDisk"], true);

    // The large file, more than one block, comes by its dag-pb CID and is
    // checked whole.
    let v = env.fetch("picture").await;
    assert_eq!(v["fetch"]["state"], "fetched", "{v}");
    assert_eq!(env.file("picture", "picture.safetensors").unwrap(), f.files["picture.safetensors"]);
    let seen = state.lock().unwrap().seen.clone();
    assert!(seen.contains(&format!("/ipfs/{BIG_CID}")), "{seen:?}");
}

#[tokio::test]
async fn a_file_whose_bytes_differ_from_the_manifest_is_refused() {
    let f = Fixture::new();
    let state = gateway_with(&f);
    {
        // The gateway serves other bytes, of the same size, for the large
        // file, and a longer body for the weights of `chat`.
        let mut s = state.lock().unwrap();
        let mut wrong = f.files["picture.safetensors"].clone();
        wrong[12_345] ^= 1;
        s.blocks.insert(BIG_CID.into(), wrong);
        let mut long = f.files["chat.gguf"].clone();
        long.push(0);
        s.blocks.insert(f.cid_of("chat.gguf"), long);
    }
    let gw = gateway(state).await;
    let env = setup("mismatch", IndexRef::Cid(f.index_cid.clone()), vec![gw]).await;
    let v = env.fetch("picture").await;
    assert_eq!(v["fetch"]["state"], "failed", "{v}");
    let why = v["fetch"]["detail"].as_str().unwrap();
    assert!(why.contains("picture.safetensors does not match its pin") && why.contains("SHA-256"), "{why}");
    assert_eq!(env.file("picture", "picture.safetensors"), None);
    assert!(!env.dir.join("registry/picture/picture.safetensors.part").exists());
    assert_eq!(v["onDisk"], false);

    let v = env.fetch("chat").await;
    assert_eq!(v["fetch"]["state"], "failed", "{v}");
    let why = v["fetch"]["detail"].as_str().unwrap();
    assert!(why.contains("chat.gguf does not match its pin") && why.contains("300001"), "{why}");
    assert_eq!(env.file("chat", "chat.gguf"), None);
}

#[tokio::test]
async fn the_index_and_manifests_must_hash_to_their_cids() {
    let f = Fixture::new();
    // One gateway lies about the index; the next one is honest.
    let liar = gateway_with(&f);
    {
        let mut s = liar.lock().unwrap();
        let mut index = f.index_bytes.clone();
        let at = index.len() - 5;
        index[at] = b'7';
        s.blocks.insert(f.index_cid.clone(), index);
    }
    let lying = gateway(liar).await;
    let env = setup("lies", IndexRef::Cid(f.index_cid.clone()), vec![lying.clone()]).await;
    let (code, v) = env.get("/ai/v1/registry").await;
    assert_eq!((code, v["error"]["code"].as_str()), (502, Some("registry_error")), "{v}");
    assert!(v["error"]["message"].as_str().unwrap().contains("do not hash to"), "{v}");
    drop(env);

    let honest = gateway(gateway_with(&f)).await;
    let env = setup("lies-then-truth", IndexRef::Cid(f.index_cid.clone()), vec![lying, honest]).await;
    let (code, v) = env.get("/ai/v1/registry").await;
    assert_eq!(code, 200, "{v}");

    // An index from a file is taken as it is; its manifests still hash to
    // their CIDs or are refused.
    let path = env.dir.join("index.json");
    std::fs::write(&path, &f.index_bytes).unwrap();
    let mut bad = gateway_with(&f).lock().unwrap().blocks.clone();
    let chat_manifest =
        f.blocks.keys().find(|c| f.blocks[*c].starts_with(b"{\"engines\":[\"llama.cpp\"]")).unwrap().clone();
    bad.get_mut(&chat_manifest).unwrap()[3] ^= 1;
    let gw = gateway(Arc::new(Mutex::new(GatewayState { blocks: bad, seen: vec![] }))).await;
    let env2 = setup("file-index", IndexRef::File(path), vec![gw]).await;
    let (code, v) = env2.get("/ai/v1/registry").await;
    assert_eq!(code, 200, "{v}");
    let (code, v) = env2.get("/ai/v1/registry/chat").await;
    assert_eq!((code, v["error"]["code"].as_str()), (502, Some("registry_error")), "{v}");
}

/// The service keeps each manifest it read by its CID. An index read
/// again, from a file the config names, can name that manifest with
/// another size or license; the kept manifest must agree with the entry
/// that names it now, or it is refused as a manifest read afresh would be.
#[tokio::test]
async fn a_kept_manifest_must_agree_with_the_entry_that_names_it_now() {
    let f = Fixture::new();
    let gw = gateway(gateway_with(&f)).await;
    let dir = temp_dir("kept-manifest-index");
    let path = dir.join("index.json");
    std::fs::write(&path, &f.index_bytes).unwrap();
    let env = setup("kept-manifest", IndexRef::File(path.clone()), vec![gw]).await;
    let (code, v) = env.get("/ai/v1/registry/chat").await;
    assert_eq!(code, 200, "{v}");
    let entry = entry_of(&env, "chat").await;
    assert!(env.registry.cached_manifest(&entry).is_some());

    let mut index: Index = serde_json::from_slice(&f.index_bytes).unwrap();
    index.models.iter_mut().find(|e| e.name == "chat").unwrap().total_bytes += 1;
    std::fs::write(&path, index.to_bytes().unwrap()).unwrap();
    let (code, v) = env.get("/ai/v1/registry/chat").await;
    assert_eq!((code, v["error"]["code"].as_str()), (502, Some("registry_error")), "{v}");
    assert!(v["error"]["message"].as_str().unwrap().contains("total size"), "{v}");
    let changed = entry_of(&env, "chat").await;
    assert!(env.registry.cached_manifest(&changed).is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn through_kubo_a_fetch_resumes_and_pins_each_file() {
    let f = Fixture::new();
    let k = Arc::new(Mutex::new(KuboState { blocks: f.blocks.clone(), ..KuboState::default() }));
    let addr = kubo(k.clone()).await;
    // No gateway: the index, the manifests and the files all come from Kubo.
    let env = setup("kubo", IndexRef::Cid(f.index_cid.clone()), vec![]).await;
    env.offers.set_ipfs(Some(ipfs_offer(addr, 10_000_000)));
    let (code, _) = env.get("/ai/v1/registry").await;
    assert_eq!(code, 200);
    // The weights' first stream breaks off after 100,000 bytes.
    let weights = f.cid_of("chat.gguf");
    k.lock().unwrap().cut_cat = Some((weights.clone(), 100_000));
    let v = env.fetch("chat").await;
    assert_eq!(v["fetch"]["state"], "fetched", "{v}");
    assert_eq!(v["fetch"]["via"], "kubo");
    assert_eq!(v["fetch"]["pinned"], true, "{v}");
    assert_eq!(env.file("chat", "chat.gguf").unwrap(), f.files["chat.gguf"]);
    let seen = k.lock().unwrap().seen.clone();
    let cats: Vec<&String> = seen.iter().filter(|s| s.starts_with("cat?") && s.contains(&weights)).collect();
    assert_eq!(cats.len(), 2, "{seen:?}");
    assert!(cats[1].contains("offset=100000"), "{cats:?}");
    assert!(seen.iter().any(|s| s.starts_with("swarm/connect?")), "the peer is dialed: {seen:?}");
    // Each file is pinned for the model, within the storage limit, and so
    // are its manifest and the index, for peers with no gateway.
    let pins = env.offers.ipfs().unwrap().pinner.list();
    let mut pinned: Vec<(String, String)> =
        pins.records().iter().map(|p| (p.cid.to_string(), p.requested_by.clone())).collect();
    pinned.sort();
    let manifest = entry_of(&env, "chat").await.manifest_cid;
    let mut want = vec![
        (weights, "model chat".to_string()),
        (f.cid_of("LICENSE"), "model chat".to_string()),
        (manifest, "model chat".to_string()),
        (f.index_cid.clone(), "registry index".to_string()),
    ];
    want.sort();
    assert_eq!(pinned, want);
    assert!(k.lock().unwrap().adds.is_empty(), "a file that came through Kubo is in it already");
}

#[tokio::test]
async fn a_fetch_that_starts_before_kubo_answers_waits_for_it_and_dials_the_peers() {
    // The IPFS offer hands out Kubo's client while Kubo starts, so a model
    // served at the service's start reaches Kubo before its API listens.
    // Here every call fails for the first 1.5 seconds.
    let f = Fixture::new();
    let starting = Some(std::time::Instant::now() + Duration::from_millis(1500));
    let k = Arc::new(Mutex::new(KuboState { blocks: f.blocks.clone(), starting, ..KuboState::default() }));
    let addr = kubo(k.clone()).await;
    let env = setup("kubo-late", IndexRef::Cid(f.index_cid.clone()), vec![]).await;
    env.offers.set_ipfs(Some(ipfs_offer(addr, 10_000_000)));
    let v = env.fetch("chat").await;
    assert_eq!(v["fetch"]["state"], "fetched", "{v}");
    assert_eq!((v["fetch"]["via"].as_str(), v["fetch"]["pinned"].as_bool()), (Some("kubo"), Some(true)), "{v}");
    let seen = k.lock().unwrap().seen.clone();
    let dial = seen.iter().position(|s| s.starts_with("swarm/connect?")).expect("the peer is dialed");
    let cat = seen.iter().position(|s| s.starts_with("cat?")).unwrap();
    assert!(dial < cat, "the peer is dialed before the first read: {seen:?}");
}

#[tokio::test]
async fn kubo_dials_the_peers_again_before_each_file() {
    // The first dial fails, as when the peer is busy; the file's own dial
    // gets through before its bytes are read.
    let f = Fixture::new();
    let k = Arc::new(Mutex::new(KuboState { blocks: f.blocks.clone(), refuse_connects: 1, ..KuboState::default() }));
    let addr = kubo(k.clone()).await;
    let env = setup("kubo-redial", IndexRef::Cid(f.index_cid.clone()), vec![]).await;
    env.offers.set_ipfs(Some(ipfs_offer(addr, 10_000_000)));
    let v = env.fetch("chat").await;
    assert_eq!(v["fetch"]["state"], "fetched", "{v}");
    let seen = k.lock().unwrap().seen.clone();
    let weights = f.cid_of("chat.gguf");
    let first_cat = seen.iter().position(|s| s.starts_with("cat?") && s.contains(&weights)).unwrap();
    let dials = seen[..first_cat].iter().filter(|s| s.starts_with("swarm/connect?")).count();
    assert!(dials >= 2, "a failed dial is tried again before the file: {seen:?}");
}

#[tokio::test]
async fn when_kubo_finds_no_copy_the_gateways_serve_it_at_once() {
    // Kubo answers, but gets none of the model's blocks from its peers.
    // With a gateway to fall back on, the files come from it without a
    // read through Kubo that would stall and be tried again.
    let f = Fixture::new();
    let k = Arc::new(Mutex::new(KuboState::default()));
    let addr = kubo(k.clone()).await;
    let gw = gateway(gateway_with(&f)).await;
    let env = setup("kubo-empty", IndexRef::Cid(f.index_cid.clone()), vec![gw]).await;
    env.offers.set_ipfs(Some(ipfs_offer(addr, 10_000_000)));
    let v = env.fetch("chat").await;
    assert_eq!(v["fetch"]["state"], "fetched", "{v}");
    assert_eq!(v["fetch"]["via"], "gateway", "{v}");
    let seen = k.lock().unwrap().seen.clone();
    let weights = f.cid_of("chat.gguf");
    assert!(seen.iter().any(|s| s.starts_with("block/stat?") && s.contains(&weights)), "{seen:?}");
    assert!(!seen.iter().any(|s| s.starts_with("cat?") && s.contains(&weights)), "no read of the file: {seen:?}");
}

#[tokio::test]
async fn a_file_from_a_gateway_is_added_to_kubo_as_a_copy_unless_the_filestore_is_on() {
    let f = Fixture::new();
    let k = Arc::new(Mutex::new(KuboState::default()));
    let addr = kubo(k.clone()).await;
    let gw = gateway(gateway_with(&f)).await;
    let env = setup("add-copy", IndexRef::Cid(f.index_cid.clone()), vec![gw]).await;
    env.offers.set_ipfs(Some(ipfs_offer(addr, 10_000_000)));
    env.fetch("chat").await;
    let v = env.added("chat").await;
    assert_eq!((v["fetch"]["pinned"].as_bool(), &v["fetch"]["detail"]), (Some(true), &Value::Null), "{v}");
    let adds = k.lock().unwrap().adds.clone();
    let weights = f.cid_of("chat.gguf");
    let mine: Vec<&Add> = adds.iter().filter(|a| a.cid == weights).collect();
    assert_eq!(mine.len(), 2, "{adds:?}");
    assert!(mine[0].has("only-hash=true"), "{:?}", mine[0]);
    let copy = mine[1];
    assert!(!copy.has("nocopy=true") && !copy.has("only-hash=true") && copy.has("pin=false"), "{copy:?}");
    assert_eq!(copy.abspath, None, "a copy names no path");
    assert!(k.lock().unwrap().blocks.contains_key(&weights) && k.lock().unwrap().pins.contains(&weights));
}

#[tokio::test]
async fn with_the_filestore_a_file_from_a_gateway_is_added_to_kubo_by_reference_and_pinned() {
    // Kubo has no copy, so the files come from the gateway; then each one
    // goes into Kubo with the manifest's CID profile, and is pinned.
    let f = Fixture::new();
    let k = Arc::new(Mutex::new(KuboState::default()));
    let addr = kubo(k.clone()).await;
    let gw = gateway(gateway_with(&f)).await;
    let env = setup("add-to-kubo", IndexRef::Cid(f.index_cid.clone()), vec![gw]).await;
    env.offers.set_ipfs(Some(ipfs_offer_with(addr, 10_000_000, true)));
    let v = env.fetch("chat").await;
    assert_eq!((v["fetch"]["state"].as_str(), v["fetch"]["via"].as_str()), (Some("fetched"), Some("gateway")), "{v}");
    let v = env.added("chat").await;
    assert_eq!((v["fetch"]["pinned"].as_bool(), &v["fetch"]["detail"]), (Some(true), &Value::Null), "{v}");
    assert_eq!(v["fetch"]["via"], "gateway", "where the bytes came from");

    let adds = k.lock().unwrap().adds.clone();
    for file in ["chat.gguf", "LICENSE"] {
        let cid = f.cid_of(file);
        let mine: Vec<&Add> = adds.iter().filter(|a| a.cid == cid).collect();
        assert_eq!(mine.len(), 2, "{file}: {adds:?}");
        // First the CID alone, which stores nothing; then by reference.
        let (hash, keep) = (mine[0], mine[1]);
        assert!(hash.has("only-hash=true") && !hash.has("nocopy=true"), "{hash:?}");
        assert!(keep.has("nocopy=true") && !keep.has("only-hash=true"), "{keep:?}");
        for a in [hash, keep] {
            // cidProfile 2: Kubo's defaults, 174 links a node.
            for pair in ["max-file-links=174", "cid-version=1", "raw-leaves=true", "chunker=size-1048576", "pin=false"]
            {
                assert!(a.has(pair), "{pair}: {a:?}");
            }
        }
        assert_eq!(keep.abspath.as_deref(), Some(env.path("chat", file).as_str()), "the file in the model's folder");
        assert_eq!(env.file("chat", file).unwrap(), f.files[file], "the file stays where it is");
    }
    let mut want = vec![(f.cid_of("chat.gguf"), "model chat".into()), (f.cid_of("LICENSE"), "model chat".into())];
    want.sort();
    assert_eq!(env.pins(), want);
    assert!(k.lock().unwrap().pins.contains(&f.cid_of("chat.gguf")));

    // Fetched again, every file is pinned already: nothing more is added.
    let v = env.fetch("chat").await;
    assert_eq!((v["fetch"]["via"].as_str(), v["fetch"]["pinned"].as_bool()), (None, Some(true)), "{v}");
    assert_eq!(k.lock().unwrap().adds.len(), 4);
}

#[tokio::test]
async fn a_file_whose_cid_differs_from_the_manifest_stays_out_of_kubo() {
    let f = Fixture::new();
    let other = raw_cid(b"what another layout would give");
    let k = Arc::new(Mutex::new(KuboState::default()));
    k.lock().unwrap().add_cids.insert(sha256_hex(&f.files["chat.gguf"]), other.clone());
    let addr = kubo(k.clone()).await;
    let gw = gateway(gateway_with(&f)).await;
    let env = setup("add-mismatch", IndexRef::Cid(f.index_cid.clone()), vec![gw]).await;
    env.offers.set_ipfs(Some(ipfs_offer(addr, 10_000_000)));
    env.fetch("chat").await;
    let v = env.added("chat").await;
    assert_eq!(v["fetch"]["pinned"], false, "{v}");
    let why = v["fetch"]["detail"].as_str().unwrap();
    assert!(why.contains("chat.gguf stays out of Kubo") && why.contains(&other), "{why}");
    let s = k.lock().unwrap();
    let weights: Vec<&Add> = s.adds.iter().filter(|a| a.cid == other).collect();
    assert_eq!(weights.len(), 1, "only the hash, never the file: {:?}", s.adds);
    assert!(weights[0].has("only-hash=true"));
    assert!(!s.blocks.contains_key(&other) && !s.pins.contains(&other), "Kubo holds none of it");
    drop(s);
    // The license's CID matches, so it is in Kubo.
    assert_eq!(env.pins(), [(f.cid_of("LICENSE"), "model chat".to_string())]);
    assert_eq!(env.file("chat", "chat.gguf").unwrap(), f.files["chat.gguf"], "still served from disk");
}

#[tokio::test]
async fn past_the_storage_limit_the_gateways_serve_it_and_none_of_it_is_added() {
    let f = Fixture::new();
    let k = Arc::new(Mutex::new(KuboState { blocks: f.blocks.clone(), ..KuboState::default() }));
    let addr = kubo(k.clone()).await;
    let gw = gateway(gateway_with(&f)).await;
    let env = setup("limit", IndexRef::Cid(f.index_cid.clone()), vec![gw]).await;
    env.offers.set_ipfs(Some(ipfs_offer(addr, 1000)));
    let v = env.fetch("chat").await;
    assert_eq!(v["fetch"]["state"], "fetched", "{v}");
    assert_eq!(v["fetch"]["via"], "gateway");
    let weights = f.cid_of("chat.gguf");
    let read = |s: &String| s.starts_with("cat?") && s.contains(&weights);
    assert!(!k.lock().unwrap().seen.iter().any(read), "no read of the weights through Kubo");
    // The weights, 300,000 bytes, don't fit in 1,000. The license would,
    // but a model goes into IPFS whole or not at all.
    let v = env.added("chat").await;
    assert_eq!(v["fetch"]["pinned"], false, "{v}");
    let why = v["fetch"]["detail"].as_str().unwrap();
    assert!(why.contains("its files are not in IPFS") && why.contains("more than the 1000 bytes left"), "{why}");
    assert!(k.lock().unwrap().adds.is_empty(), "nothing is sent to Kubo: {:?}", k.lock().unwrap().adds);
    assert!(env.pins().is_empty());
    assert_eq!(env.offers.ipfs().unwrap().pinner.free_bytes(), 1000);
    assert_eq!(env.registry.sharing_notes().get("chat").map(String::as_str), Some(why), "the IPFS section says why");
    // With no gateway to fall back on, the limit is the answer.
    let env2 = setup("limit-alone", IndexRef::Cid(f.index_cid.clone()), vec![]).await;
    env2.offers.set_ipfs(Some(ipfs_offer(addr, 1000)));
    let v = env2.fetch("chat").await;
    assert_eq!(v["fetch"]["state"], "failed", "{v}");
    assert!(v["fetch"]["detail"].as_str().unwrap().contains("raise the IPFS storage limit"), "{v}");
}

/// The index entry of `name`, which a fetch has read.
async fn entry_of(env: &Env, name: &str) -> IndexEntry {
    env.registry.index(None).await.unwrap().get(name).cloned().unwrap()
}

#[tokio::test]
async fn a_model_whose_license_excludes_this_territory_stays_out_of_kubo_and_off_the_network() {
    // Kubo holds every block, so it would be the first choice. The license
    // excludes the EU, and the config says this computer is in DE.
    let f = Fixture::restricted(&["EU", "GB", "KR"], &["serve", "pin"]);
    let k = Arc::new(Mutex::new(KuboState { blocks: f.blocks.clone(), ..KuboState::default() }));
    let addr = kubo(k.clone()).await;
    let gw = gateway(gateway_with(&f)).await;
    let env = setup_in("territory-out", IndexRef::Cid(f.index_cid.clone()), vec![gw], &["DE"]).await;
    env.offers.set_ipfs(Some(ipfs_offer(addr, 10_000_000)));
    // An earlier run, before the config stated a territory, pinned a file.
    let license = f.cid_of("LICENSE");
    env.offers.ipfs().unwrap().pinner.pin(license.parse().unwrap(), "model chat").await.unwrap();
    assert!(k.lock().unwrap().pins.contains(&license));

    let v = env.fetch("chat").await;
    assert_eq!((v["fetch"]["state"].as_str(), v["fetch"]["via"].as_str()), (Some("fetched"), Some("gateway")), "{v}");
    assert_eq!(env.file("chat", "chat.gguf").unwrap(), f.files["chat.gguf"], "it still comes, from the gateway");
    assert_eq!(v["fetch"]["pinned"], false);
    let why = v["fetch"]["detail"].as_str().unwrap();
    assert!(why.contains("its license excludes EU, GB and KR from pinning"), "{why}");
    assert!(why.contains("territory includes DE (in the EU)") && why.contains("stay out of Kubo"), "{why}");
    assert_eq!(v["territory"]["refused"], true, "{v}");
    let note = v["territory"]["detail"].as_str().unwrap();
    assert!(note.contains("from pinning and serving") && note.contains("isn't offered on the network"), "{note}");
    let (_, list) = env.get("/ai/v1/registry").await;
    assert_eq!(list["data"][0]["territory"]["refused"], true, "the list shows it too: {list}");
    assert_eq!(list["data"][1]["territory"], Value::Null, "picture's license excludes nothing");

    // Kubo got no read, add or pin of the model's files, and the pin the
    // earlier run took is gone.
    let weights = f.cid_of("chat.gguf");
    {
        let s = k.lock().unwrap();
        let touched = |q: &&String| (q.starts_with("cat?") || q.starts_with("block/stat?")) && q.contains(&weights);
        assert!(!s.seen.iter().any(|q| touched(&q)), "{:?}", s.seen);
        assert!(s.adds.is_empty(), "{:?}", s.adds);
        assert!(!s.pins.contains(&weights) && !s.pins.contains(&license), "{:?}", s.pins);
    }
    assert!(env.pins().is_empty(), "the earlier pin is off the list");

    // The network doesn't offer it; the other model's license excludes
    // nothing, and its manifest isn't read to know that.
    match env.registry.network_license(&entry_of(&env, "chat").await, None).await.unwrap() {
        LicenseHere::Excluded(why) => assert!(why.contains("from serving") && why.contains("DE (in the EU)"), "{why}"),
        other => panic!("{other:?}"),
    }
    let picture = entry_of(&env, "picture").await;
    assert_eq!(env.registry.network_license(&picture, None).await.unwrap(), LicenseHere::Clear);

    // With no gateway, the fetch fails with the reason: Kubo never gets it.
    let env2 = setup_in("territory-alone", IndexRef::Cid(f.index_cid.clone()), vec![], &["DE"]).await;
    env2.offers.set_ipfs(Some(ipfs_offer(addr, 10_000_000)));
    k.lock().unwrap().seen.clear();
    let v = env2.fetch("chat").await;
    assert_eq!(v["fetch"]["state"], "failed", "{v}");
    let why = v["fetch"]["detail"].as_str().unwrap();
    assert!(why.contains("from pinning") && why.contains("add gateways to [registry]"), "{why}");
    assert!(!k.lock().unwrap().seen.iter().any(|q| q.contains(&weights)));
}

#[tokio::test]
async fn a_provider_that_states_no_territory_is_warned_and_pins_and_offers_the_model() {
    let f = Fixture::restricted(&["EU", "GB", "KR"], &["serve", "pin"]);
    let k = Arc::new(Mutex::new(KuboState { blocks: f.blocks.clone(), ..KuboState::default() }));
    let addr = kubo(k.clone()).await;
    let env = setup("territory-unstated", IndexRef::Cid(f.index_cid.clone()), vec![]).await;
    env.offers.set_ipfs(Some(ipfs_offer(addr, 10_000_000)));
    let v = env.fetch("chat").await;
    assert_eq!((v["fetch"]["via"].as_str(), v["fetch"]["pinned"].as_bool()), (Some("kubo"), Some(true)), "{v}");
    assert_eq!(v["territory"]["refused"], false, "a warning: {v}");
    let note = v["territory"]["detail"].as_str().unwrap();
    assert!(note.contains("excludes EU, GB and KR from pinning and serving"), "{note}");
    assert!(
        note.contains("states no territory") && note.contains("pins its files and offers it on the network"),
        "{note}"
    );
    match env.registry.network_license(&entry_of(&env, "chat").await, None).await.unwrap() {
        LicenseHere::Unstated(why) => assert!(why.contains("from serving") && why.contains("no territory"), "{why}"),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn a_territory_the_license_leaves_alone_changes_nothing() {
    // The license excludes the EU; this computer is in the US.
    let f = Fixture::restricted(&["EU", "GB", "KR"], &["serve", "pin"]);
    let k = Arc::new(Mutex::new(KuboState { blocks: f.blocks.clone(), ..KuboState::default() }));
    let addr = kubo(k.clone()).await;
    let env = setup_in("territory-clear", IndexRef::Cid(f.index_cid.clone()), vec![], &["US"]).await;
    env.offers.set_ipfs(Some(ipfs_offer(addr, 10_000_000)));
    let v = env.fetch("chat").await;
    assert_eq!((v["fetch"]["via"].as_str(), v["fetch"]["pinned"].as_bool()), (Some("kubo"), Some(true)), "{v}");
    assert_eq!(v["territory"], Value::Null);
    assert_eq!(env.registry.network_license(&entry_of(&env, "chat").await, None).await.unwrap(), LicenseHere::Clear);

    // An exclusion from pinning alone keeps the files out of Kubo, and
    // leaves the model on the network.
    let f = Fixture::restricted(&["US"], &["pin"]);
    let gw = gateway(gateway_with(&f)).await;
    let env = setup_in("territory-pin", IndexRef::Cid(f.index_cid.clone()), vec![gw], &["US"]).await;
    env.offers.set_ipfs(Some(ipfs_offer(addr, 10_000_000)));
    let v = env.fetch("chat").await;
    assert_eq!((v["fetch"]["via"].as_str(), v["fetch"]["pinned"].as_bool()), (Some("gateway"), Some(false)), "{v}");
    let note = v["territory"]["detail"].as_str().unwrap();
    assert!(note.contains("excludes US from pinning, and this computer's territory includes US"), "{note}");
    assert!(note.ends_with("Its files stay out of Kubo."), "{note}");
    assert_eq!(env.registry.network_license(&entry_of(&env, "chat").await, None).await.unwrap(), LicenseHere::Clear);
}

/// Pins `file` for `requester`, after putting its block back in Kubo,
/// whose garbage collection drops a block once nothing pins it.
async fn pin_again(k: &Mutex<KuboState>, f: &Fixture, ipfs: &IpfsOffer, file: &str, requester: &str) {
    let cid = f.cid_of(file);
    k.lock().unwrap().blocks.insert(cid.clone(), f.files[file].clone());
    ipfs.pinner.pin(cid.parse().unwrap(), requester).await.unwrap();
}

#[tokio::test]
async fn pins_a_license_now_excludes_go_when_kubo_starts_and_when_the_territory_changes() {
    // The license excludes the EU from pinning. An earlier run, with no
    // territory stated, pinned the model's license file; it isn't on disk.
    let f = Fixture::restricted(&["EU"], &["pin"]);
    let k = Arc::new(Mutex::new(KuboState { blocks: f.blocks.clone(), ..KuboState::default() }));
    let addr = kubo(k.clone()).await;
    let gw = gateway(gateway_with(&f)).await;
    let env = setup_in("territory-withdraw", IndexRef::Cid(f.index_cid.clone()), vec![gw], &[]).await;
    let ipfs = ipfs_offer(addr, 10_000_000);
    env.offers.set_ipfs(Some(ipfs.clone()));
    let license = f.cid_of("LICENSE");
    pin_again(&k, &f, &ipfs, "LICENSE", "model chat").await;
    let gcs = || k.lock().unwrap().seen.iter().filter(|q| q.starts_with("repo/gc?")).count();
    let note = || env.registry.sharing_notes().get("chat").cloned().unwrap_or_default();

    // Kubo starts with this computer in RE, a part of the Union: the pin
    // goes, Kubo collects garbage, and the page says why.
    env.registry.set_territory(vec!["RE".into()]);
    env.registry.share_on_disk(ipfs.clone()).await;
    assert!(env.pins().is_empty(), "{:?}", env.pins());
    assert!(!k.lock().unwrap().pins.contains(&license));
    assert_eq!(gcs(), 1);
    assert!(note().contains("includes RE (in the EU), so its files stay out of Kubo"), "{}", note());

    // The same pass, run alone, names the model whose pins went.
    pin_again(&k, &f, &ipfs, "LICENSE", "model chat").await;
    assert_eq!(env.registry.withdraw_excluded(&ipfs).await, ["chat"]);
    assert!(env.pins().is_empty(), "{:?}", env.pins());
    assert_eq!(gcs(), 2);

    // The page sets CA, which the license leaves alone. The POST's own
    // pass keeps the pin taken before it, and drops the note.
    pin_again(&k, &f, &ipfs, "LICENSE", "model chat").await;
    let (code, v) = env.post("/ai/v1/territory", json!({"territory": ["CA"]})).await;
    assert_eq!(code, 200, "{v}");
    for _ in 0..500 {
        if note().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(note(), "");
    assert_eq!(env.pins(), [(license.clone(), "model chat".to_string())]);
    assert!(env.registry.withdraw_excluded(&ipfs).await.is_empty());
    // Changing the territory kept the pin, so it needed no collection.
    assert_eq!(gcs(), 2);
    env.registry.share_on_disk(ipfs.clone()).await;
    assert_eq!(env.pins(), [(license.clone(), "model chat".to_string())]);
    assert_eq!(gcs(), 3);

    // Then GP, another part of the Union: the POST's pass drops the pin
    // after the reply.
    let (code, v) = env.post("/ai/v1/territory", json!({"territory": ["GP"]})).await;
    assert_eq!(code, 200, "{v}");
    for _ in 0..500 {
        if env.pins().is_empty() && gcs() == 4 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(env.pins().is_empty(), "{:?}", env.pins());
    assert!(!k.lock().unwrap().pins.contains(&license));
    assert_eq!(gcs(), 4);
    assert!(note().contains("includes GP (in the EU)"), "{}", note());
}

#[tokio::test]
async fn pins_whose_license_cant_be_checked_go_and_a_license_with_no_territories_is_not_read() {
    // Chat's license excludes the EU from pinning, and picture's names no
    // territories. Pins are taken for both, and for a model the index
    // doesn't name.
    let f = Fixture::restricted(&["EU"], &["pin"]);
    let k = Arc::new(Mutex::new(KuboState { blocks: f.blocks.clone(), ..KuboState::default() }));
    let addr = kubo(k.clone()).await;
    let g = gateway_with(&f);
    let gw = gateway(g.clone()).await;
    let env = setup_in("territory-unchecked", IndexRef::Cid(f.index_cid.clone()), vec![gw], &[]).await;
    let ipfs = ipfs_offer(addr, 10_000_000);
    env.offers.set_ipfs(Some(ipfs.clone()));
    let gone = data(9, 100);
    let gone_cid = raw_cid(&gone);
    k.lock().unwrap().blocks.insert(gone_cid.clone(), gone);
    let (license, weights) = (f.cid_of("LICENSE"), f.cid_of("chat.gguf"));
    for (cid, requester) in [(&license, "model chat"), (&weights, "model picture"), (&gone_cid, "model gone")] {
        ipfs.pinner.pin(cid.parse().unwrap(), requester).await.unwrap();
    }
    let index = Index::parse(&f.index_bytes, None).unwrap();
    let manifest_of = |name: &str| index.get(name).unwrap().manifest_cid.clone();
    let asked = |cid: &str| {
        k.lock().unwrap().seen.iter().any(|q| q.contains(cid)) || g.lock().unwrap().seen.iter().any(|p| p.contains(cid))
    };

    // With no territory stated nothing is excluded, and nothing is read.
    assert!(env.registry.withdraw_excluded(&ipfs).await.is_empty());
    assert_eq!(env.pins().len(), 3);
    assert!(!asked(f.index_cid.as_str()));

    // In DE, chat's manifest can't be read, and the index no longer names
    // gone: both lose their pins. Picture's license names no territories,
    // so its manifest isn't read, and its pin stays.
    k.lock().unwrap().blocks.remove(&manifest_of("chat"));
    g.lock().unwrap().blocks.remove(&manifest_of("chat"));
    env.registry.set_territory(vec!["DE".into()]);
    assert_eq!(env.registry.withdraw_excluded(&ipfs).await, ["chat", "gone"]);
    assert_eq!(env.pins(), [(weights.clone(), "model picture".to_string())]);
    assert!(!asked(manifest_of("picture").as_str()));
    let notes = env.registry.sharing_notes();
    assert!(notes["chat"].contains("can't be checked against this computer's territory"), "{notes:?}");
    assert!(notes["gone"].contains("index no longer names it"), "{notes:?}");
    assert!(!notes.contains_key("picture"), "{notes:?}");
    assert_eq!(k.lock().unwrap().seen.iter().filter(|q| q.starts_with("repo/gc?")).count(), 1);
}

#[tokio::test]
async fn an_add_under_way_when_the_territory_changes_leaves_no_pin() {
    // The license excludes the EU from pinning. The model came while IPFS
    // was off, with no territory stated, so Kubo's start adds it.
    let f = Fixture::restricted(&["EU"], &["pin"]);
    let gate = Arc::new(Semaphore::new(0));
    let k = Arc::new(Mutex::new(KuboState { gate: Some(("add", gate.clone())), ..KuboState::default() }));
    let addr = kubo(k.clone()).await;
    let gw = gateway(gateway_with(&f)).await;
    let env = setup_in("territory-mid-add", IndexRef::Cid(f.index_cid.clone()), vec![gw], &[]).await;
    env.fetch("chat").await;
    let ipfs = ipfs_offer_with(addr, 10_000_000, true);
    env.offers.set_ipfs(Some(ipfs.clone()));
    let start = tokio::spawn({
        let (registry, ipfs) = (env.registry.clone(), ipfs.clone());
        async move { registry.share_on_disk(ipfs).await }
    });

    // Kubo holds the add's first call, the hash of its first file, while
    // the page sets DE.
    for _ in 0..500 {
        if k.lock().unwrap().held > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(k.lock().unwrap().held, 1);
    let (code, v) = env.post("/ai/v1/territory", json!({"territory": ["DE"]})).await;
    assert_eq!(code, 200, "{v}");
    gate.add_permits(1);
    start.await.unwrap();

    // The add pins its first file, then stops: that pin goes, and Kubo
    // collects garbage after it.
    assert!(env.pins().is_empty(), "{:?}", env.pins());
    {
        let s = k.lock().unwrap();
        assert!(!s.pins.contains(&f.cid_of("chat.gguf")) && !s.pins.contains(&f.cid_of("LICENSE")), "{:?}", s.pins);
        let last_pin = s.seen.iter().rposition(|q| q.starts_with("pin/add?")).expect("the add pinned a file");
        assert!(s.seen[last_pin..].iter().any(|q| q.starts_with("repo/gc?")), "{:?}", s.seen);
    }
    let (_, v) = env.get("/ai/v1/ipfs").await;
    let note = ipfs_model(&v, "chat")["note"].as_str().unwrap_or_default().to_string();
    assert!(note.contains("includes DE (in the EU), so its files stay out of Kubo"), "{v}");
}

#[tokio::test]
async fn a_territory_change_stops_kubo_before_the_next_file() {
    for (tag, with_gateway, cut) in
        [("mid-file-alone", false, false), ("mid-file-gateway", true, false), ("mid-file-retry", false, true)]
    {
        let f = Fixture::restricted(&["EU"], &["pin"]);
        let k = Arc::new(Mutex::new(KuboState { blocks: f.blocks.clone(), ..KuboState::default() }));
        let ipfs = ipfs_offer(kubo(k.clone()).await, 10_000_000);
        let gateways = if with_gateway { vec![gateway(gateway_with(&f)).await] } else { vec![] };
        if cut {
            k.lock().unwrap().cut_cat = Some((f.cid_of("chat.gguf"), 100_000));
        }
        let env = setup(tag, IndexRef::Cid(f.index_cid.clone()), gateways).await;
        env.offers.set_ipfs(Some(ipfs.clone()));
        let result = env
            .registry
            .fetch("chat", Some(ipfs), &|p| {
                if p.file == "chat.gguf" && p.done > 0 {
                    env.registry.set_territory(vec!["DE".into()]);
                }
            })
            .await;
        let status = env.registry.status("chat").unwrap();
        if with_gateway {
            result.unwrap();
            assert_eq!(status.via, Some(ai_api::registry::FetchVia::Gateway));
        } else {
            assert!(result.unwrap_err().contains("includes DE"), "{status:?}");
        }
        assert!(!status.pinned);
        let s = k.lock().unwrap();
        let reads = |file: &str| s.seen.iter().filter(|q| q.starts_with("cat?") && q.contains(&f.cid_of(file))).count();
        assert_eq!(reads("chat.gguf"), 1);
        assert_eq!(reads("LICENSE"), 0, "{:?}", s.seen);
        assert!(s.pins.is_empty() && s.adds.is_empty());
        assert!(!s.blocks.contains_key(&f.cid_of("chat.gguf")));
    }
}

#[tokio::test]
async fn kubo_also_cleans_up_without_a_configured_registry() {
    let cid = raw_cid(b"orphan");
    let k = Arc::new(Mutex::new(KuboState {
        blocks: HashMap::from([(cid.clone(), b"orphan".to_vec())]),
        pins: BTreeSet::from([cid]),
        ..KuboState::default()
    }));
    let ipfs = ipfs_offer(kubo(k.clone()).await, 10_000_000);
    let reader = ipfs.client.hold_blocks().await;
    let mut start = Box::pin(ipfs.clone().start_sharing(None));
    assert!(tokio::time::timeout(Duration::from_millis(100), &mut start).await.is_err());
    assert!(!k.lock().unwrap().seen.iter().any(|q| q.starts_with("repo/gc?")));
    let next = tokio::time::timeout(Duration::from_secs(2), ipfs.client.hold_blocks()).await.unwrap();
    drop(reader);
    drop(next);
    start.await;
    let s = k.lock().unwrap();
    assert!(s.pins.is_empty() && s.blocks.is_empty());
}

#[tokio::test]
async fn kubo_start_drops_orphans_and_collects_even_without_a_pin_to_drop() {
    let f = Fixture::new();
    let orphan = f.cid_of("chat.gguf");
    let kept = f.cid_of("LICENSE");
    let k = Arc::new(Mutex::new(KuboState {
        blocks: f.blocks.clone(),
        pins: BTreeSet::from([orphan.clone()]),
        ..KuboState::default()
    }));
    let ipfs = ipfs_offer(kubo(k.clone()).await, 10_000_000);
    let env = setup("startup-cleanup", IndexRef::Cid(f.index_cid.clone()), vec![gateway(gateway_with(&f)).await]).await;
    pin_again(&k, &f, &ipfs, "LICENSE", "checkpoint").await;
    env.registry.share_on_disk(ipfs.clone()).await;
    {
        let mut s = k.lock().unwrap();
        let rm = s.seen.iter().position(|q| q.starts_with("pin/rm?") && q.contains(&orphan)).unwrap();
        let gc = s.seen.iter().position(|q| q.starts_with("repo/gc?")).unwrap();
        assert!(rm < gc);
        assert_eq!(s.pins, BTreeSet::from([kept.clone()]));
        assert!(s.blocks.contains_key(&kept));
        assert!(!s.blocks.contains_key(&orphan));
        // The next stop comes after an unpin but before collection.
        s.blocks.insert(orphan.clone(), f.files["chat.gguf"].clone());
    }
    env.registry.share_on_disk(ipfs).await;
    let s = k.lock().unwrap();
    assert_eq!(s.seen.iter().filter(|q| q.starts_with("repo/gc?")).count(), 2);
    assert_eq!(s.seen.iter().filter(|q| q.starts_with("pin/rm?")).count(), 1);
    assert!(!s.blocks.contains_key(&orphan));
    assert!(s.blocks.contains_key(&kept));
}

#[tokio::test]
async fn a_fetch_through_kubo_when_the_territory_changes_leaves_no_pin() {
    // The license excludes the EU from pinning, and no territory is
    // stated. There is no gateway: everything comes through Kubo.
    let f = Fixture::restricted(&["EU"], &["pin"]);
    let gate = Arc::new(Semaphore::new(0));
    let k = Arc::new(Mutex::new(KuboState {
        blocks: f.blocks.clone(),
        gate: Some(("pin/add", gate.clone())),
        ..KuboState::default()
    }));
    let addr = kubo(k.clone()).await;
    let env = setup("territory-mid-fetch", IndexRef::Cid(f.index_cid.clone()), vec![]).await;
    env.offers.set_ipfs(Some(ipfs_offer(addr, 10_000_000)));
    let (code, _) = env.get("/ai/v1/registry").await;
    assert_eq!(code, 200);

    // Kubo holds the fetch's first pin while the page sets DE.
    let (code, v) = env.post("/ai/v1/registry/chat/fetch", json!({})).await;
    assert_eq!(code, 202, "{v}");
    for _ in 0..500 {
        if k.lock().unwrap().held > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(k.lock().unwrap().held, 1);
    let (code, v) = env.post("/ai/v1/territory", json!({"territory": ["DE"]})).await;
    assert_eq!(code, 200, "{v}");
    // The held pin goes through, and so do the ones after it.
    k.lock().unwrap().gate = None;
    gate.add_permits(1);

    // Every pin the fetch took for the model goes, the manifest's too, and
    // Kubo collects garbage after them. The index's pin stays.
    let gc_after_last_pin = || {
        let s = k.lock().unwrap();
        let last = s.seen.iter().rposition(|q| q.starts_with("pin/add?"));
        last.is_some_and(|last| s.seen[last..].iter().any(|q| q.starts_with("repo/gc?")))
    };
    for _ in 0..500 {
        if gc_after_last_pin() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(gc_after_last_pin(), "{:?}", k.lock().unwrap().seen);
    assert_eq!(env.pins(), [(f.index_cid.clone(), "registry index".to_string())]);
    let (_, v) = env.get("/ai/v1/registry/chat").await;
    let fetch = &v["fetch"];
    assert_eq!(
        (fetch["state"].as_str(), fetch["via"].as_str(), fetch["pinned"].as_bool()),
        (Some("fetched"), Some("kubo"), Some(false)),
        "{v}"
    );
    let detail = fetch["detail"].as_str().unwrap_or_default();
    assert!(detail.contains("includes DE (in the EU), so its files stay out of Kubo"), "{v}");
}

#[tokio::test]
async fn the_ipfs_offers_stop_aborts_the_tasks_kept_for_it() {
    let offers = Offers::new();
    let ipfs = ipfs_offer("127.0.0.1:9".parse().unwrap(), 1_000);
    offers.set_ipfs(Some(ipfs.clone()));
    // A task kept while the offer runs goes when it stops.
    let task = tokio::spawn(std::future::pending::<()>());
    offers.add_ipfs_task(&ipfs, task.abort_handle());
    offers.abort_ipfs_tasks();
    assert!(task.await.unwrap_err().is_cancelled());
    // One kept for an offer that no longer runs goes at once.
    offers.set_ipfs(None);
    let late = tokio::spawn(std::future::pending::<()>());
    offers.add_ipfs_task(&ipfs, late.abort_handle());
    assert!(late.await.unwrap_err().is_cancelled());
}

#[tokio::test]
async fn an_excluded_group_covers_its_parts() {
    // An excluded US covers its territories with codes of their own, an
    // excluded EU the parts of the Union with codes of their own, and an
    // excluded GB Gibraltar and the Crown Dependencies. CA stays clear.
    let f = Fixture::restricted(&["EU", "GB", "US"], &["serve"]);
    let gw = gateway(gateway_with(&f)).await;
    let env =
        setup_in("territory-parts", IndexRef::Cid(f.index_cid.clone()), vec![gw], &["PR", "CA", "RE", "JE"]).await;
    match env.registry.network_license(&entry_of_after_list(&env, "chat").await, None).await.unwrap() {
        LicenseHere::Excluded(why) => assert!(
            why.contains("this computer's territory includes PR (in the US), RE (in the EU) and JE (counted with GB)"),
            "{why}"
        ),
        other => panic!("{other:?}"),
    }
}

/// A computer on a test network, on a loopback port.
async fn network_computer(providers: Vec<ai_net::Multiaddr>) -> Arc<Net> {
    let cfg = NetConfig {
        network: NetworkId::new("6529-ai-registry-test").unwrap(),
        listen: vec!["/ip4/127.0.0.1/tcp/0".parse().unwrap()],
        announce: vec![],
        providers: providers.into_iter().map(ai_net::ProviderEntry::at).collect(),
        peer_key: Keypair::generate_ed25519(),
        policy: Policy::default(),
        prove_account: true,
        timing: Timing {
            publish_every: Duration::from_secs(300),
            refresh: Duration::from_secs(2),
            ..Timing::default()
        },
        software: "6529-ai/test".into(),
        data_dir: None,
        dialing: ai_net::Dialing::DIRECT,
        onion_service: false,
        dial_private_addrs: true,
        post_quantum: true,
    };
    Arc::new(Net::start(cfg).await.unwrap())
}

struct NoEngine;

impl ai_net::Engine for NoEngine {
    fn run(&self, _: &str, _: ai_net::Call) -> ai_net::Pieces {
        // A closed channel: the reply ends at once.
        let (_, rx) = tokio::sync::mpsc::channel(1);
        ai_net::pieces_from(rx)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_fetch_dials_the_kubo_of_each_network_provider_that_offers_ipfs() {
    // A provider makes the IPFS offer on the network, and its document
    // gives its Kubo's peer ID and port.
    let kubo_peer = Keypair::generate_ed25519().public().to_peer_id();
    let provider = network_computer(vec![]).await;
    provider.set_services(NetServices {
        offers: vec!["ipfs".into()],
        hold: Some(Arc::new(NetworkHold::new(Offers::new()))),
        ipfs: Some(IpfsPeer { peer: kubo_peer.to_string(), port: 4111, announce: vec![] }),
        ..NetServices::default()
    });
    let key = Arc::new(ServingKey::from_secret([61; 32]));
    let grant = ai_net::grant::sign_for_tests(
        &[0x61; 32],
        &NetworkId::new("6529-ai-registry-test").unwrap(),
        1,
        &[key.public()],
    )
    .unwrap();
    provider.set_provider(Some(ProviderSetup {
        key,
        grant,
        models: vec![],
        upstreams: vec![],
        engine: Arc::new(NoEngine),
    }));
    let listen = provider.listening()[0].to_string();
    let contact = format!("{listen}/p2p/{}", provider.peer_id()).parse().unwrap();
    let (host, _) = listen.rsplit_once('/').unwrap();
    let provider_kubo = format!("{host}/4111/p2p/{kubo_peer}");

    // This computer joins the network and fetches through its own Kubo.
    let f = Fixture::new();
    let k = Arc::new(Mutex::new(KuboState { blocks: f.blocks.clone(), ..KuboState::default() }));
    let addr = kubo(k.clone()).await;
    let env = setup("network-kubo", IndexRef::Cid(f.index_cid.clone()), vec![]).await;
    env.offers.set_ipfs(Some(ipfs_offer(addr, 10_000_000)));
    let net = network_computer(vec![contact]).await;
    env.state.set_network(Some(net.clone()));
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while net.ipfs_peers().is_empty() {
        assert!(std::time::Instant::now() < deadline, "no IPFS provider: {:?}", net.status().providers);
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(net.ipfs_peers(), std::slice::from_ref(&provider_kubo));

    let v = env.fetch("chat").await;
    assert_eq!((v["fetch"]["state"].as_str(), v["fetch"]["via"].as_str()), (Some("fetched"), Some("kubo")), "{v}");
    let seen = k.lock().unwrap().seen.clone();
    let dial = format!("swarm/connect?arg={}", provider_kubo.replace('/', "%2F"));
    let first_dial = seen.iter().position(|s| *s == dial).unwrap_or_else(|| panic!("{dial} not in {seen:?}"));
    let first_cat = seen.iter().position(|s| s.starts_with("cat?")).unwrap();
    assert!(first_dial < first_cat, "the provider's Kubo is dialed before the first read: {seen:?}");
    // The configured peer is dialed too.
    assert!(seen.iter().any(|s| s.contains("12D3KooWFakeOrigin")), "{seen:?}");
    // Without the network, only the configured peer is left.
    env.state.set_network(None);
    k.lock().unwrap().seen.clear();
    let _ = std::fs::remove_dir_all(env.dir.join("registry").join("chat"));
    env.fetch("chat").await;
    let seen = k.lock().unwrap().seen.clone();
    assert!(!seen.contains(&dial), "{seen:?}");
    net.stop().await;
    provider.stop().await;
}

#[tokio::test]
async fn serving_goes_through_the_services_switch() {
    let f = Fixture::new();
    let gw = gateway(gateway_with(&f)).await;
    let env = setup("serve", IndexRef::Cid(f.index_cid.clone()), vec![gw]).await;
    let (code, v) = env.post("/ai/v1/registry/chat/serve", json!({"on": true})).await;
    assert_eq!((code, v["error"]["code"].as_str()), (503, Some("offer_unavailable")), "{v}");
    let switch = Arc::new(Switch::default());
    env.registry.set_serve_switch(Some(switch.clone()));
    let (code, v) = env.post("/ai/v1/registry/chat/serve", json!({"on": true})).await;
    assert_eq!(code, 200, "{v}");
    assert_eq!(v["name"], "chat");
    let (code, _) = env.post("/ai/v1/registry/chat/serve", json!({"on": false})).await;
    assert_eq!(code, 200);
    let (code, _) = env.post("/ai/v1/registry/nonesuch/serve", json!({"on": true})).await;
    assert_eq!(code, 404);
    let (code, _) = env.post("/ai/v1/registry/chat/serve", json!({"serve": true})).await;
    assert_eq!(code, 400);
    assert_eq!(*switch.calls.lock().unwrap(), [("chat".to_string(), true), ("chat".to_string(), false)]);
}

#[tokio::test]
async fn a_model_that_doesnt_fit_is_refused_with_does_not_fit_until_the_ask_forces_it() {
    let f = Fixture::new();
    let gw = gateway(gateway_with(&f)).await;
    let env = setup("does-not-fit", IndexRef::Cid(f.index_cid.clone()), vec![gw]).await;
    let switch = Arc::new(Switch { budget: Some(1), ..Switch::default() });
    env.registry.set_serve_switch(Some(switch.clone()));
    let (_, list) = env.get("/ai/v1/registry").await;
    let bytes = list["data"][0]["totalBytes"].as_u64().unwrap();
    let (code, v) = env.post("/ai/v1/registry/chat/serve", json!({"on": true})).await;
    assert_eq!((code, v["error"]["code"].as_str()), (409, Some("does_not_fit")), "{v}");
    assert_eq!(
        v["error"]["message"].as_str().unwrap(),
        format!(
            "chat needs more memory than this computer gives models: it needs about {bytes} bytes, and this Mac \
             gives models about 1; to serve it anyway, send \"force\": true"
        )
    );
    // The service gets the size from the index, and the force.
    let (code, v) = env.post("/ai/v1/registry/chat/serve", json!({"on": true, "force": true})).await;
    assert_eq!(code, 200, "{v}");
    assert_eq!(
        *switch.asks.lock().unwrap(),
        [ServeAsk { on: true, force: false, bytes }, ServeAsk { on: true, force: true, bytes }]
    );
    let (code, _) = env.post("/ai/v1/registry/chat/serve", json!({"on": true, "force": "yes"})).await;
    assert_eq!(code, 400);
    // A model served but not started shows as served, with why.
    let why = "it needs about 6.6 GB, and this Mac gives models about 2.7 GB";
    env.offers.set_not_started("chat", Some(why.into()));
    let (_, list) = env.get("/ai/v1/registry?served=true").await;
    let chat = &list["data"][0];
    assert_eq!(
        (chat["name"].as_str(), &chat["served"], chat["notStarted"].as_str()),
        (Some("chat"), &json!(true), Some(why))
    );
    assert_eq!(chat["engineState"], Value::Null);
    env.offers.set_not_started("chat", None);
    let (_, list) = env.get("/ai/v1/registry").await;
    assert_eq!((&list["data"][0]["served"], &list["data"][0]["notStarted"]), (&json!(false), &Value::Null));
    // The page reads the budget the service checks against.
    let (_, offers) = env.get("/ai/v1/offers").await;
    assert_eq!(offers["modelBudget"], serde_json::to_value(ai_probe::probe().model_budget()).unwrap());
}

#[tokio::test]
async fn a_model_this_install_has_no_engine_for_is_refused_before_the_switch() {
    let f = Fixture::new();
    let gw = gateway(gateway_with(&f)).await;
    let env = setup("cannot-serve", IndexRef::Cid(f.index_cid.clone()), vec![gw]).await;
    let switch = Arc::new(Switch::default());
    env.registry.set_serve_switch(Some(switch.clone()));
    // The service names the engines whose programs the config gives: here
    // llama.cpp alone, so the stable-diffusion.cpp model can't be served.
    env.offers.set_engines(vec![ai_types::Engine::LlamaCpp]);
    let (_, list) = env.get("/ai/v1/registry").await;
    assert_eq!(
        (list["data"][0]["engine"].as_str(), &list["data"][0]["cannotServe"]),
        (Some("llama.cpp"), &Value::Null)
    );
    assert_eq!(list["data"][1]["engine"], Value::Null);
    let why = list["data"][1]["cannotServe"].as_str().unwrap();
    assert_eq!(why, "this install has no stable-diffusion.cpp program; it needs [engines] sd_server in the config");
    let (code, v) = env.post("/ai/v1/registry/picture/serve", json!({"on": true})).await;
    assert_eq!((code, v["error"]["code"].as_str()), (409, Some("cannot_serve")), "{v}");
    assert!(v["error"]["message"].as_str().unwrap().starts_with("picture can't be served here: this install"), "{v}");
    // Stopping is never refused, so a choice kept from before can go.
    let (code, _) = env.post("/ai/v1/registry/picture/serve", json!({"on": false})).await;
    assert_eq!(code, 200);
    let (code, _) = env.post("/ai/v1/registry/chat/serve", json!({"on": true})).await;
    assert_eq!(code, 200);
    assert_eq!(*switch.calls.lock().unwrap(), [("picture".to_string(), false), ("chat".to_string(), true)]);
}

#[tokio::test]
async fn on_a_processor_the_engines_cant_run_on_no_registry_model_is_served() {
    let f = Fixture::new();
    let gw = gateway(gateway_with(&f)).await;
    let env = setup("cpu-refused", IndexRef::Cid(f.index_cid.clone()), vec![gw]).await;
    let switch = Arc::new(Switch::default());
    env.registry.set_serve_switch(Some(switch.clone()));
    env.offers.set_engines(vec![ai_types::Engine::LlamaCpp, ai_types::Engine::StableDiffusionCpp]);
    // What the service gives on a Raspberry Pi 4, from ai-probe.
    let pi = ai_types::MachineProfile {
        arch: "aarch64".into(),
        cpu: ai_types::Cpu {
            missing_features: vec!["asimddp".into(), "fphp".into(), "asimdhp".into()],
            ..ai_types::Cpu::default()
        },
        ..ai_types::MachineProfile::default()
    };
    let why = ai_probe::engines_cant_run(&pi).unwrap();
    env.offers.set_engines_refused(Some(why.clone()));
    let (_, list) = env.get("/ai/v1/registry").await;
    for model in list["data"].as_array().unwrap() {
        assert_eq!(model["engine"], Value::Null, "{model}");
        assert_eq!(model["cannotServe"].as_str(), Some(why.as_str()), "{model}");
    }
    let (code, v) = env.post("/ai/v1/registry/chat/serve", json!({"on": true})).await;
    assert_eq!((code, v["error"]["code"].as_str()), (409, Some("cannot_serve")), "{v}");
    assert_eq!(v["error"]["message"].as_str(), Some(format!("chat can't be served here: {why}").as_str()));
    // A choice kept from before can still go.
    let (code, _) = env.post("/ai/v1/registry/chat/serve", json!({"on": false})).await;
    assert_eq!(code, 200);
    // Fetching needs no engine, so the files can still be kept and shared.
    let (code, _) = env.post("/ai/v1/registry/chat/fetch", json!({})).await;
    assert_eq!(code, 202);
    assert_eq!(*switch.calls.lock().unwrap(), [("chat".to_string(), false)]);
}

#[tokio::test]
async fn the_page_sets_the_territory_and_the_next_check_reads_it() {
    let f = Fixture::restricted(&["EU", "GB", "KR"], &["serve", "pin"]);
    let gw = gateway(gateway_with(&f)).await;
    let env = setup("territory-page", IndexRef::Cid(f.index_cid.clone()), vec![gw]).await;
    let (_, offers) = env.get("/ai/v1/offers").await;
    assert_eq!(offers["territory"], json!([]), "none stated: {offers}");
    let chat = entry_of_after_list(&env, "chat").await;
    assert!(matches!(env.registry.network_license(&chat, None).await.unwrap(), LicenseHere::Unstated(_)));

    let (code, v) = env.post("/ai/v1/territory", json!({"territory": ["de", "US", "DE"]})).await;
    assert_eq!((code, v.clone()), (200, json!({"territory": ["DE", "US"], "registry": true})), "{v}");
    assert_eq!(env.registry.territory(), ["DE", "US"]);
    assert_eq!(ai_api::setup::load_territory(&env.dir).unwrap(), Some(vec!["DE".to_string(), "US".to_string()]));
    match env.registry.network_license(&chat, None).await.unwrap() {
        LicenseHere::Excluded(why) => assert!(why.contains("DE (in the EU)"), "{why}"),
        other => panic!("{other:?}"),
    }
    let (_, offers) = env.get("/ai/v1/offers").await;
    assert_eq!(offers["territory"], json!(["DE", "US"]));

    for (bad, says) in [(json!({"territory": ["UK"]}), "GB"), (json!({"territory": ["EU"]}), "member state")] {
        let (code, v) = env.post("/ai/v1/territory", bad).await;
        assert_eq!(code, 400, "{v}");
        assert!(v["error"]["message"].as_str().unwrap().contains(says), "{v}");
    }
    let (code, _) = env.post("/ai/v1/territory", json!({"countries": ["DE"]})).await;
    assert_eq!(code, 400);
    assert_eq!(env.registry.territory(), ["DE", "US"], "a refusal changes nothing");
    let (code, v) = env.post("/ai/v1/territory", json!({"territory": []})).await;
    assert_eq!((code, &v["territory"]), (200, &json!([])));
    assert!(env.registry.territory().is_empty());
}

#[tokio::test]
async fn without_the_services_switch_the_network_route_says_so() {
    let f = Fixture::new();
    let env = setup("network-route", IndexRef::Cid(f.index_cid.clone()), vec![]).await;
    let (code, v) = env.get("/ai/v1/network").await;
    assert_eq!((code, v.clone()), (200, json!({"enabled": false, "status": null, "choice": null})));
    let (code, v) = env.post("/ai/v1/network", json!({"use": true, "serve": false})).await;
    assert_eq!((code, v["error"]["code"].as_str()), (503, Some("offer_unavailable")), "{v}");
    let (code, _) = env.post("/ai/v1/network", json!({"use": true, "share": true})).await;
    assert_eq!(code, 400, "an unknown field");
}

/// The index entry of `name`, after the list has read the index.
async fn entry_of_after_list(env: &Env, name: &str) -> IndexEntry {
    env.get("/ai/v1/registry").await;
    entry_of(env, name).await
}

#[tokio::test]
async fn without_a_registry_the_routes_say_so() {
    let offers = Offers::new();
    let engines = Engines::new(SupervisorOptions::default()).unwrap();
    let store = Arc::new(Store::open_in_memory().unwrap());
    let state = ApiState::with_offers(engines, store, OWNER.into(), Mode::Local, offers, None).unwrap();
    let running = serve_local(state, 0).await.unwrap();
    let url = format!("http://127.0.0.1:{}/ai/v1/registry", running.port);
    let r = reqwest::Client::builder().no_proxy().build().unwrap().get(url).bearer_auth(OWNER).send().await.unwrap();
    assert_eq!(r.status(), 503);
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["error"]["code"], "no_registry");
}

/// What `GET /ai/v1/ipfs` shows of one model.
fn ipfs_model<'a>(v: &'a Value, name: &str) -> &'a Value {
    v["models"].as_array().unwrap().iter().find(|m| m["name"] == name).unwrap_or_else(|| panic!("no {name} in {v}"))
}

/// The page's settings file, as the service would read it at the next start.
fn ipfs_file(env: &Env) -> Value {
    serde_json::from_str(&std::fs::read_to_string(env.dir.join(ai_api::ipfs::IPFS_FILE)).unwrap()).unwrap()
}

#[tokio::test]
async fn the_models_on_disk_go_into_ipfs_when_it_starts_and_one_taken_out_stays_out() {
    let f = Fixture::new();
    let k = Arc::new(Mutex::new(KuboState::default()));
    let addr = kubo(k.clone()).await;
    let gw = gateway(gateway_with(&f)).await;
    let env = setup("share-on-disk", IndexRef::Cid(f.index_cid.clone()), vec![gw]).await;
    // Both models come while IPFS is off, so nothing goes into Kubo.
    for name in ["chat", "picture"] {
        let v = env.fetch(name).await;
        assert_eq!((v["fetch"]["state"].as_str(), v["fetch"]["via"].as_str()), (Some("fetched"), Some("gateway")));
    }
    // While it is still off, the page takes picture out of IPFS.
    let (code, v) = env.post("/ai/v1/ipfs/models/picture", json!({"shared": false})).await;
    assert_eq!(code, 200, "{v}");
    assert_eq!((v["state"].as_str(), v["kubo"].clone()), (Some("off"), Value::Null), "{v}");
    assert_eq!(ipfs_model(&v, "picture")["shared"], false);
    assert_eq!(ipfs_file(&env), json!({"unshared": ["picture"]}));
    assert!(k.lock().unwrap().seen.is_empty(), "Kubo isn't asked while IPFS is off");

    // IPFS starts. Kubo hashes chat's files, adds them by reference and
    // pins them; picture stays out.
    let ipfs = ipfs_offer_with(addr, 10_000_000, true);
    env.offers.set_ipfs(Some(ipfs.clone()));
    env.offers.set_state(ai_types::Offer::Ipfs, ai_types::OfferState::Running { detail: None });
    env.registry.share_on_disk(ipfs.clone()).await;
    let mut want =
        vec![(f.cid_of("chat.gguf"), "model chat".to_string()), (f.cid_of("LICENSE"), "model chat".to_string())];
    want.sort();
    assert_eq!(env.pins(), want);
    {
        let s = k.lock().unwrap();
        let by_reference = s.adds.iter().filter(|a| a.has("nocopy=true")).count();
        assert_eq!((s.adds.len(), by_reference), (4, 2), "each file hashed, then added by reference: {:?}", s.adds);
        assert!(s.adds.iter().all(|a| !a.abspath.as_deref().unwrap_or("").contains("picture")), "{:?}", s.adds);
    }
    // The page sees chat's two files, Kubo's peers and what it sent.
    let (code, v) = env.get("/ai/v1/ipfs").await;
    assert_eq!(code, 200, "{v}");
    let chat = ipfs_model(&v, "chat");
    assert_eq!(
        (chat["files"].as_u64(), chat["bytes"].as_u64(), chat["shared"].as_bool()),
        (Some(2), Some(300_024), Some(true))
    );
    assert!(chat["sinceUnix"].as_u64().unwrap() > 1_700_000_000);
    assert_eq!(ipfs_model(&v, "picture")["files"], 0);
    assert_eq!(v["kubo"]["version"], "0.43.1");
    assert_eq!((v["kubo"]["peers"].as_u64(), v["kubo"]["bytesSent"].as_u64()), (Some(1), Some(5000)));
    assert_eq!(v["kubo"]["addresses"][0], "/ip4/198.51.100.8/tcp/4001/p2p/12D3KooWFakeKuboForRegistryTests");
    assert_eq!((v["storedBytes"].as_u64(), v["limitBytes"].as_u64()), (Some(300_024), Some(10_000_000)));
    assert_eq!(v["freeBytes"].as_u64(), Some(10_000_000 - 300_024));
    assert_eq!(
        (v["port"].as_u64(), v["announce"].as_bool(), v["fromPage"].as_bool()),
        (Some(4001), Some(false), Some(false))
    );
    assert_eq!(v["other"], json!([]));

    // A second start adds nothing: the pins are there.
    let adds = k.lock().unwrap().adds.len();
    env.registry.share_on_disk(ipfs).await;
    assert_eq!(k.lock().unwrap().adds.len(), adds);
}

#[tokio::test]
async fn a_model_that_does_not_fit_stays_out_whole_and_the_page_says_why() {
    let f = Fixture::new();
    let k = Arc::new(Mutex::new(KuboState::default()));
    let addr = kubo(k.clone()).await;
    let gw = gateway(gateway_with(&f)).await;
    let env = setup("share-too-big", IndexRef::Cid(f.index_cid.clone()), vec![gw]).await;
    env.fetch("chat").await;
    // 300,024 bytes don't fit in 100,000.
    let ipfs = ipfs_offer_with(addr, 100_000, true);
    env.offers.set_ipfs(Some(ipfs.clone()));
    env.registry.share_on_disk(ipfs).await;
    assert!(k.lock().unwrap().adds.is_empty() && env.pins().is_empty());
    let (_, v) = env.get("/ai/v1/ipfs").await;
    let note = ipfs_model(&v, "chat")["note"].as_str().unwrap().to_string();
    assert!(note.contains("need 300024 bytes, more than the 100000 bytes left"), "{note}");
}

#[tokio::test]
async fn the_page_sets_the_limit_and_announcing_and_takes_a_model_out_and_back() {
    let f = Fixture::new();
    let k = Arc::new(Mutex::new(KuboState { blocks: f.blocks.clone(), ..KuboState::default() }));
    let addr = kubo(k.clone()).await;
    let gw = gateway(gateway_with(&f)).await;
    let env = setup("ipfs-page", IndexRef::Cid(f.index_cid.clone()), vec![gw]).await;
    env.offers.set_ipfs_defaults(ai_api::ipfs::IpfsDefaults { storage_gb: 0.01, announce: false, swarm_port: 4111 });
    let ipfs = ipfs_offer_with(addr, 10_000_000, true);
    env.offers.set_ipfs(Some(ipfs.clone()));
    // Kubo holds the blocks, so the fetch comes through it and pins.
    let v = env.fetch("chat").await;
    assert_eq!((v["fetch"]["via"].as_str(), v["fetch"]["pinned"].as_bool()), (Some("kubo"), Some(true)), "{v}");

    // A limit below what the pins hold is refused, and nothing is kept.
    let (code, v) = env.post("/ai/v1/ipfs/settings", json!({"storageGb": 0.0001})).await;
    assert_eq!((code, v["error"]["code"].as_str()), (409, Some("below_stored")), "{v}");
    assert!(v["error"]["message"].as_str().unwrap().contains("remove pins first"), "{v}");
    assert!(!env.dir.join(ai_api::ipfs::IPFS_FILE).exists());
    for bad in [json!({"storageGb": 0}), json!({"storageGb": -1}), json!({"share": true})] {
        let (code, v) = env.post("/ai/v1/ipfs/settings", bad.clone()).await;
        assert_eq!(code, 400, "{bad}: {v}");
    }
    // A new limit holds at once.
    let (code, v) = env.post("/ai/v1/ipfs/settings", json!({"storageGb": 0.02})).await;
    assert_eq!(code, 200, "{v}");
    assert_eq!((v["limitBytes"].as_u64(), v["fromPage"].as_bool()), (Some(20_000_000), Some(true)));
    assert_eq!(ipfs.pinner.limit(), 20_000_000);
    // Announcing is kept for Kubo's next start; with no service's switch
    // here, nothing restarts, and the running Kubo still announces nothing.
    let (code, v) = env.post("/ai/v1/ipfs/settings", json!({"announce": true})).await;
    assert_eq!((code, v["announce"].as_bool(), v["port"].as_u64()), (200, Some(false), Some(4111)), "{v}");
    assert_eq!(ipfs_file(&env), json!({"storageGb": 0.02, "announce": true}));

    // Taken out of IPFS: its pins go, and Kubo drops their blocks.
    let (code, v) = env.post("/ai/v1/ipfs/models/chat", json!({"shared": false})).await;
    assert_eq!(code, 200, "{v}");
    let index = (f.index_cid.clone(), "registry index".to_string());
    assert_eq!(env.pins(), std::slice::from_ref(&index), "the index stays pinned for the other models");
    let chat = ipfs_model(&v, "chat");
    assert_eq!((chat["shared"].as_bool(), chat["files"].as_u64()), (Some(false), Some(0)));
    {
        let s = k.lock().unwrap();
        assert!(s.pins.len() == 1 && s.seen.iter().any(|q| q.starts_with("repo/gc?")), "{:?}", s.seen);
        assert!(!s.blocks.contains_key(&f.cid_of("chat.gguf")), "Kubo no longer holds the weights");
    }
    assert_eq!(ipfs_file(&env)["unshared"], json!(["chat"]));
    // Fetched again, its files come from the gateway, never through Kubo.
    std::fs::remove_file(env.dir.join("registry").join("chat").join("chat.gguf")).unwrap();
    let before = k.lock().unwrap().seen.len();
    let v = env.fetch("chat").await;
    assert_eq!((v["fetch"]["state"].as_str(), v["fetch"]["via"].as_str()), (Some("fetched"), Some("gateway")), "{v}");
    assert!(v["fetch"]["detail"].as_str().unwrap().contains("you took it out of IPFS"), "{v}");
    let weights = f.cid_of("chat.gguf");
    assert!(!k.lock().unwrap().seen[before..].iter().any(|q| q.contains(&weights)), "{:?}", k.lock().unwrap().seen);

    // Shared again, its files go back in.
    let (code, v) = env.post("/ai/v1/ipfs/models/chat", json!({"shared": true})).await;
    assert_eq!((code, ipfs_model(&v, "chat")["shared"].as_bool()), (200, Some(true)), "{v}");
    for _ in 0..500 {
        if env.pins().len() == 3 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let pins = env.pins();
    assert_eq!(pins.iter().filter(|p| p.1 == "model chat").count(), 2, "both files are pinned again: {pins:?}");
    assert_eq!(ipfs_file(&env).get("unshared"), None);

    let (code, _) = env.post("/ai/v1/ipfs/models/nonesuch", json!({"shared": false})).await;
    assert_eq!(code, 404);
    // A model's pin is taken out through its model, so it doesn't come back.
    let license = f.cid_of("LICENSE");
    let (code, v) = env.post("/ai/v1/ipfs/unpin", json!({"cid": license, "requestedBy": "model chat"})).await;
    assert_eq!(code, 400, "{v}");
    assert!(v["error"]["message"].as_str().unwrap().contains("/ai/v1/ipfs/models/chat"), "{v}");
    // A pin of the owner's own goes with Remove.
    let (code, v) = env.post("/ai/v1/ipfs/pins", json!({"cid": index.0})).await;
    assert_eq!(code, 201, "{v}");
    let (_, v) = env.get("/ai/v1/ipfs").await;
    let others = |v: &Value| {
        v["other"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["requestedBy"].as_str().unwrap().to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(others(&v), ["registry index", "owner"]);
    let (code, v) = env.post("/ai/v1/ipfs/unpin", json!({"cid": index.0, "requestedBy": "owner"})).await;
    assert_eq!((code, others(&v)), (200, vec!["registry index".to_string()]), "{v}");
    let (code, v) = env.post("/ai/v1/ipfs/unpin", json!({"cid": index.0, "requestedBy": "owner"})).await;
    assert_eq!((code, v["error"]["code"].as_str()), (404, Some("not_pinned")), "{v}");
}

#[tokio::test]
async fn garbage_collection_waits_for_a_fetch_under_way_and_runs_after_it() {
    // A collection would drop the blocks a fetch through Kubo has taken in
    // but not pinned yet, so it waits for the fetch to end.
    let f = Fixture::new();
    let k = Arc::new(Mutex::new(KuboState { blocks: f.blocks.clone(), ..KuboState::default() }));
    let addr = kubo(k.clone()).await;
    let env = setup("gc-waits", IndexRef::Cid(f.index_cid.clone()), vec![]).await;
    let ipfs = ipfs_offer_with(addr, 10_000_000, true);
    env.offers.set_ipfs(Some(ipfs.clone()));
    let collections = || k.lock().unwrap().seen.iter().filter(|q| q.starts_with("repo/gc?")).count();
    assert!(env.registry.begin_fetch("chat"), "chat shows as fetching");
    assert_eq!(env.registry.collect_garbage(&ipfs).await, Ok(false), "it waits");
    assert_eq!(collections(), 0);
    // The fetch runs and ends; the collection that waited runs then.
    env.registry.fetch("chat", Some(ipfs.clone()), &|_| {}).await.unwrap();
    let s = env.registry.status("chat").unwrap();
    assert_eq!((s.via, s.pinned), (Some(ai_api::registry::FetchVia::Kubo), true), "{s:?}");
    assert_eq!(collections(), 1);
    assert!(k.lock().unwrap().blocks.contains_key(&f.cid_of("chat.gguf")), "the pinned weights stay");
    // With nothing under way it runs at once.
    assert_eq!(env.registry.collect_garbage(&ipfs).await, Ok(true));
    assert_eq!(collections(), 2);
}

#[tokio::test]
async fn with_ipfs_off_the_page_reads_the_settings_and_the_pin_list_on_disk() {
    let f = Fixture::new();
    let env = setup("ipfs-off", IndexRef::Cid(f.index_cid.clone()), vec![]).await;
    std::fs::create_dir_all(env.dir.join("db")).unwrap();
    let cid = f.cid_of("LICENSE");
    let list = json!({"pins": [
        {"cid": cid, "bytes": 24, "requestedBy": "model chat", "sinceUnix": 1_800_000_000u64},
        {"cid": cid, "bytes": 24, "requestedBy": "checkpoint of session s-1", "sinceUnix": 1_800_000_001u64},
    ]});
    std::fs::write(env.dir.join("db").join("pins.json"), list.to_string()).unwrap();
    let (code, v) = env.get("/ai/v1/ipfs").await;
    assert_eq!(code, 200, "{v}");
    assert_eq!(
        (v["state"].as_str(), v["storageGb"].as_f64(), v["announce"].as_bool()),
        (Some("off"), Some(10.0), Some(false))
    );
    assert_eq!((v["storedBytes"].as_u64(), v["limitBytes"].as_u64()), (Some(24), Some(10_000_000_000)));
    assert_eq!(ipfs_model(&v, "chat")["files"], 1);
    assert_eq!(v["other"][0]["requestedBy"], "checkpoint of session s-1");
    // The page's settings hold while it is off too, and a limit below what
    // the pins on disk hold is refused.
    let (code, v) = env.post("/ai/v1/ipfs/settings", json!({"storageGb": 2.5, "announce": true})).await;
    assert_eq!(code, 200, "{v}");
    assert_eq!(
        (v["storageGb"].as_f64(), v["announce"].as_bool(), v["limitBytes"].as_u64()),
        (Some(2.5), Some(true), Some(2_500_000_000))
    );
    let (code, _) = env.post("/ai/v1/ipfs/settings", json!({"storageGb": 1e-8})).await;
    assert_eq!(code, 409);
    // Pins and proofs need Kubo running.
    let (code, v) = env.get("/ai/v1/ipfs/pins").await;
    assert_eq!((code, v["error"]["code"].as_str()), (503, Some("offer_unavailable")), "{v}");
    assert!(v["error"]["message"].as_str().unwrap().contains(" is off;"), "the page's off card reads this: {v}");
}
