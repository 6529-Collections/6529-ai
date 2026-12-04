//! Credential routes through the management API and the real proxy, to a
//! local HTTPS server on loopback whose certificate rcgen makes at test
//! time. A logger here keeps every log line the service writes, so the
//! test can look for the secret in them.

use std::convert::Infallible;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, Once};
use std::time::Duration;

use ai_api::offers::EgressOffer;
use ai_api::{serve_local, ApiState, Mode, Offers, Running};
use ai_egress::{basic_auth, ClientId, Egress, EgressConfig, ProviderPolicy};
use ai_engines::{Engines, SupervisorOptions};
use ai_store::Store;
use ai_types::{Offer, OfferState};
use bytes::Bytes;
use http_body_util::Full;
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper::{Request, Response};
use hyper_util::rt::TokioIo;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};
use tokio_rustls::rustls::{self, ServerConfig};
use tokio_rustls::TlsAcceptor;

const OWNER: &str = "owner-token-for-route-tests";
const SECRET: &str = "api-route-secret-Kd81fz";

static LINES: Mutex<Vec<String>> = Mutex::new(Vec::new());

struct Capture;

impl log::Log for Capture {
    fn enabled(&self, _: &log::Metadata) -> bool {
        true
    }

    fn log(&self, record: &log::Record) {
        LINES.lock().unwrap().push(format!("{} {}", record.target(), record.args()));
    }

    fn flush(&self) {}
}

fn capture_logs() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        log::set_logger(&Capture).unwrap();
        log::set_max_level(log::LevelFilter::Trace);
    });
}

fn temp_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ai-api-routes-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// An HTTPS server that answers every request with the Authorization
/// header it got, so the test sees what the proxy sent. The answer goes
/// back to the session, so it holds the secret: the one place it may.
async fn upstream() -> (SocketAddr, Vec<u8>) {
    let made = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_string()]).unwrap();
    let cert = made.cert.der().to_vec();
    let key = PrivatePkcs8KeyDer::from(made.key_pair.serialize_der());
    let config = ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![CertificateDer::from(cert.clone())], key.into())
        .unwrap();
    let acceptor = TlsAcceptor::from(Arc::new(config));
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((s, _)) = l.accept().await else { return };
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                let Ok(tls) = acceptor.accept(s).await else { return };
                let svc = service_fn(|req: Request<Incoming>| async move {
                    let auth = req.headers().get("authorization").map(|v| v.as_bytes().to_vec()).unwrap_or_default();
                    Ok::<_, Infallible>(Response::new(Full::new(Bytes::from(auth))))
                });
                let _ = hyper::server::conn::http1::Builder::new().serve_connection(TokioIo::new(tls), svc).await;
            });
        }
    });
    (addr, cert)
}

struct Env {
    api: String,
    client: reqwest::Client,
    proxy: SocketAddr,
    upstream: SocketAddr,
    dir: PathBuf,
    _running: Running,
}

impl Env {
    /// The answer's status and its text, whole, for searching.
    async fn call(&self, method: reqwest::Method, path: &str, body: Option<Value>) -> (u16, String) {
        let mut rb = self.client.request(method, format!("{}{path}", self.api)).bearer_auth(OWNER);
        if let Some(b) = body {
            rb = rb.json(&b);
        }
        let r = rb.send().await.unwrap();
        (r.status().as_u16(), r.text().await.unwrap())
    }
}

async fn setup(tag: &str) -> Env {
    setup_with(tag, ProviderPolicy { refuse_non_public: false, ..ProviderPolicy::default() }).await
}

async fn setup_with(tag: &str, provider: ProviderPolicy) -> Env {
    capture_logs();
    let dir = temp_dir(tag);
    let (upstream, cert) = upstream().await;
    let mut config = EgressConfig::new(dir.join("egress"));
    config.provider = provider;
    config.routes_file = Some(dir.join("secrets").join("egress-routes.json"));
    config.tls_roots = Some(vec![cert]);
    let egress = Egress::new(config).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy = listener.local_addr().unwrap();
    let e = egress.clone();
    tokio::spawn(async move { e.serve(listener).await });
    let offers = Offers::new();
    offers.set_state(Offer::InternetAccess, OfferState::Running { detail: None });
    offers.set_egress(Some(Arc::new(EgressOffer { egress, listen: proxy, sessions_listen: None })));
    let engines = Engines::new(SupervisorOptions::default()).unwrap();
    let store = Arc::new(Store::open_in_memory().unwrap());
    let state = ApiState::with_offers(engines, store, OWNER.into(), Mode::Local, offers, None).unwrap();
    let running = serve_local(state, 0).await.unwrap();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    Env { api: format!("http://127.0.0.1:{}", running.port), client, proxy, upstream, dir, _running: running }
}

/// A session's call to `http://<proxy>/<target>`, the answer's status and
/// body.
async fn through(env: &Env, user: &str, password: &str, target: &str) -> (u16, String) {
    let id = ClientId::new(user).unwrap();
    let req = format!(
        "GET {target} HTTP/1.1\r\nHost: {}\r\nProxy-Authorization: {}\r\nConnection: close\r\n\r\n",
        env.proxy,
        basic_auth(&id, password)
    );
    let mut s = TcpStream::connect(env.proxy).await.unwrap();
    s.write_all(req.as_bytes()).await.unwrap();
    let mut buf = Vec::new();
    let _ = s.read_to_end(&mut buf).await;
    let text = String::from_utf8_lossy(&buf).to_string();
    let status = text.split(' ').nth(1).unwrap_or("0").parse().unwrap();
    let body = text.split_once("\r\n\r\n").map(|(_, b)| b.to_string()).unwrap_or_default();
    (status, body)
}

#[tokio::test]
async fn routes_are_added_listed_given_used_and_removed_and_no_answer_or_log_holds_the_secret() {
    let env = setup("all").await;
    let base = format!("https://127.0.0.1:{}/v2", env.upstream.port());
    let mut answers = Vec::new();
    let add = json!({"name": "gh", "base": format!("{base}/"), "inject": {"type": "bearer"}, "secret": SECRET});

    let r = env.client.post(format!("{}/ai/v1/egress/routes", env.api)).bearer_auth(OWNER).json(&add).send().await;
    let r = r.unwrap();
    assert_eq!(r.status(), 201);
    assert_eq!(r.headers()["cache-control"], "no-store");
    let text = r.text().await.unwrap();
    let route: Value = serde_json::from_str(&text).unwrap();
    assert_eq!((route["name"].as_str(), route["base"].as_str()), (Some("gh"), Some(base.as_str())));
    assert_eq!(route["inject"], json!({"type": "bearer"}));
    assert!(route["addedMs"].as_u64().unwrap() > 0);
    assert!(route.get("secret").is_none());
    answers.push(text);

    let (status, text) = env.call(reqwest::Method::POST, "/ai/v1/egress/routes", Some(add.clone())).await;
    assert_eq!(status, 409, "{text}");
    answers.push(text);
    let mut refused = Vec::new();
    for (change, what) in [
        (json!({"base": "http://api.example.com"}), "https://"),
        (json!({"name": "Bad Name"}), "bad route name"),
        (json!({"inject": {"type": "header", "name": "host"}}), "host header"),
        (json!({"secret": 12345}), "secret must be a string"),
        (json!({"secret": format!(" {SECRET}")}), "the secret starts or ends"),
        (json!({"extra": SECRET}), "unknown field"),
    ] {
        let mut body = add.clone();
        body["name"] = json!("other");
        for (k, v) in change.as_object().unwrap() {
            body[k] = v.clone();
        }
        let (status, text) = env.call(reqwest::Method::POST, "/ai/v1/egress/routes", Some(body)).await;
        assert_eq!(status, 400, "{what}: {text}");
        assert!(text.contains(what), "{what}: {text}");
        refused.push(text);
    }
    assert!(refused.iter().all(|t| !t.contains("12345")), "a parse error quoted the secret");

    let (status, text) = env.call(reqwest::Method::GET, "/ai/v1/egress/routes", None).await;
    assert_eq!(status, 200);
    let list: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(list["data"].as_array().unwrap().len(), 1);
    answers.push(text);

    let issue = json!({"id": "agent-r", "routes": ["nope"]});
    let (status, text) = env.call(reqwest::Method::POST, "/ai/v1/egress/sessions", Some(issue)).await;
    assert_eq!(status, 400, "{text}");
    assert!(text.contains("no credential route named nope"), "{text}");
    let issue = json!({"id": "agent-r", "routes": ["gh"]});
    let (status, text) = env.call(reqwest::Method::POST, "/ai/v1/egress/sessions", Some(issue)).await;
    assert_eq!(status, 201, "{text}");
    let creds: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(creds["routes"], json!(["gh"]));
    let password = creds["password"].as_str().unwrap().to_string();
    answers.push(text);
    let plain = json!({"id": "agent-s"});
    let (status, text) = env.call(reqwest::Method::POST, "/ai/v1/egress/sessions", Some(plain)).await;
    assert_eq!(status, 201);
    let other: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(other["routes"], json!([]));

    // The API got the secret from the proxy; the session asked without it.
    let (status, body) = through(&env, "agent-r", &password, "/gh/user").await;
    assert_eq!((status, body.as_str()), (200, format!("Bearer {SECRET}").as_str()));
    let (status, _) = through(&env, "agent-s", other["password"].as_str().unwrap(), "/gh/user").await;
    assert_eq!(status, 403);

    tokio::time::sleep(Duration::from_millis(100)).await;
    let (status, text) = env.call(reqwest::Method::GET, "/ai/v1/egress/sessions/agent-r", None).await;
    assert_eq!(status, 200);
    let recs: Value = serde_json::from_str(&text).unwrap();
    let rec = &recs["records"][0];
    assert_eq!(
        (rec["route"].as_str(), rec["path"].as_str(), rec["status"].as_u64()),
        (Some("gh"), Some("/v2/user"), Some(200))
    );
    assert_eq!(rec["credential_sha256"].as_str().unwrap().len(), 64);
    answers.push(text);

    let (status, text) = env.call(reqwest::Method::DELETE, "/ai/v1/egress/routes/gh", None).await;
    assert_eq!(status, 200, "{text}");
    answers.push(text);
    let (status, text) = env.call(reqwest::Method::DELETE, "/ai/v1/egress/routes/gh", None).await;
    assert_eq!(status, 404, "{text}");
    let (status, _) = through(&env, "agent-r", &password, "/gh/user").await;
    assert_eq!(status, 403, "a removed route stops working");
    let (status, text) = env.call(reqwest::Method::DELETE, "/ai/v1/egress/sessions/agent-r", None).await;
    assert_eq!(status, 200);
    answers.push(text);

    for a in &answers {
        assert!(!a.contains(SECRET), "an answer holds the secret: {a}");
    }
    let lines = LINES.lock().unwrap().clone();
    assert!(lines.iter().any(|l| l.contains("added the credential route gh")), "the logger caught the service's lines");
    assert!(lines.iter().any(|l| l.contains("removed the credential route gh")));
    for l in &lines {
        assert!(!l.contains(SECRET), "a log line holds the secret: {l}");
    }
    let records = std::fs::read_to_string(env.dir.join("egress").join("sessions").join("agent-r.jsonl")).unwrap();
    assert!(!records.contains(SECRET));
    let _ = std::fs::remove_dir_all(&env.dir);
}

#[tokio::test]
async fn routes_need_the_internet_access_offer() {
    let offers = Offers::new();
    let engines = Engines::new(SupervisorOptions::default()).unwrap();
    let store = Arc::new(Store::open_in_memory().unwrap());
    let state = ApiState::with_offers(engines, store, OWNER.into(), Mode::Local, offers, None).unwrap();
    let running = serve_local(state, 0).await.unwrap();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let r = client.get(format!("http://127.0.0.1:{}/ai/v1/egress/routes", running.port)).bearer_auth(OWNER);
    let r = r.send().await.unwrap();
    assert_eq!(r.status(), 503);
    let v: Value = r.json().await.unwrap();
    assert!(v["error"]["message"].as_str().unwrap().contains("internet_access offer is off"), "{v}");
}

#[tokio::test]
async fn credentials_with_tls_recording_carry_the_authority_and_a_route_serves_https_through_it() {
    let env = setup("tls").await;
    let base = format!("https://127.0.0.1:{}/v2", env.upstream.port());
    let add = json!({"name": "gh", "base": base, "inject": {"type": "bearer"}, "secret": SECRET});
    let (status, text) = env.call(reqwest::Method::POST, "/ai/v1/egress/routes", Some(add)).await;
    assert_eq!(status, 201, "{text}");
    let issue = json!({"id": "agent-t", "policy": {"record_tls": true, "record_bodies": true}, "routes": ["gh"]});
    let (status, text) = env.call(reqwest::Method::POST, "/ai/v1/egress/sessions", Some(issue)).await;
    assert_eq!(status, 201, "{text}");
    let creds: Value = serde_json::from_str(&text).unwrap();
    let ca = creds["tlsCa"].as_str().expect("the authority's certificate").to_string();
    assert!(
        ca.starts_with(
            "-----BEGIN CERTIFICATE-----
"
        ) && !ca.contains("PRIVATE KEY"),
        "{ca}"
    );
    let plain = json!({"id": "agent-u"});
    let (_, text) = env.call(reqwest::Method::POST, "/ai/v1/egress/sessions", Some(plain)).await;
    assert!(serde_json::from_str::<Value>(&text).unwrap().get("tlsCa").is_none(), "{text}");

    // A client that trusts the authority alone, as one that installed it.
    let proxy = reqwest::Proxy::all(format!("http://{}", env.proxy))
        .unwrap()
        .basic_auth("agent-t", creds["password"].as_str().unwrap());
    let session = reqwest::Client::builder()
        .proxy(proxy)
        .tls_built_in_root_certs(false)
        .add_root_certificate(reqwest::Certificate::from_pem(ca.as_bytes()).unwrap())
        .build()
        .unwrap();
    let r = session.get(format!("{base}/user")).header("authorization", "Bearer mine").send().await.unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(r.text().await.unwrap(), format!("Bearer {SECRET}"), "the route put its secret in the HTTPS request");
    drop(session);

    tokio::time::sleep(Duration::from_millis(100)).await;
    let (status, text) = env.call(reqwest::Method::GET, "/ai/v1/egress/sessions/agent-t", None).await;
    assert_eq!(status, 200, "{text}");
    let recs: Value = serde_json::from_str(&text).unwrap();
    let rec = &recs["records"][0];
    assert_eq!((rec["method"].as_str(), rec["path"].as_str()), (Some("GET"), Some("/v2/user")));
    assert_eq!((rec["route"].as_str(), rec["tls"].as_str()), (Some("gh"), Some("recorded")));
    assert_eq!(rec["credential_sha256"].as_str().unwrap().len(), 64);
    assert!(!text.contains(SECRET) && !text.contains("PRIVATE KEY"));
    let lines = LINES.lock().unwrap().clone();
    assert!(lines.iter().any(|l| l.contains("issued proxy credentials for agent-t, with the routes gh, recording")));
    assert!(lines.iter().all(|l| !l.contains("PRIVATE KEY") && !l.contains(SECRET)));
    let _ = std::fs::remove_dir_all(&env.dir);
}

#[tokio::test]
async fn a_provider_that_forbids_tls_recording_refuses_such_credentials() {
    let provider = ProviderPolicy { refuse_non_public: false, allow_tls_recording: false, ..ProviderPolicy::default() };
    let env = setup_with("tls-forbidden", provider).await;
    let issue = json!({"id": "agent-f", "policy": {"record_tls": true}});
    let (status, text) = env.call(reqwest::Method::POST, "/ai/v1/egress/sessions", Some(issue)).await;
    assert_eq!(status, 403, "{text}");
    let v: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["error"]["code"], "tls_recording_forbidden", "{v}");
    assert!(v["error"]["message"].as_str().unwrap().contains("allow_tls_recording = false"), "{v}");
    let (status, _) = env.call(reqwest::Method::GET, "/ai/v1/egress/sessions/agent-f", None).await;
    assert_eq!(status, 404, "nothing was issued");
    let _ = std::fs::remove_dir_all(&env.dir);
}
