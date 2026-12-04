//! A client whose connections leave through another proxy: two proxies in
//! one process, the near one's exit calling the far one's
//! `open_connection` over an in-memory pipe, as the network's egress
//! tunnel does over a stream.

use std::convert::Infallible;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use ai_egress::{
    basic_auth, ClientId, ClientPolicy, ClientRegistration, ConnectError, Egress, EgressConfig, Exit, ExitFuture,
    ExitIo, HostPattern, ProviderPolicy, Record, STATUS_UNKNOWN_CLIENT,
};
use http_body_util::{BodyExt, Full};
use hyper::body::{Bytes, Incoming};
use hyper::service::service_fn;
use hyper::{Request, Response};
use hyper_util::rt::TokioIo;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const TOKEN: &str = "exit-test-token";

fn temp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ai-egress-exit-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

async fn site(req: Request<Incoming>) -> Result<Response<Full<Bytes>>, Infallible> {
    let body = req.into_body().collect().await.map(|b| b.to_bytes()).unwrap_or_default();
    Ok(Response::new(Full::new(if body.is_empty() { Bytes::from_static(b"hello") } else { body })))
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

fn proxy(dir: &std::path::Path, provider: ProviderPolicy) -> Egress {
    let mut config = EgressConfig::new(dir);
    config.provider = provider;
    config.connect_timeout = Duration::from_secs(2);
    Egress::new(config).unwrap()
}

/// The far proxy, reached in memory.
struct LocalExit {
    far: Egress,
    client: ClientId,
}

impl Exit for LocalExit {
    fn name(&self) -> &str {
        "far-provider"
    }

    fn connect<'a>(&'a self, host: &'a str, port: u16) -> ExitFuture<'a> {
        Box::pin(async move {
            let conn = self.far.open_connection(&self.client, host, port).await?;
            let (near, far) = tokio::io::duplex(64 << 10);
            tokio::spawn(conn.run(far));
            Ok(Box::new(near) as Box<dyn ExitIo>)
        })
    }
}

struct Pair {
    near: Egress,
    far: Egress,
    proxy: SocketAddr,
    near_id: ClientId,
    far_id: ClientId,
}

async fn pair(name: &str, far_provider: ProviderPolicy, far_policy: ClientPolicy) -> Pair {
    let dir = temp_dir(name);
    // The near proxy refuses loopback, as a VM host's does: its rules on
    // addresses don't apply to connections that leave through the exit.
    let near = proxy(&dir.join("near"), ProviderPolicy::default());
    let far = proxy(&dir.join("far"), far_provider);
    let far_id = ClientId::new("net-0123456789abcdef0123-s-1").unwrap();
    far.register(ClientRegistration::with_token(far_id.clone(), "unused", far_policy)).unwrap();
    let near_id = ClientId::new("s-1").unwrap();
    let exit = Arc::new(LocalExit { far: far.clone(), client: far_id.clone() });
    let policy = ClientPolicy { egress_provider: Some("far-provider".into()), ..ClientPolicy::default() };
    near.register(ClientRegistration::with_token(near_id.clone(), TOKEN, policy).with_exit(exit)).unwrap();
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    let e = near.clone();
    tokio::spawn(async move { e.serve(l).await });
    Pair { near, far, proxy: addr, near_id, far_id }
}

async fn send(proxy: SocketAddr, request: String) -> (u16, Vec<u8>) {
    let mut s = TcpStream::connect(proxy).await.unwrap();
    s.write_all(request.as_bytes()).await.unwrap();
    let mut buf = Vec::new();
    let _ = s.read_to_end(&mut buf).await;
    let split = buf.windows(4).position(|w| w == b"\r\n\r\n").expect("a response head");
    let head = String::from_utf8_lossy(&buf[..split]).to_string();
    (head.split(' ').nth(1).unwrap().parse().unwrap(), buf[split + 4..].to_vec())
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

fn loopback() -> ProviderPolicy {
    ProviderPolicy { refuse_non_public: false, ..ProviderPolicy::default() }
}

#[tokio::test]
async fn a_request_leaves_through_the_exit_and_both_proxies_record_it() {
    let site = start_site().await;
    let p = pair("http", loopback(), ClientPolicy::default()).await;
    let auth = basic_auth(&p.near_id, TOKEN);
    let req = format!(
        "POST http://{site}/echo HTTP/1.1\r\nHost: {site}\r\nProxy-Authorization: {auth}\r\nContent-Length: 4\r\nConnection: close\r\n\r\nping"
    );
    let (status, body) = send(p.proxy, req).await;
    assert_eq!((status, body.as_slice()), (200, &b"ping"[..]));

    // The near proxy read and recorded the request, and names the exit.
    let near = records(&p.near, &p.near_id, 1).await;
    assert_eq!((near[0].method.as_str(), near[0].path.as_deref()), ("POST", Some("/echo")));
    assert_eq!(near[0].egress_provider.as_deref(), Some("far-provider"));
    assert_eq!((near[0].bytes_up, near[0].bytes_down), (4, 4));
    // The far proxy connected and recorded the connection, as a CONNECT.
    let far = records(&p.far, &p.far_id, 1).await;
    assert_eq!((far[0].method.as_str(), far[0].host.as_str(), far[0].port), ("CONNECT", "127.0.0.1", site.port()));
    assert_eq!(far[0].status, 200);
    assert_eq!(far[0].egress_provider, None);
    assert!(far[0].bytes_up > 4 && far[0].bytes_down > 4, "the request and the answer, with their heads: {:?}", far[0]);
    assert!(far[0].path.is_none(), "the far proxy doesn't read what the connection carries");
}

#[tokio::test]
async fn the_exits_refusal_reaches_the_client_and_both_records() {
    let site = start_site().await;
    let far_policy = ClientPolicy { deny: vec![HostPattern::parse("127.0.0.1").unwrap()], ..ClientPolicy::default() };
    let p = pair("refused", loopback(), far_policy).await;
    let auth = basic_auth(&p.near_id, TOKEN);
    let req = format!(
        "GET http://{site}/ HTTP/1.1\r\nHost: {site}\r\nProxy-Authorization: {auth}\r\nConnection: close\r\n\r\n"
    );
    let (status, body) = send(p.proxy, req).await;
    assert_eq!(status, 403);
    assert!(String::from_utf8_lossy(&body).contains("far-provider"), "{}", String::from_utf8_lossy(&body));
    let near = records(&p.near, &p.near_id, 1).await;
    assert_eq!(near[0].status, 403);
    assert!(near[0].cut.as_deref().unwrap_or("").contains("the internet access provider far-provider"));
    let far = records(&p.far, &p.far_id, 1).await;
    assert_eq!(far[0].refused.as_deref(), Some("host on the session's denylist"));
}

#[tokio::test]
async fn the_far_proxy_checks_addresses_by_its_own_rules() {
    let site = start_site().await;
    // The far proxy refuses loopback, as it does by default.
    let p = pair("addresses", ProviderPolicy::default(), ClientPolicy::default()).await;
    let auth = basic_auth(&p.near_id, TOKEN);
    let req = format!(
        "GET http://{site}/ HTTP/1.1\r\nHost: {site}\r\nProxy-Authorization: {auth}\r\nConnection: close\r\n\r\n"
    );
    assert_eq!(send(p.proxy, req).await.0, 403);
    let far = records(&p.far, &p.far_id, 1).await;
    assert_eq!(far[0].refused.as_deref(), Some("address refused by the provider: not a public address"));
}

/// An exit whose provider answers every connection with a status of its
/// choosing.
struct LyingExit(u16);

impl Exit for LyingExit {
    fn name(&self) -> &str {
        "lying-provider"
    }

    fn connect<'a>(&'a self, _: &'a str, _: u16) -> ExitFuture<'a> {
        Box::pin(async move { Err(ConnectError { status: self.0, message: "no".into() }) })
    }
}

#[tokio::test]
async fn an_exits_failure_never_reaches_the_client_as_success() {
    let dir = temp_dir("lying");
    let near = proxy(&dir, ProviderPolicy::default());
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    let e = near.clone();
    tokio::spawn(async move { e.serve(l).await });
    for (n, (given, seen)) in [(200, 502), (101, 502), (429, 429), (700, 502)].into_iter().enumerate() {
        let id = ClientId::new(&format!("s-lie-{n}")).unwrap();
        let reg = ClientRegistration::with_token(id.clone(), TOKEN, ClientPolicy::default())
            .with_exit(Arc::new(LyingExit(given)));
        near.register(reg).unwrap();
        let auth = basic_auth(&id, TOKEN);
        let req =
            format!("CONNECT example.com:443 HTTP/1.1\r\nProxy-Authorization: {auth}\r\nConnection: close\r\n\r\n");
        assert_eq!(send(addr, req).await.0, seen, "the exit said {given}");
    }
}

#[tokio::test]
async fn a_client_the_far_proxy_doesnt_know_gets_a_status_of_its_own() {
    let dir = temp_dir("unknown");
    let far = proxy(&dir, loopback());
    let id = ClientId::new("net-gone").unwrap();
    let err: ConnectError = far.open_connection(&id, "example.com", 443).await.unwrap_err();
    assert_eq!(err.status, STATUS_UNKNOWN_CLIENT);
    assert!(!far.records_path(&id).exists(), "nothing is recorded for a client that has no file");
}

/// A tunnel's far end: a connection the far proxy made for a client of
/// another provider's, which closes when that client's access ends.
#[tokio::test]
async fn a_far_connection_closes_when_its_client_is_unregistered() {
    let dir = temp_dir("far-end");
    let far = proxy(&dir, loopback());
    let echo = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let echo_addr = echo.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = echo.accept().await {
            tokio::spawn(async move {
                let (mut r, mut w) = s.split();
                let _ = tokio::io::copy(&mut r, &mut w).await;
            });
        }
    });
    let id = ClientId::new("net-far-end").unwrap();
    far.register(ClientRegistration::with_token(id.clone(), "unused", ClientPolicy::default())).unwrap();
    let conn = far.open_connection(&id, "127.0.0.1", echo_addr.port()).await.unwrap();
    let (mut near, far_side) = tokio::io::duplex(64 << 10);
    let running = tokio::spawn(conn.run(far_side));
    near.write_all(b"ping").await.unwrap();
    let mut echoed = [0u8; 4];
    near.read_exact(&mut echoed).await.unwrap();
    assert_eq!(&echoed, b"ping");

    far.unregister(&id).unwrap();
    tokio::time::timeout(Duration::from_secs(5), running)
        .await
        .expect("the connection stayed open after its client's access ended")
        .unwrap();
    let mut rest = Vec::new();
    let _ = near.read_to_end(&mut rest).await;
    assert!(rest.is_empty());
    let text = std::fs::read_to_string(far.records_path(&id)).unwrap();
    let rec: Record = serde_json::from_str(text.lines().next().unwrap()).unwrap();
    assert_eq!(rec.cut.as_deref(), Some("the session's access to the proxy ended"));
    let _ = std::fs::remove_dir_all(&dir);
}
