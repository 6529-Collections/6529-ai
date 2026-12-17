//! The requester's side: routing a request to the listed providers, with
//! the failover of the specification's section 4.4, and keeping
//! connections warm to the providers of the models this computer uses.
//!
//! Failover, for one request:
//! - a provider that doesn't answer `open` within 3 s, or sends no first
//!   token within twice its offer's `ttftP95Ms`, at least 8 s and at most
//!   120 s, is cancelled, and the next provider gets the request. The start
//!   of a whole reply, such as an image, may take twice `ttftP95Ms`, at
//!   least 60 s and at most 10 minutes. No figure in an offer makes a
//!   requester wait longer than that;
//! - a stream that stops for 5 s, or breaks, is cancelled, and the next
//!   provider gets the request with the reply so far as the start of the
//!   assistant's message, or of a completion's prompt, so it goes on from
//!   there. A reply that holds a tool call, or a completion whose prompt
//!   isn't one string, can't go on that way, and the request ends there;
//! - a whole reply that breaks off, or whose receipt doesn't check, is
//!   thrown away, and the next provider starts it again: none of it has
//!   reached the caller;
//! - a streamed reply whose receipt doesn't check ends with the reply as it
//!   came, marked as unverified, and its receipt left out;
//! - a streamed reply that passes [`MAX_STREAMED_BYTES`],
//!   [`MAX_STREAMED_FRAMES`] or [`MAX_TOOL_DELTAS`] is cancelled, and the
//!   request ends there. The caller takes the reply's pieces from a channel
//!   of 64, and the provider's stream is read only as fast as the caller
//!   takes them;
//! - a refusal, or an engine's reply other than HTTP 2xx, sends the request
//!   to the next provider. When no provider serves it, the last engine
//!   reply goes back as it came;
//! - at most 3 providers are tried, and none once 30 s have passed since
//!   the request began. A stream that is running when the 30 s pass runs
//!   on to its end;
//! - over Tor, failover moves only among providers with a connection up:
//!   a provider reached through its onion service with none is tried only
//!   first.

use std::sync::Arc;
use std::time::{Duration, Instant};

use ai_keys::{Address, B32};
use futures::io::{AsyncReadExt as _, AsyncWriteExt as _};
use libp2p::PeerId;
use serde_json::Value;
use tokio::sync::mpsc;

use crate::book::{Candidate, ModelGroup};
use crate::call::{
    read_data, reply_commit, typed_reply_bytes, whole_hashes, write_data, Call, FileMeta, Route, MAX_REPLY_BYTES,
    MAX_STREAMED_BYTES, MAX_STREAMED_FRAMES, MAX_TOOL_DELTAS, MAX_UPLOAD_BYTES,
};
use crate::frames::{
    input_commit, Frame, Open, Receipt, RefuseCode, RequesterProof, Usage, MAX_OPEN_BYTES, MAX_PROVIDER_FRAME,
    MAX_REQUEST_BYTES, VERSION, VERSION_2, VERSION_3,
};
use crate::host::{lock, now_ms, Counters, Inner, ProviderStats};
use crate::network::{INFER2_PROTOCOL, INFER3_PROTOCOL, INFER_PROTOCOL};
use crate::receipts::{check, check_no_money, money_of, Expect, Part, RECEIPT_WAIT, TEMPLATE_TOKENS};
use crate::signed::{hex32, parse32, random32, Signed};
use crate::tabs::TabUse;
use crate::wire::{read_frame, write_frame, WireError};
use ai_receipts::held::HeldPq;
use ai_receipts::pq::{Binding, PqWire};
use ai_receipts::typed::SignedReceipt;

/// The most time a transcription's upload to one provider may take.
const UPLOAD_WAIT: Duration = Duration::from_secs(120);

/// A provider that refuses a chain channel's opening voucher as dated past
/// its view of the chain's time ([`ai_pay::tab::DATED_AHEAD`]) gets the
/// request once more, after the chain's time here has passed the voucher's
/// date and at least the shorter wait, so a provider whose view lags can
/// catch up. Past the longer wait, or the request's budget, it doesn't.
const EARLY_RETRY_MIN: Duration = Duration::from_secs(5);
const EARLY_RETRY_MAX: Duration = Duration::from_secs(20);

/// What a routed request sends back, in order: `Provider` before each
/// provider's reply; then `Delta`s on a streamed route, or one `Body`;
/// then one `Done`. Or `Failed`, which ends it.
#[derive(Clone, Debug)]
pub enum ChatEvent {
    /// A provider accepted the request. `continued` is true when it goes on
    /// from where another provider stopped.
    Provider { peer: PeerId, account: Address, key: [u8; 32], continued: bool },
    /// A piece of a streamed reply. `tools` holds tool-call deltas as the
    /// provider's engine streamed them.
    Delta { text: String, reasoning: String, tools: Vec<Value> },
    /// A whole reply: the reply of a route that doesn't stream, or, on any
    /// route, the last engine reply other than HTTP 2xx when no provider
    /// served the request.
    Body { status: u16, content_type: String, body: Vec<u8> },
    Done {
        usage: Usage,
        finish: String,
        /// The receipts that check, one for each provider that served.
        receipts: Vec<Signed<Receipt>>,
        /// Why the last provider's receipt doesn't check, when it doesn't:
        /// its streamed reply came, and nothing proves what it signed for,
        /// so its receipt is left out of `receipts`.
        unverified: Option<String>,
        /// What came of each serving provider's typed receipt, in the order
        /// they served: the last one is the reply's end.
        typed: Vec<Typed>,
    },
    /// No provider served the request. `code` is `no_provider` or
    /// `provider_refused`.
    Failed { code: &'static str, message: String },
}

/// What came of one provider's typed receipt
/// ([`crate::receipts`]).
#[derive(Clone, Debug)]
pub enum Typed {
    /// It checked, and this computer keeps it.
    Kept(Box<SignedReceipt>),
    /// The provider sent none: it speaks `/6529/ai/1/infer` only, as
    /// 0.1.0-rc.9.1 does. Why, in words.
    Without(String),
    /// One came and didn't check, or none came in time: why.
    Unchecked(String),
}

/// Choices a request makes about routing.
#[derive(Clone, Debug, Default)]
pub struct ChatOptions {
    /// Try this provider first.
    pub pin: Option<PeerId>,
    /// Pay only on the chain channels this payer opened, an address word.
    /// None pays on the channels of any payer but those the channels'
    /// source keeps apart, such as a champion's.
    pub payer: Option<B32>,
}

/// Why a request couldn't be routed at all.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RouteError {
    /// No model by that name or ID on the network, for that route.
    NotFound(String),
    /// The model is there, but no provider offers it now.
    NoProvider(String),
    /// The request is not a JSON object, or lacks the file its route needs.
    BadRequest(String),
    /// The request or its file is over the network's limit.
    TooLarge(String),
}

impl std::fmt::Display for RouteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RouteError::NotFound(m)
            | RouteError::NoProvider(m)
            | RouteError::BadRequest(m)
            | RouteError::TooLarge(m) => f.write_str(m),
        }
    }
}

/// Routes `call` for the model `asked`, as [`crate::Net::send`] says.
pub(crate) fn send(
    inner: &Arc<Inner>,
    asked: &str,
    mut call: Call,
    opts: ChatOptions,
) -> Result<(ModelGroup, mpsc::Receiver<ChatEvent>), RouteError> {
    if !call.request.is_object() {
        return Err(RouteError::BadRequest("the request must be a JSON object".into()));
    }
    match (&call.upload, call.route) {
        (None, Route::Transcriptions) => {
            return Err(RouteError::BadRequest("a transcription needs its audio file".into()));
        }
        (Some(_), r) if r != Route::Transcriptions => {
            return Err(RouteError::BadRequest(format!("{r} sends no file")));
        }
        (Some(u), _) if u.bytes.is_empty() || u.bytes.len() > MAX_UPLOAD_BYTES => {
            return Err(RouteError::TooLarge(format!(
                "the network takes an audio file of 1 to {MAX_UPLOAD_BYTES} bytes, and this one has {}",
                u.bytes.len()
            )));
        }
        _ => {}
    }
    // The request names its file, so the receipt's input commitment covers
    // the audio's SHA-256.
    if let Some(u) = &call.upload {
        let meta = serde_json::to_value(FileMeta::of(u)).unwrap_or_default();
        if let Some(obj) = call.request.as_object_mut() {
            obj.insert("file".into(), meta);
        }
    }
    let size = serde_json::to_vec(&call.request).map(|b| b.len()).unwrap_or(usize::MAX);
    if size > MAX_REQUEST_BYTES {
        return Err(RouteError::TooLarge(format!(
            "a request to the network is at most {MAX_REQUEST_BYTES} bytes as JSON, and this one is {size}"
        )));
    }
    let now = now_ms();
    let route = call.route;
    let (group, candidates) = {
        let book = lock(&inner.book);
        let group = book
            .resolve(asked, Some(route.modality()), now, Some(&inner.local_peer))
            .ok_or_else(|| RouteError::NotFound(format!("no provider on the network offers {asked} for {route}")))?;
        let c = book.candidates(&group.model_id, now, Some(&inner.local_peer));
        (group, c)
    };
    if candidates.is_empty() {
        return Err(RouteError::NoProvider(format!("no provider offers {} now", group.id)));
    }
    lock(&inner.used).insert(group.model_id, Instant::now());
    Counters::add(&inner.counters.sent);
    let ranked = rank(inner, candidates, opts.pin.as_ref());
    let (tx, rx) = mpsc::channel(64);
    let inner = inner.clone();
    let model_id = group.model_id;
    let payer = opts.payer;
    tokio::spawn(async move { run(inner, model_id, ranked, Arc::new(call), payer, tx).await });
    Ok((group, rx))
}

/// Providers in the order to try them: the pinned one, then those with a
/// connection up, then fewer recent failures, then the faster first token.
pub(crate) fn rank(inner: &Inner, mut c: Vec<Candidate>, pin: Option<&PeerId>) -> Vec<Candidate> {
    let stats = lock(&inner.stats);
    let peers = lock(&inner.peers);
    let key = |x: &Candidate| {
        let s = stats.get(&x.peer).cloned().unwrap_or_default();
        let recent = s.last_failure.is_some_and(|t| t.elapsed() < Duration::from_secs(600));
        let connected = peers.get(&x.peer).is_some_and(|p| p.connections > 0);
        let ttft = s.ttft_ms.unwrap_or_else(|| stated_ttft_ms(&inner.timing, x.offer.ttft_p95_ms));
        (pin != Some(&x.peer), if recent { s.failures } else { 0 }, !connected, ttft)
    };
    c.sort_by_cached_key(|x| key(x));
    c
}

/// A whole reply and its receipts.
struct Whole {
    status: u16,
    content_type: String,
    body: Vec<u8>,
    usage: Usage,
    finish: String,
    receipt: Signed<Receipt>,
    typed: Typed,
}

impl Whole {
    fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }
}

enum Outcome {
    /// A streamed reply ran to its end, with its receipt, or why the
    /// receipt doesn't check.
    Done {
        usage: Usage,
        finish: String,
        receipt: Result<Box<Signed<Receipt>>, String>,
        typed: Typed,
    },
    /// A whole reply came, with a receipt that checks.
    Whole(Box<Whole>),
    Refused(RefuseCode, String),
    /// The provider refused a chain channel's opening voucher as dated
    /// past its view of the chain's time: the voucher's date, the reason,
    /// and the request as sent, for the one retry.
    Early {
        issued_at: u64,
        why: String,
        request: Value,
    },
    Failed(String),
    /// The streamed reply passed a bound on what this computer holds of it:
    /// the request ends.
    TooLarge(String),
}

/// The streamed reply so far, which the next provider continues: the one
/// copy this computer keeps of it.
#[derive(Default)]
struct Reply {
    text: String,
    reasoning: String,
    tools: Vec<Value>,
    /// What it holds, as [`MAX_STREAMED_BYTES`] counts it, and the frames
    /// it came in.
    bytes: usize,
    frames: usize,
}

impl Reply {
    fn started(&self) -> bool {
        !self.text.is_empty() || !self.reasoning.is_empty() || !self.tools.is_empty()
    }

    /// Adds one `tokens` frame's pieces, or says which bound they would
    /// pass, before taking any of them.
    fn take(&mut self, text: &str, reasoning: &str, tools: &[Value]) -> Result<(), String> {
        let tool_bytes = tools.iter().fold(0usize, |n, t| n.saturating_add(json_len(t)));
        let bytes = self.bytes.saturating_add(text.len()).saturating_add(reasoning.len()).saturating_add(tool_bytes);
        if self.frames >= MAX_STREAMED_FRAMES {
            return Err(format!("a streamed reply of over {MAX_STREAMED_FRAMES} frames"));
        }
        if bytes > MAX_STREAMED_BYTES {
            return Err(format!("a streamed reply of over {MAX_STREAMED_BYTES} bytes"));
        }
        if self.tools.len().saturating_add(tools.len()) > MAX_TOOL_DELTAS {
            return Err(format!("a streamed reply of over {MAX_TOOL_DELTAS} tool-call deltas"));
        }
        self.frames += 1;
        self.bytes = bytes;
        self.text.push_str(text);
        self.reasoning.push_str(reasoning);
        self.tools.extend_from_slice(tools);
        Ok(())
    }
}

/// The length of `v` as JSON.
fn json_len(v: &Value) -> usize {
    struct Count(usize);
    impl std::io::Write for Count {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0 += b.len();
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut c = Count(0);
    let _ = serde_json::to_writer(&mut c, v);
    c.0
}

/// The request for the next provider: the caller's, or, once part of a
/// streamed reply has reached the caller, one that goes on from it. None
/// when no request can: a tool call can't be continued, and a completion's
/// prompt can be only when it is one string.
fn next_request(route: Route, request: &Value, reply: &Reply) -> Option<Value> {
    if !reply.started() || !route.streams() {
        return Some(request.clone());
    }
    if !reply.tools.is_empty() {
        return None;
    }
    if reply.text.is_empty() {
        // Reasoning text only: the next provider starts the reply again.
        return Some(request.clone());
    }
    match route {
        Route::Completions => {
            let prompt = request.get("prompt").and_then(Value::as_str)?;
            let mut r = request.clone();
            r["prompt"] = Value::String(format!("{prompt}{}", reply.text));
            Some(r)
        }
        _ => Some(with_prefix(request, &reply.text)),
    }
}

async fn run(
    inner: Arc<Inner>,
    model_id: B32,
    ranked: Vec<Candidate>,
    call: Arc<Call>,
    payer: Option<B32>,
    tx: mpsc::Sender<ChatEvent>,
) {
    let begun = Instant::now();
    let t = inner.timing.clone();
    let mut reply = Reply::default();
    let mut receipts = Vec::new();
    let mut typed = Vec::new();
    let mut refusals: Vec<String> = Vec::new();
    let mut failures: Vec<String> = Vec::new();
    // The last engine reply other than HTTP 2xx, which the caller gets when
    // no provider serves the request.
    let mut answer: Option<Box<Whole>> = None;
    let mut stuck = false;
    let mut tried = 0usize;
    // At most one provider gets the request a second time.
    let mut retried_early = false;
    let count = ranked.len();
    for (i, cand) in ranked.into_iter().enumerate() {
        if tried >= t.max_providers || begun.elapsed() >= t.budget {
            break;
        }
        // A new onion connection takes 5 s or more, so failover moves only
        // among providers with a connection up. The first provider tried
        // is dialed when it has none.
        if tried > 0 && !inner.connected(&cand.peer) && inner.over_tor(&cand.peer) {
            continue;
        }
        let Some(req) = next_request(call.route, &call.request, &reply) else {
            stuck = true;
            break;
        };
        tried += 1;
        let after = Next { more: i + 1 < count && tried < t.max_providers, begun };
        if tried > 1 {
            Counters::add(&inner.counters.failovers);
        }
        let continued = reply.started();
        let mut outcome =
            attempt(&inner, &cand, &model_id, &call, payer.as_ref(), req, continued, after, &mut reply, &tx).await;
        if let Outcome::Early { issued_at, why, request } = outcome {
            outcome = if !retried_early && wait_past(&inner, issued_at, begun, &tx).await {
                retried_early = true;
                log::info!(
                    "network: {} refused the opening voucher as dated too late: {why}; sending the request once more",
                    cand.peer
                );
                let again = attempt(
                    &inner,
                    &cand,
                    &model_id,
                    &call,
                    payer.as_ref(),
                    request,
                    continued,
                    after,
                    &mut reply,
                    &tx,
                );
                match again.await {
                    Outcome::Early { why, .. } => Outcome::Refused(RefuseCode::Payment, why),
                    o => o,
                }
            } else {
                Outcome::Refused(RefuseCode::Payment, why)
            };
        }
        let failed = |why: &str| {
            let mut s = lock(&inner.stats);
            let st: &mut ProviderStats = s.entry(cand.peer).or_default();
            st.failures += 1;
            st.last_failure = Some(Instant::now());
            log::info!("network: {} failed: {why}", cand.peer);
        };
        match outcome {
            Outcome::Done { usage, finish, receipt, typed: t } => {
                // The reply has reached the caller already. A receipt that
                // doesn't check counts as the provider's failure, not as
                // work it served, and the caller hears why.
                let unverified = match receipt {
                    Ok(r) => {
                        receipts.push(*r);
                        served(&inner, &cand.peer);
                        None
                    }
                    Err(why) => {
                        failed(&why);
                        Some(format!("{}: {why}", short_peer(&cand.peer)))
                    }
                };
                typed.push(t);
                let _ = tx.send(ChatEvent::Done { usage, finish, receipts, unverified, typed }).await;
                return;
            }
            Outcome::Whole(w) if w.ok() => {
                served(&inner, &cand.peer);
                let Whole { status, content_type, body, usage, finish, receipt, typed: t } = *w;
                receipts.push(receipt);
                typed.push(t);
                let _ = tx.send(ChatEvent::Body { status, content_type, body }).await;
                let _ = tx.send(ChatEvent::Done { usage, finish, receipts, unverified: None, typed }).await;
                return;
            }
            Outcome::TooLarge(why) => {
                failed(&why);
                Counters::add(&inner.counters.send_failed);
                let message = format!("{} sent {why}, so the request ends there", short_peer(&cand.peer));
                let _ = tx.send(ChatEvent::Failed { code: "no_provider", message }).await;
                return;
            }
            Outcome::Whole(w) => {
                let why = format!("{}'s engine answered HTTP {}", short_peer(&cand.peer), w.status);
                if w.status >= 500 {
                    failed(&why);
                } else {
                    log::info!("network: {why}");
                }
                refusals.push(why);
                receipts.push(w.receipt.clone());
                typed.push(w.typed.clone());
                answer = Some(w);
            }
            Outcome::Refused(code, why) => {
                log::info!("network: {} refused: {}: {why}", cand.peer, code.as_str());
                refusals.push(format!("{} refused ({}): {why}", short_peer(&cand.peer), code.as_str()));
            }
            // Turned into a refusal above, once tried again or not.
            Outcome::Early { why, .. } => {
                refusals.push(format!("{} refused ({}): {why}", short_peer(&cand.peer), RefuseCode::Payment.as_str()));
            }
            Outcome::Failed(why) => {
                failed(&why);
                failures.push(format!("{}: {why}", short_peer(&cand.peer)));
            }
        }
        if tx.is_closed() {
            return;
        }
    }
    if let Some(w) = answer {
        let Whole { status, content_type, body, usage, finish, .. } = *w;
        let _ = tx.send(ChatEvent::Body { status, content_type, body }).await;
        let _ = tx.send(ChatEvent::Done { usage, finish, receipts, unverified: None, typed }).await;
        return;
    }
    Counters::add(&inner.counters.send_failed);
    let (code, message) = if stuck {
        let why = if reply.tools.is_empty() { "a completion whose prompt is not one string" } else { "a tool call" };
        let m =
            format!("the reply stopped partway, and no other provider can go on from {why}: {}", failures.join("; "));
        ("no_provider", m)
    } else if failures.is_empty() && !refusals.is_empty() {
        ("provider_refused", format!("every provider tried refused: {}", refusals.join("; ")))
    } else {
        let mut m = format!("no provider answered within {tried} tries and {} s", t.budget.as_secs());
        let all: Vec<String> = failures.into_iter().chain(refusals).collect();
        if !all.is_empty() {
            m.push_str(": ");
            m.push_str(&all.join("; "));
        }
        ("no_provider", m)
    };
    let message: String = message.chars().take(2000).collect();
    let _ = tx.send(ChatEvent::Failed { code, message }).await;
}

fn served(inner: &Inner, peer: &PeerId) {
    let mut s = lock(&inner.stats);
    let st = s.entry(*peer).or_default();
    st.served += 1;
    st.failures = 0;
}

fn short_peer(p: &PeerId) -> String {
    let s = p.to_string();
    format!("provider {}", &s[s.len().saturating_sub(8)..])
}

/// The request with the reply so far as the last, unfinished assistant
/// message. Engines that continue such a message, as llama.cpp's server
/// does with most chat templates, go on from it.
fn with_prefix(request: &Value, so_far: &str) -> Value {
    let mut r = request.clone();
    if let Some(msgs) = r.get_mut("messages").and_then(Value::as_array_mut) {
        msgs.push(serde_json::json!({"role": "assistant", "content": so_far}));
    }
    r
}

async fn read_with(rd: &mut (impl futures::io::AsyncRead + Unpin), limit: Duration) -> Result<Frame, String> {
    match tokio::time::timeout(limit, read_frame::<_, Frame>(rd, MAX_PROVIDER_FRAME)).await {
        Ok(Ok(f)) => Ok(f),
        Ok(Err(WireError::Closed)) => Err("the provider closed the stream".into()),
        Ok(Err(e)) => Err(format!("the stream broke: {e}")),
        Err(_) => Err(format!("nothing for {} s", limit.as_secs_f32())),
    }
}

/// Waits until the chain's time, as this computer's channels give it, has
/// passed `issued_at`, and at least [`EARLY_RETRY_MIN`]. False, at once or
/// after the wait, when that would take past [`EARLY_RETRY_MAX`] or the
/// request's budget, or when the caller has gone.
async fn wait_past(inner: &Inner, issued_at: u64, begun: Instant, tx: &mpsc::Sender<ChatEvent>) -> bool {
    let Some(channels) = inner.receipts.payer.channels() else { return false };
    let most = EARLY_RETRY_MAX.min(inner.timing.budget.saturating_sub(begun.elapsed()));
    if most < EARLY_RETRY_MIN {
        return false;
    }
    let start = Instant::now();
    loop {
        let waited = start.elapsed();
        if waited >= EARLY_RETRY_MIN && channels.chain_now_ms() > issued_at {
            return true;
        }
        if waited >= most || tx.is_closed() {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(250).min(most - waited)).await;
    }
}

/// Whether a provider is left to try after this one.
#[derive(Clone, Copy)]
struct Next {
    /// Another candidate remains, within the most providers to try.
    more: bool,
    /// When the request began, for the budget.
    begun: Instant,
}

impl Next {
    /// No provider is left to move on to: none remains, or the budget is
    /// spent. Then cancelling a slow stream would only end the request.
    fn none(&self, t: &crate::host::Timing) -> bool {
        !self.more || self.begun.elapsed() >= t.budget
    }
}

/// How long a provider gets for its first token, or for the start of a
/// whole reply, while another provider is left to try: twice its offer's
/// `ttftP95Ms`, at least the floor, and at most what the lone-provider
/// wait allows, 120 s for a first token and 10 minutes for a whole reply.
/// A figure the offer states beyond that counts as that.
pub(crate) fn first_wait(t: &crate::host::Timing, route: Route, ttft_p95_ms: u32) -> Duration {
    let (floor, cap) =
        if route.streams() { (t.first_token_floor, t.last_first_token) } else { (t.body_floor, t.last_body) };
    (Duration::from_millis(u64::from(ttft_p95_ms)) * 2).max(floor).min(cap.max(floor))
}

/// A provider's stated time to the first token, as ranking reads it: at
/// most half the lone-provider wait for a first token, the most the wait
/// for it can grow by the figure.
fn stated_ttft_ms(t: &crate::host::Timing, ttft_p95_ms: u32) -> u64 {
    u64::from(ttft_p95_ms).min(t.last_first_token.as_millis() as u64 / 2)
}

/// Keeps this computer's measure of a provider's time to the first token,
/// or to the start of a whole reply.
fn note_first(inner: &Inner, peer: &PeerId, since: Instant) {
    let ms = since.elapsed().as_millis() as u64;
    let mut s = lock(&inner.stats);
    let st = s.entry(*peer).or_default();
    st.ttft_ms = Some(st.ttft_ms.map_or(ms, |old| (old * 3 + ms) / 4));
}

#[allow(clippy::too_many_arguments)]
async fn attempt(
    inner: &Arc<Inner>,
    cand: &Candidate,
    model_id: &B32,
    call: &Call,
    payer: Option<&B32>,
    mut request: Value,
    continued: bool,
    next: Next,
    reply: &mut Reply,
    tx: &mpsc::Sender<ChatEvent>,
) -> Outcome {
    let t = &inner.timing;
    let route = call.route;
    if !inner.connected(&cand.peer) {
        inner.dial_peer(&cand.peer);
    }
    if !inner.wait_connected(&cand.peer, t.connect).await {
        return Outcome::Failed(format!("no connection within {} s", t.connect.as_secs()));
    }
    // A provider whose identify lists /6529/ai/2/infer gets vouchers and
    // signs a typed receipt; any other gets the stream 0.1.0-rc.9.1 takes.
    let v2 = inner.speaks_v2(&cand.peer);
    // One whose identify lists /6529/ai/3/infer also signs each typed
    // receipt with its serving key's ML-DSA key.
    let v3 = inner.speaks_v3(&cand.peer) && !inner.v2_only.load(std::sync::atomic::Ordering::Relaxed);
    let protocol = if v3 {
        INFER3_PROTOCOL
    } else if v2 {
        INFER2_PROTOCOL
    } else {
        INFER_PROTOCOL
    };
    let session = || lock(&inner.peers).get(&cand.peer).map(|p| p.free_tabs.clone());
    let before = session();
    let stream = match tokio::time::timeout(t.connect, inner.control().open_stream(cand.peer, protocol)).await {
        Ok(Ok(s)) => s,
        Ok(Err(e)) => return Outcome::Failed(format!("no stream: {e}")),
        Err(_) => return Outcome::Failed("no stream in time".into()),
    };
    let (mut rd, mut wr) = stream.split();
    let (Ok(request_id), Ok(salt_in), Ok(salt_out)) = (random32(), random32(), random32()) else {
        return Outcome::Failed("this computer has no randomness".into());
    };
    if let Some(obj) = request.as_object_mut() {
        obj.insert("model".into(), Value::String(cand.offer.model.clone()));
        obj.remove("x6529");
    }
    let requester = if cand.offer.require_account && inner.prove_account {
        let identity = lock(&inner.identity).clone();
        identity.map(|(key, grant)| {
            RequesterProof::sign(&inner.net, &key, &grant, &request_id, &cand.peer, &inner.local_peer)
        })
    } else {
        None
    };
    // The most input tokens the request can come to: no token is shorter
    // than a byte.
    let n_in_bound = serde_json::to_vec(&request).map_or(0, |b| b.len() as u64)
        + call.upload.as_ref().map_or(0, |u| u.bytes.len() as u64)
        + TEMPLATE_TOKENS;
    let opened_ms = now_ms();
    let provider_word = ai_receipts::typed::address_word(&cand.account);
    let prices = cand.offer.prices().unwrap_or_default();
    let mut tab: Option<TabUse<'_>> = if v2 {
        // If the peer reconnected while opening the stream, neither
        // session can safely reuse this stream's free tab.
        let link = before.filter(|a| session().is_some_and(|b| Arc::ptr_eq(a, &b))).unwrap_or_default();
        inner.receipts.payer.use_connected(cand.key, provider_word, prices, payer, link)
    } else {
        None
    };
    let voucher = tab.as_mut().and_then(|u| u.tab()).and_then(|t| t.open(n_in_bound, opened_ms).ok());
    if voucher.is_none() {
        tab = None;
    }
    // The date of an opening voucher on a chain channel, which a provider
    // may refuse as too late for its view of the chain's time.
    let chain_dated =
        tab.as_mut().and_then(|u| u.tab()).filter(|t| t.on_chain()).and(voucher.as_ref()).map(|v| v.issued_at);
    let open = Open {
        version: if v3 {
            VERSION_3
        } else if v2 {
            VERSION_2
        } else {
            VERSION
        },
        request_id: hex32(&request_id),
        model_id: hex32(model_id),
        route,
        request: request.clone(),
        salt_in: hex32(&salt_in),
        salt_out: hex32(&salt_out),
        requester,
        voucher,
        pq_key: v3.then(|| inner.receipts.held.binding(&cand.key).map(|b| hex32(&b.id()))).flatten(),
    };
    if let Err(e) = write_frame(&mut wr, &Frame::Open(Box::new(open)), MAX_OPEN_BYTES).await {
        return Outcome::Failed(format!("sending the request: {e}"));
    }
    let cancel = |mut wr: futures::io::WriteHalf<libp2p::Stream>, why: String| async move {
        let _ = write_frame(&mut wr, &Frame::Cancel { reason: why }, 4096).await;
        let _ = wr.close().await;
    };
    // With no provider left to move on to, giving up would only end the
    // request, so a slow answer gets the lone provider's wait for a first
    // token. Over a slow Tor circuit one round trip can outlast `accept`.
    let accept = if next.none(t) { t.accept.max(t.last_first_token) } else { t.accept };
    match read_with(&mut rd, accept).await {
        Ok(Frame::Accepted { key, .. }) => {
            if parse32(&key).ok() != Some(cand.key) {
                cancel(wr, "served by a key other than the offer's".into()).await;
                return Outcome::Failed(format!("accepted with key {key}, not the offer's"));
            }
        }
        Ok(Frame::Refused { code, reason }) => {
            return match chain_dated {
                Some(issued_at) if code == RefuseCode::Payment && reason.contains(ai_pay::tab::DATED_AHEAD) => {
                    Outcome::Early { issued_at, why: reason, request }
                }
                _ => Outcome::Refused(code, reason),
            };
        }
        Ok(Frame::Cancel { reason }) => return Outcome::Failed(reason),
        Ok(_) => {
            cancel(wr, "expected accepted or refused".into()).await;
            return Outcome::Failed("an answer out of order".into());
        }
        Err(e) => {
            cancel(wr, "no answer in time".into()).await;
            return Outcome::Failed(format!("no answer to open: {e}"));
        }
    }
    let _ = tx.send(ChatEvent::Provider { peer: cand.peer, account: cand.account, key: cand.key, continued }).await;
    if let Some(u) = &call.upload {
        match tokio::time::timeout(UPLOAD_WAIT, write_data(&mut wr, &u.bytes)).await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => return Outcome::Failed(format!("sending the audio: {e}")),
            Err(_) => {
                cancel(wr, "the upload took too long".into()).await;
                return Outcome::Failed(format!("sending the audio took over {} s", UPLOAD_WAIT.as_secs()));
            }
        }
    }
    // The clock for the first token starts once the provider has the whole
    // request.
    let opened = Instant::now();
    let first_limit = first_wait(t, route, cand.offer.ttft_p95_ms);
    let last_floor = if route.streams() { t.last_first_token } else { t.last_body };
    let mut got = 0u64;
    // Where this provider's part of the reply starts, for its receipt.
    let mine = (reply.text.len(), reply.reasoning.len(), reply.tools.len());
    loop {
        // With no provider left to move on to, a slow provider gets longer
        // before the request gives up on it.
        let limit = match (got == 0, next.none(t)) {
            (true, false) => first_limit.saturating_sub(opened.elapsed()),
            (true, true) => first_limit.max(last_floor).saturating_sub(opened.elapsed()),
            (false, false) => t.stall,
            (false, true) => t.stall.max(t.last_stall),
        };
        match read_with(&mut rd, limit).await {
            Ok(Frame::Tokens { from, count, text, reasoning, tools }) => {
                if !route.streams() {
                    cancel(wr, "tokens on a route whose reply comes whole".into()).await;
                    return Outcome::Failed(format!("tokens on {route}, whose reply comes whole"));
                }
                if from != got {
                    cancel(wr, "tokens out of order".into()).await;
                    return Outcome::Failed(format!("tokens from {from} after {got}"));
                }
                if let Err(why) = reply.take(&text, &reasoning, &tools) {
                    cancel(wr, format!("{why}, more than the requester takes")).await;
                    return Outcome::TooLarge(why);
                }
                if got == 0 {
                    note_first(inner, &cand.peer, opened);
                }
                got += u64::from(count);
                if let Some(v) = tab.as_mut().and_then(|u| u.tab()).and_then(|t| t.on_tokens(got, now_ms())) {
                    if let Err(e) = write_frame(&mut wr, &Frame::Voucher { voucher: v }, 4096).await {
                        return Outcome::Failed(format!("sending a voucher: {e}"));
                    }
                }
                // A caller that reads slowly holds the next frame back: the
                // channel takes 64 pieces.
                if tx.send(ChatEvent::Delta { text, reasoning, tools }).await.is_err() {
                    cancel(wr, "the requester stopped".into()).await;
                    return Outcome::Failed("the requester stopped".into());
                }
            }
            Ok(Frame::Reply { status, content_type, bytes }) => {
                let fault = if got > 0 {
                    Some("a whole reply after tokens".to_string())
                } else if bytes > MAX_REPLY_BYTES as u64 {
                    Some(format!("a reply of {bytes} bytes, over {MAX_REPLY_BYTES}"))
                } else if route.streams() && (200..300).contains(&status) {
                    Some(format!("a whole reply with HTTP {status} on {route}, which streams"))
                } else {
                    None
                };
                if let Some(why) = fault {
                    cancel(wr, why.clone()).await;
                    return Outcome::Failed(why);
                }
                note_first(inner, &cand.peer, opened);
                let gap = if next.none(t) { t.stall.max(t.last_stall) } else { t.stall };
                let body = match read_data(&mut rd, bytes, gap).await {
                    Ok(b) => b,
                    Err(e) => {
                        cancel(wr, e.clone()).await;
                        return Outcome::Failed(e);
                    }
                };
                let (usage, finish, receipt) = match read_with(&mut rd, gap).await {
                    Ok(Frame::Final { usage, finish, receipt }) => (usage, finish, receipt),
                    Ok(Frame::Cancel { reason }) => return Outcome::Failed(format!("the provider stopped: {reason}")),
                    Ok(_) => {
                        cancel(wr, "expected final after the reply".into()).await;
                        return Outcome::Failed("a frame out of order after the reply".into());
                    }
                    Err(e) => {
                        cancel(wr, e.clone()).await;
                        return Outcome::Failed(e);
                    }
                };
                let sent = Sent { route, request_id: &request_id, model_id, salt_in: &salt_in, request: &request };
                let (commit, output_hash) = whole_hashes(&salt_out, &body);
                if let Err(e) = check_receipt(inner, cand, &receipt, &sent, &commit) {
                    log::warn!("network: {}'s receipt doesn't match what it sent: {e}", cand.peer);
                    return Outcome::Failed(format!("its receipt doesn't check: {e}"));
                }
                let asked = Asked {
                    route,
                    request_id,
                    model_id: *model_id,
                    salt_in,
                    salt_out,
                    request: &request,
                    n_in_bound,
                    opened_ms,
                    v3,
                };
                let got = Got { output_hash, n_out: usage.completion_tokens, usage, finish: &finish };
                let typed = typed_receipt(inner, cand, v2, &mut rd, &mut wr, &asked, tab, &got).await;
                let _ = wr.close().await;
                return Outcome::Whole(Box::new(Whole {
                    status,
                    content_type,
                    body,
                    usage,
                    finish,
                    receipt: *receipt,
                    typed,
                }));
            }
            Ok(Frame::Final { usage, finish, receipt }) => {
                if !route.streams() {
                    return Outcome::Failed(format!("the provider ended {route} with no reply"));
                }
                let sent = Sent { route, request_id: &request_id, model_id, salt_in: &salt_in, request: &request };
                let output =
                    reply_commit(&salt_out, &reply.text[mine.0..], &reply.reasoning[mine.1..], &reply.tools[mine.2..]);
                let receipt = match check_receipt(inner, cand, &receipt, &sent, &output) {
                    Ok(()) => Ok(receipt),
                    Err(e) => {
                        log::warn!("network: {}'s receipt doesn't match what it sent: {e}", cand.peer);
                        Err(format!("its receipt doesn't check: {e}"))
                    }
                };
                let asked = Asked {
                    route,
                    request_id,
                    model_id: *model_id,
                    salt_in,
                    salt_out,
                    request: &request,
                    n_in_bound,
                    opened_ms,
                    v3,
                };
                let bytes =
                    typed_reply_bytes(&reply.text[mine.0..], &reply.reasoning[mine.1..], &reply.tools[mine.2..]);
                let got = Got { output_hash: ai_keys::keccak256(&bytes), n_out: got, usage, finish: &finish };
                let typed = if receipt.is_ok() || !v2 {
                    typed_receipt(inner, cand, v2, &mut rd, &mut wr, &asked, tab, &got).await
                } else {
                    let why = "the stream's own receipt doesn't check".to_string();
                    inner.note_no_receipt(&part_of(cand, &asked, usage, &why), None, false);
                    Typed::Unchecked(why)
                };
                let _ = wr.close().await;
                return Outcome::Done { usage, finish, receipt, typed };
            }
            Ok(Frame::Cancel { reason }) => return Outcome::Failed(format!("the provider stopped: {reason}")),
            Ok(_) => {
                cancel(wr, "a frame out of order".into()).await;
                return Outcome::Failed("a frame out of order".into());
            }
            Err(e) => {
                cancel(wr, e.clone()).await;
                return Outcome::Failed(e);
            }
        }
    }
}

/// What this computer asked for, which a typed receipt is checked against.
struct Asked<'a> {
    route: Route,
    request_id: B32,
    model_id: B32,
    salt_in: B32,
    salt_out: B32,
    request: &'a Value,
    n_in_bound: u64,
    opened_ms: u64,
    /// Whether the stream is `/6529/ai/3/infer`.
    v3: bool,
}

/// What this computer got from one provider.
struct Got<'a> {
    /// `keccak256` of the reply's bytes.
    output_hash: B32,
    /// The `tokens` frames' counts added up, or a whole reply's usage.
    n_out: u64,
    usage: Usage,
    finish: &'a str,
}

fn part_of<'a>(cand: &Candidate, asked: &Asked<'_>, usage: Usage, note: &'a str) -> Part<'a> {
    Part {
        peer: cand.peer,
        account: cand.account,
        key: cand.key,
        model_id: asked.model_id,
        route: asked.route,
        usage,
        note,
    }
}

/// After `final`: the provider's typed receipt, checked, kept when it
/// checks, and acknowledged on the request's tab. A provider on
/// `/6529/ai/1/infer` sends none, and the request is recorded as served
/// without one.
#[allow(clippy::too_many_arguments)]
async fn typed_receipt(
    inner: &Inner,
    cand: &Candidate,
    v2: bool,
    rd: &mut (impl futures::io::AsyncRead + Unpin),
    wr: &mut (impl futures::io::AsyncWrite + Unpin),
    asked: &Asked<'_>,
    tab: Option<TabUse<'_>>,
    got: &Got<'_>,
) -> Typed {
    if !v2 {
        let agent = lock(&inner.peers).get(&cand.peer).map(|p| p.agent.clone()).unwrap_or_default();
        let who = if agent.is_empty() { "the provider".to_string() } else { agent };
        let why = format!("{who} speaks /6529/ai/1/infer only, and signs no typed receipt");
        inner.note_no_receipt(&part_of(cand, asked, got.usage, &why), None, true);
        return Typed::Without(why);
    }
    match take_typed(inner, cand, rd, wr, asked, tab, got).await {
        Ok(r) => Typed::Kept(Box::new(r)),
        Err((why, digest)) => {
            log::warn!("network: {}'s typed receipt: {why}", cand.peer);
            inner.note_no_receipt(&part_of(cand, asked, got.usage, &why), digest, false);
            Typed::Unchecked(why)
        }
    }
}

/// Reads the typed receipt, checks it and its money fields, keeps it, and
/// only then sends the `ack`. Why it doesn't check, or couldn't be kept,
/// with its digest once it parsed.
async fn take_typed(
    inner: &Inner,
    cand: &Candidate,
    rd: &mut (impl futures::io::AsyncRead + Unpin),
    wr: &mut (impl futures::io::AsyncWrite + Unpin),
    asked: &Asked<'_>,
    tab: Option<TabUse<'_>>,
    got: &Got<'_>,
) -> Result<SignedReceipt, (String, Option<B32>)> {
    let (wire, pq) = match read_with(rd, RECEIPT_WAIT).await {
        Ok(Frame::Typed { receipt, pq }) => (receipt, pq),
        Ok(_) => return Err(("a frame other than the typed receipt after final".into(), None)),
        Err(e) => return Err((format!("no typed receipt after final: {e}"), None)),
    };
    let r = SignedReceipt::from_wire(&wire).map_err(|e| (format!("a typed receipt that doesn't parse: {e}"), None))?;
    let net = inner.net.id();
    let digest = r.receipt.digest(net);
    let expect = Expect {
        network_id: net,
        key: cand.key,
        account: cand.account,
        key_index: key_place(inner, cand, r.receipt.key_index),
        request_id: asked.request_id,
        model_id: asked.model_id,
        class: &cand.offer.class,
        request: asked.request,
        salt_in: asked.salt_in,
        salt_out: asked.salt_out,
        output_hash: got.output_hash,
        n_out: got.n_out,
        n_in: got.usage.prompt_tokens,
        n_in_bound: asked.n_in_bound,
        finish: got.finish,
        opened_ms: asked.opened_ms,
        now_ms: now_ms(),
    };
    check(&r, &expect).map_err(|w| (w, Some(digest)))?;
    // Beside the Ed25519 signature that checked: the ML-DSA one. On
    // /6529/ai/3/infer, or from a serving key whose ML-DSA key this
    // computer holds, a receipt must carry it: an Ed25519 forger would
    // leave it out. Otherwise a receipt without it is kept as classical.
    let pq = match pq {
        Some(w) => Some(check_pq(inner, cand, &r, &w).map_err(|why| (why, Some(digest)))?),
        None if asked.v3 => return Err(("no ML-DSA signature on /6529/ai/3/infer".into(), Some(digest))),
        None if inner.post_quantum && inner.receipts.held.binding(&cand.key).is_some() => {
            let why = "no ML-DSA signature, from a serving key whose ML-DSA key this computer holds";
            return Err((why.into(), Some(digest)));
        }
        None => None,
    };
    let keep = |r: &SignedReceipt| {
        inner
            .keep_receipt(&part_of(cand, asked, got.usage, ""), r.clone(), pq.clone())
            .map_err(|e| (format!("it checked and couldn't be kept: {e}"), Some(digest)))
    };
    match tab {
        Some(mut u) => {
            let Some(t) = u.tab() else { return Err(("the request's tab is gone".into(), Some(digest))) };
            let ack = t.on_receipt(&money_of(&r, net), got.n_out, now_ms()).map_err(|w| (w, Some(digest)))?;
            // Kept before it is acknowledged: a receipt this computer
            // couldn't keep gets no ack, and its tab goes.
            keep(&r)?;
            if let Err(e) = write_frame(wr, &Frame::Ack { voucher: ack }, 4096).await {
                log::info!("network: sending {}'s ack: {e}", cand.peer);
            } else if t.on_chain() {
                take_close(cand, rd, t).await;
            }
            u.chained = true;
        }
        None => {
            check_no_money(&r).map_err(|w| (w, Some(digest)))?;
            keep(&r)?;
        }
    }
    Ok(r)
}

/// Checks the ML-DSA-65 signature a typed receipt came with, by the key of
/// the binding the frame carries, which this computer then keeps, or of
/// the binding it kept for the serving key before. A binding of another
/// ML-DSA key to a serving key this computer holds one for doesn't check.
fn check_pq(inner: &Inner, cand: &Candidate, r: &SignedReceipt, w: &PqWire) -> Result<HeldPq, String> {
    let held = &inner.receipts.held;
    let sig = w.sig().map_err(|e| format!("its ML-DSA signature doesn't parse: {e}"))?;
    let now = now_ms();
    let b = match &w.binding {
        // A new binding is kept only once the receipt's signature checks
        // with its key.
        Some(b) => {
            let b = Binding::from_wire(b).map_err(|e| format!("its ML-DSA key's binding doesn't parse: {e}"))?;
            b.check(&cand.key).map_err(|e| format!("its ML-DSA key: {e}"))?;
            b
        }
        None => held.use_binding(&cand.key, now).ok_or("an ML-DSA signature without its key's binding")?,
    };
    if !ai_receipts::pq::verify_receipt(&b.key, &r.receipt, inner.net.id(), &sig) {
        return Err("its ML-DSA signature doesn't check".into());
    }
    if w.binding.is_some() {
        held.bind(cand.key, &b, now).map_err(|e| format!("its ML-DSA key: {e}"))?;
        held.use_binding(&cand.key, now);
    }
    Ok(HeldPq { key_id: b.id(), sig })
}

/// How long a requester waits after its `ack` for the provider's close.
const CLOSE_WAIT: Duration = Duration::from_secs(3);

/// Reads the close the provider may send after the `ack` of a request paid
/// on a chain channel, and keeps it once it recovers to the provider's
/// account and closes at no more than the tab's charged total.
async fn take_close(cand: &Candidate, rd: &mut (impl futures::io::AsyncRead + Unpin), t: &crate::tabs::TakenTab) {
    // A chain channel's close is signed for the chain's network.
    let net = &t.tab.network_id;
    let w = match read_with(rd, CLOSE_WAIT).await {
        Ok(Frame::Close { close }) => close,
        Ok(_) => return log::info!("network: {} sent a frame other than a close after the ack", cand.peer),
        Err(e) => return log::debug!("network: no close from {}: {e}", cand.peer),
    };
    let parsed = (|| {
        let close = ai_pay::messages::AiChannelClose {
            channel_id: parse32(&w.channel_id)?,
            provider: ai_receipts::typed::address_word(&cand.account),
            final_paid: w.final_paid.parse().map_err(|_| "finalPaid".to_string())?,
            valid_until: w.valid_until,
        };
        let sig = ai_keys::hex::decode_fixed::<65>(&w.sig)?;
        Ok::<_, String>((close, sig))
    })();
    let (close, sig) = match parsed {
        Ok(p) => p,
        Err(e) => return log::info!("network: {}'s close doesn't parse: {e}", cand.peer),
    };
    if close.channel_id != t.channel_id() || close.final_paid > t.tab.charged().max(t.tab.authorized()) {
        return log::info!("network: {}'s close is for another channel or closes at more than authorized", cand.peer);
    }
    match ai_keys::eip712::recover(&close.digest(net), &sig) {
        Ok(by) if by == cand.account => t.take_close(&close, &sig),
        _ => log::info!("network: {}'s close isn't its account's signature", cand.peer),
    }
}

/// The key place a typed receipt may name: the one in the document the
/// request was routed by, or, when the receipt names another, the one in
/// the newest document of the key this computer holds now, as a provider
/// whose authorization changed while the request ran signs it.
fn key_place(inner: &Inner, cand: &Candidate, named: u16) -> u16 {
    if named == cand.key_index {
        return named;
    }
    match lock(&inner.book).key_place(&cand.key) {
        Some((account, place)) if account == cand.account && place == named => named,
        _ => cand.key_index,
    }
}

/// What this computer sent, which the receipt commits to.
struct Sent<'a> {
    route: Route,
    request_id: &'a B32,
    model_id: &'a B32,
    salt_in: &'a B32,
    request: &'a Value,
}

/// Checks a receipt against what this computer sent and the commitment to
/// what it received, `output`.
fn check_receipt(
    inner: &Inner,
    cand: &Candidate,
    receipt: &Signed<Receipt>,
    sent: &Sent<'_>,
    output: &B32,
) -> Result<(), String> {
    let key = receipt.verify(&inner.net)?;
    if key != cand.key {
        return Err("signed by another key".into());
    }
    let r = &receipt.body;
    if parse32(&r.request_id).ok() != Some(*sent.request_id)
        || parse32(&r.model_id).ok() != Some(*sent.model_id)
        || r.route != sent.route
    {
        return Err("for another request".into());
    }
    if parse32(&r.input).ok() != Some(input_commit(sent.salt_in, sent.request)) {
        return Err("its input commitment differs from the request sent".into());
    }
    if parse32(&r.output).ok() != Some(*output) {
        return Err("its output commitment differs from the reply received".into());
    }
    Ok(())
}

/// Keeps connections up to the best 3 providers of each model used in the
/// last 10 minutes, so failover moves among providers already connected.
pub(crate) async fn keep_warm(inner: Arc<Inner>, mut stop: tokio::sync::watch::Receiver<bool>) {
    let mut tick = tokio::time::interval(Duration::from_secs(15));
    loop {
        tokio::select! {
            _ = stop.changed() => return,
            _ = tick.tick() => {}
        }
        let models: Vec<B32> = {
            let mut used = lock(&inner.used);
            used.retain(|_, at| at.elapsed() < Duration::from_secs(600));
            used.keys().copied().collect()
        };
        let now = now_ms();
        for m in models {
            let c = lock(&inner.book).candidates(&m, now, Some(&inner.local_peer));
            for cand in rank(&inner, c, None).into_iter().take(3) {
                if !inner.connected(&cand.peer) {
                    inner.dial_peer(&cand.peer);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_offers_stated_figure_counts_only_up_to_the_lone_provider_wait() {
        let t = crate::host::Timing::default();
        assert_eq!(first_wait(&t, Route::Chat, 0), Duration::from_secs(8), "the floor");
        assert_eq!(first_wait(&t, Route::Completions, 20_000), Duration::from_secs(40), "twice the figure");
        assert_eq!(first_wait(&t, Route::Chat, 60_000), Duration::from_secs(120));
        assert_eq!(first_wait(&t, Route::Chat, u32::MAX), Duration::from_secs(120), "never past 120 s");
        assert_eq!(first_wait(&t, Route::Images, 0), Duration::from_secs(60));
        assert_eq!(first_wait(&t, Route::Embeddings, u32::MAX), Duration::from_secs(600), "never past 10 minutes");
        assert_eq!(stated_ttft_ms(&t, u32::MAX), 60_000, "ranks as if it said 60 s");
        assert_eq!(stated_ttft_ms(&t, 900), 900);
    }
}
