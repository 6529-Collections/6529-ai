//! One OpenAI-compatible API in front of every engine, with keys; local or as a gateway.
//!
//! The local surface (spec 2.1) listens on 127.0.0.1 and `[::1]`, checks the
//! Host header, and takes the owner token, app keys, or the page's session
//! from a one-time sign-in link ([`login`]); it also carries the management
//! API, and the account's authorization of this computer's serving key
//! ([`account`]). The gateway surface (spec 2.6) listens where the operator
//! says, takes only API keys from the store, and serves `/v1` and the chat
//! page, nothing else. Requests go to the engine serving the model named in
//! them, or to its upstream, and replies stream back unchanged. On the
//! local surface, the closed models the owner adds in the page with a key
//! of their own ([`upstreams`]) serve beside them.

pub mod account;
pub mod anthropic;
pub mod asleep;
pub mod auth;
pub mod chain;
pub mod chain_channels;
pub mod chain_wallet;
pub mod champions;
pub mod checkpoint_cipher;
pub mod checkpoints;
mod cors;
pub mod discovery;
pub mod gpus;
pub mod guest;
pub mod ipfs;
pub mod login;
pub mod loras;
pub mod mcp;
pub mod metrics;
pub mod multipart;
pub mod network;
pub mod network_offers;
pub mod oci_pull;
mod offer_routes;
pub mod offers;
pub mod pytorch;
pub mod registry;
mod registry_routes;
pub mod replies;
pub mod reply;
mod routes;
pub mod session;
pub mod setup;
pub mod speak;
pub mod speech;
pub mod tools;
pub mod update;
mod upstream_routes;
pub mod upstreams;

use std::convert::Infallible;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ai_engines::Engines;
use ai_store::Store;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::server::graceful::GracefulShutdown;
use serde::Serialize;
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio::task::JoinHandle;

pub use offers::Offers;

pub use discovery::{
    default_data_dir, identity_hmac, local_port, make_data_folder_private, new_owner_token, read_api_info,
    remove_api_info, write_api_info, ApiInfo,
};
pub use login::{new_login_url, write_login_file};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Local,
    Gateway,
}

impl Mode {
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Local => "local",
            Mode::Gateway => "gateway",
        }
    }
}

/// Which face a listener shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Surface {
    /// Loopback, owner token and app keys, management API, Host checked
    /// against this port.
    Local { port: u16 },
    /// A public address, API keys only, `/v1` and the page only.
    Gateway,
}

/// What every request handler shares.
pub struct ApiState {
    pub engines: Engines,
    pub store: Arc<Store>,
    pub owner_token: String,
    pub mode: Mode,
    pub started: Instant,
    /// The offers' states and running pieces, which the service fills in.
    pub offers: Arc<Offers>,
    /// The page's one-time sign-in links and sessions, in memory.
    pub sessions: session::Sessions,
    /// The serving key and the account folder, when the service has a
    /// data folder.
    pub account: Option<account::AccountDesk>,
    /// The 6529 AI network, while the service runs it.
    network: std::sync::RwLock<Option<Arc<ai_net::Net>>>,
    /// The network `[network] name` in the config names, whether or not it
    /// runs: the one the account's authorizations are drafted for.
    configured_network: std::sync::RwLock<Option<ai_net::NetworkId>>,
    /// What starts and stops the network from the page, once the service
    /// has set it.
    network_switch: std::sync::RwLock<Option<Arc<dyn setup::NetworkSwitch>>>,
    /// The release check and automatic updates, once the service has set
    /// them up.
    update_desk: std::sync::RwLock<Option<Arc<dyn update::UpdateDesk>>>,
    /// The 6529 chain, while `[chain]` turns it on.
    chain: std::sync::RwLock<Option<Arc<chain::ChainDesk>>>,
    /// Whether the page shows the network, from `[network] show_in_page`.
    network_in_page: std::sync::atomic::AtomicBool,
    /// The data folder, where the page's choices are kept, when the
    /// service has one.
    pub data_dir: Option<PathBuf>,
    /// Ports of sessions on other providers, forwarded to loopback.
    pub(crate) forwards: network_offers::Forwards,
    /// The closed models' APIs the owner added in the page, with their
    /// keys, kept in the data folder.
    pub upstreams: Arc<upstreams::Upstreams>,
    /// The tools the chat page's models may use, each off until the owner
    /// turns it on.
    pub tools: Arc<tools::Tools>,
    /// The LoRAs the owner added in the page, kept in `loras/` in the data
    /// folder, for image requests on this computer's own API.
    pub loras: Arc<loras::Loras>,
    /// MCP: the tools offered at `/mcp`, the calls waiting for the owner,
    /// and the person's own MCP servers.
    pub mcp: Arc<mcp::Mcp>,
    /// The counters `GET /metrics` shows, off until the service turns
    /// them on from the config.
    pub metrics: Arc<metrics::Metrics>,
    /// The founder-run champions kept in the data folder's `champions/`.
    pub champions: Arc<champions::Champions>,
    /// To engines on loopback ([`engine_client`]).
    local_client: reqwest::Client,
    /// To upstreams: no redirects, so a key never follows one to another host.
    upstream_client: reqwest::Client,
}

/// The HTTP client for engines on this computer's loopback: no proxy, no
/// redirects, no time limit, since a long answer streams for minutes, and
/// a new connection for every request. With idle connections kept for
/// reuse, a request sent in the moment llama-server ended the previous
/// streamed reply sometimes went out on the connection llama-server was
/// closing. The send failed, and the client got HTTP 503: on a
/// c7g.2xlarge, 12 of 2,673 chat requests of the benchmark, each one sent
/// right after a reply ended.
///
/// # Errors
///
/// The client can't be built.
pub fn engine_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .pool_max_idle_per_host(0)
        .build()
        .map_err(|e| e.to_string())
}

impl ApiState {
    pub fn new(engines: Engines, store: Arc<Store>, owner_token: String, mode: Mode) -> Result<Arc<ApiState>, String> {
        ApiState::with_offers(engines, store, owner_token, mode, Offers::new(), None)
    }

    /// `data_dir` holds the serving key, the account folder and the page's
    /// sessions; without it the account routes answer HTTP 503, and a
    /// restart ends the sessions.
    pub fn with_offers(
        engines: Engines,
        store: Arc<Store>,
        owner_token: String,
        mode: Mode,
        offers: Arc<Offers>,
        data_dir: Option<PathBuf>,
    ) -> Result<Arc<ApiState>, String> {
        let local_client = engine_client()?;
        let upstream_client = ai_models::tls::internet_client()?
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(20))
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Arc::new(ApiState {
            engines,
            store,
            owner_token,
            mode,
            started: Instant::now(),
            offers,
            // With a data folder the page's sign-ins outlast a restart.
            sessions: match &data_dir {
                Some(dir) => session::Sessions::kept_in(dir.join(session::SESSIONS_FILE)),
                None => session::Sessions::new(),
            },
            account: data_dir.clone().map(account::AccountDesk::new),
            network: std::sync::RwLock::new(None),
            configured_network: std::sync::RwLock::new(None),
            network_switch: std::sync::RwLock::new(None),
            update_desk: std::sync::RwLock::new(None),
            chain: std::sync::RwLock::new(None),
            network_in_page: std::sync::atomic::AtomicBool::new(true),
            upstreams: Arc::new(upstreams::Upstreams::load(data_dir.clone(), upstream_client.clone())),
            tools: Arc::new(tools::Tools::load(data_dir.clone())),
            loras: Arc::new(loras::Loras::load(data_dir.clone())),
            mcp: Arc::new(mcp::Mcp::load(data_dir.clone())),
            metrics: metrics::Metrics::new(),
            champions: Arc::new(champions::Champions::load(data_dir.clone())),
            data_dir,
            forwards: network_offers::Forwards::default(),
            local_client,
            upstream_client,
        }))
    }

    /// Sets the network chat requests may go to, or None. Without one, the
    /// forwards to sessions on other providers close. The registry gets it
    /// too: its fetches dial the Kubo of each provider that offers IPFS.
    pub fn set_network(&self, net: Option<Arc<ai_net::Net>>) {
        if net.is_none() {
            self.forwards.close_all();
        }
        if let Some(registry) = self.offers.registry() {
            registry.set_network(net.as_ref());
        }
        *self.network.write().unwrap_or_else(|e| e.into_inner()) = net;
    }

    /// The network, while the service runs one.
    pub fn network(&self) -> Option<Arc<ai_net::Net>> {
        self.network.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Sets the network the config's `[network] name` names. The service
    /// sets it at start, before the page can draft, whether or not the
    /// network is on.
    pub fn set_configured_network(&self, net: ai_net::NetworkId) {
        *self.configured_network.write().unwrap_or_else(|e| e.into_inner()) = Some(net);
    }

    /// The network the account's authorizations are drafted for and checked
    /// on: the one running, else the one the config names, else the network
    /// a config gets when it names none.
    pub fn grant_network(&self) -> ai_net::NetworkId {
        if let Some(n) = self.network() {
            return n.network().clone();
        }
        if let Some(n) = self.configured_network.read().unwrap_or_else(|e| e.into_inner()).clone() {
            return n;
        }
        // A constant that NetworkId::new accepts: ai-net's tests derive it.
        ai_net::NetworkId::new(ai_net::DEFAULT_NETWORK).expect("the default network's name is valid")
    }

    /// The service sets this once the page may start, stop and change the
    /// network, and takes it away at shutdown.
    pub fn set_network_switch(&self, switch: Option<Arc<dyn setup::NetworkSwitch>>) {
        *self.network_switch.write().unwrap_or_else(|e| e.into_inner()) = switch;
    }

    pub fn network_switch(&self) -> Option<Arc<dyn setup::NetworkSwitch>> {
        self.network_switch.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// The service sets this once the release check runs.
    pub fn set_update_desk(&self, desk: Option<Arc<dyn update::UpdateDesk>>) {
        *self.update_desk.write().unwrap_or_else(|e| e.into_inner()) = desk;
    }

    pub fn update_desk(&self) -> Option<Arc<dyn update::UpdateDesk>> {
        self.update_desk.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// The service sets this when `[chain]` turns the chain on.
    pub fn set_chain(&self, desk: Option<Arc<chain::ChainDesk>>) {
        *self.chain.write().unwrap_or_else(|e| e.into_inner()) = desk;
    }

    pub fn chain(&self) -> Option<Arc<chain::ChainDesk>> {
        self.chain.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Sets whether the page shows the network, as `[network]
    /// show_in_page` says; true until set. `GET /ai/v1/session` tells the
    /// page. It hides nothing from the API: the network's routes answer
    /// either way.
    pub fn set_network_in_page(&self, shown: bool) {
        self.network_in_page.store(shown, std::sync::atomic::Ordering::Relaxed);
    }

    pub fn network_in_page(&self) -> bool {
        self.network_in_page.load(std::sync::atomic::Ordering::Relaxed)
    }
}

/// Listeners that are serving; `stop` ends them.
pub struct Running {
    pub port: u16,
    pub addrs: Vec<SocketAddr>,
    stop: watch::Sender<bool>,
    tasks: Vec<JoinHandle<()>>,
}

impl Running {
    /// Stops accepting, and gives open requests a few seconds to finish.
    pub async fn stop(self) {
        let _ = self.stop.send(true);
        for t in self.tasks {
            let _ = t.await;
        }
    }
}

/// Serves the local surface on 127.0.0.1:`port` and `[::1]`:`port`; port 0
/// draws one. The IPv6 listener is skipped with a warning where the machine
/// has no IPv6 loopback.
pub async fn serve_local(state: Arc<ApiState>, port: u16) -> std::io::Result<Running> {
    let v4 = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await?;
    let port = v4.local_addr()?.port();
    let mut listeners = vec![v4];
    match TcpListener::bind((Ipv6Addr::LOCALHOST, port)).await {
        Ok(v6) => listeners.push(v6),
        Err(e) => log::warn!("not listening on [::1]:{port}: {e}"),
    }
    Ok(start(state, listeners, Surface::Local { port }))
}

/// Serves the gateway surface on `addr`.
pub async fn serve_gateway(state: Arc<ApiState>, addr: SocketAddr) -> std::io::Result<Running> {
    let l = TcpListener::bind(addr).await?;
    Ok(start(state, vec![l], Surface::Gateway))
}

fn start(state: Arc<ApiState>, listeners: Vec<TcpListener>, surface: Surface) -> Running {
    let (stop, _) = watch::channel(false);
    let addrs: Vec<SocketAddr> = listeners.iter().filter_map(|l| l.local_addr().ok()).collect();
    let port = addrs.first().map(|a| a.port()).unwrap_or(0);
    let ctx = Arc::new(routes::Ctx { state, surface });
    let tasks = listeners.into_iter().map(|l| tokio::spawn(accept_loop(l, ctx.clone(), stop.subscribe()))).collect();
    for a in &addrs {
        log::info!("API listening on {a} ({})", if matches!(surface, Surface::Gateway) { "gateway" } else { "local" });
    }
    Running { port, addrs, stop, tasks }
}

async fn accept_loop(listener: TcpListener, ctx: Arc<routes::Ctx>, mut stop: watch::Receiver<bool>) {
    let graceful = GracefulShutdown::new();
    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let stream = match accepted {
                    Ok((s, _)) => s,
                    Err(e) => {
                        // Out of file handles, usually; pause rather than spin.
                        log::warn!("accept failed: {e}");
                        tokio::time::sleep(Duration::from_millis(100)).await;
                        continue;
                    }
                };
                let ctx = ctx.clone();
                let service = service_fn(move |req| handle(req, ctx.clone()));
                let conn = http1::Builder::new()
                    .timer(TokioTimer::new())
                    .header_read_timeout(routes::HEADER_READ_TIMEOUT)
                    .serve_connection(TokioIo::new(stream), service);
                let conn = graceful.watch(conn);
                tokio::spawn(async move {
                    let _ = conn.await;
                });
            }
            _ = stop.changed() => break,
        }
    }
    drop(listener);
    tokio::select! {
        _ = graceful.shutdown() => {}
        _ = tokio::time::sleep(Duration::from_secs(10)) => log::warn!("closing connections still open after 10 s"),
    }
}

async fn handle(
    req: hyper::Request<hyper::body::Incoming>,
    ctx: Arc<routes::Ctx>,
) -> Result<hyper::Response<reply::Body>, Infallible> {
    let started = Instant::now();
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    // A page on an origin a live key lists may read the model API's reply.
    let cors_origin = (cors::is_model_api(&path) && method != hyper::Method::OPTIONS)
        .then(|| cors::listed_origin(req.headers(), &ctx.state))
        .flatten();
    let tag = metrics::Tag::new(&ctx.state.metrics, metrics::RouteKind::of(&method, &path));
    let mut response = routes::route(req, &ctx, &tag).await.unwrap_or_else(|e| e);
    if let Some(origin) = cors_origin {
        cors::allow(&mut response, origin);
    }
    if path.starts_with("/v1") || path.starts_with("/ai/") {
        // An API reply can carry another's bytes under another's content
        // type: an engine's, an upstream's, or a provider's on the network.
        // A browser that opened one as a page must run nothing from it.
        let h = response.headers_mut();
        h.insert("x-content-type-options", hyper::header::HeaderValue::from_static("nosniff"));
        h.insert(
            "content-security-policy",
            hyper::header::HeaderValue::from_static("default-src 'none'; sandbox; frame-ancestors 'none'"),
        );
        // Never the headers or the body: they hold keys and prompts.
        log::info!("{method} {path} {} {} ms", response.status().as_u16(), started.elapsed().as_millis());
    }
    Ok(ctx.state.metrics.observe(tag, started, response))
}
