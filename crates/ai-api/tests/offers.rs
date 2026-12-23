//! The offers' management routes, against stand-ins: a Kubo RPC API from
//! a map of blocks, a sandbox backend that records its calls, and the real
//! internet access proxy on loopback.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::convert::Infallible;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ai_api::gpus::GpuOffer;
use ai_api::offers::{EgressOffer, HostBackend, HostOffer, IpfsOffer, OfferSwitch, SwitchFuture};
use ai_api::{serve_local, ApiState, Mode, Offers, Running};
use ai_egress::{Egress, EgressConfig, ProviderPolicy};
use ai_engines::{Engines, SupervisorOptions};
use ai_host::{
    Backend, BoxFuture, Checkpoint, ExecOutput, ExecRequest, GpuDevice, GuestStatus, HostError, Limits, SessionId,
    SessionNet, SessionRange, SessionSpec, SessionTrust, SleepInfo, WakeInfo,
};
use ai_storage::{KuboClient, Pinner, Serving};
use ai_store::{NewKey, Store};
use ai_types::{Offer, OfferState};
use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response};
use hyper_util::rt::TokioIo;
use serde_json::{json, Value};
use tokio::net::TcpListener;

const OWNER: &str = "owner-token-for-offer-tests";

struct Env {
    api: String,
    client: reqwest::Client,
    store: Arc<Store>,
    _running: Running,
}

async fn setup(offers: Arc<Offers>) -> Env {
    let engines = Engines::new(SupervisorOptions::default()).unwrap();
    let store = Arc::new(Store::open_in_memory().unwrap());
    let state = ApiState::with_offers(engines, store.clone(), OWNER.into(), Mode::Local, offers, None).unwrap();
    let running = serve_local(state, 0).await.unwrap();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    Env { api: format!("http://127.0.0.1:{}", running.port), client, store, _running: running }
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
    let d = std::env::temp_dir().join(format!("ai-api-offers-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[tokio::test]
async fn offers_are_listed_with_their_states_and_the_machine() {
    let offers = Offers::new();
    offers.set_state(Offer::Inference, OfferState::Running { detail: None });
    offers.set_state(Offer::Ipfs, OfferState::Failed { reason: "Kubo not found".into() });
    offers.set_state(Offer::InternetAccess, OfferState::Starting { detail: None });
    let env = setup(offers).await;
    let (status, v) = env.get("/ai/v1/offers").await;
    assert_eq!(status, 200, "{v}");
    let list = v["offers"].as_array().unwrap();
    let names: Vec<&str> = list.iter().map(|o| o["offer"].as_str().unwrap()).collect();
    assert_eq!(names, ["inference", "vm", "hosting", "ipfs", "internet-access"]);
    // Inference on, with no model ready yet, is starting.
    assert_eq!(list[0]["state"], "starting");
    assert_eq!(list[1]["state"], "off");
    assert_eq!(list[3], json!({"offer": "ipfs", "state": "failed", "reason": "Kubo not found"}));
    assert_eq!(list[4]["state"], "starting");
    assert!(v["machine"]["cpu"].is_object());
    assert_eq!(v["suggestions"].as_array().unwrap().len(), 5);
    assert!(v["guard"].is_null());
}

#[tokio::test]
async fn offers_that_are_off_or_failed_say_so_and_keys_are_refused() {
    let offers = Offers::new();
    offers.set_state(Offer::Vm, OfferState::Failed { reason: "runsc not found".into() });
    let env = setup(offers).await;
    let (status, v) = env.post("/ai/v1/ipfs/pins", json!({"cid": "bafkqaaa"})).await;
    assert_eq!(status, 503);
    assert_eq!(v["error"]["code"], "offer_unavailable");
    assert!(v["error"]["message"].as_str().unwrap().contains("Provider screen"), "{v}");
    let (status, v) = env.get("/ai/v1/vm/sessions").await;
    if cfg!(any(target_os = "linux", target_os = "macos", windows)) {
        assert_eq!(status, 503);
        assert!(v["error"]["message"].as_str().unwrap().contains("runsc not found"), "{v}");
    } else {
        // A system with no backend says why in the words the page shows.
        assert_eq!((status, v["error"]["code"].as_str()), (501, Some("not_supported")), "{v}");
        assert_eq!(v["error"]["message"], "Sandboxes run on Linux, macOS and Windows; this system runs none.");
    }
    let (status, _) = env.post("/ai/v1/egress/sessions", json!({})).await;
    assert_eq!(status, 503);

    let now = ai_store::now_unix();
    let key = env
        .store
        .create_key(
            NewKey {
                name: "app".into(),
                models: None,
                origins: vec![],
                expires_at: now + 60,
                sessions: false,
                mcp: false,
            },
            now,
        )
        .unwrap()
        .key;
    let r = env.client.get(format!("{}/ai/v1/offers", env.api)).bearer_auth(&key).send().await.unwrap();
    assert_eq!(r.status(), 403, "the offers are the owner's");
}

// IPFS, against a Kubo RPC stand-in.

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
    let _ = req.into_body().collect().await;
    let arg = query.get("arg").cloned().unwrap_or_default();
    let mut s = st.lock().unwrap();
    let ok = |v: Value| Response::new(Full::new(Bytes::from(v.to_string())));
    let fail = |msg: &str| {
        let mut r = Response::new(Full::new(Bytes::from(json!({"Message": msg, "Code": 0}).to_string())));
        *r.status_mut() = hyper::StatusCode::INTERNAL_SERVER_ERROR;
        r
    };
    Ok(match path.as_str() {
        "id" => ok(json!({"ID": "12D3KooWFakeKuboForApiTests"})),
        "block/get" => match s.blocks.get(&arg) {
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

#[tokio::test]
async fn ipfs_pins_list_and_proofs() {
    let content = b"hello offers".to_vec();
    let cid = ai_storage::proof::cid_for(ai_storage::proof::RAW, &content);
    let kubo = Arc::new(Mutex::new(KuboState::default()));
    kubo.lock().unwrap().blocks.insert(cid.to_string(), content);
    let addr = fake_kubo(kubo.clone()).await;
    let client = KuboClient::new(addr);
    let pinner = Pinner::open(client.clone(), 1_000, None).unwrap();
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
    let env = setup(offers).await;

    let (status, v) = env.post("/ai/v1/ipfs/pins", json!({"cid": cid.to_string(), "requestedBy": "agent-1"})).await;
    assert_eq!(status, 201, "{v}");
    assert_eq!((v["cid"].as_str().unwrap(), v["bytes"].as_u64().unwrap()), (cid.to_string().as_str(), 12));
    assert_eq!(v["requestedBy"], "agent-1");
    assert!(kubo.lock().unwrap().pins.contains(&cid.to_string()));

    let (status, v) = env.get("/ai/v1/ipfs/pins").await;
    assert_eq!(status, 200);
    assert_eq!(v["data"].as_array().unwrap().len(), 1);
    assert_eq!((v["storedBytes"].as_u64(), v["freeBytes"].as_u64()), (Some(12), Some(988)));

    let challenge = json!({"root": cid.to_string(), "seed": "07".repeat(32), "blocks": 8, "answerWithinMs": 30000});
    let (status, v) = env.post("/ai/v1/ipfs/prove", challenge).await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(v["root"], cid.to_string());
    assert_eq!(v["blocks"][0]["cid"], cid.to_string());
    assert_eq!(v["blocks"][0]["data"], "aGVsbG8gb2ZmZXJz", "the block's bytes, base64");

    let other = ai_storage::proof::cid_for(ai_storage::proof::RAW, b"never pinned");
    let (status, _) = env
        .post(
            "/ai/v1/ipfs/prove",
            json!({"root": other.to_string(), "seed": "00".repeat(32), "blocks": 1, "answerWithinMs": 1}),
        )
        .await;
    assert_eq!(status, 404);
    let (status, _) = env.post("/ai/v1/ipfs/pins", json!({"cid": "not a cid"})).await;
    assert_eq!(status, 400);
    let (status, v) = env.post("/ai/v1/ipfs/pins", json!({"cid": other.to_string()})).await;
    assert_eq!(status, 502, "Kubo has no such block: {v}");
}

// VM sessions, on a backend that records its calls.

#[derive(Default)]
struct SetupPause {
    entered: tokio::sync::Notify,
    resume: tokio::sync::Notify,
}

impl SetupPause {
    async fn wait(&self) {
        self.entered.notify_one();
        self.resume.notified().await;
    }
}

#[derive(Default)]
struct FakeBackend {
    calls: Mutex<Vec<String>>,
    pause_setup: Option<Arc<SetupPause>>,
    /// Answers to `name`, "fake" when unset.
    called: Option<&'static str>,
    /// The trust each session was created with.
    trust: Mutex<Vec<Option<SessionTrust>>>,
    /// Why it runs no session from the network, as Firecracker without
    /// its jailer says.
    network_refused: Option<&'static str>,
}

impl FakeBackend {
    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
    fn call(&self, what: String) {
        self.calls.lock().unwrap().push(what);
    }
}

impl Backend for FakeBackend {
    fn name(&self) -> &'static str {
        self.called.unwrap_or("fake")
    }
    fn network_refusal(&self) -> Option<String> {
        self.network_refused.map(String::from)
    }
    fn create<'a>(
        &'a self,
        spec: &'a SessionSpec,
        net: &'a SessionNet,
        restore: Option<&'a Path>,
    ) -> BoxFuture<'a, Result<(), HostError>> {
        Box::pin(async move {
            if let Some(pause) = &self.pause_setup {
                pause.wait().await;
            }
            self.trust.lock().unwrap().push(spec.trust.clone());
            self.call(format!("create {} {} {}", spec.id, net.guest_ip, restore.is_some()));
            Ok(())
        })
    }
    fn start<'a>(&'a self, id: &'a SessionId) -> BoxFuture<'a, Result<(), HostError>> {
        Box::pin(async move {
            self.call(format!("start {id}"));
            Ok(())
        })
    }
    fn sleep<'a>(&'a self, _: &'a SessionId) -> BoxFuture<'a, Result<SleepInfo, HostError>> {
        Box::pin(async {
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
    fn wake<'a>(&'a self, _: &'a SessionId, generation: u32) -> BoxFuture<'a, Result<WakeInfo, HostError>> {
        Box::pin(async move {
            if let Some(pause) = &self.pause_setup {
                pause.wait().await;
            }
            Ok(WakeInfo { generation, ..WakeInfo::default() })
        })
    }
    fn exec<'a>(&'a self, id: &'a SessionId, req: &'a ExecRequest) -> BoxFuture<'a, Result<ExecOutput, HostError>> {
        Box::pin(async move {
            self.call(format!("exec {id} {}", req.argv.join(" ")));
            Ok(ExecOutput { code: Some(0), stdout: req.argv.join(" ").into_bytes(), stderr: req.stdin.clone() })
        })
    }
    fn checkpoint<'a>(&'a self, id: &'a SessionId, dir: &'a Path) -> BoxFuture<'a, Result<Checkpoint, HostError>> {
        Box::pin(async move {
            self.call(format!("checkpoint {id}"));
            // A tar the host can move into place; its bytes don't count here.
            let sha256 = "ab".repeat(32);
            let path = dir.join(format!("{sha256}.tar"));
            std::fs::create_dir_all(dir)?;
            std::fs::write(&path, [0u8; 10_240])?;
            Ok(Checkpoint { path, sha256, bytes: 10_240 })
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
            Ok(())
        })
    }
}

fn max_limits() -> Limits {
    Limits { cpu_millis: 2000, memory_bytes: 1 << 30, disk_bytes: 1 << 30, pids: 512 }
}

/// The internet access proxy on a loopback port, letting traffic reach
/// loopback so a local site can stand in for the internet.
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

fn digest() -> String {
    format!("sha256:{}", "0".repeat(64))
}

#[tokio::test]
async fn disconnected_create_and_wake_keep_the_update_gate_until_backend_completion() {
    async fn disconnect(host: &HostOffer, pause: &SetupPause, setup: impl std::future::Future) {
        tokio::time::timeout(Duration::from_secs(10), async {
            tokio::select! {
                _ = setup => panic!("setup ended before reaching the backend"),
                _ = pause.entered.notified() => {}
            }
            assert_eq!(host.sessions_of(Offer::Vm), 0);
            assert!(host.has_active_sessions());
            pause.resume.notify_one();
            while host.sessions_of(Offer::Vm) == 0 {
                tokio::task::yield_now().await;
            }
            assert!(host.has_active_sessions());
        })
        .await
        .unwrap();
    }

    let pause = Arc::new(SetupPause::default());
    let dir = temp_dir("cancel-setup");
    let images = dir.join("images");
    std::fs::create_dir_all(images.join("rootfs")).unwrap();
    let vm = HostBackend {
        backend: Arc::new(FakeBackend { pause_setup: Some(pause.clone()), ..FakeBackend::default() }),
        max: max_limits(),
        images,
        max_sessions: 1,
        helper: None,
    };
    let range = SessionRange::DEFAULT;
    let host = HostOffer::new(BTreeMap::from([(Offer::Vm, vm)]), dir.join("checkpoints"), range, range.proxy());
    let req: ai_api::offers::CreateSession = serde_json::from_value(json!({
        "id": "work-1", "image": {"digest": digest(), "path": "rootfs"},
        "process": {"argv": ["sleep", "3600"]}, "sleep": {}
    }))
    .unwrap();
    let host = Arc::new(host);
    let offers = Offers::new();
    offers.set_host(Some(host.clone()));
    let id = req.id.clone().unwrap();
    disconnect(&host, &pause, offers.start_local(&host, req, None, None)).await;
    host.sleep(&id, None, None).await.unwrap();
    assert!(!host.has_active_sessions());
    disconnect(&host, &pause, offers.wake_local(&host, &id, Some(1), None)).await;
    host.stop(&id, None).await.unwrap();
    assert!(!host.has_active_sessions());
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn a_backend_that_refuses_the_networks_sessions_runs_only_this_computers() {
    let dir = temp_dir("network-refused");
    std::fs::create_dir_all(dir.join("images").join("rootfs")).unwrap();
    let why = "sessions from the network don't run, since they need Firecracker's jailer";
    let backend = Arc::new(FakeBackend { network_refused: Some(why), ..FakeBackend::default() });
    let vm = HostBackend {
        helper: None,
        backend: backend.clone(),
        max: max_limits(),
        images: dir.join("images"),
        max_sessions: 2,
    };
    let proxy = "127.0.0.1:3128".parse().unwrap();
    let host = HostOffer::new(BTreeMap::from([(Offer::Vm, vm)]), dir.join("checkpoints"), SessionRange::DEFAULT, proxy);
    let create = |id: &str| -> ai_api::offers::CreateSession {
        serde_json::from_value(json!({
            "id": id,
            "kind": "work",
            "image": {"digest": digest(), "path": "rootfs"},
            "process": {"argv": ["sleep", "3600"]},
        }))
        .unwrap()
    };
    // Serving turned on in the page changes no config: the refusal holds.
    let remote =
        ai_api::offers::Remote { requester: "peer".into(), checkpoint_key: [7; 32], checkpoint_bytes_each: 1 << 30 };
    match host.create_for(create("far-1"), None, None, None, Some(remote)).await {
        Err(ai_api::offers::HostFail::Unavailable(e)) => assert!(e.contains(why), "{e}"),
        other => panic!("a session from the network started: {:?}", other.map(|v| v.id)),
    }
    assert!(backend.calls().is_empty(), "nothing was created: {:?}", backend.calls());
    let local = host.create(create("near-1"), None, None).await.unwrap();
    assert_eq!(local.id.as_str(), "near-1");
}

#[tokio::test]
async fn vm_sessions_are_created_used_checkpointed_and_stopped() {
    let dir = temp_dir("vm");
    std::fs::create_dir_all(dir.join("images").join("rootfs")).unwrap();
    std::fs::create_dir_all(dir.join("checkpoints")).unwrap();
    let egress = egress(&dir).await;
    let SocketAddr::V4(proxy) = egress.listen else { panic!("an IPv4 proxy") };
    let backend = Arc::new(FakeBackend::default());
    let mut backends = BTreeMap::new();
    let images = dir.join("images");
    backends.insert(
        Offer::Vm,
        HostBackend { helper: None, backend: backend.clone(), max: max_limits(), images, max_sessions: 2 },
    );
    let host = Arc::new(HostOffer::new(backends, dir.join("checkpoints"), SessionRange::DEFAULT, proxy));
    let offers = Offers::new();
    offers.set_state(Offer::Vm, OfferState::Running { detail: None });
    offers.set_host(Some(host));
    offers.set_egress(Some(egress.clone()));
    let env = setup(offers).await;

    let create = json!({
        "id": "work-1",
        "kind": "work",
        "image": {"digest": digest(), "path": "rootfs"},
        "process": {"argv": ["sleep", "3600"]},
        "limits": {"cpu_millis": 1000, "memory_bytes": 268435456, "disk_bytes": 134217728, "pids": 64},
        "policy": {"allow": ["example.com"]},
    });
    let (status, v) = env.post("/ai/v1/vm/sessions", create.clone()).await;
    assert_eq!(status, 201, "{v}");
    assert_eq!(
        (v["id"].as_str(), v["state"].as_str(), v["offer"].as_str()),
        (Some("work-1"), Some("running"), Some("vm"))
    );
    assert_eq!(v["egressRecorded"], true);
    assert_eq!(v["proxy"], format!("http://{proxy}"));
    let guest = v["net"]["guest_ip"].as_str().unwrap().to_string();

    // The proxy knows the session now, by its address.
    let (status, v) = env.get("/ai/v1/egress/sessions/work-1").await;
    assert_eq!((status, v["active"].as_bool(), v["head"]["records"].as_u64()), (200, Some(true), Some(0)), "{v}");
    let (status, _) = env.delete("/ai/v1/egress/sessions/work-1").await;
    assert_eq!(status, 409, "a VM session's access ends with the session");
    let (status, _) = env.post("/ai/v1/vm/sessions", create.clone()).await;
    assert_eq!(status, 400, "the ID is taken");

    let (status, v) = env.post("/ai/v1/vm/sessions/work-1/exec", json!({"argv": ["echo", "hi"], "stdin": "in"})).await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(
        (v["code"].as_i64(), v["stdout"].as_str(), v["stderr"].as_str()),
        (Some(0), Some("echo hi"), Some("in"))
    );
    let (status, v) = env.post("/ai/v1/vm/sessions/work-1/checkpoint", json!({})).await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(v["sha256"], "ab".repeat(32));
    let (status, v) = env.get("/ai/v1/vm/sessions").await;
    assert_eq!((status, v["data"].as_array().unwrap().len()), (200, 1));

    let (status, v) = env.post("/ai/v1/vm/sessions/work-1/stop", json!({})).await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(v["checkpoints"][0]["sha256"], "ab".repeat(32));
    assert_eq!(v["egress"]["records"], 0, "the records' head goes into the record");
    assert_eq!(v["limits"]["cpu_millis"], 1000);
    let (status, _) = env.get("/ai/v1/vm/sessions/work-1").await;
    assert_eq!(status, 404);
    assert_eq!(
        backend.calls(),
        [
            format!("create work-1 {guest} false"),
            "start work-1".to_string(),
            "exec work-1 echo hi".to_string(),
            "checkpoint work-1".to_string(),
            "stop work-1".to_string(),
            "destroy work-1".to_string(),
        ]
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_gvisor_session_with_tls_recording_gets_the_proxys_authority() {
    let dir = temp_dir("vm-tls");
    std::fs::create_dir_all(dir.join("images").join("rootfs")).unwrap();
    std::fs::create_dir_all(dir.join("checkpoints")).unwrap();
    let egress = egress(&dir).await;
    let SocketAddr::V4(proxy) = egress.listen else { panic!("an IPv4 proxy") };
    let gvisor = Arc::new(FakeBackend { called: Some("gvisor"), ..FakeBackend::default() });
    let other = Arc::new(FakeBackend { called: Some("firecracker"), ..FakeBackend::default() });
    let mut backends = BTreeMap::new();
    let host_backend = |b: Arc<FakeBackend>| HostBackend {
        backend: b,
        max: max_limits(),
        images: dir.join("images"),
        max_sessions: 2,
        helper: None,
    };
    backends.insert(Offer::Vm, host_backend(gvisor.clone()));
    backends.insert(Offer::Hosting, host_backend(other.clone()));
    let host = Arc::new(HostOffer::new(backends, dir.join("checkpoints"), SessionRange::DEFAULT, proxy));
    let offers = Offers::new();
    offers.set_host(Some(host));
    offers.set_egress(Some(egress.clone()));
    let env = setup(offers).await;
    let create = |id: &str, kind: &str, record_tls: bool| {
        json!({
            "id": id,
            "kind": kind,
            "image": {"digest": digest(), "path": "rootfs"},
            "process": {"argv": ["sleep", "3600"]},
            "policy": {"record_tls": record_tls},
        })
    };

    let (status, v) = env.post("/ai/v1/vm/sessions", create("work-tls", "work", true)).await;
    assert_eq!(status, 201, "{v}");
    // The proxy knows the session by its run's name, the ID and a tag.
    let run = ai_egress::ClientId::new(v["record"]["egress_log"].as_str().unwrap()).unwrap();
    assert!(run.as_str().starts_with("work-tls."), "{run}");
    let (status, v) = env.post("/ai/v1/vm/sessions", create("work-plain", "work", false)).await;
    assert_eq!(status, 201, "{v}");
    let trust = gvisor.trust.lock().unwrap().clone();
    let given = trust[0].as_ref().expect("the session's trust");
    let ca = egress.egress.tls_trust(&run).unwrap();
    assert_eq!((&given.ca_pem, &given.bundle_pem), (&ca.ca_pem, &ca.bundle_pem));
    assert!(trust[1].is_none(), "no trust without record_tls");

    let (status, v) = env.post("/ai/v1/vm/sessions", create("svc-tls", "service", true)).await;
    assert_eq!(status, 400, "{v}");
    assert!(
        v["error"]["message"].as_str().unwrap().contains("record_tls needs the gvisor, vz or openvmm backend"),
        "{v}"
    );
    assert!(other.calls().is_empty(), "nothing was made");
    let (status, _) = env.get("/ai/v1/egress/sessions/svc-tls").await;
    assert_eq!(status, 404, "and nothing registered");

    // The suspended record leaves the authority out.
    let (status, v) = env.post("/ai/v1/vm/sessions/work-tls/suspend", json!({})).await;
    assert_eq!(status, 200, "{v}");
    assert!(v["spec"].get("trust").is_none(), "{v}");
    assert!(egress.egress.tls_trust(&run).is_none(), "access ended");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_session_gets_a_gpu_as_the_offer_gives_it_and_frees_it_when_it_ends() {
    let dir = temp_dir("vm-gpu");
    std::fs::create_dir_all(dir.join("images").join("rootfs")).unwrap();
    let gvisor = Arc::new(FakeBackend { called: Some("gvisor"), ..FakeBackend::default() });
    let firecracker = Arc::new(FakeBackend { called: Some("firecracker"), ..FakeBackend::default() });
    let mut backends = BTreeMap::new();
    let host_backend = |b: Arc<FakeBackend>| HostBackend {
        backend: b,
        max: max_limits(),
        images: dir.join("images"),
        max_sessions: 4,
        helper: None,
    };
    backends.insert(Offer::Vm, host_backend(gvisor.clone()));
    backends.insert(Offer::Hosting, host_backend(firecracker));
    let proxy = SessionRange::DEFAULT.proxy();
    let host = Arc::new(HostOffer::new(backends, dir.join("checkpoints"), SessionRange::DEFAULT, proxy));
    let offers = Offers::new();
    offers.set_host(Some(host.clone()));
    let env = setup(offers).await;
    let ask = |id: &str, kind: &str| {
        json!({"id": id, "kind": kind, "image": {"digest": digest(), "path": "rootfs"},
            "process": {"argv": ["sleep", "3600"]}, "gpu": {}})
    };
    let held = || async {
        let (_, v) = env.get("/ai/v1/offers").await;
        v["host"]["gpu"]["devices"][0]["heldBy"].clone()
    };

    // No offer gives GPUs: a plain refusal.
    let (status, v) = env.post("/ai/v1/vm/sessions", ask("g0", "work")).await;
    assert_eq!(status, 400, "{v}");
    assert!(v["error"]["message"].as_str().unwrap().contains("no GPU; its owner turns GPUs on"), "{v}");

    let t4 = GpuDevice {
        index: 0,
        uuid: "GPU-04e68399".into(),
        name: "Tesla T4".into(),
        memory_bytes: 15360 << 20,
        minor: 0,
        mig: false,
    };
    let given = GpuOffer { local: true, network: false, driver: "580.178.04".into(), devices: vec![t4] };
    host.gpus().set_offer(Offer::Vm, Some(given.clone()));
    host.gpus().set_offer(Offer::Hosting, Some(given));
    let (status, v) = env.post("/ai/v1/vm/sessions", ask("g1", "work")).await;
    assert_eq!(status, 201, "{v}");
    assert_eq!(v["record"]["gpu"]["uuid"], "GPU-04e68399");
    assert_eq!(v["record"]["gpu"]["memory_bytes"], 15360u64 << 20);
    assert_eq!(held().await, "g1");
    let (status, v) = env.post("/ai/v1/vm/sessions", ask("g2", "work")).await;
    assert_eq!(status, 429, "{v}");
    let mut sleepy = ask("g3", "work");
    sleepy["sleep"] = json!({});
    let (status, v) = env.post("/ai/v1/vm/sessions", sleepy).await;
    assert_eq!(status, 400, "{v}");
    assert!(v["error"]["message"].as_str().unwrap().contains("can't sleep"), "{v}");
    let (_, v) = env.post("/ai/v1/vm/sessions/g1/sleep", json!({})).await;
    assert!(v["error"]["message"].as_str().unwrap().contains("holds a GPU"), "{v}");
    let (status, _) = env.post("/ai/v1/vm/sessions/g1/stop", json!({})).await;
    assert_eq!(status, 200);
    assert_eq!(held().await, Value::Null, "the GPU is free once its session ends");

    // A backend other than gVisor refuses the grant, and the GPU is free again.
    let (status, v) = env.post("/ai/v1/vm/sessions", ask("s1", "service")).await;
    assert!(status >= 400, "{v}");
    assert!(v["error"]["message"].as_str().unwrap().contains("gVisor sessions only"), "{v}");
    assert_eq!(held().await, Value::Null, "a failed start frees its GPU");
    let (status, v) = env.post("/ai/v1/vm/sessions", ask("g4", "work")).await;
    assert_eq!(status, 201, "{v}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn vm_requests_past_the_hosts_limits_are_refused() {
    let dir = temp_dir("vm-limits");
    std::fs::create_dir_all(dir.join("images").join("rootfs")).unwrap();
    std::fs::create_dir_all(dir.join("elsewhere")).unwrap();
    let mut backends = BTreeMap::new();
    let fake = Arc::new(FakeBackend::default());
    backends.insert(
        Offer::Vm,
        HostBackend { helper: None, backend: fake, max: max_limits(), images: dir.join("images"), max_sessions: 1 },
    );
    let proxy = SessionRange::DEFAULT.proxy();
    let host = Arc::new(HostOffer::new(backends, dir.join("checkpoints"), SessionRange::DEFAULT, proxy));
    let offers = Offers::new();
    offers.set_host(Some(host));
    let env = setup(offers).await;
    let base = json!({"image": {"digest": digest(), "path": "rootfs"}, "process": {"argv": ["sleep", "1"]}});

    let mut too_big = base.clone();
    too_big["limits"] = json!({"cpu_millis": 4000, "memory_bytes": 268435456, "disk_bytes": 134217728, "pids": 64});
    let (status, v) = env.post("/ai/v1/vm/sessions", too_big).await;
    assert_eq!(status, 400);
    assert!(v["error"]["message"].as_str().unwrap().contains("cpu_millis"), "{v}");

    let mut outside = base.clone();
    outside["image"]["path"] = json!("../elsewhere");
    let (status, v) = env.post("/ai/v1/vm/sessions", outside).await;
    assert_eq!(status, 400, "{v}");

    let mut service = base.clone();
    service["kind"] = json!("service");
    let (status, v) = env.post("/ai/v1/vm/sessions", service).await;
    assert_eq!(status, 503, "hosting isn't running here: {v}");

    let (status, v) = env.post("/ai/v1/vm/sessions", base.clone()).await;
    assert_eq!(status, 201, "{v}");
    assert_eq!(v["egressRecorded"], false, "no proxy runs here");
    let (status, _) = env.post("/ai/v1/vm/sessions", base).await;
    assert_eq!(status, 429, "one session at most");
    let _ = std::fs::remove_dir_all(&dir);
}

// Internet access credentials.

async fn site() -> SocketAddr {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((s, _)) = l.accept().await else { return };
            tokio::spawn(async move {
                let svc =
                    service_fn(|_req| async { Ok::<_, Infallible>(Response::new(Full::new(Bytes::from("a page")))) });
                let _ = http1::Builder::new().serve_connection(TokioIo::new(s), svc).await;
            });
        }
    });
    addr
}

#[tokio::test]
async fn proxy_credentials_reach_a_site_and_the_request_is_recorded() {
    let dir = temp_dir("egress");
    let egress = egress(&dir).await;
    let offers = Offers::new();
    offers.set_state(Offer::InternetAccess, OfferState::Running { detail: None });
    offers.set_egress(Some(egress.clone()));
    let env = setup(offers).await;

    let r = env
        .client
        .post(format!("{}/ai/v1/egress/sessions", env.api))
        .bearer_auth(OWNER)
        .json(&json!({"id": "agent-7"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 201);
    assert_eq!(r.headers()["cache-control"], "no-store");
    let creds: Value = r.json().await.unwrap();
    assert_eq!((creds["id"].as_str(), creds["username"].as_str()), (Some("agent-7"), Some("agent-7")));
    assert_eq!(creds["proxy"], egress.listen.to_string());
    let password = creds["password"].as_str().unwrap();
    assert_eq!(password.len(), 48);

    let site = site().await;
    let proxy = reqwest::Proxy::http(format!("http://{}", egress.listen)).unwrap().basic_auth("agent-7", password);
    let through = reqwest::Client::builder().proxy(proxy).build().unwrap();
    let page = through.get(format!("http://{site}/hello")).send().await.unwrap().text().await.unwrap();
    assert_eq!(page, "a page");

    let (status, v) = env.get("/ai/v1/egress/sessions/agent-7").await;
    assert_eq!(status, 200, "{v}");
    assert_eq!((v["active"].as_bool(), v["head"]["records"].as_u64()), (Some(true), Some(1)));
    assert_eq!(v["records"][0]["path"], "/hello");
    assert_eq!(v["records"][0]["status"], 200);
    assert_eq!(v["head"]["sha256"].as_str().unwrap().len(), 64);

    let (status, v) = env.delete("/ai/v1/egress/sessions/agent-7").await;
    assert_eq!((status, v["head"]["records"].as_u64()), (200, Some(1)));
    let wrong = reqwest::Client::builder()
        .proxy(reqwest::Proxy::http(format!("http://{}", egress.listen)).unwrap().basic_auth("agent-7", password))
        .build()
        .unwrap();
    let r = wrong.get(format!("http://{site}/again")).send().await.unwrap();
    assert_eq!(r.status(), 407, "access ended with the session");
    let (status, v) = env.get("/ai/v1/egress/sessions/agent-7").await;
    assert_eq!((status, v["active"].as_bool()), (200, Some(false)));
    tokio::time::sleep(Duration::from_millis(10)).await;
    let _ = std::fs::remove_dir_all(&dir);
}

// Turning offers on and off.

/// A switch that records each call. Turning an offer on shows it starting,
/// then running a moment later, or failed when `refuse` names it; turning
/// one off shows it off. `broken` makes every call fail, as a choice that
/// can't be saved does.
struct FakeSwitch {
    offers: Arc<Offers>,
    calls: Mutex<Vec<(Offer, bool)>>,
    refuse: Option<(Offer, &'static str)>,
    broken: bool,
}

impl FakeSwitch {
    fn new(offers: &Arc<Offers>) -> Arc<FakeSwitch> {
        Arc::new(FakeSwitch { offers: offers.clone(), calls: Mutex::new(vec![]), refuse: None, broken: false })
    }

    fn calls(&self) -> Vec<(Offer, bool)> {
        self.calls.lock().unwrap().clone()
    }
}

impl OfferSwitch for FakeSwitch {
    fn set(&self, offer: Offer, on: bool) -> SwitchFuture<'_> {
        Box::pin(async move {
            if self.broken {
                return Err("cannot save the choice in offers.json: the disk is full".to_string());
            }
            self.calls.lock().unwrap().push((offer, on));
            if !on {
                self.offers.set_state(offer, OfferState::Off);
                return Ok(());
            }
            self.offers.set_state(offer, OfferState::Starting { detail: None });
            let offers = self.offers.clone();
            let refuse = self.refuse.filter(|(o, _)| *o == offer).map(|(_, why)| why.to_string());
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(100)).await;
                let state = match refuse {
                    Some(reason) => OfferState::Failed { reason },
                    None => OfferState::Running { detail: Some("started".into()) },
                };
                offers.set_state(offer, state);
            });
            Ok(())
        })
    }
}

#[tokio::test]
async fn the_owner_turns_offers_on_and_off() {
    let offers = Offers::new();
    let switch = Arc::new(FakeSwitch {
        refuse: Some((
            Offer::Vm,
            "the vm offer needs Linux, where gVisor and Firecracker run; this machine runs Windows",
        )),
        ..Arc::into_inner(FakeSwitch::new(&offers)).unwrap()
    });
    offers.set_switch(Some(switch.clone()));
    offers.set_state(Offer::InternetAccess, OfferState::Running { detail: None });
    let env = setup(offers.clone()).await;

    let (status, v) = env.post("/ai/v1/offers/internet-access", json!({"enabled": false})).await;
    assert_eq!((status, v), (200, json!({"offer": "internet-access", "state": "off"})));
    // The answer waits for the start to end.
    let (status, v) = env.post("/ai/v1/offers/internet-access", json!({"enabled": true})).await;
    assert_eq!((status, v), (200, json!({"offer": "internet-access", "state": "running", "detail": "started"})));
    let (status, v) = env.post("/ai/v1/offers/vm", json!({"enabled": true})).await;
    assert_eq!(status, 200);
    assert_eq!(v["state"], "failed");
    assert!(v["reason"].as_str().unwrap().ends_with("this machine runs Windows"), "{v}");
    let (status, v) = env.get("/ai/v1/offers").await;
    assert_eq!(status, 200);
    assert_eq!(
        v["offers"][1],
        json!({"offer": "vm", "state": "failed", "reason": "the vm offer needs Linux, where gVisor and Firecracker run; this machine runs Windows"})
    );
    assert_eq!(switch.calls(), [(Offer::InternetAccess, false), (Offer::InternetAccess, true), (Offer::Vm, true)]);

    for (path, body, want) in [
        ("/ai/v1/offers/cdn", json!({"enabled": true}), 404),
        ("/ai/v1/offers/ipfs", json!({"on": true}), 400),
        ("/ai/v1/offers/ipfs", json!({}), 400),
        ("/ai/v1/offers/ipfs", json!({"enabled": "yes"}), 400),
    ] {
        let (status, v) = env.post(path, body).await;
        assert_eq!(status, want, "{path}: {v}");
    }
    let r = env.client.get(format!("{}/ai/v1/offers/ipfs", env.api)).bearer_auth(OWNER).send().await.unwrap();
    assert_eq!(r.status(), 404, "only POST");
    assert_eq!(switch.calls().len(), 3, "a refused request turns nothing");
}

#[tokio::test]
async fn only_the_owner_turns_offers_on_and_off() {
    let offers = Offers::new();
    let switch = FakeSwitch::new(&offers);
    offers.set_switch(Some(switch.clone()));
    let env = setup(offers).await;
    let now = ai_store::now_unix();
    let key = env
        .store
        .create_key(
            NewKey {
                name: "app".into(),
                models: None,
                origins: vec![],
                expires_at: now + 60,
                sessions: false,
                mcp: false,
            },
            now,
        )
        .unwrap()
        .key;
    let url = format!("{}/ai/v1/offers/ipfs", env.api);
    let r = env.client.post(&url).bearer_auth(&key).json(&json!({"enabled": true})).send().await.unwrap();
    assert_eq!(r.status(), 403, "an app key can't");
    let r = env.client.post(&url).json(&json!({"enabled": true})).send().await.unwrap();
    assert_eq!(r.status(), 401, "no key can't");
    let r = env.client.post(&url).bearer_auth("not-the-owner").json(&json!({"enabled": true})).send().await.unwrap();
    assert_eq!(r.status(), 401);
    assert!(switch.calls().is_empty());
}

#[tokio::test]
async fn a_choice_that_cannot_be_kept_is_an_error_and_a_service_without_a_switch_says_so() {
    let offers = Offers::new();
    let env = setup(offers.clone()).await;
    let (status, v) = env.post("/ai/v1/offers/ipfs", json!({"enabled": true})).await;
    assert_eq!((status, v["error"]["code"].as_str()), (503, Some("offer_unavailable")), "{v}");

    let broken = Arc::new(FakeSwitch { broken: true, ..Arc::into_inner(FakeSwitch::new(&offers)).unwrap() });
    offers.set_switch(Some(broken));
    let (status, v) = env.post("/ai/v1/offers/ipfs", json!({"enabled": true})).await;
    assert_eq!(status, 500);
    assert_eq!(v["error"]["message"], "cannot save the choice in offers.json: the disk is full");
    assert_eq!(offers.state(Offer::Ipfs), OfferState::Off);
}

#[tokio::test]
async fn turning_the_vm_offer_off_ends_its_sessions() {
    let dir = temp_dir("vm-off");
    std::fs::create_dir_all(dir.join("images").join("rootfs")).unwrap();
    let backend = Arc::new(FakeBackend::default());
    let mut backends = BTreeMap::new();
    let vm = HostBackend {
        helper: None,
        backend: backend.clone(),
        max: max_limits(),
        images: dir.join("images"),
        max_sessions: 2,
    };
    backends.insert(Offer::Vm, vm.clone());
    backends.insert(Offer::Hosting, HostBackend { helper: None, max_sessions: 2, ..vm.clone() });
    let proxy = SessionRange::DEFAULT.proxy();
    let host = Arc::new(HostOffer::new(backends, dir.join("checkpoints"), SessionRange::DEFAULT, proxy));
    let offers = Offers::new();
    offers.set_host(Some(host.clone()));
    let env = setup(offers).await;
    let session = |id: &str, kind: &str| json!({"id": id, "kind": kind, "image": {"digest": digest(), "path": "rootfs"}, "process": {"argv": ["sleep", "1"]}});
    for (id, kind) in [("w-1", "work"), ("w-2", "work"), ("app-1", "service")] {
        let (status, v) = env.post("/ai/v1/vm/sessions", session(id, kind)).await;
        assert_eq!(status, 201, "{v}");
    }
    let (_, v) = env.get("/ai/v1/offers").await;
    assert_eq!((v["host"]["vmSessions"].as_u64(), v["host"]["hostingSessions"].as_u64()), (Some(2), Some(1)));

    assert_eq!(host.remove_backend(Offer::Vm, None).await, 2);
    assert_eq!(host.offers(), [Offer::Hosting]);
    let (_, v) = env.get("/ai/v1/vm/sessions").await;
    let ids: Vec<&str> = v["data"].as_array().unwrap().iter().map(|s| s["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["app-1"], "hosting carries on");
    let (status, v) = env.post("/ai/v1/vm/sessions", session("w-3", "work")).await;
    assert_eq!(status, 503, "{v}");
    assert!(
        backend.calls().contains(&"destroy w-1".to_string()) && backend.calls().contains(&"destroy w-2".to_string())
    );

    host.add_backend(Offer::Vm, vm);
    let (status, v) = env.post("/ai/v1/vm/sessions", session("w-3", "work")).await;
    assert_eq!(status, 201, "on again: {v}");
    let _ = std::fs::remove_dir_all(&dir);
}
