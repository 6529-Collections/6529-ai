//! Starts and watches the inference engines as separate programs on loopback ports.
//!
//! Each served model gets a slot. A local model's slot runs its engine as a
//! child process on 127.0.0.1 and a port drawn per start, polls its health,
//! and restarts it with backoff when it exits, or when its output says its
//! GPU failed in a way only a new process recovers from ([`GpuFault`]). An
//! upstream model's slot starts nothing and checks the upstream with its key
//! at most once a minute. The API reads each slot's state through an
//! `EngineHandle`.

pub mod activity;
pub mod launch;
pub mod speed;

use std::collections::HashMap;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ai_types::{Engine, Modality};
use serde::Serialize;
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;

pub use activity::{Activity, ActivityGuard};
pub use launch::{default_threads, launch_for, EngineBins, Launch, ServeOptions};

/// A key that must never reach a log: its Debug output is redacted.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(Arc<str>);

impl Secret {
    pub fn new(value: impl Into<String>) -> Secret {
        Secret(Arc::from(value.into()))
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret([redacted])")
    }
}

/// Serialized as `as_str` spells it, for the API's status.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "lowercase")]
pub enum EngineState {
    /// Files are being checked or downloaded.
    Preparing,
    /// The program runs but doesn't answer yet, usually while loading.
    Starting,
    Ready,
    /// It answered before and doesn't now; requests still go to it.
    Unhealthy,
    /// It exited and starts again after a pause.
    Restarting,
    Failed,
    Stopped,
}

impl EngineState {
    pub fn as_str(self) -> &'static str {
        match self {
            EngineState::Preparing => "preparing",
            EngineState::Starting => "starting",
            EngineState::Ready => "ready",
            EngineState::Unhealthy => "unhealthy",
            EngineState::Restarting => "restarting",
            EngineState::Failed => "failed",
            EngineState::Stopped => "stopped",
        }
    }

    /// Whether the API sends requests to it. An unhealthy engine may only be
    /// slow, so it still gets them.
    pub fn accepts_requests(self) -> bool {
        matches!(self, EngineState::Ready | EngineState::Unhealthy)
    }
}

impl fmt::Display for EngineState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A GPU failure an engine reports in its own output, after which it can't
/// compute anything until it starts again.
///
/// ggml's Metal backend, in llama.cpp, whisper.cpp and stable-diffusion.cpp
/// alike, marks itself broken when a command buffer fails, and from then on
/// refuses every computation with "backend is in error state from a
/// previous command buffer failure - recreate the backend to recover". The
/// engines don't recreate it, so only a new process serves again.
///
/// The lines are read from the engine's output. At the engines' default
/// log level that output holds no request text; an engine started with a
/// verbose flag prints prompts, and a prompt holding these words then
/// restarts it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum GpuFault {
    /// macOS didn't give the GPU the memory a computation needed:
    /// "Insufficient Memory (00000008:kIOGPUCommandBufferCallbackErrorOutOfMemory)".
    OutOfMemory,
    /// Another failure of a command buffer, or only the backend's error
    /// state, with no reason seen.
    GpuFailed,
}

/// Lines that say macOS refused the GPU memory: Metal's description of the
/// error, and the error's name.
const OUT_OF_MEMORY_LINES: [&str; 2] = ["Insufficient Memory", "kIOGPUCommandBufferCallbackErrorOutOfMemory"];

/// Lines that say the GPU failed otherwise: the name every one of Metal's
/// command buffer errors starts with, and ggml's error state.
const GPU_FAILED_LINES: [&str; 2] = ["kIOGPUCommandBufferCallbackError", "backend is in error state"];

impl GpuFault {
    /// The fault one line of an engine's output reports, if any.
    pub fn in_line(line: &str) -> Option<GpuFault> {
        if OUT_OF_MEMORY_LINES.iter().any(|m| line.contains(m)) {
            Some(GpuFault::OutOfMemory)
        } else if GPU_FAILED_LINES.iter().any(|m| line.contains(m)) {
            Some(GpuFault::GpuFailed)
        } else {
            None
        }
    }

    /// What happened and what to do about it, for the page and for the
    /// engine's status while it starts again.
    pub fn words(self, modality: Modality) -> String {
        let model = match modality {
            Modality::Chat => "chat model",
            Modality::Embeddings => "embedding model",
            Modality::Image => "image model",
            Modality::SpeechToText => "speech model",
            Modality::TextToSpeech => "text-to-speech model",
        };
        match self {
            GpuFault::OutOfMemory => {
                // An image's size sets how much memory it takes; a chat
                // model's context is fixed when its engine starts.
                let smaller = if modality == Modality::Image { "try a smaller image" } else { "serve a smaller one" };
                format!("The {model} ran out of GPU memory. Stop other models, or {smaller}.")
            }
            GpuFault::GpuFailed => format!("The GPU failed a task for the {model}."),
        }
    }

    /// The API's error message for a request the fault failed.
    pub fn error_message(self, modality: Modality) -> String {
        match self {
            GpuFault::OutOfMemory => self.words(modality),
            GpuFault::GpuFailed => format!("{} 6529 AI starts it again by itself.", self.words(modality)),
        }
    }

    /// The API's error code for a request the fault failed.
    pub fn code(self) -> &'static str {
        match self {
            GpuFault::OutOfMemory => "out_of_memory",
            GpuFault::GpuFailed => "gpu_failed",
        }
    }

    /// The fault that stands when `self` was seen first and `later` came
    /// after: running out of memory is the reason the error state follows,
    /// so it is kept over a plain failure.
    fn with(self, later: GpuFault) -> GpuFault {
        if self == GpuFault::OutOfMemory || later == GpuFault::OutOfMemory {
            GpuFault::OutOfMemory
        } else {
            GpuFault::GpuFailed
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineStatus {
    pub state: EngineState,
    /// Plain words for the person reading status, such as "downloading".
    pub detail: Option<String>,
    /// For a local engine, `http://127.0.0.1:<port>`. For an upstream, its
    /// OpenAI base URL, such as `https://api.openai.com/v1`.
    pub base_url: Option<String>,
    pub pid: Option<u32>,
    pub restarts: u32,
    /// The bearer key requests to it carry: the engine's own key, or the
    /// upstream's API key.
    pub auth: Option<Secret>,
    /// The model's name at the upstream, which requests must use.
    pub upstream_model: Option<String>,
    /// Unix seconds when the state last changed.
    pub since: u64,
    /// The GPU fault the engine's output reported in its current run: set
    /// when the line comes, kept while the engine starts again, and cleared
    /// when the next run starts.
    pub fault: Option<GpuFault>,
    /// Lines of the engine's output that reported a GPU fault, since the
    /// model was added. A request that failed reads it to tell whether a
    /// fault came while it ran.
    pub gpu_faults: u32,
    /// The context, in tokens, the engine's current run was started with,
    /// when its command named one (llama.cpp's `-c`, vLLM's
    /// `--max-model-len`).
    pub context: Option<u32>,
}

impl EngineStatus {
    fn new(state: EngineState) -> EngineStatus {
        EngineStatus {
            state,
            detail: None,
            base_url: None,
            pid: None,
            restarts: 0,
            auth: None,
            upstream_model: None,
            since: unix_now(),
            fault: None,
            gpu_faults: 0,
            context: None,
        }
    }
}

/// The context a launch names with llama.cpp's `-c` or vLLM's
/// `--max-model-len`, if it names a number. The last one given counts,
/// as both engines read their command lines.
fn launch_context(args: &[String]) -> Option<u32> {
    let at = args.iter().rposition(|a| a == "-c" || a == "--ctx-size" || a == "--max-model-len")?;
    args.get(at + 1)?.parse().ok()
}

fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// What the API needs to reach one served model.
#[derive(Clone, Debug)]
pub struct EngineHandle {
    pub model_id: String,
    pub modality: Modality,
    pub engine: Engine,
    /// Such as "vision"; see `ai_models::CatalogEntry::capabilities`.
    pub capabilities: Vec<String>,
    status: watch::Receiver<EngineStatus>,
}

impl EngineHandle {
    pub fn status(&self) -> EngineStatus {
        self.status.borrow().clone()
    }

    pub fn state(&self) -> EngineState {
        self.status.borrow().state
    }

    pub fn is_upstream(&self) -> bool {
        self.engine == Engine::Upstream
    }

    /// Waits until the state passes `pred` or `limit` runs out; returns the
    /// last status either way.
    pub async fn wait_for(&self, limit: Duration, pred: impl Fn(&EngineStatus) -> bool) -> EngineStatus {
        let mut rx = self.status.clone();
        let _ = tokio::time::timeout(limit, rx.wait_for(|s| pred(s))).await;
        let s = rx.borrow().clone();
        s
    }
}

/// Timings of the supervisor; the defaults suit real engines, tests shorten them.
#[derive(Clone, Debug)]
pub struct SupervisorOptions {
    pub initial_backoff: Duration,
    pub max_backoff: Duration,
    /// A run at least this long resets the backoff.
    pub stable_after: Duration,
    /// Health polls while an engine starts, and once it is ready.
    pub start_poll: Duration,
    pub ready_poll: Duration,
    /// How long an engine gets to exit after being asked, before it is killed.
    pub stop_timeout: Duration,
    /// Upstreams are checked this often; each check is a request on the
    /// operator's account.
    pub upstream_poll: Duration,
    /// How long an engine that reported a GPU fault keeps running before it
    /// is stopped and started again. The engines answer the request that
    /// hit the fault within milliseconds of its lines; this leaves that
    /// answer time to reach the client.
    pub fault_grace: Duration,
}

impl Default for SupervisorOptions {
    fn default() -> Self {
        SupervisorOptions {
            initial_backoff: Duration::from_secs(1),
            max_backoff: Duration::from_secs(60),
            stable_after: Duration::from_secs(300),
            start_poll: Duration::from_secs(1),
            ready_poll: Duration::from_secs(10),
            stop_timeout: Duration::from_secs(15),
            upstream_poll: Duration::from_secs(60),
            fault_grace: Duration::from_secs(2),
        }
    }
}

/// The next pause after a failed run.
pub fn next_backoff(current: Duration, max: Duration) -> Duration {
    (current * 2).min(max)
}

/// Every served model's slot.
#[derive(Clone)]
pub struct Engines {
    inner: Arc<Inner>,
}

struct Inner {
    opts: SupervisorOptions,
    handles: RwLock<Vec<EngineHandle>>,
    /// Stops the engines started since the last `stop_all`, which puts a
    /// fresh sender in its place.
    shutdown: Mutex<watch::Sender<bool>>,
    /// Set by `shutdown`, after which no engine starts again.
    closed: AtomicBool,
    tasks: Mutex<Vec<JoinHandle<()>>>,
    /// Each local engine's restart signal: bumping it stops the engine and
    /// starts it again with a fresh command line.
    restarts: Mutex<HashMap<String, watch::Sender<u64>>>,
    /// Each supervised model's own stop signal, for [`Engines::remove`].
    stops: Mutex<HashMap<String, watch::Sender<bool>>>,
    /// Loopback only: no proxy, no redirects.
    local: reqwest::Client,
    upstream: reqwest::Client,
    /// Inference requests in flight, for automatic updates' safe gap.
    activity: Arc<Activity>,
}

impl Engines {
    pub fn new(opts: SupervisorOptions) -> Result<Engines, String> {
        let local = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(5))
            .build()
            .map_err(|e| e.to_string())?;
        let upstream = ai_models::tls::internet_client()?
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(20))
            .build()
            .map_err(|e| e.to_string())?;
        let (shutdown, _) = watch::channel(false);
        Ok(Engines {
            inner: Arc::new(Inner {
                opts,
                handles: RwLock::new(Vec::new()),
                shutdown: Mutex::new(shutdown),
                closed: AtomicBool::new(false),
                tasks: Mutex::new(Vec::new()),
                restarts: Mutex::new(HashMap::new()),
                stops: Mutex::new(HashMap::new()),
                local,
                upstream,
                activity: Arc::new(Activity::default()),
            }),
        })
    }

    /// The inference requests in flight, which the API counts.
    pub fn activity(&self) -> Arc<Activity> {
        self.inner.activity.clone()
    }

    /// Registers a model in the preparing state. Its slot then fails it or
    /// starts it.
    pub fn add(
        &self,
        model_id: &str,
        modality: Modality,
        engine: Engine,
        capabilities: Vec<String>,
    ) -> Result<Slot, String> {
        self.try_add(model_id, modality, engine, capabilities)?
            .ok_or_else(|| "6529 AI is updating. Try again in a moment.".into())
    }

    /// Like [`Self::add`], but returns `Ok(None)` while an update pauses
    /// model starts. A background job can retry without losing its place.
    pub fn try_add(
        &self,
        model_id: &str,
        modality: Modality,
        engine: Engine,
        capabilities: Vec<String>,
    ) -> Result<Option<Slot>, String> {
        let mut handles = self.inner.handles.write().unwrap_or_else(|p| p.into_inner());
        if self.inner.activity.paused(true) {
            return Ok(None);
        }
        if handles.iter().any(|h| h.model_id == model_id) {
            return Err(format!("the model {model_id} is served twice"));
        }
        let mut status = EngineStatus::new(EngineState::Preparing);
        if matches!(engine, Engine::LlamaCpp | Engine::Vllm | Engine::Mlx) {
            // llama-server, vLLM and the MLX engine check this key, so other
            // local programs can't use the engine behind the API's back
            // (spec 1.3).
            status.auth = Some(Secret::new(random_hex(24)));
        }
        let (tx, rx) = watch::channel(status);
        let handle = EngineHandle { model_id: model_id.to_string(), modality, engine, capabilities, status: rx };
        handles.push(handle.clone());
        Ok(Some(Slot { engines: self.clone(), tx, handle }))
    }

    pub fn handles(&self) -> Vec<EngineHandle> {
        self.inner.handles.read().unwrap_or_else(|p| p.into_inner()).clone()
    }

    pub fn find(&self, model_id: &str) -> Option<EngineHandle> {
        self.inner.handles.read().unwrap_or_else(|p| p.into_inner()).iter().find(|h| h.model_id == model_id).cloned()
    }

    /// Stops a local engine and starts it again at once, calling its launch
    /// function anew, so a changed command line takes effect. Returns false
    /// when no local engine serves `model_id`. An engine that is between
    /// runs needs no restart: its next start reads the new command line.
    pub fn restart(&self, model_id: &str) -> bool {
        let restarts = self.inner.restarts.lock().unwrap_or_else(|p| p.into_inner());
        match restarts.get(model_id) {
            Some(tx) => {
                tx.send_modify(|n| *n += 1);
                true
            }
            None => false,
        }
    }

    /// Stops one model's engine, waits up to the stop timeout and 5 seconds
    /// for it to exit, and forgets the model, while the others carry on.
    /// Returns false when no model has that ID. A slot still preparing is
    /// forgotten too; its owner should stop preparing it first.
    pub async fn remove(&self, model_id: &str) -> bool {
        let Some(handle) = self.find(model_id) else { return false };
        let stop = self.inner.stops.lock().unwrap_or_else(|p| p.into_inner()).remove(model_id);
        if let Some(stop) = stop {
            stop.send_replace(true);
            let limit = self.inner.opts.stop_timeout + Duration::from_secs(5);
            handle.wait_for(limit, |s| s.state == EngineState::Stopped).await;
        }
        self.inner.handles.write().unwrap_or_else(|p| p.into_inner()).retain(|h| h.model_id != model_id);
        self.inner.restarts.lock().unwrap_or_else(|p| p.into_inner()).remove(model_id);
        true
    }

    /// Stops every engine and waits for them to exit, for the service's
    /// shutdown. No engine starts after it.
    pub async fn shutdown(&self) {
        self.inner.closed.store(true, Ordering::SeqCst);
        self.inner.shutdown.lock().unwrap_or_else(|p| p.into_inner()).send_replace(true);
        self.wait_for_tasks().await;
    }

    /// Stops every engine, waits for them to exit, and forgets every model,
    /// so the same models can be added again. A slot still preparing, whose
    /// owner hasn't run or failed it, is forgotten too; its owner should
    /// stop preparing it first.
    pub async fn stop_all(&self) {
        self.inner.shutdown.lock().unwrap_or_else(|p| p.into_inner()).send_replace(true);
        self.wait_for_tasks().await;
        self.inner.handles.write().unwrap_or_else(|p| p.into_inner()).clear();
        self.inner.restarts.lock().unwrap_or_else(|p| p.into_inner()).clear();
        self.inner.stops.lock().unwrap_or_else(|p| p.into_inner()).clear();
        let closed = self.inner.closed.load(Ordering::SeqCst);
        *self.inner.shutdown.lock().unwrap_or_else(|p| p.into_inner()) = watch::channel(closed).0;
    }

    async fn wait_for_tasks(&self) {
        let tasks = std::mem::take(&mut *self.inner.tasks.lock().unwrap_or_else(|p| p.into_inner()));
        for t in tasks {
            let _ = t.await;
        }
    }

    fn spawn(&self, fut: impl std::future::Future<Output = ()> + Send + 'static) {
        let task = tokio::spawn(fut);
        self.inner.tasks.lock().unwrap_or_else(|p| p.into_inner()).push(task);
    }
}

impl Inner {
    fn stop_signal(&self) -> watch::Receiver<bool> {
        self.shutdown.lock().unwrap_or_else(|p| p.into_inner()).subscribe()
    }

    /// A stop signal for `model` alone.
    fn own_stop(&self, model: &str) -> watch::Receiver<bool> {
        let (tx, rx) = watch::channel(false);
        self.stops.lock().unwrap_or_else(|p| p.into_inner()).insert(model.to_string(), tx);
        rx
    }
}

/// One model's place among the engines, before it runs.
pub struct Slot {
    engines: Engines,
    tx: watch::Sender<EngineStatus>,
    handle: EngineHandle,
}

impl Slot {
    pub fn handle(&self) -> EngineHandle {
        self.handle.clone()
    }

    /// Says what preparation is doing, such as "downloading 3.1 of 28.6 GB".
    pub fn preparing(&self, detail: impl Into<String>) {
        let detail = detail.into();
        self.tx.send_modify(|s| s.detail = Some(detail));
    }

    pub fn fail(self, reason: impl Into<String>) {
        set_state(&self.tx, EngineState::Failed, Some(reason.into()));
    }

    /// Runs a local engine: `launch` gives the command for a port, and is
    /// called again for each restart.
    pub fn run_process(self, launch: impl FnMut(u16) -> Result<Launch, String> + Send + 'static) {
        let inner = self.engines.inner.clone();
        let (restart_tx, restart) = watch::channel(0u64);
        inner.restarts.lock().unwrap_or_else(|p| p.into_inner()).insert(self.handle.model_id.clone(), restart_tx);
        let own = inner.own_stop(&self.handle.model_id);
        let signals = Signals { restart, own };
        let kind = Kind { engine: self.handle.engine, modality: self.handle.modality };
        let task = supervise_process(inner, self.tx, self.handle.model_id.clone(), kind, signals, launch);
        self.engines.spawn(task);
    }

    /// Serves the model from an OpenAI-compatible upstream.
    pub fn run_upstream(self, base_url: String, upstream_model: String, key: Secret) {
        self.tx.send_modify(|s| {
            s.base_url = Some(base_url.trim_end_matches('/').to_string());
            s.upstream_model = Some(upstream_model);
            s.auth = Some(key);
        });
        let inner = self.engines.inner.clone();
        let own = inner.own_stop(&self.handle.model_id);
        let task = supervise_upstream(inner, self.tx, self.handle.model_id.clone(), own);
        self.engines.spawn(task);
    }

    /// Serves the model from an engine the service runs in its own
    /// process at `base_url`, as it does a pytorch model's: requests reach
    /// it over loopback HTTP like any local engine's. It is taken as ready,
    /// and never restarted. `on_stop` runs once, when the model is removed
    /// or the engines stop, and the model counts as stopped when it ends.
    pub fn run_service<F>(self, base_url: String, auth: Option<Secret>, on_stop: F)
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        self.tx.send_modify(|s| {
            s.base_url = Some(base_url.trim_end_matches('/').to_string());
            s.auth = auth;
            s.state = EngineState::Ready;
            s.detail = None;
            s.since = unix_now();
        });
        let inner = self.engines.inner.clone();
        let mut own = inner.own_stop(&self.handle.model_id);
        let mut shutdown = inner.stop_signal();
        let tx = self.tx;
        self.engines.spawn(async move {
            tokio::select! {
                _ = shutdown.wait_for(|&stop| stop) => {}
                _ = own.wait_for(|&stop| stop) => {}
            }
            on_stop.await;
            set_state(&tx, EngineState::Stopped, None);
        });
    }

    /// Uses an engine something else runs at `base_url`, such as one an
    /// operator started by hand. It is taken as ready, and never watched or
    /// restarted.
    pub fn attach(self, base_url: String, auth: Option<Secret>) {
        self.tx.send_modify(|s| {
            s.base_url = Some(base_url.trim_end_matches('/').to_string());
            s.auth = auth;
            s.state = EngineState::Ready;
            s.detail = None;
            s.since = unix_now();
        });
        // The handle keeps reading the last status after the sender goes.
    }
}

fn set_state(tx: &watch::Sender<EngineStatus>, state: EngineState, detail: Option<String>) {
    tx.send_if_modified(|s| {
        let changed = s.state != state || s.detail != detail;
        if s.state != state {
            s.since = unix_now();
        }
        s.state = state;
        s.detail = detail;
        changed
    });
}

/// What a starting engine does, for the status the page and
/// `6529-ai-cli status` show: it loads its model into memory. On Linux it
/// also says how much the engine has read from disk so far. A count that
/// grows past the model's size shows the engine reading the file again and
/// again, which a model about the size of the memory does from a slow disk.
fn loading_detail(pid: Option<u32>) -> String {
    match pid.and_then(disk_read_bytes) {
        Some(read) if read >= 100_000_000 => {
            format!("loading the model into memory, {} read from disk", ai_models::gb(read))
        }
        _ => "loading the model into memory".into(),
    }
}

/// The bytes a process has had read from storage for it, `read_bytes` in
/// `/proc/PID/io`; the engines map their model files, and the kernel's
/// reads to fill those pages count too.
#[cfg(target_os = "linux")]
fn disk_read_bytes(pid: u32) -> Option<u64> {
    parse_read_bytes(&std::fs::read_to_string(format!("/proc/{pid}/io")).ok()?)
}

/// Windows and macOS have no such file, and reading the count there would
/// need an unsafe system call.
#[cfg(not(target_os = "linux"))]
fn disk_read_bytes(_pid: u32) -> Option<u64> {
    None
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_read_bytes(io: &str) -> Option<u64> {
    io.lines().find_map(|l| l.strip_prefix("read_bytes:")).and_then(|v| v.trim().parse().ok())
}

/// A port nobody listens on now. Another program could take it before the
/// engine binds it; the engine then exits and the next start draws again.
fn free_port() -> std::io::Result<u16> {
    Ok(std::net::TcpListener::bind(("127.0.0.1", 0))?.local_addr()?.port())
}

fn random_hex(n: usize) -> String {
    let mut buf = vec![0u8; n];
    getrandom::fill(&mut buf).expect("the operating system's random source failed");
    ai_models::hex(&buf)
}

enum Health {
    Ready,
    Loading,
    Down(String),
}

async fn check_local(client: &reqwest::Client, engine: Engine, base: &str) -> Health {
    match engine {
        // llama-server and the MLX engine answer /health with 503 while
        // they load the model. vLLM listens only once its model is loaded,
        // and answers 503 when its engine process has died.
        Engine::LlamaCpp | Engine::Vllm | Engine::Mlx => match client.get(format!("{base}/health")).send().await {
            Ok(r) if r.status().is_success() => Health::Ready,
            Ok(r) if r.status() == reqwest::StatusCode::SERVICE_UNAVAILABLE && engine != Engine::Vllm => {
                Health::Loading
            }
            Ok(r) => Health::Down(format!("health check answered HTTP {}", r.status().as_u16())),
            Err(e) => Health::Down(format!("health check failed: {e}")),
        },
        // whisper-server and sd-server load before they listen, so any answer
        // means ready.
        _ => match client.get(format!("{base}/")).send().await {
            Ok(_) => Health::Ready,
            Err(e) => Health::Down(format!("no answer: {e}")),
        },
    }
}

enum RunEnd {
    Exited(String),
    Shutdown,
    /// Asked for through [`Engines::restart`].
    Restart,
    /// The engine's output reported a GPU fault; the process may still run.
    Fault(GpuFault),
}

/// A local engine's own signals: a restart, and a stop of it alone.
struct Signals {
    restart: watch::Receiver<u64>,
    own: watch::Receiver<bool>,
}

/// What a supervised engine is, for its health check and its words.
#[derive(Clone, Copy)]
struct Kind {
    engine: Engine,
    modality: Modality,
}

async fn supervise_process(
    inner: Arc<Inner>,
    tx: watch::Sender<EngineStatus>,
    model: String,
    kind: Kind,
    signals: Signals,
    mut launch: impl FnMut(u16) -> Result<Launch, String> + Send + 'static,
) {
    let Signals { mut restart, mut own } = signals;
    let mut shutdown = inner.stop_signal();
    let opts = inner.opts.clone();
    let mut backoff = opts.initial_backoff;
    loop {
        if *shutdown.borrow() || *own.borrow() {
            break;
        }
        // A restart asked for before this start is answered by it.
        restart.borrow_and_update();
        let started = Instant::now();
        let end = match free_port().map_err(|e| e.to_string()).and_then(&mut launch) {
            Err(e) => RunEnd::Exited(format!("cannot start: {e}")),
            Ok(cmd) => match spawn(&cmd, kind.engine, &tx, &model) {
                Err(e) => RunEnd::Exited(format!("cannot start {}: {e}", cmd.program.display())),
                Ok((mut child, mut faults)) => {
                    let pid = child.id();
                    let base = format!("http://127.0.0.1:{}", cmd.port);
                    log::info!("{model}: started pid {} on {base}: {cmd}", child.id().unwrap_or(0));
                    tx.send_modify(|s| {
                        s.state = EngineState::Starting;
                        s.detail = Some(loading_detail(None));
                        s.base_url = Some(base.clone());
                        s.pid = child.id();
                        s.since = unix_now();
                        s.fault = None;
                        s.context = launch_context(&cmd.args);
                    });
                    let watch = Watch { shutdown: &mut shutdown, restart: &mut restart, own: &mut own };
                    let run = Run { child: &mut child, faults: &mut faults, base: &base, kind };
                    let end = watch_child(&inner, &opts, run, &tx, watch, &model).await;
                    if matches!(end, RunEnd::Shutdown | RunEnd::Restart | RunEnd::Fault(_)) {
                        stop_child(&mut child, opts.stop_timeout, own_group(kind.engine)).await;
                    }
                    if own_group(kind.engine) {
                        // The processes it started may still hold the GPUs
                        // the next run needs, as when it exited by itself.
                        end_group(pid);
                    }
                    end
                }
            },
        };
        let reason = match end {
            RunEnd::Shutdown => break,
            RunEnd::Restart => {
                log::info!("{model}: restarting on request");
                tx.send_modify(|s| {
                    s.state = EngineState::Restarting;
                    s.detail = Some("restarting on request".into());
                    s.base_url = None;
                    s.pid = None;
                    s.restarts += 1;
                    s.since = unix_now();
                });
                continue;
            }
            RunEnd::Exited(reason) => reason,
            RunEnd::Fault(fault) => fault.words(kind.modality),
        };
        if started.elapsed() >= opts.stable_after {
            backoff = opts.initial_backoff;
        }
        log::warn!("{model}: {}; starting again in {} ms", reason.trim_end_matches('.'), backoff.as_millis());
        tx.send_modify(|s| {
            s.state = EngineState::Restarting;
            s.detail = Some(reason);
            s.base_url = None;
            s.pid = None;
            s.restarts += 1;
            s.since = unix_now();
        });
        tokio::select! {
            _ = tokio::time::sleep(backoff) => {}
            _ = shutdown.changed() => break,
            _ = own.changed() => break,
        }
        backoff = next_backoff(backoff, opts.max_backoff);
    }
    tx.send_modify(|s| {
        s.state = EngineState::Stopped;
        s.detail = None;
        s.base_url = None;
        s.pid = None;
        s.since = unix_now();
    });
    log::info!("{model}: stopped");
}

/// Starts the engine, with its output copied to the log. The receiver gets
/// each GPU fault the output reports, and ends when both pipes close.
fn spawn(
    cmd: &Launch,
    engine: Engine,
    tx: &watch::Sender<EngineStatus>,
    model: &str,
) -> std::io::Result<(Child, mpsc::UnboundedReceiver<GpuFault>)> {
    let mut c = Command::new(&cmd.program);
    c.args(&cmd.args)
        .envs(cmd.env.iter().map(|(k, v)| (k, v)))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        // Dropping the handle kills the engine: when its task is aborted,
        // a panic unwinds through it, or the runtime shuts down with it
        // still running. A SIGKILL or an abort runs no drop, so the engine
        // outlives the service. Under systemd, the unit's cgroup kill then
        // ends it; run any other way, nothing does.
        .kill_on_drop(true);
    if let Some(dir) = &cmd.cwd {
        std::fs::create_dir_all(dir)?;
        c.current_dir(dir);
    }
    if let Some(key) = &tx.borrow().auth {
        // The environment, unlike the command line, is readable only by
        // the same user.
        match engine {
            Engine::LlamaCpp => {
                c.env("LLAMA_API_KEY", key.expose());
            }
            Engine::Vllm => {
                c.env("VLLM_API_KEY", key.expose());
            }
            Engine::Mlx => {
                c.env("MLX_API_KEY", key.expose());
            }
            _ => {}
        }
    }
    #[cfg(unix)]
    if own_group(engine) {
        c.process_group(0);
    }
    let mut child = c.spawn()?;
    let (faults_tx, faults) = mpsc::unbounded_channel();
    if let Some(out) = child.stdout.take() {
        tokio::spawn(forward_lines(out, model.to_string(), faults_tx.clone()));
    }
    if let Some(err) = child.stderr.take() {
        tokio::spawn(forward_lines(err, model.to_string(), faults_tx));
    }
    Ok((child, faults))
}

/// Copies an engine's output to the service's log, line by line, and sends
/// each GPU fault a line reports to `faults`. It reads bytes, not text, so a
/// stray invalid byte can't stop the reading and leave the engine blocked
/// on a full pipe.
async fn forward_lines(stream: impl AsyncRead + Unpin, model: String, faults: mpsc::UnboundedSender<GpuFault>) {
    let mut reader = BufReader::new(stream);
    let mut line = Vec::new();
    loop {
        line.clear();
        match reader.read_until(b'\n', &mut line).await {
            Ok(0) | Err(_) => return,
            Ok(_) => {
                let text = String::from_utf8_lossy(&line);
                let text = text.trim_end();
                if !text.is_empty() {
                    log::info!("[{model}] {text}");
                }
                if let Some(fault) = GpuFault::in_line(text) {
                    // The supervisor may have stopped listening; the line is
                    // in the log either way.
                    let _ = faults.send(fault);
                }
            }
        }
    }
}

/// The signals that end a run from outside.
struct Watch<'a> {
    shutdown: &'a mut watch::Receiver<bool>,
    restart: &'a mut watch::Receiver<u64>,
    own: &'a mut watch::Receiver<bool>,
}

/// One run of an engine: its process, the GPU faults its output reports,
/// and where it listens.
struct Run<'a> {
    child: &'a mut Child,
    faults: &'a mut mpsc::UnboundedReceiver<GpuFault>,
    base: &'a str,
    kind: Kind,
}

/// How long an engine that exited gets for its last lines to be read, so a
/// fault it printed before it exited is its reason.
const LAST_LINES: Duration = Duration::from_secs(1);

/// Notes a GPU fault the engine's output reported: the engine takes no more
/// requests, and its status says why until it starts again. Returns the
/// fault that stands, with any seen before in this run.
fn note_fault(
    tx: &watch::Sender<EngineStatus>,
    seen: Option<GpuFault>,
    fault: GpuFault,
    modality: Modality,
) -> GpuFault {
    let fault = seen.map_or(fault, |s| s.with(fault));
    tx.send_modify(|s| {
        s.gpu_faults = s.gpu_faults.saturating_add(1);
        s.fault = Some(fault);
        if s.state != EngineState::Restarting {
            s.since = unix_now();
        }
        s.state = EngineState::Restarting;
        s.detail = Some(fault.words(modality));
    });
    fault
}

async fn watch_child(
    inner: &Inner,
    opts: &SupervisorOptions,
    run: Run<'_>,
    tx: &watch::Sender<EngineStatus>,
    watch: Watch<'_>,
    model: &str,
) -> RunEnd {
    let Watch { shutdown, restart, own } = watch;
    let Run { child, faults, base, kind } = run;
    let mut ready = false;
    // A fault seen in this run, and when the engine stops for it.
    let mut fault: Option<(GpuFault, tokio::time::Instant)> = None;
    let mut lines_open = true;
    loop {
        let poll = if ready { opts.ready_poll } else { opts.start_poll };
        let stop_at = fault.map(|(_, at)| at);
        tokio::select! {
            status = child.wait() => {
                // Its last lines may still be in the pipe.
                let mut seen = fault.map(|(f, _)| f);
                let _ = tokio::time::timeout(LAST_LINES, async {
                    while let Some(f) = faults.recv().await {
                        seen = Some(note_fault(tx, seen, f, kind.modality));
                    }
                })
                .await;
                if let Some(f) = seen {
                    return RunEnd::Fault(f);
                }
                return RunEnd::Exited(match status {
                    Ok(s) => format!("exited ({s})"),
                    Err(e) => format!("lost track of the process: {e}"),
                });
            }
            _ = shutdown.changed() => return RunEnd::Shutdown,
            _ = own.changed() => return RunEnd::Shutdown,
            Ok(()) = restart.changed() => return RunEnd::Restart,
            got = faults.recv(), if lines_open => match got {
                None => lines_open = false,
                Some(f) => {
                    let first = fault.is_none();
                    let noted = note_fault(tx, fault.map(|(f, _)| f), f, kind.modality);
                    let at = stop_at.unwrap_or_else(|| tokio::time::Instant::now() + opts.fault_grace);
                    fault = Some((noted, at));
                    if first {
                        log::warn!(
                            "{model}: its output reports a GPU fault ({}); it stops in {} ms and starts again",
                            noted.code(),
                            opts.fault_grace.as_millis()
                        );
                    }
                }
            },
            _ = tokio::time::sleep_until(stop_at.unwrap_or_else(tokio::time::Instant::now)), if stop_at.is_some() => {
                if let Some((f, _)) = fault {
                    return RunEnd::Fault(f);
                }
            }
            _ = tokio::time::sleep(poll), if fault.is_none() => {
                match check_local(&inner.local, kind.engine, base).await {
                    Health::Ready => {
                        if !ready {
                            log::info!("{model}: ready");
                        }
                        ready = true;
                        set_state(tx, EngineState::Ready, None);
                    }
                    Health::Loading => set_state(tx, EngineState::Starting, Some(loading_detail(child.id()))),
                    Health::Down(why) if ready => set_state(tx, EngineState::Unhealthy, Some(why)),
                    // Before its first answer the engine may not listen yet.
                    Health::Down(_) => set_state(tx, EngineState::Starting, Some(loading_detail(child.id()))),
                }
            }
        }
    }
}

/// Whether `engine` runs in a process group of its own, which is stopped
/// as one. vLLM runs its model in processes of its own beside the one the
/// service starts, one for each GPU of its group, and each holds its share
/// of the GPU's memory until it exits.
fn own_group(engine: Engine) -> bool {
    engine == Engine::Vllm
}

/// Kills what is left of an engine's process group once its first process
/// has exited.
fn end_group(pid: Option<u32>) {
    #[cfg(unix)]
    if let Some(pid) = pid.and_then(|p| i32::try_from(p).ok()) {
        use nix::sys::signal::{killpg, Signal};
        let _ = killpg(nix::unistd::Pid::from_raw(pid), Signal::SIGKILL);
    }
    #[cfg(not(unix))]
    let _ = pid;
}

/// Asks the engine to exit, then kills it if it hasn't within `limit`.
/// With `group`, both go to its whole process group, so the processes it
/// started end with it, even when it exits first.
async fn stop_child(child: &mut Child, limit: Duration, group: bool) {
    #[cfg(unix)]
    if let Some(pid) = child.id().and_then(|p| i32::try_from(p).ok()) {
        use nix::sys::signal::{kill, killpg, Signal};
        use nix::unistd::Pid;
        let signal = |sig: Signal| if group { killpg(Pid::from_raw(pid), sig) } else { kill(Pid::from_raw(pid), sig) };
        let stopped = signal(Signal::SIGTERM).is_ok() && tokio::time::timeout(limit, child.wait()).await.is_ok();
        if group {
            let _ = signal(Signal::SIGKILL);
        }
        if stopped {
            return;
        }
    }
    // Windows has no SIGTERM for a child without a console, so it is ended
    // at once; the engines keep no state that a sudden end would lose.
    #[cfg(not(unix))]
    let _ = (limit, group);
    let _ = child.kill().await;
}

async fn supervise_upstream(
    inner: Arc<Inner>,
    tx: watch::Sender<EngineStatus>,
    model: String,
    mut own: watch::Receiver<bool>,
) {
    let mut shutdown = inner.stop_signal();
    set_state(&tx, EngineState::Starting, Some("checking the upstream".into()));
    loop {
        let (base, key) = {
            let s = tx.borrow();
            (s.base_url.clone().unwrap_or_default(), s.auth.clone())
        };
        let (state, detail) = check_upstream(&inner.upstream, &base, key.as_ref()).await;
        if tx.borrow().state != state {
            match &detail {
                Some(d) => log::warn!("{model}: upstream {state}: {d}"),
                None => log::info!("{model}: upstream {state}"),
            }
        }
        set_state(&tx, state, detail);
        tokio::select! {
            _ = tokio::time::sleep(inner.opts.upstream_poll) => {}
            _ = shutdown.changed() => break,
            _ = own.changed() => break,
        }
    }
    set_state(&tx, EngineState::Stopped, None);
}

/// One cheap authenticated request, the model list, tells whether the
/// upstream is up and takes the key.
async fn check_upstream(client: &reqwest::Client, base: &str, key: Option<&Secret>) -> (EngineState, Option<String>) {
    let mut req = client.get(format!("{base}/models"));
    if let Some(k) = key {
        req = req.bearer_auth(k.expose());
    }
    match req.send().await {
        Ok(r) if r.status().is_success() => (EngineState::Ready, None),
        Ok(r) if matches!(r.status().as_u16(), 401 | 403) => {
            (EngineState::Failed, Some(format!("the upstream refused the key (HTTP {})", r.status().as_u16())))
        }
        Ok(r) => (EngineState::Unhealthy, Some(format!("the upstream answered HTTP {}", r.status().as_u16()))),
        // reqwest's message names the URL, which holds no key.
        Err(e) => (EngineState::Unhealthy, Some(format!("cannot reach the upstream: {e}"))),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_runs_context_is_the_one_its_command_names() {
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(super::launch_context(&args(&["-m", "x.gguf", "-c", "16384", "--jinja"])), Some(16384));
        assert_eq!(super::launch_context(&args(&["--ctx-size", "4096"])), Some(4096));
        assert_eq!(super::launch_context(&args(&["-m", "x.gguf"])), None);
        assert_eq!(super::launch_context(&args(&["-c"])), None);
    }

    use super::*;
    use std::io::{Read, Write};
    use std::sync::Mutex as StdMutex;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// What stable-diffusion.cpp's sd-server printed on a tester's Mac when
    /// the GPU ran out of memory, before it answered HTTP 500.
    const METAL_OUT_OF_MEMORY: [&str; 6] = [
        "[E] ggml: error: Insufficient Memory (00000008:kIOGPUCommandBufferCallbackErrorOutOfMemory)",
        "[E] ggml: ggml_metal_synchronize: error: command buffer 0 failed with status 5",
        "[E] ggml: ggml_metal_graph_compute: backend is in error state from a previous command buffer failure - recreate the backend to recover",
        "[E] ministral3.3b compute failed: GGML status: error (operation failed) --- ggml_runner.cpp:841",
        "[E] LLM prompt encoding failed --- conditioner.hpp:2340",
        "[E] failed to encode prompt --- image.cpp:545",
    ];

    /// Not a test: the supervisor tests run this test binary again with this
    /// test selected, and it then plays an engine. It answers every request
    /// with 200 and a body naming its key and GPUs, and can exit on its own.
    /// With `AI_ENGINE_FAULT_ONCE` naming a file that doesn't exist yet, it
    /// makes the file and prints Metal's out-of-memory lines after 300 ms,
    /// then exits at once if `AI_ENGINE_FAULT_EXIT` is set.
    #[test]
    #[ignore = "run as a child process by the supervisor tests"]
    fn fake_engine_process() {
        let Ok(port) = std::env::var("AI_ENGINE_PORT") else { return };
        let exit_after = std::env::var("AI_ENGINE_EXIT_AFTER_MS").ok().and_then(|v| v.parse::<u64>().ok());
        let fault_once = std::env::var_os("AI_ENGINE_FAULT_ONCE").map(std::path::PathBuf::from);
        let fault_exit = std::env::var_os("AI_ENGINE_FAULT_EXIT").is_some();
        let mut fault_due = fault_once.as_ref().is_some_and(|p| !p.exists());
        let listener = std::net::TcpListener::bind(("127.0.0.1", port.parse::<u16>().unwrap())).unwrap();
        listener.set_nonblocking(true).unwrap();
        let body = format!(
            "key={} gpus={}",
            std::env::var("LLAMA_API_KEY").unwrap_or_default(),
            std::env::var("CUDA_VISIBLE_DEVICES").unwrap_or_default()
        );
        let start = Instant::now();
        loop {
            if exit_after.is_some_and(|ms| start.elapsed() > Duration::from_millis(ms)) {
                std::process::exit(3);
            }
            if let (true, Some(marker)) = (fault_due && start.elapsed() > Duration::from_millis(300), &fault_once) {
                fault_due = false;
                std::fs::write(marker, b"").unwrap();
                for line in METAL_OUT_OF_MEMORY {
                    eprintln!("{line}");
                }
                if fault_exit {
                    std::process::exit(1);
                }
            }
            match listener.accept() {
                Ok((mut s, _)) => {
                    s.set_nonblocking(false).unwrap();
                    let mut buf = [0u8; 2048];
                    let _ = s.read(&mut buf);
                    let reply =
                        format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                    let _ = s.write_all(reply.as_bytes());
                }
                Err(_) => std::thread::sleep(Duration::from_millis(10)),
            }
        }
    }

    /// A model about the size of the memory took 13 minutes to load from a
    /// slow disk while status said "starting, loading". Status now says
    /// what the engine does, and on Linux how much it has read from disk.
    #[test]
    fn a_loading_engine_says_what_it_has_read_from_disk() {
        let io = "rchar: 2012\nwchar: 0\nsyscr: 5\nsyscw: 0\nread_bytes: 21034532864\nwrite_bytes: 0\n";
        assert_eq!(parse_read_bytes(io), Some(21_034_532_864));
        assert_eq!(parse_read_bytes("rchar: 1\n"), None);
        assert_eq!(parse_read_bytes("read_bytes: x\n"), None);
        assert_eq!(loading_detail(None), "loading the model into memory");
        #[cfg(target_os = "linux")]
        assert!(disk_read_bytes(std::process::id()).is_some(), "this test's own /proc/PID/io");
        #[cfg(not(target_os = "linux"))]
        assert_eq!(loading_detail(Some(std::process::id())), "loading the model into memory");
    }

    fn fast() -> SupervisorOptions {
        SupervisorOptions {
            initial_backoff: Duration::from_millis(100),
            max_backoff: Duration::from_millis(400),
            stable_after: Duration::from_secs(60),
            start_poll: Duration::from_millis(50),
            ready_poll: Duration::from_millis(100),
            stop_timeout: Duration::from_secs(5),
            upstream_poll: Duration::from_secs(60),
            fault_grace: Duration::from_millis(200),
        }
    }

    fn fake_launch(exit_after_ms: Option<u64>) -> impl FnMut(u16) -> Result<Launch, String> + Send + 'static {
        fake_launch_with(exit_after_ms, Vec::new())
    }

    fn fake_launch_with(
        exit_after_ms: Option<u64>,
        more: Vec<(String, String)>,
    ) -> impl FnMut(u16) -> Result<Launch, String> + Send + 'static {
        move |port| {
            let mut env = vec![
                ("AI_ENGINE_PORT".to_string(), port.to_string()),
                ("CUDA_VISIBLE_DEVICES".to_string(), "3".to_string()),
            ];
            if let Some(ms) = exit_after_ms {
                env.push(("AI_ENGINE_EXIT_AFTER_MS".into(), ms.to_string()));
            }
            env.extend(more.iter().cloned());
            Ok(Launch {
                program: std::env::current_exe().map_err(|e| e.to_string())?,
                args: ["tests::fake_engine_process", "--exact", "--ignored", "--nocapture"].map(String::from).to_vec(),
                env,
                cwd: None,
                port,
            })
        }
    }

    async fn get(url: &str) -> String {
        reqwest::Client::new().get(url).send().await.unwrap().text().await.unwrap()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn starts_an_engine_with_its_key_and_gpus_then_stops_it() {
        let engines = Engines::new(fast()).unwrap();
        let slot = engines.add("m", Modality::Chat, Engine::LlamaCpp, vec![]).unwrap();
        let handle = slot.handle();
        assert_eq!(handle.state(), EngineState::Preparing);
        slot.run_process(fake_launch(None));
        let s = handle.wait_for(Duration::from_secs(30), |s| s.state == EngineState::Ready).await;
        assert_eq!(s.state, EngineState::Ready, "{s:?}");
        let base = s.base_url.clone().unwrap();
        let body = get(&format!("{base}/health")).await;
        assert_eq!(body, format!("key={} gpus=3", s.auth.unwrap().expose()));
        engines.shutdown().await;
        assert_eq!(handle.state(), EngineState::Stopped);
        assert!(reqwest::Client::new().get(format!("{base}/health")).send().await.is_err(), "still running");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn stop_all_ends_every_engine_and_the_models_can_start_again() {
        let engines = Engines::new(fast()).unwrap();
        let slot = engines.add("m", Modality::Chat, Engine::LlamaCpp, vec![]).unwrap();
        let handle = slot.handle();
        slot.run_process(fake_launch(None));
        let first = handle.wait_for(Duration::from_secs(30), |s| s.state == EngineState::Ready).await;
        assert_eq!(first.state, EngineState::Ready, "{first:?}");
        let base = first.base_url.unwrap();
        engines.stop_all().await;
        assert_eq!(handle.state(), EngineState::Stopped);
        assert!(engines.handles().is_empty() && engines.find("m").is_none());
        assert!(reqwest::Client::new().get(format!("{base}/health")).send().await.is_err(), "still running");

        let again = engines.add("m", Modality::Chat, Engine::LlamaCpp, vec![]).expect("the model is free again");
        let handle = again.handle();
        again.run_process(fake_launch(None));
        let s = handle.wait_for(Duration::from_secs(30), |s| s.state == EngineState::Ready).await;
        assert_eq!(s.state, EngineState::Ready, "{s:?}");
        engines.shutdown().await;
        assert_eq!(handle.state(), EngineState::Stopped);
        // After shutdown, nothing starts again, even after a stop_all.
        engines.stop_all().await;
        let late = engines.add("m", Modality::Chat, Engine::LlamaCpp, vec![]).unwrap();
        let handle = late.handle();
        late.run_process(fake_launch(None));
        let s = handle.wait_for(Duration::from_secs(5), |s| s.state == EngineState::Stopped).await;
        assert_eq!(s.state, EngineState::Stopped, "{s:?}");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn remove_ends_one_engine_and_leaves_the_others() {
        let engines = Engines::new(fast()).unwrap();
        let mut handles = Vec::new();
        for id in ["a", "b"] {
            let slot = engines.add(id, Modality::Chat, Engine::LlamaCpp, vec![]).unwrap();
            handles.push(slot.handle());
            slot.run_process(fake_launch(None));
        }
        for h in &handles {
            let s = h.wait_for(Duration::from_secs(30), |s| s.state == EngineState::Ready).await;
            assert_eq!(s.state, EngineState::Ready, "{s:?}");
        }
        let base_a = handles[0].status().base_url.unwrap();
        assert!(engines.remove("a").await);
        assert_eq!(handles[0].state(), EngineState::Stopped);
        assert!(engines.find("a").is_none() && engines.find("b").is_some());
        assert!(reqwest::Client::new().get(format!("{base_a}/health")).send().await.is_err(), "a still runs");
        assert_eq!(handles[1].state(), EngineState::Ready);
        assert!(!engines.remove("a").await, "already gone");
        // A slot that never ran is forgotten at once.
        engines.add("c", Modality::Chat, Engine::LlamaCpp, vec![]).unwrap();
        assert!(engines.remove("c").await);
        assert!(engines.add("a", Modality::Chat, Engine::LlamaCpp, vec![]).is_ok(), "the ID is free again");
        engines.shutdown().await;
        assert_eq!(handles[1].state(), EngineState::Stopped);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn restarts_an_engine_that_exits() {
        let engines = Engines::new(fast()).unwrap();
        let slot = engines.add("m", Modality::Chat, Engine::LlamaCpp, vec![]).unwrap();
        let handle = slot.handle();
        slot.run_process(fake_launch(Some(700)));
        let s = handle.wait_for(Duration::from_secs(30), |s| s.restarts >= 1 && s.state == EngineState::Ready).await;
        assert!(s.restarts >= 1 && s.state == EngineState::Ready, "{s:?}");
        engines.shutdown().await;
        assert_eq!(handle.state(), EngineState::Stopped);
    }

    /// A tester's Mac answered HTTP 500 for every image after the GPU ran
    /// out of memory once: ggml's Metal backend stays broken until the
    /// process ends. The lines that say so, from sd-server there and from
    /// llama.cpp's Metal code, and lines that only look alike.
    #[test]
    fn metal_lines_name_the_gpu_fault() {
        let faults: Vec<Option<GpuFault>> = METAL_OUT_OF_MEMORY.iter().map(|l| GpuFault::in_line(l)).collect();
        assert_eq!(
            faults,
            [Some(GpuFault::OutOfMemory), None, Some(GpuFault::GpuFailed), None, None, None],
            "the reason, then the error state"
        );
        // llama.cpp's ggml prints the reason after the command buffer.
        assert_eq!(
            GpuFault::in_line("error: Insufficient Memory (00000008:kIOGPUCommandBufferCallbackErrorOutOfMemory)"),
            Some(GpuFault::OutOfMemory)
        );
        assert_eq!(
            GpuFault::in_line("error: Caused GPU Timeout Error (00000002:kIOGPUCommandBufferCallbackErrorTimeout)"),
            Some(GpuFault::GpuFailed)
        );
        for calm in [
            "ggml_metal_device_init: recommendedMaxWorkingSetSize  = 11453.25 MB",
            "[I] generate_image 512x512 --- image.cpp:924",
            "srv  log_server_r: request: POST /v1/chat/completions 127.0.0.1 500",
            "",
        ] {
            assert_eq!(GpuFault::in_line(calm), None, "{calm}");
        }
        assert_eq!(GpuFault::GpuFailed.with(GpuFault::OutOfMemory), GpuFault::OutOfMemory);
        assert_eq!(GpuFault::OutOfMemory.with(GpuFault::GpuFailed), GpuFault::OutOfMemory);
        assert_eq!(GpuFault::GpuFailed.with(GpuFault::GpuFailed), GpuFault::GpuFailed);
    }

    #[test]
    fn a_gpu_fault_says_what_happened_and_what_to_do() {
        let image = GpuFault::OutOfMemory.words(Modality::Image);
        assert_eq!(image, "The image model ran out of GPU memory. Stop other models, or try a smaller image.");
        assert_eq!(GpuFault::OutOfMemory.error_message(Modality::Image), image);
        assert_eq!(
            GpuFault::OutOfMemory.words(Modality::Chat),
            "The chat model ran out of GPU memory. Stop other models, or serve a smaller one."
        );
        assert_eq!(GpuFault::GpuFailed.words(Modality::SpeechToText), "The GPU failed a task for the speech model.");
        assert_eq!(
            GpuFault::GpuFailed.error_message(Modality::Embeddings),
            "The GPU failed a task for the embedding model. 6529 AI starts it again by itself."
        );
        assert_eq!((GpuFault::OutOfMemory.code(), GpuFault::GpuFailed.code()), ("out_of_memory", "gpu_failed"));
    }

    fn fault_marker(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("ai-engines-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("faulted")
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_engine_whose_gpu_ran_out_of_memory_starts_again_with_the_reason() {
        let marker = fault_marker("oom");
        let engines = Engines::new(fast()).unwrap();
        let slot = engines.add("img", Modality::Image, Engine::StableDiffusionCpp, vec![]).unwrap();
        let handle = slot.handle();
        let env = vec![("AI_ENGINE_FAULT_ONCE".to_string(), marker.display().to_string())];
        slot.run_process(fake_launch_with(None, env));
        let first = handle.wait_for(Duration::from_secs(30), |s| s.state == EngineState::Ready).await;
        assert_eq!(first.state, EngineState::Ready, "{first:?}");
        // It keeps running, as the broken engines do, and is stopped anyway.
        let faulted = handle.wait_for(Duration::from_secs(10), |s| s.gpu_faults >= 2).await;
        assert_eq!(faulted.gpu_faults, 2, "the reason's line and the error state's: {faulted:?}");
        assert_eq!(faulted.state, EngineState::Restarting, "{faulted:?}");
        assert_eq!(faulted.fault, Some(GpuFault::OutOfMemory));
        assert_eq!(faulted.detail.as_deref(), Some(GpuFault::OutOfMemory.words(Modality::Image).as_str()));
        let again =
            handle.wait_for(Duration::from_secs(30), |s| s.state == EngineState::Ready && s.restarts >= 1).await;
        assert_eq!((again.state, again.restarts, again.fault), (EngineState::Ready, 1, None), "{again:?}");
        // The restart count says a new process runs. Its pid needn't differ:
        // macOS on CI gave the new process the number the old one had freed.
        assert!(again.pid.is_some() && first.pid.is_some(), "{again:?}");
        assert_eq!(again.gpu_faults, 2, "the count outlives the run");
        engines.shutdown().await;
        let _ = std::fs::remove_dir_all(marker.parent().unwrap());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_engine_that_exits_after_a_gpu_fault_gives_the_fault_as_its_reason() {
        let marker = fault_marker("oom-exit");
        let engines = Engines::new(fast()).unwrap();
        let slot = engines.add("chat", Modality::Chat, Engine::LlamaCpp, vec![]).unwrap();
        let handle = slot.handle();
        let env = vec![
            ("AI_ENGINE_FAULT_ONCE".to_string(), marker.display().to_string()),
            ("AI_ENGINE_FAULT_EXIT".to_string(), "1".to_string()),
        ];
        slot.run_process(fake_launch_with(None, env));
        let stopped = handle.wait_for(Duration::from_secs(30), |s| s.restarts >= 1).await;
        assert_eq!(stopped.restarts, 1, "{stopped:?}");
        assert_eq!(stopped.fault, Some(GpuFault::OutOfMemory), "{stopped:?}");
        assert_eq!(stopped.detail.as_deref(), Some(GpuFault::OutOfMemory.words(Modality::Chat).as_str()));
        let again = handle.wait_for(Duration::from_secs(30), |s| s.state == EngineState::Ready).await;
        assert_eq!((again.state, again.fault), (EngineState::Ready, None), "{again:?}");
        engines.shutdown().await;
        let _ = std::fs::remove_dir_all(marker.parent().unwrap());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_restart_on_request_takes_a_fresh_command_line() {
        let engines = Engines::new(fast()).unwrap();
        let slot = engines.add("m", Modality::Chat, Engine::LlamaCpp, vec![]).unwrap();
        let handle = slot.handle();
        let launches = Arc::new(StdMutex::new(0u32));
        let counted = launches.clone();
        let mut inner = fake_launch(None);
        slot.run_process(move |port| {
            *counted.lock().unwrap() += 1;
            inner(port)
        });
        let first = handle.wait_for(Duration::from_secs(30), |s| s.state == EngineState::Ready).await;
        assert_eq!(first.state, EngineState::Ready, "{first:?}");
        assert!(engines.restart("m"));
        assert!(!engines.restart("nobody"));
        let again =
            handle.wait_for(Duration::from_secs(30), |s| s.state == EngineState::Ready && s.restarts == 1).await;
        assert_eq!((again.state, again.restarts), (EngineState::Ready, 1), "{again:?}");
        // The restart count says a new process runs. Its pid needn't differ:
        // macOS on CI gave the new process the number the old one had freed.
        assert!(again.pid.is_some() && first.pid.is_some(), "{again:?}");
        assert_eq!(*launches.lock().unwrap(), 2);
        engines.shutdown().await;
    }

    #[tokio::test]
    async fn a_missing_program_is_retried_and_reported() {
        let engines = Engines::new(fast()).unwrap();
        let slot = engines.add("m", Modality::SpeechToText, Engine::WhisperCpp, vec![]).unwrap();
        let handle = slot.handle();
        slot.run_process(|port| {
            Ok(Launch {
                program: "/surely/not/here/whisper-server".into(),
                args: vec!["--port".into(), port.to_string()],
                env: vec![],
                cwd: None,
                port,
            })
        });
        let s = handle.wait_for(Duration::from_secs(10), |s| s.restarts >= 2).await;
        assert!(s.restarts >= 2, "{s:?}");
        assert!(s.detail.unwrap_or_default().contains("cannot start"));
        engines.shutdown().await;
    }

    #[test]
    fn models_are_served_once_and_handles_are_found() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let engines = Engines::new(fast()).unwrap();
            let slot = engines.add("a", Modality::Chat, Engine::LlamaCpp, vec![]).unwrap();
            assert!(engines.add("a", Modality::Chat, Engine::LlamaCpp, vec![]).is_err());
            assert!(slot.handle().status().auth.is_some(), "llama engines get a key");
            let w = engines.add("w", Modality::SpeechToText, Engine::WhisperCpp, vec![]).unwrap();
            assert!(w.handle().status().auth.is_none());
            slot.attach("http://127.0.0.1:1/".into(), None);
            let a = engines.find("a").unwrap();
            assert_eq!(a.state(), EngineState::Ready);
            assert_eq!(a.status().base_url.as_deref(), Some("http://127.0.0.1:1"));
            assert!(engines.find("zzz").is_none());
            assert_eq!(engines.handles().len(), 2);
        });
    }

    /// A fake upstream that answers /models with 200 for one key and 401 for
    /// any other, and records each Authorization header.
    async fn fake_upstream(good_key: &'static str) -> (String, Arc<StdMutex<Vec<String>>>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/v1", listener.local_addr().unwrap());
        let seen = Arc::new(StdMutex::new(Vec::new()));
        let seen2 = seen.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut s, _)) = listener.accept().await else { return };
                let mut buf = vec![0u8; 4096];
                let n = s.read(&mut buf).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]).to_string();
                let auth = head
                    .lines()
                    .find_map(|l| l.strip_prefix("authorization: ").or_else(|| l.strip_prefix("Authorization: ")))
                    .unwrap_or("")
                    .to_string();
                let path_ok = head.starts_with("GET /v1/models ");
                seen2.lock().unwrap().push(auth.clone());
                let status = if path_ok && auth == format!("Bearer {good_key}") { "200 OK" } else { "401 No" };
                let reply = format!("HTTP/1.1 {status}\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}");
                let _ = s.write_all(reply.as_bytes()).await;
            }
        });
        (base, seen)
    }

    #[tokio::test]
    async fn an_upstream_is_checked_with_its_key() {
        let (base, seen) = fake_upstream("sk-good").await;
        let engines = Engines::new(fast()).unwrap();
        let good = engines.add("good", Modality::Chat, Engine::Upstream, vec![]).unwrap();
        let bad = engines.add("bad", Modality::Chat, Engine::Upstream, vec![]).unwrap();
        let (gh, bh) = (good.handle(), bad.handle());
        good.run_upstream(base.clone(), "gpt-x".into(), Secret::new("sk-good"));
        bad.run_upstream(base.clone(), "gpt-x".into(), Secret::new("sk-bad"));
        let g = gh.wait_for(Duration::from_secs(10), |s| s.state == EngineState::Ready).await;
        assert_eq!(g.state, EngineState::Ready, "{g:?}");
        assert_eq!(g.upstream_model.as_deref(), Some("gpt-x"));
        let b = bh.wait_for(Duration::from_secs(10), |s| s.state == EngineState::Failed).await;
        assert_eq!(b.state, EngineState::Failed, "{b:?}");
        assert!(!b.detail.unwrap().contains("sk-bad"));
        // One check each at start; the next waits a minute.
        tokio::time::sleep(Duration::from_millis(200)).await;
        let mut auths = seen.lock().unwrap().clone();
        auths.sort();
        assert_eq!(auths, vec!["Bearer sk-bad".to_string(), "Bearer sk-good".to_string()]);
        engines.shutdown().await;
        assert_eq!(gh.state(), EngineState::Stopped);
    }

    #[test]
    fn backoff_doubles_up_to_the_cap() {
        let max = Duration::from_secs(60);
        assert_eq!(next_backoff(Duration::from_secs(1), max), Duration::from_secs(2));
        assert_eq!(next_backoff(Duration::from_secs(40), max), max);
    }

    #[test]
    fn secrets_do_not_print() {
        let s = Secret::new("sk-abc");
        assert_eq!(format!("{s:?}"), "Secret([redacted])");
        assert_eq!(s.expose(), "sk-abc");
    }
}
