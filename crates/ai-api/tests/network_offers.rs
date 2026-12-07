//! The VM, IPFS and internet access offers between computers on the
//! network, through each computer's API, on localhost. A provider's sandbox
//! is a stand-in that answers commands, and its Kubo a stand-in RPC API
//! that serves blocks from a map; gVisor and Firecracker need Linux and
//! root. The internet access proxies are the real ones.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::convert::Infallible;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ai_api::network_offers::{NetExit, NetworkEgress, NetworkHold, NetworkSessions, SessionRules};
use ai_api::offers::{far_policy, EgressOffer, HostBackend, HostOffer, IpfsOffer};
use ai_api::{serve_local, ApiState, Mode, Offers, Running};
use ai_egress::{basic_auth, ClientId, ClientPolicy, ClientRegistration, Egress, EgressConfig, ProviderPolicy};
use ai_engines::{Engines, SupervisorOptions};
use ai_host::{
    Backend, BoxFuture, Checkpoint, ExecOutput, ExecRequest, GuestStatus, HostError, Limits, SessionId, SessionNet,
    SessionRange, SessionSpec,
};
use ai_keys::serving::ServingKey;
use ai_net::{Keypair, Net, NetConfig, NetServices, NetworkId, PeerId, Pieces, Policy, ProviderSetup, Timing};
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
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const OWNER: &str = "owner-token-for-network-offer-tests";

fn temp_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ai-api-net-offers-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

// A sandbox whose commands echo their arguments. Each session's workspace
// is a folder, which `write NAME TEXT` writes a file in, and checkpoints
// and restores use ai-host's own tar code.

struct EchoBackend {
    root: PathBuf,
}

impl EchoBackend {
    fn workspace(&self, id: &SessionId) -> PathBuf {
        self.root.join(id.as_str())
    }
}

impl Backend for EchoBackend {
    fn name(&self) -> &'static str {
        "echo"
    }
    fn create<'a>(
        &'a self,
        spec: &'a SessionSpec,
        _: &'a SessionNet,
        restore: Option<&'a Path>,
    ) -> BoxFuture<'a, Result<(), HostError>> {
        Box::pin(async move {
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
    fn start<'a>(&'a self, _: &'a SessionId) -> BoxFuture<'a, Result<(), HostError>> {
        Box::pin(async { Ok(()) })
    }
    fn exec<'a>(&'a self, id: &'a SessionId, req: &'a ExecRequest) -> BoxFuture<'a, Result<ExecOutput, HostError>> {
        Box::pin(async move {
            if let [cmd, name, text] = req.argv.as_slice() {
                if cmd == "write" {
                    std::fs::write(self.workspace(id).join(name), text)?;
                }
            }
            Ok(ExecOutput { code: Some(0), stdout: req.argv.join(" ").into_bytes(), stderr: vec![] })
        })
    }
    fn checkpoint<'a>(&'a self, id: &'a SessionId, dir: &'a Path) -> BoxFuture<'a, Result<Checkpoint, HostError>> {
        Box::pin(async move { Ok(ai_host::workspace::checkpoint(&self.workspace(id), dir)?) })
    }
    fn status<'a>(&'a self, _: &'a SessionId) -> BoxFuture<'a, Result<GuestStatus, HostError>> {
        Box::pin(async { Ok(GuestStatus::Running) })
    }
    fn stop<'a>(&'a self, _: &'a SessionId) -> BoxFuture<'a, Result<(), HostError>> {
        Box::pin(async { Ok(()) })
    }
    fn destroy<'a>(&'a self, id: &'a SessionId) -> BoxFuture<'a, Result<(), HostError>> {
        Box::pin(async move {
            let _ = std::fs::remove_dir_all(self.workspace(id));
            Ok(())
        })
    }
}

/// The internet access proxy on a loopback port. It may reach loopback,
/// where the test's site runs.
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

/// The VM offer on the echo sandbox, and internet access, on `offers`.
async fn vm_offer(dir: &Path, offers: &Offers) -> Arc<EgressOffer> {
    std::fs::create_dir_all(dir.join("images").join("rootfs")).unwrap();
    let egress = egress(dir).await;
    let SocketAddr::V4(proxy) = egress.listen else { panic!("an IPv4 proxy") };
    let limits = Limits { cpu_millis: 2000, memory_bytes: 1 << 30, disk_bytes: 1 << 30, pids: 512 };
    let backend = Arc::new(EchoBackend { root: dir.join("workspaces") });
    let vm = HostBackend { helper: None, backend, max: limits, images: dir.join("images"), max_sessions: 4 };
    let backends = BTreeMap::from([(Offer::Vm, vm)]);
    let host = Arc::new(HostOffer::new(backends, dir.join("host").join("checkpoints"), SessionRange::DEFAULT, proxy));
    offers.set_state(Offer::Vm, OfferState::Running { detail: None });
    offers.set_host(Some(host));
    offers.set_state(Offer::InternetAccess, OfferState::Running { detail: None });
    offers.set_egress(Some(egress.clone()));
    egress
}

fn session_body() -> Value {
    json!({
        "kind": "work",
        "image": {"digest": format!("sha256:{}", "0".repeat(64)), "path": "rootfs"},
        "process": {"argv": ["sleep", "3600"]},
        "limits": {"cpu_millis": 1000, "memory_bytes": 268435456, "disk_bytes": 134217728, "pids": 64},
    })
}

// One computer: its API, its offers, and its host on the network.

struct Computer {
    api: String,
    client: reqwest::Client,
    net: Arc<Net>,
    offers: Arc<Offers>,
    _running: Running,
}

fn net_config(providers: Vec<ai_net::Multiaddr>, data_dir: Option<PathBuf>) -> NetConfig {
    NetConfig {
        network: NetworkId::new("6529-ai-api-offers-test").unwrap(),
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
        data_dir,
        dialing: ai_net::Dialing::DIRECT,
        onion_service: false,
        dial_private_addrs: true,
        post_quantum: true,
    }
}

async fn computer(offers: Arc<Offers>, providers: Vec<ai_net::Multiaddr>) -> Computer {
    computer_in(offers, providers, None).await
}

/// A computer whose network keeps its sessions' secrets in `data_dir`.
async fn computer_in(offers: Arc<Offers>, providers: Vec<ai_net::Multiaddr>, data_dir: Option<PathBuf>) -> Computer {
    let net = Arc::new(Net::start(net_config(providers, data_dir)).await.unwrap());
    let engines = Engines::new(SupervisorOptions::default()).unwrap();
    let store = Arc::new(Store::open_in_memory().unwrap());
    let state = ApiState::with_offers(engines, store, OWNER.into(), Mode::Local, offers.clone(), None).unwrap();
    state.set_network(Some(net.clone()));
    let running = serve_local(state, 0).await.unwrap();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    Computer { api: format!("http://127.0.0.1:{}", running.port), client, net, offers, _running: running }
}

impl Computer {
    fn addr(&self) -> ai_net::Multiaddr {
        format!("{}/p2p/{}", self.net.listening()[0], self.net.peer_id()).parse().unwrap()
    }

    /// Makes `names` on the network, served by the service's own adapters.
    fn provide(&self, names: &[&str]) {
        self.provide_with(names, SessionRules::default());
    }

    /// As `provide`, with `rules` for the sessions others start here.
    fn provide_with(&self, names: &[&str], rules: SessionRules) {
        self.provide_as(names, rules, 0x77);
    }

    /// As `provide_with`, under a serving key and an account of their own
    /// that `seed` makes, beside other providers in the same test.
    fn provide_as(&self, names: &[&str], rules: SessionRules, seed: u8) {
        struct NoEngine;
        impl ai_net::Engine for NoEngine {
            fn run(&self, _: &str, _: ai_net::Call) -> Pieces {
                // A closed channel: the reply ends at once.
                let (_, rx) = tokio::sync::mpsc::channel(1);
                ai_net::pieces_from(rx)
            }
        }
        self.net.set_services(NetServices {
            offers: names.iter().map(|n| n.to_string()).collect(),
            sessions: Some(Arc::new(
                NetworkSessions::new(self.offers.clone(), Arc::downgrade(&self.net)).with_rules(rules),
            )),
            hold: Some(Arc::new(NetworkHold::new(self.offers.clone()))),
            egress: Some(Arc::new(NetworkEgress::new(self.offers.clone()))),
            ipfs: self.offers.ipfs().and_then(|i| i.peer.clone()),
            isolation: Default::default(),
        });
        let key = Arc::new(ServingKey::from_secret([seed; 32]));
        let grant = ai_net::grant::sign_for_tests(
            &[seed; 32],
            &NetworkId::new("6529-ai-api-offers-test").unwrap(),
            1,
            &[key.public()],
        )
        .unwrap();
        self.net.set_provider(Some(ProviderSetup {
            key,
            grant,
            models: vec![],
            upstreams: vec![],
            engine: Arc::new(NoEngine),
        }));
    }

    async fn get(&self, path: &str) -> (u16, Value) {
        let r = self.client.get(format!("{}{path}", self.api)).bearer_auth(OWNER).send().await.unwrap();
        (r.status().as_u16(), r.json().await.unwrap_or(Value::Null))
    }

    async fn post(&self, path: &str, body: Value) -> (u16, Value) {
        let r = self.client.post(format!("{}{path}", self.api)).bearer_auth(OWNER).json(&body).send().await.unwrap();
        (r.status().as_u16(), r.json().await.unwrap_or(Value::Null))
    }

    /// Starts a session on `provider` over the network, and returns its
    /// status and answer.
    async fn start_on(&self, provider: &str, mut body: Value) -> (u16, Value) {
        body["provider"] = json!(provider);
        self.post("/ai/v1/network/sessions", body).await
    }

    /// Waits until the network shows the provider `peer` offering `offer`.
    async fn wait_for_peer(&self, peer: &str, offer: &str) {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let (_, v) = self.get("/ai/v1/network").await;
            let seen = v["status"]["providers"].as_array().is_some_and(|ps| {
                ps.iter().any(|p| {
                    p["peerId"] == peer && p["offers"].as_array().is_some_and(|o| o.iter().any(|x| x == offer))
                })
            });
            if seen {
                return;
            }
            assert!(Instant::now() < deadline, "no document from {peer}: {v}");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// Waits until the network shows another computer whose document names
    /// `offer`, connected, and returns its peer ID.
    async fn wait_for(&self, offer: &str) -> String {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let (_, v) = self.get("/ai/v1/network").await;
            let found = v["status"]["providers"].as_array().and_then(|ps| {
                ps.iter()
                    .find(|p| {
                        p["connected"] == true && p["offers"].as_array().is_some_and(|o| o.iter().any(|x| x == offer))
                    })
                    .map(|p| p["peerId"].as_str().unwrap().to_string())
            });
            if let Some(p) = found {
                return p;
            }
            assert!(Instant::now() < deadline, "no provider of {offer}: {v}");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
}

// A Kubo RPC stand-in: blocks and pins in a map.

#[derive(Default)]
struct KuboState {
    blocks: HashMap<String, Vec<u8>>,
    pins: BTreeSet<String>,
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
    let query: HashMap<String, String> = req
        .uri()
        .query()
        .unwrap_or("")
        .split('&')
        .filter_map(|kv| kv.split_once('=').map(|(k, v)| (k.to_string(), v.to_string())))
        .collect();
    let arg = query.get("arg").cloned().unwrap_or_default();
    let body = req.into_body().collect().await.map(|b| b.to_bytes()).unwrap_or_default();
    let mut s = st.lock().unwrap();
    let ok = |v: Value| Response::new(Full::new(Bytes::from(v.to_string())));
    let fail = |msg: &str| {
        let mut r = Response::new(Full::new(Bytes::from(json!({"Message": msg, "Code": 0}).to_string())));
        *r.status_mut() = hyper::StatusCode::INTERNAL_SERVER_ERROR;
        r
    };
    Ok(match path.as_str() {
        "id" => ok(json!({"ID": "12D3KooWFakeKuboForNetworkOfferTests"})),
        // Each added file is one raw block.
        "add" => {
            let start = body.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
            let end = body.windows(4).rposition(|w| w == b"\r\n--").unwrap();
            let data = body[start..end].to_vec();
            let cid = cid_for(RAW, &data).to_string();
            let size = data.len().to_string();
            s.blocks.insert(cid.clone(), data);
            ok(json!({"Name": "file", "Hash": cid, "Size": size}))
        }
        "block/get" | "cat" => match s.blocks.get(&arg) {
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

/// A site on loopback that answers every GET with "hello".
async fn site() -> SocketAddr {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((s, _)) = l.accept().await else { return };
            tokio::spawn(async move {
                let svc = service_fn(|_: Request<Incoming>| async {
                    Ok::<_, Infallible>(Response::new(Full::new(Bytes::from_static(b"hello"))))
                });
                let _ = http1::Builder::new().serve_connection(TokioIo::new(s), svc).await;
            });
        }
    });
    addr
}

/// Every file under `dir`.
fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            out.extend(files_under(&p));
        } else {
            out.push(p);
        }
    }
    out
}

/// What a resume sends: the suspended session's spec and its checkpoint.
fn resume_body(s: &Value) -> Value {
    let spec = &s["spec"];
    json!({
        "id": spec["id"],
        "kind": spec["kind"],
        "image": spec["image"],
        "process": spec["process"],
        "limits": spec["limits"],
        "policy": s["policy"],
        "restoreFrom": {"sha256": s["checkpoint"]["sha256"]},
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_session_starts_and_runs_on_another_computer_through_the_api() {
    let dir = temp_dir("session");
    let mine = temp_dir("session-requester");
    let provider_offers = Offers::new();
    vm_offer(&dir, &provider_offers).await;
    let provider = computer(provider_offers, vec![]).await;
    provider.provide(&["vm"]);
    let requester = computer_in(Offers::new(), vec![provider.addr()], Some(mine.clone())).await;
    let peer = requester.wait_for("vm").await;
    assert_eq!(peer, provider.net.peer_id().to_string());

    // Without "provider", the first provider whose document names the VM
    // offer.
    let (status, started) = requester.post("/ai/v1/network/sessions", session_body()).await;
    assert_eq!(status, 201, "{started}");
    assert_eq!(started["provider"], peer);
    let id = started["session"]["id"].as_str().unwrap().to_string();
    assert!(id.starts_with("n-") && id.len() == 34, "{id}");
    assert_eq!(started["session"]["requester"], format!("peer {}", requester.net.peer_id()));
    assert_eq!(started["session"]["state"], "running");

    let base = format!("/ai/v1/network/sessions/{peer}/{id}");
    let (status, out) =
        requester.post(&format!("{base}/exec"), json!({"argv": ["echo", "on", "the", "provider"]})).await;
    assert_eq!((status, out["stdout"].as_str()), (200, Some("echo on the provider")), "{out}");
    let (status, view) = requester.get(&base).await;
    assert_eq!((status, view["state"].as_str()), (200, Some("running")));
    let (_, listed) = requester.get("/ai/v1/network/sessions").await;
    assert_eq!(listed["data"][0]["provider"], peer);
    assert_eq!(listed["data"][0]["sessions"][0]["id"], id);

    // The provider's own API lists it, with whom it runs for.
    let (_, local) = provider.get("/ai/v1/vm/sessions").await;
    assert_eq!(local["data"][0]["id"], id);
    assert_eq!(local["data"][0]["requester"], format!("peer {}", requester.net.peer_id()));
    let (_, net) = provider.get("/ai/v1/network").await;
    assert_eq!(net["status"]["services"]["sessions"][0]["id"], id);

    // A bad request fails before it costs a stream; a session that isn't
    // this computer's is not found.
    let (status, e) = requester.post(&format!("{base}/exec"), json!({"argv": []})).await;
    assert_eq!(status, 400, "{e}");
    let (status, e) = requester.get(&format!("/ai/v1/network/sessions/{peer}/s-other")).await;
    assert_eq!((status, e["error"]["code"].as_str()), (404, Some("not_found")), "{e}");
    let (status, _) = requester.post(&format!("{base}/exec"), json!({"argv": ["write", "notes.txt", "kept"]})).await;
    assert_eq!(status, 200);

    // The requester's service starts again: a new peer ID, the same data
    // folder. It reaches the session, suspends it and resumes it.
    let first_peer = requester.net.peer_id();
    requester.net.stop().await;
    drop(requester);
    let requester = computer_in(Offers::new(), vec![provider.addr()], Some(mine.clone())).await;
    assert_ne!(requester.net.peer_id(), first_peer);
    requester.wait_for("vm").await;
    let (status, view) = requester.get(&base).await;
    assert_eq!((status, view["state"].as_str()), (200, Some("running")), "{view}");
    let (_, listed) = requester.get("/ai/v1/network/sessions").await;
    assert_eq!(listed["data"][0]["sessions"][0]["id"], id, "{listed}");
    let (status, s) = requester.post(&format!("{base}/suspend"), json!({})).await;
    assert_eq!(status, 200, "{s}");
    let (_, listed) = requester.get("/ai/v1/network/sessions").await;
    assert_eq!(listed["data"][0]["suspended"][0]["id"], id, "{listed}");

    // The secret is in the requester's data folder. None of the provider's
    // files holds it or the session's public key, the suspended session's
    // record included.
    let text = std::fs::read_to_string(ai_net::session_secrets::path(&mine)).unwrap();
    let held: Value = serde_json::from_str(&text).unwrap();
    let secret_hex = held["sessions"][0]["secret"].as_str().unwrap().to_string();
    let secret = ai_keys::hex::decode_fixed::<32>(&secret_hex).unwrap();
    let public = ServingKey::from_secret(secret).public();
    assert_eq!(id, ai_net::session::session_id(&public, None));
    let needles: [Vec<u8>; 4] = [
        secret_hex.as_bytes()[2..].to_vec(),
        secret.to_vec(),
        ai_keys::hex::encode0x(&public).as_bytes()[2..].to_vec(),
        public.to_vec(),
    ];
    let holds_no_key = |dir: &Path| {
        let files = files_under(dir);
        assert!(files.len() > 2, "{files:?}");
        for f in files {
            let bytes = std::fs::read(&f).unwrap();
            for n in &needles {
                assert!(!bytes.windows(n.len()).any(|w| w == n.as_slice()), "{} holds the session's key", f.display());
            }
        }
    };
    assert!(files_under(&dir).iter().any(|f| f.to_string_lossy().contains(&format!("{id}.json"))));
    holds_no_key(&dir);

    let mut resume = resume_body(&s);
    resume["provider"] = json!(peer);
    let (status, resumed) = requester.post("/ai/v1/network/sessions", resume).await;
    assert_eq!(status, 201, "{resumed}");
    assert_eq!(resumed["session"]["record"]["restored_from"]["suspended"], id);
    let ws = dir.join("workspaces").join(&id);
    assert_eq!(std::fs::read_to_string(ws.join("notes.txt")).unwrap(), "kept");
    holds_no_key(&dir);

    let (status, ended) = requester.post(&format!("{base}/stop"), json!({})).await;
    assert_eq!((status, ended["session"].as_str()), (200, Some(id.as_str())), "{ended}");
    let (_, local) = provider.get("/ai/v1/vm/sessions").await;
    assert_eq!(local["data"], json!([]));
    let (_, listed) = requester.get("/ai/v1/network/sessions").await;
    assert_eq!(listed["data"], json!([]), "the stopped session's secret is gone");
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&mine);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pin_is_checked_on_another_computer_through_the_api() {
    let kubo = Arc::new(Mutex::new(KuboState::default()));
    let data = b"a block the provider pins".to_vec();
    let cid = cid_for(RAW, &data);
    kubo.lock().unwrap().blocks.insert(cid.to_string(), data);
    let client = KuboClient::new(fake_kubo(kubo).await);
    let pinner = Pinner::open(client.clone(), 1 << 20, None).unwrap();
    pinner.pin(cid, "a test").await.unwrap();
    let serving = Serving { gateway: "127.0.0.1:45080".parse().unwrap(), local_content_only: true };
    let offers = Offers::new();
    offers.set_state(Offer::Ipfs, OfferState::Running { detail: None });
    offers.set_ipfs(Some(Arc::new(IpfsOffer {
        client,
        pinner,
        serving,
        announce: false,
        peer: None,
        filestore: false,
    })));
    let provider = computer(offers, vec![]).await;
    provider.provide(&["ipfs"]);
    let requester = computer(Offers::new(), vec![provider.addr()]).await;
    let peer = requester.wait_for("ipfs").await;

    let (status, r) = requester.post("/ai/v1/network/hold", json!({"provider": peer, "cid": cid.to_string()})).await;
    assert_eq!(status, 200, "{r}");
    let got = (r["verdict"].as_str(), r["answered"].as_u64(), r["dagBlocks"].as_u64());
    assert_eq!(got, (Some("held"), Some(1), Some(1)), "{r}");
    assert_eq!(r["allowedMs"], 30000);

    let other = cid_for(RAW, b"a block nobody pins");
    let (_, r) = requester.post("/ai/v1/network/hold", json!({"provider": peer, "cid": other.to_string()})).await;
    assert_eq!(r["verdict"], "failed");
    assert!(r["detail"].as_str().unwrap().contains("is not pinned here"), "{r}");
    let (_, net) = provider.get("/ai/v1/network").await;
    let s = &net["status"]["services"];
    assert_eq!((s["holdsAnswered"].as_u64(), s["holdsFailed"].as_u64()), (Some(1), Some(1)));

    // With the offer gone from its document, the provider refuses.
    provider.provide(&[]);
    let (status, e) = requester.post("/ai/v1/network/hold", json!({"provider": peer, "cid": cid.to_string()})).await;
    assert_eq!((status, e["error"]["code"].as_str()), (503, Some("offer_unavailable")), "{e}");
    let (status, _) = requester.post("/ai/v1/network/hold", json!({"provider": "nope", "cid": cid.to_string()})).await;
    assert_eq!(status, 400);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_sessions_request_leaves_through_another_providers_proxy() {
    let dir = temp_dir("egress");
    // The internet access provider.
    let exit_offers = Offers::new();
    let exit_proxy = egress(&dir.join("exit")).await;
    exit_offers.set_state(Offer::InternetAccess, OfferState::Running { detail: None });
    exit_offers.set_egress(Some(exit_proxy));
    let exit = computer(exit_offers, vec![]).await;
    exit.provide(&["internet-access"]);
    // The VM host, whose own proxy is the session's first hop.
    let vm_offers = Offers::new();
    let vm_proxy = vm_offer(&dir.join("vm"), &vm_offers).await;
    let vm_host = computer(vm_offers, vec![exit.addr()]).await;
    let exit_peer = vm_host.wait_for("internet-access").await;
    let site = site().await;

    let mut body = session_body();
    // A session here reaches no host until its list names one; this one
    // reaches every host but one.
    body["policy"] = json!({"egress_provider": exit_peer, "allow": ["*"], "deny": ["example.org"]});
    let (status, view) = vm_host.post("/ai/v1/vm/sessions", body).await;
    assert_eq!(status, 201, "{view}");
    let id = view["id"].as_str().unwrap().to_string();
    let tunnel = view["record"]["egress_provider"]["client"].as_str().unwrap().to_string();
    assert_eq!(view["record"]["egress_provider"]["peer"], exit_peer);
    assert_eq!(tunnel, ai_net::egress::client_id(&vm_host.net.peer_id(), &id));
    let (_, net) = exit.get("/ai/v1/network").await;
    assert_eq!(net["status"]["services"]["tunnels"][0]["session"], id, "{net}");

    // The session's guest would reach the proxy from its own address; the
    // test reaches it with a password instead, under the name the proxy
    // keeps the session's records under, and with the session's exit.
    let policy = ClientPolicy { egress_provider: Some(exit_peer.clone()), ..ClientPolicy::default() };
    let peer: PeerId = exit_peer.parse().unwrap();
    let to = NetExit::new(&vm_host.net, peer, &id, far_policy(&policy));
    let client = ClientId::new(view["record"]["egress_log"].as_str().unwrap()).unwrap();
    let reg = ClientRegistration::with_token(client.clone(), "pw", policy).with_exit(Arc::new(to));
    vm_proxy.egress.register(reg).unwrap();
    let mut s = TcpStream::connect(vm_proxy.listen).await.unwrap();
    let auth = basic_auth(&client, "pw");
    let req = format!(
        "GET http://{site}/hello HTTP/1.1\r\nHost: {site}\r\nProxy-Authorization: {auth}\r\nConnection: close\r\n\r\n"
    );
    s.write_all(req.as_bytes()).await.unwrap();
    let mut answer = Vec::new();
    s.read_to_end(&mut answer).await.unwrap();
    let answer = String::from_utf8_lossy(&answer);
    assert!(answer.starts_with("HTTP/1.1 200") && answer.ends_with("hello"), "{answer}");

    // The VM host's proxy read and recorded the request, naming the exit.
    // Each proxy writes a connection's record once the connection closes,
    // which can come after the client has read its whole answer, so the
    // test waits for each record to be written.
    let path = vm_proxy.egress.records_path(&client);
    let near = eventually("the VM host's record", || {
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        text.lines().last().map(|l| serde_json::from_str::<Value>(l).unwrap())
    })
    .await;
    assert_eq!((near["method"].as_str(), near["path"].as_str()), (Some("GET"), Some("/hello")));
    assert_eq!(near["egress_provider"], exit_peer);
    // The internet access provider recorded the connection under the
    // tunnel's client, and its API shows it.
    let mut far = Value::Null;
    for _ in 0..100 {
        let (status, got) = exit.get(&format!("/ai/v1/egress/sessions/{tunnel}")).await;
        far = got;
        if status == 200 && far["head"]["records"].as_u64() >= Some(1) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(far["head"]["records"], 1, "the internet access provider's record: {far}");
    let rec = &far["records"][0];
    assert_eq!((rec["method"].as_str(), rec["host"].as_str()), (Some("CONNECT"), Some("127.0.0.1")), "{far}");
    assert_eq!((rec["port"].as_u64(), rec["status"].as_u64()), (Some(u64::from(site.port())), Some(200)));
    assert!(rec["bytes_down"].as_u64().unwrap() > 5, "{rec}");
    let far_head = far["head"].clone();

    // Stopping the session closes the tunnel, and its record keeps the head
    // of the other provider's records.
    let (status, ended) = vm_host.post(&format!("/ai/v1/vm/sessions/{id}/stop"), json!({})).await;
    assert_eq!(status, 200, "{ended}");
    let ep = &ended["egress_provider"];
    assert_eq!(ep["records"], far_head, "{ended}");
    assert_eq!(ep["error"], Value::Null);
    let (_, net) = exit.get("/ai/v1/network").await;
    assert_eq!(net["status"]["services"]["tunnels"], json!([]));
    let (_, far) = exit.get(&format!("/ai/v1/egress/sessions/{tunnel}")).await;
    assert_eq!(far["active"], false);

    // A session whose policy names a provider that makes no such offer
    // doesn't start.
    let mut body = session_body();
    body["policy"] = json!({"egress_provider": vm_host.net.peer_id().to_string()});
    let (status, e) = vm_host.post("/ai/v1/vm/sessions", body).await;
    assert_eq!((status, e["error"]["code"].as_str()), (503, Some("offer_unavailable")), "{e}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Asks `check` every 100 ms, for up to 10 seconds, until it has an answer.
async fn eventually<T>(what: &str, mut check: impl FnMut() -> Option<T>) -> T {
    for _ in 0..100 {
        if let Some(found) = check() {
            return found;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("{what} didn't come within 10 seconds");
}

/// The IPFS offer on a stand-in for Kubo.
fn ipfs_offer(addr: SocketAddr) -> Arc<IpfsOffer> {
    let client = KuboClient::new(addr);
    let pinner = Pinner::open(client.clone(), 1 << 30, None).unwrap();
    let serving = Serving { gateway: "127.0.0.1:45080".parse().unwrap(), local_content_only: true };
    Arc::new(IpfsOffer { client, pinner, serving, announce: false, peer: None, filestore: false })
}

/// The secret this computer holds for the session `id`.
fn secret_of(data_dir: &Path, id: &str) -> [u8; 32] {
    let held: Value = serde_json::from_slice(&std::fs::read(ai_net::session_secrets::path(data_dir)).unwrap()).unwrap();
    let entry = held["sessions"].as_array().unwrap().iter().find(|s| s["id"] == id).unwrap();
    ai_keys::hex::decode_fixed::<32>(entry["secret"].as_str().unwrap()).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_requesters_checkpoints_are_its_own_on_the_provider_and_on_ipfs() {
    let dir = temp_dir("owners");
    let (mine, theirs) = (temp_dir("owners-a"), temp_dir("owners-b"));
    let kubo = Arc::new(Mutex::new(KuboState::default()));
    let provider_offers = Offers::new();
    vm_offer(&dir, &provider_offers).await;
    provider_offers.set_state(Offer::Ipfs, OfferState::Running { detail: None });
    let kubo_addr = fake_kubo(kubo.clone()).await;
    provider_offers.set_ipfs(Some(ipfs_offer(kubo_addr)));
    let provider = computer(provider_offers, vec![]).await;
    let limit = 8192;
    provider.provide_with(&["vm"], SessionRules { uids: vec![1000], checkpoint_bytes_each: limit });
    // Another provider, which A lists too, and which never sees A's
    // session.
    let other_dir = temp_dir("owners-c");
    let other_offers = Offers::new();
    vm_offer(&other_dir, &other_offers).await;
    other_offers.set_state(Offer::Ipfs, OfferState::Running { detail: None });
    other_offers.set_ipfs(Some(ipfs_offer(kubo_addr)));
    let other = computer(other_offers, vec![]).await;
    other.provide_as(&["vm"], SessionRules::default(), 0x78);
    let a = computer_in(Offers::new(), vec![provider.addr(), other.addr()], Some(mine.clone())).await;
    let b = computer_in(Offers::new(), vec![provider.addr()], Some(theirs.clone())).await;
    let peer = provider.net.peer_id().to_string();
    a.wait_for_peer(&peer, "vm").await;
    b.wait_for("vm").await;
    let checkpoints = dir.join("host").join("checkpoints");

    // A's checkpoint goes to IPFS encrypted with its own key, which comes
    // from the session's secret, and opens to the tar the provider keeps.
    let (status, started) = a.start_on(&peer, session_body()).await;
    assert_eq!(status, 201, "{started}");
    let id = started["session"]["id"].as_str().unwrap().to_string();
    let base = format!("/ai/v1/network/sessions/{peer}/{id}");
    a.post(&format!("{base}/exec"), json!({"argv": ["write", "notes.txt", "a's notes"]})).await;
    let (status, cp) = a.post(&format!("{base}/checkpoint"), json!({})).await;
    assert_eq!((status, cp["stored"].as_str()), (200, Some("ipfs")), "{cp}");
    let (sha, cid) = (cp["sha256"].as_str().unwrap().to_string(), cp["cid"].as_str().unwrap().to_string());
    let sealed = kubo.lock().unwrap().blocks.get(&cid).cloned().unwrap();
    let tar = std::fs::read(checkpoints.join(format!("{sha}.tar"))).unwrap();
    let owner = ai_net::session::checkpoint_key(&secret_of(&mine, &id));
    let key = ai_net::session::checkpoint_file_key(&owner, &ai_keys::hex::decode_fixed::<32>(&sha).unwrap());
    assert_eq!(ai_api::checkpoint_cipher::open(&sealed, &key).unwrap(), tar);
    assert!(!sealed.windows(9).any(|w| w == b"a's notes"));
    // A keeps the checkpoint's key, which outlasts the session's secret.
    let held = std::fs::read_to_string(ai_net::session_secrets::path(&mine)).unwrap();
    assert!(held.contains(&sha) && held.contains(&ai_keys::hex::encode(&key)), "{held}");
    // The provider keeps neither the key nor the session's: only a check.
    let index = std::fs::read_to_string(dir.join("host").join("checkpoints.json")).unwrap();
    assert!(index.contains(&sha) && !index.contains(&ai_keys::hex::encode(&key)), "{index}");
    assert!(!index.contains(&ai_keys::hex::encode(&owner)));

    // B can't restore it: not by its SHA-256 from the provider's disk, and
    // not by its CID, which its start has no key to open.
    let mut body = session_body();
    body["restoreFrom"] = json!({"sha256": sha});
    let (status, e) = b.start_on(&peer, body.clone()).await;
    assert_eq!(status, 400, "{e}");
    assert!(e["error"]["message"].as_str().unwrap().contains(&format!("no checkpoint {sha} of yours")), "{e}");
    body["restoreFrom"]["cid"] = json!(cid);
    let (status, e) = b.start_on(&peer, body).await;
    assert_eq!(status, 400, "{e}");
    assert!(e["error"]["message"].as_str().unwrap().contains("doesn't open with the checkpoint's key"), "{e}");

    // Nor can A restore a checkpoint of the provider's own session.
    let mut own = session_body();
    own["id"] = json!("w-own");
    let (status, _) = provider.post("/ai/v1/vm/sessions", own).await;
    assert_eq!(status, 201);
    provider.post("/ai/v1/vm/sessions/w-own/exec", json!({"argv": ["write", "secret.txt", "the owner's"]})).await;
    let (_, own_cp) = provider.post("/ai/v1/vm/sessions/w-own/checkpoint", json!({})).await;
    let own_sha = own_cp["sha256"].as_str().unwrap().to_string();
    let mut body = session_body();
    body["restoreFrom"] = json!({"sha256": own_sha});
    let (status, e) = a.start_on(&peer, body).await;
    assert_eq!(status, 400, "{e}");
    assert!(e["error"]["message"].as_str().unwrap().contains("of yours"), "{e}");

    // A restores its own in a new session, from the provider's disk: its
    // service adds the checkpoint's key to the start.
    let mut body = session_body();
    body["restoreFrom"] = json!({"sha256": sha});
    let (status, v) = a.start_on(&peer, body).await;
    assert_eq!(status, 201, "{v}");
    let id2 = v["session"]["id"].as_str().unwrap().to_string();
    assert_ne!(id2, id);
    assert_eq!(std::fs::read_to_string(dir.join("workspaces").join(&id2).join("notes.txt")).unwrap(), "a's notes");

    // On the other provider, which has never seen it, the checkpoint comes
    // through IPFS by its CID, opened with the key A kept.
    let other_peer = other.net.peer_id().to_string();
    a.wait_for_peer(&other_peer, "vm").await;
    let mut body = session_body();
    body["restoreFrom"] = json!({"sha256": sha, "cid": cid});
    let (status, v) = a.start_on(&other_peer, body).await;
    assert_eq!(status, 201, "{v}");
    assert_eq!(v["session"]["record"]["restored_from"]["cid"], json!(cid));
    let id3 = v["session"]["id"].as_str().unwrap();
    assert_eq!(std::fs::read_to_string(other_dir.join("workspaces").join(id3).join("notes.txt")).unwrap(), "a's notes");

    // Past A's limit a checkpoint is refused, and what was kept stays.
    let base2 = format!("/ai/v1/network/sessions/{peer}/{id2}");
    a.post(&format!("{base2}/exec"), json!({"argv": ["write", "big.txt", "x".repeat(8000)]})).await;
    let (status, e) = a.post(&format!("{base2}/checkpoint"), json!({})).await;
    assert_eq!((status, e["error"]["code"].as_str()), (507, Some("over_storage_limit")), "{e}");
    let msg = e["error"]["message"].as_str().unwrap();
    assert!(msg.contains(&format!("{limit} bytes of checkpoints")) && msg.contains("nothing was kept"), "{msg}");
    let mut kept = std::fs::read_dir(&checkpoints).unwrap().map(|e| e.unwrap().file_name()).collect::<Vec<_>>();
    kept.sort();
    let mut want = [format!("{sha}.tar"), format!("{own_sha}.tar")];
    want.sort();
    assert_eq!(kept, want.iter().map(std::ffi::OsString::from).collect::<Vec<_>>());
    let (_, view) = a.get(&base2).await;
    assert_eq!(view["record"]["checkpoints"], json!([]), "the refused checkpoint isn't in the record");
    // A suspend the limit refuses leaves the session running, workspace
    // and all.
    let (status, e) = a.post(&format!("{base2}/suspend"), json!({})).await;
    assert_eq!((status, e["error"]["code"].as_str()), (507, Some("over_storage_limit")), "{e}");
    let (_, view) = a.get(&base2).await;
    assert_eq!(view["state"], "running", "{view}");
    assert!(dir.join("workspaces").join(&id2).join("big.txt").is_file());

    // A session from the network runs as user 1000, unless the provider's
    // rules allow another. The provider runs four sessions at most.
    let (status, _) = a.post(&format!("{base}/stop"), json!({})).await;
    assert_eq!(status, 200);
    let mut root = session_body();
    root["process"]["uid"] = json!(0);
    let (status, e) = a.start_on(&peer, root.clone()).await;
    assert_eq!(status, 400, "{e}");
    assert!(e["error"]["message"].as_str().unwrap().contains("session_uids"), "{e}");
    let mut group = session_body();
    group["process"]["gid"] = json!(0);
    let (status, _) = a.start_on(&peer, group).await;
    assert_eq!(status, 400, "group 0 too");
    provider.provide_with(&["vm"], SessionRules { uids: vec![0, 1000], checkpoint_bytes_each: limit });
    let (status, v) = a.start_on(&peer, root).await;
    assert_eq!(status, 201, "{v}");
    // The provider's owner keeps choosing any user.
    let mut local = session_body();
    local["process"]["uid"] = json!(0);
    let (status, v) = provider.post("/ai/v1/vm/sessions", local).await;
    assert_eq!(status, 201, "{v}");
    for d in [&dir, &other_dir, &mine, &theirs] {
        let _ = std::fs::remove_dir_all(d);
    }
}
