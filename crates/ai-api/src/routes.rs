//! The handlers: OpenAI routes forwarded to engines and upstreams, the
//! management routes, the page's sign-in, and the chat page.

// Handlers return a response either way; the error side is the same type as
// the success side, so boxing it would not make the result any smaller.
#![allow(clippy::result_large_err)]

use std::sync::Arc;
use std::time::Duration;

use ai_engines::{EngineHandle, EngineStatus, GpuFault, Secret};
use ai_net::Route;
use ai_store::{NewKey, StoreError};
use ai_types::Modality;
use bytes::Bytes;
use http_body_util::BodyExt;
use hyper::body::Incoming;
use hyper::header::{HeaderValue, CACHE_CONTROL, CONTENT_LENGTH, CONTENT_TYPE};
use hyper::{Method, Request, Response, StatusCode};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::account;
use crate::auth::{bearer, constant_time_eq, host_ok, origin_ok, Caller};
use crate::chain;
use crate::chain_wallet;
use crate::cors;
use crate::discovery::{identity_hmac, parse_challenge, API_VERSION};
use crate::login::{self, SessionRef};
use crate::loras;
use crate::multipart::{self, Part};
use crate::network;
use crate::network_offers;
use crate::offer_routes;
use crate::registry_routes;
use crate::replies::{CreatedKeyReply, EngineReply, List, StatusReply};
use crate::reply::{bad_request, error, json, not_found, with_type, Body, BoxError, Reply};
use crate::setup;
use crate::speak::{self, SpeechRequest};
use crate::speech;
use crate::upstream_routes;
use crate::upstreams;
use crate::{ApiState, Surface};

mod chat_grants;

pub(crate) struct Ctx {
    pub state: Arc<ApiState>,
    pub surface: Surface,
}

impl Ctx {
    /// Spec 2.6: a gateway refuses requests above 1 MiB. Locally, images in
    /// chat and audio files need room.
    fn body_limit(&self) -> usize {
        match self.surface {
            Surface::Local { .. } => 64 << 20,
            Surface::Gateway => 1 << 20,
        }
    }

    /// The local surface, where closed models added in the page serve. A
    /// gateway serves others, and never passes them the person's keys.
    fn local(&self) -> bool {
        matches!(self.surface, Surface::Local { .. })
    }
}

pub(crate) async fn route(req: Request<Incoming>, ctx: &Ctx, tag: &crate::metrics::Tag) -> Reply {
    if let Surface::Local { port } = ctx.surface {
        if !host_ok(req.headers(), port) {
            return Err(error(
                StatusCode::FORBIDDEN,
                "invalid_host",
                format!("the Host header must be 127.0.0.1:{port} or [::1]:{port}"),
            ));
        }
    }
    let path = req.uri().path().to_string();
    let local_port = match ctx.surface {
        Surface::Local { port } => Some(port),
        Surface::Gateway => None,
    };
    if path == "/login" {
        // The page's sign-in exists on the local surface only.
        return match (local_port, req.method()) {
            (Some(port), &Method::GET | &Method::HEAD) => Ok(login::login(&req, &ctx.state, port)),
            (Some(_), _) => Err(error(StatusCode::METHOD_NOT_ALLOWED, "method_not_allowed", "a sign-in link is a GET")),
            (None, _) => Err(not_found()),
        };
    }
    if path == "/mcp" {
        // MCP is for programs on this computer: the local surface only.
        return match local_port {
            Some(port) => crate::mcp::serve_route(req, ctx, port).await,
            None => Err(not_found()),
        };
    }
    if path == "/metrics" {
        return crate::metrics::route(&req, ctx).await;
    }
    let is_api = path == "/v1" || path.starts_with("/v1/") || path.starts_with("/ai/");
    if !is_api {
        let mut page = static_file(req.method(), &path)?;
        if let (Some(port), "/" | "/index.html") = (local_port, path.as_str()) {
            login::drop_old_cookie(&mut page, port);
        }
        return Ok(page);
    }
    let local = local_port.is_some();
    if path.starts_with("/ai/") && !local {
        // Spec 1.5: a gateway never exposes the management API.
        return Err(not_found());
    }
    if req.method() == Method::OPTIONS {
        // A browser's check before a cross-origin request: it carries no key.
        return Ok(cors::preflight(req.headers(), &path, &ctx.state));
    }
    if path == "/ai/v1/identity" {
        return identity(&req, ctx);
    }
    // The page's session, from `Authorization: Session`: on the local
    // surface only.
    let session = local_port.and_then(|_| login::session_of(req.headers(), &ctx.state));
    if path == "/ai/v1/session" && req.method() == Method::GET {
        let owner =
            bearer(req.headers()).is_some_and(|t| constant_time_eq(t.as_bytes(), ctx.state.owner_token.as_bytes()));
        return Ok(login::session_info(session.as_ref(), owner, ctx.state.network_in_page()));
    }
    if path == "/ai/v1/session/login" {
        // Before any sign-in: the link's token is what signs in.
        let Some(port) = local_port else { return Err(not_found()) };
        if req.method() != Method::POST {
            return Err(error(StatusCode::METHOD_NOT_ALLOWED, "method_not_allowed", "a sign-in is a POST"));
        }
        let headers = req.headers().clone();
        let body = read_body(req, 4096).await?;
        return login::sign_in(&headers, &body, &ctx.state, port);
    }

    if let Some(token) = bearer(req.headers()).filter(|s| s.starts_with(ai_store::chat_grants::PREFIX)) {
        if !local
            || req.method() != Method::POST
            || path != "/v1/chat/completions"
            || req.headers().contains_key(hyper::header::ORIGIN)
        {
            return Err(error(StatusCode::FORBIDDEN, "scope_denied", "a chat grant only runs a local chat request"));
        }
        if !ctx.state.store.chat_grant_live(token).map_err(store_error)? {
            return Err(error(StatusCode::UNAUTHORIZED, "invalid_api_key", "no live chat grant"));
        }
        let key = Secret::new(token);
        return held(busy(ctx)?, chat_grants::run(req, ctx, tag, key).await);
    }
    let (caller, session) = authenticate(&req, ctx, session)?;
    if !origin_ok(req.headers(), &caller) {
        return Err(error(StatusCode::FORBIDDEN, "scope_denied", "this key may not be used from that origin"));
    }
    if path.starts_with("/ai/") && !caller.is_owner() {
        if !offer_routes::key_path(req.method(), &path) {
            return Err(error(
                StatusCode::FORBIDDEN,
                "scope_denied",
                "only the owner token may use the management API",
            ));
        }
        if !caller.may_use_sessions() {
            return Err(error(
                StatusCode::FORBIDDEN,
                "scope_denied",
                "this key may not use sessions; make a key with sessions allowed in the page's Keys screen",
            ));
        }
    }
    // A change made with the page's session needs its CSRF token and the
    // page's own Origin too. The owner token needs neither.
    if let Some(s) = &session {
        if req.method() != Method::GET && req.method() != Method::HEAD {
            login::admin_check(req.headers(), Some(s), false)?;
        }
    }

    let method = req.method().clone();
    match (&method, path.as_str()) {
        (&Method::GET, "/v1/models") => Ok(list_models(ctx, &caller)),
        (&Method::GET, p) if p.starts_with("/v1/models/") => one_model(ctx, &caller, &p["/v1/models/".len()..]),
        (&Method::POST, "/v1/chat/completions") => {
            held(busy(ctx)?, json_route(req, ctx, &caller, Route::Chat, tag).await)
        }
        (&Method::POST, "/v1/completions") => {
            held(busy(ctx)?, json_route(req, ctx, &caller, Route::Completions, tag).await)
        }
        (&Method::POST, "/v1/embeddings") => {
            held(busy(ctx)?, json_route(req, ctx, &caller, Route::Embeddings, tag).await)
        }
        (&Method::POST, "/v1/images/generations") => {
            held(busy(ctx)?, json_route(req, ctx, &caller, Route::Images, tag).await)
        }
        (&Method::POST, "/v1/audio/transcriptions") => held(busy(ctx)?, transcription(req, ctx, &caller, tag).await),
        (&Method::POST, "/v1/audio/speech") => held(busy(ctx)?, speech_route(req, ctx, &caller, tag).await),
        (&Method::GET, "/ai/v1/status") => status(ctx).await,
        (_, p) if p == "/ai/v1/update" || p.starts_with("/ai/v1/update/") => {
            let rest = p["/ai/v1/update".len()..].to_string();
            crate::update::route(req, ctx, &rest).await
        }
        (&Method::GET, "/ai/v1/network") => network::status(ctx),
        (&Method::POST, "/ai/v1/network") => setup::set_network(req, ctx).await,
        (&Method::POST, "/ai/v1/territory") => setup::set_territory(req, ctx).await,
        (&Method::POST, "/ai/v1/network/settings") => setup::set_network_settings(req, ctx).await,
        (&Method::POST, "/ai/v1/network/providers") => setup::add_provider(req, ctx).await,
        (&Method::POST, "/ai/v1/network/providers/remove") => setup::remove_provider(req, ctx).await,
        (_, p) if p.starts_with("/ai/v1/network/") => {
            let rest = p["/ai/v1/network/".len()..].to_string();
            network_offers::route(req, ctx, &rest).await
        }
        (&Method::POST, "/ai/v1/session/logout") => {
            Ok(login::logout(&ctx.state, session.as_ref(), local_port.unwrap_or(0)))
        }
        (&Method::POST, "/ai/v1/session/login-url") => Ok(login::login_url_reply(&ctx.state, local_port.unwrap_or(0))),
        (&Method::GET, "/ai/v1/chain") => chain::status(ctx),
        (&Method::GET, "/ai/v1/chain/providers") => chain::providers(ctx),
        (&Method::GET, "/ai/v1/chain/models") => chain::models(ctx).await,
        (&Method::POST, "/ai/v1/chain/draft") => chain::draft(req, ctx).await,
        (&Method::POST, "/ai/v1/chain/export") => chain::export(req, ctx).await,
        (&Method::POST, "/ai/v1/chain/submit") => chain::submit(req, ctx).await,
        (&Method::GET, "/ai/v1/chain/wallet") => chain_wallet::view(ctx).await,
        (&Method::GET, "/ai/v1/chain/channels") => crate::chain_channels::list(ctx),
        (&Method::POST, "/ai/v1/chain/wallet/create") => chain_wallet::create(req, ctx).await,
        (&Method::POST, "/ai/v1/chain/wallet/import") => chain_wallet::import(req, ctx).await,
        (&Method::POST, "/ai/v1/chain/wallet/unlock") => chain_wallet::unlock(req, ctx).await,
        (&Method::POST, "/ai/v1/chain/wallet/lock") => chain_wallet::lock_wallet(ctx).await,
        (&Method::POST, "/ai/v1/chain/wallet/send") => chain_wallet::send(req, ctx).await,
        (&Method::POST, "/ai/v1/chain/wallet/provider") => chain_wallet::provider(ctx).await,
        (&Method::GET, p) if p.starts_with("/ai/v1/chain/tx/") => {
            let id = p["/ai/v1/chain/tx/".len()..].to_string();
            chain::tx(ctx, &id).await
        }
        (&Method::GET, "/ai/v1/champions") => crate::champions::routes::list(ctx).await,
        (&Method::POST, "/ai/v1/champions") => crate::champions::routes::create(req, ctx).await,
        (method, p) if p.starts_with("/ai/v1/champions/") => {
            let rest = p["/ai/v1/champions/".len()..].to_string();
            match (method, rest.split_once('/')) {
                (&Method::GET, None) => crate::champions::routes::one(ctx, &rest).await,
                (&Method::POST, Some((address, act))) if !act.contains('/') => {
                    let (address, act) = (address.to_string(), act.to_string());
                    crate::champions::routes::act(req, ctx, &address, &act).await
                }
                _ => Err(crate::reply::not_found()),
            }
        }
        (&Method::GET, "/ai/v1/account") => account::account(ctx),
        (&Method::POST, "/ai/v1/account/draft") => account::draft(req, ctx).await,
        (&Method::GET, "/ai/v1/account/authorization") => account::signed(ctx),
        (&Method::POST, "/ai/v1/account/authorization") => account::submit(req, ctx).await,
        (&Method::POST, "/ai/v1/account/join-code") => account::join_code(req, ctx).await,
        (_, p) if p == "/ai/v1/upstreams" || p.starts_with("/ai/v1/upstreams/") => {
            let rest = p["/ai/v1/upstreams".len()..].to_string();
            upstream_routes::route(req, ctx, &rest).await
        }
        (_, p) if p == "/ai/v1/tools" || p.starts_with("/ai/v1/tools/") => {
            let rest = p["/ai/v1/tools".len()..].to_string();
            crate::tools::route(req, ctx, &rest).await
        }
        (_, p) if p == "/ai/v1/mcp" || p.starts_with("/ai/v1/mcp/") => {
            let rest = p["/ai/v1/mcp".len()..].to_string();
            crate::mcp::route(req, ctx, &rest).await
        }
        (_, p) if p == "/ai/v1/loras" || p.starts_with("/ai/v1/loras/") => {
            let rest = p["/ai/v1/loras".len()..].to_string();
            crate::loras::route(req, ctx, &rest).await
        }
        (&Method::GET, "/ai/v1/keys") => list_keys(ctx),
        (&Method::GET, "/ai/v1/chat-grants") => chat_grants::list(ctx),
        (&Method::POST, "/ai/v1/chat-grants") => chat_grants::create(req, ctx).await,
        (m, p) if p.starts_with("/ai/v1/chat-grants/") => {
            chat_grants::change(ctx, m, &p["/ai/v1/chat-grants/".len()..])
        }
        (&Method::POST, "/ai/v1/keys") => create_key(req, ctx).await,
        (&Method::DELETE, p) if p.starts_with("/ai/v1/keys/") => revoke_key(ctx, &p["/ai/v1/keys/".len()..]),
        (&Method::GET, "/ai/v1/offers") => offer_routes::list(ctx).await,
        (&Method::GET, "/ai/v1/guest") => offer_routes::guest(ctx),
        (&Method::POST, "/ai/v1/guest") => offer_routes::fetch_guest(ctx),
        (&Method::POST, p) if p.starts_with("/ai/v1/offers/") => {
            let name = p["/ai/v1/offers/".len()..].to_string();
            offer_routes::switch(req, ctx, &name).await
        }
        (&Method::GET, "/ai/v1/registry") => registry_routes::list(&req, ctx).await,
        (_, p) if p.starts_with("/ai/v1/registry/") => {
            let rest = p["/ai/v1/registry/".len()..].to_string();
            registry_routes::one(req, ctx, &rest).await
        }
        (_, p) if p == "/ai/v1/ipfs" || p.starts_with("/ai/v1/ipfs/") => {
            let rest = p["/ai/v1/ipfs".len()..].to_string();
            crate::ipfs::route(req, ctx, &rest).await
        }
        (&Method::GET, "/ai/v1/vm/sessions") => offer_routes::sessions(ctx, &caller).await,
        (&Method::POST, "/ai/v1/vm/sessions") => offer_routes::create_session(req, ctx, &caller).await,
        (_, p) if p.starts_with("/ai/v1/vm/sessions/") => {
            let rest = p["/ai/v1/vm/sessions/".len()..].to_string();
            offer_routes::session(req, ctx, &rest, &caller).await
        }
        (&Method::GET, "/ai/v1/vm/suspended") => offer_routes::suspended(ctx, &caller),
        (m, p) if p.starts_with("/ai/v1/vm/suspended/") => {
            offer_routes::forget_suspended(m, ctx, &p["/ai/v1/vm/suspended/".len()..], &caller)
        }
        (&Method::GET, "/ai/v1/vm/images") => offer_routes::images(ctx).await,
        (&Method::POST, "/ai/v1/vm/images") => offer_routes::pull_image(req, ctx).await,
        (&Method::POST, "/ai/v1/egress/sessions") => offer_routes::issue(req, ctx).await,
        (&Method::GET | &Method::POST, "/ai/v1/egress/routes") => offer_routes::egress_routes(req, ctx).await,
        (&Method::DELETE, p) if p.starts_with("/ai/v1/egress/routes/") => {
            offer_routes::remove_route(ctx, &p["/ai/v1/egress/routes/".len()..])
        }
        (m, p) if p.starts_with("/ai/v1/egress/sessions/") => {
            offer_routes::egress_session(m, ctx, &p["/ai/v1/egress/sessions/".len()..], &caller).await
        }
        _ => Err(not_found()),
    }
}

fn static_file(method: &Method, path: &str) -> Reply {
    if method != Method::GET && method != Method::HEAD {
        return Err(error(StatusCode::METHOD_NOT_ALLOWED, "method_not_allowed", "the page only answers GET"));
    }
    let asset = ai_web::asset(path).ok_or_else(not_found)?;
    let mut r = with_type(StatusCode::OK, asset.content_type, Bytes::from_static(asset.bytes));
    let h = r.headers_mut();
    h.insert(CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    // A meta tag can't stop framing; only a header can.
    h.insert("content-security-policy", HeaderValue::from_static("frame-ancestors 'none'"));
    h.insert("x-content-type-options", HeaderValue::from_static("nosniff"));
    h.insert("x-frame-options", HeaderValue::from_static("DENY"));
    h.insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    Ok(r)
}

fn identity(req: &Request<Incoming>, ctx: &Ctx) -> Reply {
    let challenge = req
        .uri()
        .query()
        .unwrap_or("")
        .split('&')
        .find_map(|kv| kv.strip_prefix("challenge="))
        .and_then(parse_challenge)
        .ok_or_else(|| bad_request("challenge must be 64 hex digits"))?;
    Ok(json(StatusCode::OK, &json!({"api": API_VERSION, "hmac": identity_hmac(&ctx.state.owner_token, &challenge)})))
}

/// Who is calling: a key in `Authorization: Bearer`, else the page's
/// session, which acts as the owner. The session comes back only when it
/// is what authenticated the request.
fn authenticate(
    req: &Request<Incoming>,
    ctx: &Ctx,
    session: Option<SessionRef>,
) -> Result<(Caller, Option<SessionRef>), Response<Body>> {
    let unauthorized = |m: &str| error(StatusCode::UNAUTHORIZED, "invalid_api_key", m);
    let Some(token) = bearer(req.headers()) else {
        return match session {
            Some(s) => Ok((Caller::Owner, Some(s))),
            None if matches!(ctx.surface, Surface::Local { .. }) => Err(unauthorized(
                "send Authorization: Bearer <key>, or sign in: run 6529-ai-cli open, or open the link in run/login-url in the service's data folder",
            )),
            None => Err(unauthorized("send Authorization: Bearer <key>")),
        };
    };
    // Spec 2.6: a gateway takes only the keys its operator issued.
    if matches!(ctx.surface, Surface::Local { .. })
        && constant_time_eq(token.as_bytes(), ctx.state.owner_token.as_bytes())
    {
        return Ok((Caller::Owner, None));
    }
    match ctx.state.store.check_key(token, ai_store::now_unix()) {
        Ok(Some(k)) => Ok((Caller::Key(k), None)),
        Ok(None) => Err(unauthorized("the key is unknown, revoked or expired")),
        Err(e) => {
            log::error!("key check failed: {e}");
            Err(error(StatusCode::INTERNAL_SERVER_ERROR, "server_error", "the key store failed"))
        }
    }
}

pub(crate) async fn read_body(req: Request<Incoming>, limit: usize) -> Result<Bytes, Response<Body>> {
    let too_big =
        || error(StatusCode::PAYLOAD_TOO_LARGE, "request_too_large", format!("the request is over {} bytes", limit));
    // A client still sending when the error goes out sees a reset connection,
    // not the error. So a body somewhat over the limit is read and dropped
    // before the answer; one far over it is cut off at once.
    let drain_cap = limit.saturating_mul(8).max(8 << 20);
    let declared = req.headers().get(CONTENT_LENGTH).and_then(|v| v.to_str().ok()).and_then(|v| v.parse().ok());
    if declared.is_some_and(|n: usize| n > drain_cap) {
        return Err(too_big());
    }
    let mut body = req.into_body();
    let mut buf = Vec::with_capacity(declared.unwrap_or(0).min(limit));
    let mut total = 0usize;
    while let Some(frame) = body.frame().await {
        let frame = frame.map_err(|e| bad_request(format!("cannot read the request: {e}")))?;
        if let Ok(data) = frame.into_data() {
            total += data.len();
            if total <= limit {
                buf.extend_from_slice(&data);
            } else if total > drain_cap {
                break;
            }
        }
    }
    if total > limit {
        return Err(too_big());
    }
    Ok(Bytes::from(buf))
}

fn owned_by(h: &EngineHandle) -> &'static str {
    if h.is_upstream() {
        "upstream"
    } else {
        "local"
    }
}

fn model_json(h: &EngineHandle) -> Value {
    let s = h.status();
    json!({
        "id": h.model_id,
        "object": "model",
        "created": s.since,
        "owned_by": owned_by(h),
        "modality": h.modality,
        "capabilities": h.capabilities,
        "state": s.state.as_str(),
        // The context its engine runs with, when the service set one; the
        // page sizes a step's reply from it.
        "context_length": s.context,
    })
}

/// A closed model added in the page, named so the reader sees whose it
/// is: `upstream` names the company. `retired` says the company's list no
/// longer holds it, so a chat with it may fail.
fn upstream_json(m: &upstreams::Listed) -> Value {
    let capabilities: Vec<&str> =
        [("vision", m.vision), ("tools", m.tools)].iter().filter(|(_, on)| *on).map(|(c, _)| *c).collect();
    json!({
        "id": m.model_id,
        "object": "model",
        "created": m.added_at,
        "owned_by": "upstream",
        "modality": Modality::Chat,
        "capabilities": capabilities,
        "state": "ready",
        "upstream": m.company,
        "retired": m.retired,
    })
}

/// The closed models added in the page that the caller may use: on the
/// local surface only.
fn upstream_models(ctx: &Ctx, caller: &Caller) -> Vec<upstreams::Listed> {
    if !ctx.local() {
        return Vec::new();
    }
    ctx.state.upstreams.models().into_iter().filter(|m| caller.allows_model(&m.model_id)).collect()
}

/// The models here first, then the closed models, then the network's.
fn list_models(ctx: &Ctx, caller: &Caller) -> Response<Body> {
    let mut data: Vec<Value> =
        ctx.state.engines.handles().iter().filter(|h| caller.allows_model(&h.model_id)).map(model_json).collect();
    data.extend(upstream_models(ctx, caller).iter().map(upstream_json));
    data.extend(network::models_json(ctx, caller));
    json(StatusCode::OK, &json!({"object": "list", "data": data}))
}

fn one_model(ctx: &Ctx, caller: &Caller, id: &str) -> Reply {
    match ctx.state.engines.find(id) {
        Some(h) if caller.allows_model(id) => Ok(json(StatusCode::OK, &model_json(&h))),
        Some(_) => Err(model_not_found(id)),
        None => match upstream_models(ctx, caller).into_iter().find(|m| m.model_id == id) {
            Some(m) => Ok(json(StatusCode::OK, &upstream_json(&m))),
            None => {
                network::one_model(ctx, caller, id).map(|m| json(StatusCode::OK, &m)).ok_or_else(|| model_not_found(id))
            }
        },
    }
}

fn model_not_found(id: &str) -> Response<Body> {
    error(StatusCode::NOT_FOUND, "model_not_found", format!("no model named {id}"))
}

/// The engine for `model`, if the caller may use it and it takes requests now.
fn pick(
    ctx: &Ctx,
    caller: &Caller,
    model: &str,
    modality: Modality,
) -> Result<(EngineHandle, EngineStatus), Response<Body>> {
    let handle = ctx.state.engines.find(model).filter(|h| h.modality == modality).ok_or_else(|| {
        let what = match modality {
            Modality::Chat => "chat",
            Modality::Embeddings => "embeddings",
            Modality::Image => "image",
            Modality::SpeechToText => "speech-to-text",
            Modality::TextToSpeech => "text-to-speech",
        };
        error(StatusCode::NOT_FOUND, "model_not_found", format!("no {what} model named {model}"))
    })?;
    if !caller.allows_model(model) {
        return Err(error(StatusCode::FORBIDDEN, "scope_denied", format!("this key may not use {model}")));
    }
    let status = handle.status();
    if !status.state.accepts_requests() || status.base_url.is_none() {
        let mut msg = format!("{model} takes no requests now (state: {})", status.state);
        if let Some(d) = &status.detail {
            msg.push_str(&format!(": {d}"));
        }
        return Err(error(StatusCode::SERVICE_UNAVAILABLE, "no_provider", msg));
    }
    Ok((handle, status))
}

/// Chat, completions, embeddings and images: JSON in, forwarded by model,
/// to an engine here or to the network.
async fn json_route(
    req: Request<Incoming>,
    ctx: &Ctx,
    caller: &Caller,
    route: Route,
    tag: &crate::metrics::Tag,
) -> Reply {
    let body = read_body(req, ctx.body_limit()).await?;
    let mut value: Value =
        serde_json::from_slice(&body).map_err(|e| bad_request(format!("the body is not JSON: {e}")))?;
    let model =
        value.get("model").and_then(Value::as_str).ok_or_else(|| bad_request("the request needs a model"))?.to_string();
    // The counters name a model only once it is one this computer knows.
    if ctx.state.engines.find(&model).is_some() {
        tag.model(&model);
    }
    // LoRAs are the owner's files on this computer: they apply on its own
    // API to the image models it serves, and never reach the network or a
    // gateway's callers.
    let lora_asked = if route == Route::Images { loras::asked(&value).map_err(bad_request)? } else { Vec::new() };
    if !lora_asked.is_empty() && !ctx.local() {
        return Err(lora_not_local("LoRAs apply on this computer's own API, and a gateway serves others"));
    }
    let tier = network::tier_asked(&value)?;
    if tier != network::TierAsked::Network && ctx.local() && ctx.state.engines.find(&model).is_none() {
        if let Some(target) = ctx.state.upstreams.find(&model) {
            tag.model(&model);
            if !caller.allows_model(&model) {
                return Err(error(StatusCode::FORBIDDEN, "scope_denied", format!("this key may not use {model}")));
            }
            if route != Route::Chat {
                return Err(bad_request(format!(
                    "{model} is a closed model added in Settings; it takes /v1/chat/completions only"
                )));
            }
            return upstream_routes::chat(ctx, target, value).await;
        }
    }
    if let Some(net) = network::takes(ctx, &model, route, tier)? {
        tag.model(&model);
        if !lora_asked.is_empty() {
            return Err(lora_not_local(&format!(
                "{model} is served on the network, and LoRAs stay on this computer: they apply to the image models it serves"
            )));
        }
        return network::forward(caller, net, route, value, None).await;
    }
    let api_path = route.path();
    let (handle, status) = pick(ctx, caller, &model, network::modality_of(route))?;
    let base = status.base_url.clone().unwrap_or_default();
    if handle.engine == ai_types::Engine::PyTorch && !lora_asked.is_empty() {
        return Err(bad_request(format!("{model} runs its own code on PyTorch, and takes no LoRAs")));
    }
    if handle.is_upstream() && !lora_asked.is_empty() {
        return Err(lora_not_local(&format!(
            "{model} is served by a company's API, and LoRAs apply to models this computer runs"
        )));
    }
    if handle.is_upstream() {
        if let Some(obj) = value.as_object_mut() {
            // OpenAI refuses fields it doesn't know.
            obj.remove("x6529");
            if let Some(name) = &status.upstream_model {
                obj.insert("model".into(), Value::String(name.clone()));
            }
        }
        let body = serde_json::to_vec(&value).map_err(|e| bad_request(e.to_string()))?;
        let url = format!("{base}/{api_path}");
        forward(ctx, &handle, &url, status.auth.as_ref(), "application/json", Bytes::from(body)).await
    } else {
        // A local engine gets the client's bytes as they came, but for an
        // image: its prompt is checked for blocks that name files, and its
        // body written anew with the LoRAs it asked for (loras.rs).
        let body = if route == Route::Images {
            let uses = loras::uses(&ctx.state.loras, &lora_asked, &model)?;
            loras::engine_body(value, &uses).map_err(bad_request)?
        } else {
            body
        };
        let url = format!("{base}/v1/{api_path}");
        let reply = send(ctx, &handle, &url, status.auth.as_ref(), "application/json", body).await;
        let images = route == Route::Images;
        Ok(stream_back(unless_gpu_fault(&handle, status.gpu_faults, reply, images).await?))
    }
}

fn lora_not_local(why: &str) -> Response<Body> {
    error(StatusCode::BAD_REQUEST, "lora_not_local", why)
}

/// How long a failed reply from a local engine waits for the engine's
/// output to say whether its GPU failed. The output and the reply come
/// through different pipes, so either can arrive first.
const FAULT_WAIT: Duration = Duration::from_millis(500);

/// A local engine's reply, unless the request failed because the engine's
/// GPU ran out of memory or failed while it ran. The engine then sends a
/// bare HTTP 500, such as sd-server's `{"error":"generate_image returned
/// no results"}`, or no answer once it is stopped; this answers with what
/// happened instead, and the supervisor starts the engine again.
/// `faults_before` is the engine's count of GPU faults when the request
/// went out.
///
/// With `even_ok`, for an image, a reply that came back fine waits for the
/// fault the same way. On an M1, sd-server's last step met Metal's
/// "Insufficient Memory", and sd-server still answered 200 with a black
/// picture, while its output said why. That answer is refused for the
/// out-of-memory error too. Each image waits up to `FAULT_WAIT` more for
/// it; an image takes seconds to minutes.
async fn unless_gpu_fault(
    handle: &EngineHandle,
    faults_before: u32,
    reply: Result<reqwest::Response, Response<Body>>,
    even_ok: bool,
) -> Result<reqwest::Response, Response<Body>> {
    if !even_ok && reply.as_ref().is_ok_and(|r| !r.status().is_server_error()) {
        return reply;
    }
    let s = handle.wait_for(FAULT_WAIT, |s| s.gpu_faults > faults_before).await;
    if s.gpu_faults <= faults_before {
        return reply;
    }
    // The fault stays set until the engine starts again, which takes longer
    // than the grace and the pause before it.
    let fault = s.fault.unwrap_or(GpuFault::GpuFailed);
    log::warn!("{}: a request failed on a GPU fault ({})", handle.model_id, fault.code());
    Err(error(StatusCode::SERVICE_UNAVAILABLE, fault.code(), fault.error_message(handle.modality)))
}

/// An inference request in flight, for automatic updates' safe gap
/// (`docs/updates.md`, section 7.2).
fn busy(ctx: &Ctx) -> Result<ai_engines::ActivityGuard, Response<Body>> {
    ctx.state.engines.activity().try_begin().ok_or_else(|| error(StatusCode::SERVICE_UNAVAILABLE, "updating", UPDATING))
}

pub(crate) const UPDATING: &str = "6529 AI is updating. Try again in a moment.";

/// The reply, holding `guard` until its body's last byte or until the
/// client goes: a streamed reply counts as in flight while it streams.
fn held(guard: ai_engines::ActivityGuard, reply: Reply) -> Reply {
    reply.map(|r| {
        r.map(|b| {
            b.map_frame(move |f| {
                let _ = &guard;
                f
            })
            .boxed_unsync()
        })
    })
}

/// Sends a request on with only the headers it needs. Nothing of the
/// client's is copied, so its key, cookies and any other credentials never
/// reach an engine or an upstream; the engine's or upstream's own key goes
/// instead.
async fn forward(
    ctx: &Ctx,
    handle: &EngineHandle,
    url: &str,
    auth: Option<&Secret>,
    content_type: &str,
    body: Bytes,
) -> Reply {
    Ok(stream_back(send(ctx, handle, url, auth, content_type, body).await?))
}

async fn send(
    ctx: &Ctx,
    handle: &EngineHandle,
    url: &str,
    auth: Option<&Secret>,
    content_type: &str,
    body: Bytes,
) -> Result<reqwest::Response, Response<Body>> {
    let client = if handle.is_upstream() { &ctx.state.upstream_client } else { &ctx.state.local_client };
    let mut rb = client.post(url).header(CONTENT_TYPE, content_type).body(body);
    if let Some(k) = auth {
        rb = rb.bearer_auth(k.expose());
    }
    rb.send().await.map_err(|e| {
        log::warn!("{}: no answer: {e}", handle.model_id);
        error(StatusCode::SERVICE_UNAVAILABLE, "no_provider", format!("{} did not answer", handle.model_id))
    })
}

/// The engine's reply, streamed to the client as it arrives: Server-Sent
/// Events pass through chunk by chunk, unchanged.
pub(crate) fn stream_back(resp: reqwest::Response) -> Response<Body> {
    let resp: Response<reqwest::Body> = resp.into();
    let (parts, body) = resp.into_parts();
    let mut out = Response::new(body.map_err(|e| Box::new(e) as BoxError).boxed_unsync());
    *out.status_mut() = parts.status;
    for name in [CONTENT_TYPE, CACHE_CONTROL] {
        if let Some(v) = parts.headers.get(&name) {
            out.headers_mut().insert(name, v.clone());
        }
    }
    out
}

/// OpenAI's transcription form, translated for whisper-server's /inference,
/// or passed to an upstream with its model name.
async fn transcription(req: Request<Incoming>, ctx: &Ctx, caller: &Caller, tag: &crate::metrics::Tag) -> Reply {
    let content_type = req.headers().get(CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    let boundary =
        multipart::boundary(&content_type).ok_or_else(|| bad_request("send the audio as multipart/form-data"))?;
    let body = read_body(req, ctx.body_limit()).await?;
    let parts = multipart::parse(&body, &boundary).map_err(bad_request)?;
    let field = |name: &str| parts.iter().find(|p| p.name == name);
    let text = |name: &str| field(name).and_then(Part::as_text).map(str::to_string);
    let model = text("model").ok_or_else(|| bad_request("the form needs a model"))?;
    if field("file").is_none() {
        return Err(bad_request("the form needs a file"));
    }
    if ctx.state.engines.find(&model).is_some() {
        tag.model(&model);
    }
    if let Some(net) = network::takes(ctx, &model, Route::Transcriptions, network::TierAsked::Auto)? {
        tag.model(&model);
        let (request, upload) = speech::call_of(&parts).map_err(bad_request)?;
        return network::forward(caller, net, Route::Transcriptions, request, Some(upload)).await;
    }
    let (handle, status) = pick(ctx, caller, &model, Modality::SpeechToText)?;
    let base = status.base_url.clone().unwrap_or_default();

    if handle.is_upstream() {
        let (ct, body) = multipart::build(&speech::upstream_form(&parts, status.upstream_model.as_deref()));
        let url = format!("{base}/audio/transcriptions");
        return forward(ctx, &handle, &url, status.auth.as_ref(), &ct, Bytes::from(body)).await;
    }

    let (format, out) = speech::whisper_form(&parts).map_err(bad_request)?;
    let (ct, body) = multipart::build(&out);
    let url = format!("{base}/inference");
    let reply = send(ctx, &handle, &url, None, &ct, Bytes::from(body)).await;
    let mut reply = unless_gpu_fault(&handle, status.gpu_faults, reply, false).await?;
    if speech::whisper_format(&format) != Ok("json") {
        return Ok(stream_back(reply));
    }
    let ok = reply.status().is_success();
    let broke = |e: reqwest::Error| {
        error(StatusCode::BAD_GATEWAY, "provider_refused", format!("the engine's reply broke off: {e}"))
    };
    let mut bytes = Vec::new();
    while let Some(chunk) = reply.chunk().await.map_err(broke)? {
        if bytes.len() + chunk.len() > 16 << 20 {
            return Err(error(StatusCode::BAD_GATEWAY, "provider_refused", "the engine's reply is too long"));
        }
        bytes.extend_from_slice(&chunk);
    }
    match speech::whisper_answer(&format, ok, &bytes) {
        Ok((ct, body)) => Ok(with_type(StatusCode::OK, ct, body)),
        Err(why) => Err(error(StatusCode::BAD_GATEWAY, "provider_refused", why)),
    }
}

/// OpenAI's speech request. An upstream gets it as it came, under its own
/// model name. llama-server gets one `/tts` request for each piece of the
/// text, in turn, in the voice [`speak::voice_for`] picks, and the client
/// gets their audio joined into one reply. Speech goes to no provider on
/// the network.
async fn speech_route(req: Request<Incoming>, ctx: &Ctx, caller: &Caller, tag: &crate::metrics::Tag) -> Reply {
    let body = read_body(req, ctx.body_limit()).await?;
    let asked = SpeechRequest::parse(&body).map_err(bad_request)?;
    if ctx.state.engines.find(&asked.model).is_some() {
        tag.model(&asked.model);
    }
    let (handle, status) = pick(ctx, caller, &asked.model, Modality::TextToSpeech)?;
    let base = status.base_url.clone().unwrap_or_default();
    if handle.is_upstream() {
        let body = SpeechRequest::upstream_body(&body, status.upstream_model.as_deref()).map_err(bad_request)?;
        let url = format!("{base}/audio/speech");
        return forward(ctx, &handle, &url, status.auth.as_ref(), "application/json", Bytes::from(body)).await;
    }
    let format = asked.local_format().map_err(bad_request)?;
    let refused = |why: String| error(StatusCode::BAD_GATEWAY, "provider_refused", why);
    let props = engine_get(ctx, &handle, &format!("{base}/props"), status.auth.as_ref()).await?;
    let voice = speak::voice_for(asked.voice.as_deref(), &speak::voices_of(&props)).map_err(bad_request)?;
    // One budget for the whole reply: each piece may take what the pieces
    // before it left, and a WAV header's few bytes more.
    let too_long = || format!("the audio comes to more than the {} bytes one reply holds", speak::MAX_AUDIO_BYTES);
    let mut left = speak::MAX_AUDIO_BYTES;
    let mut audio = Vec::new();
    for piece in speak::pieces(&asked.input, speak::PIECE_CHARS) {
        let body = Bytes::from(speak::engine_body(&piece, voice.as_deref()));
        let reply = send(ctx, &handle, &format!("{base}/tts"), status.auth.as_ref(), "application/json", body).await;
        let reply = unless_gpu_fault(&handle, status.gpu_faults, reply, false).await?;
        let ok = reply.status().is_success();
        let mut bytes = read_reply(reply, left + 4096).await.map_err(refused)?;
        if !ok {
            let why = serde_json::from_slice::<Value>(&bytes)
                .ok()
                .and_then(|v| v.pointer("/error/message").and_then(Value::as_str).map(str::to_string))
                .unwrap_or_else(|| String::from_utf8_lossy(&bytes).into_owned());
            let why: String = why.chars().take(300).collect();
            return Err(refused(format!("the speech engine refused: {why}")));
        }
        let (rate, data) = speak::wav_data(&bytes).map_err(refused)?;
        left = left.checked_sub(data.len()).ok_or_else(|| refused(too_long()))?;
        bytes.truncate(data.end);
        bytes.drain(..data.start);
        // What the budget counts is all a piece keeps.
        bytes.shrink_to_fit();
        audio.push((rate, bytes));
    }
    let (rate, samples) = speak::join(&audio).map_err(refused)?;
    let (ct, bytes) = speak::reply(format, rate, samples);
    Ok(with_type(StatusCode::OK, &ct, bytes))
}

/// A local engine's JSON for a GET, such as llama-server's `/props`, with
/// the engine's own key.
async fn engine_get(
    ctx: &Ctx,
    handle: &EngineHandle,
    url: &str,
    auth: Option<&Secret>,
) -> Result<Value, Response<Body>> {
    let mut rb = ctx.state.local_client.get(url);
    if let Some(k) = auth {
        rb = rb.bearer_auth(k.expose());
    }
    let unavailable = |why: String| {
        log::warn!("{}: {why}", handle.model_id);
        error(StatusCode::SERVICE_UNAVAILABLE, "no_provider", format!("{} did not answer", handle.model_id))
    };
    let reply = rb.send().await.map_err(|e| unavailable(format!("no answer: {e}")))?;
    if !reply.status().is_success() {
        return Err(unavailable(format!("GET {url} answered {}", reply.status())));
    }
    let bytes = read_reply(reply, 1 << 20).await.map_err(unavailable)?;
    serde_json::from_slice(&bytes).map_err(|e| unavailable(format!("GET {url} answered with no JSON: {e}")))
}

/// An engine's whole reply, refused past `most` bytes.
async fn read_reply(mut reply: reqwest::Response, most: usize) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    while let Some(chunk) = reply.chunk().await.map_err(|e| format!("the engine's reply broke off: {e}"))? {
        if bytes.len() + chunk.len() > most {
            return Err(format!("the engine's reply is longer than {most} bytes"));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

async fn status(ctx: &Ctx) -> Reply {
    let engines: Vec<EngineReply> = ctx
        .state
        .engines
        .handles()
        .iter()
        .map(|h| {
            let s = h.status();
            EngineReply {
                model: h.model_id.clone(),
                modality: h.modality,
                engine: h.engine,
                owned_by: owned_by(h),
                state: s.state,
                detail: s.detail,
                url: s.base_url,
                pid: s.pid,
                restarts: s.restarts,
                since: s.since,
            }
        })
        .collect();
    let ready: Vec<String> =
        ctx.state.engines.handles().into_iter().filter(|h| h.state().accepts_requests()).map(|h| h.model_id).collect();
    // Probing reads the machine and may block; it runs off the async threads.
    let (machine, suggestions) = tokio::task::spawn_blocking(|| {
        let p = ai_probe::probe();
        let s = ai_probe::suggest(&p);
        (p, s)
    })
    .await
    .map_err(|e| error(StatusCode::INTERNAL_SERVER_ERROR, "server_error", format!("probe failed: {e}")))?;
    Ok(json(
        StatusCode::OK,
        &StatusReply {
            version: env!("CARGO_PKG_VERSION"),
            api: API_VERSION,
            mode: ctx.state.mode,
            pid: std::process::id(),
            uptime_seconds: ctx.state.started.elapsed().as_secs(),
            engines,
            models: ready,
            machine,
            suggestions,
        },
    ))
}

fn store_error(e: StoreError) -> Response<Body> {
    match e {
        StoreError::Invalid(m) => bad_request(m),
        StoreError::NotFound => error(StatusCode::NOT_FOUND, "not_found", "no such key"),
        StoreError::Sqlite(e) => {
            log::error!("store: {e}");
            error(StatusCode::INTERNAL_SERVER_ERROR, "server_error", "the key store failed")
        }
    }
}

fn list_keys(ctx: &Ctx) -> Reply {
    let keys = ctx.state.store.list_keys().map_err(store_error)?;
    Ok(json(StatusCode::OK, &List::new(keys)))
}

/// `POST /ai/v1/keys`. No models means every model.
#[derive(Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CreateKey {
    name: String,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    models: Option<Vec<String>>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional = nullable))]
    origins: Vec<String>,
    #[cfg_attr(test, ts(optional))]
    expires_at: Option<i64>,
    #[cfg_attr(test, ts(optional))]
    expires_in_days: Option<i64>,
    /// Whether the key may start VM and hosting sessions here and use
    /// them; it reaches only the sessions it started.
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    sessions: Option<bool>,
    /// Whether the key may use this computer's tools over MCP, at `/mcp`.
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    mcp: Option<bool>,
    /// Whether the key may read `GET /metrics`. A key for that alone may
    /// give an empty model list, which allows no model.
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    metrics: Option<bool>,
}

const DEFAULT_KEY_DAYS: i64 = 30;

async fn create_key(req: Request<Incoming>, ctx: &Ctx) -> Reply {
    let body = read_body(req, 64 << 10).await?;
    let c: CreateKey = serde_json::from_slice(&body).map_err(|e| bad_request(format!("bad key request: {e}")))?;
    let now = ai_store::now_unix();
    let expires_at = match (c.expires_at, c.expires_in_days) {
        (Some(_), Some(_)) => return Err(bad_request("give expiresAt or expiresInDays, not both")),
        (Some(t), None) => t,
        (None, days) => now + days.unwrap_or(DEFAULT_KEY_DAYS).clamp(0, 10_000) * 86_400,
    };
    let made = ctx
        .state
        .store
        .create_key_with_metrics(
            NewKey {
                name: c.name,
                models: c.models,
                origins: c.origins,
                expires_at,
                sessions: c.sessions.unwrap_or(false),
                mcp: c.mcp.unwrap_or(false),
            },
            c.metrics.unwrap_or(false),
            now,
        )
        .map_err(store_error)?;
    log::info!("made key {} ({})", made.info.id, made.info.name);
    Ok(json(StatusCode::CREATED, &CreatedKeyReply { info: made.info, key: made.key }))
}

fn revoke_key(ctx: &Ctx, id: &str) -> Reply {
    let id: i64 = id.parse().map_err(|_| bad_request("a key id is a number"))?;
    let key = ctx.state.store.revoke_key(id, ai_store::now_unix()).map_err(store_error)?;
    log::info!("revoked key {} ({})", key.id, key.name);
    Ok(json(StatusCode::OK, &key))
}

/// How long a response's headers may take; streams then run as long as they
/// run.
pub(crate) const HEADER_READ_TIMEOUT: Duration = Duration::from_secs(30);
