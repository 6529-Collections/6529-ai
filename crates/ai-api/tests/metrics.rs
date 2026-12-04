//! `GET /metrics` through the API: off until turned on, never on a gateway,
//! read with the owner token or a key with the metrics scope, and counting
//! a streamed chat from a stand-in for llama-server without a prompt, a
//! reply or an unknown model's name in any label.

use std::convert::Infallible;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use ai_api::metrics::MetricsSettings;
use ai_api::{serve_gateway, serve_local, ApiState, Mode, Running};
use ai_engines::{Engines, SupervisorOptions};
use ai_store::{NewKey, Store};
use ai_types::{Engine, Modality};
use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::body::{Frame, Incoming};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response};
use hyper_util::rt::TokioIo;
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tokio::sync::mpsc;

const OWNER: &str = "owner-token-for-metrics-tests";
const PROMPT: &str = "a prompt that must stay out of every label";
const REPLY: &str = "words of the reply";

struct ChannelBody(mpsc::Receiver<Bytes>);

impl hyper::body::Body for ChannelBody {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        self.0.poll_recv(cx).map(|o| o.map(|b| Ok(Frame::data(b))))
    }
}

type FakeBody = http_body_util::combinators::UnsyncBoxBody<Bytes, Infallible>;

/// Answers like llama-server: a streamed chat of three chunks 30 ms apart,
/// then its usage.
async fn engine(req: Request<Incoming>) -> Result<Response<FakeBody>, Infallible> {
    let path = req.uri().path().to_string();
    let _ = req.into_body().collect().await;
    if path != "/v1/chat/completions" {
        let body = Full::new(Bytes::from_static(b"{\"status\":\"ok\"}")).boxed_unsync();
        return Ok(Response::builder().status(200).header("content-type", "application/json").body(body).unwrap());
    }
    let (tx, rx) = mpsc::channel(8);
    tokio::spawn(async move {
        for word in REPLY.split(' ').take(3) {
            let chunk = json!({"choices": [{"delta": {"content": word}}]});
            let _ = tx.send(Bytes::from(format!("data: {chunk}\n\n"))).await;
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        let usage = json!({"choices": [], "usage": {"completion_tokens": 3, "prompt_tokens": 9}});
        let _ = tx.send(Bytes::from(format!("data: {usage}\n\ndata: [DONE]\n\n"))).await;
    });
    let body = ChannelBody(rx).boxed_unsync();
    Ok(Response::builder().status(200).header("content-type", "text/event-stream").body(body).unwrap())
}

async fn fake_engine() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else { return };
            tokio::spawn(async move {
                let _ = http1::Builder::new().serve_connection(TokioIo::new(stream), service_fn(engine)).await;
            });
        }
    });
    base
}

struct Env {
    api: String,
    client: reqwest::Client,
    store: Arc<Store>,
    state: Arc<ApiState>,
    running: Running,
}

async fn setup(settings: MetricsSettings) -> Env {
    let base = fake_engine().await;
    let engines = Engines::new(SupervisorOptions::default()).unwrap();
    engines.add("llama", Modality::Chat, Engine::LlamaCpp, vec![]).unwrap().attach(base.clone(), None);
    // A vLLM engine and a pytorch model's engine answer as any local engine.
    engines.add("vl", Modality::Chat, Engine::Vllm, vec![]).unwrap().attach(base.clone(), None);
    engines.add("pt", Modality::Image, Engine::PyTorch, vec![]).unwrap().attach(base, None);
    let store = Arc::new(Store::open_in_memory().unwrap());
    let state = ApiState::new(engines, store.clone(), OWNER.into(), Mode::Local).unwrap();
    state.metrics.set_settings(settings);
    let running = serve_local(state.clone(), 0).await.unwrap();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    Env { api: format!("http://127.0.0.1:{}", running.port), client, store, state, running }
}

const ON: MetricsSettings = MetricsSettings { enabled: true, without_key: false };

impl Env {
    fn key(&self, models: Option<Vec<String>>, metrics: bool) -> String {
        let now = ai_store::now_unix();
        let new =
            NewKey { name: "k".into(), models, origins: vec![], expires_at: now + 3600, sessions: false, mcp: false };
        self.store.create_key_with_metrics(new, metrics, now).unwrap().key
    }

    async fn metrics(&self, key: Option<&str>) -> (u16, String) {
        let mut rb = self.client.get(format!("{}/metrics", self.api));
        if let Some(k) = key {
            rb = rb.bearer_auth(k);
        }
        let r = rb.send().await.unwrap();
        (r.status().as_u16(), r.text().await.unwrap())
    }
}

fn code(text: &str) -> String {
    serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|v| v["error"]["code"].as_str().map(str::to_string))
        .unwrap_or_default()
}

#[tokio::test]
async fn metrics_are_off_by_default_and_never_on_a_gateway() {
    let env = setup(MetricsSettings::default()).await;
    let (status, body) = env.metrics(Some(OWNER)).await;
    assert_eq!((status, code(&body).as_str()), (404, "not_found"));
    assert!(body.contains("[metrics] enabled = true"), "{body}");

    env.state.metrics.set_settings(ON);
    let gateway = serve_gateway(env.state.clone(), "127.0.0.1:0".parse().unwrap()).await.unwrap();
    let url = format!("http://{}/metrics", gateway.addrs[0]);
    let r = env.client.get(url).bearer_auth(OWNER).send().await.unwrap();
    assert_eq!(r.status(), 404);
    let (status, body) = env.metrics(Some(OWNER)).await;
    assert_eq!(status, 200, "{body}");
    gateway.stop().await;
    env.running.stop().await;
}

#[tokio::test]
async fn metrics_need_the_owner_or_a_key_with_the_metrics_scope() {
    let env = setup(ON).await;
    assert_eq!(env.metrics(None).await.0, 401);
    let plain = env.key(None, false);
    let (status, body) = env.metrics(Some(&plain)).await;
    assert_eq!((status, code(&body).as_str()), (403, "scope_denied"));
    assert_eq!(env.metrics(Some("6529ai_unknownkeyunknownkeyunk")).await.0, 401);

    let scraper = env.key(Some(vec![]), true);
    let (status, body) = env.metrics(Some(&scraper)).await;
    assert_eq!(status, 200, "{body}");
    // A key made for metrics alone reaches no model.
    let chat = json!({"model": "llama", "messages": [{"role": "user", "content": "hi"}]});
    let url = format!("{}/v1/chat/completions", env.api);
    let r = env.client.post(&url).bearer_auth(&scraper).json(&chat).send().await.unwrap();
    assert_eq!(r.status(), 403);

    let r = env
        .client
        .get(format!("{}/metrics", env.api))
        .bearer_auth(OWNER)
        .header("origin", "https://elsewhere.example")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 403, "a page on another origin may not read them");

    env.state.metrics.set_settings(MetricsSettings { enabled: true, without_key: true });
    assert_eq!(env.metrics(None).await.0, 200);
    // A wrong key is still refused.
    assert_eq!(env.metrics(Some(&plain)).await.0, 403);
    env.running.stop().await;
}

#[tokio::test]
async fn a_streamed_chat_is_counted_and_no_prompt_or_unknown_name_reaches_a_label() {
    let env = setup(ON).await;
    let url = format!("{}/v1/chat/completions", env.api);
    let body = json!({"model": "llama", "stream": true, "messages": [{"role": "user", "content": PROMPT}]});
    let r = env.client.post(&url).bearer_auth(OWNER).json(&body).send().await.unwrap();
    assert_eq!(r.status(), 200);
    let text = r.text().await.unwrap();
    assert!(text.contains("[DONE]"), "{text}");

    let unknown =
        json!({"model": "a-model-name-the-caller-made-up", "messages": [{"role": "user", "content": PROMPT}]});
    let r = env.client.post(&url).bearer_auth(OWNER).json(&unknown).send().await.unwrap();
    assert_eq!(r.status(), 404);

    let (status, m) = env.metrics(Some(OWNER)).await;
    assert_eq!(status, 200, "{m}");
    for want in [
        "ai6529_requests_total{route=\"chat\",model=\"llama\",status=\"200\"} 1",
        "ai6529_requests_in_flight{route=\"chat\",model=\"llama\"} 0",
        "ai6529_time_to_first_token_seconds_count{route=\"chat\",model=\"llama\"} 1",
        "ai6529_tokens_per_second_count{route=\"chat\",model=\"llama\"} 1",
        "ai6529_request_duration_seconds_count{route=\"chat\",model=\"llama\"} 1",
        "ai6529_request_errors_total{route=\"chat\",model=\"\",code=\"model_not_found\"} 1",
        "ai6529_engine_state{model=\"llama\",engine=\"llama-cpp\",state=\"ready\"} 1",
        "# TYPE ai6529_tokens_per_second histogram",
    ] {
        assert!(m.contains(want), "no line {want:?} in:\n{m}");
    }
    for secret in [PROMPT, REPLY, "a-model-name-the-caller-made-up", OWNER, "made-up"] {
        assert!(!m.contains(secret), "{secret:?} is in the metrics:\n{m}");
    }
    // 3 tokens, the last two arriving about 60 ms after the first: some
    // tens of tokens a second, in the buckets from 10 to 75.
    let rate_sum = m
        .lines()
        .find_map(|l| l.strip_prefix("ai6529_tokens_per_second_sum{route=\"chat\",model=\"llama\"} "))
        .and_then(|v| v.parse::<f64>().ok())
        .unwrap();
    assert!(rate_sum > 5.0 && rate_sum < 80.0, "{rate_sum}");
    env.running.stop().await;
}

#[tokio::test]
async fn the_reply_is_prometheus_text_and_not_kept_by_a_browser() {
    let env = setup(ON).await;
    let r = env.client.get(format!("{}/metrics", env.api)).bearer_auth(OWNER).send().await.unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(r.headers()["content-type"], "text/plain; version=0.0.4; charset=utf-8");
    assert_eq!(r.headers()["cache-control"], "no-store");
    assert_eq!(r.headers()["x-content-type-options"], "nosniff");
    let text = r.text().await.unwrap();
    assert!(text.contains(&format!("ai6529_build_info{{version=\"{}\"}} 1", env!("CARGO_PKG_VERSION"))));
    // Every line is a comment or `name{labels} value`.
    for line in text.lines().filter(|l| !l.starts_with('#')) {
        let (_, value) = line.rsplit_once(' ').unwrap_or_else(|| panic!("{line}"));
        assert!(value.parse::<f64>().is_ok(), "{line}");
    }
    let r = env.client.post(format!("{}/metrics", env.api)).bearer_auth(OWNER).send().await.unwrap();
    assert_eq!(r.status(), 405);
    env.running.stop().await;
}

#[tokio::test]
async fn vllm_and_pytorch_models_are_counted_and_named_as_any_engine() {
    let env = setup(ON).await;
    let url = format!("{}/v1/chat/completions", env.api);
    let body = json!({"model": "vl", "stream": true, "messages": [{"role": "user", "content": PROMPT}]});
    let r = env.client.post(&url).bearer_auth(OWNER).json(&body).send().await.unwrap();
    assert_eq!(r.status(), 200);
    assert!(r.text().await.unwrap().contains("[DONE]"));
    let (status, m) = env.metrics(Some(OWNER)).await;
    assert_eq!(status, 200, "{m}");
    for want in [
        "ai6529_requests_total{route=\"chat\",model=\"vl\",status=\"200\"} 1",
        "ai6529_time_to_first_token_seconds_count{route=\"chat\",model=\"vl\"} 1",
        "ai6529_engine_state{model=\"vl\",engine=\"vllm\",",
        "ai6529_engine_state{model=\"pt\",engine=\"pytorch\",",
    ] {
        assert!(m.contains(want), "no line {want:?} in:\n{m}");
    }
    assert!(!m.contains(PROMPT));
    env.running.stop().await;
}
