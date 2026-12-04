//! TLS recording against a local HTTPS server on loopback. The server's
//! certificate is made at test time with rcgen, and the proxy trusts that
//! certificate alone. The test's client trusts the session's certificate
//! authority, which it gets from the proxy, as a session's tools do once
//! the authority is installed.

use std::convert::Infallible;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ai_egress::{
    basic_auth, verify_log, ClientId, ClientPolicy, ClientRegistration, Egress, EgressConfig, HostPattern, Inject,
    NewRoute, ProviderPolicy, Record, RegisterError, RouteName, Secret, TlsFallback, TlsHandling,
};
use base64::Engine as _;
use http_body_util::{BodyExt, Full};
use hyper::body::{Bytes, Incoming};
use hyper::client::conn::http1::SendRequest;
use hyper::header::HeaderMap;
use hyper::service::service_fn;
use hyper::{Request, Response};
use hyper_util::rt::TokioIo;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::client::TlsStream;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer, ServerName};
use tokio_rustls::rustls::server::WebPkiClientVerifier;
use tokio_rustls::rustls::{self, ClientConfig, RootCertStore, ServerConfig};
use tokio_rustls::{TlsAcceptor, TlsConnector};

const TOKEN: &str = "proxy-password-for-tls-tests";
const SECRET: &str = "tls-route-secret-9Kd2";

fn sha(data: &[u8]) -> String {
    Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

fn temp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ai-egress-tls-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

/// One request as the HTTPS server got it.
#[derive(Clone, Debug)]
struct Seen {
    target: String,
    headers: HeaderMap,
}

struct Site {
    addr: SocketAddr,
    cert: CertificateDer<'static>,
    seen: Arc<Mutex<Vec<Seen>>>,
    connections: Arc<AtomicUsize>,
}

impl Site {
    fn seen(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }
}

/// A client certificate and the authority that signed it, for a site that
/// asks for one.
struct ClientAuth {
    ca: CertificateDer<'static>,
    cert: CertificateDer<'static>,
    key: Vec<u8>,
}

fn client_auth() -> ClientAuth {
    let ca_key = rcgen::KeyPair::generate().unwrap();
    let mut params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
    params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    let ca = params.self_signed(&ca_key).unwrap();
    let key = rcgen::KeyPair::generate().unwrap();
    let cert =
        rcgen::CertificateParams::new(vec!["client.test".to_string()]).unwrap().signed_by(&key, &ca, &ca_key).unwrap();
    ClientAuth { ca: ca.der().clone(), cert: cert.der().clone(), key: key.serialize_der() }
}

/// An HTTPS site on loopback. `/echo` answers with the request's body,
/// `/close` answers and closes the connection, and anything else answers
/// "answer". With `wants`, it asks for a client certificate signed by that
/// authority.
async fn start_site(wants: Option<&CertificateDer<'static>>) -> Site {
    let made = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_string()]).unwrap();
    let cert = made.cert.der().clone();
    let key = PrivatePkcs8KeyDer::from(made.key_pair.serialize_der());
    let builder = ServerConfig::builder_with_provider(provider()).with_safe_default_protocol_versions().unwrap();
    let builder = match wants {
        Some(ca) => {
            let mut roots = RootCertStore::empty();
            roots.add(ca.clone()).unwrap();
            let verifier = WebPkiClientVerifier::builder_with_provider(Arc::new(roots), provider()).build().unwrap();
            builder.with_client_cert_verifier(verifier)
        }
        None => builder.with_no_client_auth(),
    };
    let config = builder.with_single_cert(vec![cert.clone()], key.into()).unwrap();
    let acceptor = TlsAcceptor::from(Arc::new(config));
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let connections = Arc::new(AtomicUsize::new(0));
    let (log, count) = (seen.clone(), connections.clone());
    tokio::spawn(async move {
        loop {
            let Ok((s, _)) = l.accept().await else { return };
            let (acceptor, log, count) = (acceptor.clone(), log.clone(), count.clone());
            tokio::spawn(async move {
                let Ok(tls) = acceptor.accept(s).await else { return };
                count.fetch_add(1, Ordering::SeqCst);
                let svc = service_fn(move |req: Request<Incoming>| {
                    let log = log.clone();
                    async move {
                        let target = req.uri().to_string();
                        let headers = req.headers().clone();
                        let body = req.into_body().collect().await.map(|b| b.to_bytes()).unwrap_or_default();
                        log.lock().unwrap().push(Seen { target: target.clone(), headers });
                        let mut resp = Response::new(Full::new(match target.as_str() {
                            "/echo" => body,
                            _ => Bytes::from_static(b"answer"),
                        }));
                        if target == "/close" {
                            resp.headers_mut().insert("connection", "close".parse().unwrap());
                        }
                        Ok::<_, Infallible>(resp)
                    }
                });
                let _ = hyper::server::conn::http1::Builder::new().serve_connection(TokioIo::new(tls), svc).await;
            });
        }
    });
    Site { addr, cert, seen, connections }
}

struct Harness {
    egress: Egress,
    proxy: SocketAddr,
    site: Site,
    dir: PathBuf,
}

fn loopback_provider() -> ProviderPolicy {
    ProviderPolicy { refuse_non_public: false, ..ProviderPolicy::default() }
}

fn config(dir: &Path, provider: ProviderPolicy, roots: Vec<Vec<u8>>) -> EgressConfig {
    let mut config = EgressConfig::new(dir.join("records"));
    config.provider = provider;
    config.connect_timeout = Duration::from_secs(2);
    config.header_read_timeout = Duration::from_secs(2);
    config.routes_file = Some(dir.join("secrets").join("egress-routes.json"));
    config.tls_roots = Some(roots);
    config
}

async fn serve(egress: &Egress) -> SocketAddr {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    let e = egress.clone();
    tokio::spawn(async move { e.serve(l).await });
    addr
}

async fn start(name: &str) -> Harness {
    start_with(name, None).await
}

async fn start_with(name: &str, wants: Option<&CertificateDer<'static>>) -> Harness {
    let dir = temp_dir(name);
    let site = start_site(wants).await;
    let egress = Egress::new(config(&dir, loopback_provider(), vec![site.cert.to_vec()])).unwrap();
    let proxy = serve(&egress).await;
    Harness { egress, proxy, site, dir }
}

fn recording(record_bodies: bool) -> ClientPolicy {
    ClientPolicy { record_tls: true, record_bodies, ..ClientPolicy::default() }
}

impl Harness {
    fn register(&self, id: &str, policy: ClientPolicy, routes: &[&str]) -> ClientId {
        let id = ClientId::new(id).unwrap();
        let routes = routes.iter().map(|r| RouteName::new(r).unwrap());
        self.egress.register(ClientRegistration::with_token(id.clone(), TOKEN, policy).with_routes(routes)).unwrap();
        id
    }

    fn target(&self) -> String {
        self.site.addr.to_string()
    }

    /// The session's authority, as a client installs it.
    fn session_roots(&self, id: &ClientId) -> Vec<CertificateDer<'static>> {
        vec![der_of(&self.egress.tls_trust(id).expect("TLS recording is on").ca_pem)]
    }

    fn site_roots(&self) -> Vec<CertificateDer<'static>> {
        vec![self.site.cert.clone()]
    }
}

fn der_of(pem: &str) -> CertificateDer<'static> {
    let body: String = pem.lines().filter(|l| !l.starts_with("-----")).collect();
    CertificateDer::from(base64::engine::general_purpose::STANDARD.decode(body).unwrap())
}

/// Sends CONNECT and reads the proxy's answer head.
async fn open(proxy: SocketAddr, id: &ClientId, target: &str) -> (u16, String, TcpStream) {
    let mut s = TcpStream::connect(proxy).await.unwrap();
    let req = format!(
        "CONNECT {target} HTTP/1.1\r\nHost: {target}\r\nProxy-Authorization: {}\r\n\r\n",
        basic_auth(id, TOKEN)
    );
    s.write_all(req.as_bytes()).await.unwrap();
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        assert_eq!(s.read(&mut byte).await.unwrap(), 1, "proxy closed before the end of its answer");
        head.push(byte[0]);
    }
    let head = String::from_utf8_lossy(&head).to_string();
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    (status, head, s)
}

struct Tls {
    roots: Vec<CertificateDer<'static>>,
    name: &'static str,
    alpn: Vec<Vec<u8>>,
    client_cert: Option<(CertificateDer<'static>, Vec<u8>)>,
}

impl Tls {
    fn trusting(roots: Vec<CertificateDer<'static>>) -> Tls {
        Tls { roots, name: "127.0.0.1", alpn: vec![b"http/1.1".to_vec()], client_cert: None }
    }
}

async fn handshake(s: TcpStream, tls: Tls) -> std::io::Result<TlsStream<TcpStream>> {
    let mut roots = RootCertStore::empty();
    for r in tls.roots {
        roots.add(r).unwrap();
    }
    let builder = ClientConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots);
    let mut config = match tls.client_cert {
        Some((cert, key)) => builder.with_client_auth_cert(vec![cert], PrivatePkcs8KeyDer::from(key).into()).unwrap(),
        None => builder.with_no_client_auth(),
    };
    config.alpn_protocols = tls.alpn;
    let name = ServerName::try_from(tls.name).unwrap();
    TlsConnector::from(Arc::new(config)).connect(name, s).await
}

async fn http(tls: TlsStream<TcpStream>) -> SendRequest<Full<Bytes>> {
    let (sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tls)).await.unwrap();
    tokio::spawn(async move {
        let _ = conn.await;
    });
    sender
}

struct Answer {
    status: u16,
    body: Vec<u8>,
}

async fn call(
    s: &mut SendRequest<Full<Bytes>>,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &[u8],
) -> Answer {
    s.ready().await.unwrap();
    let mut req = Request::builder().method(method).uri(path).header("host", "127.0.0.1");
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let resp = s.send_request(req.body(Full::new(Bytes::copy_from_slice(body))).unwrap()).await.unwrap();
    let status = resp.status().as_u16();
    let body = resp.into_body().collect().await.unwrap().to_bytes().to_vec();
    Answer { status, body }
}

async fn records(egress: &Egress, id: &ClientId, n: u64) -> Vec<Record> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while egress.records_head(id).map(|h| h.records).unwrap_or(0) < n {
        assert!(tokio::time::Instant::now() < deadline, "fewer than {n} records arrived");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let text = std::fs::read_to_string(egress.records_path(id)).unwrap();
    text.lines().map(|l| serde_json::from_str(l).unwrap()).collect()
}

/// Every file under `dir`, read whole.
fn every_file(dir: &Path, out: &mut Vec<(PathBuf, Vec<u8>)>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            every_file(&path, out);
        } else {
            out.push((path.clone(), std::fs::read(&path).unwrap()));
        }
    }
}

fn holds(haystack: &[u8], needle: &str) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle.as_bytes())
}

#[tokio::test]
async fn https_requests_are_recorded_as_plain_http_is() {
    let h = start("recorded").await;
    let id = h.register("sess-rec", recording(true), &[]);
    let (status, _, s) = open(h.proxy, &id, &h.target()).await;
    assert_eq!(status, 200);
    let tls = handshake(s, Tls::trusting(h.session_roots(&id))).await.expect("the session's authority signed it");
    let mut site = http(tls).await;
    let a = call(&mut site, "POST", "/echo", &[], b"ping").await;
    assert_eq!((a.status, a.body.as_slice()), (200, &b"ping"[..]));
    let b = call(&mut site, "GET", "/hello?x=1", &[], b"").await;
    assert_eq!((b.status, b.body.as_slice()), (200, &b"answer"[..]));
    drop(site);

    let recs = records(&h.egress, &id, 3).await;
    let (post, get, connect) = (&recs[0], &recs[1], &recs[2]);
    for r in [post, get] {
        assert_eq!((r.host.as_str(), r.port, r.status), ("127.0.0.1", h.site.addr.port(), 200));
        assert_eq!(r.tls, Some(TlsHandling::Recorded));
        assert!(r.bodies_kept);
        assert_eq!((r.refused.as_deref(), r.cut.as_deref()), (None, None));
    }
    assert_eq!((post.method.as_str(), post.path.as_deref()), ("POST", Some("/echo")));
    assert_eq!((post.bytes_up, post.bytes_down), (4, 4));
    assert_eq!(post.request_sha256.as_deref(), Some(sha(b"ping").as_str()));
    assert_eq!(post.response_sha256.as_deref(), Some(sha(b"ping").as_str()));
    assert_eq!(h.egress.bodies().get(&sha(b"ping")).unwrap(), b"ping");
    assert_eq!((get.method.as_str(), get.path.as_deref()), ("GET", Some("/hello?x=1")));
    assert_eq!(get.response_sha256.as_deref(), Some(sha(b"answer").as_str()));
    assert_eq!(h.egress.bodies().get(&sha(b"answer")).unwrap(), b"answer");

    assert_eq!((connect.method.as_str(), connect.status), ("CONNECT", 200));
    assert_eq!(connect.tls, Some(TlsHandling::Recorded));
    assert_eq!((&connect.path, &connect.cut), (&None, &None));
    assert!(connect.bytes_up > 4 && connect.bytes_down > 4, "the TLS bytes each way: {connect:?}");
    assert_eq!(h.site.connections.load(Ordering::SeqCst), 1, "one connection to the site for both requests");

    let head = h.egress.unregister(&id).unwrap();
    assert_eq!(verify_log(&h.egress.records_path(&id)).unwrap(), head);
    let _ = std::fs::remove_dir_all(&h.dir);
}

#[tokio::test]
async fn without_tls_recording_https_stays_a_tunnel() {
    let h = start("off").await;
    let id = h.register("sess-off", ClientPolicy { record_bodies: true, ..ClientPolicy::default() }, &[]);
    assert!(h.egress.tls_trust(&id).is_none(), "no authority without record_tls");
    let (status, _, s) = open(h.proxy, &id, &h.target()).await;
    assert_eq!(status, 200);
    let tls = handshake(s, Tls::trusting(h.site_roots())).await.expect("the site's own certificate");
    let mut site = http(tls).await;
    assert_eq!(call(&mut site, "GET", "/hello", &[], b"").await.status, 200);
    drop(site);
    let rec = &records(&h.egress, &id, 1).await[0];
    assert_eq!((rec.method.as_str(), rec.tls, &rec.path), ("CONNECT", None, &None));
    assert_eq!((&rec.request_sha256, &rec.response_sha256), (&None, &None));
    let _ = std::fs::remove_dir_all(&h.dir);
}

#[tokio::test]
async fn a_credential_route_serves_https_to_its_host_and_no_record_holds_a_credential() {
    let h = start("route").await;
    h.egress
        .add_route(NewRoute {
            name: "gh".into(),
            base: format!("https://127.0.0.1:{}/v1", h.site.addr.port()),
            inject: Inject::Bearer,
            secret: Secret::new(SECRET),
        })
        .unwrap();
    let id = h.register("sess-route", recording(true), &["gh"]);
    let (_, _, s) = open(h.proxy, &id, &h.target()).await;
    let tls = handshake(s, Tls::trusting(h.session_roots(&id))).await.unwrap();
    let mut site = http(tls).await;
    let mine = [("authorization", "Bearer the-sessions-own")];
    let a = call(&mut site, "POST", "/v1/user", &mine, b"body").await;
    assert_eq!(a.status, 200);
    let b = call(&mut site, "GET", "/v2/other", &mine, b"").await;
    assert_eq!(b.status, 200);
    let c = call(&mut site, "GET", "/v1/../admin", &[], b"").await;
    assert_eq!(c.status, 400, "a path that climbs out of the base never gets the secret");
    drop(site);

    let seen = h.site.seen();
    assert_eq!(seen.len(), 2);
    let auth = |s: &Seen| s.headers.get("authorization").map(|v| v.to_str().unwrap().to_string());
    assert_eq!((seen[0].target.as_str(), auth(&seen[0])), ("/v1/user", Some(format!("Bearer {SECRET}"))));
    assert_eq!(
        (seen[1].target.as_str(), auth(&seen[1])),
        ("/v2/other", Some("Bearer the-sessions-own".to_string())),
        "outside the route's base, the request goes as the session sent it"
    );
    for s in &seen {
        assert!(!s.headers.contains_key("proxy-authorization"));
    }

    let recs = records(&h.egress, &id, 4).await;
    assert_eq!(recs[0].route.as_deref(), Some("gh"));
    assert_eq!(recs[0].credential_sha256, Some(sha(format!("Bearer {SECRET}").as_bytes())));
    assert_eq!(recs[0].tls, Some(TlsHandling::Recorded));
    assert_eq!((recs[1].route.as_deref(), &recs[1].credential_sha256), (None, &None));
    assert_eq!(recs[2].refused.as_deref(), Some("path leaves the credential route's base URL"));
    assert_eq!(recs[2].credential_sha256, None);
    assert_eq!(recs[3].method, "CONNECT");

    // Every file the proxy wrote: the records and the kept bodies. Records
    // keep no headers, so the session's own credential isn't there either.
    let mut files = Vec::new();
    every_file(&h.dir.join("records"), &mut files);
    assert!(files.len() > 2, "kept bodies were read too");
    for (path, bytes) in &files {
        for needle in [SECRET, TOKEN, "the-sessions-own", "PRIVATE KEY"] {
            assert!(!holds(bytes, needle), "{} holds {needle}", path.display());
        }
    }
    let kept = std::fs::read(h.dir.join("secrets").join("egress-routes.json")).unwrap();
    assert!(holds(&kept, SECRET), "the test reads the right files: the routes' own file holds it");
    let _ = std::fs::remove_dir_all(&h.dir);
}

#[tokio::test]
async fn a_client_that_pins_the_sites_certificate_is_refused_then_tunneled_as_the_policy_says() {
    let h = start("pinned").await;
    let id = h.register("sess-pin", recording(false), &[]);
    let pinned = || Tls::trusting(h.site_roots());
    let refused_cert = |r: &Record| r.cut.as_deref().is_some_and(|c| c.starts_with("the client refused the proxy's"));

    // Under the default, `refuse`, a client that pins fails each time, and
    // each refusal is recorded.
    for n in 1..=2 {
        let (status, _, s) = open(h.proxy, &id, &h.target()).await;
        assert_eq!(status, 200);
        assert!(handshake(s, pinned()).await.is_err());
        let rec = records(&h.egress, &id, n).await.remove(n as usize - 1);
        assert!(refused_cert(&rec), "{rec:?}");
    }
    // A tool with the authority still reads the host: the proxy can't tell
    // a client that pins from one without the authority, and one of those
    // mustn't block the other.
    let (_, _, s) = open(h.proxy, &id, &h.target()).await;
    let mut site = http(handshake(s, Tls::trusting(h.session_roots(&id))).await.unwrap()).await;
    assert_eq!(call(&mut site, "GET", "/hello", &[], b"").await.status, 200);
    drop(site);
    let read = records(&h.egress, &id, 4).await;
    assert_eq!((read[2].tls, read[3].method.as_str()), (Some(TlsHandling::Recorded), "CONNECT"));

    // Under `tunnel`, a host whose certificate the client refused before
    // goes through unread, and the record says why.
    let tunnel = ClientPolicy { tls_unrecordable: TlsFallback::Tunnel, ..recording(false) };
    assert!(h.egress.set_policy(&id, tunnel));
    let (status, _, s) = open(h.proxy, &id, &h.target()).await;
    assert_eq!(status, 200);
    let mut site = http(handshake(s, pinned()).await.expect("the site's own certificate, through a tunnel")).await;
    assert_eq!(call(&mut site, "GET", "/hello", &[], b"").await.body, b"answer");
    drop(site);
    let tunneled = records(&h.egress, &id, 5).await.remove(4);
    assert_eq!((tunneled.tls, &tunneled.path), (Some(TlsHandling::Tunneled), &None));
    assert!(tunneled.tls_reason.as_deref().unwrap().starts_with("the client refused"));

    // A host on the passthrough list is tunneled from the start.
    let listed = ClientPolicy { tls_passthrough: vec![HostPattern::parse("127.0.0.1").unwrap()], ..recording(false) };
    let other = h.register("sess-listed", listed, &[]);
    let (_, _, s) = open(h.proxy, &other, &h.target()).await;
    let mut site = http(handshake(s, pinned()).await.unwrap()).await;
    assert_eq!(call(&mut site, "GET", "/hello", &[], b"").await.status, 200);
    drop(site);
    let rec = records(&h.egress, &other, 1).await.remove(0);
    assert_eq!(rec.tls, Some(TlsHandling::Tunneled));
    assert_eq!(rec.tls_reason.as_deref(), Some("the host is on the session's tls_passthrough list"));
    let _ = std::fs::remove_dir_all(&h.dir);
}

#[tokio::test]
async fn a_site_that_asks_for_a_client_certificate_is_refused_or_tunneled() {
    let auth = client_auth();
    let h = start_with("client-cert", Some(&auth.ca)).await;
    let id = h.register("sess-cc", recording(false), &[]);
    let (status, head, _) = open(h.proxy, &id, &h.target()).await;
    assert_eq!(status, 403);
    assert!(head.contains("x-6529-egress-tls-reason: the site asks for a client certificate"), "{head}");
    let rec = records(&h.egress, &id, 1).await.remove(0);
    assert_eq!(rec.refused.as_deref(), Some("HTTPS the proxy can't record, and the session's policy refuses it"));
    assert_eq!(rec.tls_reason.as_deref(), Some("the site asks for a client certificate"));

    h.egress.set_policy(&id, ClientPolicy { tls_unrecordable: TlsFallback::Tunnel, ..recording(false) });
    let (status, _, s) = open(h.proxy, &id, &h.target()).await;
    assert_eq!(status, 200);
    let tls = Tls { client_cert: Some((auth.cert.clone(), auth.key.clone())), ..Tls::trusting(h.site_roots()) };
    let mut site = http(handshake(s, tls).await.expect("the client's own TLS with the site")).await;
    assert_eq!(call(&mut site, "GET", "/hello", &[], b"").await.status, 200);
    drop(site);
    let rec = records(&h.egress, &id, 2).await.remove(1);
    assert_eq!(rec.tls, Some(TlsHandling::Tunneled));
    assert_eq!(rec.tls_reason.as_deref(), Some("the site asks for a client certificate"));
    let _ = std::fs::remove_dir_all(&h.dir);
}

#[tokio::test]
async fn a_site_whose_certificate_fails_the_proxys_check_fails_the_connect() {
    let h = start("bad-site").await;
    // A second proxy that trusts another certificate only.
    let other = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_string()]).unwrap();
    let dir = temp_dir("bad-site-2");
    let wary = Egress::new(config(&dir, loopback_provider(), vec![other.cert.der().to_vec()])).unwrap();
    let proxy = serve(&wary).await;
    let id = ClientId::new("sess-bad").unwrap();
    wary.register(ClientRegistration::with_token(id.clone(), TOKEN, recording(false))).unwrap();
    let (status, _, mut s) = open(proxy, &id, &h.target()).await;
    assert_eq!(status, 502);
    let mut body = Vec::new();
    let _ = s.read_to_end(&mut body).await;
    assert!(String::from_utf8_lossy(&body).contains("the site's certificate failed the proxy's check"));
    let rec = records(&wary, &id, 1).await.remove(0);
    assert!(rec.cut.as_deref().unwrap().starts_with("the site's certificate failed the proxy's check"), "{rec:?}");
    assert!(h.site.seen().is_empty());
    let _ = std::fs::remove_dir_all(&h.dir);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_client_that_closes_after_tls_without_a_request_is_noted_and_not_marked() {
    let h = start("no-request").await;
    let id = h.register("sess-quiet", recording(false), &[]);
    let (_, _, s) = open(h.proxy, &id, &h.target()).await;
    let mut tls = handshake(s, Tls::trusting(h.session_roots(&id))).await.unwrap();
    tls.shutdown().await.unwrap();
    drop(tls);
    let rec = records(&h.egress, &id, 1).await.remove(0);
    assert_eq!((rec.tls, rec.cut.as_deref()), (Some(TlsHandling::Recorded), None));
    assert!(rec.tls_reason.as_deref().unwrap().starts_with("the client closed the tunnel after TLS"), "{rec:?}");
    // The next tunnel to the host is read as before.
    let (status, _, s) = open(h.proxy, &id, &h.target()).await;
    assert_eq!(status, 200);
    let mut site = http(handshake(s, Tls::trusting(h.session_roots(&id))).await.unwrap()).await;
    assert_eq!(call(&mut site, "GET", "/hello", &[], b"").await.status, 200);
    let _ = std::fs::remove_dir_all(&h.dir);
}

#[tokio::test]
async fn a_client_that_waits_for_the_server_to_speak_is_closed_after_the_header_timeout() {
    let h = start("server-first").await;
    let id = h.register("sess-wait", recording(false), &[]);
    let (_, _, s) = open(h.proxy, &id, &h.target()).await;
    let mut tls = handshake(s, Tls::trusting(h.session_roots(&id))).await.unwrap();
    let began = std::time::Instant::now();
    let mut buf = [0u8; 16];
    let read = tokio::time::timeout(Duration::from_secs(10), tls.read(&mut buf)).await;
    assert!(matches!(read, Ok(Ok(0)) | Ok(Err(_))), "the proxy closed the tunnel: {read:?}");
    // The harness sets `header_read_timeout` to 2 seconds.
    assert!(began.elapsed() >= Duration::from_millis(1500), "closed after {:?}", began.elapsed());
    let rec = records(&h.egress, &id, 1).await.remove(0);
    assert_eq!(rec.cut, None);
    assert!(rec
        .tls_reason
        .as_deref()
        .unwrap()
        .starts_with("the client sent no request before the proxy's header timeout"));
    let _ = std::fs::remove_dir_all(&h.dir);
}

#[tokio::test]
async fn another_host_inside_the_tunnel_is_refused() {
    let h = start("other-host").await;
    let id = h.register("sess-other", recording(false), &[]);

    // TLS that names another host than the CONNECT.
    let (_, _, s) = open(h.proxy, &id, &h.target()).await;
    let named = Tls { name: "localhost", ..Tls::trusting(h.session_roots(&id)) };
    assert!(handshake(s, named).await.is_err());
    let rec = records(&h.egress, &id, 1).await.remove(0);
    assert_eq!(rec.cut.as_deref(), Some("the client's TLS names localhost, not the CONNECT's host 127.0.0.1"));

    // A request whose Host names another site.
    let (_, _, s) = open(h.proxy, &id, &h.target()).await;
    let mut site = http(handshake(s, Tls::trusting(h.session_roots(&id))).await.unwrap()).await;
    s_ready(&mut site).await;
    let req = Request::builder().uri("/hello").header("host", "evil.example").body(Full::new(Bytes::new())).unwrap();
    let resp = site.send_request(req).await.unwrap();
    assert_eq!(resp.status().as_u16(), 421);
    let a = call(&mut site, "GET", "/hello", &[], b"").await;
    assert_eq!(a.status, 200, "the same tunnel goes on for its own host");
    drop(site);
    let recs = records(&h.egress, &id, 4).await;
    assert_eq!(recs[1].refused.as_deref(), Some("the request names another host than its HTTPS tunnel"));
    assert_eq!(h.site.seen().len(), 1);

    // A client that offers HTTP/2 only can't be read; the default refuses.
    let (_, _, s) = open(h.proxy, &id, &h.target()).await;
    let h2 = Tls { alpn: vec![b"h2".to_vec()], ..Tls::trusting(h.session_roots(&id)) };
    assert!(handshake(s, h2).await.is_err());
    let rec = records(&h.egress, &id, 5).await.remove(4);
    assert_eq!(
        rec.tls_reason.as_deref(),
        Some("the client's TLS offers h2 and not HTTP/1.1, the only protocol the proxy reads")
    );
    let _ = std::fs::remove_dir_all(&h.dir);
}

#[tokio::test]
async fn a_second_host_header_inside_the_tunnel_is_refused() {
    let h = start("second-host").await;
    let id = h.register("sess-second-host", recording(false), &[]);
    let (_, _, s) = open(h.proxy, &id, &h.target()).await;
    let mut site = http(handshake(s, Tls::trusting(h.session_roots(&id))).await.unwrap()).await;
    s_ready(&mut site).await;
    // The first Host names the tunnel's host; a site that reads the
    // second would serve a host the policy never saw.
    let req = Request::builder()
        .uri("/hello")
        .header("host", h.target())
        .header("host", "evil.example")
        .body(Full::new(Bytes::new()))
        .unwrap();
    let resp = site.send_request(req).await.unwrap();
    assert_eq!(resp.status().as_u16(), 421);
    drop(site);
    assert!(h.site.seen().is_empty(), "nothing reached the site");
    let _ = std::fs::remove_dir_all(&h.dir);
}

async fn s_ready(s: &mut SendRequest<Full<Bytes>>) {
    s.ready().await.unwrap();
}

#[tokio::test]
async fn a_site_that_closes_between_requests_is_opened_again() {
    let h = start("reopen").await;
    let id = h.register("sess-reopen", recording(false), &[]);
    let (_, _, s) = open(h.proxy, &id, &h.target()).await;
    let mut site = http(handshake(s, Tls::trusting(h.session_roots(&id))).await.unwrap()).await;
    assert_eq!(call(&mut site, "GET", "/close", &[], b"").await.status, 200);
    // Give the site's close time to reach the proxy.
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(call(&mut site, "GET", "/hello", &[], b"").await.status, 200);
    assert_eq!(h.site.connections.load(Ordering::SeqCst), 2);
    let _ = std::fs::remove_dir_all(&h.dir);
}

#[tokio::test]
async fn the_authority_goes_when_the_session_ends() {
    let h = start("ends").await;
    let id = h.register("sess-end", recording(false), &[]);
    let trust = h.egress.tls_trust(&id).unwrap();
    assert!(trust.ca_pem.starts_with("-----BEGIN CERTIFICATE-----"));
    assert!(trust.bundle_pem.ends_with(&trust.ca_pem), "the bundle ends with the authority");
    assert!(trust.bundle_pem.len() > trust.ca_pem.len(), "after the roots the proxy checks sites against");
    for pem in [&trust.ca_pem, &trust.bundle_pem] {
        assert!(!pem.contains("PRIVATE KEY"));
    }
    let (status, _, s) = open(h.proxy, &id, &h.target()).await;
    assert_eq!(status, 200);
    let mut site = http(handshake(s, Tls::trusting(h.session_roots(&id))).await.unwrap()).await;
    assert_eq!(call(&mut site, "GET", "/hello", &[], b"").await.status, 200);
    drop(site);
    records(&h.egress, &id, 2).await;

    h.egress.unregister(&id).unwrap();
    assert!(h.egress.tls_trust(&id).is_none(), "no authority once access ends");
    let (status, _, _) = open(h.proxy, &id, &h.target()).await;
    assert_eq!(status, 407);
    let mut files = Vec::new();
    every_file(&h.dir, &mut files);
    for (path, bytes) in &files {
        assert!(!holds(bytes, "PRIVATE KEY"), "{} holds a private key", path.display());
    }

    // Registering again makes a new authority; the old one signs nothing.
    let again = h.register("sess-end", recording(false), &[]);
    assert_ne!(h.egress.tls_trust(&again).unwrap().ca_pem, trust.ca_pem);
    let (_, _, s) = open(h.proxy, &again, &h.target()).await;
    assert!(handshake(s, Tls::trusting(vec![der_of(&trust.ca_pem)])).await.is_err());
    let _ = std::fs::remove_dir_all(&h.dir);
}

#[tokio::test]
async fn the_provider_can_forbid_tls_recording() {
    let dir = temp_dir("forbid");
    let provider = ProviderPolicy { allow_tls_recording: false, ..loopback_provider() };
    let egress = Egress::new(config(&dir, provider, vec![])).unwrap();
    assert!(!egress.tls_recording_allowed());
    let id = ClientId::new("sess-forbid").unwrap();
    let err = egress.register(ClientRegistration::with_token(id.clone(), TOKEN, recording(false))).unwrap_err();
    assert!(matches!(err, RegisterError::TlsRecordingForbidden));
    assert!(err.to_string().contains("allow_tls_recording = false"));
    assert!(egress.clients().is_empty(), "nothing was registered");
    egress.register(ClientRegistration::with_token(id.clone(), TOKEN, ClientPolicy::default())).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn the_authority_names_only_the_allowlists_hosts() {
    let h = start("constrained").await;
    let only = ClientPolicy { allow: Some(vec![HostPattern::parse("127.0.0.1").unwrap()]), ..recording(false) };
    let id = h.register("sess-only", only, &[]);
    let (status, _, s) = open(h.proxy, &id, &h.target()).await;
    assert_eq!(status, 200);
    let mut site = http(handshake(s, Tls::trusting(h.session_roots(&id))).await.unwrap()).await;
    assert_eq!(call(&mut site, "GET", "/hello", &[], b"").await.status, 200);
    drop(site);

    // A wider allowlist later can't widen the authority, which the
    // session already trusts; the host it doesn't name can't be read.
    h.egress.set_policy(&id, ClientPolicy { allow: Some(vec![HostPattern::parse("*").unwrap()]), ..recording(false) });
    let (status, head, _) = open(h.proxy, &id, &format!("localhost:{}", h.site.addr.port())).await;
    assert_eq!(status, 403);
    assert!(head.contains("made for the allowlist it had then"), "{head}");
    let _ = std::fs::remove_dir_all(&h.dir);
}

/// A harness whose proxy waits 30 seconds for a request inside a tunnel,
/// so a tunnel that closes sooner closed for another reason than waiting.
async fn start_patient(name: &str) -> Harness {
    let dir = temp_dir(name);
    let site = start_site(None).await;
    let mut config = config(&dir, loopback_provider(), vec![site.cert.to_vec()]);
    config.header_read_timeout = Duration::from_secs(30);
    let egress = Egress::new(config).unwrap();
    let proxy = serve(&egress).await;
    Harness { egress, proxy, site, dir }
}

/// A route to the test site's /v1, with the secret the site must never
/// see again once the session's access ends.
fn add_gh(h: &Harness) {
    h.egress
        .add_route(NewRoute {
            name: "gh".into(),
            base: format!("https://127.0.0.1:{}/v1", h.site.addr.port()),
            inject: Inject::Bearer,
            secret: Secret::new(SECRET),
        })
        .unwrap();
}

/// One more request on a tunnel: its status, or None once the tunnel is
/// closed.
async fn try_call(site: &mut SendRequest<Full<Bytes>>, path: &str) -> Option<u16> {
    site.ready().await.ok()?;
    let req = Request::builder().uri(path).header("host", "127.0.0.1").body(Full::new(Bytes::new())).unwrap();
    Some(site.send_request(req).await.ok()?.status().as_u16())
}

/// Waits up to 5 seconds for the proxy to close the tunnel under `site`.
async fn closed(site: &SendRequest<Full<Bytes>>) -> bool {
    tokio::time::timeout(Duration::from_secs(5), async {
        while !site.is_closed() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .is_ok()
}

/// The credentials the site got, in order.
fn bearers(h: &Harness) -> Vec<Option<String>> {
    h.site.seen().iter().map(|s| s.headers.get("authorization").map(|v| v.to_str().unwrap().to_string())).collect()
}

#[tokio::test]
async fn a_recorded_tunnel_closes_and_sends_no_secret_once_its_session_is_unregistered() {
    let h = start_patient("unregistered").await;
    add_gh(&h);
    let id = h.register("sess-gone", recording(false), &["gh"]);
    let (_, _, s) = open(h.proxy, &id, &h.target()).await;
    let mut site = http(handshake(s, Tls::trusting(h.session_roots(&id))).await.unwrap()).await;
    assert_eq!(call(&mut site, "GET", "/v1/user", &[], b"").await.status, 200);
    assert_eq!(bearers(&h), [Some(format!("Bearer {SECRET}"))]);

    h.egress.unregister(&id).unwrap();
    // At once: the tunnel is closed, or the request is refused.
    let after = try_call(&mut site, "/v1/user").await;
    assert!(matches!(after, None | Some(403)), "a request after the session's access ended got {after:?}");
    assert_eq!(bearers(&h).len(), 1, "the site got a request after the session's access ended");
    assert!(closed(&site).await, "the tunnel stayed open after its session's access ended");

    let text = std::fs::read_to_string(h.egress.records_path(&id)).unwrap();
    let recs: Vec<Record> = text.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    let connect = recs.iter().find(|r| r.method == "CONNECT").expect("the tunnel's record");
    assert_eq!(connect.cut.as_deref(), Some("the session's access to the proxy ended"));
    assert!(recs.iter().all(|r| r.credential_sha256.is_none() || r.status == 200), "no refused request has a hash");
    assert_eq!(verify_log(&h.egress.records_path(&id)).unwrap().records, recs.len() as u64);
    let _ = std::fs::remove_dir_all(&h.dir);
}

#[tokio::test]
async fn registering_a_session_again_closes_the_tunnels_of_the_registration_it_replaces() {
    let h = start_patient("replaced").await;
    add_gh(&h);
    let id = h.register("sess-again", recording(false), &["gh"]);
    let (_, _, s) = open(h.proxy, &id, &h.target()).await;
    let mut site = http(handshake(s, Tls::trusting(h.session_roots(&id))).await.unwrap()).await;
    assert_eq!(call(&mut site, "GET", "/v1/user", &[], b"").await.status, 200);

    // The same ID with no route: the old tunnel must not keep the route.
    let again = h.register("sess-again", recording(false), &[]);
    let after = try_call(&mut site, "/v1/user").await;
    assert!(matches!(after, None | Some(403)), "the replaced registration's tunnel answered {after:?}");
    assert_eq!(bearers(&h).len(), 1, "the replaced registration's route reached the site");
    assert!(closed(&site).await, "the replaced registration's tunnel stayed open");

    // The new registration works, without the route.
    let (status, _, s) = open(h.proxy, &again, &h.target()).await;
    assert_eq!(status, 200);
    let mut site = http(handshake(s, Tls::trusting(h.session_roots(&again))).await.unwrap()).await;
    assert_eq!(call(&mut site, "GET", "/v1/user", &[], b"").await.status, 200);
    assert_eq!(bearers(&h), [Some(format!("Bearer {SECRET}")), None]);
    let _ = std::fs::remove_dir_all(&h.dir);
}
