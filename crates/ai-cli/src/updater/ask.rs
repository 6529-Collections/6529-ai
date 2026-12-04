//! Asking the running service for its version and the safe gap
//! (`GET /ai/v1/update/gap`), as `run/api.json` in the data folder names
//! it. The file is read with no link followed, its address must be the
//! service's on 127.0.0.1, and the service must pass the identity check
//! before the owner token is sent, as for every command.

use std::path::Path;
use std::time::Duration;

use ai_releases::records::Gap;

/// Reads a file below the data folder, at most so many bytes.
pub type ReadData<'a> = &'a dyn Fn(&Path, u64) -> Result<Vec<u8>, String>;

/// The service's answer, or None when it doesn't answer within 15 seconds.
pub fn ask(read: ReadData<'_>) -> Option<Gap> {
    let bytes = read(Path::new("run/api.json"), 64 * 1024).ok()?;
    let info: ai_api::ApiInfo = serde_json::from_slice(&bytes).ok()?;
    if !loopback(&info.url) {
        return None;
    }
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().ok()?;
    rt.block_on(async move { tokio::time::timeout(Duration::from_secs(15), ask_at(&info)).await.ok().flatten() })
}

/// `http://127.0.0.1:PORT` and nothing else, so the owner token never
/// leaves this computer.
pub fn loopback(url: &str) -> bool {
    url.strip_prefix("http://127.0.0.1:").is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

/// The most the updater reads of the identity check's answer, a line of
/// JSON with one HMAC in hex.
const IDENTITY_MAX: usize = 4 * 1024;
/// The most it reads of the gap's answer: a few fields and a line for
/// each served model.
const GAP_MAX: usize = 256 * 1024;

async fn ask_at(info: &ai_api::ApiInfo) -> Option<Gap> {
    let client = reqwest::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).build().ok()?;
    let challenge: [u8; 32] = ai_store::random_bytes(32).try_into().ok()?;
    let hex: String = challenge.iter().map(|b| format!("{b:02x}")).collect();
    let r = client.get(format!("{}/ai/v1/identity?challenge={hex}", info.url)).send().await.ok()?;
    let answer: serde_json::Value = serde_json::from_slice(&body(r, IDENTITY_MAX).await?).ok()?;
    if answer["hmac"].as_str() != Some(ai_api::identity_hmac(&info.token, &challenge).as_str()) {
        return None;
    }
    let r = client.get(format!("{}/ai/v1/update/gap", info.url)).bearer_auth(&info.token).send().await.ok()?;
    if !r.status().is_success() {
        return None;
    }
    serde_json::from_slice(&body(r, GAP_MAX).await?).ok()
}

/// The answer's body, or None once it passes `max` bytes, whether or not
/// it said its length. The updater runs elevated, and the service's own
/// user can put a program of theirs at the address `run/api.json` names.
async fn body(mut r: reqwest::Response, max: usize) -> Option<Vec<u8>> {
    if r.content_length().is_some_and(|n| n > max as u64) {
        return None;
    }
    let mut out = Vec::new();
    while let Some(chunk) = r.chunk().await.ok()? {
        if out.len() + chunk.len() > max {
            return None;
        }
        out.extend_from_slice(&chunk);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    const TOKEN: &str = "test-token";

    /// A service of the test's own on 127.0.0.1 that answers the identity
    /// check rightly, with `pad` more bytes in its JSON, and the gap with
    /// a `why` of `why` bytes. Each answer is chunked, with no length.
    fn service(pad: usize, why: usize) -> ai_api::ApiInfo {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming().take(2) {
                let mut stream = stream.unwrap();
                let mut line = String::new();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                reader.read_line(&mut line).unwrap();
                let mut header = String::new();
                while reader.read_line(&mut header).unwrap() > 2 {
                    header.clear();
                }
                let body = match line.split_once("challenge=") {
                    Some((_, rest)) => {
                        let hex = &rest[..64];
                        let challenge = ai_api::discovery::parse_challenge(hex).unwrap();
                        let hmac = ai_api::identity_hmac(TOKEN, &challenge);
                        format!("{{\"hmac\":\"{hmac}\",\"pad\":\"{}\"}}", "x".repeat(pad))
                    }
                    None => format!(
                        "{{\"version\":\"1\",\"pid\":1,\"gap\":\"safe\",\"why\":\"{}\",\"now_unix\":1,\"started_unix\":1}}",
                        "x".repeat(why)
                    ),
                };
                let head = "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ntransfer-encoding: chunked\r\n\
                            connection: close\r\n\r\n";
                let _ = stream.write_all(head.as_bytes());
                for part in body.as_bytes().chunks(16 * 1024) {
                    if stream.write_all(format!("{:x}\r\n", part.len()).as_bytes()).is_err()
                        || stream.write_all(part).is_err()
                        || stream.write_all(b"\r\n").is_err()
                    {
                        return;
                    }
                }
                let _ = stream.write_all(b"0\r\n\r\n");
            }
        });
        ai_api::ApiInfo { url, token: TOKEN.into(), pid: 1, api: 1 }
    }

    fn ask(info: &ai_api::ApiInfo) -> Option<ai_releases::records::Gap> {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(super::ask_at(info))
    }

    #[test]
    fn answers_within_their_caps_are_read() {
        let gap = ask(&service(100, 100)).expect("the gap");
        assert_eq!(gap.why.map(|w| w.len()), Some(100));
    }

    /// Both answers come from a program the service's user may control,
    /// to an updater that runs elevated: a long one is refused, not read
    /// whole.
    #[test]
    fn a_long_answer_is_refused() {
        assert!(ask(&service(8 << 20, 10)).is_none(), "an identity answer of 8 MiB");
        assert!(ask(&service(10, 8 << 20)).is_none(), "a gap answer of 8 MiB");
        assert!(ask(&service(super::IDENTITY_MAX, 10)).is_none(), "an identity answer just over its cap");
    }

    #[test]
    fn the_token_goes_to_loopback_only() {
        assert!(super::loopback("http://127.0.0.1:4529"));
        for url in [
            "http://127.0.0.1",
            "http://127.0.0.1:",
            "http://example.org:80",
            "https://127.0.0.1:1",
            "http://127.0.0.1:1/x",
        ] {
            assert!(!super::loopback(url), "{url}");
        }
    }
}
