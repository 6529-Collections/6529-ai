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
                let mut buf: Vec<u8> = Vec::new();
                let mut chunk = [0u8; 4096];
                // One reply for each whole request, however the reads split
                // it, until the client closes.
                loop {
                    let Some(len) = request_len(&buf) else {
                        match conn.read(&mut chunk).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => buf.extend_from_slice(&chunk[..n]),
                        }
                        continue;
                    };
                    buf.drain(..len);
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

/// The bytes of the first whole request in `buf`, its head and the body
/// its `Content-Length` gives, once all of them have arrived.
fn request_len(buf: &[u8]) -> Option<usize> {
    let head_end = buf.windows(4).position(|w| w == b"\r\n\r\n")? + 4;
    let head = std::str::from_utf8(&buf[..head_end]).ok()?;
    let body = head
        .lines()
        .filter_map(|l| l.split_once(':'))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case("content-length"))
        .and_then(|(_, v)| v.trim().parse::<usize>().ok())
        .unwrap_or(0);
    (buf.len() >= head_end + body).then_some(head_end + body)
}

#[test]
fn a_request_is_whole_only_with_its_head_and_its_body() {
    let req = b"POST / HTTP/1.1\r\nContent-Length: 2\r\n\r\n{}";
    assert_eq!(request_len(req), Some(req.len()));
    assert_eq!(request_len(&req[..req.len() - 1]), None, "the body's last byte is missing");
    assert_eq!(request_len(b"POST / HTTP/1.1\r\nContent-Le"), None, "the head is cut");
    assert_eq!(request_len(b"GET / HTTP/1.1\r\n\r\nGET"), Some(18), "no body, and the next request waits");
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
