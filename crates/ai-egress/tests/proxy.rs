//! The proxy against local servers on loopback: a small HTTP site and a
//! TCP echo server standing in for a TLS host behind CONNECT.

use std::convert::Infallible;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use ai_egress::{
    basic_auth, verify_log, ClientId, ClientPolicy, ClientRegistration, Egress, EgressConfig, HostPattern,
    ProviderPolicy, Record, RecordsHead,
};
use http_body_util::{BodyExt, Full};
use hyper::body::{Bytes, Incoming};
use hyper::service::service_fn;
use hyper::{Request, Response};
use hyper_util::rt::TokioIo;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const TOKEN: &str = "s3cret-token";

fn sha(data: &[u8]) -> String {
    Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

fn temp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ai-egress-it-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

async fn site(req: Request<Incoming>) -> Result<Response<Full<Bytes>>, Infallible> {
    let saw_proxy_auth = req.headers().contains_key("proxy-authorization");
    let hosts: Vec<String> =
        req.headers().get_all("host").iter().map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned()).collect();
    let path = req.uri().path().to_string();
    let body = req.into_body().collect().await.map(|b| b.to_bytes()).unwrap_or_default();
    let out = match path.as_str() {
        "/hello" => Bytes::from_static(b"hello"),
        "/echo" => body,
        "/big" => Bytes::from(vec![b'x'; 1000]),
        "/auth" => Bytes::from_static(if saw_proxy_auth { b"seen" } else { b"not seen" }),
        "/host" => Bytes::from(hosts.join(",")),
        _ => Bytes::from_static(b"?"),
    };
    Ok(Response::new(Full::new(out)))
}

async fn start_site() -> SocketAddr {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let (s, _) = l.accept().await.unwrap();
            tokio::spawn(async move {
                let _ = hyper::server::conn::http1::Builder::new()
                    .serve_connection(TokioIo::new(s), service_fn(site))
                    .await;
            });
        }
    });
    addr
}

async fn start_echo() -> SocketAddr {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let (mut s, _) = l.accept().await.unwrap();
            tokio::spawn(async move {
                let (mut r, mut w) = s.split();
                let _ = tokio::io::copy(&mut r, &mut w).await;
                let _ = w.shutdown().await;
            });
        }
    });
    addr
}

struct Harness {
    egress: Egress,
    proxy: SocketAddr,
    site: SocketAddr,
    echo: SocketAddr,
    id: ClientId,
    dir: PathBuf,
}

/// A proxy that may reach loopback, since the test servers live there.
fn loopback_provider() -> ProviderPolicy {
    ProviderPolicy { refuse_non_public: false, ..ProviderPolicy::default() }
}

async fn start(name: &str, provider: ProviderPolicy, policy: ClientPolicy) -> Harness {
    start_with(name, provider, policy, |_| {}).await
}

async fn start_with(
    name: &str,
    provider: ProviderPolicy,
    policy: ClientPolicy,
    adjust: impl FnOnce(&mut EgressConfig),
) -> Harness {
    let dir = temp_dir(name);
    let mut config = EgressConfig::new(dir.join("records"));
    config.provider = provider;
    config.connect_timeout = Duration::from_secs(2);
    adjust(&mut config);
    let egress = Egress::new(config).unwrap();
    let id = ClientId::new("sess-1").unwrap();
    egress.register(ClientRegistration::with_token(id.clone(), TOKEN, policy)).unwrap();
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy = l.local_addr().unwrap();
    let e = egress.clone();
    tokio::spawn(async move { e.serve(l).await });
    Harness { egress, proxy, site: start_site().await, echo: start_echo().await, id, dir }
}

struct Reply {
    status: u16,
    head: String,
    body: Vec<u8>,
}

/// Sends raw bytes and reads until the proxy closes. A reset after a cut
/// ends the read like a close does.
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

fn get(h: &Harness, path: &str, auth: Option<&str>) -> String {
    let auth = auth.map(|a| format!("Proxy-Authorization: {a}\r\n")).unwrap_or_default();
    format!("GET http://{0}{path} HTTP/1.1\r\nHost: {0}\r\n{auth}Connection: close\r\n\r\n", h.site)
}

fn auth(h: &Harness) -> String {
    basic_auth(&h.id, TOKEN)
}

/// Waits for `n` records: a record lands when the last body is dropped,
/// which can be just after the client has read the whole response.
async fn records_of(egress: &Egress, id: &ClientId, n: u64) -> Vec<Record> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let head = egress.records_head(id).unwrap();
        if head.records >= n {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "only {} of {n} records arrived", head.records);
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let text = std::fs::read_to_string(egress.records_path(id)).unwrap();
    text.lines().map(|l| serde_json::from_str(l).unwrap()).collect()
}

async fn records(h: &Harness, n: u64) -> Vec<Record> {
    records_of(&h.egress, &h.id, n).await
}

fn pats(list: &[&str]) -> Vec<HostPattern> {
    list.iter().map(|p| HostPattern::parse(p).unwrap()).collect()
}

#[tokio::test]
async fn plain_http_is_forwarded_and_recorded() {
    let h = start("plain", loopback_provider(), ClientPolicy::default()).await;
    let r = send(h.proxy, get(&h, "/hello?x=1", Some(&auth(&h)))).await;
    assert_eq!(r.status, 200);
    assert_eq!(r.body, b"hello");

    let recs = records(&h, 1).await;
    let rec = &recs[0];
    assert_eq!(rec.session, "sess-1");
    assert_eq!(rec.method, "GET");
    assert_eq!(rec.host, "127.0.0.1");
    assert_eq!(rec.port, h.site.port());
    assert_eq!(rec.path.as_deref(), Some("/hello?x=1"));
    assert_eq!(rec.status, 200);
    assert_eq!((rec.bytes_up, rec.bytes_down), (0, 5));
    assert_eq!(rec.request_sha256.as_deref(), Some(sha(b"").as_str()));
    assert_eq!(rec.response_sha256.as_deref(), Some(sha(b"hello").as_str()));
    assert!(!rec.bodies_kept);
    assert_eq!(rec.refused, None);
    assert_eq!(rec.cut, None);
    assert!(rec.time_ms > 0);
}

#[tokio::test]
async fn the_site_hears_the_checked_host_whatever_host_the_client_wrote() {
    // Only the test site's address is allowed. A site on a shared address
    // picks the site by Host, so a client that names another one in Host
    // would reach it past the allowlist.
    let policy = ClientPolicy { allow: Some(pats(&["127.0.0.1"])), ..ClientPolicy::default() };
    let provider = ProviderPolicy { deny_hosts: pats(&["denied.example"]), ..loopback_provider() };
    let h = start("host-header", provider, policy).await;
    let req = format!(
        "GET http://{0}/host HTTP/1.1\r\nHost: denied.example\r\nHost: other.example\r\nProxy-Authorization: {1}\r\n\
         Connection: close\r\n\r\n",
        h.site,
        auth(&h)
    );
    let r = send(h.proxy, req).await;
    assert_eq!(r.status, 200);
    assert_eq!(String::from_utf8_lossy(&r.body), h.site.to_string());
    let recs = records(&h, 1).await;
    assert_eq!(recs[0].host, "127.0.0.1");
}

#[tokio::test]
async fn an_address_the_provider_denies_is_refused_when_reached_by_a_name() {
    // The provider denies the site's address; `localhost` resolves to it
    // and matches no pattern by its text.
    let provider = ProviderPolicy { deny_hosts: pats(&["127.0.0.1", "[::1]"]), ..loopback_provider() };
    let h = start("deny-by-address", provider, ClientPolicy::default()).await;
    let req = format!(
        "GET http://localhost:{0}/hello HTTP/1.1\r\nHost: localhost:{0}\r\nProxy-Authorization: {1}\r\nConnection: close\r\n\r\n",
        h.site.port(),
        auth(&h)
    );
    let r = send(h.proxy, req).await;
    assert_eq!(r.status, 403);
    assert!(r.head.contains("host refused by the provider"), "{}", r.head);
    assert_eq!(records(&h, 1).await[0].refused.as_deref(), Some("host refused by the provider"));
}

#[tokio::test]
async fn bodies_are_kept_by_hash_when_the_policy_asks() {
    let policy = ClientPolicy { record_bodies: true, ..ClientPolicy::default() };
    let h = start("bodies", loopback_provider(), policy).await;
    let req = format!(
        "POST http://{0}/echo HTTP/1.1\r\nHost: {0}\r\nProxy-Authorization: {1}\r\nContent-Length: 4\r\nConnection: close\r\n\r\nping",
        h.site,
        auth(&h)
    );
    let r = send(h.proxy, req).await;
    assert_eq!(r.body, b"ping");
    let rec = &records(&h, 1).await[0];
    assert_eq!((rec.bytes_up, rec.bytes_down), (4, 4));
    assert_eq!(rec.request_sha256.as_deref(), Some(sha(b"ping").as_str()));
    assert!(rec.bodies_kept);
    assert_eq!(h.egress.bodies().get(&sha(b"ping")).unwrap(), b"ping");
}

#[tokio::test]
async fn a_sessions_records_stop_at_the_providers_limit() {
    // Room for two records of a plain GET, of about 450 bytes each.
    let provider = ProviderPolicy { max_session_records_bytes: 700, ..loopback_provider() };
    let h = start("records-limit", provider, ClientPolicy::default()).await;
    let mut n = 0;
    loop {
        let r = send(h.proxy, get(&h, "/hello", Some(&auth(&h)))).await;
        if r.status == 507 {
            assert!(r.head.contains("max_session_records_bytes"), "{}", r.head);
            break;
        }
        assert_eq!(r.status, 200);
        n += 1;
        records(&h, n).await;
        assert!(n < 10, "the limit never came");
    }
    assert_eq!(n, 2);
    // The refusals aren't recorded, and the records kept still verify.
    let path = h.egress.records_path(&h.id);
    let size = std::fs::metadata(&path).unwrap().len();
    assert_eq!(send(h.proxy, get(&h, "/hello", Some(&auth(&h)))).await.status, 507);
    let (status, _) = open_tunnel(&h, h.echo).await;
    assert_eq!(status, 507, "a tunnel too");
    assert_eq!(std::fs::metadata(&path).unwrap().len(), size);
    assert_eq!(verify_log(&path).unwrap().records, 2);
    // The far end of an egress tunnel takes no more connections either.
    let e = h.egress.open_connection(&h.id, "127.0.0.1", h.echo.port()).await.err().unwrap();
    assert_eq!(e.status, 507, "{}", e.message);
}

#[tokio::test]
async fn a_sessions_kept_bodies_stop_at_the_providers_limit() {
    let policy = ClientPolicy { record_bodies: true, ..ClientPolicy::default() };
    let provider = ProviderPolicy { max_session_kept_bytes: 1500, ..loopback_provider() };
    let h = start("kept-limit", provider, policy).await;
    let big = vec![b'x'; 1000];
    // The first answer, 1,000 bytes, is kept whole.
    let r = send(h.proxy, get(&h, "/big", Some(&auth(&h)))).await;
    assert_eq!((r.status, r.body.len()), (200, 1000));
    let first = &records(&h, 1).await[0];
    assert!(first.bodies_kept && first.response_kept, "{first:?}");
    // The second would pass 1,500: it is answered and its hash recorded,
    // but it isn't kept.
    let r = send(h.proxy, get(&h, "/big", Some(&auth(&h)))).await;
    assert_eq!((r.status, r.body,), (200, big.clone()));
    let rec = &records(&h, 2).await[1];
    assert!(!rec.bodies_kept && !rec.response_kept, "{rec:?}");
    assert_eq!(rec.response_sha256.as_deref(), Some(sha(&big).as_str()));
    // From then on the session's requests whose bodies would be kept are
    // refused, and the refusal is recorded; the body kept before stays.
    let r = send(h.proxy, get(&h, "/hello", Some(&auth(&h)))).await;
    assert_eq!(r.status, 507);
    assert!(r.head.contains("max_session_kept_bytes"), "{}", r.head);
    let rec = &records(&h, 3).await[2];
    assert!(rec.refused.as_deref().unwrap().contains("kept bodies reached"), "{rec:?}");
    assert_eq!(h.egress.bodies().get(&sha(&big)).unwrap(), big);
    // A tunnel keeps no body, so it still opens.
    let (status, _) = open_tunnel(&h, h.echo).await;
    assert_eq!(status, 200);
}

#[tokio::test]
async fn chunked_requests_are_forwarded_and_hashed() {
    let policy = ClientPolicy { record_bodies: true, ..ClientPolicy::default() };
    let h = start("chunked", loopback_provider(), policy).await;
    let req = format!(
        "POST http://{0}/echo HTTP/1.1\r\nHost: {0}\r\nProxy-Authorization: {1}\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n3\r\nabc\r\n2\r\nde\r\n0\r\n\r\n",
        h.site,
        auth(&h)
    );
    let r = send(h.proxy, req).await;
    assert_eq!(r.status, 200);
    assert_eq!(r.body, b"abcde");
    let rec = &records(&h, 1).await[0];
    assert_eq!(rec.request_sha256.as_deref(), Some(sha(b"abcde").as_str()));
    assert_eq!(h.egress.bodies().get(&sha(b"abcde")).unwrap(), b"abcde");
}

#[tokio::test]
async fn proxy_credentials_never_reach_the_site() {
    let h = start("creds", loopback_provider(), ClientPolicy::default()).await;
    let r = send(h.proxy, get(&h, "/auth", Some(&auth(&h)))).await;
    assert_eq!(r.body, b"not seen");
}

#[tokio::test]
async fn unknown_clients_are_asked_for_credentials() {
    let h = start("unknown", loopback_provider(), ClientPolicy::default()).await;
    let none = send(h.proxy, get(&h, "/hello", None)).await;
    assert_eq!(none.status, 407);
    assert!(none.head.to_ascii_lowercase().contains("proxy-authenticate: basic"));
    let wrong = send(h.proxy, get(&h, "/hello", Some(&basic_auth(&h.id, "guess")))).await;
    assert_eq!(wrong.status, 407);
    let stranger = send(h.proxy, get(&h, "/hello", Some(&basic_auth(&ClientId::new("other").unwrap(), TOKEN)))).await;
    assert_eq!(stranger.status, 407);
    assert_eq!(h.egress.records_head(&h.id).unwrap(), RecordsHead::empty());
}

#[tokio::test]
async fn a_source_address_identifies_a_client() {
    let h = start("source", loopback_provider(), ClientPolicy::default()).await;
    let svc = ClientId::new("svc-1").unwrap();
    h.egress
        .register(ClientRegistration::with_source(svc.clone(), "127.0.0.1".parse().unwrap(), ClientPolicy::default()))
        .unwrap();
    let r = send(h.proxy, get(&h, "/hello", None)).await;
    assert_eq!(r.status, 200);
    assert_eq!(records_of(&h.egress, &svc, 1).await[0].session, "svc-1");
    assert_eq!(h.egress.records_head(&h.id).unwrap().records, 0);
}

#[tokio::test]
async fn allowlist_and_denylist_apply() {
    let policy = ClientPolicy { allow: Some(pats(&["example.com"])), ..ClientPolicy::default() };
    let h = start("lists", loopback_provider(), policy).await;
    let r = send(h.proxy, get(&h, "/hello", Some(&auth(&h)))).await;
    assert_eq!(r.status, 403);
    assert!(r.head.contains("x-6529-egress-refused: host not on the session's allowlist"));

    h.egress.set_policy(&h.id, ClientPolicy { deny: pats(&["127.0.0.1"]), ..ClientPolicy::default() });
    assert_eq!(send(h.proxy, get(&h, "/hello", Some(&auth(&h)))).await.status, 403);

    h.egress.set_policy(&h.id, ClientPolicy { allow: Some(pats(&["*"])), ..ClientPolicy::default() });
    assert_eq!(send(h.proxy, get(&h, "/hello", Some(&auth(&h)))).await.status, 200);

    let recs = records(&h, 3).await;
    assert_eq!(recs[0].refused.as_deref(), Some("host not on the session's allowlist"));
    assert_eq!(recs[0].status, 403);
    assert_eq!(recs[0].response_sha256, None);
    assert_eq!(recs[1].refused.as_deref(), Some("host on the session's denylist"));
    assert_eq!(recs[2].refused, None);
}

#[tokio::test]
async fn the_providers_policy_always_wins() {
    let everything = ClientPolicy { allow: Some(pats(&["*"])), ..ClientPolicy::default() };

    // The default provider refuses loopback, by literal and by name.
    let h = start("provider-addr", ProviderPolicy::default(), everything.clone()).await;
    let r = send(h.proxy, get(&h, "/hello", Some(&auth(&h)))).await;
    assert_eq!(r.status, 403);
    let by_name = format!(
        "GET http://localhost:{0}/hello HTTP/1.1\r\nHost: localhost\r\nProxy-Authorization: {1}\r\nConnection: close\r\n\r\n",
        h.site.port(),
        auth(&h)
    );
    assert_eq!(send(h.proxy, by_name).await.status, 403);
    let recs = records(&h, 2).await;
    assert!(recs.iter().all(|r| r.refused.as_deref().unwrap().starts_with("address refused")));

    // A port the provider refuses, whatever the client allows. The site's
    // port is known only once it runs, so a second proxy refuses it.
    let mut provider = loopback_provider();
    let h = start("provider-port", provider.clone(), everything.clone()).await;
    provider.deny_ports.push(h.site.port());
    let h2 = start("provider-port2", provider, everything).await;
    let req = get(&h, "/hello", Some(&auth(&h2)));
    let r = send(h2.proxy, req).await;
    assert_eq!(r.status, 403);
    assert!(r.head.contains("port refused by the provider"));

    // SMTP through a tunnel, refused by default.
    let connect = format!(
        "CONNECT smtp.example.com:25 HTTP/1.1\r\nProxy-Authorization: {}\r\nConnection: close\r\n\r\n",
        auth(&h)
    );
    assert_eq!(send(h.proxy, connect).await.status, 403);
}

#[tokio::test]
async fn requests_a_minute_are_limited() {
    let policy = ClientPolicy { requests_per_minute: Some(3), ..ClientPolicy::default() };
    let h = start("rate", loopback_provider(), policy).await;
    for _ in 0..3 {
        assert_eq!(send(h.proxy, get(&h, "/hello", Some(&auth(&h)))).await.status, 200);
    }
    let r = send(h.proxy, get(&h, "/hello", Some(&auth(&h)))).await;
    assert_eq!(r.status, 429);
    assert!(r.head.contains("requests per minute exceeded"));
    let recs = records(&h, 4).await;
    assert_eq!(recs[3].refused.as_deref(), Some("requests per minute exceeded"));
}

#[tokio::test]
async fn the_byte_cap_cuts_a_response_and_refuses_the_next() {
    let policy = ClientPolicy { bytes_per_day: Some(1500), ..ClientPolicy::default() };
    let h = start("bytes", loopback_provider(), policy).await;
    let first = send(h.proxy, get(&h, "/big", Some(&auth(&h)))).await;
    assert_eq!((first.status, first.body.len()), (200, 1000));

    let second = send(h.proxy, get(&h, "/big", Some(&auth(&h)))).await;
    assert_eq!(second.status, 200);
    // The 500 bytes the cap allows arrive, then the connection closes short
    // of the 1000 its Content-Length promised.
    assert_eq!(second.body.len(), 500);

    let third = send(h.proxy, get(&h, "/hello", Some(&auth(&h)))).await;
    assert_eq!(third.status, 429);
    assert!(third.head.contains("bytes per day exceeded"));

    let recs = records(&h, 3).await;
    assert_eq!(recs[1].bytes_down, 500);
    assert_eq!(recs[1].cut.as_deref(), Some("bytes per day exceeded"));
    assert_eq!(recs[1].response_sha256.as_deref(), Some(sha(&[b'x'; 500]).as_str()));
    assert_eq!(recs[2].refused.as_deref(), Some("bytes per day exceeded"));
    assert_eq!(h.egress.bytes_used_today(&h.id), Some(1500));
    // The proxy's own count, which GET /metrics shows, is the same bytes.
    assert_eq!(h.egress.bytes_carried(), 1500);
}

#[tokio::test]
async fn the_proxy_counts_the_bytes_of_every_client_both_ways() {
    let h = start("carried", loopback_provider(), ClientPolicy::default()).await;
    assert_eq!(h.egress.bytes_carried(), 0);
    let (status, mut s) = open_tunnel(&h, h.echo).await;
    assert_eq!(status, 200);
    s.write_all(b"hello tunnel").await.unwrap();
    s.shutdown().await.unwrap();
    assert_eq!(read_all(&mut s).await, b"hello tunnel");
    // 12 bytes up and the same 12 echoed down.
    assert_eq!(h.egress.bytes_carried(), 24);
    // A client gone from the proxy leaves its bytes in the count.
    h.egress.unregister(&h.id);
    assert_eq!(h.egress.bytes_carried(), 24);
}

async fn open_tunnel(h: &Harness, target: SocketAddr) -> (u16, TcpStream) {
    let mut s = TcpStream::connect(h.proxy).await.unwrap();
    let req = format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\nProxy-Authorization: {}\r\n\r\n", auth(h));
    s.write_all(req.as_bytes()).await.unwrap();
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        assert_eq!(s.read(&mut byte).await.unwrap(), 1, "proxy closed before the end of its reply");
        head.push(byte[0]);
    }
    let status = String::from_utf8_lossy(&head).split(' ').nth(1).unwrap().parse().unwrap();
    (status, s)
}

async fn read_all(s: &mut TcpStream) -> Vec<u8> {
    let mut out = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        match s.read(&mut chunk).await {
            Ok(0) | Err(_) => return out,
            Ok(n) => out.extend_from_slice(&chunk[..n]),
        }
    }
}

#[tokio::test]
async fn connect_tunnels_carry_bytes_and_record_metadata_only() {
    let h = start("tunnel", loopback_provider(), ClientPolicy::default()).await;
    let (status, mut s) = open_tunnel(&h, h.echo).await;
    assert_eq!(status, 200);
    s.write_all(b"hello tunnel").await.unwrap();
    s.shutdown().await.unwrap();
    assert_eq!(read_all(&mut s).await, b"hello tunnel");

    let rec = &records(&h, 1).await[0];
    assert_eq!(rec.method, "CONNECT");
    assert_eq!((rec.host.as_str(), rec.port), ("127.0.0.1", h.echo.port()));
    assert_eq!(rec.status, 200);
    assert_eq!((rec.bytes_up, rec.bytes_down), (12, 12));
    assert_eq!((&rec.path, &rec.request_sha256, &rec.response_sha256), (&None, &None, &None));
    assert_eq!(rec.cut, None);
}

#[tokio::test]
async fn one_address_holds_a_limited_number_of_connections() {
    let h = start_with("conn-cap", loopback_provider(), ClientPolicy::default(), |c| {
        c.max_connections_per_addr = 3;
    })
    .await;
    // Three tunnels stay open, each holding one of the address's places.
    let mut held = Vec::new();
    for _ in 0..3 {
        let (status, s) = open_tunnel(&h, h.echo).await;
        assert_eq!(status, 200);
        held.push(s);
    }
    // The fourth connection is closed before it gets an answer.
    let mut fourth = TcpStream::connect(h.proxy).await.unwrap();
    let req = format!("CONNECT {0} HTTP/1.1\r\nHost: {0}\r\nProxy-Authorization: {1}\r\n\r\n", h.echo, auth(&h));
    let _ = fourth.write_all(req.as_bytes()).await;
    assert!(read_all(&mut fourth).await.is_empty(), "no answer past the limit");
    // A tunnel that ends gives its place back.
    let mut first = held.remove(0);
    first.shutdown().await.unwrap();
    read_all(&mut first).await;
    drop(first);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let mut s = TcpStream::connect(h.proxy).await.unwrap();
        let _ = s.write_all(get(&h, "/hello", Some(&auth(&h))).as_bytes()).await;
        let got = read_all(&mut s).await;
        if got.ends_with(b"hello") {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "the place never came back");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn the_byte_cap_closes_a_tunnel() {
    let policy = ClientPolicy { bytes_per_day: Some(10), ..ClientPolicy::default() };
    let h = start("tunnel-cap", loopback_provider(), policy).await;
    let (status, mut s) = open_tunnel(&h, h.echo).await;
    assert_eq!(status, 200);
    s.write_all(&[b'y'; 20]).await.unwrap();
    let echoed = read_all(&mut s).await;
    assert!(echoed.len() < 10, "echoed {} bytes, the cap is 10 both ways", echoed.len());
    let rec = &records(&h, 1).await[0];
    assert_eq!(rec.bytes_up + rec.bytes_down, 10);
    assert_eq!(rec.cut.as_deref(), Some("bytes per day exceeded"));
    let (status, _) = open_tunnel(&h, h.echo).await;
    assert_eq!(status, 429);
}

#[tokio::test]
async fn a_failed_upstream_is_recorded() {
    let h = start("down", loopback_provider(), ClientPolicy::default()).await;
    // Bind and drop, so the port is very likely closed.
    let closed = TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap();
    let (status, _) = open_tunnel(&h, closed).await;
    // Windows retries a refused connection for about two seconds, which
    // can outlast the test's connect timeout.
    let why = match status {
        502 => "can't connect to the host",
        504 => "connecting to the host timed out",
        other => panic!("status {other}"),
    };
    let r = send(
        h.proxy,
        format!(
            "GET https://{0}/ HTTP/1.1\r\nHost: {0}\r\nProxy-Authorization: {1}\r\nConnection: close\r\n\r\n",
            h.site,
            auth(&h)
        ),
    )
    .await;
    assert_eq!(r.status, 400);
    let recs = records(&h, 2).await;
    assert_eq!(recs[0].status, status);
    assert_eq!(recs[0].cut.as_deref(), Some(why));
    assert_eq!(recs[1].refused.as_deref(), Some("bad proxy request"));
}

#[tokio::test]
async fn the_records_chain_verifies_and_survives_a_restart() {
    let h = start("chain", loopback_provider(), ClientPolicy::default()).await;
    for _ in 0..3 {
        send(h.proxy, get(&h, "/hello", Some(&auth(&h)))).await;
    }
    let (_, mut s) = open_tunnel(&h, h.echo).await;
    s.write_all(b"x").await.unwrap();
    s.shutdown().await.unwrap();
    read_all(&mut s).await;
    records(&h, 4).await;

    let path = h.egress.records_path(&h.id);
    let head = h.egress.unregister(&h.id).unwrap();
    assert_eq!(head.records, 4);
    assert_eq!(verify_log(&path).unwrap(), head);

    // A new proxy on the same folder continues the same chain.
    let mut config = EgressConfig::new(h.dir.join("records"));
    config.provider = loopback_provider();
    let again = Egress::new(config).unwrap();
    again.register(ClientRegistration::with_token(h.id.clone(), TOKEN, ClientPolicy::default())).unwrap();
    assert_eq!(again.records_head(&h.id).unwrap(), head);
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy = l.local_addr().unwrap();
    let e = again.clone();
    tokio::spawn(async move { e.serve(l).await });
    send(proxy, get(&h, "/hello", Some(&auth(&h)))).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while again.records_head(&h.id).unwrap().records < 5 {
        assert!(tokio::time::Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let text = std::fs::read_to_string(&path).unwrap();
    let fifth: Record = serde_json::from_str(text.lines().nth(4).unwrap()).unwrap();
    assert_eq!((fifth.seq, fifth.prev.as_str()), (4, head.sha256.as_str()));
    assert_eq!(verify_log(&path).unwrap(), again.records_head(&h.id).unwrap());

    std::fs::write(&path, text.replacen("\"status\":200", "\"status\":404", 1)).unwrap();
    assert!(verify_log(&path).is_err());
}

/// Sends raw bytes over an in-memory stream that the proxy serves as a
/// connection from `peer`, as a VM's connection over vsock arrives, and
/// reads to the end.
async fn send_as(egress: &Egress, peer: SocketAddr, request: &[u8]) -> Reply {
    let (mut client, server) = tokio::io::duplex(1 << 16);
    egress.serve_connection(server, peer, "10.65.255.254:3128".parse().unwrap());
    client.write_all(request).await.unwrap();
    let mut buf = Vec::new();
    let _ = client.read_to_end(&mut buf).await;
    let split = buf.windows(4).position(|w| w == b"\r\n\r\n").expect("a response head");
    let head = String::from_utf8_lossy(&buf[..split]).to_string();
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    Reply { status, head, body: buf[split + 4..].to_vec() }
}

#[tokio::test]
async fn a_connection_handed_over_is_known_by_the_address_it_is_given() {
    let h = start("handed", loopback_provider(), ClientPolicy::default()).await;
    let vm = ClientId::new("vm-1").unwrap();
    let guest: SocketAddr = "10.65.0.2:40000".parse().unwrap();
    h.egress.register(ClientRegistration::with_source(vm.clone(), guest.ip(), ClientPolicy::default())).unwrap();
    let r = send_as(&h.egress, guest, get(&h, "/hello", None).as_bytes()).await;
    assert_eq!((r.status, &r.body[..]), (200, &b"hello"[..]), "{}", r.head);
    let recs = records_of(&h.egress, &vm, 1).await;
    assert_eq!((recs[0].session.as_str(), recs[0].path.as_deref()), ("vm-1", Some("/hello")));

    // Another session's address is another client, and one the proxy
    // doesn't know gets the same answer as a stranger on its listener.
    let r = send_as(&h.egress, "10.65.0.6:40000".parse().unwrap(), get(&h, "/hello", None).as_bytes()).await;
    assert_eq!(r.status, 407);

    // A tunnel works over it too.
    let (mut client, server) = tokio::io::duplex(1 << 16);
    h.egress.serve_connection(server, guest, "10.65.255.254:3128".parse().unwrap());
    client.write_all(format!("CONNECT {0} HTTP/1.1\r\nHost: {0}\r\n\r\n", h.echo).as_bytes()).await.unwrap();
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut b = [0u8; 1];
        assert_eq!(client.read(&mut b).await.unwrap(), 1, "the proxy closed before its answer");
        head.push(b[0]);
    }
    assert!(head.starts_with(b"HTTP/1.1 200"), "{}", String::from_utf8_lossy(&head));
    client.write_all(b"through the tunnel").await.unwrap();
    let mut back = [0u8; 18];
    client.read_exact(&mut back).await.unwrap();
    assert_eq!(&back, b"through the tunnel");
}

/// The client's records as the file holds them, for a client the proxy
/// no longer knows.
fn file_records(egress: &Egress, id: &ClientId) -> Vec<Record> {
    let text = std::fs::read_to_string(egress.records_path(id)).unwrap_or_default();
    text.lines().map(|l| serde_json::from_str(l).unwrap()).collect()
}

#[tokio::test]
async fn an_open_tunnel_closes_when_its_session_is_unregistered() {
    let h = start("tunnel-end", loopback_provider(), ClientPolicy::default()).await;
    let (status, mut s) = open_tunnel(&h, h.echo).await;
    assert_eq!(status, 200);
    s.write_all(b"before").await.unwrap();
    let mut echoed = [0u8; 6];
    s.read_exact(&mut echoed).await.unwrap();
    assert_eq!(&echoed, b"before");

    h.egress.unregister(&h.id).unwrap();
    // The proxy closes its end, so the client reads the tunnel's end
    // without closing its own.
    let rest = tokio::time::timeout(Duration::from_secs(5), read_all(&mut s))
        .await
        .expect("the tunnel stayed open after its session's access ended");
    assert!(rest.is_empty(), "{rest:?}");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while file_records(&h.egress, &h.id).is_empty() {
        assert!(tokio::time::Instant::now() < deadline, "the tunnel's record never arrived");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let recs = file_records(&h.egress, &h.id);
    assert_eq!(recs.len(), 1);
    assert_eq!((recs[0].method.as_str(), recs[0].bytes_up, recs[0].bytes_down), ("CONNECT", 6, 6));
    assert_eq!(recs[0].cut.as_deref(), Some("the session's access to the proxy ended"));
    let _ = std::fs::remove_dir_all(&h.dir);
}

#[tokio::test]
async fn unregister_settled_returns_the_head_after_the_closed_tunnels_record() {
    let h = start("tunnel-settled", loopback_provider(), ClientPolicy::default()).await;
    let (status, mut s) = open_tunnel(&h, h.echo).await;
    assert_eq!(status, 200);
    s.write_all(b"x").await.unwrap();
    let mut echoed = [0u8; 1];
    s.read_exact(&mut echoed).await.unwrap();

    let head = h.egress.unregister_settled(&h.id, Duration::from_secs(5)).await.unwrap();
    assert_eq!(head.records, 1, "the head follows the record of the tunnel it closed");
    assert_eq!(verify_log(&h.egress.records_path(&h.id)).unwrap(), head);
    assert_eq!(file_records(&h.egress, &h.id)[0].cut.as_deref(), Some("the session's access to the proxy ended"));
    assert!(h.egress.unregister_settled(&h.id, Duration::from_secs(1)).await.is_none(), "already gone");
    let _ = std::fs::remove_dir_all(&h.dir);
}
