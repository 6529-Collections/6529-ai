//! Credential routes against a local HTTPS server on loopback. Its
//! certificate is made at test time with rcgen, and the proxy trusts only
//! that certificate. The server records each request it gets and answers
//! with fixed text, so a secret found in an answer or a kept body can only
//! have come from the proxy.

use std::convert::Infallible;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ai_egress::{
    basic_auth, ClientId, ClientPolicy, ClientRegistration, Egress, EgressConfig, HostPattern, Inject, NewRoute,
    ProviderPolicy, Record, RouteName, Secret,
};
use http_body_util::{BodyExt, Full};
use hyper::body::{Bytes, Incoming};
use hyper::header::HeaderMap;
use hyper::service::service_fn;
use hyper::{Request, Response};
use hyper_util::rt::TokioIo;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};
use tokio_rustls::rustls::{self, ServerConfig};
use tokio_rustls::TlsAcceptor;

const TOKEN: &str = "proxy-password-for-route-tests";
/// The secret, with characters a query must escape.
const SECRET: &str = "rt-secret-7Qm2/+=Zx";
const SECRET_IN_QUERY: &str = "rt-secret-7Qm2%2F%2B%3DZx";

fn sha(data: &[u8]) -> String {
    Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

fn temp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ai-egress-routes-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// One request as the HTTPS server got it.
#[derive(Clone, Debug)]
struct Seen {
    method: String,
    target: String,
    headers: HeaderMap,
    body: Vec<u8>,
}

struct Upstream {
    addr: SocketAddr,
    cert: Vec<u8>,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl Upstream {
    fn seen(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }
}

async fn start_upstream() -> Upstream {
    let made = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_string(), "localhost".to_string()]).unwrap();
    let cert = made.cert.der().to_vec();
    let key = PrivatePkcs8KeyDer::from(made.key_pair.serialize_der());
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![CertificateDer::from(cert.clone())], key.into())
        .unwrap();
    let acceptor = TlsAcceptor::from(Arc::new(config));
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    tokio::spawn(async move {
        loop {
            let Ok((s, _)) = l.accept().await else { return };
            let acceptor = acceptor.clone();
            let log = log.clone();
            tokio::spawn(async move {
                let Ok(tls) = acceptor.accept(s).await else { return };
                let svc = service_fn(move |req: Request<Incoming>| {
                    let log = log.clone();
                    async move {
                        let method = req.method().to_string();
                        let target = req.uri().to_string();
                        let headers = req.headers().clone();
                        let body = req.into_body().collect().await.map(|b| b.to_bytes().to_vec()).unwrap_or_default();
                        log.lock().unwrap().push(Seen { method, target, headers, body });
                        Ok::<_, Infallible>(Response::new(Full::new(Bytes::from_static(b"answer"))))
                    }
                });
                let _ = hyper::server::conn::http1::Builder::new().serve_connection(TokioIo::new(tls), svc).await;
            });
        }
    });
    Upstream { addr, cert, seen }
}

struct Harness {
    egress: Egress,
    proxy: SocketAddr,
    up: Upstream,
    dir: PathBuf,
}

/// A proxy that may reach loopback, where the HTTPS server lives.
fn loopback_provider() -> ProviderPolicy {
    ProviderPolicy { refuse_non_public: false, ..ProviderPolicy::default() }
}

fn config(dir: &Path, provider: ProviderPolicy, roots: Option<Vec<Vec<u8>>>) -> EgressConfig {
    let mut config = EgressConfig::new(dir.join("records"));
    config.provider = provider;
    config.connect_timeout = Duration::from_secs(2);
    config.routes_file = Some(dir.join("secrets").join("egress-routes.json"));
    config.tls_roots = roots;
    config
}

async fn serve(egress: &Egress) -> SocketAddr {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    let e = egress.clone();
    tokio::spawn(async move { e.serve(l).await });
    addr
}

async fn start(name: &str, provider: ProviderPolicy) -> Harness {
    let dir = temp_dir(name);
    let up = start_upstream().await;
    let egress = Egress::new(config(&dir, provider, Some(vec![up.cert.clone()]))).unwrap();
    let proxy = serve(&egress).await;
    Harness { egress, proxy, up, dir }
}

impl Harness {
    fn base(&self, host: &str) -> String {
        format!("https://{host}:{}/v1", self.up.addr.port())
    }

    fn add(&self, name: &str, host: &str, inject: Inject) {
        let new = NewRoute { name: name.into(), base: self.base(host), inject, secret: Secret::new(SECRET) };
        self.egress.add_route(new).unwrap();
    }

    /// The three kinds of route, all to the local server.
    fn add_all(&self) {
        self.add("gh", "127.0.0.1", Inject::Bearer);
        self.add("kh", "127.0.0.1", Inject::Header { name: "X-Api-Key".into() });
        self.add("qk", "127.0.0.1", Inject::Query { name: "key".into() });
    }

    fn register(&self, id: &str, routes: &[&str], policy: ClientPolicy) -> ClientId {
        let id = ClientId::new(id).unwrap();
        let routes = routes.iter().map(|r| RouteName::new(r).unwrap());
        self.egress.register(ClientRegistration::with_token(id.clone(), TOKEN, policy).with_routes(routes)).unwrap();
        id
    }
}

struct Reply {
    status: u16,
    head: String,
    body: Vec<u8>,
}

/// Sends raw bytes and reads until the proxy closes.
async fn send(proxy: SocketAddr, request: String) -> Reply {
    let mut s = TcpStream::connect(proxy).await.unwrap();
    s.write_all(request.as_bytes()).await.unwrap();
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        match s.read(&mut chunk).await {
            Ok(0) | Err(_) => break,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
    }
    let split = buf.windows(4).position(|w| w == b"\r\n\r\n").expect("a response head");
    let head = String::from_utf8_lossy(&buf[..split]).to_string();
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    Reply { status, head, body: buf[split + 4..].to_vec() }
}

/// A request in origin form, as a session writes `http://<proxy>/<route>/...`.
fn call(h: &Harness, id: &ClientId, method: &str, target: &str, extra: &str) -> String {
    format!(
        "{method} {target} HTTP/1.1\r\nHost: {}\r\nProxy-Authorization: {}\r\n{extra}Connection: close\r\n\r\n",
        h.proxy,
        basic_auth(id, TOKEN)
    )
}

async fn records(egress: &Egress, id: &ClientId, n: u64) -> Vec<Record> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while egress.records_head(id).unwrap().records < n {
        assert!(tokio::time::Instant::now() < deadline, "fewer than {n} records arrived");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let text = std::fs::read_to_string(egress.records_path(id)).unwrap();
    text.lines().map(|l| serde_json::from_str(l).unwrap()).collect()
}

fn values<'a>(headers: &'a HeaderMap, name: &str) -> Vec<&'a str> {
    headers.get_all(name).iter().map(|v| v.to_str().unwrap()).collect()
}

#[tokio::test]
async fn a_route_adds_the_secret_in_place_of_the_callers_own() {
    let h = start("adds", loopback_provider()).await;
    h.add_all();
    let id = h.register("agent-1", &["gh", "kh", "qk"], ClientPolicy::default());
    let port = h.up.addr.port();

    let r = send(h.proxy, call(&h, &id, "GET", "/gh/user?x=1", "Authorization: Bearer mine\r\nX-Other: 1\r\n")).await;
    assert_eq!((r.status, r.body.as_slice()), (200, &b"answer"[..]), "{}", r.head);
    let r = send(h.proxy, call(&h, &id, "GET", "/kh/me", "X-Api-Key: mine\r\nAuthorization: Basic dTpw\r\n")).await;
    assert_eq!(r.status, 200);
    let r = send(h.proxy, call(&h, &id, "GET", "/qk/q?KEY=mine&a=1&key=again", "")).await;
    assert_eq!(r.status, 200);
    let r =
        send(h.proxy, call(&h, &id, "POST", "/gh/items", "Content-Length: 4\r\n").replace("\r\n\r\n", "\r\n\r\nping"))
            .await;
    assert_eq!(r.status, 200);
    // Absolute form to the proxy's own address, as a client whose every
    // request goes through its proxy sends it.
    let abs = call(&h, &id, "GET", &format!("http://{}/gh/abs", h.proxy), "");
    assert_eq!(send(h.proxy, abs).await.status, 200);

    let seen = h.up.seen();
    assert_eq!(seen.len(), 5);
    let host = format!("127.0.0.1:{port}");
    for s in &seen {
        assert_eq!(values(&s.headers, "host"), [host.as_str()], "the route's host, never the proxy's");
        assert!(!s.headers.contains_key("proxy-authorization"), "the proxy password stays at the proxy");
    }
    assert_eq!((seen[0].method.as_str(), seen[0].target.as_str()), ("GET", "/v1/user?x=1"));
    assert_eq!(values(&seen[0].headers, "authorization"), [format!("Bearer {SECRET}").as_str()]);
    assert_eq!(values(&seen[0].headers, "x-other"), ["1"]);
    assert_eq!(seen[1].target, "/v1/me");
    assert_eq!(values(&seen[1].headers, "x-api-key"), [SECRET]);
    assert_eq!(values(&seen[1].headers, "authorization"), ["Basic dTpw"], "only the route's own header is replaced");
    assert_eq!(seen[2].target, format!("/v1/q?a=1&key={SECRET_IN_QUERY}"));
    assert_eq!((seen[3].method.as_str(), seen[3].body.as_slice()), ("POST", &b"ping"[..]));
    assert_eq!(seen[4].target, "/v1/abs");

    let recs = records(&h.egress, &id, 5).await;
    let routes: Vec<&str> = recs.iter().map(|r| r.route.as_deref().unwrap()).collect();
    assert_eq!(routes, ["gh", "kh", "qk", "gh", "gh"]);
    for r in &recs {
        assert_eq!((r.host.as_str(), r.port, r.status), ("127.0.0.1", port, 200));
        assert_eq!(r.refused, None);
    }
    assert_eq!(recs[0].path.as_deref(), Some("/v1/user?x=1"));
    assert_eq!(recs[0].credential_sha256, Some(sha(format!("Bearer {SECRET}").as_bytes())));
    assert_eq!(recs[1].credential_sha256, Some(sha(SECRET.as_bytes())));
    assert_eq!(recs[2].path.as_deref(), Some("/v1/q?a=1"), "the record's path has no secret");
    assert_eq!(recs[2].credential_sha256, Some(sha(format!("key={SECRET_IN_QUERY}").as_bytes())));
    assert_eq!((recs[3].method.as_str(), recs[3].bytes_up, recs[3].bytes_down), ("POST", 4, 6));
    let _ = std::fs::remove_dir_all(&h.dir);
}

#[tokio::test]
async fn a_path_cannot_leave_the_routes_base() {
    let h = start("escape", loopback_provider()).await;
    h.add_all();
    let id = h.register("agent-2", &["gh", "kh", "qk"], ClientPolicy::default());
    let escapes = [
        "/gh/..",
        "/gh/../admin",
        "/gh/a/../../admin",
        "/gh/%2e%2e/admin",
        "/gh/%2E%2e/admin",
        "/gh/a%2F..%2F..%2Fadmin",
        "/gh/..;/admin",
        "/gh/./x",
        "/gh//evil.example/x",
        "/kh/%5c..%5cadmin",
        "/qk/%zz",
    ];
    for target in escapes {
        let r = send(h.proxy, call(&h, &id, "GET", target, "")).await;
        assert_eq!(r.status, 400, "{target}");
        assert!(r.head.contains("x-6529-egress-refused: path leaves the credential route's base URL"), "{target}");
    }
    // Not a route name at all: another host spelled into the first segment.
    for target in ["/gh@evil.example/x", "/", "/GH/x"] {
        let r = send(h.proxy, call(&h, &id, "GET", target, "")).await;
        assert_eq!(r.status, 400, "{target}");
        assert!(r.head.contains("bad proxy request"), "{target}");
    }
    assert!(h.up.seen().is_empty(), "nothing reached the API");

    let recs = records(&h.egress, &id, (escapes.len() + 3) as u64).await;
    assert_eq!(recs[1].path.as_deref(), Some("/../admin"));
    assert_eq!(recs[1].refused.as_deref(), Some("path leaves the credential route's base URL"));
    assert!(recs.iter().all(|r| r.credential_sha256.is_none()), "no secret left the proxy");
    let _ = std::fs::remove_dir_all(&h.dir);
}

#[tokio::test]
async fn a_route_the_session_was_not_given_is_refused() {
    let h = start("not-given", loopback_provider()).await;
    h.add_all();
    let one = h.register("agent-3", &["gh"], ClientPolicy::default());
    let none = h.register("agent-4", &[], ClientPolicy::default());
    let ghost = h.register("agent-4b", &["nope", "gh"], ClientPolicy::default());
    assert_eq!(h.egress.client_routes(&ghost), Some(vec![RouteName::new("gh").unwrap()]), "no grant without a route");
    for (id, target) in [(&one, "/kh/me"), (&one, "/nope/x"), (&none, "/gh/user")] {
        let r = send(h.proxy, call(&h, id, "GET", target, "")).await;
        assert_eq!(r.status, 403, "{id} {target}");
        assert!(r.head.contains("x-6529-egress-refused: no credential route by that name for this session"));
    }
    // Without proxy credentials, nobody is asked anything.
    let anonymous = format!("GET /gh/user HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n", h.proxy);
    assert_eq!(send(h.proxy, anonymous).await.status, 407);
    assert!(h.up.seen().is_empty());

    let recs = records(&h.egress, &one, 2).await;
    assert_eq!((recs[0].route.as_deref(), recs[0].path.as_deref()), (Some("kh"), Some("/kh/me")));
    assert_eq!(recs[1].route.as_deref(), Some("nope"));
    assert_eq!(
        records(&h.egress, &none, 1).await[0].refused.as_deref(),
        Some("no credential route by that name for this session")
    );
    let _ = std::fs::remove_dir_all(&h.dir);
}

#[tokio::test]
async fn routes_given_and_taken_while_a_session_runs_apply_to_its_next_request() {
    let h = start("set-routes", loopback_provider()).await;
    h.add_all();
    let id = h.register("agent-5", &[], ClientPolicy::default());
    assert_eq!(send(h.proxy, call(&h, &id, "GET", "/gh/one", "")).await.status, 403);
    let names = ["gh", "nope"].map(|n| RouteName::new(n).unwrap());
    assert!(h.egress.set_routes(&id, names));
    assert_eq!(h.egress.client_routes(&id), Some(vec![RouteName::new("gh").unwrap()]), "no grant without a route");
    assert_eq!(send(h.proxy, call(&h, &id, "GET", "/gh/two", "")).await.status, 200);
    assert!(h.egress.set_routes(&id, []));
    assert_eq!(send(h.proxy, call(&h, &id, "GET", "/gh/three", "")).await.status, 403);
    assert!(!h.egress.set_routes(&ClientId::new("nobody").unwrap(), [RouteName::new("gh").unwrap()]));
    let seen: Vec<String> = h.up.seen().iter().map(|s| s.target.clone()).collect();
    assert_eq!(seen, ["/v1/two"]);
    let _ = std::fs::remove_dir_all(&h.dir);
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
async fn the_secret_never_reaches_the_records_kept_bodies_or_the_caller() {
    let h = start("never", loopback_provider()).await;
    h.add_all();
    let keep = ClientPolicy { record_bodies: true, ..ClientPolicy::default() };
    let id = h.register("agent-5", &["gh", "kh", "qk"], keep);
    let mut answers = Vec::new();
    for (method, target, extra) in [
        ("GET", "/gh/user", ""),
        ("POST", "/kh/items", "Content-Length: 4\r\n"),
        ("GET", "/qk/q?key=mine", ""),
        ("GET", "/gh/../x", ""),
        ("GET", "/zz/x", ""),
    ] {
        let mut req = call(&h, &id, method, target, extra);
        if method == "POST" {
            req.push_str("ping");
        }
        let r = send(h.proxy, req).await;
        answers.push(r.head.into_bytes());
        answers.push(r.body);
    }
    assert_eq!(h.up.seen().len(), 3);
    records(&h.egress, &id, 5).await;

    let mut files = Vec::new();
    every_file(&h.dir.join("records"), &mut files);
    assert!(files.iter().any(|(p, _)| p.extension().is_some_and(|e| e == "jsonl")), "the records file was read");
    assert!(files.len() > 2, "kept bodies were read too");
    for (path, bytes) in &files {
        for form in [SECRET, SECRET_IN_QUERY] {
            assert!(!holds(bytes, form), "{} holds the secret", path.display());
        }
    }
    for a in &answers {
        assert!(!holds(a, SECRET) && !holds(a, SECRET_IN_QUERY), "an answer to the session holds the secret");
    }
    let listed = serde_json::to_string(&h.egress.routes()).unwrap();
    assert!(!listed.contains(SECRET) && !format!("{:?}", h.egress.routes()).contains(SECRET));
    // The test reads the right files: the routes' own file holds it.
    let kept = std::fs::read(h.dir.join("secrets").join("egress-routes.json")).unwrap();
    assert!(holds(&kept, SECRET));
    let _ = std::fs::remove_dir_all(&h.dir);
}

#[tokio::test]
async fn a_removed_route_stops_working_and_a_new_one_by_its_name_is_given_to_no_one() {
    let h = start("removed", loopback_provider()).await;
    h.add("gh", "127.0.0.1", Inject::Bearer);
    let id = h.register("agent-6", &["gh"], ClientPolicy::default());
    assert_eq!(send(h.proxy, call(&h, &id, "GET", "/gh/a", "")).await.status, 200);

    let name = RouteName::new("gh").unwrap();
    let gone = h.egress.remove_route(&name).unwrap();
    assert_eq!(gone.name, name);
    assert_eq!(send(h.proxy, call(&h, &id, "GET", "/gh/b", "")).await.status, 403);
    assert!(!std::fs::read_to_string(h.dir.join("secrets").join("egress-routes.json")).unwrap().contains(SECRET));

    h.add("gh", "127.0.0.1", Inject::Bearer);
    assert_eq!(h.egress.client_routes(&id), Some(vec![]));
    assert_eq!(send(h.proxy, call(&h, &id, "GET", "/gh/c", "")).await.status, 403);
    let fresh = h.register("agent-7", &["gh"], ClientPolicy::default());
    assert_eq!(send(h.proxy, call(&h, &fresh, "GET", "/gh/d", "")).await.status, 200);
    let targets: Vec<String> = h.up.seen().into_iter().map(|s| s.target).collect();
    assert_eq!(targets, ["/v1/a", "/v1/d"]);

    // A proxy started again on the same file has the route, secret and all.
    let again = Egress::new(config(&h.dir, loopback_provider(), Some(vec![h.up.cert.clone()]))).unwrap();
    assert_eq!(again.routes(), h.egress.routes());
    let proxy = serve(&again).await;
    let id = ClientId::new("agent-8").unwrap();
    again
        .register(ClientRegistration::with_token(id.clone(), TOKEN, ClientPolicy::default()).with_routes([name]))
        .unwrap();
    let r = send(proxy, call(&h, &id, "GET", "/gh/e", "")).await;
    assert_eq!(r.status, 200);
    let last = h.up.seen().pop().unwrap();
    assert_eq!(values(&last.headers, "authorization"), [format!("Bearer {SECRET}").as_str()]);
    let _ = std::fs::remove_dir_all(&h.dir);
}

#[tokio::test]
async fn addresses_that_are_not_public_are_still_refused() {
    let h = start("private", ProviderPolicy::default()).await;
    h.add("lit", "127.0.0.1", Inject::Bearer);
    h.add("name", "localhost", Inject::Bearer);
    let id = h.register("agent-9", &["lit", "name"], ClientPolicy::default());
    for target in ["/lit/x", "/name/x"] {
        let r = send(h.proxy, call(&h, &id, "GET", target, "")).await;
        assert_eq!(r.status, 403, "{target}");
        assert!(r.head.contains("address refused by the provider: not a public address"), "{target}");
    }
    assert!(h.up.seen().is_empty());
    let recs = records(&h.egress, &id, 2).await;
    assert!(recs.iter().all(|r| r.credential_sha256.is_none()));
    let _ = std::fs::remove_dir_all(&h.dir);
}

#[tokio::test]
async fn the_sessions_policy_and_the_providers_limits_still_apply() {
    let h = start("policy", loopback_provider()).await;
    h.add("gh", "127.0.0.1", Inject::Bearer);
    let elsewhere =
        ClientPolicy { allow: Some(vec![HostPattern::parse("api.example.com").unwrap()]), ..ClientPolicy::default() };
    let fenced = h.register("agent-10", &["gh"], elsewhere);
    let r = send(h.proxy, call(&h, &fenced, "GET", "/gh/x", "")).await;
    assert_eq!(r.status, 403);
    assert!(r.head.contains("host not on the session's allowlist"));

    let slow =
        h.register("agent-11", &["gh"], ClientPolicy { requests_per_minute: Some(1), ..ClientPolicy::default() });
    assert_eq!(send(h.proxy, call(&h, &slow, "GET", "/gh/x", "")).await.status, 200);
    assert_eq!(send(h.proxy, call(&h, &slow, "GET", "/gh/x", "")).await.status, 429);

    let mut provider = loopback_provider();
    provider.deny_ports.push(h.up.addr.port());
    let dir = temp_dir("policy-port");
    let strict = Egress::new(config(&dir, provider, Some(vec![h.up.cert.clone()]))).unwrap();
    let proxy = serve(&strict).await;
    strict
        .add_route(NewRoute {
            name: "gh".into(),
            base: h.base("127.0.0.1"),
            inject: Inject::Bearer,
            secret: Secret::new(SECRET),
        })
        .unwrap();
    let id = ClientId::new("agent-12").unwrap();
    strict
        .register(
            ClientRegistration::with_token(id.clone(), TOKEN, ClientPolicy::default())
                .with_routes([RouteName::new("gh").unwrap()]),
        )
        .unwrap();
    let r = send(proxy, call(&h, &id, "GET", "/gh/x", "")).await;
    assert_eq!(r.status, 403);
    assert!(r.head.contains("port refused by the provider"));
    assert_eq!(h.up.seen().len(), 1, "only the one allowed request arrived");
    let _ = std::fs::remove_dir_all(&h.dir);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_server_whose_certificate_the_proxy_does_not_trust_gets_no_secret() {
    let h = start("untrusted", loopback_provider()).await;
    // A second proxy that trusts another certificate only.
    let other = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_string()]).unwrap();
    let dir = temp_dir("untrusted-2");
    let wary = Egress::new(config(&dir, loopback_provider(), Some(vec![other.cert.der().to_vec()]))).unwrap();
    let proxy = serve(&wary).await;
    wary.add_route(NewRoute {
        name: "gh".into(),
        base: h.base("127.0.0.1"),
        inject: Inject::Bearer,
        secret: Secret::new(SECRET),
    })
    .unwrap();
    let id = ClientId::new("agent-13").unwrap();
    wary.register(
        ClientRegistration::with_token(id.clone(), TOKEN, ClientPolicy::default())
            .with_routes([RouteName::new("gh").unwrap()]),
    )
    .unwrap();
    let r = send(proxy, call(&h, &id, "GET", "/gh/x", "")).await;
    assert_eq!(r.status, 502);
    assert!(String::from_utf8_lossy(&r.body).contains("TLS with the host failed"));
    assert!(h.up.seen().is_empty());
    let rec = &records(&wary, &id, 1).await[0];
    assert!(rec.cut.as_deref().unwrap().starts_with("TLS with the host failed"));
    assert_eq!(rec.credential_sha256, None);
    let _ = std::fs::remove_dir_all(&h.dir);
    let _ = std::fs::remove_dir_all(&dir);
}
