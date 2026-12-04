//! Pytorch models through the API's image route: the engine in this
//! process, its session on a backend that runs each command on this
//! computer in a folder of its own, and models written in plain Python,
//! so no PyTorch is needed. The tests are skipped where no Python 3 runs;
//! AI_TEST_PYTHON names one.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ai_api::offers::{HostBackend, HostOffer};
use ai_api::pytorch::{self, PyTorchOptions};
use ai_api::{serve_local, ApiState, Mode, Offers, Running};
use ai_engines::{Engines, Secret, SupervisorOptions};
use ai_host::{
    Backend, BoxFuture, Checkpoint, ExecOutput, ExecRequest, GuestStatus, HostError, Limits, SessionId, SessionNet,
    SessionRange, SessionSpec,
};
use ai_models::Catalog;
use ai_store::Store;
use ai_types::{Offer, OfferState};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const OWNER: &str = "owner-token-for-pytorch-tests";

/// A Python 3 to run the runner with, or None to skip.
fn python() -> Option<String> {
    let candidates = match std::env::var("AI_TEST_PYTHON") {
        Ok(p) if !p.is_empty() => vec![p],
        _ => vec!["python3".to_string(), "python".to_string()],
    };
    candidates.into_iter().find(|p| {
        std::process::Command::new(p)
            .args(["-c", "import sys; print(sys.version_info[0])"])
            .output()
            .is_ok_and(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).trim() == "3")
    })
}

/// Runs each session's commands on this computer, in `root/<id>`, which
/// stands in for `/workspace`.
struct LocalBackend {
    root: PathBuf,
    python: String,
    calls: Mutex<Vec<String>>,
    limits: Mutex<Vec<Limits>>,
}

impl LocalBackend {
    fn workspace(&self, id: &SessionId) -> PathBuf {
        self.root.join(id.as_str())
    }

    fn call(&self, what: String) {
        self.calls.lock().unwrap().push(what);
    }

    fn calls(&self, prefix: &str) -> usize {
        self.calls.lock().unwrap().iter().filter(|c| c.starts_with(prefix)).count()
    }
}

/// Ends the process `pid`, as `timeout` does at its limit.
fn kill(pid: u32) {
    let _ = if cfg!(windows) {
        std::process::Command::new("taskkill").args(["/F", "/T", "/PID", &pid.to_string()]).output()
    } else {
        std::process::Command::new("kill").args(["-9", &pid.to_string()]).output()
    };
}

/// `/workspace` in `text`, as the folder that stands in for it.
fn local(text: &str, ws: &Path) -> String {
    text.replace("/workspace", &ws.to_string_lossy().replace('\\', "/"))
}

impl Backend for LocalBackend {
    fn name(&self) -> &'static str {
        "gvisor"
    }
    fn create<'a>(
        &'a self,
        spec: &'a SessionSpec,
        _: &'a SessionNet,
        restore: Option<&'a Path>,
    ) -> BoxFuture<'a, Result<(), HostError>> {
        Box::pin(async move {
            self.call(format!("create {}", spec.id));
            self.limits.lock().unwrap().push(spec.limits);
            let ws = self.workspace(&spec.id);
            let _ = std::fs::remove_dir_all(&ws);
            std::fs::create_dir_all(&ws)?;
            if let Some(tar) = restore {
                ai_host::workspace::restore(tar, &ws, false)?;
            }
            Ok(())
        })
    }
    fn start<'a>(&'a self, _: &'a SessionId) -> BoxFuture<'a, Result<(), HostError>> {
        Box::pin(async { Ok(()) })
    }
    fn exec<'a>(&'a self, id: &'a SessionId, req: &'a ExecRequest) -> BoxFuture<'a, Result<ExecOutput, HostError>> {
        Box::pin(async move {
            self.call(format!("exec {id} {}", req.argv.join(" ")));
            // The image's PyTorch, which this test has none of.
            if req.argv.iter().any(|a| a.contains("import torch")) {
                return Ok(ExecOutput { code: Some(0), stdout: b"0.0-test\n".to_vec(), stderr: Vec::new() });
            }
            let ws = self.workspace(id);
            let mut argv: Vec<String> = req.argv.iter().map(|a| local(a, &ws)).collect();
            // coreutils' `timeout -k K N`, which Windows and macOS lack: run
            // the rest for N seconds, then kill it and answer 124 as it does.
            let mut limit = Duration::from_secs(60);
            if argv[0] == "timeout" {
                assert!(
                    argv.len() > 4 && argv[1] == "-k" && argv[2].parse::<u64>().is_ok(),
                    "the runner's command is `timeout -k <seconds> <seconds> python3 ...`; it was {argv:?}"
                );
                let secs = argv[3].parse::<u64>();
                assert!(secs.is_ok(), "timeout's limit {:?} is not whole seconds, in {argv:?}", argv[3]);
                limit = Duration::from_secs(secs.unwrap_or_default());
                argv.drain(..4);
            }
            if argv[0] == "python3" {
                argv[0] = self.python.clone();
            }
            let stdin = local(&String::from_utf8_lossy(&req.stdin), &ws);
            let mut child = tokio::process::Command::new(&argv[0])
                .args(&argv[1..])
                .current_dir(&ws)
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()?;
            use tokio::io::AsyncWriteExt;
            let mut pipe = child.stdin.take().unwrap();
            pipe.write_all(stdin.as_bytes()).await?;
            drop(pipe);
            let pid = child.id();
            match tokio::time::timeout(limit, child.wait_with_output()).await {
                Ok(out) => {
                    let out = out?;
                    Ok(ExecOutput { code: out.status.code(), stdout: out.stdout, stderr: out.stderr })
                }
                Err(_) => {
                    // Dropping the future dropped the child; kill_on_drop isn't
                    // set, so end it by its ID.
                    if let Some(pid) = pid {
                        kill(pid);
                    }
                    self.call(format!("timed out {id}"));
                    Ok(ExecOutput { code: Some(124), stdout: Vec::new(), stderr: Vec::new() })
                }
            }
        })
    }
    fn checkpoint<'a>(&'a self, _: &'a SessionId, _: &'a Path) -> BoxFuture<'a, Result<Checkpoint, HostError>> {
        Box::pin(async { Err(HostError::Invalid("not in this test".into())) })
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
}

/// Rows of 3 by 2 pixels from Python's random numbers, so the seed shows.
/// It prints, as models do, and that must stay out of the answer. It
/// imports a module kept beside it, as a model's classes can be.
const LISTS: &str = r#"
import random
from colors import BLUE

def sample(seed, n, steps, files):
    print("lists: sampling", n, "images in", steps, "steps")
    assert open(files["weights.txt"]).read() == "w"
    return [[[[random.randrange(256), 0, BLUE] for x in range(3)] for y in range(2)] for i in range(n)]
"#;

/// The module `LISTS` imports, with the role `extra`.
const COLORS: &str = "BLUE = 255\n";

/// A 1 by 1 PNG, as bytes.
const PNGS: &str = r#"
import base64

ONE = base64.b64decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAAAAAA6fptVAAAACklEQVR4nGNgAAAAAgABSK+kcQAAAABJRU5ErkJggg==")

def sample(seed, n, steps, files):
    return [ONE] * n
"#;

/// Runs forever on `steps` 1, as a model whose sampling hangs; else one
/// gray pixel for each image.
const SLOW: &str = r#"
def sample(seed, n, steps, files):
    while steps == 1:
        pass
    return [[[128]]] * n
"#;

/// One image too few, or a value out of range, as `steps` says.
const WRONG: &str = r#"
def sample(seed, n, steps, files):
    if steps == 1:
        return [[[0]]] * (n - 1)
    if steps == 2:
        return [[[300]]] * n
    raise ValueError("this model fails on purpose")
"#;

struct Env {
    api: String,
    client: reqwest::Client,
    engines: Engines,
    backend: Arc<LocalBackend>,
    host: Arc<HostOffer>,
    store: Arc<Store>,
    dir: PathBuf,
    _running: Running,
}

fn temp_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ai-api-pytorch-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A catalog of the three models, their files in `models/<id>/`.
fn catalog(models: &Path) -> Catalog {
    let mut text = String::new();
    let lists: &[(&str, &str, &str)] = &[("weights.txt", "weights", "w"), ("colors.py", "extra", COLORS)];
    for (id, code, others) in
        [("lists", LISTS, lists), ("pngs", PNGS, &[][..]), ("wrong", WRONG, &[][..]), ("slow", SLOW, &[][..])]
    {
        let dir = models.join(id);
        std::fs::create_dir_all(&dir).unwrap();
        text.push_str(&format!(
            "[[model]]\nid = \"{id}\"\nengine = \"pytorch\"\nmodality = \"image\"\nlicense = \"MIT\"\n"
        ));
        for &(name, role, body) in std::iter::once(&("sample.py", "code", code)).chain(others) {
            std::fs::write(dir.join(name), body).unwrap();
            let sha = Sha256::digest(body.as_bytes()).iter().map(|b| format!("{b:02x}")).collect::<String>();
            text.push_str(&format!(
                "[[model.file]]\nname = \"{name}\"\nrole = \"{role}\"\nsha256 = \"{sha}\"\nbytes = {}\n",
                body.len()
            ));
        }
    }
    Catalog::parse(&text).unwrap()
}

async fn setup(tag: &str) -> Option<Env> {
    let Some(python) = python() else {
        eprintln!("no Python 3 here; skipped");
        return None;
    };
    let dir = temp_dir(tag);
    std::fs::create_dir_all(dir.join("images/pytorch/bin")).unwrap();
    std::fs::write(dir.join("images/pytorch/bin/python3"), "#!").unwrap();
    let backend = Arc::new(LocalBackend {
        root: dir.join("sessions"),
        python,
        calls: Mutex::default(),
        limits: Mutex::default(),
    });
    let max = Limits { cpu_millis: 2000, memory_bytes: 1 << 30, disk_bytes: 1 << 30, pids: 512 };
    let mut backends = BTreeMap::new();
    backends.insert(
        Offer::Vm,
        HostBackend { backend: backend.clone(), max, images: dir.join("images"), max_sessions: 4, helper: None },
    );
    let proxy = SocketAddr::from(([127, 0, 0, 1], 9));
    let SocketAddr::V4(proxy) = proxy else { unreachable!() };
    let host = Arc::new(HostOffer::new(backends, dir.join("checkpoints"), SessionRange::DEFAULT, proxy));
    let offers = Offers::new();
    offers.set_state(Offer::Vm, OfferState::Running { detail: None });
    offers.set_host(Some(host.clone()));
    let engines = Engines::new(SupervisorOptions::default()).unwrap();
    let catalog = catalog(&dir.join("models"));
    for entry in &catalog.models {
        start(&engines, &offers, entry, &dir).await;
    }
    let store = Arc::new(Store::open_in_memory().unwrap());
    let state =
        ApiState::with_offers(engines.clone(), store.clone(), OWNER.into(), Mode::Local, offers.clone(), None).unwrap();
    let running = serve_local(state, 0).await.unwrap();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    Some(Env {
        api: format!("http://127.0.0.1:{}", running.port),
        client,
        engines,
        backend,
        host,
        store,
        dir,
        _running: running,
    })
}

/// Serves `entry` as the service does (inference.rs, `run_pytorch`).
async fn start(engines: &Engines, offers: &Arc<Offers>, entry: &ai_models::CatalogEntry, dir: &Path) {
    let id = &entry.model.id;
    let limit = if id == "slow" { 2 } else { 60 };
    let opts = PyTorchOptions {
        image: "pytorch".into(),
        request_timeout: Duration::from_secs(limit),
        work_dir: pytorch::work_dir(&dir.join("run"), id),
    };
    let engine = pytorch::start(offers.clone(), entry.clone(), dir.join("models").join(id), opts).await.unwrap();
    let slot = engines.add(id, entry.model.modality, entry.model.engine, entry.capabilities.clone()).unwrap();
    let (base, key) = (engine.base_url.clone(), Secret::new(engine.key.clone()));
    slot.run_service(base, Some(key), engine.stop());
}

impl Env {
    async fn post(&self, path: &str, body: Value) -> (u16, Value) {
        let r = self.client.post(format!("{}{path}", self.api)).bearer_auth(OWNER).json(&body).send().await.unwrap();
        (r.status().as_u16(), r.json().await.unwrap_or(Value::Null))
    }

    async fn get(&self, path: &str) -> (u16, Value) {
        let r = self.client.get(format!("{}{path}", self.api)).bearer_auth(OWNER).send().await.unwrap();
        (r.status().as_u16(), r.json().await.unwrap_or(Value::Null))
    }
}

/// The width and height of the PNG in `b64`.
fn png_size(b64: &str) -> (u32, u32) {
    use base64::Engine as _;
    let png = base64::engine::general_purpose::STANDARD.decode(b64).unwrap();
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    let n = |at: usize| u32::from_be_bytes(png[at..at + 4].try_into().unwrap());
    (n(16), n(20))
}

#[tokio::test]
async fn a_pytorch_model_makes_images_from_a_seed_in_its_session() {
    let Some(env) = setup("images").await else { return };
    let (status, models) = env.get("/v1/models").await;
    assert_eq!(status, 200);
    let lists = models["data"].as_array().unwrap().iter().find(|m| m["id"] == "lists").unwrap().clone();
    assert!(lists["capabilities"].as_array().unwrap().contains(&json!("unconditional")), "{lists}");

    let (status, a) = env.post("/v1/images/generations", json!({"model": "lists", "seed": 3, "n": 2})).await;
    assert_eq!(status, 200, "{a}");
    let data = a["data"].as_array().unwrap();
    assert_eq!(data.len(), 2);
    assert_eq!(png_size(data[0]["b64_json"].as_str().unwrap()), (3, 2));
    assert_eq!(a["x6529"]["seed"], 3);
    assert_eq!(a["x6529"]["steps"], pytorch::DEFAULT_STEPS);
    assert_eq!(a["x6529"]["session"], "pt-lists");
    assert_eq!(a["x6529"]["torch"], "0.0-test");

    let (_, b) = env.post("/v1/images/generations", json!({"model": "lists", "seed": 3, "n": 2})).await;
    assert_eq!(a["data"], b["data"], "the same seed gives the same images");
    let (_, c) = env.post("/v1/images/generations", json!({"model": "lists", "seed": 4, "n": 2})).await;
    assert_ne!(a["data"], c["data"], "another seed, other images");
    assert_eq!(env.backend.calls("create pt-lists"), 1, "one session serves every request");

    let (status, p) = env.post("/v1/images/generations", json!({"model": "pngs", "prompt": "ignored"})).await;
    assert_eq!(status, 200, "{p}");
    assert_eq!(png_size(p["data"][0]["b64_json"].as_str().unwrap()), (1, 1));

    // The session's limits and its internet policy.
    let limits = env.backend.limits.lock().unwrap()[0];
    assert_eq!(limits.memory_bytes, 1 << 30, "the whole of one session, as the fit check counts");
    let (_, s) = env.get("/ai/v1/vm/sessions/pt-lists").await;
    assert_eq!(s["policy"]["allow"], json!([]), "it reaches no host: {s}");
    let _ = std::fs::remove_dir_all(&env.dir);
}

#[tokio::test]
async fn requests_and_results_out_of_bounds_are_refused() {
    let Some(env) = setup("refused").await else { return };
    for (body, word) in [
        (json!({"model": "lists", "n": 5}), "n must be"),
        (json!({"model": "lists", "steps": 0}), "steps must be"),
        (json!({"model": "lists", "response_format": "url"}), "b64_json"),
        (json!({"model": "lists", "x6529": {"lora": [{"id": "a".repeat(64), "strength": 1.0}]}}), "no LoRAs"),
    ] {
        let (status, v) = env.post("/v1/images/generations", body.clone()).await;
        assert_eq!(status, 400, "{body}: {v}");
        assert!(v["error"]["message"].as_str().unwrap().contains(word), "{body}: {v}");
    }
    for (steps, word) in
        [(1, "returned 1 images for n = 2"), (2, "pixel values are 0 to 255"), (3, "this model fails on purpose")]
    {
        let (status, v) = env.post("/v1/images/generations", json!({"model": "wrong", "n": 2, "steps": steps})).await;
        assert_eq!(status, 500, "steps {steps}: {v}");
        assert_eq!(v["error"]["code"], "engine_error");
        assert!(v["error"]["message"].as_str().unwrap().contains(word), "steps {steps}: {v}");
    }
    let _ = std::fs::remove_dir_all(&env.dir);
}

#[tokio::test]
async fn the_engine_takes_its_key_alone_and_ends_its_session_when_removed() {
    let Some(env) = setup("lifecycle").await else { return };
    let base = env.engines.find("lists").unwrap().status().base_url.unwrap();
    let r = env.client.post(format!("{base}/v1/images/generations")).json(&json!({})).send().await.unwrap();
    assert_eq!(r.status().as_u16(), 401, "another local program can't use the engine");

    let (status, _) = env.post("/v1/images/generations", json!({"model": "lists", "seed": 1})).await;
    assert_eq!(status, 200);
    // Ended from the Provider screen: the next request makes it again.
    let (status, _) = env.post("/ai/v1/vm/sessions/pt-lists/stop", json!({})).await;
    assert_eq!(status, 200);
    let (status, v) = env.post("/v1/images/generations", json!({"model": "lists", "seed": 1})).await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(env.backend.calls("create pt-lists"), 2);

    // The checkpoint the session starts from was written once, and the
    // second session started from it too.
    let tars = std::fs::read_dir(env.dir.join("checkpoints"))
        .unwrap()
        .filter(|e| e.as_ref().unwrap().path().extension().is_some_and(|x| x == "tar"))
        .count();
    assert_eq!(tars, 1);

    assert!(env.engines.remove("lists").await);
    assert!(!env.host.has("pt-lists"), "removing the model ends its session");
    assert!(env.backend.calls("destroy pt-lists") >= 2);
    let _ = std::fs::remove_dir_all(&env.dir);
}

#[tokio::test]
async fn the_same_files_give_the_same_checkpoint() {
    let Some(env) = setup("tar").await else { return };
    let a = env.dir.join("a.txt");
    std::fs::write(&a, "same").unwrap();
    let files = || vec![("x/b.txt".to_string(), a.clone()), ("a.txt".to_string(), a.clone())];
    let one = env.host.checkpoint_of_files(files()).await.unwrap();
    // A later change time on the host file changes nothing in the tar.
    std::thread::sleep(Duration::from_millis(1100));
    std::fs::write(&a, "same").unwrap();
    let two = env.host.checkpoint_of_files(files()).await.unwrap();
    assert_eq!(one, two);
    assert!(env.host.has_checkpoint(&one));
    let tar = env.dir.join("checkpoints").join(format!("{one}.tar"));
    let mut archive = tar::Archive::new(std::fs::File::open(&tar).unwrap());
    let entries: Vec<(String, u64, u32)> = archive
        .entries()
        .unwrap()
        .map(|e| {
            let e = e.unwrap();
            (e.path().unwrap().to_string_lossy().into_owned(), e.header().uid().unwrap(), e.header().mode().unwrap())
        })
        .collect();
    assert_eq!(
        entries,
        [("x/".to_string(), 1000, 0o755), ("a.txt".to_string(), 1000, 0o644), ("x/b.txt".to_string(), 1000, 0o644)]
    );
    assert!(env.host.checkpoint_of_files(vec![("../out".into(), a.clone())]).await.is_err());
    env.host.remove_own_checkpoint(&one).unwrap();
    assert!(!env.host.has_checkpoint(&one));
    let _ = std::fs::remove_dir_all(&env.dir);
}

#[tokio::test]
async fn a_run_past_its_limit_is_stopped_and_its_session_ended() {
    let Some(env) = setup("timeout").await else { return };
    let (status, v) = env.post("/v1/images/generations", json!({"model": "slow", "steps": 1})).await;
    assert_eq!(status, 504, "{v}");
    assert_eq!(v["error"]["code"], "timeout");
    assert!(v["error"]["message"].as_str().unwrap().contains("passed its 2 s limit"), "{v}");
    assert_eq!(env.backend.calls("timed out pt-slow"), 1);
    assert!(env.backend.calls("destroy pt-slow") >= 1, "the session ends with the run");
    assert!(!env.host.has("pt-slow"));
    let (status, v) = env.post("/v1/images/generations", json!({"model": "slow", "steps": 2})).await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(env.backend.calls("create pt-slow"), 2, "the next request makes it again");
    let _ = std::fs::remove_dir_all(&env.dir);
}

#[tokio::test]
async fn pt_session_ids_are_the_engines_alone() {
    let Some(env) = setup("reserved").await else { return };
    let now = ai_store::now_unix();
    let new = ai_store::NewKey {
        name: "an app".into(),
        models: None,
        origins: vec![],
        expires_at: now + 3600,
        sessions: true,
        mcp: false,
    };
    let app = env.store.create_key(new, now).unwrap().key;
    let body = json!({
        "id": "pt-lists",
        "image": {"digest": format!("sha256:{}", "0".repeat(64)), "path": "pytorch"},
        "process": {"argv": ["sleep", "infinity"]},
    });
    let r = env.client.post(format!("{}/ai/v1/vm/sessions", env.api)).bearer_auth(&app).json(&body).send().await;
    let r = r.unwrap();
    assert_eq!(r.status().as_u16(), 400);
    let v: Value = r.json().await.unwrap();
    assert!(v["error"]["message"].as_str().unwrap().contains("kept for pytorch models"), "{v}");

    // The owner can take the ID, and the engine then makes a session of its own.
    let (status, _) = env.post("/v1/images/generations", json!({"model": "lists", "seed": 1})).await;
    assert_eq!(status, 200);
    let (status, _) = env.post("/ai/v1/vm/sessions/pt-lists/stop", json!({})).await;
    assert_eq!(status, 200);
    let (status, v) = env.post("/ai/v1/vm/sessions", body).await;
    assert_eq!(status, 201, "{v}");
    let (status, v) = env.post("/v1/images/generations", json!({"model": "lists", "seed": 1})).await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(env.backend.calls("create pt-lists"), 3, "the engine's, the owner's, and the engine's again");
    let (_, s) = env.get("/ai/v1/vm/sessions/pt-lists").await;
    assert!(s["record"]["restored_from"].is_object(), "the session it ran in is its own: {s}");
    let _ = std::fs::remove_dir_all(&env.dir);
}
