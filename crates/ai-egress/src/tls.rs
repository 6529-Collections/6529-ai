//! TLS recording: a CONNECT whose TLS the proxy ends, so each HTTPS request
//! inside is checked, sent through a credential route and recorded as a
//! plain HTTP request is.
//!
//! For each CONNECT from a client with TLS recording on:
//!
//! 1. A host on the client's `tls_passthrough` list goes through a plain
//!    tunnel. One the proxy found it can't read before goes through a
//!    plain tunnel or is refused, as the client's `tls_unrecordable`
//!    says. A host whose certificate from the proxy the client refused
//!    counts only when that says `tunnel`.
//! 2. The proxy opens TLS to the site first and checks its certificate
//!    against the roots it trusts. A certificate that fails answers the
//!    CONNECT with 502: the client can no longer see the site's own
//!    certificate, so the proxy must not hide a bad one. A site that asks
//!    for a client certificate can't be read, and goes as step 1 says.
//! 3. It answers 200 and reads the client's ClientHello without answering
//!    it. A server name other than the CONNECT's host closes the tunnel,
//!    so a client can't reach one host under another's policy. A client
//!    that offers ALPN without HTTP/1.1 can't be read; its ClientHello
//!    goes to the site through a plain tunnel, or the tunnel closes.
//! 4. It finishes the client's handshake with a certificate for the host,
//!    signed by the client's authority, and HTTP/1.1. A client that
//!    refuses that certificate, as one that pins the site's does, leaves
//!    the host marked for the client's life.
//! 5. It serves HTTP/1.1 inside, one request at a time, over one
//!    connection to the site that it opens again when the site closes it.
//!    HTTP/2 is never offered on either side.

use std::convert::Infallible;
use std::io;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll};

use hyper::body::Incoming;
use hyper::header::{self, HeaderValue};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::{TokioIo, TokioTimer};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio_rustls::client::TlsStream;
use tokio_rustls::rustls::client::ResolvesClientCert;
use tokio_rustls::rustls::pki_types::ServerName;
use tokio_rustls::rustls::sign::CertifiedKey;
use tokio_rustls::rustls::{self, AlertDescription, SignatureScheme};
use tokio_rustls::{TlsAcceptor, TlsConnector};

use crate::ca::SessionCa;
use crate::clients::Client;
use crate::exchange::{Exchange, CUT_ACCESS_ENDED};
use crate::now_ms;
use crate::policy::{normalize_host, Refusal, TlsFallback};
use crate::proxy::{
    check, client_config, dial, dial_failed, empty, exchange, host_for_header, http1_upstream, open_tunnel,
    refusal_response, text, tunnel, Conn, DialError, ProxyBody, Shared, Target, Upstream,
};
use crate::records::TlsHandling;

/// The longest ClientHello the proxy reads before it gives up. One with a
/// post-quantum key share is under 2 KiB.
const MAX_HELLO: usize = 64 * 1024;

const PASSTHROUGH: &str = "the host is on the session's tls_passthrough list";
const WANTS_CLIENT_CERT: &str = "the site asks for a client certificate";
const REFUSED_CERT: &str = "the client refused the proxy's certificate for this host, as a client that pins \
                            the site's certificate does";
const NO_REQUEST: &str = "the client closed the tunnel after TLS without a request, as a client does that \
                          refuses the proxy's certificate once the handshake is over";
const WAITED: &str = "the client sent no request before the proxy's header timeout, as the client of a \
                      protocol whose server speaks first does";

/// A CONNECT from a client with TLS recording on, once the policy let it
/// through.
pub(crate) async fn connect(
    shared: Arc<Shared>,
    client: Arc<Client>,
    ca: Arc<SessionCa>,
    req: Request<Incoming>,
    ex: Arc<Exchange>,
    t: Target,
) -> Response<ProxyBody> {
    let policy = client.policy();
    if policy.tls_passthrough.iter().any(|p| p.matches(&t.host)) {
        ex.set_tls(Some(TlsHandling::Tunneled), Some(PASSTHROUGH));
        return open_tunnel(&shared, req, ex, &t).await;
    }
    // A client without the authority refuses the proxy's certificate as a
    // pinning one does, and the proxy can't tell them apart. Under
    // `refuse` the proxy goes on reading the host, so one such tool can't
    // block every other in the session; each refusal is recorded.
    let remembered = client
        .unrecordable(&t.host)
        .filter(|why| why != REFUSED_CERT || policy.tls_unrecordable == TlsFallback::Tunnel);
    let known = remembered.or_else(|| {
        (!ca.covers(&t.host)).then(|| {
            "the session's certificate authority was made for the allowlist it had then, which doesn't name \
             this host"
                .to_string()
        })
    });
    if let Some(why) = known {
        return unrecordable(&shared, &client, req, ex, &t, &why).await;
    }
    let stream = match dial(&shared, &client, &t).await {
        Ok(s) => s,
        Err(e) => return dial_failed(&ex, e),
    };
    let site = match site_tls(&shared, &t.host, stream).await {
        Ok(s) => s,
        Err(SiteTls::WantsClientCert) => {
            client.mark_unrecordable(&t.host, WANTS_CLIENT_CERT);
            return unrecordable(&shared, &client, req, ex, &t, WANTS_CLIENT_CERT).await;
        }
        Err(SiteTls::Failed(why)) => {
            ex.fail(502, &why);
            return text(StatusCode::BAD_GATEWAY, &why);
        }
    };
    ex.set_status(200);
    ex.set_tls(Some(TlsHandling::Recorded), None);
    let place = crate::proxy::ConnPlace::of(&req);
    let ended = client.access_ended();
    tokio::spawn(async move {
        let _place = place;
        let upgraded = tokio::select! {
            up = hyper::upgrade::on(req) => up,
            () = ended => {
                ex.tunnel_done(0, 0, Some(CUT_ACCESS_ENDED));
                return;
            }
        };
        let (up, down, cut) = match upgraded {
            Ok(upgraded) => serve(&shared, &client, ca, &ex, &t, site, TokioIo::new(upgraded)).await,
            Err(_) => (0, 0, Some("the client never took the tunnel".to_string())),
        };
        ex.tunnel_done(up, down, cut.as_deref());
    });
    Response::new(empty())
}

/// HTTPS the proxy can't read, before it has answered the CONNECT: a plain
/// tunnel or a refusal, as the client's policy says, and the reason in
/// the record either way.
async fn unrecordable(
    shared: &Shared,
    client: &Client,
    req: Request<Incoming>,
    ex: Arc<Exchange>,
    t: &Target,
    why: &str,
) -> Response<ProxyBody> {
    match client.policy().tls_unrecordable {
        TlsFallback::Tunnel => {
            ex.set_tls(Some(TlsHandling::Tunneled), Some(why));
            open_tunnel(shared, req, ex, t).await
        }
        TlsFallback::Refuse => {
            ex.set_tls(None, Some(why));
            ex.refuse(Refusal::TlsUnrecordable);
            let mut resp = refusal_response(Refusal::TlsUnrecordable);
            if let Ok(v) = HeaderValue::from_str(why) {
                resp.headers_mut().insert("x-6529-egress-tls-reason", v);
            }
            resp
        }
    }
}

/// The tunnel, from the client's ClientHello to its last request, or until
/// the client's access ends, which closes it at once. Returns the TLS bytes
/// each way between the client and the proxy, and why it ended early, if
/// it did.
async fn serve<IO>(
    shared: &Arc<Shared>,
    client: &Arc<Client>,
    ca: Arc<SessionCa>,
    ex: &Exchange,
    t: &Target,
    site: TlsStream<Conn>,
    io: IO,
) -> (u64, u64, Option<String>)
where
    IO: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let counts = Arc::new(Counts::default());
    let io = Counted { inner: io, counts: counts.clone() };
    let ended = client.access_ended();
    let cut = tokio::select! {
        cut = serve_counted(shared, client, ca, ex, t, site, io) => cut,
        () = ended => Some(CUT_ACCESS_ENDED.to_string()),
    };
    (counts.up.load(Ordering::Relaxed), counts.down.load(Ordering::Relaxed), cut)
}

/// [`serve`] on a stream that counts its bytes. Returns why the tunnel
/// ended early, if it did.
#[allow(clippy::too_many_arguments)]
async fn serve_counted<IO>(
    shared: &Arc<Shared>,
    client: &Arc<Client>,
    ca: Arc<SessionCa>,
    ex: &Exchange,
    t: &Target,
    site: TlsStream<Conn>,
    mut io: Counted<IO>,
) -> Option<String>
where
    IO: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let wait = shared.config.header_read_timeout;
    let hello = match tokio::time::timeout(wait, read_client_hello(&mut io)).await {
        Ok(Ok(h)) => h,
        Ok(Err(why)) => return Some(why),
        Err(_) => return Some("the client sent no TLS ClientHello in time".into()),
    };
    if let Some(name) = &hello.server_name {
        if normalize_host(name) != t.host {
            return Some(format!("the client's TLS names {name}, not the CONNECT's host {}", t.host));
        }
    }
    if let Some(offered) = hello.alpn.as_ref().filter(|list| !list.iter().any(|p| p == b"http/1.1")) {
        let names: Vec<String> = offered.iter().map(|p| String::from_utf8_lossy(p).into_owned()).collect();
        let why =
            format!("the client's TLS offers {} and not HTTP/1.1, the only protocol the proxy reads", names.join(", "));
        drop(site);
        return match client.policy().tls_unrecordable {
            TlsFallback::Refuse => {
                ex.set_tls(None, Some(&why));
                Some(Refusal::TlsUnrecordable.reason().to_string())
            }
            TlsFallback::Tunnel => {
                ex.set_tls(Some(TlsHandling::Tunneled), Some(&why));
                // `io` still counts every byte, the ClientHello's included.
                replay_into_tunnel(shared, client, t, hello.bytes, io).await
            }
        };
    }
    let config = match ca.server_config(&t.host) {
        Ok(c) => c,
        Err(why) => return Some(why),
    };
    // From here the handshake needs the host's certificate only; the
    // authority's key can go once the client's access ends.
    drop(ca);
    let rewound = Rewind { prefix: hello.bytes, at: 0, inner: io };
    let tls = match tokio::time::timeout(wait, TlsAcceptor::from(config).accept(rewound)).await {
        Ok(Ok(s)) => s,
        Ok(Err(e)) => {
            if let Some(alert) = refused_certificate(&e) {
                client.mark_unrecordable(&t.host, REFUSED_CERT);
                return Some(format!("the client refused the proxy's certificate, with the TLS alert {alert:?}"));
            }
            return Some(format!("TLS with the client failed: {e}"));
        }
        Err(_) => return Some("TLS with the client timed out".into()),
    };
    let site = match http1_upstream(site, client).await {
        Ok(s) => s,
        Err(why) => return Some(why),
    };
    let inside = Arc::new(Inside {
        shared: shared.clone(),
        client: client.clone(),
        host: t.host.clone(),
        port: t.port,
        site: tokio::sync::Mutex::new(Some(site)),
        requests: AtomicU64::new(0),
    });
    let served = {
        let inside = inside.clone();
        let service = service_fn(move |req| request(inside.clone(), req));
        http1::Builder::new()
            .timer(TokioTimer::new())
            .header_read_timeout(wait)
            .serve_connection(TokioIo::new(tls), service)
            .await
    };
    // A client that goes quiet between requests, or closes, ends the
    // tunnel normally. Bytes that aren't HTTP/1.1 don't.
    let (cut, timed_out) = match served {
        Err(e) if e.is_parse() => (Some("the client sent something other than HTTP/1.1 inside TLS".to_string()), false),
        Err(e) => (None, e.is_timeout()),
        Ok(()) => (None, false),
    };
    if cut.is_none() && inside.requests.load(Ordering::Relaxed) == 0 {
        // Not marked unreadable: a client that opens connections ahead of
        // need closes this way too.
        ex.set_tls(Some(TlsHandling::Recorded), Some(if timed_out { WAITED } else { NO_REQUEST }));
    }
    cut
}

/// Sends what the client already sent to the site over a new connection,
/// then copies both ways as a plain tunnel does. Returns why it ended
/// early, if it did.
async fn replay_into_tunnel<IO>(shared: &Shared, client: &Client, t: &Target, hello: Vec<u8>, io: IO) -> Option<String>
where
    IO: AsyncRead + AsyncWrite + Unpin,
{
    let mut site = match dial(shared, client, t).await {
        Ok(s) => s,
        Err(e) => return Some(e.reason()),
    };
    let granted = client.take_bytes(hello.len() as u64, now_ms());
    if granted < hello.len() as u64 {
        return Some(crate::exchange::CUT_BYTE_CAP.into());
    }
    if site.write_all(&hello).await.is_err() {
        return Some(crate::exchange::CUT_ERROR.into());
    }
    let (_, _, cut) = tunnel(io, site, client).await;
    cut.map(str::to_string)
}

/// One CONNECT's view of the site, shared by the requests inside it.
struct Inside {
    shared: Arc<Shared>,
    client: Arc<Client>,
    host: String,
    port: u16,
    /// The connection to the site, between requests. HTTP/1.1 inside the
    /// tunnel runs one request at a time, so nothing waits on the lock.
    site: tokio::sync::Mutex<Option<Upstream>>,
    requests: AtomicU64,
}

/// One HTTPS request inside a TLS-recording tunnel, handled as `forward`
/// handles plain HTTP: checked, recorded, and sent through a credential
/// route when one of the client's routes has this host and path.
async fn request(inside: Arc<Inside>, req: Request<Incoming>) -> Result<Response<ProxyBody>, Infallible> {
    let (shared, client) = (&inside.shared, &inside.client);
    inside.requests.fetch_add(1, Ordering::Relaxed);
    // Not recorded, as on plain HTTP.
    if client.log.full(shared.config.provider.max_session_records_bytes) {
        return Ok(refusal_response(Refusal::RecordsFull));
    }
    let time_ms = now_ms();
    let method = req.method().as_str().to_string();
    let target = req.uri().path_and_query().map(|p| p.as_str().to_string()).unwrap_or_else(|| "/".to_string());
    let routed =
        shared.routes.for_https(&client.routes(), &inside.host, inside.port, &target).map(|(entry, rest, query)| {
            let out = entry.outgoing(rest, query);
            (entry, out)
        });
    // The path the site gets, without a secret a route puts in the query.
    let recorded = match &routed {
        Some((_, Ok(out))) => out.recorded.clone(),
        _ => target.clone(),
    };
    let t = Target { host: inside.host.clone(), port: inside.port, path: Some(recorded) };
    let ex = Exchange::new(client.clone(), time_ms, &method, &t.host, t.port, t.path.clone());
    ex.set_tls(Some(TlsHandling::Recorded), None);
    if let Some((entry, _)) = &routed {
        ex.set_route(entry.route.name.as_str());
    }
    let refuse = |r: Refusal| {
        ex.refuse(r);
        Ok(refusal_response(r))
    };
    if !client.live() {
        return refuse(Refusal::AccessEnded);
    }
    if client.log.is_failed() {
        return refuse(Refusal::RecordsUnavailable);
    }
    if !names_the_tunnel(&req, &inside) {
        return refuse(Refusal::OtherHost);
    }
    let out = match routed {
        Some((entry, Ok(out))) => Some((entry, out)),
        Some((_, Err(r))) => return refuse(r),
        None => None,
    };
    if let Err(r) = check(shared, client, &t) {
        return refuse(r);
    }

    let mut slot = inside.site.lock().await;
    let kept = match slot.take() {
        Some(mut s) => s.ready().await.is_ok().then_some(s),
        None => None,
    };
    let mut site = match kept {
        Some(s) => s,
        // The site closed the connection between requests: open another,
        // checked as the first was.
        None => match reconnect(shared, client, &t).await {
            Ok(s) => s,
            Err(Reconnect::Dial(e)) => return Ok(dial_failed(&ex, e)),
            Err(Reconnect::Failed(why)) => {
                ex.fail(502, &why);
                return Ok(text(StatusCode::BAD_GATEWAY, &why));
            }
        },
    };
    let authority =
        if t.port == 443 { host_for_header(&t.host) } else { format!("{}:{}", host_for_header(&t.host), t.port) };
    let resp = match out {
        Some((entry, out)) => {
            let dropped = entry.header_name();
            let credential = out.header;
            let host = HeaderValue::from_str(&entry.base.authority());
            let sent = ex.clone();
            exchange(shared, client, ex, &mut site, req, &out.path, |headers| {
                // The last look before the secret goes out: the client's
                // access may have ended, or the route been taken, since the
                // checks above.
                if !client.may_send_credential(&entry.route.name) {
                    return Err(Refusal::AccessEnded);
                }
                sent.set_credential(out.credential_sha256);
                if let Some(name) = dropped {
                    headers.remove(name);
                }
                if let Ok(host) = host {
                    headers.insert(header::HOST, host);
                }
                if let Some((name, value)) = credential {
                    headers.insert(name, value);
                }
                Ok(())
            })
            .await
        }
        None => {
            exchange(shared, client, ex, &mut site, req, &target, move |headers| {
                if !headers.contains_key(header::HOST) {
                    if let Ok(v) = HeaderValue::from_str(&authority) {
                        headers.insert(header::HOST, v);
                    }
                }
                Ok(())
            })
            .await
        }
    };
    *slot = Some(site);
    Ok(resp)
}

/// Whether a request inside the tunnel names the tunnel's host, in its
/// `Host` header and in an absolute target if it has one. A port, where
/// given, must be the tunnel's.
fn names_the_tunnel(req: &Request<Incoming>, inside: &Inside) -> bool {
    let same = |authority: &str| {
        let Ok(a) = authority.parse::<hyper::http::uri::Authority>() else { return false };
        normalize_host(a.host()) == inside.host && a.port_u16().is_none_or(|p| p == inside.port)
    };
    if let Some(a) = req.uri().authority() {
        if !same(a.as_str()) {
            return false;
        }
    }
    // Every Host header, not the first only: a site that reads a second one
    // would serve a host the policy never saw.
    req.headers().get_all(header::HOST).iter().all(|v| v.to_str().is_ok_and(same))
}

enum Reconnect {
    Dial(DialError),
    Failed(String),
}

async fn reconnect(shared: &Shared, client: &Client, t: &Target) -> Result<Upstream, Reconnect> {
    let stream = dial(shared, client, t).await.map_err(Reconnect::Dial)?;
    let tls = site_tls(shared, &t.host, stream).await.map_err(|e| match e {
        SiteTls::WantsClientCert => Reconnect::Failed(WANTS_CLIENT_CERT.to_string()),
        SiteTls::Failed(why) => Reconnect::Failed(why),
    })?;
    let mut sender = http1_upstream(tls, client).await.map_err(Reconnect::Failed)?;
    sender.ready().await.map_err(|_| Reconnect::Failed("upstream handshake failed".into()))?;
    Ok(sender)
}

enum SiteTls {
    WantsClientCert,
    Failed(String),
}

/// TLS to the site, checked against the roots the proxy trusts, as for a
/// credential route. A site that asks for a client certificate gets none.
async fn site_tls(shared: &Shared, host: &str, stream: Conn) -> Result<TlsStream<Conn>, SiteTls> {
    let base = client_config(shared).map_err(SiteTls::Failed)?;
    let asked = Arc::new(AskedForClientCert::default());
    let mut config = (*base).clone();
    config.client_auth_cert_resolver = asked.clone();
    let name = ServerName::try_from(host.to_string())
        .map_err(|_| SiteTls::Failed(format!("{host} is not a name TLS can check")))?;
    let handshake = TlsConnector::from(Arc::new(config)).connect(name, stream);
    let result = tokio::time::timeout(shared.config.connect_timeout, handshake).await;
    if asked.0.load(Ordering::Relaxed) {
        return Err(SiteTls::WantsClientCert);
    }
    match result {
        Ok(Ok(s)) => Ok(s),
        Ok(Err(e)) => match rustls_error(&e) {
            Some(rustls::Error::InvalidCertificate(why)) => {
                Err(SiteTls::Failed(format!("the site's certificate failed the proxy's check: {why:?}")))
            }
            _ => Err(SiteTls::Failed(format!("TLS with the host failed: {e}"))),
        },
        Err(_) => Err(SiteTls::Failed("TLS with the host timed out".into())),
    }
}

/// Notes that the site asked for a client certificate, and sends none.
#[derive(Debug, Default)]
struct AskedForClientCert(AtomicBool);

impl ResolvesClientCert for AskedForClientCert {
    fn resolve(&self, _: &[&[u8]], _: &[SignatureScheme]) -> Option<Arc<CertifiedKey>> {
        self.0.store(true, Ordering::Relaxed);
        None
    }

    fn has_certs(&self) -> bool {
        false
    }
}

fn rustls_error(e: &io::Error) -> Option<&rustls::Error> {
    e.get_ref()?.downcast_ref::<rustls::Error>()
}

/// The alert a client ended the handshake with when it refused the
/// certificate it got.
fn refused_certificate(e: &io::Error) -> Option<AlertDescription> {
    match rustls_error(e)? {
        rustls::Error::AlertReceived(alert) => matches!(
            alert,
            AlertDescription::BadCertificate
                | AlertDescription::UnsupportedCertificate
                | AlertDescription::CertificateRevoked
                | AlertDescription::CertificateExpired
                | AlertDescription::CertificateUnknown
                | AlertDescription::UnknownCA
                | AlertDescription::AccessDenied
        )
        .then_some(*alert),
        _ => None,
    }
}

/// A client's ClientHello: the bytes as they came, and what the proxy
/// reads from them.
#[derive(Debug)]
struct Hello {
    bytes: Vec<u8>,
    server_name: Option<String>,
    alpn: Option<Vec<Vec<u8>>>,
}

/// Reads from the client until rustls has a whole ClientHello, and keeps
/// every byte, so the handshake can start over from them or a tunnel can
/// pass them on.
async fn read_client_hello<S: AsyncRead + Unpin>(io: &mut S) -> Result<Hello, String> {
    let mut acceptor = rustls::server::Acceptor::default();
    let mut bytes = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let n = io.read(&mut chunk).await.map_err(|e| format!("reading the client's TLS failed: {e}"))?;
        if n == 0 {
            return Err("the client closed the tunnel before its TLS began".into());
        }
        bytes.extend_from_slice(&chunk[..n]);
        if bytes.len() > MAX_HELLO {
            return Err("the client's TLS ClientHello is over 64 KiB".into());
        }
        let mut rd: &[u8] = &chunk[..n];
        while !rd.is_empty() {
            match acceptor.read_tls(&mut rd) {
                Ok(0) => return Err("the client's TLS ClientHello is too large to read".into()),
                Ok(_) => {}
                Err(e) => return Err(format!("the client sent no TLS: {e}")),
            }
        }
        match acceptor.accept() {
            Ok(None) => continue,
            Ok(Some(accepted)) => {
                let hello = accepted.client_hello();
                return Ok(Hello {
                    server_name: hello.server_name().map(str::to_string),
                    alpn: hello.alpn().map(|list| list.map(<[u8]>::to_vec).collect()),
                    bytes,
                });
            }
            Err((e, _)) => return Err(format!("the client sent no TLS ClientHello: {e}")),
        }
    }
}

/// TLS bytes between the client and the proxy, each way.
#[derive(Debug, Default)]
struct Counts {
    up: AtomicU64,
    down: AtomicU64,
}

/// Counts what passes, for the CONNECT's record. Bodies inside are counted
/// against the byte cap by their own records' taps; TLS's own bytes are
/// not.
struct Counted<S> {
    inner: S,
    counts: Arc<Counts>,
}

impl<S: AsyncRead + Unpin> AsyncRead for Counted<S> {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        let before = buf.filled().len();
        let res = Pin::new(&mut self.inner).poll_read(cx, buf);
        let n = buf.filled().len() - before;
        self.counts.up.fetch_add(n as u64, Ordering::Relaxed);
        res
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Counted<S> {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, data: &[u8]) -> Poll<io::Result<usize>> {
        let res = Pin::new(&mut self.inner).poll_write(cx, data);
        if let Poll::Ready(Ok(n)) = &res {
            self.counts.down.fetch_add(*n as u64, Ordering::Relaxed);
        }
        res
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// Gives the bytes already read back first, then reads on.
struct Rewind<S> {
    prefix: Vec<u8>,
    at: usize,
    inner: S,
}

impl<S: AsyncRead + Unpin> AsyncRead for Rewind<S> {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        if self.at < self.prefix.len() {
            let n = (self.prefix.len() - self.at).min(buf.remaining());
            let at = self.at;
            buf.put_slice(&self.prefix[at..at + n]);
            self.at += n;
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Rewind<S> {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, data: &[u8]) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, data)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn rewind_gives_the_prefix_back_before_the_rest() {
        let (mut a, b) = tokio::io::duplex(64);
        a.write_all(b"world").await.unwrap();
        drop(a);
        let mut r = Rewind { prefix: b"hello ".to_vec(), at: 0, inner: b };
        let mut out = String::new();
        r.read_to_string(&mut out).await.unwrap();
        assert_eq!(out, "hello world");
    }

    #[tokio::test]
    async fn a_client_hello_is_read_whole_and_kept() {
        let config = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(rustls::RootCertStore::empty())
            .with_no_client_auth();
        let mut config = config;
        config.alpn_protocols = vec![b"h2".to_vec()];
        let mut conn =
            rustls::ClientConnection::new(Arc::new(config), ServerName::try_from("api.example.com").unwrap()).unwrap();
        let mut sent = Vec::new();
        conn.write_tls(&mut sent).unwrap();
        // Two writes, so the reader has to wait for the second half.
        let (mut a, mut b) = tokio::io::duplex(1 << 16);
        let (first, second) = sent.split_at(sent.len() / 2);
        a.write_all(first).await.unwrap();
        let rest = second.to_vec();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            a.write_all(&rest).await.unwrap();
        });
        let hello = read_client_hello(&mut b).await.unwrap();
        assert_eq!(hello.bytes, sent);
        assert_eq!(hello.server_name.as_deref(), Some("api.example.com"));
        assert_eq!(hello.alpn, Some(vec![b"h2".to_vec()]));

        let (mut a, mut b) = tokio::io::duplex(1024);
        a.write_all(b"GET / HTTP/1.1\r\n\r\n").await.unwrap();
        assert!(read_client_hello(&mut b).await.unwrap_err().starts_with("the client sent no TLS"));
    }
}
