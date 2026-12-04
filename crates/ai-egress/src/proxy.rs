//! The HTTP/1.1 forward proxy: plain HTTP forwarded, HTTPS through CONNECT,
//! and credential routes, which the proxy sends on over HTTPS with their
//! secret added. Under TLS recording a CONNECT goes to [`crate::tls`].

use std::collections::HashMap;
use std::convert::Infallible;
use std::fmt;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, RwLock, Weak};
use std::time::{Duration, Instant};

use http_body_util::combinators::UnsyncBoxBody;
use http_body_util::{BodyExt, Empty, Full};
use hyper::body::{Bytes, Incoming};
use hyper::client::conn::http1::SendRequest;
use hyper::header::{self, HeaderMap, HeaderName, HeaderValue};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode, Uri, Version};
use hyper_util::rt::{TokioIo, TokioTimer};
use rustls_platform_verifier::BuilderVerifierExt;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio_rustls::client::TlsStream;
use tokio_rustls::rustls::pki_types::{CertificateDer, ServerName};
use tokio_rustls::rustls::{self, ClientConfig, RootCertStore};
use tokio_rustls::TlsConnector;

use crate::ca::{pem, SessionCa};
use crate::clients::{canonical, Client, ClientId, ClientRegistration, Registry};
use crate::exchange::{Exchange, KeepLimits, Leg, TapBody, CUT_ACCESS_ENDED, CUT_BYTE_CAP, CUT_ERROR};
use crate::exit::{ConnectError, ExitIo};
use crate::policy::{normalize_host, ClientPolicy, ProviderPolicy, Refusal};
use crate::records::{BodyStore, RecordsHead, SessionLog, VerifyError};
use crate::routes::{NewRoute, Route, RouteCall, RouteError, RouteName, RouteStore};
use crate::{lock, now_ms, read, write, BoxError};

pub type ProxyBody = UnsyncBoxBody<Bytes, BoxError>;

/// The HTTP/1.1 client side of one connection to a site, sending bodies
/// through the tap that records them.
pub(crate) type Upstream = SendRequest<TapBody<Incoming>>;

/// Why a client couldn't be registered.
#[derive(Debug)]
pub enum RegisterError {
    /// The client's records file can't be opened, or its chain is broken.
    Records(VerifyError),
    /// The client's policy turns `record_tls` on, and the provider's policy
    /// sets `allow_tls_recording = false`.
    TlsRecordingForbidden,
    /// The certificate authority for TLS recording couldn't be made.
    Ca(String),
}

impl fmt::Display for RegisterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RegisterError::Records(e) => write!(f, "cannot open the session's records: {e}"),
            RegisterError::TlsRecordingForbidden => f.write_str(
                "the provider's policy forbids TLS recording (allow_tls_recording = false); \
                 ask again without record_tls",
            ),
            RegisterError::Ca(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for RegisterError {}

impl From<VerifyError> for RegisterError {
    fn from(e: VerifyError) -> Self {
        RegisterError::Records(e)
    }
}

/// What a client with TLS recording on trusts: its certificate authority,
/// and that authority together with the roots the proxy checks sites
/// against.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TlsTrust {
    /// The authority's certificate, PEM.
    pub ca_pem: String,
    /// The roots the proxy checks sites against, then the authority, PEM:
    /// a bundle that replaces a tool's own, as `SSL_CERT_FILE` does, and
    /// still lets it check a site the proxy tunnels unread.
    pub bundle_pem: String,
}

#[derive(Clone, Debug)]
pub struct EgressConfig {
    /// Holds `sessions/<id>.jsonl` and `bodies/`.
    pub records_dir: PathBuf,
    pub provider: ProviderPolicy,
    pub connect_timeout: Duration,
    /// How long a client may take to send a request's headers, so idle
    /// connections can't hold the proxy's sockets.
    pub header_read_timeout: Duration,
    /// The credential routes and their secrets. `None` keeps routes in
    /// memory only, until the proxy stops.
    pub routes_file: Option<PathBuf>,
    /// DER certificates that the HTTPS the proxy opens trusts, in place of
    /// the operating system's roots: to a credential route's API, and to a
    /// site under TLS recording. For tests against a local server.
    pub tls_roots: Option<Vec<Vec<u8>>>,
    /// Connections to the proxy one source address may hold open at once,
    /// [`MAX_CONNECTIONS_PER_ADDR`] unless set. Each one holds a socket of
    /// the service, and a tunnel a second one to its site, so a session that
    /// opened connections without end would take every socket the service
    /// may have. A connection past the limit is closed unanswered.
    pub max_connections_per_addr: usize,
}

/// The connections to the proxy one source address may hold open at once.
pub const MAX_CONNECTIONS_PER_ADDR: usize = 256;

impl EgressConfig {
    pub fn new(records_dir: impl Into<PathBuf>) -> Self {
        EgressConfig {
            records_dir: records_dir.into(),
            provider: ProviderPolicy::default(),
            connect_timeout: Duration::from_secs(10),
            header_read_timeout: Duration::from_secs(30),
            routes_file: None,
            tls_roots: None,
            max_connections_per_addr: MAX_CONNECTIONS_PER_ADDR,
        }
    }
}

#[derive(Debug)]
pub(crate) struct Shared {
    pub(crate) config: EgressConfig,
    registry: RwLock<Registry>,
    /// Open logs by session, kept weakly: a session re-registered while old
    /// requests still finish must share their log, or two writers would
    /// fork one file's chain.
    logs: Mutex<HashMap<ClientId, Weak<SessionLog>>>,
    /// Connections open to the proxy now, by source address.
    open: Mutex<HashMap<IpAddr, usize>>,
    /// When each source address last opened or ended a connection, so a
    /// session's idle check sees a connection that came and went between
    /// two looks.
    seen: Mutex<HashMap<IpAddr, std::time::Instant>>,
    bodies: BodyStore,
    pub(crate) routes: RouteStore,
    /// Read at the first HTTPS the proxy opens or the first trust bundle it
    /// writes: reading the operating system's roots takes a moment, and a
    /// proxy that does neither never needs them.
    roots: OnceLock<Result<Vec<CertificateDer<'static>>, String>>,
    tls: OnceLock<Result<Arc<ClientConfig>, String>>,
    /// Bytes carried for every client since the proxy started, both ways,
    /// as each client's byte cap counts them.
    carried: Arc<std::sync::atomic::AtomicU64>,
}

/// One of a source address's places for an open connection, given back
/// when the connection, and any tunnel it became, ends.
#[derive(Debug)]
pub(crate) struct ConnPlace {
    shared: Arc<Shared>,
    addr: IpAddr,
}

impl ConnPlace {
    /// A place for a connection from `addr`, or None when it holds
    /// [`EgressConfig::max_connections_per_addr`] already.
    fn take(shared: &Arc<Shared>, addr: IpAddr) -> Option<ConnPlace> {
        let mut open = lock(&shared.open);
        let n = open.entry(addr).or_insert(0);
        if *n >= shared.config.max_connections_per_addr {
            return None;
        }
        *n += 1;
        lock(&shared.seen).insert(addr, std::time::Instant::now());
        Some(ConnPlace { shared: shared.clone(), addr })
    }

    /// The place a request's connection holds, which a tunnel carries on.
    pub(crate) fn of(req: &Request<Incoming>) -> Option<Arc<ConnPlace>> {
        req.extensions().get::<Arc<ConnPlace>>().cloned()
    }
}

impl Drop for ConnPlace {
    fn drop(&mut self) {
        let mut open = lock(&self.shared.open);
        if let Some(n) = open.get_mut(&self.addr) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                open.remove(&self.addr);
            }
        }
        drop(open);
        lock(&self.shared.seen).insert(self.addr, std::time::Instant::now());
    }
}

/// A source address's connections to the proxy, for an idle check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConnectionActivity {
    /// Connections open now, tunnels included.
    pub open: usize,
    /// When it last opened or ended one, since the proxy started.
    pub last: Option<std::time::Instant>,
}

/// The internet access offer. Cheap to clone; clones share everything.
#[derive(Clone, Debug)]
pub struct Egress {
    shared: Arc<Shared>,
}

impl Shared {
    pub(crate) fn registry(&self) -> &RwLock<Registry> {
        &self.registry
    }
}

impl Egress {
    pub(crate) fn shared(&self) -> &Shared {
        &self.shared
    }
}

impl Egress {
    pub fn new(config: EgressConfig) -> io::Result<Egress> {
        let dir = &config.records_dir;
        let made = |e: io::Error| io::Error::new(e.kind(), format!("cannot make {}: {e}", dir.display()));
        std::fs::create_dir_all(dir.join("sessions")).map_err(made)?;
        let bodies = BodyStore::new(dir.join("bodies")).map_err(made)?;
        let routes = RouteStore::open(config.routes_file.clone())?;
        Ok(Egress {
            shared: Arc::new(Shared {
                config,
                registry: RwLock::new(Registry::default()),
                logs: Mutex::new(HashMap::new()),
                open: Mutex::new(HashMap::new()),
                seen: Mutex::new(HashMap::new()),
                bodies,
                routes,
                roots: OnceLock::new(),
                tls: OnceLock::new(),
                carried: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            }),
        })
    }

    /// Every credential route, without its secret, by name.
    pub fn routes(&self) -> Vec<Route> {
        self.shared.routes.list()
    }

    pub fn route(&self, name: &RouteName) -> Option<Route> {
        self.shared.routes.get(name).map(|e| e.route.clone())
    }

    /// Adds a route and writes it, with its secret, to the routes' file.
    /// No client may use it until it is given the route.
    pub fn add_route(&self, new: NewRoute) -> Result<Route, RouteError> {
        self.shared.routes.add(new, now_ms())
    }

    /// Removes a route and its secret, and takes it from every client, so a
    /// route added later by the same name is given to no one. A request
    /// already under way finishes.
    pub fn remove_route(&self, name: &RouteName) -> Result<Route, RouteError> {
        // Under the registry's lock, as `register` checks its routes, so a
        // client registered meanwhile can't keep the name.
        let registry = write(&self.shared.registry);
        let gone = self.shared.routes.remove(name)?;
        registry.drop_route(name);
        Ok(gone)
    }

    /// Replaces the credential routes a client may call. A name that is no
    /// route is left out, as at registration. Returns false for a client
    /// the proxy doesn't know.
    pub fn set_routes(&self, id: &ClientId, routes: impl IntoIterator<Item = RouteName>) -> bool {
        // Under the registry's lock, as `remove_route` takes a route from
        // every client, so a route removed meanwhile can't come back.
        let registry = write(&self.shared.registry);
        let Some(client) = registry.get(id) else { return false };
        client.set_routes(routes.into_iter().filter(|r| self.shared.routes.get(r).is_some()).collect());
        true
    }

    /// The credential routes a client may call, while it may use the proxy.
    pub fn client_routes(&self, id: &ClientId) -> Option<Vec<RouteName>> {
        read(&self.shared.registry).get(id).map(|c| c.routes())
    }

    /// Lets a session or service use the proxy. Registering an ID again
    /// replaces its credentials and policy and keeps its records; the
    /// registration it replaces ends as [`Egress::unregister`] ends one,
    /// and its open connections close. A credential route that doesn't
    /// exist is left out of its routes.
    ///
    /// With `record_tls` in the policy, the proxy makes a new certificate
    /// authority for the client, which [`Egress::tls_trust`] returns. It
    /// refuses when the provider's policy forbids TLS recording.
    pub fn register(&self, mut reg: ClientRegistration) -> Result<(), RegisterError> {
        let ca = match reg.policy.record_tls {
            true if !self.shared.config.provider.allow_tls_recording => {
                return Err(RegisterError::TlsRecordingForbidden)
            }
            true => Some(SessionCa::new(&reg.id, reg.policy.allow.as_deref()).map_err(RegisterError::Ca)?),
            false => None,
        };
        let log = {
            let mut logs = lock(&self.shared.logs);
            // Clients come and go, the far ends of others' tunnels among
            // them, so the logs no one holds any more are dropped here.
            logs.retain(|_, l| l.strong_count() > 0);
            match logs.get(&reg.id).and_then(Weak::upgrade) {
                Some(log) => log,
                None => {
                    let log = Arc::new(SessionLog::open(&self.records_path(&reg.id))?);
                    logs.insert(reg.id.clone(), Arc::downgrade(&log));
                    log
                }
            }
        };
        let mut registry = write(&self.shared.registry);
        reg.routes.retain(|r| self.shared.routes.get(r).is_some());
        let client = Client::new(reg, log, ca).counting_into(self.shared.carried.clone());
        if let Some(old) = registry.insert(client) {
            old.end_access();
        }
        Ok(())
    }

    /// Replaces a client's policy. TLS recording stays as the client's
    /// registration set it, with the authority made then: the client
    /// trusts that one, so `record_tls` here changes nothing.
    pub fn set_policy(&self, id: &ClientId, policy: ClientPolicy) -> bool {
        match read(&self.shared.registry).get(id) {
            Some(c) => {
                c.set_policy(policy);
                true
            }
            None => false,
        }
    }

    /// Ends a client's access and returns its records' head for the
    /// session record. Its open connections close: plain tunnels, tunnels
    /// under TLS recording, and the connections to sites its requests
    /// opened. No credential route's secret goes out for it once this
    /// returns, on any connection.
    ///
    /// A connection closes on its own task, and an exchange writes its
    /// record when it ends, so the records of exchanges still under way
    /// land after the head this returns. Call it after the session's
    /// network is down, or call [`Egress::unregister_settled`], which
    /// waits for them.
    ///
    /// Under TLS recording it also drops the client's certificate
    /// authority. The key goes from memory once no handshake that started
    /// before still holds it, and no new one can start.
    pub fn unregister(&self, id: &ClientId) -> Option<RecordsHead> {
        let client = write(&self.shared.registry).remove(id)?;
        client.end_access();
        let _ = client.log.sync();
        Some(client.log.head())
    }

    /// Ends a client's access as [`Egress::unregister`] does, then waits up
    /// to `within` for the exchanges that were under way to write their
    /// records, so the head it returns follows them. Past `within`, it
    /// returns the head as it is then.
    pub async fn unregister_settled(&self, id: &ClientId, within: Duration) -> Option<RecordsHead> {
        let client = write(&self.shared.registry).remove(id)?;
        client.end_access();
        let _ = tokio::time::timeout(within, client.settled()).await;
        let _ = client.log.sync();
        Some(client.log.head())
    }

    /// Whether the provider's policy lets a client turn TLS recording on.
    pub fn tls_recording_allowed(&self) -> bool {
        self.shared.config.provider.allow_tls_recording
    }

    /// What a client with TLS recording on must trust, while it may use the
    /// proxy: its certificate authority, alone and in a bundle. `None` for
    /// a client without TLS recording, or not registered. Neither holds a
    /// private key.
    pub fn tls_trust(&self, id: &ClientId) -> Option<TlsTrust> {
        let ca = read(&self.shared.registry).get(id)?.tls_ca()?;
        let ca_pem = ca.pem();
        let mut bundle_pem = String::new();
        // The roots the system's store holds now, for the sites the proxy
        // passes through untouched. On Windows that list misses a root
        // Windows hasn't fetched yet.
        if let Ok(roots) = roots(&self.shared) {
            for root in roots {
                bundle_pem.push_str(&pem("CERTIFICATE", root));
            }
        }
        bundle_pem.push_str(&ca_pem);
        Some(TlsTrust { ca_pem, bundle_pem })
    }

    /// The clients that may use the proxy now: sessions of this machine and
    /// holders of issued credentials, by ID.
    pub fn clients(&self) -> Vec<ClientId> {
        read(&self.shared.registry).ids()
    }

    /// Ends every client's access, as `unregister` does for one, for when
    /// the offer stops. Returns how many there were.
    pub fn unregister_all(&self) -> usize {
        let ids = self.clients();
        ids.iter().filter(|id| self.unregister(id).is_some()).count()
    }

    pub fn records_head(&self, id: &ClientId) -> Option<RecordsHead> {
        read(&self.shared.registry).get(id).map(|c| c.log.head())
    }

    pub fn records_path(&self, id: &ClientId) -> PathBuf {
        self.shared.config.records_dir.join("sessions").join(format!("{id}.jsonl"))
    }

    pub fn bodies(&self) -> &BodyStore {
        &self.shared.bodies
    }

    /// What connections `addr` holds to the proxy, and when it last opened
    /// or ended one.
    pub fn connection_activity(&self, addr: IpAddr) -> ConnectionActivity {
        let open = lock(&self.shared.open).get(&addr).copied().unwrap_or(0);
        let last = lock(&self.shared.seen).get(&addr).copied();
        ConnectionActivity { open, last }
    }

    /// The bytes the proxy carried for all its clients since it started,
    /// both ways: what each client's byte cap counts, summed.
    pub fn bytes_carried(&self) -> u64 {
        self.shared.carried.load(std::sync::atomic::Ordering::Relaxed)
    }

    pub fn bytes_used_today(&self, id: &ClientId) -> Option<u64> {
        read(&self.shared.registry).get(id).map(|c| c.used_today(now_ms()))
    }

    pub fn records_dir(&self) -> &Path {
        &self.shared.config.records_dir
    }

    /// Serves until the task is dropped or aborted.
    pub async fn serve(&self, listener: TcpListener) {
        loop {
            let (stream, peer) = match listener.accept().await {
                Ok(x) => x,
                // Running out of file descriptors or a reset during accept
                // passes; spinning on it wouldn't.
                Err(_) => {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    continue;
                }
            };
            let _ = stream.set_nodelay(true);
            let local = stream.local_addr().ok();
            // Dropping the stream, when its address holds every place,
            // closes it.
            self.spawn_connection(stream, peer, local);
        }
    }

    /// Serves one connection that reached this process another way than
    /// a listener of the proxy's: in a VM with no network device, the
    /// guest's connections come over vsock, and the backend that carried
    /// one knows which session it is. `peer` is that session's address,
    /// which identifies it as a connection from its own link would, and
    /// `local` the address the session sends its traffic to, which a
    /// credential route's absolute form names. The connection counts
    /// against `peer`'s limit, and is closed unanswered past it.
    pub fn serve_connection<S>(&self, stream: S, peer: SocketAddr, local: SocketAddr)
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        self.spawn_connection(stream, peer, Some(local));
    }

    fn spawn_connection<S>(&self, stream: S, peer: SocketAddr, local: Option<SocketAddr>)
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let Some(place) = ConnPlace::take(&self.shared, canonical(peer.ip())) else { return };
        let shared = self.shared.clone();
        tokio::spawn(async move {
            let timeout = shared.config.header_read_timeout;
            // Each request carries the place, so a tunnel, whose
            // connection outlives this task, keeps it until it ends.
            let place = Arc::new(place);
            let service = service_fn(move |mut req: Request<Incoming>| {
                req.extensions_mut().insert(place.clone());
                handle(shared.clone(), peer, local, req)
            });
            let _ = http1::Builder::new()
                .timer(TokioTimer::new())
                .header_read_timeout(timeout)
                .serve_connection(TokioIo::new(stream), service)
                .with_upgrades()
                .await;
        });
    }
}

async fn handle(
    shared: Arc<Shared>,
    peer: SocketAddr,
    local: Option<SocketAddr>,
    req: Request<Incoming>,
) -> Result<Response<ProxyBody>, Infallible> {
    let auth = req.headers().get(header::PROXY_AUTHORIZATION).map(|v| v.as_bytes().to_vec());
    let client = read(&shared.registry).identify(auth.as_deref(), peer.ip());
    let client = match client {
        Ok(c) => c,
        // Not recorded: without a session there is no file to put it in.
        Err(_) => return Ok(auth_required()),
    };
    if client.log.is_failed() {
        return Ok(refusal_response(Refusal::RecordsUnavailable));
    }
    // Not recorded either: recording each refusal would grow the file past
    // its limit.
    if client.log.full(shared.config.provider.max_session_records_bytes) {
        return Ok(refusal_response(Refusal::RecordsFull));
    }
    if req.method() == Method::CONNECT {
        Ok(connect(shared, client, req).await)
    } else if let Some(target) = route_target(req.uri(), local) {
        Ok(route(shared, client, req, target).await)
    } else {
        Ok(forward(shared, client, req).await)
    }
}

/// The path and query of a request for a credential route: one in origin
/// form, `GET /<route>/<path> HTTP/1.1`, or in absolute form addressed to
/// the proxy itself, as a client that sends everything through its proxy
/// writes it.
fn route_target(uri: &Uri, local: Option<SocketAddr>) -> Option<String> {
    let target = || uri.path_and_query().map(|p| p.as_str().to_string()).unwrap_or_else(|| "/".to_string());
    if uri.scheme().is_none() && uri.authority().is_none() {
        return Some(target());
    }
    let local = local?;
    let auth = uri.authority()?;
    let ip: IpAddr = normalize_host(auth.host()).parse().ok()?;
    let to_proxy = uri.scheme_str() == Some("http")
        && canonical(ip) == canonical(local.ip())
        && auth.port_u16().unwrap_or(80) == local.port();
    to_proxy.then(target)
}

pub(crate) struct Target {
    pub(crate) host: String,
    pub(crate) port: u16,
    pub(crate) path: Option<String>,
}

fn connect_target(uri: &Uri) -> Option<Target> {
    let auth = uri.authority()?;
    let port = auth.port_u16()?;
    Some(Target { host: normalize_host(auth.host()), port, path: None })
}

fn http_target(uri: &Uri) -> Option<Target> {
    // An absolute https URI would ask the proxy to make the TLS
    // connection itself; clients use CONNECT for https.
    if uri.scheme_str() != Some("http") {
        return None;
    }
    let auth = uri.authority()?;
    let path = uri.path_and_query().map(|p| p.as_str().to_string()).unwrap_or_else(|| "/".to_string());
    Some(Target { host: normalize_host(auth.host()), port: auth.port_u16().unwrap_or(80), path: Some(path) })
}

pub(crate) fn check(shared: &Shared, client: &Client, t: &Target) -> Result<(), Refusal> {
    if t.host.is_empty() {
        return Err(Refusal::BadRequest);
    }
    shared.config.provider.check_target(&t.host, t.port)?;
    client.admit(&t.host, Instant::now(), now_ms())
}

pub(crate) enum DialError {
    Refused(Refusal),
    Failed,
    TimedOut,
    /// The client's exit couldn't connect, or refused.
    Exit(ConnectError),
}

impl DialError {
    fn status(&self) -> u16 {
        match self {
            DialError::Refused(r) => r.status(),
            DialError::Failed => 502,
            DialError::TimedOut => 504,
            DialError::Exit(e) => e.status,
        }
    }

    /// Why, in words, for a cut record.
    pub(crate) fn reason(&self) -> String {
        match self {
            DialError::Refused(r) => r.reason().to_string(),
            DialError::Failed => "can't connect to the host".into(),
            DialError::TimedOut => "connecting to the host timed out".into(),
            DialError::Exit(e) => e.message.clone(),
        }
    }
}

/// A connection to a site: TCP from this machine, or a stream through the
/// client's exit.
pub(crate) type Conn = Box<dyn ExitIo>;

/// Connects to the target for `client`: through its exit when it has one,
/// else from this machine.
pub(crate) async fn dial(shared: &Shared, client: &Client, t: &Target) -> Result<Conn, DialError> {
    match client.exit() {
        Some(exit) => {
            // The exit's provider resolves and dials with its own time limit;
            // this one also covers reaching that provider.
            let limit = shared.config.connect_timeout * 3;
            match tokio::time::timeout(limit, exit.connect(&t.host, t.port)).await {
                Ok(Ok(s)) => Ok(s),
                Ok(Err(e)) => Err(DialError::Exit(ConnectError {
                    // The exit's provider chose the status; a 2xx in reply to
                    // a CONNECT would tell the client its tunnel is open.
                    status: if (400..600).contains(&e.status) { e.status } else { 502 },
                    message: format!("the internet access provider {}: {}", exit.name(), e.message),
                })),
                Err(_) => Err(DialError::TimedOut),
            }
        }
        None => Ok(Box::new(dial_here(shared, t).await?)),
    }
}

/// Resolves the host and connects to the first address the provider
/// allows. Each address is checked after resolution, so DNS can't point a
/// public name at a private address.
async fn dial_here(shared: &Shared, t: &Target) -> Result<TcpStream, DialError> {
    let provider = &shared.config.provider;
    let attempt = async {
        let addrs = tokio::net::lookup_host((t.host.as_str(), t.port)).await.map_err(|_| DialError::Failed)?;
        let mut refused = None;
        for addr in addrs {
            if let Err(r) = provider.check_addr(addr.ip()) {
                refused = Some(r);
                continue;
            }
            if let Ok(s) = TcpStream::connect(addr).await {
                let _ = s.set_nodelay(true);
                return Ok(s);
            }
        }
        Err(refused.map(DialError::Refused).unwrap_or(DialError::Failed))
    };
    tokio::time::timeout(shared.config.connect_timeout, attempt).await.unwrap_or(Err(DialError::TimedOut))
}

async fn connect(shared: Arc<Shared>, client: Arc<Client>, req: Request<Incoming>) -> Response<ProxyBody> {
    let time_ms = now_ms();
    let target = connect_target(req.uri());
    let t = target.unwrap_or(Target { host: String::new(), port: 0, path: None });
    let ex = Exchange::new(client.clone(), time_ms, "CONNECT", &t.host, t.port, None);
    if let Err(r) = check(&shared, &client, &t) {
        ex.refuse(r);
        return refusal_response(r);
    }
    if let Some(ca) = client.tls_ca() {
        return crate::tls::connect(shared, client, ca, req, ex, t).await;
    }
    open_tunnel(&shared, req, ex, &t).await
}

/// Dials the target, answers 200, and copies bytes both ways once the
/// client takes the tunnel. The record holds the host, port, time and
/// bytes.
pub(crate) async fn open_tunnel(
    shared: &Shared,
    req: Request<Incoming>,
    ex: Arc<Exchange>,
    t: &Target,
) -> Response<ProxyBody> {
    let upstream = match dial(shared, &ex.client, t).await {
        Ok(s) => s,
        Err(e) => return dial_failed(&ex, e),
    };
    ex.set_status(200);
    let place = ConnPlace::of(&req);
    let ended = ex.client.access_ended();
    tokio::spawn(async move {
        let _place = place;
        let upgraded = tokio::select! {
            up = hyper::upgrade::on(req) => up,
            () = ended => {
                ex.tunnel_done(0, 0, Some(CUT_ACCESS_ENDED));
                return;
            }
        };
        match upgraded {
            Ok(upgraded) => {
                let (up, down, cut) = tunnel(TokioIo::new(upgraded), upstream, &ex.client).await;
                ex.tunnel_done(up, down, cut);
            }
            Err(_) => ex.tunnel_done(0, 0, Some("the client never took the tunnel")),
        }
    });
    Response::new(empty())
}

/// Copies both ways until both sides close, or the byte cap, an error or
/// the end of the client's access ends it. Each direction runs on its own,
/// so a client that writes while the upstream writes can't deadlock the
/// pair.
pub(crate) async fn tunnel<C, U>(client_io: C, upstream: U, client: &Client) -> (u64, u64, Option<&'static str>)
where
    C: AsyncRead + AsyncWrite + Unpin,
    U: AsyncRead + AsyncWrite + Unpin,
{
    let (cr, cw) = tokio::io::split(client_io);
    let (ur, uw) = tokio::io::split(upstream);
    let (stop, stopped) = watch::channel(false);
    let up = pump(cr, uw, client, &stop, stopped.clone());
    let down = pump(ur, cw, client, &stop, stopped);
    let ((up_n, up_cut), (down_n, down_cut)) = tokio::join!(up, down);
    (up_n, down_n, up_cut.or(down_cut))
}

async fn pump<R, W>(
    mut r: R,
    mut w: W,
    client: &Client,
    stop: &watch::Sender<bool>,
    mut stopped: watch::Receiver<bool>,
) -> (u64, Option<&'static str>)
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut buf = vec![0u8; 16 * 1024];
    let mut total = 0u64;
    let ended = client.access_ended();
    tokio::pin!(ended);
    loop {
        let n = tokio::select! {
            res = r.read(&mut buf) => match res {
                Ok(0) => break,
                Ok(n) => n,
                Err(_) => {
                    stop.send_replace(true);
                    return (total, Some(CUT_ERROR));
                }
            },
            // The other direction hit the cap or an error and has reported it.
            _ = stopped.changed() => return (total, None),
            () = &mut ended => {
                stop.send_replace(true);
                return (total, Some(CUT_ACCESS_ENDED));
            }
        };
        let granted = client.take_bytes(n as u64, now_ms()) as usize;
        if granted > 0 {
            let wrote = tokio::select! {
                res = w.write_all(&buf[..granted]) => res.is_ok(),
                () = &mut ended => {
                    stop.send_replace(true);
                    return (total, Some(CUT_ACCESS_ENDED));
                }
            };
            if !wrote {
                stop.send_replace(true);
                return (total, Some(CUT_ERROR));
            }
            total += granted as u64;
        }
        if granted < n {
            stop.send_replace(true);
            let _ = w.shutdown().await;
            return (total, Some(CUT_BYTE_CAP));
        }
    }
    // Half-close: pass the end on and let the other direction finish.
    let _ = w.shutdown().await;
    (total, None)
}

async fn forward(shared: Arc<Shared>, client: Arc<Client>, req: Request<Incoming>) -> Response<ProxyBody> {
    let time_ms = now_ms();
    let method = req.method().as_str().to_string();
    let target = http_target(req.uri());
    let t = target.unwrap_or(Target { host: String::new(), port: 0, path: None });
    let ex = Exchange::new(client.clone(), time_ms, &method, &t.host, t.port, t.path.clone());
    if let Err(r) = check(&shared, &client, &t) {
        ex.refuse(r);
        return refusal_response(r);
    }
    let stream = match dial(&shared, &client, &t).await {
        Ok(s) => s,
        Err(e) => return dial_failed(&ex, e),
    };
    let host = if t.port == 80 { host_for_header(&t.host) } else { format!("{}:{}", host_for_header(&t.host), t.port) };
    let path = t.path.as_deref().unwrap_or("/");
    // The policy was checked for the URI's host, so the site must hear that
    // host, whatever Host the client wrote: a site on a shared address, as
    // behind a CDN, picks the site by Host, and another name there would
    // get past the lists. RFC 9112, section 3.2.2, asks the same of a proxy.
    let Ok(host) = HeaderValue::from_str(&host) else {
        ex.refuse(Refusal::BadRequest);
        return refusal_response(Refusal::BadRequest);
    };
    send(&shared, &client, ex, stream, req, path, move |headers| {
        headers.insert(header::HOST, host);
        Ok(())
    })
    .await
}

/// A request through a credential route: checked as any other, then sent
/// over HTTPS to the route's base URL with the secret in place of whatever
/// the client put there.
async fn route(
    shared: Arc<Shared>,
    client: Arc<Client>,
    req: Request<Incoming>,
    target: String,
) -> Response<ProxyBody> {
    let time_ms = now_ms();
    let method = req.method().as_str().to_string();
    let call = RouteCall::parse(&target);
    let entry = call.name.as_ref().filter(|n| client.may_use(n)).and_then(|n| shared.routes.get(n));
    let Some(entry) = entry else {
        // The target as the client sent it, which holds no secret: the
        // client never had one.
        let ex = Exchange::new(client.clone(), time_ms, &method, "", 0, Some(target.clone()));
        let refusal = match &call.name {
            Some(name) => {
                ex.set_route(name.as_str());
                Refusal::RouteNotGiven
            }
            None => Refusal::BadRequest,
        };
        ex.refuse(refusal);
        return refusal_response(refusal);
    };
    let out = entry.outgoing(call.rest, call.query);
    let recorded = match &out {
        Ok(o) => o.recorded.clone(),
        // Refused: the path after the route's name, as the client sent it.
        Err(_) => target.get(1 + entry.route.name.as_str().len()..).unwrap_or("").to_string(),
    };
    let t = Target { host: entry.base.host.clone(), port: entry.base.port, path: Some(recorded) };
    let ex = Exchange::new(client.clone(), time_ms, &method, &t.host, t.port, t.path.clone());
    ex.set_route(entry.route.name.as_str());
    let out = match out {
        Ok(o) => o,
        Err(r) => {
            ex.refuse(r);
            return refusal_response(r);
        }
    };
    if let Err(r) = check(&shared, &client, &t) {
        ex.refuse(r);
        return refusal_response(r);
    }
    let stream = match dial(&shared, &client, &t).await {
        Ok(s) => s,
        Err(e) => return dial_failed(&ex, e),
    };
    let tls = match tls_connect(&shared, &t.host, stream).await {
        Ok(s) => s,
        Err(why) => {
            ex.fail(502, &why);
            return text(StatusCode::BAD_GATEWAY, &why);
        }
    };
    let authority = HeaderValue::from_str(&entry.base.authority());
    let dropped = entry.header_name();
    let credential = out.header;
    let (sent, name) = (ex.clone(), entry.route.name.clone());
    send(&shared, &client, ex, tls, req, &out.path, |headers| {
        // The last look before the secret goes out: the client's access
        // may have ended, or the route been taken, while the proxy dialled.
        if !client.may_send_credential(&name) {
            return Err(Refusal::AccessEnded);
        }
        sent.set_credential(out.credential_sha256);
        if let Some(name) = dropped {
            headers.remove(name);
        }
        if let Ok(host) = authority {
            headers.insert(header::HOST, host);
        }
        if let Some((name, value)) = credential {
            headers.insert(name, value);
        }
        Ok(())
    })
    .await
}

/// The roots the HTTPS the proxy opens is checked against: the config's,
/// else the operating system's.
fn load_roots(configured: Option<&[Vec<u8>]>) -> Result<Vec<CertificateDer<'static>>, String> {
    let roots: Vec<CertificateDer<'static>> = match configured {
        Some(ders) => ders.iter().map(|d| CertificateDer::from(d.clone())).collect(),
        None => rustls_native_certs::load_native_certs().certs,
    };
    if roots.is_empty() {
        return Err("no TLS root certificates found on this machine".into());
    }
    Ok(roots)
}

pub(crate) fn roots(shared: &Shared) -> Result<&[CertificateDer<'static>], String> {
    match shared.roots.get_or_init(|| load_roots(shared.config.tls_roots.as_deref())) {
        Ok(r) => Ok(r),
        Err(e) => Err(e.clone()),
    }
}

/// The TLS client for the HTTPS the proxy opens: HTTP/1.1 and rustls'
/// default versions. The config's roots check the site when it names some.
/// Otherwise the operating system checks it, as it does for the service's
/// own clients (`ai_models::tls`): on Windows, CryptoAPI fetches a root the
/// store lacks, which a list of the store's roots read once never has.
/// [`roots`] still lists the system's roots for a client's trust bundle.
fn tls_config(shared: &Shared) -> Result<Arc<ClientConfig>, String> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let builder = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("cannot set up TLS: {e}"))?;
    let mut config = if shared.config.tls_roots.is_some() {
        let mut store = RootCertStore::empty();
        for der in roots(shared)? {
            store.add(der.clone()).map_err(|e| format!("a TLS root is unusable: {e}"))?;
        }
        builder.with_root_certificates(store).with_no_client_auth()
    } else {
        builder
            .with_platform_verifier()
            .map_err(|e| format!("cannot use this computer's certificate check: {e}"))?
            .with_no_client_auth()
    };
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(Arc::new(config))
}

pub(crate) fn client_config(shared: &Shared) -> Result<Arc<ClientConfig>, String> {
    shared.tls.get_or_init(|| tls_config(shared)).clone()
}

async fn tls_connect(shared: &Shared, host: &str, stream: Conn) -> Result<TlsStream<Conn>, String> {
    let config = client_config(shared)?;
    let name = ServerName::try_from(host.to_string()).map_err(|_| format!("{host} is not a name TLS can check"))?;
    let handshake = TlsConnector::from(config).connect(name, stream);
    match tokio::time::timeout(shared.config.connect_timeout, handshake).await {
        Ok(Ok(s)) => Ok(s),
        Ok(Err(e)) => Err(format!("TLS with the host failed: {e}")),
        Err(_) => Err("TLS with the host timed out".into()),
    }
}

/// Opens HTTP/1.1 on `stream` for `client`. The connection runs on its
/// own task until the site or the proxy closes it, or the client's access
/// ends.
pub(crate) async fn http1_upstream<S>(stream: S, client: &Client) -> Result<Upstream, String>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .map_err(|_| "upstream handshake failed".to_string())?;
    let ended = client.access_ended();
    tokio::spawn(async move {
        tokio::select! {
            _ = conn => {}
            () = ended => {}
        }
    });
    Ok(sender)
}

/// Sends the request on `stream` and streams the answer back, as
/// [`exchange`] does.
async fn send<S>(
    shared: &Shared,
    client: &Client,
    ex: Arc<Exchange>,
    stream: S,
    req: Request<Incoming>,
    path: &str,
    prepare: impl FnOnce(&mut HeaderMap) -> Result<(), Refusal>,
) -> Response<ProxyBody>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let mut sender = match http1_upstream(stream, client).await {
        Ok(s) => s,
        Err(why) => {
            ex.fail(502, &why);
            return text(StatusCode::BAD_GATEWAY, &why);
        }
    };
    exchange(shared, client, ex, &mut sender, req, path, prepare).await
}

/// Sends the request on `sender`, which must be ready, and streams the
/// answer back, both bodies through taps that count, hash and keep them.
/// `prepare` sets the headers once the hop-by-hop ones are gone, the last
/// step before the request goes out; when it refuses, the refusal is the
/// answer.
pub(crate) async fn exchange(
    shared: &Shared,
    client: &Client,
    ex: Arc<Exchange>,
    sender: &mut Upstream,
    req: Request<Incoming>,
    path: &str,
    prepare: impl FnOnce(&mut HeaderMap) -> Result<(), Refusal>,
) -> Response<ProxyBody> {
    let keep = client.policy().record_bodies;
    let provider = &shared.config.provider;
    let limits = KeepLimits { body: provider.max_kept_body_bytes, session: provider.max_session_kept_bytes };
    if keep && (client.log.kept_full() || client.log.kept_bytes() >= limits.session) {
        ex.refuse(Refusal::KeptFull);
        return refusal_response(Refusal::KeptFull);
    }
    let writer = || if keep { shared.bodies.begin().ok() } else { None };

    let Ok(uri) = path.parse::<Uri>() else {
        ex.refuse(Refusal::BadRequest);
        return refusal_response(Refusal::BadRequest);
    };
    let (parts, body) = req.into_parts();
    let mut headers = parts.headers;
    strip_hop_by_hop(&mut headers);
    if let Err(r) = prepare(&mut headers) {
        ex.refuse(r);
        return refusal_response(r);
    }
    let mut out = Request::new(TapBody::new(body, Leg::Up, ex.clone(), writer(), limits));
    *out.method_mut() = parts.method;
    *out.version_mut() = Version::HTTP_11;
    *out.headers_mut() = headers;
    *out.uri_mut() = uri;

    let resp = match sender.send_request(out).await {
        Ok(r) => r,
        Err(_) => {
            ex.fail(502, "upstream failed");
            return text(StatusCode::BAD_GATEWAY, "upstream failed");
        }
    };
    ex.set_status(resp.status().as_u16());
    let (mut parts, body) = resp.into_parts();
    strip_hop_by_hop(&mut parts.headers);
    let body = TapBody::new(body, Leg::Down, ex, writer(), limits);
    Response::from_parts(parts, body.boxed_unsync())
}

pub(crate) fn host_for_header(host: &str) -> String {
    if host.contains(':') {
        format!("[{host}]")
    } else {
        host.to_string()
    }
}

/// Headers for one hop only. Proxy-Authorization is among them, so a
/// session's proxy password never reaches the site it visits.
pub(crate) fn strip_hop_by_hop(headers: &mut HeaderMap) {
    let named: Vec<HeaderName> = headers
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .filter_map(|t| HeaderName::from_bytes(t.trim().as_bytes()).ok())
        .collect();
    for name in named {
        headers.remove(name);
    }
    for name in [
        header::CONNECTION,
        header::PROXY_AUTHENTICATE,
        header::PROXY_AUTHORIZATION,
        header::TE,
        header::TRAILER,
        header::TRANSFER_ENCODING,
        header::UPGRADE,
        header::EXPECT,
        HeaderName::from_static("keep-alive"),
        HeaderName::from_static("proxy-connection"),
    ] {
        headers.remove(name);
    }
}

pub(crate) fn dial_failed(ex: &Exchange, e: DialError) -> Response<ProxyBody> {
    match e {
        DialError::Refused(r) => {
            ex.refuse(r);
            refusal_response(r)
        }
        DialError::Failed => {
            ex.fail(e.status(), "can't connect to the host");
            text(StatusCode::BAD_GATEWAY, "can't connect to the host")
        }
        DialError::TimedOut => {
            ex.fail(e.status(), "connecting to the host timed out");
            text(StatusCode::GATEWAY_TIMEOUT, "connecting to the host timed out")
        }
        DialError::Exit(c) => {
            ex.fail(c.status, &c.message);
            text(StatusCode::from_u16(c.status).unwrap_or(StatusCode::BAD_GATEWAY), &c.message)
        }
    }
}

pub(crate) fn empty() -> ProxyBody {
    Empty::<Bytes>::new().map_err(|never| match never {}).boxed_unsync()
}

pub(crate) fn text(status: StatusCode, msg: &str) -> Response<ProxyBody> {
    let mut r =
        Response::new(Full::new(Bytes::from(format!("{msg}\n"))).map_err(|never| match never {}).boxed_unsync());
    *r.status_mut() = status;
    r.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain; charset=utf-8"));
    r
}

/// The header names the reason in a stable form, so an agent's harness can
/// tell a policy refusal from a site's own 403.
pub(crate) fn refusal_response(r: Refusal) -> Response<ProxyBody> {
    let mut resp = text(StatusCode::from_u16(r.status()).unwrap_or(StatusCode::FORBIDDEN), r.reason());
    resp.headers_mut().insert("x-6529-egress-refused", HeaderValue::from_static(r.reason()));
    resp
}

fn auth_required() -> Response<ProxyBody> {
    let mut r = text(StatusCode::PROXY_AUTHENTICATION_REQUIRED, "proxy credentials required");
    r.headers_mut().insert(header::PROXY_AUTHENTICATE, HeaderValue::from_static("Basic realm=\"6529 AI egress\""));
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hop_by_hop_headers_are_stripped() {
        let mut h = HeaderMap::new();
        h.insert(header::CONNECTION, HeaderValue::from_static("close, x-private"));
        h.insert("x-private", HeaderValue::from_static("1"));
        h.insert(header::PROXY_AUTHORIZATION, HeaderValue::from_static("Basic abc"));
        h.insert("proxy-connection", HeaderValue::from_static("keep-alive"));
        h.insert(header::ACCEPT, HeaderValue::from_static("*/*"));
        strip_hop_by_hop(&mut h);
        assert_eq!(h.len(), 1);
        assert!(h.contains_key(header::ACCEPT));
    }

    #[test]
    fn targets_parse() {
        let t = http_target(&"http://Example.com./a?b=1".parse().unwrap()).unwrap();
        assert_eq!((t.host.as_str(), t.port, t.path.as_deref()), ("example.com", 80, Some("/a?b=1")));
        assert!(http_target(&"https://example.com/".parse().unwrap()).is_none());
        assert!(http_target(&"/relative".parse().unwrap()).is_none());
        let c = connect_target(&"[::1]:443".parse().unwrap()).unwrap();
        assert_eq!((c.host.as_str(), c.port), ("::1", 443));
        assert!(connect_target(&"example.com".parse().unwrap()).is_none());
    }

    #[test]
    fn route_requests_are_origin_form_or_addressed_to_the_proxy() {
        let local: SocketAddr = "127.0.0.1:3128".parse().unwrap();
        let uri = |u: &str| u.parse::<Uri>().unwrap();
        assert_eq!(route_target(&uri("/gh/user?a=1"), Some(local)).as_deref(), Some("/gh/user?a=1"));
        assert_eq!(route_target(&uri("http://127.0.0.1:3128/gh/user"), Some(local)).as_deref(), Some("/gh/user"));
        let mapped: SocketAddr = "[::ffff:127.0.0.1]:3128".parse().unwrap();
        assert!(route_target(&uri("http://127.0.0.1:3128/gh"), Some(mapped)).is_some());
        assert!(route_target(&uri("http://127.0.0.1:3129/gh"), Some(local)).is_none());
        assert!(route_target(&uri("http://example.com:3128/gh"), Some(local)).is_none());
        assert!(route_target(&uri("https://127.0.0.1:3128/gh"), Some(local)).is_none());
        assert!(route_target(&uri("example.com:443"), Some(local)).is_none());
    }

    #[test]
    fn every_client_ends_at_once_and_keeps_its_records() {
        let dir = std::env::temp_dir().join(format!("ai-egress-unregister-all-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let egress = Egress::new(EgressConfig::new(&dir)).unwrap();
        let ids: Vec<ClientId> = ["b", "a"].iter().map(|n| ClientId::new(n).unwrap()).collect();
        for id in &ids {
            egress.register(ClientRegistration::with_token(id.clone(), "pw", ClientPolicy::default())).unwrap();
        }
        assert_eq!(egress.clients(), [ClientId::new("a").unwrap(), ClientId::new("b").unwrap()]);
        assert_eq!(egress.unregister_all(), 2);
        assert!(egress.clients().is_empty());
        assert!(egress.records_path(&ids[0]).is_file(), "the records stay on disk");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
