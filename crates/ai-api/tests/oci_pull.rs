//! Container image pulls against a stand-in registry on loopback: its
//! token challenge, an index for two processors, a layer with a whiteout,
//! and what fails a pull. Every request goes through the pulls' own
//! proxy; the tests that pull let it reach loopback, and one keeps its
//! refusal of addresses that aren't public.

use std::collections::{BTreeMap, HashMap};
use std::convert::Infallible;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use ai_api::oci_pull::PullSetup;
use ai_api::offers::{HostBackend, HostOffer};
use ai_api::tools::proxy::ProxySetup;
use ai_api::{serve_local, ApiState, Mode, Offers, Running};
use ai_egress::ProviderPolicy;
use ai_engines::{Engines, SupervisorOptions};
use ai_host::oci;
use ai_host::{
    Backend, BoxFuture, Checkpoint, ExecOutput, ExecRequest, GuestStatus, HostError, ImageSpec, Limits, SessionId,
    SessionNet, SessionRange, SessionSpec,
};
use ai_store::Store;
use ai_types::{Offer, OfferState};
use bytes::Bytes;
use http_body_util::Full;
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response};
use hyper_util::rt::TokioIo;
use serde_json::{json, Value};
use tokio::net::TcpListener;

const OWNER: &str = "owner-token-for-pull-tests";
const TOKEN: &str = "stand-in-pull-token";

/// What the stand-in registry serves, by path, and what it was asked.
#[derive(Default)]
struct Served {
    /// Path to body and Content-Type.
    paths: HashMap<String, (Vec<u8>, String)>,
    asked: Vec<String>,
    port: u16,
}

async fn registry(served: Arc<Mutex<Served>>) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    served.lock().unwrap().port = port;
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else { return };
            let served = served.clone();
            tokio::spawn(async move {
                let svc = service_fn(move |req| answer(req, served.clone()));
                let _ = http1::Builder::new().serve_connection(TokioIo::new(stream), svc).await;
            });
        }
    });
    port
}

async fn answer(req: Request<Incoming>, served: Arc<Mutex<Served>>) -> Result<Response<Full<Bytes>>, Infallible> {
    let path = req.uri().path().to_string();
    let query = req.uri().query().unwrap_or("").to_string();
    let mut s = served.lock().unwrap();
    s.asked.push(path.clone());
    if path == "/token" {
        let ok = query.contains("service=stand-in") && query.contains("scope=repository%3Alibrary%2Fdemo%3Apull");
        let body = if ok { json!({ "token": TOKEN }) } else { json!({ "error": query }) };
        return Ok(Response::builder()
            .status(if ok { 200 } else { 400 })
            .body(Full::new(Bytes::from(body.to_string())))
            .unwrap());
    }
    let authorized =
        req.headers().get("authorization").and_then(|v| v.to_str().ok()) == Some(&format!("Bearer {TOKEN}"));
    if !authorized {
        let challenge = format!(
            r#"Bearer realm="http://127.0.0.1:{}/token",service="stand-in",scope="repository:library/demo:pull""#,
            s.port
        );
        return Ok(Response::builder()
            .status(401)
            .header("www-authenticate", challenge)
            .body(Full::new(Bytes::new()))
            .unwrap());
    }
    Ok(match s.paths.get(&path) {
        Some((body, kind)) => Response::builder()
            .header("content-type", kind.as_str())
            .body(Full::new(Bytes::from(body.clone())))
            .unwrap(),
        None => Response::builder().status(404).body(Full::new(Bytes::new())).unwrap(),
    })
}

fn digest_of(bytes: &[u8]) -> String {
    oci::sha256(bytes).to_string()
}

fn tar_of(entries: &[(&str, tar::EntryType, &str, u32)]) -> Vec<u8> {
    let mut b = tar::Builder::new(Vec::new());
    for (name, kind, data, mode) in entries {
        let mut h = tar::Header::new_ustar();
        h.set_entry_type(*kind);
        h.set_mode(*mode);
        h.set_mtime(1_000_000_000);
        if *kind == tar::EntryType::Symlink {
            h.set_size(0);
            b.append_link(&mut h, name, data).unwrap();
        } else {
            h.set_size(data.len() as u64);
            b.append_data(&mut h, name, data.as_bytes()).unwrap();
        }
    }
    b.into_inner().unwrap()
}

/// An image whose index lists this processor's manifest and another's:
/// two plain tar layers, the second deleting a file of the first.
struct Image {
    index_digest: String,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    manifest_digest: String,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    layers: Vec<(String, Vec<u8>)>,
}

fn image(served: &mut Served) -> Image {
    use tar::EntryType::{Directory, Regular, Symlink};
    let one = tar_of(&[
        ("etc/", Directory, "", 0o755),
        ("etc/os-release", Regular, "ID=stand-in\n", 0o644),
        ("etc/gone", Regular, "deleted by the layer above\n", 0o644),
        ("bin/", Directory, "", 0o755),
        ("bin/busybox", Regular, "#!/bin/true\n", 0o4755),
        ("bin/sh", Symlink, "busybox", 0o777),
    ]);
    let two = tar_of(&[("etc/.wh.gone", Regular, "", 0o644), ("etc/motd", Regular, "hello\n", 0o644)]);
    let config = br#"{"architecture":"amd64","os":"linux","rootfs":{"type":"layers","diff_ids":[]}}"#.to_vec();
    let layer_type = "application/vnd.oci.image.layer.v1.tar";
    let manifest = json!({
        "schemaVersion": 2,
        "mediaType": oci::OCI_MANIFEST,
        "config": {"mediaType": "application/vnd.oci.image.config.v1+json", "digest": digest_of(&config), "size": config.len()},
        "layers": [
            {"mediaType": layer_type, "digest": digest_of(&one), "size": one.len()},
            {"mediaType": layer_type, "digest": digest_of(&two), "size": two.len()},
        ],
    })
    .to_string()
    .into_bytes();
    let index = json!({
        "schemaVersion": 2,
        "mediaType": oci::OCI_INDEX,
        "manifests": [
            {"mediaType": oci::OCI_MANIFEST, "digest": format!("sha256:{}", "5".repeat(64)), "size": 10,
             "platform": {"architecture": "s390x", "os": "linux"}},
            {"mediaType": oci::OCI_MANIFEST, "digest": digest_of(&manifest), "size": manifest.len(),
             "platform": {"architecture": oci::host_architecture(), "os": "linux"}},
        ],
    })
    .to_string()
    .into_bytes();
    let base = "/v2/library/demo";
    let put = |s: &mut Served, kind: &str, bytes: &[u8], ct: &str| {
        s.paths.insert(format!("{base}/{kind}/{}", digest_of(bytes)), (bytes.to_vec(), ct.to_string()));
    };
    put(served, "manifests", &index, oci::OCI_INDEX);
    put(served, "manifests", &manifest, oci::OCI_MANIFEST);
    put(served, "blobs", &config, "application/octet-stream");
    put(served, "blobs", &one, "application/octet-stream");
    put(served, "blobs", &two, "application/octet-stream");
    Image {
        index_digest: digest_of(&index),
        manifest_digest: digest_of(&manifest),
        layers: vec![(digest_of(&one), one), (digest_of(&two), two)],
    }
}

/// A backend that records the image each session was made with.
#[derive(Default)]
struct Recorder {
    images: Mutex<Vec<ImageSpec>>,
}

impl Backend for Recorder {
    fn name(&self) -> &'static str {
        "gvisor"
    }
    fn create<'a>(
        &'a self,
        spec: &'a SessionSpec,
        _: &'a SessionNet,
        _: Option<&'a Path>,
    ) -> BoxFuture<'a, Result<(), HostError>> {
        Box::pin(async move {
            self.images.lock().unwrap().push(spec.image.clone());
            Ok(())
        })
    }
    fn start<'a>(&'a self, _: &'a SessionId) -> BoxFuture<'a, Result<(), HostError>> {
        Box::pin(async { Ok(()) })
    }
    fn exec<'a>(&'a self, _: &'a SessionId, _: &'a ExecRequest) -> BoxFuture<'a, Result<ExecOutput, HostError>> {
        Box::pin(async { Ok(ExecOutput { code: Some(0), stdout: vec![], stderr: vec![] }) })
    }
    fn checkpoint<'a>(&'a self, _: &'a SessionId, _: &'a Path) -> BoxFuture<'a, Result<Checkpoint, HostError>> {
        Box::pin(async { Err(HostError::NotSupported("no checkpoints here".into())) })
    }
    fn status<'a>(&'a self, _: &'a SessionId) -> BoxFuture<'a, Result<GuestStatus, HostError>> {
        Box::pin(async { Ok(GuestStatus::Running) })
    }
    fn stop<'a>(&'a self, _: &'a SessionId) -> BoxFuture<'a, Result<(), HostError>> {
        Box::pin(async { Ok(()) })
    }
    fn destroy<'a>(&'a self, _: &'a SessionId) -> BoxFuture<'a, Result<(), HostError>> {
        Box::pin(async { Ok(()) })
    }
}

struct Env {
    api: String,
    client: reqwest::Client,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    images: PathBuf,
    dir: PathBuf,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    backend: Arc<Recorder>,
    _running: Running,
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Env {
    async fn post(&self, path: &str, body: Value) -> (u16, Value) {
        let r = self.client.post(format!("{}{path}", self.api)).bearer_auth(OWNER).json(&body).send().await.unwrap();
        (r.status().as_u16(), r.json().await.unwrap_or(Value::Null))
    }

    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    async fn get(&self, path: &str) -> (u16, Value) {
        let r = self.client.get(format!("{}{path}", self.api)).bearer_auth(OWNER).send().await.unwrap();
        (r.status().as_u16(), r.json().await.unwrap_or(Value::Null))
    }
}

/// How a test's pulls go.
#[derive(Clone, Copy, PartialEq)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
enum Pulls {
    /// To the stand-in registry on loopback, over plain HTTP, making images
    /// as whoever runs the test: CI runs without root.
    Loopback,
    /// With the proxy's default rules, which refuse loopback.
    ProxyDefaults,
    /// As the service makes them: refused without root.
    AsTheService,
}

/// The service with a VM offer on the recording backend.
async fn setup(tag: &str, pulls: Pulls) -> Env {
    let dir = std::env::temp_dir().join(format!("ai-api-oci-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let images = dir.join("images");
    std::fs::create_dir_all(&images).unwrap();
    let backend = Arc::new(Recorder::default());
    let max = Limits { cpu_millis: 2000, memory_bytes: 1 << 30, disk_bytes: 1 << 30, pids: 512 };
    let vm = HostBackend { helper: None, backend: backend.clone(), max, images: images.clone(), max_sessions: 2 };
    let proxy = "127.0.0.1:3128".parse().unwrap();
    let mut host =
        HostOffer::new(BTreeMap::from([(Offer::Vm, vm)]), dir.join("checkpoints"), SessionRange::DEFAULT, proxy);
    let owners = oci::Owners::AsWhoeverRuns;
    match pulls {
        Pulls::Loopback => {
            let provider = ProviderPolicy { refuse_non_public: false, ..ProviderPolicy::default() };
            let proxy = ProxySetup { provider, tls_roots: None };
            host = host.with_pulls(PullSetup { proxy, scheme: "http", owners });
        }
        Pulls::ProxyDefaults => host = host.with_pulls(PullSetup { owners, ..PullSetup::default() }),
        Pulls::AsTheService => {}
    }
    let offers = Offers::new();
    offers.set_state(Offer::Vm, OfferState::Running { detail: None });
    offers.set_host(Some(Arc::new(host)));
    let engines = Engines::new(SupervisorOptions::default()).unwrap();
    let store = Arc::new(Store::open_in_memory().unwrap());
    let state = ApiState::with_offers(engines, store, OWNER.into(), Mode::Local, offers, None).unwrap();
    let running = serve_local(state, 0).await.unwrap();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    Env { api: format!("http://127.0.0.1:{}", running.port), client, images, dir, backend, _running: running }
}

#[cfg(not(target_os = "linux"))]
#[tokio::test]
async fn a_mac_or_windows_makes_no_image_and_fetches_nothing() {
    let served = Arc::new(Mutex::new(Served::default()));
    let port = registry(served.clone()).await;
    let img = image(&mut served.lock().unwrap());
    let env = setup("not-linux", Pulls::Loopback).await;
    let oci = format!("127.0.0.1:{port}/library/demo@{}", img.index_digest);
    let (status, v) = env.post("/ai/v1/vm/images", json!({ "oci": oci })).await;
    assert_eq!((status, v["error"]["code"].as_str()), (503, Some("offer_unavailable")), "{v}");
    assert!(message(&v).contains("makes no image from a container image"), "{v}");
    assert!(served.lock().unwrap().asked.is_empty(), "{:?}", served.lock().unwrap().asked);
}

fn message(v: &Value) -> String {
    v["error"]["message"].as_str().unwrap_or_default().to_string()
}

#[tokio::test]
async fn a_reference_with_a_tag_is_refused_before_anything_is_fetched() {
    let served = Arc::new(Mutex::new(Served::default()));
    let port = registry(served.clone()).await;
    let env = setup("tag", Pulls::Loopback).await;
    for oci in [format!("127.0.0.1:{port}/library/demo:latest"), format!("127.0.0.1:{port}/library/demo")] {
        let (status, v) = env.post("/ai/v1/vm/images", json!({ "oci": oci })).await;
        assert_eq!((status, v["error"]["code"].as_str()), (400, Some("invalid_request")), "{v}");
    }
    let (status, v) =
        env.post("/ai/v1/vm/sessions", json!({"image": {"oci": "debian:trixie"}, "process": {"argv": ["true"]}})).await;
    assert_eq!(status, 400, "{v}");
    assert!(message(&v).contains("names the tag \"trixie\""), "{v}");
    assert!(served.lock().unwrap().asked.is_empty(), "the registry was asked: {:?}", served.lock().unwrap().asked);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_pulls_proxy_refuses_a_registry_on_this_computers_own_addresses() {
    let served = Arc::new(Mutex::new(Served::default()));
    let port = registry(served.clone()).await;
    let img = image(&mut served.lock().unwrap());
    let env = setup("private", Pulls::ProxyDefaults).await;
    let oci = format!("127.0.0.1:{port}/library/demo@{}", img.index_digest);
    let (status, v) = env.post("/ai/v1/vm/images", json!({ "oci": oci })).await;
    assert_eq!((status, v["error"]["code"].as_str()), (502, Some("pull_failed")), "{v}");
    assert!(message(&v).contains("the pulls' proxy refused"), "{v}");
    assert!(served.lock().unwrap().asked.is_empty(), "the registry was reached: {:?}", served.lock().unwrap().asked);
    assert_eq!(std::fs::read_dir(&env.images).unwrap().count(), 0);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_service_without_root_refuses_before_it_fetches() {
    if oci::keeps_owners() {
        return;
    }
    let served = Arc::new(Mutex::new(Served::default()));
    let port = registry(served.clone()).await;
    let img = image(&mut served.lock().unwrap());
    let env = setup("no-root", Pulls::AsTheService).await;
    let oci = format!("127.0.0.1:{port}/library/demo@{}", img.index_digest);
    let (status, v) = env.post("/ai/v1/vm/images", json!({ "oci": oci })).await;
    assert_eq!((status, v["error"]["code"].as_str()), (503, Some("offer_unavailable")), "{v}");
    assert!(message(&v).contains("is made as root"), "{v}");
    assert!(served.lock().unwrap().asked.is_empty(), "{:?}", served.lock().unwrap().asked);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn bytes_that_differ_from_their_digest_fail_the_pull() {
    let served = Arc::new(Mutex::new(Served::default()));
    let port = registry(served.clone()).await;
    let img = image(&mut served.lock().unwrap());
    let env = setup("mismatch", Pulls::Loopback).await;
    let oci = format!("127.0.0.1:{port}/library/demo@{}", img.index_digest);
    // A manifest changed after its digest was taken.
    let key = format!("/v2/library/demo/manifests/{}", img.manifest_digest);
    served.lock().unwrap().paths.get_mut(&key).unwrap().0.push(b' ');
    let (status, v) = env.post("/ai/v1/vm/images", json!({ "oci": oci })).await;
    assert_eq!(status, 502, "{v}");
    assert!(message(&v).contains("whose SHA-256 is"), "{v}");
    served.lock().unwrap().paths.get_mut(&key).unwrap().0.pop();
    // A layer changed, then one cut short.
    let layer = format!("/v2/library/demo/blobs/{}", img.layers[1].0);
    served.lock().unwrap().paths.get_mut(&layer).unwrap().0[0] ^= 1;
    let (status, v) = env.post("/ai/v1/vm/images", json!({ "oci": oci })).await;
    assert_eq!(status, 502, "{v}");
    assert!(message(&v).contains("not its digest's"), "{v}");
    served.lock().unwrap().paths.get_mut(&layer).unwrap().0.truncate(10);
    let (status, v) = env.post("/ai/v1/vm/images", json!({ "oci": oci })).await;
    assert_eq!(status, 502, "{v}");
    assert!(message(&v).contains("bytes for a layer of"), "{v}");
    let names: Vec<_> = std::fs::read_dir(&env.images).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert!(names.is_empty(), "no image is made: {names:?}");
    // Nothing that failed its digest is kept in the cache.
    let cached: Vec<_> = std::fs::read_dir(env.dir.join("oci/blobs/sha256"))
        .map(|d| d.map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    assert!(cached.iter().all(|n| *n == img.layers[0].0["sha256:".len()..]), "{cached:?}");
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn an_image_is_pulled_by_digest_made_once_and_booted_by_a_session() {
    use std::os::unix::fs::PermissionsExt;
    let served = Arc::new(Mutex::new(Served::default()));
    let port = registry(served.clone()).await;
    let img = image(&mut served.lock().unwrap());
    let env = setup("pull", Pulls::Loopback).await;
    let oci = format!("127.0.0.1:{port}/library/demo@{}", img.index_digest);

    let (status, v) = env.post("/ai/v1/vm/images", json!({ "oci": oci })).await;
    assert_eq!(status, 200, "{v}");
    let name = format!("oci-{}", &img.index_digest["sha256:".len()..]);
    assert_eq!(v["data"][0]["name"], json!(name));
    assert_eq!(v["data"][0]["kind"], json!("folder"));
    assert_eq!(v["data"][0]["digest"], json!(img.index_digest));
    assert_eq!(v["data"][0]["oci"], json!(oci));

    let root = env.images.join(&name);
    assert_eq!(std::fs::read_to_string(root.join("etc/os-release")).unwrap(), "ID=stand-in\n");
    assert_eq!(std::fs::read_to_string(root.join("etc/motd")).unwrap(), "hello\n");
    assert!(!root.join("etc/gone").exists(), "the whiteout deleted it");
    assert_eq!(std::fs::read_link(root.join("bin/sh")).unwrap(), PathBuf::from("busybox"));
    let mode = std::fs::metadata(root.join("bin/busybox")).unwrap().permissions().mode();
    assert_eq!(mode & 0o7777, 0o755, "no setuid bit");
    assert!(root.join("workspace").is_dir());
    let record = oci::read_record(&env.images, &name).unwrap();
    assert_eq!(record.manifest, img.manifest_digest);
    assert_eq!(record.layers, vec![img.layers[0].0.clone(), img.layers[1].0.clone()]);

    // The token came from the realm once; the other platform's manifest
    // was never asked for.
    let asked = served.lock().unwrap().asked.clone();
    assert_eq!(asked.iter().filter(|p| *p == "/token").count(), 1, "{asked:?}");
    assert!(!asked.iter().any(|p| p.contains(&"5".repeat(64))), "{asked:?}");

    // A second pull of the same digest fetches nothing.
    let before = served.lock().unwrap().asked.len();
    let (status, v) = env.post("/ai/v1/vm/images", json!({ "oci": oci })).await;
    assert_eq!((status, v["data"][0]["name"].clone()), (200, json!(name)), "{v}");
    assert_eq!(served.lock().unwrap().asked.len(), before);

    // The list shows the digest it was made from, without hashing it.
    let (_, list) = env.get("/ai/v1/vm/images").await;
    let entry = list["data"].as_array().unwrap().iter().find(|i| i["name"] == json!(name)).unwrap().clone();
    assert_eq!((entry["digest"].clone(), entry["oci"].clone()), (json!(img.index_digest), json!(oci)));

    // A session names the image by the container image alone.
    let (status, v) = env
        .post("/ai/v1/vm/sessions", json!({"image": {"oci": oci}, "process": {"argv": ["/bin/sh", "-c", "true"]}}))
        .await;
    assert_eq!(status, 201, "{v}");
    let booted = env.backend.images.lock().unwrap().last().cloned().unwrap();
    assert_eq!(booted.digest, img.index_digest);
    assert_eq!(booted.oci.as_deref(), Some(oci.as_str()));
    assert_eq!(std::fs::canonicalize(&booted.path).unwrap(), std::fs::canonicalize(&root).unwrap());

    // A digest beside it that names other bytes is refused.
    let other = format!("sha256:{}", "6".repeat(64));
    let (status, v) = env
        .post("/ai/v1/vm/sessions", json!({"image": {"oci": oci, "digest": other}, "process": {"argv": ["true"]}}))
        .await;
    assert_eq!(status, 400, "{v}");
    assert!(message(&v).contains("differs from the digest image.oci names"), "{v}");
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_session_that_names_a_new_image_pulls_it_first() {
    let served = Arc::new(Mutex::new(Served::default()));
    let port = registry(served.clone()).await;
    let img = image(&mut served.lock().unwrap());
    let env = setup("on-start", Pulls::Loopback).await;
    // Named by the manifest's own digest this time, with no index.
    let oci = format!("127.0.0.1:{port}/library/demo@{}", img.manifest_digest);
    let (status, v) =
        env.post("/ai/v1/vm/sessions", json!({"image": {"oci": oci}, "process": {"argv": ["true"]}})).await;
    assert_eq!(status, 201, "{v}");
    let name = format!("oci-{}", &img.manifest_digest["sha256:".len()..]);
    assert!(env.images.join(&name).join("etc/motd").is_file());
    assert_eq!(env.backend.images.lock().unwrap()[0].digest, img.manifest_digest);
}
