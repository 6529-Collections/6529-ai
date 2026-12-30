//! The routes for closed models added in the page: the owner adds a
//! company with its key, chooses its models and removes it again, under
//! `/ai/v1/upstreams`, and chat requests for those models go to the
//! company's API (see [`crate::upstreams`]).

// Handlers return a response either way; the error side is the same type as
// the success side, so boxing it would not make the result any smaller.
#![allow(clippy::result_large_err)]

use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use bytes::Bytes;
use hyper::body::{Frame, Incoming};
use hyper::header::{HeaderValue, CACHE_CONTROL, CONTENT_TYPE};
use hyper::{Method, Request, Response, StatusCode};
use serde_json::Value;
use tokio::sync::mpsc;

use crate::anthropic;
use crate::reply::{bad_request, error, json, not_found, Body, BoxError, Reply};
use crate::routes::{read_body, stream_back, Ctx};
use crate::upstreams::{
    anthropic_headers, message_of, redact, without_key, AddUpstreamBody, ChooseModelsBody, Target, UpstreamError,
    UpstreamKind, UpstreamModelsReply, UpstreamsReply,
};

/// The most bytes of a whole reply read from a company.
const MAX_REPLY_BYTES: usize = 32 << 20;
/// The most bytes of a company's error read.
const MAX_ERROR_BYTES: usize = 64 << 10;

/// `/ai/v1/upstreams` and what follows it, as `rest`.
pub(crate) async fn route(req: Request<Incoming>, ctx: &Ctx, rest: &str) -> Reply {
    let ups = &ctx.state.upstreams;
    let method = req.method().clone();
    let parts: Vec<&str> = rest.trim_start_matches('/').split('/').filter(|p| !p.is_empty()).collect();
    match (&method, parts.as_slice()) {
        (&Method::GET, []) => Ok(json(StatusCode::OK, &UpstreamsReply { data: ups.views(), kinds: ups.kinds() })),
        (&Method::POST, []) => {
            let body = read_body(req, 64 << 10).await?;
            let add: AddUpstreamBody =
                serde_json::from_slice(&body).map_err(|e| bad_request(format!("bad request to add a company: {e}")))?;
            let (upstream, available) = ups.add(add).await.map_err(failed)?;
            Ok(json(StatusCode::CREATED, &UpstreamModelsReply { upstream, available }))
        }
        (&Method::GET, [id, "available"]) => {
            let available = ups.refresh(id).await.map_err(failed)?;
            let upstream = ups.view(id).ok_or_else(not_found)?;
            Ok(json(StatusCode::OK, &UpstreamModelsReply { upstream, available }))
        }
        (&Method::POST, [id, "models"]) => {
            let body = read_body(req, 256 << 10).await?;
            let c: ChooseModelsBody =
                serde_json::from_slice(&body).map_err(|e| bad_request(format!("bad choice of models: {e}")))?;
            Ok(json(StatusCode::OK, &ups.choose(id, &c.models).await.map_err(failed)?))
        }
        (&Method::DELETE, [id]) => Ok(json(StatusCode::OK, &ups.remove(id).map_err(failed)?)),
        _ => Err(not_found()),
    }
}

fn failed(e: UpstreamError) -> Response<Body> {
    match e {
        UpstreamError::Invalid(m) => bad_request(m),
        UpstreamError::NotFound(m) => error(StatusCode::NOT_FOUND, "not_found", m),
        UpstreamError::Refused(m) => error(StatusCode::BAD_REQUEST, "upstream_key_refused", m),
        UpstreamError::Timeout(m) => error(StatusCode::GATEWAY_TIMEOUT, "upstream_timeout", m),
        UpstreamError::Failed(m) => error(StatusCode::BAD_GATEWAY, "upstream_failed", m),
        UpstreamError::Save(m) => {
            log::error!("closed models: {m}");
            error(StatusCode::INTERNAL_SERVER_ERROR, "server_error", m)
        }
    }
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// A chat request for a closed model, sent to its company with the key
/// and nothing of the caller's. OpenAI, Google and other OpenAI-compatible
/// APIs get the request as it came, with their own name for the model and
/// without `x6529`, and the reply streams back unchanged. Anthropic's API
/// gets it in its own shape, and the reply comes back in OpenAI's.
pub(crate) async fn chat(ctx: &Ctx, t: Target, mut value: Value) -> Reply {
    let ups = &ctx.state.upstreams;
    let limit = ups.timeouts().answer;
    if t.kind == UpstreamKind::Anthropic {
        let turns = ups.anthropic_turns();
        let tr = anthropic::request(&value, &t.model.name, t.model.max_tokens, Some(&turns)).map_err(bad_request)?;
        let body = serde_json::to_vec(&tr.body).map_err(|e| bad_request(e.to_string()))?;
        let rb = ups.client().post(format!("{}/messages", t.base_url)).header(CONTENT_TYPE, "application/json");
        let resp = send(&t, anthropic_headers(rb, &t.key).body(body), limit).await?;
        if !resp.status().is_success() {
            return Err(refusal(&t, resp).await);
        }
        if tr.stream {
            return Ok(translated_stream(resp, tr.include_usage, t, turns));
        }
        let bytes = whole(&t, resp).await?;
        let v: Value = serde_json::from_slice(&bytes).map_err(|e| {
            error(StatusCode::BAD_GATEWAY, "upstream_failed", format!("{}'s reply is not JSON: {e}", t.company))
        })?;
        return Ok(json(StatusCode::OK, &anthropic::reply(&v, now(), Some(&turns))));
    }
    if let Some(obj) = value.as_object_mut() {
        // OpenAI refuses fields it doesn't know.
        obj.remove("x6529");
        obj.insert("model".into(), Value::String(t.model.name.clone()));
    }
    let body = serde_json::to_vec(&value).map_err(|e| bad_request(e.to_string()))?;
    let rb = ups
        .client()
        .post(format!("{}/chat/completions", t.base_url))
        .bearer_auth(t.key.expose())
        .header(CONTENT_TYPE, "application/json")
        .body(body);
    let resp = send(&t, rb, limit).await?;
    if !resp.status().is_success() {
        return Err(refusal(&t, resp).await);
    }
    Ok(stream_back(resp))
}

/// Sends the request and waits up to `limit` for the answer to start.
async fn send(t: &Target, rb: reqwest::RequestBuilder, limit: Duration) -> Result<reqwest::Response, Response<Body>> {
    match tokio::time::timeout(limit, rb.send()).await {
        Ok(Ok(r)) => Ok(r),
        Ok(Err(e)) => {
            let why = without_key(&e, &t.key);
            log::warn!("{}: cannot reach {}: {why}", t.model_id, t.company);
            Err(error(StatusCode::BAD_GATEWAY, "upstream_unreachable", format!("cannot reach {}: {why}", t.company)))
        }
        Err(_) => {
            let secs = limit.as_secs_f32();
            log::warn!("{}: {} did not answer within {secs} s", t.model_id, t.company);
            Err(error(
                StatusCode::GATEWAY_TIMEOUT,
                "upstream_timeout",
                format!("{} did not answer within {secs} s; try again, or pick another model", t.company),
            ))
        }
    }
}

/// A reply read whole, up to 32 MiB.
async fn whole(t: &Target, mut resp: reqwest::Response) -> Result<Vec<u8>, Response<Body>> {
    let mut bytes = Vec::new();
    loop {
        match resp.chunk().await {
            Ok(Some(c)) if bytes.len() + c.len() <= MAX_REPLY_BYTES => bytes.extend_from_slice(&c),
            Ok(Some(_)) => {
                return Err(error(
                    StatusCode::BAD_GATEWAY,
                    "upstream_failed",
                    format!("{}'s reply is over 32 MiB", t.company),
                ))
            }
            Ok(None) => return Ok(bytes),
            Err(e) => {
                let why = without_key(&e, &t.key);
                return Err(error(
                    StatusCode::BAD_GATEWAY,
                    "upstream_failed",
                    format!("{}'s reply broke off: {why}", t.company),
                ));
            }
        }
    }
}

/// The company's error, said in 6529 AI's words with the company's own
/// message, cleared of anything that looks like the key. A refused key is
/// HTTP 502, so a client doesn't take it for its own key refused here.
async fn refusal(t: &Target, mut resp: reqwest::Response) -> Response<Body> {
    let status = resp.status().as_u16();
    let mut body = Vec::new();
    let read = async {
        while let Ok(Some(c)) = resp.chunk().await {
            if body.len() + c.len() > MAX_ERROR_BYTES {
                break;
            }
            body.extend_from_slice(&c);
        }
    };
    let _ = tokio::time::timeout(Duration::from_secs(10), read).await;
    let said = message_of(&body).map(|m| format!(": {}", redact(&m, &t.key))).unwrap_or_default();
    // The status alone: the company's message may hold the prompt.
    log::warn!("{}: {} answered HTTP {status}", t.model_id, t.company);
    let c = &t.company;
    match status {
        401 | 403 => error(
            StatusCode::BAD_GATEWAY,
            "upstream_key_refused",
            format!("{c} refused the key (HTTP {status}){said}. In Settings, check the key, or remove {c} and add it with a new key"),
        ),
        429 => error(
            StatusCode::TOO_MANY_REQUESTS,
            "rate_limited",
            format!("{c} answered HTTP 429, too many requests or no credit left{said}"),
        ),
        300..=399 => error(
            StatusCode::BAD_GATEWAY,
            "upstream_failed",
            format!("{c} answered HTTP {status}, a redirect; 6529 AI follows none, so the key never goes to another host"),
        ),
        400..=499 => error(
            StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_REQUEST),
            "upstream_refused",
            format!("{c} refused the request (HTTP {status}){said}"),
        ),
        _ => error(StatusCode::BAD_GATEWAY, "upstream_failed", format!("{c} answered HTTP {status}{said}")),
    }
}

/// A response body fed from a channel.
struct ChannelBody(mpsc::Receiver<Bytes>);

impl hyper::body::Body for ChannelBody {
    type Data = Bytes;
    type Error = BoxError;

    fn poll_frame(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<Frame<Bytes>, BoxError>>> {
        self.0.poll_recv(cx).map(|o| o.map(|b| Ok(Frame::data(b))))
    }
}

/// Anthropic's stream, as OpenAI's chunks while it comes. When the client
/// goes, the channel closes, the task ends and the connection to
/// Anthropic with it.
fn translated_stream(
    mut resp: reqwest::Response,
    include_usage: bool,
    t: Target,
    turns: std::sync::Arc<anthropic::Turns>,
) -> Response<Body> {
    let (tx, rx) = mpsc::channel::<Bytes>(16);
    tokio::spawn(async move {
        let key = t.key.clone();
        let mut s = anthropic::Stream::new(now(), include_usage, move |m: &str| redact(m, &key)).with_turns(turns);
        loop {
            // A silent response or a ping gives us nothing to send, so
            // a failed send alone cannot tell us the client has left.
            let chunk = tokio::select! {
                biased;
                _ = tx.closed() => return,
                chunk = resp.chunk() => chunk,
            };
            let out = match chunk {
                Ok(Some(c)) => s.push(&c),
                Ok(None) => s.end(),
                Err(e) => {
                    log::warn!("{}: {}'s stream broke off: {}", t.model_id, t.company, without_key(&e, &t.key));
                    s.end()
                }
            };
            for b in out {
                if tx.send(b).await.is_err() {
                    return;
                }
            }
            if s.is_done() {
                return;
            }
        }
    });
    use http_body_util::BodyExt;
    let mut r = Response::new(ChannelBody(rx).boxed_unsync());
    r.headers_mut().insert(CONTENT_TYPE, HeaderValue::from_static("text/event-stream"));
    r.headers_mut().insert(CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::upstreams::UpstreamModel;
    use http_body_util::BodyExt;
    use tokio::time::timeout;

    const PING: Bytes = Bytes::from_static(b"data: {\"type\":\"ping\"}\n\n");

    async fn started() -> (mpsc::Sender<Bytes>, Body) {
        // Dropping the response being translated closes this in-memory upstream.
        let (upstream, rx) = mpsc::channel(1);
        let response = Response::new(reqwest::Body::wrap(ChannelBody(rx)));
        let target = Target {
            model_id: "example/model".into(),
            kind: UpstreamKind::Anthropic,
            company: "example".into(),
            base_url: String::new(),
            key: ai_engines::Secret::new("placeholder"),
            model: UpstreamModel { name: "model".into(), vision: false, max_tokens: None },
        };
        let mut body = translated_stream(response.into(), false, target, Default::default()).into_body();
        upstream.send(Bytes::from_static(b"data: {\"type\":\"message_start\"}\n\n")).await.unwrap();
        let first = body.frame().await.unwrap().unwrap().into_data().unwrap();
        assert!(String::from_utf8_lossy(&first).contains("assistant"));
        (upstream, body)
    }

    #[tokio::test]
    async fn translated_silent_response_ends_when_the_client_leaves() {
        timeout(Duration::from_secs(3), async {
            let (upstream, body) = started().await;
            drop(body);
            upstream.closed().await;
        })
        .await
        .expect("the silent upstream response is still open");
    }

    #[tokio::test]
    async fn translated_ping_only_response_ends_when_the_client_leaves() {
        timeout(Duration::from_secs(3), async {
            let (upstream, body) = started().await;
            upstream.send(PING).await.unwrap();
            drop(body);
            while upstream.send(PING).await.is_ok() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the upstream is still sending pings");
    }

    #[tokio::test]
    async fn translated_connected_client_receives_the_end_after_pings() {
        timeout(Duration::from_secs(3), async {
            let (upstream, mut body) = started().await;
            upstream.send(PING).await.unwrap();
            upstream.send(Bytes::from_static(b"data: {\"type\":\"message_stop\"}\n\n")).await.unwrap();
            let last = body.frame().await.unwrap().unwrap().into_data().unwrap();
            assert_eq!(last, "data: [DONE]\n\n");
            assert!(body.frame().await.is_none());
            upstream.closed().await;
        })
        .await
        .unwrap();
    }
}
