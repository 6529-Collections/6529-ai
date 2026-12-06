//! The client for engines on loopback opens a new connection for each
//! request, so no request goes out on a connection the engine is closing
//! as its previous reply ends.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// A server on loopback that answers every request on a connection with a
/// short reply it keeps the connection open after, as llama-server does,
/// and counts the connections it accepts.
async fn counting_server() -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1/chat/completions", listener.local_addr().unwrap());
    let accepted = Arc::new(AtomicUsize::new(0));
    let count = accepted.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut conn, _)) = listener.accept().await else { return };
            count.fetch_add(1, Ordering::SeqCst);
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
                // One reply for each request read, until the client closes.
                while let Ok(n) = conn.read(&mut buf).await {
                    if n == 0 {
                        return;
                    }
                    let reply = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: keep-alive\r\n\r\n{}";
                    if conn.write_all(reply.as_bytes()).await.is_err() {
                        return;
                    }
                }
            });
        }
    });
    (url, accepted)
}

async fn two_requests(client: &reqwest::Client, url: &str) {
    for _ in 0..2 {
        let r = client.post(url).body("{}").send().await.unwrap();
        assert_eq!(r.status(), 200);
        assert_eq!(r.text().await.unwrap(), "{}");
    }
}

#[tokio::test]
async fn each_request_to_an_engine_opens_its_own_connection() {
    let (url, accepted) = counting_server().await;
    two_requests(&ai_api::engine_client().unwrap(), &url).await;
    assert_eq!(accepted.load(Ordering::SeqCst), 2, "the second request reused the first one's connection");

    // A client that keeps idle connections sends both on one: the server
    // and the count do tell the two apart.
    let (url, accepted) = counting_server().await;
    two_requests(&reqwest::Client::builder().no_proxy().build().unwrap(), &url).await;
    assert_eq!(accepted.load(Ordering::SeqCst), 1);
}
