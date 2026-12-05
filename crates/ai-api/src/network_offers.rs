//! The VM, hosting, IPFS and internet access offers on the network.
//!
//! As a provider, this computer serves others through three adapters that
//! `ai-net`'s protocols call:
//! - [`NetworkSessions`] runs `/6529/ai/1/session` calls on the VM and
//!   hosting offers, with the local API's checks and limits;
//! - [`NetworkHold`] reads the IPFS offer's pins from Kubo, offline, for
//!   `/6529/ai/1/hold`;
//! - [`NetworkEgress`] lets other VM hosts' sessions use this computer's
//!   internet access proxy over `/6529/ai/1/egress`.
//!
//! As a VM host, a session whose policy names `egress_provider` gets a
//! [`NetExit`], so its connections leave through that provider's proxy.
//!
//! As a requester, the routes under `/ai/v1/network/` start and use
//! sessions on other providers, forward a session's port to this
//! computer's loopback, and check a provider's IPFS pin.

// Handlers return a response either way; see routes.rs.
#![allow(clippy::result_large_err)]

use std::collections::BTreeMap;
use std::net::{SocketAddr, SocketAddrV4};
use std::str::FromStr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use ai_egress::{ClientId, ClientPolicy, ClientRegistration, ConnectError, Connection, Exit, ExitFuture, ExitIo};
use ai_host::SessionId;
use ai_net::frames::RefuseCode;
use ai_net::services::BoxFuture;
use ai_net::{
    BoxIo, EgressError, EgressHost, HoldBlocks, Net, PeerId, Pipe, RemoteError, Requester, SessionCall, SessionError,
    SessionHost,
};
use ai_storage::BlockSource;
use cid::Cid;
use hyper::body::Incoming;
use hyper::{Method, Request, Response, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

use crate::offer_routes::{code_status, exec_json, host_code, ExecBody};
use crate::offers::{describe, CreateSession, HostFail, Offers, Remote};
use crate::replies::{ForwardView, RemoteSessionReply, RemoteSessionsAt, RemoteSessionsReply};
use crate::reply::{bad_request, error, json, not_found, Body, Reply};
use crate::routes::{read_body, Ctx};

/// The start of the proxy's client IDs for sessions on other computers,
/// which reach it over the egress tunnel.
pub const TUNNEL_PREFIX: &str = "net-";

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn session_error(e: HostFail) -> SessionError {
    SessionError::new(host_code(&e), describe(&e))
}

fn session_id(id: &str) -> Result<SessionId, SessionError> {
    SessionId::new(id).map_err(|e| SessionError::new("invalid_request", e.to_string()))
}

fn to_value<T: Serialize>(v: &T) -> Result<Value, SessionError> {
    serde_json::to_value(v).map_err(|e| SessionError::new("server_error", e.to_string()))
}

// The provider's side.

/// What a provider lets sessions that other computers start do, from
/// `[network]` in its config.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionRules {
    /// The user and group IDs a session's processes may run as:
    /// `session_uids`, only 1000 unless set. A session's commands run as
    /// its process does.
    pub uids: Vec<u32>,
    /// The most bytes of checkpoints that count against one requester:
    /// `checkpoint_mb_each`, 8,192 MiB unless set.
    pub checkpoint_bytes_each: u64,
}

/// The user and group a session from the network runs as unless the
/// config allows others: not root, as a session of this computer's owner
/// runs unless its request names another.
pub const NETWORK_UID: u32 = 1000;

/// `checkpoint_mb_each` unless the config sets it.
pub const CHECKPOINT_MB_EACH: u64 = 8192;

impl Default for SessionRules {
    fn default() -> SessionRules {
        SessionRules { uids: vec![NETWORK_UID], checkpoint_bytes_each: CHECKPOINT_MB_EACH << 20 }
    }
}

impl SessionRules {
    /// Refuses a process that would run as a user or group the rules
    /// don't list.
    fn check(&self, p: &ai_host::ProcessSpec) -> Result<(), SessionError> {
        if self.uids.contains(&p.uid) && self.uids.contains(&p.gid) {
            return Ok(());
        }
        let allowed: Vec<String> = self.uids.iter().map(u32::to_string).collect();
        Err(SessionError::new(
            "invalid_request",
            format!(
                "process.uid {} and process.gid {}: a session from the network runs here as user and group {} only \
                 (session_uids in this provider's [network]); leave both out for {NETWORK_UID}",
                p.uid,
                p.gid,
                allowed.join(" or ")
            ),
        ))
    }
}

/// Takes `checkpointKey` out of a start's request: the session's checkpoint
/// key, which the requester derives from the session's secret.
fn checkpoint_key(request: &mut Value) -> Result<[u8; 32], SessionError> {
    let key = request.as_object_mut().and_then(|o| o.remove("checkpointKey"));
    let Some(Value::String(text)) = key else {
        return Err(SessionError::new(
            "invalid_request",
            "a start on the network carries checkpointKey, the key the session's checkpoints are encrypted under; \
             the requester's 6529 AI is older than this provider's",
        ));
    };
    ai_keys::hex::decode_fixed::<32>(&text)
        .map_err(|e| SessionError::new("invalid_request", format!("checkpointKey is 64 hex digits: {e}")))
}

/// Runs other computers' session calls on this computer's VM and hosting
/// offers.
pub struct NetworkSessions {
    offers: Arc<Offers>,
    net: Weak<Net>,
    rules: SessionRules,
}

impl NetworkSessions {
    /// `net` is the network the calls come from, which a session whose
    /// policy names `egress_provider` uses too. The rules are the defaults
    /// until [`NetworkSessions::with_rules`] sets the config's.
    pub fn new(offers: Arc<Offers>, net: Weak<Net>) -> NetworkSessions {
        NetworkSessions { offers, net, rules: SessionRules::default() }
    }

    pub fn with_rules(mut self, rules: SessionRules) -> NetworkSessions {
        self.rules = rules;
        self
    }
}

impl SessionHost for NetworkSessions {
    fn call<'a>(&'a self, call: SessionCall, who: &'a Requester) -> BoxFuture<'a, Result<Value, SessionError>> {
        Box::pin(async move {
            let host = self.offers.host().ok_or_else(|| {
                SessionError::new("offer_unavailable", "the vm and hosting offers are off on this computer")
            })?;
            let (egress, ipfs) = (self.offers.egress(), self.offers.ipfs());
            match call {
                SessionCall::Start { id, mut request } => {
                    let id = session_id(id.as_deref().unwrap_or_default())?;
                    let key = checkpoint_key(&mut request)?;
                    let mut create: CreateSession = serde_json::from_value(request)
                        .map_err(|e| SessionError::new("invalid_request", format!("bad session request: {e}")))?;
                    self.rules.check(&create.process)?;
                    create.id = Some(id);
                    let remote = Remote {
                        requester: who.describe(),
                        checkpoint_key: key,
                        checkpoint_bytes_each: self.rules.checkpoint_bytes_each,
                    };
                    let view = host
                        .create_for(create, egress.as_deref(), ipfs.as_deref(), self.net.upgrade(), Some(remote))
                        .await
                        .map_err(session_error)?;
                    log::info!(
                        "session {} started for {} over the network ({})",
                        view.id,
                        who.describe(),
                        view.record.backend
                    );
                    if let (Some(ends), Some(secs)) = (view.ends_ms, view.time_limit_secs) {
                        crate::offer_routes::watch_time_limit(self.offers.clone(), view.id.clone(), ends, secs);
                    }
                    to_value(&view)
                }
                SessionCall::List { ids } => {
                    let (sessions, suspended) = host.list_named(&ids).await;
                    Ok(json!({"sessions": sessions, "suspended": suspended}))
                }
                SessionCall::Get { id } => to_value(&host.get(&session_id(&id)?).await.map_err(session_error)?),
                SessionCall::Exec { id, request } => {
                    let body: ExecBody = serde_json::from_value(request)
                        .map_err(|e| SessionError::new("invalid_request", format!("bad exec request: {e}")))?;
                    let exec = body.into_request().map_err(|e| SessionError::new("invalid_request", e))?;
                    let out = host.exec(&session_id(&id)?, exec).await.map_err(session_error)?;
                    Ok(exec_json(&out))
                }
                SessionCall::Checkpoint { id } => {
                    to_value(&host.checkpoint(&session_id(&id)?, ipfs.as_deref()).await.map_err(session_error)?)
                }
                SessionCall::Suspend { id } => to_value(
                    &host
                        .suspend(&session_id(&id)?, ipfs.as_deref(), egress.as_deref())
                        .await
                        .map_err(session_error)?,
                ),
                SessionCall::Stop { id } => {
                    to_value(&host.stop(&session_id(&id)?, egress.as_deref()).await.map_err(session_error)?)
                }
                SessionCall::Forget { id } => match host.forget(&session_id(&id)?).map_err(session_error)? {
                    Some(gone) => to_value(&gone),
                    None => Err(SessionError::new("not_found", format!("no session {id} is suspended here"))),
                },
                SessionCall::Port { .. } => Err(SessionError::new("invalid_request", "a port call opens a stream")),
            }
        })
    }

    fn port<'a>(&'a self, id: &'a str, port: u16) -> BoxFuture<'a, Result<SocketAddr, SessionError>> {
        Box::pin(async move {
            let host = self.offers.host().ok_or_else(|| {
                SessionError::new("offer_unavailable", "the vm and hosting offers are off on this computer")
            })?;
            let ip = host.guest_addr(&session_id(id)?).await.map_err(session_error)?;
            Ok(SocketAddr::V4(SocketAddrV4::new(ip, port)))
        })
    }
}

/// Reads the IPFS offer's pins from Kubo, offline, for other computers'
/// challenges.
pub struct NetworkHold {
    offers: Arc<Offers>,
}

impl NetworkHold {
    pub fn new(offers: Arc<Offers>) -> NetworkHold {
        NetworkHold { offers }
    }
}

impl HoldBlocks for NetworkHold {
    fn pinned(&self, root: &Cid) -> bool {
        self.offers.ipfs().is_some_and(|i| i.pinner.list().holds(root))
    }

    fn block<'a>(&'a self, cid: &'a Cid) -> BoxFuture<'a, Result<Option<Vec<u8>>, String>> {
        Box::pin(async move {
            let ipfs = self.offers.ipfs().ok_or_else(|| "the ipfs offer is off on this computer".to_string())?;
            ai_storage::KuboBlocks::offline(ipfs.client.clone()).block(cid).await.map_err(|e| e.to_string())
        })
    }
}

/// Lets sessions on other computers use this computer's internet access
/// proxy, through their VM host's egress tunnel.
pub struct NetworkEgress {
    offers: Arc<Offers>,
}

impl NetworkEgress {
    pub fn new(offers: Arc<Offers>) -> NetworkEgress {
        NetworkEgress { offers }
    }
}

struct ConnectionPipe(Connection);

impl Pipe for ConnectionPipe {
    fn run(self: Box<Self>, io: BoxIo) -> BoxFuture<'static, ()> {
        Box::pin(self.0.run(io))
    }
}

fn egress_error(status: u16, message: impl Into<String>) -> EgressError {
    EgressError { status, message: message.into() }
}

impl EgressHost for NetworkEgress {
    fn open(&self, client: &str, policy: Value) -> Result<(), EgressError> {
        let egress = self.offers.egress().ok_or_else(|| egress_error(503, "the internet access offer is off"))?;
        let id = ClientId::new(client).map_err(|e| egress_error(400, e.to_string()))?;
        let mut policy: ClientPolicy =
            serde_json::from_value(policy).map_err(|e| egress_error(400, format!("the session's policy: {e}")))?;
        // This proxy sees each connection's bytes only, so the requests'
        // bodies and TLS stay with the VM host's proxy, and a tunnel never
        // leads on to a third proxy.
        policy.egress_provider = None;
        policy.record_tls = false;
        policy.record_bodies = false;
        policy.tls_passthrough = Vec::new();
        // A password nobody holds: the client reaches the proxy through the
        // tunnel only, never on its port.
        let password: String = ai_store::random_bytes(32).iter().map(|b| format!("{b:02x}")).collect();
        egress
            .egress
            .register(ClientRegistration::with_token(id, &password, policy))
            .map_err(|e| egress_error(500, e.to_string()))
    }

    fn connect<'a>(
        &'a self,
        client: &'a str,
        host: &'a str,
        port: u16,
    ) -> BoxFuture<'a, Result<Box<dyn Pipe>, EgressError>> {
        Box::pin(async move {
            let egress = self.offers.egress().ok_or_else(|| egress_error(503, "the internet access offer is off"))?;
            let id = ClientId::new(client).map_err(|e| egress_error(400, e.to_string()))?;
            match egress.egress.open_connection(&id, host, port).await {
                Ok(c) => Ok(Box::new(ConnectionPipe(c)) as Box<dyn Pipe>),
                Err(e) => Err(egress_error(e.status, e.message)),
            }
        })
    }

    fn close(&self, client: &str) -> Option<Value> {
        let egress = self.offers.egress()?;
        let id = ClientId::new(client).ok()?;
        let head = egress.egress.unregister(&id)?;
        serde_json::to_value(head).ok()
    }
}

// The VM host's side of the egress tunnel.

/// A session's exit: another provider's proxy, reached over the egress
/// tunnel.
pub struct NetExit {
    net: Weak<Net>,
    peer: PeerId,
    session: String,
    policy: Value,
    name: String,
}

impl NetExit {
    pub fn new(net: &Arc<Net>, peer: PeerId, session: &str, policy: Value) -> NetExit {
        NetExit { net: Arc::downgrade(net), peer, session: session.to_string(), policy, name: peer.to_string() }
    }
}

/// The status a session's client gets when the tunnel fails.
fn connect_error(e: RemoteError) -> ConnectError {
    let status = match &e {
        RemoteError::Refused { code: RefuseCode::Capacity, .. } => 429,
        RemoteError::Refused { code: RefuseCode::Policy, .. } => 403,
        RemoteError::Refused { .. } => 503,
        RemoteError::Failed { status: Some(s), .. } => *s,
        RemoteError::Failed { .. } | RemoteError::Unreachable(_) | RemoteError::Broken(_) => 502,
    };
    ConnectError { status, message: e.to_string() }
}

impl Exit for NetExit {
    fn name(&self) -> &str {
        &self.name
    }

    fn connect<'a>(&'a self, host: &'a str, port: u16) -> ExitFuture<'a> {
        Box::pin(async move {
            let net = self
                .net
                .upgrade()
                .ok_or_else(|| ConnectError { status: 502, message: "the network is off on this computer".into() })?;
            let first = net.egress_connect(self.peer, &self.session, host, port).await;
            let io = match first {
                // The provider's internet access offer started again since
                // the tunnel opened: open it again, once.
                Err(RemoteError::Failed { status: Some(ai_net::egress::STATUS_NOT_OPEN), .. }) => {
                    net.egress_open(self.peer, &self.session, self.policy.clone()).await.map_err(connect_error)?;
                    net.egress_connect(self.peer, &self.session, host, port).await.map_err(connect_error)?
                }
                other => other.map_err(connect_error)?,
            };
            Ok(Box::new(io) as Box<dyn ExitIo>)
        })
    }
}

// The requester's side: routes under /ai/v1/network/.

/// The port forwards this computer runs, by their port on loopback.
#[derive(Default)]
pub struct Forwards {
    open: Mutex<BTreeMap<u16, Forward>>,
}

struct Forward {
    view: ForwardView,
    connections: Arc<AtomicU64>,
    task: JoinHandle<()>,
}

impl Drop for Forward {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Forwards {
    fn list(&self) -> Vec<ForwardView> {
        lock(&self.open)
            .values()
            .map(|f| ForwardView { connections: f.connections.load(Ordering::Relaxed), ..f.view.clone() })
            .collect()
    }

    /// Closes every forward, when the network stops.
    pub fn close_all(&self) {
        lock(&self.open).clear();
    }
}

fn remote_error(e: RemoteError) -> Response<Body> {
    match e {
        RemoteError::Unreachable(m) => error(StatusCode::BAD_GATEWAY, "provider_unreachable", m),
        RemoteError::Refused { code, reason } => {
            let (status, c) = match code {
                RefuseCode::Capacity => (StatusCode::TOO_MANY_REQUESTS, "provider_busy"),
                RefuseCode::Offer => (StatusCode::SERVICE_UNAVAILABLE, "offer_unavailable"),
                _ => (StatusCode::FORBIDDEN, "provider_refused"),
            };
            error(status, c, format!("the provider refused: {reason}"))
        }
        RemoteError::Failed { code, message, .. } => error(code_status(&code), &code, message),
        RemoteError::Broken(m) => error(StatusCode::BAD_GATEWAY, "provider_error", m),
    }
}

fn peer(text: &str) -> Result<PeerId, Response<Body>> {
    PeerId::from_str(text).map_err(|_| bad_request(format!("{text:?} is not a peer ID")))
}

async fn body_value(req: Request<Incoming>) -> Result<Value, Response<Body>> {
    let bytes = read_body(req, ai_net::services::MAX_REQUEST_FRAME - (16 << 10)).await?;
    if bytes.iter().all(u8::is_ascii_whitespace) {
        return Ok(json!({}));
    }
    serde_json::from_slice(&bytes).map_err(|e| bad_request(format!("not JSON: {e}")))
}

/// `/ai/v1/network/...`.
pub(crate) async fn route(req: Request<Incoming>, ctx: &Ctx, rest: &str) -> Reply {
    let net = ctx.state.network().ok_or_else(|| {
        error(
            StatusCode::SERVICE_UNAVAILABLE,
            "network_off",
            "the network is off on this computer; turn it on with [network] enabled = true in the config",
        )
    })?;
    let parts: Vec<&str> = rest.split('/').collect();
    let method = req.method().clone();
    match (&method, parts.as_slice()) {
        (&Method::GET, ["sessions"]) => list(&req, &net).await,
        (&Method::POST, ["sessions"]) => start(req, &net).await,
        (&Method::GET, ["sessions", p, id]) => {
            let v = net.session(peer(p)?, SessionCall::Get { id: id.to_string() }).await.map_err(remote_error)?;
            Ok(json(StatusCode::OK, &v))
        }
        (&Method::DELETE, ["sessions", p, id]) => {
            let v = net.session(peer(p)?, SessionCall::Forget { id: id.to_string() }).await.map_err(remote_error)?;
            Ok(json(StatusCode::OK, &v))
        }
        (&Method::POST, ["sessions", p, id, action]) => {
            let (provider, id) = (peer(p)?, id.to_string());
            // A checkpoint's or a stop's answer doesn't carry the session's ID.
            let session = id.clone();
            let call = match *action {
                "exec" => {
                    let body = body_value(req).await?;
                    // Checked here too, so a bad request costs no stream.
                    serde_json::from_value::<ExecBody>(body.clone())
                        .map_err(|e| bad_request(format!("bad exec request: {e}")))?
                        .into_request()
                        .map_err(bad_request)?;
                    SessionCall::Exec { id, request: body }
                }
                "checkpoint" => SessionCall::Checkpoint { id },
                "suspend" => SessionCall::Suspend { id },
                "stop" => SessionCall::Stop { id },
                "ports" => return forward(req, ctx, &net, provider, id).await,
                _ => return Err(not_found()),
            };
            let name = action.to_string();
            let v = net.session(provider, call).await.map_err(remote_error)?;
            if name != "exec" {
                log::info!("{name} of session {session} on {provider} done");
            }
            Ok(json(StatusCode::OK, &v))
        }
        (&Method::GET, ["forwards"]) => Ok(json(StatusCode::OK, &crate::replies::List::new(ctx.state.forwards.list()))),
        (&Method::DELETE, ["forwards", port]) => {
            let port: u16 = port.parse().map_err(|_| bad_request(format!("{port:?} is not a port")))?;
            let gone = lock(&ctx.state.forwards.open).remove(&port).ok_or_else(|| {
                error(StatusCode::NOT_FOUND, "not_found", format!("no forward listens on port {port}"))
            })?;
            log::info!("closed the forward on 127.0.0.1:{port}");
            Ok(json(StatusCode::OK, &gone.view))
        }
        (&Method::POST, ["hold"]) => hold(req, &net).await,
        (&Method::GET, ["receipts"]) => {
            let limit = req
                .uri()
                .query()
                .unwrap_or("")
                .split('&')
                .find_map(|kv| kv.strip_prefix("limit="))
                .map(|n| n.parse::<usize>().map_err(|_| bad_request(format!("limit {n:?} is not a number"))))
                .transpose()?
                .unwrap_or(50)
                .clamp(1, 1000);
            Ok(json(StatusCode::OK, &crate::replies::List::new(net.receipts(limit))))
        }
        (&Method::GET, ["receipts", digest]) => {
            let d = ai_net::signed::parse32(digest).map_err(|e| bad_request(format!("the digest: {e}")))?;
            let held = net.receipt(&d).ok_or_else(|| {
                error(StatusCode::NOT_FOUND, "not_found", format!("this computer keeps no receipt {digest}"))
            })?;
            Ok(json(StatusCode::OK, &crate::replies::HeldReceiptReply::of(&held)))
        }
        _ => Err(not_found()),
    }
}

/// `GET /ai/v1/network/sessions`: this computer's sessions on each
/// provider it holds a session's secret for, or on the one `?provider=`
/// names.
async fn list(req: &Request<Incoming>, net: &Arc<Net>) -> Reply {
    let asked = req.uri().query().unwrap_or("").split('&').find_map(|kv| kv.strip_prefix("provider="));
    let providers = match asked {
        Some(p) => vec![peer(p)?],
        None => net.session_providers(),
    };
    let mut data = Vec::new();
    for p in providers {
        let at = match net.sessions_at(p).await {
            Ok(v) => RemoteSessionsAt {
                provider: p.to_string(),
                sessions: v["sessions"].as_array().cloned().unwrap_or_default(),
                suspended: v["suspended"].as_array().cloned().unwrap_or_default(),
                error: None,
            },
            Err(e) => RemoteSessionsAt {
                provider: p.to_string(),
                sessions: vec![],
                suspended: vec![],
                error: Some(e.to_string()),
            },
        };
        data.push(at);
    }
    Ok(json(StatusCode::OK, &RemoteSessionsReply { object: "list", data }))
}

/// `POST /ai/v1/network/sessions`: the local route's body, with
/// `provider`, a peer ID, or without it the first provider whose document
/// names the offer the session needs.
async fn start(req: Request<Incoming>, net: &Arc<Net>) -> Reply {
    let mut body = body_value(req).await?;
    let obj = body.as_object_mut().ok_or_else(|| bad_request("send a JSON object"))?;
    let provider = match obj.remove("provider") {
        Some(Value::String(p)) => Some(peer(&p)?),
        Some(_) => return Err(bad_request("provider must be a peer ID")),
        None => None,
    };
    let id = match obj.remove("id") {
        Some(Value::String(i)) => Some(i),
        Some(_) => return Err(bad_request("id must be a string")),
        None => None,
    };
    // Checked here too, so a bad request costs no stream.
    serde_json::from_value::<CreateSession>(body.clone())
        .map_err(|e| bad_request(format!("bad session request: {e}")))?;
    let offer = if body.get("kind").and_then(Value::as_str) == Some("service") { "hosting" } else { "vm" };
    let provider = match provider {
        Some(p) => p,
        None => {
            let mut offering = net.providers_offering(offer);
            offering.sort_by_key(|p| !p.connected);
            let first = offering.first().ok_or_else(|| {
                error(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "no_provider",
                    format!("no provider on the network makes the {offer} offer now"),
                )
            })?;
            peer(&first.peer_id)?
        }
    };
    let view = net.session(provider, SessionCall::Start { id, request: body }).await.map_err(remote_error)?;
    log::info!(
        "started session {} on {provider} over the network",
        view.get("id").and_then(Value::as_str).unwrap_or("")
    );
    Ok(json(StatusCode::CREATED, &RemoteSessionReply { provider: provider.to_string(), session: view }))
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ForwardBody {
    port: u16,
}

/// `POST /ai/v1/network/sessions/{peer}/{id}/ports`: listens on a free
/// port of 127.0.0.1 and carries each connection to `port` on the session.
async fn forward(req: Request<Incoming>, ctx: &Ctx, net: &Arc<Net>, provider: PeerId, id: String) -> Reply {
    let b: ForwardBody =
        serde_json::from_value(body_value(req).await?).map_err(|e| bad_request(format!("bad forward request: {e}")))?;
    // One connection first, so a session that isn't this computer's, or a
    // port where nothing listens, fails here.
    drop(net.session_port(provider, &id, b.port).await.map_err(remote_error)?);
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.map_err(|e| {
        error(StatusCode::INTERNAL_SERVER_ERROR, "server_error", format!("cannot listen on loopback: {e}"))
    })?;
    let local =
        listener.local_addr().map_err(|e| error(StatusCode::INTERNAL_SERVER_ERROR, "server_error", e.to_string()))?;
    let connections = Arc::new(AtomicU64::new(0));
    let task = {
        let (net, id, port, counted) = (Arc::downgrade(net), id.clone(), b.port, connections.clone());
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    continue;
                };
                let Some(net) = net.upgrade() else { return };
                counted.fetch_add(1, Ordering::Relaxed);
                let id = id.clone();
                tokio::spawn(async move {
                    match net.session_port(provider, &id, port).await {
                        Ok(mut io) => {
                            let _ = tokio::io::copy_bidirectional(&mut sock, &mut io).await;
                        }
                        Err(e) => log::info!("forward to port {port} of session {id} on {provider}: {e}"),
                    }
                });
            }
        })
    };
    let view = ForwardView {
        listen: local.to_string(),
        provider: provider.to_string(),
        session: id.clone(),
        port: b.port,
        connections: 0,
    };
    lock(&ctx.state.forwards.open).insert(local.port(), Forward { view: view.clone(), connections, task });
    log::info!("127.0.0.1:{} forwards to port {} of session {id} on {provider}", local.port(), b.port);
    Ok(json(StatusCode::CREATED, &view))
}

/// `POST /ai/v1/network/hold`.
#[derive(Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct HoldBody {
    /// The provider's peer ID.
    provider: String,
    cid: String,
    /// 8 unless set; at most 64.
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    blocks: Option<u32>,
    /// 30 seconds unless set; at most 5 minutes.
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    answer_within_ms: Option<u64>,
}

async fn hold(req: Request<Incoming>, net: &Arc<Net>) -> Reply {
    let b: HoldBody =
        serde_json::from_value(body_value(req).await?).map_err(|e| bad_request(format!("bad challenge: {e}")))?;
    let provider = peer(&b.provider)?;
    let cid = Cid::from_str(b.cid.trim()).map_err(|e| bad_request(format!("{} is not a CID: {e}", b.cid)))?;
    let within = Duration::from_millis(b.answer_within_ms.unwrap_or(30_000));
    let report = net
        .check_hold(provider, cid, b.blocks.unwrap_or(ai_storage::proof::DEFAULT_CHALLENGE_BLOCKS), within)
        .await
        .map_err(remote_error)?;
    log::info!("proof of holding {cid} from {provider}: {:?}", report.verdict);
    Ok(json(StatusCode::OK, &report))
}
