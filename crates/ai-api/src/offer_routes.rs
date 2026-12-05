//! The management routes for the offers: their states, turning each on and
//! off, and what IPFS, VMs and internet access need to be used end to end
//! on one machine.

// Handlers return a response either way; see routes.rs.
#![allow(clippy::result_large_err)]

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use ai_egress::{ClientId, ClientPolicy, Inject, NewRoute, RegisterError, RouteError, RouteName, Secret};
use ai_host::{ExecRequest, HostError, SessionId};
use ai_types::{Offer, OfferState, OfferStatus};
use hyper::body::Incoming;
use hyper::{Method, Request, Response, StatusCode};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::auth::Caller;
use crate::offers::{
    api_name, config_name, describe, CreateSession, EgressOffer, HostFail, HostOffer, InternetChange, Offers,
    SANDBOXES_LINUX_ONLY,
};
use crate::replies::{
    EgressEndedReply, EgressRecordsReply, HostReply, InternetAccessReply, IpfsReply, List, OffersReply,
};
use crate::reply::{bad_request, error, json, not_found, Body, Reply};
use crate::routes::{read_body, Ctx};

const JSON_LIMIT: usize = 1 << 20;

/// How long `POST /ai/v1/offers/{offer}` waits for a start to finish before
/// it answers with the offer as it stands. A model that downloads takes
/// longer; the offer then answers `starting`.
const SETTLE_WAIT: Duration = Duration::from_secs(10);

/// How long `DELETE /ai/v1/egress/sessions/{id}` waits for the records of
/// the connections it closed before it answers with the records' head.
const RECORDS_WAIT: Duration = Duration::from_secs(5);

async fn body<T: serde::de::DeserializeOwned>(req: Request<Incoming>, what: &str) -> Result<T, Response<Body>> {
    let bytes = read_body(req, JSON_LIMIT).await?;
    let bytes = if bytes.iter().all(u8::is_ascii_whitespace) { &b"{}"[..] } else { &bytes[..] };
    serde_json::from_slice(bytes).map_err(|e| bad_request(format!("bad {what}: {e}")))
}

/// The answer when an offer's pieces aren't there: why, in its state's words.
fn unavailable(ctx: &Ctx, offer: Offer) -> Response<Body> {
    let name = config_name(offer);
    let msg = match ctx.state.offers.state(offer) {
        OfferState::Off => format!(
            "the {name} offer is off; turn it on in the page's Provider screen, or with POST /ai/v1/offers/{}",
            api_name(offer)
        ),
        OfferState::Starting { .. } => format!("the {name} offer is still starting"),
        OfferState::Stopping { .. } => format!("the {name} offer is stopping"),
        OfferState::Failed { reason } => format!("the {name} offer failed: {reason}"),
        OfferState::Running { .. } => format!("the {name} offer is not ready"),
    };
    error(StatusCode::SERVICE_UNAVAILABLE, "offer_unavailable", msg)
}

fn egress(ctx: &Ctx) -> Result<Arc<EgressOffer>, Response<Body>> {
    ctx.state.offers.egress().ok_or_else(|| unavailable(ctx, Offer::InternetAccess))
}

fn host(ctx: &Ctx) -> Result<Arc<HostOffer>, Response<Body>> {
    if let Some(host) = ctx.state.offers.host() {
        return Ok(host);
    }
    if !sandboxes_here() {
        return Err(error(StatusCode::NOT_IMPLEMENTED, "not_supported", SANDBOXES_LINUX_ONLY));
    }
    ctx.state.offers.host().ok_or_else(|| {
        // Whichever of the two is on says why.
        let offer = match ctx.state.offers.state(Offer::Vm) {
            OfferState::Off => Offer::Hosting,
            _ => Offer::Vm,
        };
        unavailable(ctx, offer)
    })
}

/// Whether sandboxes run on this system: Linux, macOS and Windows.
/// Elsewhere the session routes say so in [`SANDBOXES_LINUX_ONLY`]'s words,
/// unless something set up sessions anyway, as the tests do with a
/// stand-in backend.
fn sandboxes_here() -> bool {
    cfg!(any(target_os = "linux", target_os = "macos", windows))
}

/// While inference runs, its state is its engines'.
fn inference_state(ctx: &Ctx) -> OfferState {
    let configured = ctx.state.offers.state(Offer::Inference);
    if !matches!(configured, OfferState::Running { .. } | OfferState::Starting { .. }) {
        return configured;
    }
    let handles = ctx.state.engines.handles();
    let ready = handles.iter().filter(|h| h.state().accepts_requests()).count();
    let failed: Vec<String> = handles
        .iter()
        .filter(|h| h.state() == ai_engines::EngineState::Failed)
        .map(|h| format!("{}: {}", h.model_id, h.status().detail.unwrap_or_default()))
        .collect();
    let detail = Some(format!("{ready} of {} models ready", handles.len()));
    if ready > 0 {
        OfferState::Running { detail }
    } else if !handles.is_empty() && failed.len() == handles.len() {
        OfferState::Failed { reason: failed.join("; ") }
    } else {
        OfferState::Starting { detail }
    }
}

/// `GET /ai/v1/offers`: the machine, ai-probe's suggestions, each offer's
/// state, and the guard's.
pub(crate) async fn list(ctx: &Ctx) -> Reply {
    let (machine, suggestions) = tokio::task::spawn_blocking(|| {
        let p = ai_probe::probe();
        let s = ai_probe::suggest(&p);
        (p, s)
    })
    .await
    .map_err(|e| error(StatusCode::INTERNAL_SERVER_ERROR, "server_error", format!("probe failed: {e}")))?;
    let offers = Offer::ALL.iter().map(|&offer| OfferStatus { offer, state: state_of(ctx, offer) }).collect();
    let ipfs = ctx.state.offers.ipfs().map(|i| IpfsReply {
        gateway: i.serving.gateway.to_string(),
        announce: i.announce,
        limit_bytes: i.pinner.limit(),
        free_bytes: i.pinner.free_bytes(),
        pins: i.pinner.list().records().len(),
    });
    let host = ctx.state.offers.host().map(|h| HostReply {
        offers: h.offers(),
        proxy: h.proxy().to_string(),
        vm_sessions: h.sessions_of(Offer::Vm),
        hosting_sessions: h.sessions_of(Offer::Hosting),
        gpu: h.gpus().reply(),
    });
    let egress = ctx.state.offers.egress().map(|e| InternetAccessReply {
        listen: e.listen.to_string(),
        sessions_listen: e.sessions_listen.map(|a| a.to_string()),
        clients: e.egress.clients().len(),
    });
    Ok(json(
        StatusCode::OK,
        &OffersReply {
            model_budget: machine.model_budget(),
            machine,
            suggestions,
            offers,
            ipfs,
            host,
            internet_access: egress,
            guard: ctx.state.offers.guard(),
            territory: ctx.state.offers.registry().map(|r| r.territory()),
            guest: ctx.state.offers.guest_view(),
        },
    ))
}

/// `GET /ai/v1/guest`: the Linux guest sessions boot here, and where it
/// stands.
pub(crate) fn guest(ctx: &Ctx) -> Reply {
    let view = ctx.state.offers.guest_view().ok_or_else(no_guest)?;
    Ok(json(StatusCode::OK, &view))
}

fn no_guest() -> Response<Body> {
    error(StatusCode::NOT_FOUND, "not_found", "this computer's sessions boot no Linux guest of 6529's")
}

/// `POST /ai/v1/guest`: the person agrees to download the Linux guest, and
/// its replacements in later builds, and the download starts in a task of
/// its own. The answer is the guest's state then; `GET /ai/v1/guest` and
/// the offers follow it.
pub(crate) fn fetch_guest(ctx: &Ctx) -> Reply {
    let offers = &ctx.state.offers;
    let guest = offers.guest().ok_or_else(no_guest)?;
    guest.accept().map_err(|e| error(StatusCode::INTERNAL_SERVER_ERROR, "server_error", e))?;
    if guest.ready().is_none() {
        guest.begin();
        let (registry, ipfs, task) = (offers.registry(), offers.ipfs(), guest.clone());
        tokio::spawn(async move {
            // The outcome is in the guest's state; the task logs it too.
            let _ = task.ensure(registry.as_deref(), ipfs).await;
        });
    }
    Ok(json(StatusCode::OK, &offers.guest_view().ok_or_else(no_guest)?))
}

fn state_of(ctx: &Ctx, offer: Offer) -> OfferState {
    match offer {
        Offer::Inference => inference_state(ctx),
        _ => ctx.state.offers.state(offer),
    }
}

/// `POST /ai/v1/offers/{offer}`.
#[derive(Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub(crate) struct OfferSwitchBody {
    enabled: bool,
}

/// `POST /ai/v1/offers/{offer}`: turns the offer on or off, keeps the
/// choice for the next start, and answers with the offer's state once it
/// has stopped, started or failed, or after `SETTLE_WAIT`.
pub(crate) async fn switch(req: Request<Incoming>, ctx: &Ctx, name: &str) -> Reply {
    let offer: Offer = serde_json::from_value(serde_json::Value::String(name.to_string())).map_err(|_| {
        error(
            StatusCode::NOT_FOUND,
            "not_found",
            format!("no offer named {name}; the offers are inference, vm, hosting, ipfs and internet-access"),
        )
    })?;
    let b: OfferSwitchBody = body(req, "offer switch").await?;
    let switch = ctx.state.offers.switch().ok_or_else(|| {
        error(StatusCode::SERVICE_UNAVAILABLE, "offer_unavailable", "the service is starting or stopping; try again")
    })?;
    switch.set(offer, b.enabled).await.map_err(|e| error(StatusCode::INTERNAL_SERVER_ERROR, "server_error", e))?;
    let waited = tokio::time::Instant::now();
    let mut state = state_of(ctx, offer);
    while state.is_changing() && waited.elapsed() < SETTLE_WAIT {
        tokio::time::sleep(Duration::from_millis(50)).await;
        state = state_of(ctx, offer);
    }
    Ok(json(StatusCode::OK, &OfferStatus { offer, state }))
}

// VM and hosting sessions.

/// The error code of a failed session call, as the local API and the
/// network's session protocol both name it.
pub(crate) fn host_code(e: &HostFail) -> &'static str {
    match e {
        HostFail::Invalid(_) | HostFail::Host(HostError::Invalid(_)) => "invalid_request",
        HostFail::Full(_) => "host_full",
        HostFail::Unavailable(_) => "offer_unavailable",
        HostFail::Suspended(_) => "suspended",
        HostFail::Ipfs(_) => "ipfs_error",
        HostFail::OverLimit(_) => "over_storage_limit",
        HostFail::Asleep(_) => "asleep",
        HostFail::Woken(_) => "woken",
        HostFail::Pull(_) => "pull_failed",
        HostFail::Host(HostError::UnknownSession(_)) => "not_found",
        HostFail::Host(HostError::WrongState { .. }) => "wrong_state",
        HostFail::Host(HostError::NotSupported(_)) => "not_supported",
        HostFail::Host(HostError::Timeout(_)) => "timeout",
        HostFail::Host(_) => "host_error",
    }
}

/// The HTTP status for a session error code.
pub(crate) fn code_status(code: &str) -> StatusCode {
    match code {
        "invalid_request" => StatusCode::BAD_REQUEST,
        "host_full" => StatusCode::TOO_MANY_REQUESTS,
        "offer_unavailable" => StatusCode::SERVICE_UNAVAILABLE,
        "suspended" | "wrong_state" | "asleep" | "woken" => StatusCode::CONFLICT,
        "not_found" => StatusCode::NOT_FOUND,
        "not_supported" => StatusCode::NOT_IMPLEMENTED,
        "timeout" => StatusCode::GATEWAY_TIMEOUT,
        "over_storage_limit" => StatusCode::INSUFFICIENT_STORAGE,
        _ => StatusCode::BAD_GATEWAY,
    }
}

pub(crate) fn host_error(e: HostFail) -> Response<Body> {
    let code = host_code(&e);
    error(code_status(code), code, describe(&e))
}

/// The management paths an app key made for sessions may use, besides the
/// owner: its sessions, their suspended records, the images, and the egress
/// records of its sessions. The handlers keep it to the sessions it started.
pub(crate) fn key_path(method: &Method, path: &str) -> bool {
    match *method {
        Method::GET => {
            path == "/ai/v1/vm/sessions"
                || path == "/ai/v1/vm/suspended"
                || path == "/ai/v1/vm/images"
                || path.starts_with("/ai/v1/vm/sessions/")
                || path.starts_with("/ai/v1/egress/sessions/")
        }
        Method::POST => {
            path == "/ai/v1/vm/sessions" || path == "/ai/v1/vm/images" || path.starts_with("/ai/v1/vm/sessions/")
        }
        Method::DELETE => path.starts_with("/ai/v1/vm/suspended/"),
        _ => false,
    }
}

/// Suspends the session when its time limit runs out, unless it ended,
/// or another session took its ID, first.
pub(crate) fn watch_time_limit(offers: Arc<Offers>, id: SessionId, ends_ms: u64, limit_secs: u64) {
    tokio::spawn(async move {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        tokio::time::sleep(Duration::from_millis(ends_ms.saturating_sub(now))).await;
        crate::offers::suspend_at_time_limit(&offers, &id, ends_ms, limit_secs).await;
    });
}

pub(crate) async fn create_session(req: Request<Incoming>, ctx: &Ctx, caller: &Caller) -> Reply {
    let host = host(ctx)?;
    let create: CreateSession = body(req, "session request").await?;
    let egress = ctx.state.offers.egress();
    let ipfs = ctx.state.offers.ipfs();
    let net = ctx.state.network();
    let key = caller.session_key();
    let view = host.create_local(create, egress.as_deref(), ipfs.as_deref(), net, key).await.map_err(host_error)?;
    let by = key.map(|k| format!(" for app key {k}")).unwrap_or_default();
    match &view.record.restored_from {
        Some(from) => {
            log::info!("session {} started ({}){by}, from checkpoint {}", view.id, view.record.backend, from.sha256)
        }
        None => log::info!("session {} started ({}){by}", view.id, view.record.backend),
    }
    if let (Some(ends), Some(secs)) = (view.ends_ms, view.time_limit_secs) {
        watch_time_limit(ctx.state.offers.clone(), view.id.clone(), ends, secs);
    }
    Ok(json(StatusCode::CREATED, &view))
}

pub(crate) async fn sessions(ctx: &Ctx, caller: &Caller) -> Reply {
    let host = host(ctx)?;
    Ok(json(StatusCode::OK, &List::new(host.list_for(caller.session_key()).await)))
}

/// `GET /ai/v1/vm/images`: the images sessions can boot, with their
/// digests.
pub(crate) async fn images(ctx: &Ctx) -> Reply {
    let host = host(ctx)?;
    Ok(json(StatusCode::OK, &List::new(host.images().await.map_err(host_error)?)))
}

/// A pull of a container image.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct PullImage {
    /// `[registry/]repository@sha256:<64 hex>`.
    oci: String,
}

/// `POST /ai/v1/vm/images`: pulls the container image `oci` names and makes
/// the image each running session offer boots from it. It answers once
/// the images are made, with them.
pub(crate) async fn pull_image(req: Request<Incoming>, ctx: &Ctx) -> Reply {
    let host = host(ctx)?;
    let ask: PullImage = body(req, "image pull").await?;
    let made = host.pull(&ask.oci).await.map_err(host_error)?;
    Ok(json(StatusCode::OK, &List::new(made)))
}

/// `GET /ai/v1/vm/suspended`.
pub(crate) fn suspended(ctx: &Ctx, caller: &Caller) -> Reply {
    let host = host(ctx)?;
    Ok(json(StatusCode::OK, &List::new(host.suspended_for(caller.session_key()))))
}

/// `DELETE /ai/v1/vm/suspended/{id}`: forgets the record. The checkpoint
/// stays.
pub(crate) fn forget_suspended(method: &Method, ctx: &Ctx, id: &str, caller: &Caller) -> Reply {
    if *method != Method::DELETE {
        return Err(not_found());
    }
    let host = host(ctx)?;
    let id = SessionId::new(id).map_err(|e| bad_request(e.to_string()))?;
    let gone = host.forget_for(&id, caller.session_key()).map_err(host_error)?;
    let gone =
        gone.ok_or_else(|| error(StatusCode::NOT_FOUND, "not_found", format!("no session {id} is suspended here")))?;
    log::info!("forgot suspended session {id}; checkpoint {} stays", gone.checkpoint.sha256);
    Ok(json(StatusCode::OK, &gone))
}

/// `POST /ai/v1/vm/sessions/{id}/exec`, and an exec call on the network.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ExecBody {
    argv: Vec<String>,
    #[serde(default)]
    env: BTreeMap<String, String>,
    #[serde(default)]
    cwd: Option<String>,
    /// Text for the process's standard input.
    #[serde(default)]
    stdin: String,
    #[serde(default)]
    timeout_ms: Option<u64>,
}

impl ExecBody {
    /// The command to run, or why it can't run.
    pub(crate) fn into_request(self) -> Result<ExecRequest, String> {
        if self.argv.is_empty() {
            return Err("argv is empty".into());
        }
        Ok(ExecRequest {
            argv: self.argv,
            env: self.env,
            cwd: self.cwd,
            stdin: self.stdin.into_bytes(),
            timeout: self.timeout_ms.map(Duration::from_millis),
        })
    }
}

/// A command's result, as the API answers it.
pub(crate) fn exec_json(out: &ai_host::ExecOutput) -> Value {
    json!({
        "code": out.code,
        "stdout": String::from_utf8_lossy(&out.stdout),
        "stderr": String::from_utf8_lossy(&out.stderr),
    })
}

/// `/ai/v1/vm/sessions/{id}` and its actions.
pub(crate) async fn session(req: Request<Incoming>, ctx: &Ctx, rest: &str, caller: &Caller) -> Reply {
    let host = host(ctx)?;
    let (id, action) = match rest.split_once('/') {
        Some((id, action)) => (id, Some(action)),
        None => (rest, None),
    };
    let id = SessionId::new(id).map_err(|e| bad_request(e.to_string()))?;
    host.check_key(&id, caller.session_key()).await.map_err(host_error)?;
    // A call that needs the session awake wakes it, unless its policy says
    // only a wake call does. A list or a get leaves it asleep.
    let calls = matches!(action, Some("exec" | "checkpoint" | "suspend"));
    if *req.method() == Method::POST && calls && host.wakes_on_call(&id) {
        wake_for_call(ctx, &host, &id).await?;
    }
    match (req.method().clone(), action) {
        (Method::POST, Some("internet")) => {
            let change: InternetChange = body(req, "internet access change").await?;
            let egress = ctx.state.offers.egress();
            let view =
                host.set_internet(&id, change, egress.as_deref(), caller.session_key()).await.map_err(host_error)?;
            let hosts = view.policy.allow.as_ref().map(|a| a.len()).unwrap_or(0);
            log::info!("session {id}: its internet access now lists {hosts} hosts and {} routes", view.routes.len());
            Ok(json(StatusCode::OK, &view))
        }
        (Method::GET, None) => Ok(json(StatusCode::OK, &host.get(&id).await.map_err(host_error)?)),
        (Method::POST, Some("exec")) => {
            let b: ExecBody = body(req, "exec request").await?;
            let exec = b.into_request().map_err(bad_request)?;
            let out = host.exec(&id, exec).await.map_err(host_error)?;
            Ok(json(StatusCode::OK, &exec_json(&out)))
        }
        (Method::POST, Some("checkpoint")) => {
            let ipfs = ctx.state.offers.ipfs();
            let cp = host.checkpoint(&id, ipfs.as_deref()).await.map_err(host_error)?;
            log::info!("session {id}: checkpoint {} ({} bytes), {}", cp.sha256, cp.bytes, kept_where(&cp));
            Ok(json(StatusCode::OK, &cp))
        }
        (Method::POST, Some("suspend")) => {
            let (ipfs, egress) = (ctx.state.offers.ipfs(), ctx.state.offers.egress());
            let s = host.suspend(&id, ipfs.as_deref(), egress.as_deref()).await.map_err(host_error)?;
            log::info!("session {id} suspended: checkpoint {}, {}", s.checkpoint.sha256, kept_where(&s.checkpoint));
            Ok(json(StatusCode::OK, &s))
        }
        (Method::POST, Some("stop")) => {
            let egress = ctx.state.offers.egress();
            let record = host.stop(&id, egress.as_deref()).await.map_err(host_error)?;
            log::info!("session {id} ended after {} ms of running", record.run_ms);
            Ok(json(StatusCode::OK, &record))
        }
        (Method::POST, Some("sleep")) => {
            // The backend logs the sleep, with its sizes.
            let egress = ctx.state.offers.egress();
            let view = host.sleep(&id, egress.as_deref(), None).await.map_err(host_error)?;
            Ok(json(StatusCode::OK, &view))
        }
        (Method::POST, Some("wake")) => {
            let b: WakeBody = body(req, "wake request").await?;
            let view = wake_session(ctx, &id, b.generation).await?;
            Ok(json(StatusCode::OK, &view))
        }
        _ => Err(not_found()),
    }
}

/// `POST /ai/v1/vm/sessions/{id}/wake`. Without a generation, the one the
/// session sleeps as.
#[derive(Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WakeBody {
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    generation: Option<u32>,
}

/// Wakes a sleeping session for a call on it, or waits for the wake that
/// another call began.
async fn wake_for_call(ctx: &Ctx, host: &crate::offers::HostOffer, id: &SessionId) -> Result<(), Response<Body>> {
    match wake_session(ctx, id, None).await {
        Ok(_) => Ok(()),
        Err(answer) if answer.status() == StatusCode::CONFLICT => host.wait_awake(id).await.map_err(host_error),
        Err(answer) => Err(answer),
    }
}

/// Wakes a sleeping session, and watches its time limit again from now.
pub(crate) async fn wake_session(
    ctx: &Ctx,
    id: &SessionId,
    generation: Option<u32>,
) -> Result<crate::offers::SessionView, Response<Body>> {
    let host = host(ctx)?;
    let egress = ctx.state.offers.egress();
    // The backend logs the wake, with its time.
    let view = host.wake(id, generation, egress.as_deref(), ctx.state.network()).await.map_err(host_error)?;
    if let (Some(ends), Some(secs)) = (view.ends_ms, view.time_limit_secs) {
        watch_time_limit(ctx.state.offers.clone(), id.clone(), ends, secs);
    }
    Ok(view)
}

/// Where a checkpoint went, for the log.
fn kept_where(cp: &ai_host::CheckpointRecord) -> String {
    match (&cp.cid, &cp.local_reason) {
        (Some(cid), _) => format!("on IPFS as {cid}"),
        (None, Some(why)) => format!("on this host only: {why}"),
        (None, None) => "on this host only".into(),
    }
}

// Internet access.

/// `POST /ai/v1/egress/sessions`. Without an ID, the service makes one.
#[derive(Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct IssueBody {
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    id: Option<ClientId>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional = nullable))]
    policy: ClientPolicy,
    /// Credential routes the session may call; none when left out.
    #[serde(default)]
    #[cfg_attr(test, ts(optional = nullable))]
    routes: Vec<RouteName>,
}

/// `POST /ai/v1/egress/sessions`: proxy credentials for a session that
/// reaches this machine's proxy from elsewhere. The password is shown once.
pub(crate) async fn issue(req: Request<Incoming>, ctx: &Ctx) -> Reply {
    let egress = egress(ctx)?;
    let b: IssueBody = body(req, "credentials request").await?;
    let id = match b.id {
        Some(id) => id,
        None => ClientId::new(&format!("p-{}", hex6())).map_err(|e| bad_request(e.to_string()))?,
    };
    if ctx.state.offers.host().is_some_and(|h| h.has(id.as_str())) {
        return Err(error(StatusCode::CONFLICT, "busy", format!("{id} is a VM session; its address identifies it")));
    }
    if id.as_str().starts_with(crate::network_offers::TUNNEL_PREFIX) {
        return Err(bad_request(format!(
            "IDs that begin with {} name sessions on other computers that reach this proxy over the network",
            crate::network_offers::TUNNEL_PREFIX
        )));
    }
    if let Some(missing) = b.routes.iter().find(|r| egress.egress.route(r).is_none()) {
        return Err(bad_request(format!("no credential route named {missing}; add it with POST /ai/v1/egress/routes")));
    }
    let creds = egress.issue(id, b.policy, b.routes).map_err(|e| match e {
        RegisterError::TlsRecordingForbidden => error(StatusCode::FORBIDDEN, "tls_recording_forbidden", e.to_string()),
        _ => error(StatusCode::INTERNAL_SERVER_ERROR, "server_error", e.to_string()),
    })?;
    let tls = if creds.tls_ca.is_some() { ", recording inside its HTTPS" } else { "" };
    if creds.routes.is_empty() {
        log::info!("issued proxy credentials for {}{tls}", creds.id);
    } else {
        let names: Vec<&str> = creds.routes.iter().map(RouteName::as_str).collect();
        log::info!("issued proxy credentials for {}, with the routes {}{tls}", creds.id, names.join(", "));
    }
    Ok(no_store(json(StatusCode::CREATED, &creds)))
}

/// `POST /ai/v1/egress/routes`: a credential route and its secret. No
/// answer ever holds the secret.
#[derive(Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct AddRouteBody {
    /// The first segment of the path a session calls.
    name: String,
    /// `https://host[:port][/path]`.
    base: String,
    inject: Inject,
    // `route_body` takes the secret out of the JSON before this struct is
    // read, and leaves an empty string here, so no parse error can quote
    // it. The field stays for `deny_unknown_fields` and the page's types.
    #[allow(dead_code)]
    secret: String,
}

fn route_error(e: RouteError) -> Response<Body> {
    match e {
        RouteError::Invalid(_) => bad_request(e.to_string()),
        RouteError::Exists(_) => error(StatusCode::CONFLICT, "busy", e.to_string()),
        RouteError::NotFound(_) => error(StatusCode::NOT_FOUND, "not_found", e.to_string()),
        RouteError::Save(_) => error(StatusCode::INTERNAL_SERVER_ERROR, "server_error", e.to_string()),
    }
}

/// Reads the body with the secret taken out first, so that no parse error
/// can quote it back.
fn route_body(bytes: &[u8]) -> Result<(AddRouteBody, Secret), Response<Body>> {
    let bad = |why: String| bad_request(format!("bad route request: {why}"));
    let mut v: Value = serde_json::from_slice(bytes)
        .map_err(|e| bad(format!("not JSON, at line {}, column {}", e.line(), e.column())))?;
    let obj = v.as_object_mut().ok_or_else(|| bad("send a JSON object".into()))?;
    let secret = match obj.remove("secret") {
        Some(Value::String(s)) => Secret::new(s),
        Some(_) => return Err(bad("secret must be a string".into())),
        None => return Err(bad("missing field `secret`".into())),
    };
    obj.insert("secret".into(), Value::String(String::new()));
    let body: AddRouteBody = serde_json::from_value(v).map_err(|e| bad(e.to_string()))?;
    Ok((body, secret))
}

/// `GET /ai/v1/egress/routes` and `POST /ai/v1/egress/routes`.
pub(crate) async fn egress_routes(req: Request<Incoming>, ctx: &Ctx) -> Reply {
    let egress = egress(ctx)?;
    if req.method() == Method::GET {
        return Ok(json(StatusCode::OK, &List::new(egress.egress.routes())));
    }
    let bytes = read_body(req, JSON_LIMIT).await?;
    let (b, secret) = route_body(&bytes)?;
    let route = egress
        .egress
        .add_route(NewRoute { name: b.name, base: b.base, inject: b.inject, secret })
        .map_err(route_error)?;
    log::info!("added the credential route {} to {}", route.name, route.base);
    Ok(no_store(json(StatusCode::CREATED, &route)))
}

/// `DELETE /ai/v1/egress/routes/{name}`: removes the route and its secret,
/// and takes it from every session that had it.
pub(crate) fn remove_route(ctx: &Ctx, name: &str) -> Reply {
    let egress = egress(ctx)?;
    let name = RouteName::new(name).map_err(|e| bad_request(e.to_string()))?;
    let route = egress.egress.remove_route(&name).map_err(route_error)?;
    log::info!("removed the credential route {}", route.name);
    Ok(json(StatusCode::OK, &route))
}

fn hex6() -> String {
    ai_store::random_bytes(6).iter().map(|b| format!("{b:02x}")).collect()
}

/// `/ai/v1/egress/sessions/{id}`: GET reads the records' head and the last
/// records; DELETE ends the session's access and returns the final head.
/// The ID of a session that runs or sleeps here reads the records of its
/// run, which the proxy keeps under the run's own name. An app key reads
/// the records of a session it started, while it runs or sleeps.
pub(crate) async fn egress_session(method: &Method, ctx: &Ctx, id: &str, caller: &Caller) -> Reply {
    let egress = egress(ctx)?;
    let id = ClientId::new(id).map_err(|e| bad_request(e.to_string()))?;
    let not_yours = || error(StatusCode::NOT_FOUND, "not_found", format!("no records for {id}"));
    let host = ctx.state.offers.host();
    let session = SessionId::new(id.as_str()).ok();
    if let Some(key) = caller.session_key() {
        let (host, sid) = host.as_ref().zip(session.as_ref()).ok_or_else(not_yours)?;
        host.check_key(sid, Some(key)).await.map_err(|_| not_yours())?;
    }
    let run = match host.as_ref().zip(session.as_ref()) {
        Some((host, sid)) => host.records_client(sid).await,
        None => None,
    };
    // An app key reads a run's records only, never a name's file.
    if caller.session_key().is_some() && run.is_none() {
        return Err(not_yours());
    }
    let records_of = run.unwrap_or_else(|| id.clone());
    match *method {
        Method::GET => {
            let (active, head) =
                egress.head(&records_of).map_err(|e| error(StatusCode::INTERNAL_SERVER_ERROR, "records_broken", e))?;
            if !active && head.records == 0 {
                return Err(error(StatusCode::NOT_FOUND, "not_found", format!("no records for {id}")));
            }
            let records = egress.last_records(&records_of, 50);
            Ok(json(StatusCode::OK, &EgressRecordsReply { id, active, head, records }))
        }
        Method::DELETE => {
            if ctx.state.offers.host().is_some_and(|h| h.has(id.as_str())) {
                return Err(error(StatusCode::CONFLICT, "busy", format!("{id} is a VM session; stop the session")));
            }
            let head = egress
                .egress
                .unregister_settled(&id, RECORDS_WAIT)
                .await
                .ok_or_else(|| error(StatusCode::NOT_FOUND, "not_found", format!("{id} has no proxy access")))?;
            Ok(json(StatusCode::OK, &EgressEndedReply { id, active: false, head }))
        }
        _ => Err(not_found()),
    }
}

/// A password belongs in no cache.
fn no_store(mut r: Response<Body>) -> Response<Body> {
    r.headers_mut().insert(hyper::header::CACHE_CONTROL, hyper::header::HeaderValue::from_static("no-store"));
    r
}
