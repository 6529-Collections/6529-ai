//! `GET /metrics`: the service's counters in Prometheus' text format,
//! version 0.0.4, for a scraper on this computer.
//!
//! Off unless the config's `[metrics] enabled` turns it on; while off the
//! path answers HTTP 404 and nothing is counted. It answers on the local
//! surface alone, never on a gateway's public address. A request needs the
//! owner token, the page's session, or an app key with the `metrics`
//! scope, unless `[metrics] without_key` lets any program that reaches
//! the loopback address read it.
//!
//! Every label holds a name the service chose or knows: a route from a
//! fixed list, the ID of a model an engine here, a closed model or the
//! network serves, an HTTP status, or an error code the service wrote.
//! A model name a request gave that the service doesn't know is left out,
//! so no prompt, reply, path, key or address reaches a label.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, RwLock};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use bytes::Bytes;
use http_body_util::BodyExt;
use hyper::body::{Frame, Incoming, SizeHint};
use hyper::header::{HeaderValue, CACHE_CONTROL, CONTENT_TYPE, HOST, ORIGIN};
use hyper::{Method, Request, Response, StatusCode};
use serde_json::Value;

use crate::auth::{bearer, constant_time_eq};
use crate::login;
use crate::reply::{error, not_found, with_type, Body, BoxError, Reply};
use crate::routes::Ctx;
use crate::{ApiState, Surface};

/// The content type of Prometheus' text format.
pub const TEXT_FORMAT: &str = "text/plain; version=0.0.4; charset=utf-8";

/// Seconds from a request to its reply's last byte.
const DURATION_BUCKETS: &[f64] = &[0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0, 30.0, 60.0, 120.0, 300.0, 600.0];
/// Seconds from a request to the first streamed chunk that carries text.
const TTFT_BUCKETS: &[f64] = &[0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0, 30.0, 60.0];
/// Tokens a second of one streamed reply, after its first token.
const TPS_BUCKETS: &[f64] = &[1.0, 2.5, 5.0, 10.0, 20.0, 30.0, 50.0, 75.0, 100.0, 150.0, 200.0, 300.0, 500.0];

/// How long one answer of nvidia-smi serves, and how long the service
/// waits before it asks again after nvidia-smi gave none.
const GPU_FRESH: Duration = Duration::from_secs(10);
const GPU_RETRY: Duration = Duration::from_secs(600);

/// The longest line of a streamed reply the counter reads. A longer one,
/// which no engine sends, is skipped.
const MAX_LINE: usize = 1 << 20;

/// What the config's `[metrics]` says.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MetricsSettings {
    pub enabled: bool,
    /// Answers a request with no key too, from any program that reaches
    /// the loopback address, every user of this computer included.
    pub without_key: bool,
}

/// The fit check's room, which the service gives `GET /metrics`: the
/// check lives in the service, beside the engines it starts.
pub trait FitRoom: Send + Sync {
    /// None when the check has no budget, because the probe read no
    /// memory.
    fn room(&self) -> Option<FitUse>;
}

/// What the fit check counts now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FitUse {
    /// Bytes of model files the models served at once may take.
    pub files_limit: u64,
    /// Bytes of files the models started take.
    pub files_used: u64,
    /// Bytes the files and the engines' working memory may take together.
    pub all_limit: u64,
    /// Bytes the models started take with their working memory.
    pub all_used: u64,
    /// Each model counted: its ID, its files and its working memory.
    pub models: Vec<(String, u64, u64)>,
    /// GPU memory sessions hold, which the limits above already leave
    /// out, and how many sessions hold it. No session's name comes here.
    pub held_bytes: u64,
    pub holders: u64,
}

/// The kinds of request the counters keep apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum RouteKind {
    Chat,
    Completions,
    Embeddings,
    Images,
    Transcriptions,
    Speech,
    Models,
    /// Any other path under `/v1`.
    OtherV1,
    /// The management API under `/ai/`.
    Management,
}

impl RouteKind {
    /// The kind of an API request, or None for one that isn't counted:
    /// the page's files, its sign-in, a browser's CORS check, and
    /// `/metrics` itself.
    pub fn of(method: &Method, path: &str) -> Option<RouteKind> {
        if method == Method::OPTIONS {
            return None;
        }
        Some(match path {
            "/v1/chat/completions" => RouteKind::Chat,
            "/v1/completions" => RouteKind::Completions,
            "/v1/embeddings" => RouteKind::Embeddings,
            "/v1/images/generations" => RouteKind::Images,
            "/v1/audio/transcriptions" => RouteKind::Transcriptions,
            "/v1/audio/speech" => RouteKind::Speech,
            p if p == "/v1/models" || p.starts_with("/v1/models/") => RouteKind::Models,
            p if p == "/v1" || p.starts_with("/v1/") => RouteKind::OtherV1,
            p if p.starts_with("/ai/") => RouteKind::Management,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            RouteKind::Chat => "chat",
            RouteKind::Completions => "completions",
            RouteKind::Embeddings => "embeddings",
            RouteKind::Images => "images",
            RouteKind::Transcriptions => "transcriptions",
            RouteKind::Speech => "speech",
            RouteKind::Models => "models",
            RouteKind::OtherV1 => "other",
            RouteKind::Management => "management",
        }
    }

    fn streams_text(self) -> bool {
        matches!(self, RouteKind::Chat | RouteKind::Completions)
    }
}

/// The code of an error the service wrote, which [`crate::reply::error`]
/// puts on the response for the counters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ErrorCode(pub String);

/// A count kept in buckets, as Prometheus' histogram is.
#[derive(Clone, Debug, PartialEq)]
struct Histogram {
    bounds: &'static [f64],
    /// How many values fell in each bucket, not summed.
    counts: Vec<u64>,
    sum: f64,
    count: u64,
}

impl Histogram {
    fn new(bounds: &'static [f64]) -> Histogram {
        Histogram { bounds, counts: vec![0; bounds.len()], sum: 0.0, count: 0 }
    }

    fn add(&mut self, v: f64) {
        if !v.is_finite() || v < 0.0 {
            return;
        }
        if let Some(i) = self.bounds.iter().position(|b| v <= *b) {
            self.counts[i] += 1;
        }
        self.sum += v;
        self.count += 1;
    }
}

type Key = (RouteKind, String);

/// GPU memory by process, from nvidia-smi, or None when it gave none.
type GpuBytes = Option<BTreeMap<u32, u64>>;

#[derive(Default)]
struct Counts {
    requests: BTreeMap<(RouteKind, String, u16), u64>,
    errors: BTreeMap<(RouteKind, String, String), u64>,
    in_flight: BTreeMap<Key, u64>,
    duration: BTreeMap<Key, Histogram>,
    ttft: BTreeMap<Key, Histogram>,
    tps: BTreeMap<Key, Histogram>,
}

/// The counters, and what `GET /metrics` reads besides them.
pub struct Metrics {
    enabled: AtomicBool,
    without_key: AtomicBool,
    counts: Mutex<Counts>,
    fit: RwLock<Option<Arc<dyn FitRoom>>>,
    /// nvidia-smi's last answer and when it came.
    gpu: Mutex<Option<(Instant, GpuBytes)>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // Every update is one statement, so a panic leaves the counts whole.
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Default for Metrics {
    fn default() -> Metrics {
        Metrics {
            enabled: AtomicBool::new(false),
            without_key: AtomicBool::new(false),
            counts: Mutex::new(Counts::default()),
            fit: RwLock::new(None),
            gpu: Mutex::new(None),
        }
    }
}

impl Metrics {
    pub fn new() -> Arc<Metrics> {
        Arc::new(Metrics::default())
    }

    /// The service sets these from the config at start.
    pub fn set_settings(&self, s: MetricsSettings) {
        self.enabled.store(s.enabled, Ordering::Relaxed);
        self.without_key.store(s.without_key, Ordering::Relaxed);
    }

    pub fn settings(&self) -> MetricsSettings {
        MetricsSettings {
            enabled: self.enabled.load(Ordering::Relaxed),
            without_key: self.without_key.load(Ordering::Relaxed),
        }
    }

    fn enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    /// The service gives the fit check once it has made it.
    pub fn set_fit(&self, fit: Option<Arc<dyn FitRoom>>) {
        *self.fit.write().unwrap_or_else(|e| e.into_inner()) = fit;
    }

    fn fit(&self) -> Option<Arc<dyn FitRoom>> {
        self.fit.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn begin(self: &Arc<Self>, kind: RouteKind, model: &str) -> InFlight {
        let key = (kind, model.to_string());
        *lock(&self.counts).in_flight.entry(key.clone()).or_insert(0) += 1;
        InFlight { metrics: self.clone(), key }
    }

    /// Counts the reply's status and error, and returns it with a body
    /// that counts its time, and for a streamed chat or completion its
    /// first token and its tokens a second, when it ends.
    pub fn observe(self: &Arc<Self>, tag: Tag, started: Instant, response: Response<Body>) -> Response<Body> {
        let Some(kind) = tag.kind else { return response };
        if !self.enabled() {
            return response;
        }
        let (model, flight) = tag.take();
        let status = response.status();
        {
            let mut c = lock(&self.counts);
            *c.requests.entry((kind, model.clone(), status.as_u16())).or_insert(0) += 1;
            if status.is_client_error() || status.is_server_error() {
                let code = response
                    .extensions()
                    .get::<ErrorCode>()
                    .map(|c| c.0.clone())
                    .filter(|c| is_code(c))
                    .unwrap_or_else(|| status.as_u16().to_string());
                *c.errors.entry((kind, model.clone(), code)).or_insert(0) += 1;
            }
        }
        let streamed = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|t| t.trim_start().to_ascii_lowercase().starts_with("text/event-stream"));
        let tap = (kind.streams_text() && status.is_success() && streamed).then(SseTap::default);
        let metrics = self.clone();
        response.map(|inner| Observed { inner, metrics, kind, model, started, tap, flight, done: false }.boxed_unsync())
    }

    fn end(&self, kind: RouteKind, model: &str, took: Duration, tap: Option<&SseTap>, started: Instant) {
        let key = (kind, model.to_string());
        let mut c = lock(&self.counts);
        c.duration.entry(key.clone()).or_insert_with(|| Histogram::new(DURATION_BUCKETS)).add(took.as_secs_f64());
        let Some(tap) = tap else { return };
        if let Some(first) = tap.first {
            let ttft = first.saturating_duration_since(started).as_secs_f64();
            c.ttft.entry(key.clone()).or_insert_with(|| Histogram::new(TTFT_BUCKETS)).add(ttft);
        }
        if let Some(rate) = tap.tokens_per_second() {
            c.tps.entry(key).or_insert_with(|| Histogram::new(TPS_BUCKETS)).add(rate);
        }
    }

    /// nvidia-smi's GPU memory by process, asked at most every 10 seconds.
    fn gpu_bytes(&self) -> GpuBytes {
        let mut held = lock(&self.gpu);
        if let Some((at, answer)) = held.as_ref() {
            let fresh = if answer.is_some() { GPU_FRESH } else { GPU_RETRY };
            if at.elapsed() < fresh {
                return answer.clone();
            }
        }
        let answer = ai_probe::nvidia_gpu_bytes();
        *held = Some((Instant::now(), answer.clone()));
        answer
    }
}

/// An error code is a word the service wrote, such as `no_provider`.
fn is_code(c: &str) -> bool {
    !c.is_empty() && c.len() <= 48 && c.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// A request in flight for a model, until it drops.
pub struct InFlight {
    metrics: Arc<Metrics>,
    key: Key,
}

impl Drop for InFlight {
    fn drop(&mut self) {
        let mut c = lock(&self.metrics.counts);
        if let Some(n) = c.in_flight.get_mut(&self.key) {
            *n = n.saturating_sub(1);
        }
    }
}

/// One request's kind and, once the route knows it, its model.
pub struct Tag {
    metrics: Arc<Metrics>,
    kind: Option<RouteKind>,
    held: Mutex<Option<(String, InFlight)>>,
}

impl Tag {
    pub fn new(metrics: &Arc<Metrics>, kind: Option<RouteKind>) -> Tag {
        Tag { metrics: metrics.clone(), kind, held: Mutex::new(None) }
    }

    /// Names the model the request is for, which counts it in flight
    /// until its reply ends. The route calls it only with a model an
    /// engine here, a closed model or the network serves, so the label
    /// never carries a name the caller made up.
    pub fn model(&self, name: &str) {
        let Some(kind) = self.kind else { return };
        if !self.metrics.enabled() {
            return;
        }
        let mut held = lock(&self.held);
        if held.is_none() {
            *held = Some((name.to_string(), self.metrics.begin(kind, name)));
        }
    }

    fn take(self) -> (String, Option<InFlight>) {
        match self.held.into_inner().unwrap_or_else(|e| e.into_inner()) {
            Some((model, flight)) => (model, Some(flight)),
            None => (String::new(), None),
        }
    }
}

/// A reply's body that counts its time when it ends, or when the client
/// goes, and reads a streamed reply's chunks for its tokens.
struct Observed {
    inner: Body,
    metrics: Arc<Metrics>,
    kind: RouteKind,
    model: String,
    started: Instant,
    tap: Option<SseTap>,
    /// Given back at the reply's end, before the client sees it end.
    flight: Option<InFlight>,
    done: bool,
}

impl Observed {
    fn finish(&mut self) {
        if std::mem::replace(&mut self.done, true) {
            return;
        }
        self.flight = None;
        self.metrics.end(self.kind, &self.model, self.started.elapsed(), self.tap.as_ref(), self.started);
    }
}

impl hyper::body::Body for Observed {
    type Data = Bytes;
    type Error = BoxError;

    fn poll_frame(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<Frame<Bytes>, BoxError>>> {
        let this = &mut *self;
        let polled = Pin::new(&mut this.inner).poll_frame(cx);
        match &polled {
            Poll::Ready(Some(Ok(frame))) => {
                if let (Some(tap), Some(data)) = (this.tap.as_mut(), frame.data_ref()) {
                    tap.feed(data, Instant::now());
                }
            }
            Poll::Ready(None) | Poll::Ready(Some(Err(_))) => this.finish(),
            Poll::Pending => {}
        }
        polled
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}

impl Drop for Observed {
    fn drop(&mut self) {
        self.finish();
    }
}

/// Reads a streamed chat or completion as it passes: when its first chunk
/// with text came, its last, and how many tokens it holds. It keeps no
/// text.
#[derive(Debug, Default)]
pub(crate) struct SseTap {
    line: Vec<u8>,
    skipping: bool,
    first: Option<Instant>,
    last: Option<Instant>,
    /// Chunks that carried text, reasoning or a tool call.
    chunks: u64,
    /// `usage.completion_tokens`, when the reply carried it.
    usage: Option<u64>,
}

impl SseTap {
    pub(crate) fn feed(&mut self, data: &[u8], now: Instant) {
        for part in data.split_inclusive(|b| *b == b'\n') {
            let ends = part.ends_with(b"\n");
            if self.skipping {
                if ends {
                    self.skipping = false;
                }
                continue;
            }
            if self.line.len() + part.len() > MAX_LINE {
                self.line.clear();
                self.skipping = !ends;
                continue;
            }
            self.line.extend_from_slice(part);
            if ends {
                let line = std::mem::take(&mut self.line);
                self.read_line(&line, now);
            }
        }
    }

    fn read_line(&mut self, line: &[u8], now: Instant) {
        let Some(payload) = line.trim_ascii().strip_prefix(b"data:") else { return };
        let payload = payload.trim_ascii();
        if payload == b"[DONE]" {
            return;
        }
        let Ok(v) = serde_json::from_slice::<Value>(payload) else { return };
        if let Some(n) = v.pointer("/usage/completion_tokens").and_then(Value::as_u64) {
            self.usage = Some(n);
        }
        if carries_text(&v) {
            self.first.get_or_insert(now);
            self.last = Some(now);
            self.chunks += 1;
        }
    }

    /// The reply's tokens after the first, over the time from the first
    /// to the last: the rate it generated at, without the prompt's time.
    /// Its usage gives the tokens when the client asked for it; else each
    /// chunk with text counts as one token, as llama.cpp sends them.
    pub(crate) fn tokens_per_second(&self) -> Option<f64> {
        let tokens = self.usage.unwrap_or(self.chunks);
        let span = self.last?.saturating_duration_since(self.first?).as_secs_f64();
        (tokens >= 2 && span > 0.0).then(|| (tokens - 1) as f64 / span)
    }
}

fn carries_text(v: &Value) -> bool {
    let text = |v: &Value| v.as_str().is_some_and(|s| !s.is_empty());
    v["choices"].as_array().is_some_and(|choices| {
        choices.iter().any(|c| {
            let d = &c["delta"];
            // llama.cpp streams reasoning as reasoning_content, vLLM as
            // reasoning.
            text(&d["content"])
                || text(&d["reasoning_content"])
                || text(&d["reasoning"])
                || d["tool_calls"].as_array().is_some_and(|t| !t.is_empty())
                || text(&c["text"])
        })
    })
}

/// `GET /metrics`.
pub(crate) async fn route(req: &Request<Incoming>, ctx: &Ctx) -> Reply {
    let Surface::Local { .. } = ctx.surface else { return Err(not_found()) };
    let state = &ctx.state;
    let settings = state.metrics.settings();
    if !settings.enabled {
        return Err(error(
            StatusCode::NOT_FOUND,
            "not_found",
            "metrics are off; turn them on with [metrics] enabled = true in the config, then restart",
        ));
    }
    if req.method() != Method::GET && req.method() != Method::HEAD {
        return Err(error(StatusCode::METHOD_NOT_ALLOWED, "method_not_allowed", "metrics answer GET only"));
    }
    // A page in a browser has no business here: only the page's own
    // origin passes.
    if let Some(origin) = req.headers().get(ORIGIN) {
        let host = req.headers().get(HOST).and_then(|h| h.to_str().ok()).unwrap_or("");
        let own = origin.to_str().is_ok_and(|o| {
            !host.is_empty()
                && (o.eq_ignore_ascii_case(&format!("http://{host}"))
                    || o.eq_ignore_ascii_case(&format!("https://{host}")))
        });
        if !own {
            return Err(error(StatusCode::FORBIDDEN, "scope_denied", "metrics may not be read from another origin"));
        }
    }
    let allowed = match bearer(req.headers()) {
        Some(token) if constant_time_eq(token.as_bytes(), state.owner_token.as_bytes()) => true,
        Some(token) => match state.store.check_key(token, ai_store::now_unix()) {
            Ok(Some(k)) if k.metrics => true,
            Ok(Some(_)) => {
                return Err(error(
                    StatusCode::FORBIDDEN,
                    "scope_denied",
                    "this key may not read metrics; make one with the metrics scope: 6529-ai-cli keys create NAME --metrics",
                ))
            }
            Ok(None) => return Err(error(StatusCode::UNAUTHORIZED, "invalid_api_key", "the key is unknown, revoked or expired")),
            Err(e) => {
                log::error!("key check failed: {e}");
                return Err(error(StatusCode::INTERNAL_SERVER_ERROR, "server_error", "the key store failed"));
            }
        },
        None => login::session_of(req.headers(), state).is_some() || settings.without_key,
    };
    if !allowed {
        return Err(error(
            StatusCode::UNAUTHORIZED,
            "invalid_api_key",
            "send Authorization: Bearer <key>, with a key that has the metrics scope",
        ));
    }
    let text = render(state).await;
    let mut r = with_type(StatusCode::OK, TEXT_FORMAT, text);
    let h = r.headers_mut();
    h.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert("x-content-type-options", HeaderValue::from_static("nosniff"));
    h.insert(
        "content-security-policy",
        HeaderValue::from_static("default-src 'none'; sandbox; frame-ancestors 'none'"),
    );
    Ok(r)
}

/// What the engines hold, the sessions and the proxy's bytes, read off the
/// async threads: sysinfo and nvidia-smi read the system, and the sleeping
/// sessions are files.
struct Gauges {
    /// Each engine's process and the processes it started, by its pid.
    trees: BTreeMap<u32, ai_probe::ProcessTree>,
    gpu: GpuBytes,
    sessions: Option<SessionCounts>,
}

struct SessionCounts {
    vm: usize,
    hosting: usize,
    asleep: usize,
    suspended: usize,
}

/// The whole text of `GET /metrics`.
pub async fn render(state: &Arc<ApiState>) -> String {
    let statuses: Vec<_> = state
        .engines
        .handles()
        .into_iter()
        .map(|h| {
            let s = h.status();
            (h, s)
        })
        .collect();
    let pids: Vec<u32> = statuses.iter().filter_map(|(_, s)| s.pid).collect();
    let metrics = state.metrics.clone();
    let host = state.offers.host();
    let gauges = tokio::task::spawn_blocking(move || Gauges {
        trees: ai_probe::process_trees(&pids),
        gpu: if pids.is_empty() { None } else { metrics.gpu_bytes() },
        sessions: host.map(|h| SessionCounts {
            vm: h.sessions_of(ai_types::Offer::Vm),
            hosting: h.sessions_of(ai_types::Offer::Hosting),
            asleep: h.asleep_sessions().len(),
            suspended: h.suspended_sessions().len(),
        }),
    })
    .await
    .unwrap_or(Gauges { trees: BTreeMap::new(), gpu: None, sessions: None });

    let mut t = Text::default();
    t.head("ai6529_build_info", "gauge", "The service's version, as a label; the value is always 1.");
    t.sample("ai6529_build_info", &[("version", env!("CARGO_PKG_VERSION"))], 1.0);
    t.head("ai6529_uptime_seconds", "gauge", "Seconds since the service started.");
    t.sample("ai6529_uptime_seconds", &[], state.started.elapsed().as_secs() as f64);

    {
        let c = lock(&state.metrics.counts);
        t.head("ai6529_requests_total", "counter", "API requests by route, model and HTTP status.");
        for ((kind, model, status), n) in &c.requests {
            let status = status.to_string();
            let labels = [("route", kind.as_str()), ("model", model.as_str()), ("status", status.as_str())];
            t.sample("ai6529_requests_total", &labels, *n as f64);
        }
        t.head(
            "ai6529_request_errors_total",
            "counter",
            "API requests answered with HTTP 400 or more, by route, model and error code; the HTTP status stands for the code of an engine's or upstream's own error.",
        );
        for ((kind, model, code), n) in &c.errors {
            let labels = [("route", kind.as_str()), ("model", model.as_str()), ("code", code.as_str())];
            t.sample("ai6529_request_errors_total", &labels, *n as f64);
        }
        t.head(
            "ai6529_requests_in_flight",
            "gauge",
            "Requests for a model the service passed on and whose reply hasn't ended: those an engine runs and those it holds until a slot is free.",
        );
        for ((kind, model), n) in &c.in_flight {
            t.sample("ai6529_requests_in_flight", &[("route", kind.as_str()), ("model", model.as_str())], *n as f64);
        }
        t.histograms(
            "ai6529_request_duration_seconds",
            "Seconds from a request to its reply's last byte.",
            &c.duration,
        );
        t.histograms(
            "ai6529_time_to_first_token_seconds",
            "Seconds from a streamed chat or completion request to the first chunk with text, reasoning or a tool call.",
            &c.ttft,
        );
        t.histograms(
            "ai6529_tokens_per_second",
            "One streamed reply's tokens after its first, over the seconds from its first token to its last.",
            &c.tps,
        );
    }

    t.head("ai6529_engine_state", "gauge", "Each engine's state, as a label; the value is always 1.");
    for (h, s) in &statuses {
        let engine = engine_name(h.engine);
        t.sample(
            "ai6529_engine_state",
            &[("model", h.model_id.as_str()), ("engine", engine.as_str()), ("state", s.state.as_str())],
            1.0,
        );
    }
    t.head("ai6529_engine_restarts_total", "counter", "Times the service started an engine again.");
    for (h, s) in &statuses {
        let engine = engine_name(h.engine);
        let labels = [("model", h.model_id.as_str()), ("engine", engine.as_str())];
        t.sample("ai6529_engine_restarts_total", &labels, s.restarts as f64);
    }
    t.head(
        "ai6529_engine_resident_bytes",
        "gauge",
        "Resident memory of each engine's process and the processes it started.",
    );
    for (h, s) in &statuses {
        if let Some(tree) = s.pid.and_then(|p| gauges.trees.get(&p)) {
            let engine = engine_name(h.engine);
            let labels = [("model", h.model_id.as_str()), ("engine", engine.as_str())];
            t.sample("ai6529_engine_resident_bytes", &labels, tree.resident_bytes as f64);
        }
    }
    if let Some(gpu) = &gauges.gpu {
        t.head(
            "ai6529_engine_gpu_bytes",
            "gauge",
            "GPU memory of each engine's process and the processes it started, from nvidia-smi.",
        );
        for (h, s) in &statuses {
            if let Some(tree) = s.pid.and_then(|p| gauges.trees.get(&p)) {
                let bytes: u64 = tree.pids.iter().filter_map(|p| gpu.get(p)).sum();
                let engine = engine_name(h.engine);
                let labels = [("model", h.model_id.as_str()), ("engine", engine.as_str())];
                t.sample("ai6529_engine_gpu_bytes", &labels, bytes as f64);
            }
        }
    }

    if let Some(room) = state.metrics.fit().and_then(|f| f.room()) {
        t.head(
            "ai6529_fit_limit_bytes",
            "gauge",
            "The fit check's limits: rule files for the models' files, rule all for the files and the engines' working memory together.",
        );
        t.sample("ai6529_fit_limit_bytes", &[("rule", "files")], room.files_limit as f64);
        t.sample("ai6529_fit_limit_bytes", &[("rule", "all")], room.all_limit as f64);
        t.head(
            "ai6529_fit_used_bytes",
            "gauge",
            "What the models the service started take, as the fit check counts them.",
        );
        t.sample("ai6529_fit_used_bytes", &[("rule", "files")], room.files_used as f64);
        t.sample("ai6529_fit_used_bytes", &[("rule", "all")], room.all_used as f64);
        t.head(
            "ai6529_fit_free_bytes",
            "gauge",
            "The fit check's free room: its limit less what the models started take.",
        );
        t.sample(
            "ai6529_fit_free_bytes",
            &[("rule", "files")],
            room.files_limit.saturating_sub(room.files_used) as f64,
        );
        t.sample("ai6529_fit_free_bytes", &[("rule", "all")], room.all_limit.saturating_sub(room.all_used) as f64);
        t.head(
            "ai6529_fit_model_bytes",
            "gauge",
            "Each started model's files and working memory, as the fit check counts them.",
        );
        for (model, files, working) in &room.models {
            t.sample("ai6529_fit_model_bytes", &[("model", model.as_str()), ("part", "files")], *files as f64);
            t.sample("ai6529_fit_model_bytes", &[("model", model.as_str()), ("part", "working")], *working as f64);
        }
        t.head(
            "ai6529_fit_gpu_held_bytes",
            "gauge",
            "GPU memory sessions hold, which the fit check's limits above leave out.",
        );
        t.sample("ai6529_fit_gpu_held_bytes", &[], room.held_bytes as f64);
        t.head("ai6529_gpu_sessions", "gauge", "Sessions that hold GPU memory, as the fit check counts them.");
        t.sample("ai6529_gpu_sessions", &[], room.holders as f64);
    }

    if let Some(s) = &gauges.sessions {
        t.head("ai6529_sessions", "gauge", "Sessions on this computer: running by offer, asleep, and suspended.");
        t.sample("ai6529_sessions", &[("state", "running"), ("offer", "vm")], s.vm as f64);
        t.sample("ai6529_sessions", &[("state", "running"), ("offer", "hosting")], s.hosting as f64);
        t.sample("ai6529_sessions", &[("state", "asleep")], s.asleep as f64);
        t.sample("ai6529_sessions", &[("state", "suspended")], s.suspended as f64);
    }
    if let Some(egress) = state.offers.egress() {
        t.head(
            "ai6529_egress_bytes_total",
            "counter",
            "Bytes the internet access offer's proxy carried for sessions, both ways, since it started.",
        );
        t.sample("ai6529_egress_bytes_total", &[], egress.egress.bytes_carried() as f64);
    }
    t.0
}

/// The engine's name as the API writes it, such as `llama-cpp`.
fn engine_name(e: ai_types::Engine) -> String {
    serde_json::to_value(e).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default()
}

/// Prometheus' text format, written line by line.
#[derive(Default)]
struct Text(String);

impl Text {
    fn head(&mut self, name: &str, kind: &str, help: &str) {
        let _ = writeln!(self.0, "# HELP {name} {}", help.replace('\\', "\\\\").replace('\n', "\\n"));
        let _ = writeln!(self.0, "# TYPE {name} {kind}");
    }

    fn sample(&mut self, name: &str, labels: &[(&str, &str)], value: f64) {
        self.0.push_str(name);
        if !labels.is_empty() {
            self.0.push('{');
            for (i, (k, v)) in labels.iter().enumerate() {
                if i > 0 {
                    self.0.push(',');
                }
                let _ = write!(self.0, "{k}=\"{}\"", escape(v));
            }
            self.0.push('}');
        }
        let _ = writeln!(self.0, " {}", number(value));
    }

    fn histograms(&mut self, name: &str, help: &str, all: &BTreeMap<Key, Histogram>) {
        self.head(name, "histogram", help);
        let bucket = format!("{name}_bucket");
        for ((kind, model), h) in all {
            let mut sum = 0;
            for (bound, n) in h.bounds.iter().zip(&h.counts) {
                sum += n;
                let le = number(*bound);
                self.sample(
                    &bucket,
                    &[("route", kind.as_str()), ("model", model.as_str()), ("le", le.as_str())],
                    sum as f64,
                );
            }
            let labels = [("route", kind.as_str()), ("model", model.as_str())];
            self.sample(&bucket, &[labels[0], labels[1], ("le", "+Inf")], h.count as f64);
            self.sample(&format!("{name}_sum"), &labels, h.sum);
            self.sample(&format!("{name}_count"), &labels, h.count as f64);
        }
    }
}

fn escape(v: &str) -> String {
    v.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n")
}

/// A number as Prometheus reads it: whole numbers without a fraction.
fn number(v: f64) -> String {
    if v.is_finite() && v.fract() == 0.0 && v.abs() < 1e15 {
        format!("{}", v as i64)
    } else {
        format!("{v}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sse(chunks: &[&str]) -> Vec<u8> {
        chunks.iter().map(|c| format!("data: {c}\n\n")).collect::<String>().into_bytes()
    }

    #[test]
    fn routes_are_named_from_a_fixed_list() {
        assert_eq!(RouteKind::of(&Method::POST, "/v1/chat/completions"), Some(RouteKind::Chat));
        assert_eq!(RouteKind::of(&Method::GET, "/v1/models/qwen3-0.6b"), Some(RouteKind::Models));
        assert_eq!(RouteKind::of(&Method::POST, "/v1/audio/speech"), Some(RouteKind::Speech));
        assert_eq!(RouteKind::of(&Method::POST, "/v1/whatever/else"), Some(RouteKind::OtherV1));
        assert_eq!(RouteKind::of(&Method::GET, "/ai/v1/status"), Some(RouteKind::Management));
        assert_eq!(RouteKind::of(&Method::OPTIONS, "/v1/chat/completions"), None);
        assert_eq!(RouteKind::of(&Method::GET, "/"), None);
        assert_eq!(RouteKind::of(&Method::GET, "/metrics"), None);
    }

    #[test]
    fn a_stream_gives_its_first_token_and_its_rate() {
        let t0 = Instant::now();
        let mut tap = SseTap::default();
        // The role alone carries no text.
        tap.feed(&sse(&[r#"{"choices":[{"delta":{"role":"assistant"}}]}"#]), t0);
        assert_eq!(tap.first, None);
        tap.feed(&sse(&[r#"{"choices":[{"delta":{"reasoning_content":"Hm"}}]}"#]), t0 + Duration::from_millis(200));
        for i in 1..=10u64 {
            tap.feed(&sse(&[r#"{"choices":[{"delta":{"content":"a"}}]}"#]), t0 + Duration::from_millis(200 + 100 * i));
        }
        tap.feed(&sse(&["[DONE]"]), t0 + Duration::from_millis(1300));
        assert_eq!(tap.first, Some(t0 + Duration::from_millis(200)));
        assert_eq!(tap.chunks, 11);
        // 10 tokens after the first, over 1 second.
        let rate = tap.tokens_per_second().unwrap();
        assert!((rate - 10.0).abs() < 1e-9, "{rate}");
    }

    #[test]
    fn vllms_reasoning_counts_as_text() {
        let t0 = Instant::now();
        let mut tap = SseTap::default();
        tap.feed(&sse(&[r#"{"choices":[{"delta":{"reasoning":"Hm"}}]}"#]), t0);
        tap.feed(&sse(&[r#"{"choices":[{"delta":{"reasoning":"m"}}]}"#]), t0 + Duration::from_millis(100));
        assert_eq!((tap.first, tap.chunks), (Some(t0), 2));
        assert_eq!(tap.tokens_per_second(), Some(10.0));
    }

    #[test]
    fn usage_counts_the_tokens_when_the_reply_has_it() {
        let t0 = Instant::now();
        let mut tap = SseTap::default();
        tap.feed(&sse(&[r#"{"choices":[{"delta":{"content":"ab"}}]}"#]), t0);
        tap.feed(&sse(&[r#"{"choices":[{"delta":{"content":"cd"}}]}"#]), t0 + Duration::from_secs(1));
        tap.feed(
            &sse(&[r#"{"choices":[],"usage":{"completion_tokens":21,"prompt_tokens":5}}"#]),
            t0 + Duration::from_secs(1),
        );
        assert_eq!(tap.tokens_per_second(), Some(20.0));
    }

    #[test]
    fn chunks_split_anywhere_are_read_whole() {
        let t0 = Instant::now();
        let bytes = sse(&[
            r#"{"choices":[{"text":"x"}]}"#,
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0}]}}]}"#,
            r#"{"choices":[{"delta":{"content":""}}]}"#,
        ]);
        for split in 1..bytes.len() {
            let mut tap = SseTap::default();
            tap.feed(&bytes[..split], t0);
            tap.feed(&bytes[split..], t0);
            assert_eq!(tap.chunks, 2, "split at {split}");
        }
    }

    #[test]
    fn a_line_past_the_limit_is_skipped_and_the_next_read() {
        let t0 = Instant::now();
        let mut tap = SseTap::default();
        tap.feed(b"data: ", t0);
        tap.feed(&vec![b'x'; MAX_LINE + 10], t0);
        tap.feed(b"\n", t0);
        tap.feed(&sse(&[r#"{"choices":[{"delta":{"content":"a"}}]}"#]), t0);
        assert_eq!(tap.chunks, 1);
    }

    #[test]
    fn histograms_count_by_bucket_and_text_sums_them() {
        let mut h = Histogram::new(&[1.0, 2.0]);
        for v in [0.5, 1.0, 1.5, 7.0, f64::NAN, -1.0] {
            h.add(v);
        }
        assert_eq!((h.counts.clone(), h.count), (vec![2, 1], 4));
        let mut all = BTreeMap::new();
        all.insert((RouteKind::Chat, "m".to_string()), h);
        let mut t = Text::default();
        t.histograms("x_seconds", "X.", &all);
        let want = "# HELP x_seconds X.\n# TYPE x_seconds histogram\n\
            x_seconds_bucket{route=\"chat\",model=\"m\",le=\"1\"} 2\n\
            x_seconds_bucket{route=\"chat\",model=\"m\",le=\"2\"} 3\n\
            x_seconds_bucket{route=\"chat\",model=\"m\",le=\"+Inf\"} 4\n\
            x_seconds_sum{route=\"chat\",model=\"m\"} 10\n\
            x_seconds_count{route=\"chat\",model=\"m\"} 4\n";
        assert_eq!(t.0, want);
    }

    #[test]
    fn label_values_are_escaped() {
        let mut t = Text::default();
        t.sample("x", &[("model", "a\"b\\c\nd")], 0.25);
        assert_eq!(t.0, "x{model=\"a\\\"b\\\\c\\nd\"} 0.25\n");
    }

    #[test]
    fn only_codes_the_service_writes_become_labels() {
        assert!(is_code("no_provider"));
        assert!(is_code("out_of_memory"));
        assert!(!is_code(""));
        assert!(!is_code("Bearer 6529ai_x"));
        assert!(!is_code("a/b"));
    }

    #[tokio::test]
    async fn nothing_is_counted_while_metrics_are_off() {
        let m = Metrics::new();
        let tag = Tag::new(&m, Some(RouteKind::Chat));
        tag.model("m");
        let r = m.observe(tag, Instant::now(), crate::reply::json(StatusCode::OK, &serde_json::json!({})));
        drop(r);
        let c = lock(&m.counts);
        assert!(c.requests.is_empty() && c.in_flight.is_empty() && c.duration.is_empty());
    }

    #[tokio::test]
    async fn a_streamed_reply_is_counted_when_it_ends() {
        let m = Metrics::new();
        m.set_settings(MetricsSettings { enabled: true, without_key: false });
        let tag = Tag::new(&m, Some(RouteKind::Chat));
        tag.model("qwen3-0.6b");
        assert_eq!(lock(&m.counts).in_flight.get(&(RouteKind::Chat, "qwen3-0.6b".into())), Some(&1));
        let body = sse(&[
            r#"{"choices":[{"delta":{"content":"a"}}]}"#,
            r#"{"choices":[{"delta":{"content":"b"}}]}"#,
            "[DONE]",
        ]);
        let r = crate::reply::with_type(StatusCode::OK, "text/event-stream", body);
        let r = m.observe(tag, Instant::now(), r);
        let got = r.into_body().collect().await.unwrap().to_bytes();
        assert!(got.starts_with(b"data: "), "the body passes unchanged");
        let c = lock(&m.counts);
        let key = (RouteKind::Chat, "qwen3-0.6b".to_string());
        assert_eq!(c.requests.get(&(RouteKind::Chat, "qwen3-0.6b".into(), 200)), Some(&1));
        assert_eq!(c.in_flight.get(&key), Some(&0));
        assert_eq!(c.duration[&key].count, 1);
        assert_eq!(c.ttft[&key].count, 1);
        assert!(c.errors.is_empty());
    }

    #[tokio::test]
    async fn an_error_is_counted_by_its_code() {
        let m = Metrics::new();
        m.set_settings(MetricsSettings { enabled: true, without_key: false });
        let tag = Tag::new(&m, Some(RouteKind::Images));
        tag.model("sdxl-base-1.0");
        let r = error(StatusCode::SERVICE_UNAVAILABLE, "out_of_memory", "the GPU ran out of memory");
        drop(m.observe(tag, Instant::now(), r));
        // A request whose model the route didn't name has an empty model.
        let tag = Tag::new(&m, Some(RouteKind::Chat));
        drop(m.observe(tag, Instant::now(), crate::reply::with_type(StatusCode::BAD_GATEWAY, "text/plain", "x")));
        let c = lock(&m.counts);
        assert_eq!(c.errors.get(&(RouteKind::Images, "sdxl-base-1.0".into(), "out_of_memory".into())), Some(&1));
        assert_eq!(c.errors.get(&(RouteKind::Chat, String::new(), "502".into())), Some(&1));
    }
}
