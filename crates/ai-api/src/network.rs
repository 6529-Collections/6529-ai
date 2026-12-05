//! The network in the API.
//!
//! - A request on any `/v1` route for a model no engine on this computer
//!   serves for that route goes to the providers on the network that offer
//!   it, and the reply comes back as OpenAI's. Chat and completions stream
//!   as chunks, with tool calls; embeddings, images and transcripts come
//!   whole.
//! - `/v1/models` lists the network's models after this computer's, with
//!   `owned_by: "network"`, their modality, and how many providers offer
//!   each.
//! - `GET /ai/v1/network` answers what the page's Network section shows.
//! - [`LocalEngines`] runs requests from the network on this computer's
//!   engines, for the models it offers, as the local API runs its own.

// Handlers return a response either way; see routes.rs.
#![allow(clippy::result_large_err)]

use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use ai_engines::Engines;
use ai_net::call::{assemble_tool_calls, MAX_REPLY_BYTES};
use ai_net::frames::Receipt;
use ai_net::signed::Signed;
use ai_net::{Call, ChatEvent, ChatOptions, ModelGroup, Net, Piece, Pieces, Route, RouteError, Typed, Upload, Usage};
use ai_types::Modality;
use bytes::Bytes;
use http_body_util::BodyExt;
use hyper::body::Frame;
use hyper::header::{HeaderValue, CACHE_CONTROL, CONTENT_TYPE};
use hyper::{Response, StatusCode};
use serde_json::{json, Value};
use tokio::sync::mpsc;

use crate::auth::Caller;
use crate::multipart;
use crate::reply::{bad_request, error, error_bytes, json, with_type, BoxError, Reply};
use crate::routes::Ctx;
use crate::speech;

/// Runs requests from the network on this computer's engines.
pub struct LocalEngines {
    engines: Engines,
    /// To engines on loopback: no proxy, no redirects.
    local: reqwest::Client,
    /// To upstreams: no redirects, so a key never follows one to another host.
    upstream: reqwest::Client,
}

impl LocalEngines {
    /// # Errors
    ///
    /// The HTTP clients can't be built.
    pub fn new(engines: Engines) -> Result<LocalEngines, String> {
        let local = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .build()
            .map_err(|e| e.to_string())?;
        let upstream = ai_models::tls::internet_client()?
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(20))
            .build()
            .map_err(|e| e.to_string())?;
        Ok(LocalEngines { engines, local, upstream })
    }
}

impl ai_net::Engine for LocalEngines {
    fn run(&self, model: &str, call: Call) -> Pieces {
        let (tx, rx) = mpsc::channel(32);
        let engines = self.engines.clone();
        let (local, upstream) = (self.local.clone(), self.upstream.clone());
        let model = model.to_string();
        // A request served for the network counts for the safe gap, as a
        // local one does.
        let busy = engines.activity().begin();
        tokio::spawn(async move {
            let _busy = busy;
            if let Err(e) = run_engine(&engines, &local, &upstream, &model, call, &tx).await {
                let _ = tx.send(Err(e)).await;
            }
        });
        ai_net::pieces_from(rx)
    }
}

/// The modality of the models that answer `route`.
pub fn modality_of(route: Route) -> Modality {
    match route {
        Route::Chat | Route::Completions => Modality::Chat,
        Route::Embeddings => Modality::Embeddings,
        Route::Images => Modality::Image,
        Route::Transcriptions => Modality::SpeechToText,
    }
}

/// An engine's reply, read whole: its status, content type and bytes.
async fn whole(mut resp: reqwest::Response, model: &str) -> Result<(u16, String, Vec<u8>), String> {
    let status = resp.status().as_u16();
    let content_type = resp
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/octet-stream")
        .to_string();
    let mut body = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|e| format!("{model}'s reply broke off: {e}"))? {
        if body.len() + chunk.len() > MAX_REPLY_BYTES {
            return Err(format!("{model}'s reply is over the {MAX_REPLY_BYTES} bytes the network carries"));
        }
        body.extend_from_slice(&chunk);
    }
    Ok((status, content_type, body))
}

/// The usage a whole JSON reply gives, such as an embedding's.
fn usage_of(body: &[u8]) -> Option<Usage> {
    let v: Value = serde_json::from_slice(body).ok()?;
    let u = v.get("usage").filter(|u| u.is_object())?;
    Some(Usage {
        prompt_tokens: u["prompt_tokens"].as_u64().unwrap_or(0),
        completion_tokens: u["completion_tokens"].as_u64().unwrap_or(0),
    })
}

/// Sends `call` to the engine serving `model`, as the local API would, and
/// its reply to `tx` as pieces.
async fn run_engine(
    engines: &Engines,
    local: &reqwest::Client,
    upstream: &reqwest::Client,
    model: &str,
    call: Call,
    tx: &mpsc::Sender<Result<Piece, String>>,
) -> Result<(), String> {
    let route = call.route;
    let h = engines
        .find(model)
        .filter(|h| h.modality == modality_of(route))
        .ok_or_else(|| format!("this computer no longer serves {model} for {route}"))?;
    let s = h.status();
    if !s.state.accepts_requests() {
        return Err(format!("{model} takes no requests now (state: {})", s.state));
    }
    let base = s.base_url.clone().ok_or_else(|| format!("{model} has no address yet"))?;
    let client = if h.is_upstream() { upstream } else { local };
    let post = |url: String, content_type: String, body: Vec<u8>, keyed: bool| {
        let mut rb = client.post(url).header(CONTENT_TYPE, content_type).body(body);
        if let (true, Some(k)) = (keyed, &s.auth) {
            rb = rb.bearer_auth(k.expose());
        }
        rb.send()
    };
    let no_answer = |e: reqwest::Error| format!("{model} did not answer: {e}");
    let done = |usage: Option<Usage>| Piece::Done { usage, finish: "stop".into() };

    if route == Route::Transcriptions {
        let upload = call.upload.as_ref().ok_or("a transcription came without its audio")?;
        let parts = speech::parts_of(&call.request, upload);
        let reply = if h.is_upstream() {
            let (ct, body) = multipart::build(&speech::upstream_form(&parts, s.upstream_model.as_deref()));
            let resp = post(format!("{base}/audio/transcriptions"), ct, body, true).await.map_err(no_answer)?;
            whole(resp, model).await?
        } else {
            match speech::whisper_form(&parts) {
                Err(e) => (400, "application/json".into(), error_bytes(StatusCode::BAD_REQUEST, "invalid_request", e)),
                Ok((format, form)) => {
                    // whisper-server takes no key, as on the local route.
                    let (ct, body) = multipart::build(&form);
                    let resp = post(format!("{base}/inference"), ct, body, false).await.map_err(no_answer)?;
                    let (status, ct, bytes) = whole(resp, model).await?;
                    if speech::whisper_format(&format) != Ok("json") {
                        (status, ct, bytes)
                    } else {
                        match speech::whisper_answer(&format, (200..300).contains(&status), &bytes) {
                            Ok((ct, body)) => (200, ct.to_string(), body),
                            Err(why) => (
                                502,
                                "application/json".into(),
                                error_bytes(StatusCode::BAD_GATEWAY, "provider_refused", why),
                            ),
                        }
                    }
                }
            }
        };
        let (status, content_type, body) = reply;
        let _ = tx.send(Ok(Piece::Reply { status, content_type, body })).await;
        let _ = tx.send(Ok(done(None))).await;
        return Ok(());
    }

    let mut request = call.request;
    if route == Route::Images && !h.is_upstream() {
        // A requester's prompt may not name files for sd-server to open,
        // such as this computer's LoRAs (loras.rs). The body below is
        // written from the same JSON that was checked.
        if let Err(why) = crate::loras::check_request(&request) {
            let body = error_bytes(StatusCode::BAD_REQUEST, "invalid_request", why);
            let _ = tx.send(Ok(Piece::Reply { status: 400, content_type: "application/json".into(), body })).await;
            let _ = tx.send(Ok(done(None))).await;
            return Ok(());
        }
    }
    let url = if h.is_upstream() {
        if let (Some(name), Some(obj)) = (&s.upstream_model, request.as_object_mut()) {
            obj.insert("model".into(), Value::String(name.clone()));
        }
        format!("{base}/{}", route.path())
    } else {
        format!("{base}/v1/{}", route.path())
    };
    let body = serde_json::to_vec(&request).map_err(|e| e.to_string())?;
    let resp = post(url, "application/json".into(), body, true).await.map_err(no_answer)?;
    if route.streams() && resp.status().is_success() {
        return stream_engine(resp, route, model, tx).await;
    }
    // A whole route's reply, or an engine's error on any route, goes back
    // as the engine sent it.
    let (status, content_type, body) = whole(resp, model).await?;
    let usage = usage_of(&body);
    let _ = tx.send(Ok(Piece::Reply { status, content_type, body })).await;
    let _ = tx.send(Ok(done(usage))).await;
    Ok(())
}

/// An engine's Server-Sent Events, as pieces: text, reasoning text and tool
/// calls for chat, text for completions.
async fn stream_engine(
    mut resp: reqwest::Response,
    route: Route,
    model: &str,
    tx: &mpsc::Sender<Result<Piece, String>>,
) -> Result<(), String> {
    let mut buf: Vec<u8> = Vec::new();
    let mut usage: Option<Usage> = None;
    let mut finish: Option<String> = None;
    while let Some(chunk) = resp.chunk().await.map_err(|e| format!("{model}'s reply broke off: {e}"))? {
        buf.extend_from_slice(&chunk);
        while let Some(pos) = buf.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = buf.drain(..=pos).collect();
            let line = String::from_utf8_lossy(&line);
            let Some(data) = line.trim().strip_prefix("data:") else { continue };
            let data = data.trim();
            if data == "[DONE]" {
                let _ = tx.send(Ok(Piece::Done { usage, finish: finish.unwrap_or_else(|| "stop".into()) })).await;
                return Ok(());
            }
            let Ok(v) = serde_json::from_str::<Value>(data) else { continue };
            if let Some(e) = v.get("error") {
                return Err(format!("{model}: {e}"));
            }
            if let Some(u) = v.get("usage").filter(|u| u.is_object()) {
                usage = Some(Usage {
                    prompt_tokens: u["prompt_tokens"].as_u64().unwrap_or(0),
                    completion_tokens: u["completion_tokens"].as_u64().unwrap_or(0),
                });
            }
            let choice = &v["choices"][0];
            if let Some(f) = choice["finish_reason"].as_str() {
                finish = Some(f.to_string());
            }
            let mut pieces = Vec::new();
            let (text, reasoning) = if route == Route::Completions {
                (choice["text"].as_str().unwrap_or(""), "")
            } else {
                let delta = &choice["delta"];
                let reasoning = delta.get("reasoning_content").or_else(|| delta.get("reasoning"));
                (delta["content"].as_str().unwrap_or(""), reasoning.and_then(Value::as_str).unwrap_or(""))
            };
            if !text.is_empty() || !reasoning.is_empty() {
                pieces.push(Piece::Text { text: text.to_string(), reasoning: reasoning.to_string() });
            }
            if let Some(calls) = choice["delta"]["tool_calls"].as_array().filter(|c| !c.is_empty()) {
                pieces.push(Piece::Tools(calls.clone()));
            }
            for p in pieces {
                if tx.send(Ok(p)).await.is_err() {
                    // The requester went away; dropping the reply stops the engine.
                    return Ok(());
                }
            }
        }
        if buf.len() > 1 << 20 {
            return Err(format!("{model} sent a line over 1 MiB"));
        }
    }
    let _ = tx.send(Ok(Piece::Done { usage, finish: finish.unwrap_or_else(|| "stop".into()) })).await;
    Ok(())
}

/// The network, when the service runs one.
pub(crate) fn network(ctx: &Ctx) -> Option<Arc<Net>> {
    ctx.state.network()
}

/// What the network takes `asked` to mean: a registry manifest's CID names
/// the model whose ID is the manifest's SHA-256, and anything else is
/// passed as it is.
fn network_name(asked: &str) -> String {
    match ai_models::registry::check_cid(asked) {
        Ok(cid) if cid.codec() == 0x55 => cid.hash().digest().iter().map(|b| format!("{b:02x}")).collect(),
        _ => asked.to_string(),
    }
}

/// The network models the caller's key reaches, by ID, or None when it
/// reaches every model. A key that names models reaches a network model
/// only by an entry that names its ID: the whole ID, a registry manifest's
/// CID, or `<name>@<8 hex>` as `/v1/models` lists it, while no other ID
/// shares it. A bare name in a key names a model on this computer: on the
/// network any provider can give any model a name.
fn reaches(caller: &Caller, net: &Net) -> Option<std::collections::HashSet<[u8; 32]>> {
    let names: Vec<String> = caller.models()?.iter().map(|n| network_name(n)).collect();
    Some(net.models_named(&names))
}

/// Whether the caller's key lets it use `group`, the network model a
/// request resolved to.
fn allows(caller: &Caller, net: &Net, group: &ModelGroup) -> bool {
    reaches(caller, net).is_none_or(|ids| ids.contains(&group.model_id))
}

/// The network's models, as `/v1/models` lists them, for this caller.
pub(crate) fn models_json(ctx: &Ctx, caller: &Caller) -> Vec<Value> {
    let Some(net) = network(ctx) else { return Vec::new() };
    let reached = reaches(caller, &net);
    net.models()
        .into_iter()
        .filter(|g| reached.as_ref().is_none_or(|ids| ids.contains(&g.model_id)))
        .map(|g| {
            json!({
                "id": g.id,
                "object": "model",
                "created": 0,
                "owned_by": "network",
                "modality": g.modality,
                "capabilities": [],
                "state": "ready",
                "providers": g.providers,
                "x6529": {
                    "tier": "network", "class": g.class, "name": g.name, "names": g.names,
                    "modelId": ai_net::signed::hex32(&g.model_id), "providers": g.providers,
                },
            })
        })
        .collect()
}

/// `GET /v1/models/{id}` for a network model.
pub(crate) fn one_model(ctx: &Ctx, caller: &Caller, id: &str) -> Option<Value> {
    models_json(ctx, caller).into_iter().find(|m| m["id"] == id)
}

/// Where a request asks to run: `x6529.tier`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TierAsked {
    /// This computer when it serves the model, else the network.
    Auto,
    /// This computer only.
    Local,
    /// The network only, even when this computer serves the model: how a
    /// canary or a test reaches a provider for a model it also runs.
    Network,
}

/// `x6529.tier`: `auto` when left out. `devices`, the person's paired
/// devices, is not built.
///
/// # Errors
///
/// Any other value, as a 400.
pub(crate) fn tier_asked(value: &Value) -> Result<TierAsked, hyper::Response<crate::reply::Body>> {
    match value.pointer("/x6529/tier") {
        None | Some(Value::Null) => Ok(TierAsked::Auto),
        Some(Value::String(s)) if s == "auto" => Ok(TierAsked::Auto),
        Some(Value::String(s)) if s == "local" => Ok(TierAsked::Local),
        Some(Value::String(s)) if s == "network" => Ok(TierAsked::Network),
        Some(Value::String(s)) if s == "devices" => {
            Err(bad_request("x6529.tier devices: paired devices are not built; use auto, local or network"))
        }
        Some(v) => Err(bad_request(format!("x6529.tier {v}: use auto, local or network"))),
    }
}

/// Whether a request on `route` for `model` goes to the network: with
/// `auto`, no engine here serves it for that route and a provider on the
/// network offers it; with `network`, a provider offers it; with `local`,
/// never.
///
/// # Errors
///
/// With `network`, when the network is off or no provider offers the
/// model for that route.
pub(crate) fn takes(
    ctx: &Ctx,
    model: &str,
    route: Route,
    tier: TierAsked,
) -> Result<Option<Arc<Net>>, hyper::Response<crate::reply::Body>> {
    let here = ctx.state.engines.find(model).is_some_and(|h| h.modality == modality_of(route));
    match tier {
        TierAsked::Local => Ok(None),
        TierAsked::Auto if here => Ok(None),
        TierAsked::Auto => {
            Ok(network(ctx).and_then(|net| net.resolve(&network_name(model), route).is_some().then_some(net)))
        }
        TierAsked::Network => {
            let net = network(ctx).ok_or_else(|| {
                error(StatusCode::SERVICE_UNAVAILABLE, "network_off", "x6529.tier is network, and the network is off")
            })?;
            if net.resolve(&network_name(model), route).is_none() {
                let why = format!("x6529.tier is network, and no provider on the network offers {model} for {route}");
                return Err(error(StatusCode::NOT_FOUND, "model_not_found", why));
            }
            Ok(Some(net))
        }
    }
}

/// `GET /ai/v1/network`.
pub(crate) fn status(ctx: &Ctx) -> Reply {
    Ok(json(StatusCode::OK, &crate::setup::network_reply(ctx)))
}

/// A response body fed from a channel.
struct ChannelBody(mpsc::Receiver<Bytes>);

impl hyper::body::Body for ChannelBody {
    type Data = Bytes;
    type Error = BoxError;

    fn poll_frame(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<Frame<Bytes>, BoxError>>> {
        self.0.poll_recv(cx).map(|o| o.map(|b| Ok(Frame::data(b))))
    }
}

fn sse(v: &Value) -> Bytes {
    Bytes::from(format!("data: {v}\n\n"))
}

/// Who served, for the reply's `x6529` object.
fn provider_json(e: &ChatEvent) -> Value {
    match e {
        ChatEvent::Provider { peer, account, .. } => json!({"peer": peer.to_string(), "account": account.to_string()}),
        _ => Value::Null,
    }
}

fn usage_json(u: &Usage) -> Value {
    json!({"prompt_tokens": u.prompt_tokens, "completion_tokens": u.completion_tokens, "total_tokens": u.prompt_tokens + u.completion_tokens})
}

/// The `x6529` object of a reply from the network.
#[derive(Clone)]
struct Tier {
    class: String,
    model_id: String,
    /// The network's ID, which a typed receipt's digest takes.
    network_id: [u8; 32],
}

impl Tier {
    /// With `unverified`, why the last provider's receipt doesn't check.
    /// The last provider's typed receipt goes in `receipt`, with its
    /// `charge` and `cumulative`, or why there is none in `noReceipt`.
    fn json(&self, provider: &Value, receipts: &[Signed<Receipt>], typed: &[Typed], unverified: Option<&str>) -> Value {
        let receipts = serde_json::to_value(receipts).unwrap_or_default();
        let mut x = json!({"tier": "network", "provider": provider, "class": self.class, "modelId": self.model_id, "receipts": receipts});
        if let Some(why) = unverified {
            x["unverified"] = Value::String(why.to_string());
        }
        match typed.last() {
            Some(Typed::Kept(r)) => {
                use base64::Engine as _;
                let ce = base64::engine::general_purpose::STANDARD.encode(r.receipt.ce());
                let digest = ai_net::signed::hex32(&r.receipt.digest(&self.network_id));
                x["receipt"] = json!({"ce": ce, "sig": ai_keys::hex::encode0x(&r.sig), "digest": digest});
                x["charge"] = Value::String(r.receipt.charge.to_string());
                x["cumulative"] = Value::String(r.receipt.cumulative.to_string());
            }
            Some(Typed::Without(why) | Typed::Unchecked(why)) => {
                x["receipt"] = Value::Null;
                x["noReceipt"] = Value::String(why.clone());
            }
            None => {}
        }
        x
    }
}

/// The HTTP error for a reply whose receipt doesn't check, which nothing
/// of has reached the caller.
fn unverified_reply(why: &str) -> hyper::Response<crate::reply::Body> {
    let message = format!("the provider's reply is withheld: {why}");
    error(StatusCode::BAD_GATEWAY, "provider_refused", message)
}

/// The HTTP error for a request no provider served.
fn failed(code: &str, message: String) -> hyper::Response<crate::reply::Body> {
    let status = if code == "provider_refused" { StatusCode::BAD_GATEWAY } else { StatusCode::SERVICE_UNAVAILABLE };
    error(status, code, message)
}

fn ended() -> hyper::Response<crate::reply::Body> {
    error(StatusCode::SERVICE_UNAVAILABLE, "no_provider", "the request ended unanswered")
}

/// A request on `route` for a model on the network, answered as OpenAI
/// answers it: chunks when a chat or a completion asks to stream, else one
/// reply.
pub(crate) async fn forward(
    caller: &Caller,
    net: Arc<Net>,
    route: Route,
    mut value: Value,
    upload: Option<Upload>,
) -> Reply {
    let asked = value.get("model").and_then(Value::as_str).unwrap_or_default().to_string();
    let wanted = network_name(&asked);
    let Some(group) = net.resolve(&wanted, route) else {
        return Err(error(StatusCode::NOT_FOUND, "model_not_found", format!("no model named {asked} for {route}")));
    };
    if !allows(caller, &net, &group) {
        let why = format!(
            "this key may not use {asked}: a key names a model on the network by the ID /v1/models lists, here {}",
            group.id
        );
        return Err(error(StatusCode::FORBIDDEN, "scope_denied", why));
    }
    // The network carries one choice of a chat or a completion, and a
    // provider refuses more.
    for field in ["n", "best_of"] {
        if route.streams() && value.get(field).and_then(Value::as_u64).is_some_and(|n| n > 1) {
            return Err(bad_request(format!("{field} above 1 runs only on a model this computer serves")));
        }
    }
    let streaming = route.streams() && value.get("stream").and_then(Value::as_bool).unwrap_or(false);
    let usage_chunk = value.pointer("/stream_options/include_usage").and_then(Value::as_bool).unwrap_or(false);
    let mut opts = ChatOptions::default();
    if let Some(p) = value.pointer("/x6529/provider").and_then(Value::as_str) {
        opts.pin = Some(p.parse().map_err(|_| bad_request(format!("x6529.provider {p:?} is not a peer ID")))?);
    }
    if let Some(obj) = value.as_object_mut() {
        obj.remove("x6529");
    }
    // The model the key was checked for, by its whole ID, whatever the
    // names on the network do in between.
    let model_id = ai_net::signed::hex32(&group.model_id);
    let (group, mut rx) = net.send(&model_id, Call { route, request: value, upload }, opts).map_err(|e| match e {
        RouteError::NotFound(m) => error(StatusCode::NOT_FOUND, "model_not_found", m),
        RouteError::NoProvider(m) => error(StatusCode::SERVICE_UNAVAILABLE, "no_provider", m),
        RouteError::BadRequest(m) => bad_request(m),
        RouteError::TooLarge(m) => error(StatusCode::PAYLOAD_TOO_LARGE, "request_too_large", m),
    })?;
    // Wait for the first piece of the reply, so a request that no provider
    // serves gets an HTTP error, not a stream that breaks.
    let mut provider = Value::Null;
    let first = loop {
        match rx.recv().await {
            Some(e @ ChatEvent::Provider { .. }) => provider = provider_json(&e),
            Some(ChatEvent::Failed { code, message }) => return Err(failed(code, message)),
            Some(e) => break e,
            None => return Err(ended()),
        }
    };
    let tier = Tier {
        class: group.class.clone(),
        model_id: ai_net::signed::hex32(&group.model_id),
        network_id: *net.network().id(),
    };
    if !route.streams() || matches!(first, ChatEvent::Body { .. }) {
        return whole_reply(first, rx, provider, tier).await;
    }
    let reply = Tokens { route, asked, created: ai_net::now_ms() / 1000, id: reply_id(route), tier };
    if streaming {
        Ok(reply.stream(first, rx, provider, usage_chunk))
    } else {
        reply.assemble(first, rx, provider).await
    }
}

/// A whole reply as the provider's engine gave it, with its status and
/// content type. A JSON object gets the `x6529` object at its top level;
/// any other body gets it in the `X-6529` header.
async fn whole_reply(first: ChatEvent, mut rx: mpsc::Receiver<ChatEvent>, mut provider: Value, tier: Tier) -> Reply {
    let mut whole: Option<(u16, String, Vec<u8>)> = None;
    let mut event = Some(first);
    loop {
        match event.take() {
            Some(e @ ChatEvent::Provider { .. }) => provider = provider_json(&e),
            Some(ChatEvent::Body { status, content_type, body }) => whole = Some((status, content_type, body)),
            Some(ChatEvent::Done { receipts, unverified, typed, .. }) => {
                let Some((status, content_type, body)) = whole else { return Err(ended()) };
                if let Some(why) = unverified {
                    return Err(unverified_reply(&why));
                }
                let x6529 = tier.json(&provider, &receipts, &typed, None);
                let status = StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_GATEWAY);
                if content_type.starts_with("application/json") {
                    if let Ok(Value::Object(mut obj)) = serde_json::from_slice::<Value>(&body) {
                        obj.insert("x6529".into(), x6529);
                        return Ok(json(status, &Value::Object(obj)));
                    }
                }
                let mut r = with_type(status, &content_type, body);
                if let Ok(v) = HeaderValue::from_str(&x6529.to_string()) {
                    r.headers_mut().insert("x-6529", v);
                }
                return Ok(r);
            }
            Some(ChatEvent::Failed { code, message }) => return Err(failed(code, message)),
            Some(ChatEvent::Delta { .. }) | None => {}
        }
        event = rx.recv().await;
        if event.is_none() {
            return Err(ended());
        }
    }
}

fn reply_id(route: Route) -> String {
    let prefix = if route == Route::Completions { "cmpl" } else { "chatcmpl" };
    format!("{prefix}-{}", ai_store::random_bytes(12).iter().map(|b| format!("{b:02x}")).collect::<String>())
}

/// A streamed route's reply, as OpenAI's chat or completion objects.
#[derive(Clone)]
struct Tokens {
    route: Route,
    asked: String,
    created: u64,
    id: String,
    tier: Tier,
}

impl Tokens {
    fn object(&self, chunk: bool) -> &'static str {
        match (self.route, chunk) {
            (Route::Completions, _) => "text_completion",
            (_, true) => "chat.completion.chunk",
            (_, false) => "chat.completion",
        }
    }

    /// One choice of a chunk: a chat's delta, or a completion's text.
    fn choice(&self, text: &str, reasoning: &str, tools: &[Value], first: bool, finish: Option<&str>) -> Value {
        if self.route == Route::Completions {
            return json!({"index": 0, "text": text, "logprobs": null, "finish_reason": finish});
        }
        let mut delta = json!({});
        if first {
            delta["role"] = json!("assistant");
        }
        if !text.is_empty() {
            delta["content"] = Value::String(text.to_string());
        }
        if !reasoning.is_empty() {
            delta["reasoning_content"] = Value::String(reasoning.to_string());
        }
        if !tools.is_empty() {
            delta["tool_calls"] = Value::Array(tools.to_vec());
        }
        json!({"index": 0, "delta": delta, "finish_reason": finish})
    }

    fn chunk(&self, choices: Value, extra: Option<(&str, Value)>) -> Bytes {
        let mut c = json!({"id": self.id, "object": self.object(true), "created": self.created, "model": self.asked, "choices": choices});
        if let Some((k, v)) = extra {
            c[k] = v;
        }
        sse(&c)
    }

    /// The whole reply of a request that didn't ask to stream.
    async fn assemble(self, first: ChatEvent, mut rx: mpsc::Receiver<ChatEvent>, mut provider: Value) -> Reply {
        let (mut text, mut reasoning, mut tools) = (String::new(), String::new(), Vec::new());
        let mut event = Some(first);
        loop {
            match event.take() {
                Some(ChatEvent::Delta { text: t, reasoning: r, tools: c }) => {
                    text.push_str(&t);
                    reasoning.push_str(&r);
                    tools.extend(c);
                }
                Some(e @ ChatEvent::Provider { .. }) => provider = provider_json(&e),
                Some(e @ ChatEvent::Body { .. }) => return whole_reply(e, rx, provider, self.tier).await,
                Some(ChatEvent::Done { usage, finish, receipts, unverified, typed }) => {
                    // Nothing of the reply has reached the caller yet, so a
                    // reply whose receipt doesn't check goes no further.
                    if let Some(why) = unverified {
                        return Err(unverified_reply(&why));
                    }
                    let choice = if self.route == Route::Completions {
                        json!({"index": 0, "text": text, "logprobs": null, "finish_reason": finish})
                    } else {
                        let content =
                            if text.is_empty() && !tools.is_empty() { Value::Null } else { Value::String(text) };
                        let mut message = json!({"role": "assistant", "content": content});
                        if !reasoning.is_empty() {
                            message["reasoning_content"] = Value::String(reasoning);
                        }
                        if !tools.is_empty() {
                            message["tool_calls"] = Value::Array(assemble_tool_calls(&tools));
                        }
                        json!({"index": 0, "message": message, "finish_reason": finish})
                    };
                    let body = json!({
                        "id": self.id, "object": self.object(false), "created": self.created, "model": self.asked,
                        "choices": [choice],
                        "usage": usage_json(&usage),
                        "x6529": self.tier.json(&provider, &receipts, &typed, None),
                    });
                    return Ok(json(StatusCode::OK, &body));
                }
                Some(ChatEvent::Failed { code, message }) => return Err(failed(code, message)),
                None => {}
            }
            event = rx.recv().await;
            if event.is_none() {
                return Err(ended());
            }
        }
    }

    /// Server-Sent Events: the chunks, a usage chunk if asked, one more
    /// with the `x6529` object, then `[DONE]`.
    fn stream(
        self,
        first: ChatEvent,
        mut rx: mpsc::Receiver<ChatEvent>,
        mut provider: Value,
        usage_chunk: bool,
    ) -> hyper::Response<crate::reply::Body> {
        let (tx, body_rx) = mpsc::channel::<Bytes>(64);
        tokio::spawn(async move {
            let mut event = Some(first);
            let mut started = false;
            while let Some(e) = event.take() {
                let out = match e {
                    ChatEvent::Delta { text, reasoning, tools } => {
                        let choice = self.choice(&text, &reasoning, &tools, !started, None);
                        started = true;
                        vec![self.chunk(json!([choice]), None)]
                    }
                    e @ ChatEvent::Provider { .. } => {
                        provider = provider_json(&e);
                        // The page says the reply continued on another provider.
                        let x = json!({"tier": "network", "provider": provider, "continued": true});
                        vec![self.chunk(json!([]), Some(("x6529", x)))]
                    }
                    ChatEvent::Done { usage, finish, receipts, unverified, typed } => {
                        let mut out = vec![self.chunk(json!([self.choice("", "", &[], false, Some(&finish))]), None)];
                        if usage_chunk {
                            out.push(self.chunk(json!([]), Some(("usage", usage_json(&usage)))));
                        }
                        // The chunks went out as they came; the last one says
                        // when the provider's receipt doesn't check.
                        let x6529 = self.tier.json(&provider, &receipts, &typed, unverified.as_deref());
                        out.push(self.chunk(json!([]), Some(("x6529", x6529))));
                        out.push(Bytes::from_static(b"data: [DONE]\n\n"));
                        out
                    }
                    ChatEvent::Body { status, body, .. } => {
                        // An engine's error after part of the reply went out.
                        let text: String = String::from_utf8_lossy(&body).chars().take(500).collect();
                        let message = format!("the provider's engine answered HTTP {status}: {text}");
                        let err =
                            json!({"error": {"message": message, "type": "server_error", "code": "provider_refused"}});
                        vec![sse(&err)]
                    }
                    ChatEvent::Failed { code, message } => {
                        let err = json!({"error": {"message": message, "type": "server_error", "code": code}});
                        vec![sse(&err), Bytes::from_static(b"data: [DONE]\n\n")]
                    }
                };
                for b in out {
                    if tx.send(b).await.is_err() {
                        // The client went away: dropping the events cancels the
                        // stream to the provider.
                        return;
                    }
                }
                event = rx.recv().await;
            }
        });
        let mut r = Response::new(ChannelBody(body_rx).boxed_unsync());
        r.headers_mut().insert(CONTENT_TYPE, HeaderValue::from_static("text/event-stream"));
        r.headers_mut().insert(CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        r
    }
}
