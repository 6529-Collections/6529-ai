//! Pytorch models: models that need their own Python code, run in a
//! session of the VM offer that reaches no host (the specification's
//! engine bit 8). Only image models that take no prompt are built.
//!
//! The service serves each one through a small engine in its own process,
//! on a loopback port with its own key, so the API reaches it as it
//! reaches any local engine. The engine keeps one session for the model,
//! made at the first request from the image `[engines] pytorch_image`
//! names. The session starts from a checkpoint that holds the model's
//! files and the runner (`pytorch_runner.py`). It takes the most the VM
//! offer allows one session, which the fit check counts, and its internet
//! policy allows no host. Each request runs the runner once in the
//! session, which loads the model's code and calls its
//! `sample(seed, n, steps, files)`. One request runs at a time; the others
//! wait their turn.
//!
//! A run past `pytorch_timeout_secs` is stopped inside the session by
//! coreutils' `timeout`, since gVisor can't pass on the kill the host's
//! `runsc exec` gets, and the engine then ends the session, so nothing the
//! run started outlives it. Session IDs starting `pt-` are the engines'
//! (`RESERVED_PREFIX`): an app key or another computer can't start one, and
//! before each run the engine checks that the session is the one it made.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ai_egress::ClientPolicy;
use ai_host::{ExecRequest, ImageSpec, ProcessSpec, SessionId, SessionKind};
use ai_models::CatalogEntry;
use ai_types::Offer;
use bytes::Bytes;
use http_body_util::BodyExt;
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::net::TcpListener;
use tokio::sync::{watch, Mutex};

use crate::offers::{describe, CreateSession, HostFail, HostOffer, Offers};
use crate::reply::{error, json as json_reply, Body};

/// The runner the session runs for each request.
pub const RUNNER: &str = include_str!("pytorch_runner.py");
/// Where the checkpoint puts the runner in the session.
const RUNNER_PATH: &str = ".6529-ai/runner.py";
/// Where the checkpoint puts the model's files in the session.
const MODEL_FOLDER: &str = "model";
/// The most images one request makes. Each comes back through the
/// session's standard output, which the host reads up to 8 MiB.
pub const MAX_IMAGES: u32 = 4;
/// The step count when a request names none.
pub const DEFAULT_STEPS: u32 = 50;
/// The most steps a request may ask for.
pub const MAX_STEPS: u32 = 1000;
/// The largest request body the engine reads.
const MAX_BODY: usize = 64 << 10;
/// The start of every pytorch model's session ID. The VM offer refuses it
/// from app keys and from other computers.
pub const RESERVED_PREFIX: &str = "pt-";
/// How long after `pytorch_timeout_secs` the session's `timeout` sends
/// SIGKILL to a run that ignored SIGTERM.
const KILL_AFTER: Duration = Duration::from_secs(5);
/// How long the host waits beyond that before it gives up on the run.
const HOST_GRACE: Duration = Duration::from_secs(10);
/// The most bytes of the runner's standard error an error reply quotes:
/// the end, where Python puts a traceback's cause.
const MAX_QUOTED: usize = 2 << 10;

/// What serving one pytorch model needs beside its catalog entry.
#[derive(Clone, Debug)]
pub struct PyTorchOptions {
    /// The image, by its name in the VM offer's images folder, that the
    /// model's session boots. It needs `python3` with PyTorch.
    pub image: String,
    /// How long one request may run before the service ends it.
    pub request_timeout: Duration,
    /// A folder for this model's own files: the runner and the record of
    /// its checkpoint.
    pub work_dir: PathBuf,
}

/// A pytorch model's engine, listening on loopback.
pub struct PyTorchEngine {
    /// `http://127.0.0.1:<port>`.
    pub base_url: String,
    /// The bearer key every request to it carries.
    pub key: String,
    model: Arc<Model>,
    stop: watch::Sender<bool>,
}

impl PyTorchEngine {
    /// Stops listening and ends the model's session, when it has one.
    pub async fn stop(self) {
        self.stop.send_replace(true);
        self.model.end_session().await;
    }
}

/// Starts the engine for `entry`, whose files are in `dir`. The session,
/// its image and the VM offer are the first request's to check: the VM
/// offer may start after the model is served.
pub async fn start(
    offers: Arc<Offers>,
    entry: CatalogEntry,
    dir: PathBuf,
    opts: PyTorchOptions,
) -> Result<PyTorchEngine, String> {
    let code = entry.file("code").ok_or_else(|| format!("{} has no file with role \"code\"", entry.model.id))?;
    let code = code.name.clone();
    let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
        .await
        .map_err(|e| format!("the engine for {} can't listen on loopback: {e}", entry.model.id))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let key = crate::offers::hex(&ai_store::random_bytes(24));
    let session_id = session_of(&entry.model.id)?;
    let model =
        Arc::new(Model { offers, entry, dir, code, opts, key: key.clone(), session_id, held: Mutex::new(None) });
    let (stop, stopped) = watch::channel(false);
    tokio::spawn(accept(listener, model.clone(), stopped));
    Ok(PyTorchEngine { base_url: format!("http://127.0.0.1:{port}"), key, model, stop })
}

/// The session ID for a model: `pt-` and its ID in letters, digits and
/// `-`, with a hash of the whole ID when that leaves anything out.
pub fn session_of(model_id: &str) -> Result<SessionId, String> {
    let clean: String =
        model_id.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect();
    let id = if clean == model_id && clean.len() <= 61 {
        format!("{RESERVED_PREFIX}{clean}")
    } else {
        let hash = crate::offers::hex(&Sha256::digest(model_id.as_bytes()));
        let head: String = clean.chars().take(40).collect();
        format!("{RESERVED_PREFIX}{}-{}", head.trim_matches('-'), &hash[..16])
    };
    SessionId::new(&id).map_err(|e| e.to_string())
}

async fn accept(listener: TcpListener, model: Arc<Model>, mut stop: watch::Receiver<bool>) {
    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let Ok((stream, _)) = accepted else {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                };
                let model = model.clone();
                let service = service_fn(move |req| {
                    let model = model.clone();
                    async move { Ok::<_, std::convert::Infallible>(handle(req, &model).await) }
                });
                tokio::spawn(async move {
                    let _ = http1::Builder::new().serve_connection(TokioIo::new(stream), service).await;
                });
            }
            // The guard wait_for returns is dropped here, not held in select!'s output.
            _ = async { drop(stop.wait_for(|&s| s).await) } => return,
        }
    }
}

async fn handle(req: Request<Incoming>, model: &Model) -> Response<Body> {
    let authorized = req
        .headers()
        .get(hyper::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .is_some_and(|k| crate::auth::constant_time_eq(k.as_bytes(), model.key.as_bytes()));
    if !authorized {
        return error(StatusCode::UNAUTHORIZED, "invalid_api_key", "this engine takes the service's key alone");
    }
    let (method, path) = (req.method().clone(), req.uri().path().to_string());
    match (method, path.as_str()) {
        (Method::GET, "/health") => json_reply(StatusCode::OK, &json!({"status": "ok"})),
        (Method::POST, "/v1/images/generations") => {
            let reply = match read_body(req).await {
                Ok(body) => model.generate(&body).await,
                Err(f) => Err(f),
            };
            match reply {
                Ok(reply) => json_reply(StatusCode::OK, &reply),
                Err(f) => f.reply(),
            }
        }
        _ => error(StatusCode::NOT_FOUND, "not_found", "a pytorch model's engine answers /v1/images/generations"),
    }
}

async fn read_body(req: Request<Incoming>) -> Result<Bytes, Fail> {
    let limited = http_body_util::Limited::new(req.into_body(), MAX_BODY);
    match limited.collect().await {
        Ok(b) => Ok(b.to_bytes()),
        Err(_) => Err(Fail::Bad("the request is over 64 KiB".into())),
    }
}

/// Why a request failed, as its reply says.
#[derive(Debug)]
enum Fail {
    /// 400: the request asks for what the model can't make.
    Bad(String),
    /// 503: the model's session can't run now.
    Unavailable(String),
    /// 500: the model's run failed, or its answer was no use.
    Engine(String),
    /// 504: the run passed `pytorch_timeout_secs`.
    Timeout(String),
}

impl Fail {
    fn reply(self) -> Response<Body> {
        match self {
            Fail::Bad(m) => crate::reply::bad_request(m),
            Fail::Unavailable(m) => error(StatusCode::SERVICE_UNAVAILABLE, "engine_unavailable", m),
            Fail::Engine(m) => error(StatusCode::INTERNAL_SERVER_ERROR, "engine_error", m),
            Fail::Timeout(m) => error(StatusCode::GATEWAY_TIMEOUT, "timeout", m),
        }
    }
}

/// What an image request asks a pytorch model for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ask {
    pub n: u32,
    pub seed: u64,
    pub steps: u32,
}

/// Reads an image request: `n` (1 to 4, 1 when left out), `seed` (a
/// whole number from 0 to 2^53, random when left out) and `steps` (1 to
/// 1000, 50 when left out). `prompt` and `size` are read by no pytorch
/// model: it makes images of its own size from a seed alone. Only
/// `response_format` `b64_json` is served.
pub fn ask_of(body: &[u8]) -> Result<Ask, String> {
    let v: Value = serde_json::from_slice(body).map_err(|e| format!("the body is not JSON: {e}"))?;
    let obj = v.as_object().ok_or("the body is not a JSON object")?;
    let whole = |name: &str, low: u64, high: u64| -> Result<Option<u64>, String> {
        match obj.get(name) {
            None | Some(Value::Null) => Ok(None),
            Some(x) => match x.as_u64() {
                Some(n) if (low..=high).contains(&n) => Ok(Some(n)),
                _ => Err(format!("{name} must be a whole number from {low} to {high}")),
            },
        }
    };
    if let Some(f) = obj.get("response_format").and_then(Value::as_str) {
        if f != "b64_json" {
            return Err(format!("response_format {f:?}: a pytorch model returns b64_json only"));
        }
    }
    let n = whole("n", 1, MAX_IMAGES.into())?.unwrap_or(1) as u32;
    let steps = whole("steps", 1, MAX_STEPS.into())?.unwrap_or(DEFAULT_STEPS.into()) as u32;
    let seed = match whole("seed", 0, 1 << 53)? {
        Some(s) => s,
        None => {
            let b = ai_store::random_bytes(4);
            u32::from_le_bytes([b[0], b[1], b[2], b[3]]).into()
        }
    };
    Ok(Ask { n, seed, steps })
}

/// The runner's answer on standard output.
#[derive(Debug, Deserialize)]
struct RunnerAnswer {
    images: Vec<String>,
}

/// The images in the runner's standard output, each base64 of a PNG.
pub fn images_of(stdout: &[u8], n: u32) -> Result<Vec<String>, String> {
    // The host stops reading a command's output at 8 MiB, and says so at its end.
    let end = String::from_utf8_lossy(&stdout[stdout.len().saturating_sub(256)..]).into_owned();
    if end.contains("standard output passed") {
        return Err(format!(
            "the {n} images passed the {} MiB a session's answer holds; ask for fewer at a time",
            ai_host::runner::MAX_OUTPUT >> 20
        ));
    }
    let answer: RunnerAnswer =
        serde_json::from_slice(stdout).map_err(|e| format!("the runner's answer is not its JSON: {e}"))?;
    if answer.images.len() != n as usize {
        return Err(format!("the runner sent {} images for n = {n}", answer.images.len()));
    }
    for (i, b64) in answer.images.iter().enumerate() {
        // Base64 of PNG's signature, 0x89 "PNG" CR LF 0x1a LF.
        if !b64.starts_with("iVBORw0KGgo") || !b64.bytes().all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b)) {
            return Err(format!("image {i} from the runner is not base64 of a PNG"));
        }
    }
    Ok(answer.images)
}

/// The end of the runner's standard error, for an error reply.
fn tail(stderr: &[u8]) -> String {
    let text = String::from_utf8_lossy(stderr);
    let text = text.trim();
    if text.len() <= MAX_QUOTED {
        return text.to_string();
    }
    let mut start = text.len() - MAX_QUOTED;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    format!("...{}", &text[start..])
}

/// The request the runner reads on standard input.
#[derive(Serialize)]
struct RunnerRequest<'a> {
    code: String,
    files: BTreeMap<&'a str, String>,
    seed: u64,
    n: u32,
    steps: u32,
    threads: u32,
}

/// What the engine's session is.
struct Held {
    id: SessionId,
    image: String,
    torch: String,
    threads: u32,
    /// The session's memory limit.
    memory: u64,
    /// The SHA-256 of the checkpoint it started from.
    checkpoint: String,
}

/// Whether `view` is the session the engine made: started by this
/// computer's owner, from the engine's checkpoint. An app key or another
/// computer can't take a `pt-` ID, and this holds even if one did.
fn is_ours(view: &crate::offers::SessionView, held: &Held) -> bool {
    view.app_key.is_none()
        && view.requester.is_none()
        && view.record.restored_from.as_ref().is_some_and(|r| r.sha256 == held.checkpoint)
}

/// What a request does with the session the engine holds, from what the
/// VM offer says of it.
#[derive(Debug, PartialEq, Eq)]
pub enum Next {
    /// It is the engine's own: run in it.
    Run,
    /// It is gone, or another's: make the engine's own again.
    Remake,
    /// The offer couldn't say: keep it, and answer 503 for this request.
    Refuse,
}

/// The step for a session the offer found (`Ok`, with whether it is the
/// engine's own) or failed to read. Only a session that is gone
/// (`UnknownSession`) or another's is made again, so an error that passes
/// can't tear down a session that is fine.
pub fn next_step(found: Result<bool, &HostFail>) -> Next {
    match found {
        Ok(true) => Next::Run,
        Ok(false) | Err(HostFail::Host(ai_host::HostError::UnknownSession(_))) => Next::Remake,
        Err(_) => Next::Refuse,
    }
}

/// Whether a run's result means it passed its limit: the session's
/// `timeout` ended it with 124, or with 137 for a run that ignored SIGTERM
/// once the limit had passed, or the host gave up waiting for it.
/// `elapsed` is the run's own time, from the exec to its end, so a session
/// that took long to make can't make a memory kill early in the run read
/// as a timeout. A run that ends within the limit returns its own code: the
/// host waits the limit, `KILL_AFTER` and `HOST_GRACE` before it gives up,
/// so it never cuts a run the session's `timeout` let finish.
pub fn timed_out(result: &Result<ai_host::ExecOutput, HostFail>, elapsed: Duration, limit: Duration) -> bool {
    match result {
        Ok(out) => match out.code {
            None | Some(124) => true,
            Some(137) => elapsed >= limit,
            Some(_) => false,
        },
        Err(HostFail::Host(ai_host::HostError::Timeout(_))) => true,
        Err(HostFail::Host(ai_host::HostError::Io(e))) => e.kind() == std::io::ErrorKind::TimedOut,
        Err(_) => false,
    }
}

struct Model {
    offers: Arc<Offers>,
    entry: CatalogEntry,
    dir: PathBuf,
    code: String,
    opts: PyTorchOptions,
    key: String,
    session_id: SessionId,
    /// The model's session, once a request made it. Holding the lock is
    /// one request's turn.
    held: Mutex<Option<Held>>,
}

fn unavailable(message: impl Into<String>) -> Fail {
    Fail::Unavailable(message.into())
}

impl Model {
    async fn generate(&self, body: &[u8]) -> Result<Value, Fail> {
        let ask = ask_of(body).map_err(Fail::Bad)?;
        let host = self.offers.host().ok_or_else(|| {
            unavailable(format!(
                "{} runs in a session of the VM offer, which is off; turn on VMs on the Provider screen",
                self.entry.model.id
            ))
        })?;
        let mut held = self.held.lock().await;
        let started = Instant::now();
        // Made again when it ended, as from the Provider screen, or when the
        // session under its ID isn't the one the engine made.
        let (next, why) = match held.as_ref() {
            Some(h) => {
                let got = host.get(&h.id).await;
                (next_step(got.as_ref().map(|v| is_ours(v, h))), got.as_ref().err().map(describe))
            }
            None => (Next::Remake, None),
        };
        match next {
            Next::Run => {}
            Next::Remake => {
                if let Some(h) = held.take() {
                    log::warn!("{}: session {} is gone or not its own; making it again", self.entry.model.id, h.id);
                }
                *held = Some(self.make_session(&host).await?);
            }
            Next::Refuse => {
                let id = held.as_ref().map(|h| h.id.to_string()).unwrap_or_default();
                return Err(unavailable(format!(
                    "{}: its session {id} can't be read now, and it stays: {}",
                    self.entry.model.id,
                    why.unwrap_or_default()
                )));
            }
        }
        let Some(h) = held.as_ref() else {
            return Err(unavailable(format!("{}: its session was not made", self.entry.model.id)));
        };
        let (id, threads) = (h.id.clone(), h.threads);
        let limit = self.opts.request_timeout;
        let exec = self.exec_request(&ask, threads)?;
        let run_started = Instant::now();
        let result = host.exec(&id, exec).await;
        if timed_out(&result, run_started.elapsed(), limit) {
            // The run may still be running: when the host's own wait ran out,
            // it ignored `timeout`'s signals or `timeout` itself was killed,
            // and a process it moved out of `timeout`'s group gets neither
            // signal. Stopping the session ends them all: in gVisor it
            // destroys the sandbox and every process in it, and in a VM it
            // stops the VM. The AWS runs of deploy/aws/pytorch-test.sh found
            // no process of the session left on the host after it.
            held.take();
            let egress = self.offers.egress();
            if let Err(e) = host.stop(&id, egress.as_deref()).await {
                log::warn!("{}: session {id} can't be ended after a timeout: {}", self.entry.model.id, describe(&e));
            }
            let why = format!(
                "{}: the run passed its {} s limit, pytorch_timeout_secs, and was stopped; its session was ended, \
                 and the next request makes it again",
                self.entry.model.id,
                limit.as_secs()
            );
            log::warn!("{why}");
            return Err(Fail::Timeout(why));
        }
        let out = result
            .map_err(|e| unavailable(format!("{}: the session's run failed: {}", self.entry.model.id, describe(&e))))?;
        let seconds = started.elapsed().as_secs_f64();
        if out.code != Some(0) {
            let why = match out.code {
                None => "the run was ended".to_string(),
                // SIGKILL before the time limit: the out-of-memory killer, as a rule.
                Some(137) => format!(
                    "the model's run was killed, as a run that passes its session's {} MiB of memory is; give \
                     sessions more with memory_mb in [offers.vm.session], or ask for fewer images at a time",
                    held.as_ref().map_or(0, |h| h.memory) >> 20
                ),
                Some(c) => format!("the model's run ended with exit code {c}"),
            };
            log::warn!("{}: {why}", self.entry.model.id);
            return Err(Fail::Engine(format!(
                "{}: {why}. Its last output: {}",
                self.entry.model.id,
                tail(&out.stderr)
            )));
        }
        let images =
            images_of(&out.stdout, ask.n).map_err(|e| Fail::Engine(format!("{}: {e}", self.entry.model.id)))?;
        log::info!(
            "{}: {} image(s), seed {}, {} steps, in {seconds:.1} s",
            self.entry.model.id,
            ask.n,
            ask.seed,
            ask.steps
        );
        let created = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let torch = held.as_ref().map(|h| h.torch.clone()).unwrap_or_default();
        let image = held.as_ref().map(|h| h.image.clone()).unwrap_or_default();
        Ok(json!({
            "created": created,
            "data": images.into_iter().map(|b| json!({"b64_json": b})).collect::<Vec<_>>(),
            "x6529": {
                "seed": ask.seed,
                "steps": ask.steps,
                "seconds": (seconds * 10.0).round() / 10.0,
                "session": id.to_string(),
                "image": image,
                "torch": torch,
            },
        }))
    }

    /// The runner's command: under coreutils' `timeout`, which sends
    /// SIGTERM at the limit and SIGKILL `KILL_AFTER` later, from inside the
    /// session. The host waits `HOST_GRACE` beyond that.
    fn exec_request(&self, ask: &Ask, threads: u32) -> Result<ExecRequest, Fail> {
        let folder = format!("{}/{MODEL_FOLDER}", ai_host::WORKSPACE);
        let files = self.entry.model.files.iter().map(|f| (f.name.as_str(), format!("{folder}/{}", f.name))).collect();
        let request = RunnerRequest {
            code: format!("{folder}/{}", self.code),
            files,
            seed: ask.seed,
            n: ask.n,
            steps: ask.steps,
            threads,
        };
        let stdin = serde_json::to_vec(&request)
            .map_err(|e| Fail::Engine(format!("the runner's request can't be written: {e}")))?;
        let limit = self.opts.request_timeout;
        Ok(ExecRequest {
            argv: vec![
                "timeout".into(),
                "-k".into(),
                format!("{}", KILL_AFTER.as_secs()),
                format!("{}", limit.as_secs().max(1)),
                "python3".into(),
                "-I".into(),
                format!("{}/{RUNNER_PATH}", ai_host::WORKSPACE),
            ],
            env: Default::default(),
            cwd: Some(ai_host::WORKSPACE.into()),
            stdin,
            timeout: Some(limit + KILL_AFTER + HOST_GRACE),
        })
    }

    /// Makes the model's session: finds its image, writes its checkpoint
    /// when the files or the runner changed, starts the session from it
    /// with no host to reach, and checks that the image has PyTorch.
    async fn make_session(&self, host: &Arc<HostOffer>) -> Result<Held, Fail> {
        let id = &self.entry.model.id;
        let max = host.max_limits(Offer::Vm).ok_or_else(|| {
            unavailable(format!("{id} runs in a session of the VM offer, which takes no sessions here now"))
        })?;
        let images = host.images().await.map_err(|e| unavailable(format!("{id}: {}", describe(&e))))?;
        let image = images.iter().find(|i| i.name == self.opts.image).cloned().ok_or_else(|| {
            unavailable(format!(
                "{id} runs in the image {:?}, and the VM offer's images folder has none by that name; \
                 docs/install/pytorch-models.md says how to make it",
                self.opts.image
            ))
        })?;
        let sha256 = self.checkpoint(host).await.map_err(|e| unavailable(format!("{id}: {e}")))?;
        let checkpoint = sha256.clone();
        // The whole of one session: the fit check counted as much.
        let limits = max;
        let memory = max.memory_bytes;
        let threads = (max.cpu_millis / 1000).max(1);
        let create = CreateSession {
            id: Some(self.session_id.clone()),
            kind: SessionKind::Work,
            image: ImageSpec { digest: image.digest.clone(), path: image.name.clone(), oci: None },
            process: ProcessSpec {
                argv: vec!["sleep".into(), "2147483647".into()],
                env: Default::default(),
                cwd: ai_host::WORKSPACE.to_string(),
                uid: 1000,
                gid: 1000,
            },
            limits: Some(limits),
            // No host: the proxy, when it runs, refuses every connection.
            policy: ClientPolicy { allow: Some(Vec::new()), ..ClientPolicy::default() },
            restore_from: Some(crate::offers::RestoreFrom { sha256, cid: None, key: None }),
            routes: vec![],
            time_limit_secs: None,
            sleep: None,
            // CPU only until a pytorch model can ask for a GPU grant.
            gpu: None,
        };
        let egress = self.offers.egress();
        let ipfs = self.offers.ipfs();
        if host.has(self.session_id.as_str()) {
            // One left from before, as after the service stopped mid-request.
            let _ = host.stop(&self.session_id, egress.as_deref()).await;
        }
        let view = host
            .create_local(create, egress.as_deref(), ipfs.as_deref(), None, None)
            .await
            .map_err(|e| unavailable(format!("{id}: its session can't start: {}", describe(&e))))?;
        let check = ExecRequest {
            argv: vec!["python3".into(), "-I".into(), "-c".into(), "import torch; print(torch.__version__)".into()],
            timeout: Some(Duration::from_secs(120)),
            ..ExecRequest::default()
        };
        let torch = match host.exec(&view.id, check).await {
            Ok(out) if out.code == Some(0) => String::from_utf8_lossy(&out.stdout).trim().to_string(),
            Ok(out) => {
                let _ = host.stop(&view.id, egress.as_deref()).await;
                return Err(unavailable(format!(
                    "{id}: the image {:?} has no PyTorch for python3: {}",
                    image.name,
                    tail(&out.stderr)
                )));
            }
            Err(e) => {
                let _ = host.stop(&view.id, egress.as_deref()).await;
                return Err(unavailable(format!("{id}: its session failed: {}", describe(&e))));
            }
        };
        log::info!(
            "{id}: session {} started from image {} with PyTorch {torch}, {} MiB of memory, reaching no host",
            view.id,
            image.name,
            memory >> 20
        );
        Ok(Held { id: view.id, image: image.name, torch, threads, memory, checkpoint })
    }

    /// The SHA-256 of the checkpoint the session starts from, written now
    /// unless the record in the work folder names one that is still here
    /// for the same files and runner. A checkpoint it replaces is deleted.
    async fn checkpoint(&self, host: &Arc<HostOffer>) -> Result<String, String> {
        let work = &self.opts.work_dir;
        std::fs::create_dir_all(work).map_err(|e| format!("can't make {}: {e}", work.display()))?;
        let runner = work.join("runner.py");
        std::fs::write(&runner, RUNNER).map_err(|e| format!("can't write {}: {e}", runner.display()))?;
        let key = contents_key(&self.entry);
        let record_path = work.join("checkpoint.json");
        let record: Option<CheckpointRecord> =
            std::fs::read(&record_path).ok().and_then(|b| serde_json::from_slice(&b).ok());
        if let Some(r) = &record {
            if r.key == key && host.has_checkpoint(&r.sha256) {
                return Ok(r.sha256.clone());
            }
        }
        let mut files = vec![(RUNNER_PATH.to_string(), runner)];
        for f in &self.entry.model.files {
            files.push((format!("{MODEL_FOLDER}/{}", f.name), self.dir.join(&f.name)));
        }
        log::info!("{}: writing the checkpoint its session starts from", self.entry.model.id);
        let sha256 = host.checkpoint_of_files(files).await.map_err(|e| describe(&e))?;
        let next = CheckpointRecord { key, sha256: sha256.clone() };
        if let Ok(b) = serde_json::to_vec(&next) {
            if let Err(e) = std::fs::write(&record_path, b) {
                log::warn!("{}: can't write {}: {e}", self.entry.model.id, record_path.display());
            }
        }
        if let Some(old) = record.filter(|r| r.sha256 != sha256) {
            if let Err(e) = host.remove_own_checkpoint(&old.sha256) {
                log::warn!("{}: the checkpoint it replaced stays: {}", self.entry.model.id, describe(&e));
            }
        }
        Ok(sha256)
    }

    async fn end_session(&self) {
        let held = self.held.lock().await.take();
        let (Some(h), Some(host)) = (held, self.offers.host()) else { return };
        let egress = self.offers.egress();
        match host.stop(&h.id, egress.as_deref()).await {
            Ok(_) => log::info!("{}: session {} ended", self.entry.model.id, h.id),
            Err(e) => log::warn!("{}: session {} can't be ended: {}", self.entry.model.id, h.id, describe(&e)),
        }
    }
}

/// What the work folder's `checkpoint.json` records.
#[derive(Debug, Serialize, Deserialize)]
struct CheckpointRecord {
    /// [`contents_key`] of what the checkpoint holds.
    key: String,
    sha256: String,
}

/// A hash of what a model's checkpoint holds: the runner, and each file's
/// name and SHA-256, which the service checked when it fetched the files.
pub fn contents_key(entry: &CatalogEntry) -> String {
    let mut h = Sha256::new();
    h.update(Sha256::digest(RUNNER.as_bytes()));
    for f in &entry.model.files {
        h.update(f.name.as_bytes());
        h.update([0]);
        h.update(f.sha256.as_bytes());
        h.update([0]);
    }
    crate::offers::hex(&h.finalize())
}

/// The work folder of `model_id` under the service's run folder.
pub fn work_dir(run_dir: &Path, model_id: &str) -> PathBuf {
    run_dir.join(model_id).join("pytorch")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_takes_n_seed_and_steps() {
        assert_eq!(ask_of(br#"{"model":"m","n":2,"seed":7,"steps":20}"#).unwrap(), Ask { n: 2, seed: 7, steps: 20 });
        let a = ask_of(br#"{"model":"m","prompt":"ignored","size":"1024x1024"}"#).unwrap();
        assert_eq!((a.n, a.steps), (1, DEFAULT_STEPS));
        assert!(a.seed <= u32::MAX.into(), "a seed left out is drawn as 32 bits");
        assert!(ask_of(br#"{"n":5}"#).unwrap_err().contains("n must be"));
        assert!(ask_of(br#"{"n":0}"#).is_err());
        assert!(ask_of(br#"{"steps":1001}"#).unwrap_err().contains("steps"));
        assert!(ask_of(br#"{"seed":-1}"#).unwrap_err().contains("seed"));
        assert!(ask_of(br#"{"seed":1.5}"#).is_err());
        assert!(ask_of(br#"{"response_format":"url"}"#).unwrap_err().contains("b64_json"));
        assert!(ask_of(br#"{"response_format":"b64_json"}"#).is_ok());
        assert!(ask_of(b"[]").is_err());
    }

    #[test]
    fn the_runner_answer_must_hold_n_pngs() {
        let png = "iVBORw0KGgoAAAANSUhEUg==";
        let ok = format!(r#"{{"images":["{png}","{png}"]}}"#);
        assert_eq!(images_of(ok.as_bytes(), 2).unwrap().len(), 2);
        assert!(images_of(ok.as_bytes(), 1).unwrap_err().contains("2 images for n = 1"));
        assert!(images_of(br#"{"images":["R0lGODlh"]}"#, 1).unwrap_err().contains("not base64 of a PNG"));
        assert!(images_of(b"printed by the model\n{}", 1).is_err());
        let mut cut = format!(r#"{{"images":["{png}"#).into_bytes();
        cut.extend_from_slice(ai_host::runner::cut_note("standard output").as_bytes());
        assert!(images_of(&cut, 4).unwrap_err().contains("passed the 8 MiB"));
    }

    #[test]
    fn a_model_maps_to_one_session_id() {
        assert_eq!(session_of("dcgan-64").unwrap().as_str(), "pt-dcgan-64");
        let odd = session_of("Lab/Model:v2@main").unwrap();
        assert!(odd.as_str().starts_with("pt-lab-model-v2-main-"), "{odd}");
        assert_eq!(odd.as_str().len(), "pt-lab-model-v2-main-".len() + 16);
        assert_ne!(session_of("a.b").unwrap(), session_of("a_b").unwrap(), "the hash tells them apart");
        let long = session_of(&"x".repeat(128)).unwrap();
        assert!(long.as_str().len() <= 64);
    }

    #[test]
    fn only_a_session_gone_or_anothers_is_made_again() {
        assert_eq!(next_step(Ok(true)), Next::Run);
        assert_eq!(next_step(Ok(false)), Next::Remake, "another's session under its ID");
        let gone = HostFail::Host(ai_host::HostError::UnknownSession("pt-x".into()));
        assert_eq!(next_step(Err(&gone)), Next::Remake);
        // An error that may pass keeps the session, and the request gets 503.
        for e in [
            HostFail::Asleep("pt-x is asleep".into()),
            HostFail::Unavailable("the VM offer is restarting".into()),
            HostFail::Host(ai_host::HostError::Io(std::io::Error::other("the helper's socket closed"))),
        ] {
            assert_eq!(next_step(Err(&e)), Next::Refuse, "{}", describe(&e));
        }
    }

    #[test]
    fn a_run_past_its_limit_is_told_apart_from_one_killed_for_memory() {
        let limit = Duration::from_secs(10);
        let out = |code| Ok(ai_host::ExecOutput { code, stdout: Vec::new(), stderr: Vec::new() });
        assert!(timed_out(&out(Some(124)), Duration::from_secs(10), limit), "timeout's own exit code");
        assert!(timed_out(&out(None), Duration::from_secs(1), limit), "ended with no code");
        assert!(timed_out(&out(Some(137)), Duration::from_secs(15), limit), "SIGKILL after the limit");
        assert!(!timed_out(&out(Some(137)), Duration::from_secs(3), limit), "SIGKILL before it is memory");
        assert!(!timed_out(&out(Some(0)), Duration::from_secs(30), limit));
        let host = |e| Err(HostFail::Host(e));
        assert!(timed_out(&host(ai_host::HostError::Timeout("exec".into())), Duration::ZERO, limit));
        let io = std::io::Error::new(std::io::ErrorKind::TimedOut, "runsc exec");
        assert!(timed_out(&host(ai_host::HostError::Io(io)), Duration::ZERO, limit));
        assert!(!timed_out(&host(ai_host::HostError::UnknownSession("pt-x".into())), Duration::ZERO, limit));
    }

    #[test]
    fn a_long_error_keeps_its_end() {
        assert_eq!(tail(b"  short  "), "short");
        let mut long = vec![b'a'; 5000];
        long.extend_from_slice(b"ValueError: the cause");
        let t = tail(&long);
        assert!(t.starts_with("...") && t.ends_with("ValueError: the cause"));
        assert!(t.len() <= MAX_QUOTED + 3);
    }
}
