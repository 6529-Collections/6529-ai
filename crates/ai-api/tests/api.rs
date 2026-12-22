//! The API against fake engines: a tiny HTTP server that answers like
//! llama-server (with a streamed reply it holds back until told), like
//! whisper-server and sd-server, and like an OpenAI-compatible upstream.

use std::convert::Infallible;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use ai_api::{serve_gateway, serve_local, ApiState, Mode, Running};
use ai_engines::{EngineState, Engines, Secret, SupervisorOptions};
use ai_store::{NewKey, Store};
use ai_types::{Engine, Modality};
use bytes::Bytes;
use http_body_util::combinators::UnsyncBoxBody;
use http_body_util::{BodyExt, Full};
use hyper::body::{Frame, Incoming};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response};
use hyper_util::rt::TokioIo;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, Notify};

const OWNER: &str = "owner-token-for-tests";
const ENGINE_KEY: &str = "engine-key-for-tests";
const UPSTREAM_KEY: &str = "sk-upstream-for-tests";

#[derive(Clone, Debug)]
struct Seen {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Bytes,
}

impl Seen {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }

    /// Whether `secret` appears anywhere in what the fake received.
    fn contains(&self, secret: &str) -> bool {
        self.headers.iter().any(|(k, v)| k.contains(secret) || v.contains(secret))
            || String::from_utf8_lossy(&self.body).contains(secret)
    }
}

struct FakeState {
    seen: Mutex<Vec<Seen>>,
    release: Notify,
}

struct Fake {
    base: String,
    state: Arc<FakeState>,
}

impl Fake {
    fn requests(&self, path: &str) -> Vec<Seen> {
        self.state.seen.lock().unwrap().iter().filter(|s| s.path == path).cloned().collect()
    }

    fn last(&self, path: &str) -> Seen {
        self.requests(path).pop().unwrap_or_else(|| panic!("no request to {path}"))
    }
}

/// A body fed by a channel, so the fake can hold the rest of a stream back.
struct ChannelBody(mpsc::Receiver<Bytes>);

impl hyper::body::Body for ChannelBody {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        self.0.poll_recv(cx).map(|o| o.map(|b| Ok(Frame::data(b))))
    }
}

type FakeBody = UnsyncBoxBody<Bytes, Infallible>;

fn reply(status: u16, content_type: &str, body: impl Into<Bytes>) -> Response<FakeBody> {
    Response::builder()
        .status(status)
        .header("content-type", content_type)
        .body(Full::new(body.into()).boxed_unsync())
        .unwrap()
}

const CHUNK1: &str = "data: {\"choices\":[{\"delta\":{\"content\":\"Hel\"}}]}\n\n";
const CHUNK2: &str = "data: {\"choices\":[{\"delta\":{\"content\":\"lo\"}}]}\n\n";
const DONE: &str = "data: [DONE]\n\n";

async fn fake_handler(req: Request<Incoming>, st: Arc<FakeState>) -> Result<Response<FakeBody>, Infallible> {
    let method = req.method().to_string();
    let path = req.uri().path().to_string();
    let headers =
        req.headers().iter().map(|(k, v)| (k.as_str().to_string(), v.to_str().unwrap_or("").to_string())).collect();
    let body = req.into_body().collect().await.unwrap().to_bytes();
    let seen = Seen { method, path: path.clone(), headers, body: body.clone() };
    let auth = seen.header("authorization").unwrap_or("").to_string();
    st.seen.lock().unwrap().push(seen);
    let json_type = "application/json";
    Ok(match path.as_str() {
        "/health" => reply(200, json_type, "{\"status\":\"ok\"}"),
        "/v1/models" if auth == format!("Bearer {UPSTREAM_KEY}") => reply(200, json_type, "{\"data\":[]}"),
        "/v1/models" => reply(401, json_type, "{\"error\":{\"message\":\"bad key\"}}"),
        "/v1/chat/completions" | "/v1/completions" => {
            let v: Value = serde_json::from_slice(&body).unwrap();
            if v["model"] == "busy" {
                reply(503, json_type, r#"{"error":{"message":"busy"}}"#)
            } else if v["stream"] == json!(true) {
                let (tx, rx) = mpsc::channel(4);
                let st = st.clone();
                tokio::spawn(async move {
                    let _ = tx.send(Bytes::from(CHUNK1)).await;
                    st.release.notified().await;
                    let _ = tx.send(Bytes::from(CHUNK2)).await;
                    let _ = tx.send(Bytes::from(DONE)).await;
                });
                Response::builder()
                    .status(200)
                    .header("content-type", "text/event-stream")
                    .body(ChannelBody(rx).boxed_unsync())
                    .unwrap()
            } else {
                let r = json!({"object": "chat.completion", "model": v["model"],
                    "choices": [{"message": {"role": "assistant", "content": "hello"}}]});
                reply(200, json_type, r.to_string())
            }
        }
        "/v1/embeddings" => reply(200, json_type, "{\"object\":\"list\",\"data\":[{\"embedding\":[0.5,0.25]}]}"),
        "/v1/images/generations" => reply(200, json_type, "{\"data\":[{\"b64_json\":\"aW1n\"}]}"),
        "/inference" => reply(200, json_type, "{\"text\":\" And so my fellow Americans.\\n\"}"),
        "/props" if auth == format!("Bearer {ENGINE_KEY}") => reply(200, json_type, "{\"voices\":[\"default\"]}"),
        "/props" => reply(401, json_type, "{\"error\":{\"message\":\"bad key\"}}"),
        "/tts" if auth != format!("Bearer {ENGINE_KEY}") => {
            reply(401, json_type, "{\"error\":{\"message\":\"bad key\"}}")
        }
        "/tts" => {
            // One sample for each character of the piece, so a test can
            // count what was spoken; "FAIL" fails as llama-server does.
            let v: Value = serde_json::from_slice(&body).unwrap();
            let input = v["input"].as_str().unwrap_or("");
            if input.contains("FAIL") {
                let e = r#"{"error":{"code":500,"message":"failed to process TTS prompt","type":"server_error"}}"#;
                reply(500, "application/json; charset=utf-8", e)
            } else if input.starts_with("BIG") {
                // 4 MiB of audio for each piece: 16 fill one reply's budget.
                reply(200, "audio/wav", ai_api::speak::wav(24_000, &vec![0u8; 4 << 20]))
            } else {
                let samples: Vec<u8> = input.chars().flat_map(|_| 1000i16.to_le_bytes()).collect();
                reply(200, "audio/wav", ai_api::speak::wav(24_000, &samples))
            }
        }
        "/v1/audio/speech" => reply(200, "audio/mpeg", "not really mp3"),
        "/v1/audio/transcriptions" => reply(200, json_type, "{\"text\":\"upstream words\"}"),
        _ => reply(404, json_type, "{}"),
    })
}

async fn fake_server() -> Fake {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let state = Arc::new(FakeState { seen: Mutex::new(Vec::new()), release: Notify::new() });
    let st = state.clone();
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else { return };
            let st = st.clone();
            tokio::spawn(async move {
                let svc = service_fn(move |req| fake_handler(req, st.clone()));
                let _ = http1::Builder::new().serve_connection(TokioIo::new(stream), svc).await;
            });
        }
    });
    Fake { base, state }
}

struct Env {
    api: String,
    port: u16,
    client: reqwest::Client,
    engine: Fake,
    upstream: Fake,
    store: Arc<Store>,
    state: Arc<ApiState>,
    running: Running,
}

async fn setup() -> Env {
    let engine = fake_server().await;
    let upstream = fake_server().await;
    let engines = Engines::new(SupervisorOptions::default()).unwrap();
    let local = |id: &str, modality, kind, caps: &[&str], key: Option<&str>| {
        let caps = caps.iter().map(|s| s.to_string()).collect();
        let slot = engines.add(id, modality, kind, caps).unwrap();
        slot.attach(engine.base.clone(), key.map(Secret::new));
    };
    local("llama", Modality::Chat, Engine::LlamaCpp, &["vision"], Some(ENGINE_KEY));
    local("embed", Modality::Embeddings, Engine::LlamaCpp, &[], Some(ENGINE_KEY));
    local("sd", Modality::Image, Engine::StableDiffusionCpp, &[], None);
    local("whisper", Modality::SpeechToText, Engine::WhisperCpp, &[], None);
    local("voice", Modality::TextToSpeech, Engine::LlamaCpp, &[], Some(ENGINE_KEY));
    // Registered but never started: it stays preparing.
    let _waiting = engines.add("loading", Modality::Chat, Engine::LlamaCpp, vec![]).unwrap();
    for (id, modality, name) in [
        ("gpt", Modality::Chat, "gpt-real"),
        ("gpt-stt", Modality::SpeechToText, "whisper-real"),
        ("gpt-tts", Modality::TextToSpeech, "tts-real"),
    ] {
        let slot = engines.add(id, modality, Engine::Upstream, vec![]).unwrap();
        let handle = slot.handle();
        slot.run_upstream(format!("{}/v1", upstream.base), name.into(), Secret::new(UPSTREAM_KEY));
        let s = handle.wait_for(Duration::from_secs(10), |s| s.state == EngineState::Ready).await;
        assert_eq!(s.state, EngineState::Ready, "{s:?}");
    }
    let store = Arc::new(Store::open_in_memory().unwrap());
    let state = ApiState::new(engines, store.clone(), OWNER.into(), Mode::Local).unwrap();
    let running = serve_local(state.clone(), 0).await.unwrap();
    let port = running.port;
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    Env { api: format!("http://127.0.0.1:{port}"), port, client, engine, upstream, store, state, running }
}

impl Env {
    fn get(&self, path: &str, key: &str) -> reqwest::RequestBuilder {
        self.client.get(format!("{}{path}", self.api)).bearer_auth(key)
    }

    fn post(&self, path: &str, key: &str, body: Value) -> reqwest::RequestBuilder {
        self.client.post(format!("{}{path}", self.api)).bearer_auth(key).json(&body)
    }

    fn app_key(&self, models: Option<Vec<&str>>) -> String {
        let now = ai_store::now_unix();
        let new = NewKey {
            name: "test app".into(),
            models: models.map(|m| m.into_iter().map(String::from).collect()),
            origins: vec![],
            expires_at: now + 3600,
            sessions: false,
            mcp: false,
        };
        self.store.create_key(new, now).unwrap().key
    }
}

async fn error_code(r: reqwest::Response) -> (u16, String) {
    let status = r.status().as_u16();
    let v: Value = r.json().await.unwrap();
    (status, v["error"]["code"].as_str().unwrap_or("").to_string())
}

#[tokio::test]
async fn the_page_needs_no_key_and_the_api_does() {
    let env = setup().await;
    let r = env.client.get(format!("{}/", env.api)).send().await.unwrap();
    assert_eq!(r.status(), 200);
    assert!(r.headers()["content-type"].to_str().unwrap().starts_with("text/html"));
    assert_eq!(r.headers()["content-security-policy"], "frame-ancestors 'none'");
    assert_eq!(r.headers()["x-content-type-options"], "nosniff");

    let r = env.client.get(format!("{}/v1/models", env.api)).send().await.unwrap();
    assert_eq!(error_code(r).await, (401, "invalid_api_key".into()));
    let r = env.get("/v1/models", "wrong").send().await.unwrap();
    assert_eq!(error_code(r).await, (401, "invalid_api_key".into()));
    env.running.stop().await;
}

#[tokio::test]
async fn a_foreign_host_header_is_refused() {
    let env = setup().await;
    let raw = |host: String| async move {
        let mut s = tokio::net::TcpStream::connect(("127.0.0.1", env.port)).await.unwrap();
        let req = format!(
            "GET /v1/models HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {OWNER}\r\nConnection: close\r\n\r\n"
        );
        s.write_all(req.as_bytes()).await.unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).await.unwrap();
        out
    };
    assert!(raw(format!("rebound.example:{}", env.port)).await.starts_with("HTTP/1.1 403"));
    assert!(raw(format!("localhost:{}", env.port)).await.starts_with("HTTP/1.1 403"));
    assert!(raw(format!("127.0.0.1:{}", env.port)).await.starts_with("HTTP/1.1 200"));
}

#[tokio::test]
async fn models_are_listed_with_owner_modality_and_capabilities() {
    let env = setup().await;
    let v: Value = env.get("/v1/models", OWNER).send().await.unwrap().json().await.unwrap();
    let find = |id: &str| v["data"].as_array().unwrap().iter().find(|m| m["id"] == id).cloned().unwrap();
    assert_eq!(v["object"], "list");
    assert_eq!(find("llama")["owned_by"], "local");
    assert_eq!(find("llama")["modality"], "chat");
    assert_eq!(find("llama")["capabilities"], json!(["vision"]));
    assert_eq!(find("gpt")["owned_by"], "upstream");
    assert_eq!(find("whisper")["modality"], "speech-to-text");
    assert_eq!(find("voice")["modality"], "text-to-speech");
    assert_eq!(find("loading")["state"], "preparing");
    // A key limited to one model sees one model.
    let key = env.app_key(Some(vec!["embed"]));
    let v: Value = env.get("/v1/models", &key).send().await.unwrap().json().await.unwrap();
    assert_eq!(v["data"].as_array().unwrap().len(), 1);
    assert_eq!(v["data"][0]["id"], "embed");
}

#[tokio::test]
async fn chat_goes_to_the_engine_with_the_engines_key() {
    let env = setup().await;
    let key = env.app_key(None);
    let body = json!({"model": "llama", "messages": [{"role": "user", "content": "hi"}], "x6529": {"tier": "local"}});
    let r = env
        .post("/v1/chat/completions", &key, body.clone())
        .header("cookie", format!("session={key}"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    // The reply carries the engine's bytes; no browser runs anything in it.
    assert_eq!(r.headers()["x-content-type-options"], "nosniff");
    assert_eq!(r.headers()["content-security-policy"], "default-src 'none'; sandbox; frame-ancestors 'none'");
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["choices"][0]["message"]["content"], "hello");
    let seen = env.engine.last("/v1/chat/completions");
    assert_eq!(seen.method, "POST");
    assert_eq!(seen.header("authorization"), Some(format!("Bearer {ENGINE_KEY}").as_str()));
    assert!(!seen.contains(&key), "the client's key reached the engine");
    assert!(seen.header("cookie").is_none());
    // A local engine gets the client's body as sent.
    assert_eq!(serde_json::from_slice::<Value>(&seen.body).unwrap(), body);
}

async fn read_stream(fake: &Fake, mut r: reqwest::Response) -> String {
    assert_eq!(r.status(), 200);
    assert_eq!(r.headers()["content-type"], "text/event-stream");
    // The first event must arrive while the engine still holds the rest
    // back; a proxy that buffered would wait here forever.
    let first = tokio::time::timeout(Duration::from_secs(5), r.chunk()).await.expect("no first event").unwrap();
    assert_eq!(first.as_deref(), Some(CHUNK1.as_bytes()));
    fake.state.release.notify_one();
    let mut rest = String::new();
    while let Some(c) = r.chunk().await.unwrap() {
        rest.push_str(std::str::from_utf8(&c).unwrap());
    }
    format!("{CHUNK1}{rest}")
}

#[tokio::test]
async fn admission_during_an_update_keeps_streams_and_refuses_new_requests() {
    let env = setup().await;
    let gateway = serve_gateway(env.state.clone(), "127.0.0.1:0".parse().unwrap()).await.unwrap();
    let key = env.app_key(None);
    let path = "/v1/chat/completions";
    let mut body = json!({"model": "llama", "stream": true, "messages": [{"role": "user", "content": "hi"}]});
    let stream = env.post(path, &key, body.clone()).send().await.unwrap();
    let activity = env.state.engines.activity();
    assert_eq!(activity.in_flight(), 1);

    let lock = std::env::temp_dir().join(format!("ai-api-admission-{}", std::process::id()));
    let file = std::fs::File::create(&lock).unwrap();
    file.try_lock().unwrap();
    activity.drain_for_update(&lock, false);
    body["stream"] = false.into();
    let unauthorized = env.post(path, "unknown", body.clone()).send().await.unwrap();
    assert_eq!(unauthorized.status(), 401);
    let gateway_url = format!("http://127.0.0.1:{}{path}", gateway.port);
    for request in [env.post(path, &key, body.clone()), env.client.post(gateway_url).bearer_auth(&key).json(&body)] {
        let reply = request.timeout(Duration::from_secs(5)).send().await.unwrap();
        assert_eq!(error_code(reply).await, (503, "updating".into()));
    }
    let local = ai_api::network::LocalEngines::new(env.state.engines.clone()).unwrap();
    let mut pieces = ai_net::Engine::run(&local, "llama", ai_net::Call::chat(body.clone()));
    let reply = std::future::poll_fn(|cx| pieces.as_mut().poll_next(cx)).await;
    assert!(matches!(reply, Some(Err(why)) if why.contains("updating")));
    assert_eq!(env.engine.requests(path).len(), 1, "only the original request reached the engine");
    assert_eq!(activity.in_flight(), 1);
    assert_eq!(read_stream(&env.engine, stream).await, format!("{CHUNK1}{CHUNK2}{DONE}"));
    drop(file);
    let reply = env.post(path, &key, body).send().await.unwrap();
    assert_eq!(reply.status(), 200);
    assert_eq!(env.engine.requests(path).len(), 2);
    gateway.stop().await;
    env.running.stop().await;
    std::fs::remove_file(lock).unwrap();
}

#[tokio::test]
async fn streams_pass_through_event_by_event() {
    let env = setup().await;
    let body = json!({"model": "llama", "stream": true, "messages": [{"role": "user", "content": "hi"}]});
    let r = env.post("/v1/chat/completions", OWNER, body).send().await.unwrap();
    let all = read_stream(&env.engine, r).await;
    assert_eq!(all, format!("{CHUNK1}{CHUNK2}{DONE}"));
}

#[tokio::test]
async fn an_upstream_gets_its_own_key_and_never_the_clients() {
    let env = setup().await;
    let key = env.app_key(Some(vec!["gpt"]));
    let body = json!({"model": "gpt", "stream": true, "messages": [{"role": "user", "content": "hi"}],
        "x6529": {"tier": "local"}});
    let r = env
        .post("/v1/chat/completions", &key, body)
        .header("x-api-key", &key)
        .header("api-key", &key)
        .header("cookie", format!("k={key}"))
        .header("x-goog-api-key", &key)
        .send()
        .await
        .unwrap();
    let all = read_stream(&env.upstream, r).await;
    assert_eq!(all, format!("{CHUNK1}{CHUNK2}{DONE}"));

    let seen = env.upstream.last("/v1/chat/completions");
    assert_eq!(seen.header("authorization"), Some(format!("Bearer {UPSTREAM_KEY}").as_str()));
    assert!(!seen.contains(&key), "the client's key reached the upstream: {seen:?}");
    assert!(!seen.contains(OWNER));
    let sent: Value = serde_json::from_slice(&seen.body).unwrap();
    assert_eq!(sent["model"], "gpt-real", "the upstream's name for the model");
    assert!(sent.get("x6529").is_none(), "OpenAI refuses fields it doesn't know");
    assert_eq!(sent["messages"][0]["content"], "hi");

    // The owner token is never passed on either.
    let r = env.post("/v1/chat/completions", OWNER, json!({"model": "gpt", "messages": []})).send().await.unwrap();
    assert_eq!(r.status(), 200);
    assert!(env.upstream.requests("/v1/chat/completions").iter().all(|s| !s.contains(OWNER)));
}

#[tokio::test]
async fn errors_follow_the_spec_codes() {
    let env = setup().await;
    let chat = |model: &str| json!({"model": model, "messages": []});
    let r = env.post("/v1/chat/completions", OWNER, chat("nope")).send().await.unwrap();
    assert_eq!(error_code(r).await, (404, "model_not_found".into()));
    let r = env.post("/v1/embeddings", OWNER, chat("llama")).send().await.unwrap();
    assert_eq!(error_code(r).await, (404, "model_not_found".into()), "a chat model is not an embeddings model");
    let r = env.post("/v1/chat/completions", OWNER, chat("loading")).send().await.unwrap();
    assert_eq!(error_code(r).await, (503, "no_provider".into()));
    let r = env.post("/v1/chat/completions", OWNER, json!({"messages": []})).send().await.unwrap();
    assert_eq!(error_code(r).await.0, 400);

    let limited = env.app_key(Some(vec!["llama"]));
    let r = env.post("/v1/chat/completions", &limited, chat("gpt")).send().await.unwrap();
    assert_eq!(error_code(r).await, (403, "scope_denied".into()));
    let r = env.get("/ai/v1/status", &limited).send().await.unwrap();
    assert_eq!(error_code(r).await, (403, "scope_denied".into()), "management is the owner's");

    let r = env
        .post("/v1/chat/completions", OWNER, chat("llama"))
        .header("origin", "https://evil.example")
        .send()
        .await
        .unwrap();
    assert_eq!(error_code(r).await, (403, "scope_denied".into()));
    let r =
        env.post("/v1/chat/completions", OWNER, chat("llama")).header("origin", env.api.clone()).send().await.unwrap();
    assert_eq!(r.status(), 200, "the page's own origin");

    let id = env.store.check_key(&limited, ai_store::now_unix()).unwrap().unwrap().id;
    env.store.revoke_key(id, ai_store::now_unix()).unwrap();
    let r = env.post("/v1/chat/completions", &limited, chat("llama")).send().await.unwrap();
    assert_eq!(error_code(r).await, (401, "invalid_api_key".into()));
}

#[tokio::test]
async fn completions_embeddings_and_images_are_routed() {
    let env = setup().await;
    let r = env.post("/v1/completions", OWNER, json!({"model": "llama", "prompt": "x"})).send().await.unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(env.engine.requests("/v1/completions").len(), 1);
    let v: Value = env
        .post("/v1/embeddings", OWNER, json!({"model": "embed", "input": "x"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(v["data"][0]["embedding"], json!([0.5, 0.25]));
    let v: Value = env
        .post("/v1/images/generations", OWNER, json!({"model": "sd", "prompt": "a cat"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(v["data"][0]["b64_json"], "aW1n");
    assert!(env.engine.last("/v1/images/generations").header("authorization").is_none(), "sd-server has no key");
}

fn audio_form(model: &str, format: Option<&str>) -> (String, Vec<u8>) {
    let mut parts = vec![
        ai_api::multipart::Part {
            name: "file".into(),
            filename: Some("speech.webm".into()),
            content_type: Some("audio/webm".into()),
            data: Bytes::from_static(b"\x1aE\xdf\xa3 not really webm"),
        },
        ai_api::multipart::Part::text("model", model),
        ai_api::multipart::Part::text("language", "en"),
    ];
    if let Some(f) = format {
        parts.push(ai_api::multipart::Part::text("response_format", f));
    }
    ai_api::multipart::build(&parts)
}

#[tokio::test]
async fn transcription_is_translated_for_whisper_server() {
    let env = setup().await;
    let (ct, body) = audio_form("whisper", None);
    let r = env
        .client
        .post(format!("{}/v1/audio/transcriptions", env.api))
        .bearer_auth(OWNER)
        .header("content-type", ct)
        .body(body)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let v: Value = r.json().await.unwrap();
    assert_eq!(v, json!({"text": "And so my fellow Americans."}));

    let seen = env.engine.last("/inference");
    let ct = seen.header("content-type").unwrap();
    let parts = ai_api::multipart::parse(&seen.body, &ai_api::multipart::boundary(ct).unwrap()).unwrap();
    let field = |n: &str| parts.iter().find(|p| p.name == n).cloned();
    assert_eq!(field("response_format").unwrap().as_text(), Some("json"));
    assert_eq!(field("language").unwrap().as_text(), Some("en"));
    let file = field("file").unwrap();
    assert_eq!(file.filename.as_deref(), Some("speech.webm"));
    assert_eq!(&file.data[..], b"\x1aE\xdf\xa3 not really webm");
    assert!(field("model").is_none(), "whisper-server serves one model");

    let (ct, body) = audio_form("whisper", Some("text"));
    let r = env
        .client
        .post(format!("{}/v1/audio/transcriptions", env.api))
        .bearer_auth(OWNER)
        .header("content-type", ct)
        .body(body)
        .send()
        .await
        .unwrap();
    assert!(r.headers()["content-type"].to_str().unwrap().starts_with("text/plain"));
    assert_eq!(r.text().await.unwrap(), "And so my fellow Americans.");
}

#[tokio::test]
async fn transcription_upstream_gets_its_model_name_and_key() {
    let env = setup().await;
    let key = env.app_key(None);
    let (ct, body) = audio_form("gpt-stt", None);
    let r = env
        .client
        .post(format!("{}/v1/audio/transcriptions", env.api))
        .bearer_auth(&key)
        .header("content-type", ct)
        .body(body)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(r.json::<Value>().await.unwrap()["text"], "upstream words");
    let seen = env.upstream.last("/v1/audio/transcriptions");
    assert_eq!(seen.header("authorization"), Some(format!("Bearer {UPSTREAM_KEY}").as_str()));
    assert!(!seen.contains(&key));
    let parts = ai_api::multipart::parse(
        &seen.body,
        &ai_api::multipart::boundary(seen.header("content-type").unwrap()).unwrap(),
    )
    .unwrap();
    assert_eq!(parts.iter().find(|p| p.name == "model").unwrap().as_text(), Some("whisper-real"));
}

/// The samples of a WAV reply from the fake engine: 1000 for each
/// character spoken, 0 for each pause.
fn spoken(wav: &[u8]) -> Vec<i16> {
    let (rate, data) = ai_api::speak::read_wav(wav).unwrap();
    assert_eq!(rate, 24_000);
    data.chunks(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect()
}

/// An error reply's status, code and message.
async fn refusal(r: reqwest::Response) -> (u16, String, String) {
    let status = r.status().as_u16();
    let v: Value = r.json().await.unwrap();
    let text = |k: &str| v["error"][k].as_str().unwrap_or("").to_string();
    (status, text("code"), text("message"))
}

#[tokio::test]
async fn speech_is_spoken_piece_by_piece_with_the_engines_key_and_voice() {
    let env = setup().await;
    let key = env.app_key(Some(vec!["voice"]));
    // 300 characters in two sentences: two pieces.
    let first = format!("{}.", "a".repeat(199));
    let second = format!("{}.", "b".repeat(99));
    let body = json!({"model": "voice", "input": format!("{first} {second}"), "voice": "alloy"});
    let r = env.post("/v1/audio/speech", &key, body).send().await.unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(r.headers()["content-type"], "audio/wav");
    let samples = spoken(&r.bytes().await.unwrap());
    // 200 ms between the pieces: 4,800 samples at 24,000 a second.
    assert_eq!(samples.len(), 200 + 4800 + 100);
    assert!(samples[..200].iter().all(|&s| s == 1000) && samples[5000..].iter().all(|&s| s == 1000));
    assert!(samples[200..5000].iter().all(|&s| s == 0));

    let asked = env.engine.requests("/tts");
    assert_eq!(asked.len(), 2);
    for (seen, piece) in asked.iter().zip([&first, &second]) {
        assert_eq!(seen.header("authorization"), Some(format!("Bearer {ENGINE_KEY}").as_str()));
        assert!(!seen.contains(&key), "the app key never reaches the engine");
        let body: Value = serde_json::from_slice(&seen.body).unwrap();
        assert_eq!(body, json!({"input": piece, "voice": "default", "response_format": "wav", "n_predict": 1000}));
    }
    assert_eq!(env.engine.last("/props").header("authorization"), Some(format!("Bearer {ENGINE_KEY}").as_str()));

    // The bare samples, for pcm.
    let body = json!({"model": "voice", "input": "Hi.", "response_format": "pcm"});
    let r = env.post("/v1/audio/speech", &key, body).send().await.unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(r.headers()["content-type"], "audio/pcm;rate=24000;encoding=signed-int;bits=16;channels=1");
    assert_eq!(&r.bytes().await.unwrap()[..], &[0xe8, 0x03, 0xe8, 0x03, 0xe8, 0x03][..]);
    env.running.stop().await;
}

#[tokio::test]
async fn speech_refuses_what_llama_server_cant_make_and_names_why() {
    let env = setup().await;
    let speak = |body: Value| env.post("/v1/audio/speech", OWNER, body).send();
    let (status, code, msg) =
        refusal(speak(json!({"model": "voice", "input": "Hi.", "response_format": "mp3"})).await.unwrap()).await;
    assert_eq!((status, code.as_str()), (400, "invalid_request"));
    assert_eq!(msg, "response_format mp3 is not supported here; ask for wav or pcm");
    let (status, _, msg) =
        refusal(speak(json!({"model": "voice", "input": "Hi.", "voice": "Brian"})).await.unwrap()).await;
    assert_eq!(status, 400);
    assert!(msg.starts_with("voice Brian is not one this model speaks with: its voices are default"), "{msg}");
    let (status, _, msg) = refusal(speak(json!({"model": "voice", "input": ""})).await.unwrap()).await;
    assert_eq!((status, msg.as_str()), (400, "input is empty: give the text to speak"));
    let (status, _, msg) = refusal(speak(json!({"model": "voice", "input": "x".repeat(4097)})).await.unwrap()).await;
    assert_eq!((status, msg.as_str()), (400, "input has 4097 characters, more than the 4096 one request takes"));
    // The engine's refusal comes back as provider_refused, with its words.
    let (status, code, msg) = refusal(speak(json!({"model": "voice", "input": "Hi. FAIL."})).await.unwrap()).await;
    assert_eq!((status, code.as_str()), (502, "provider_refused"));
    assert_eq!(msg, "the speech engine refused: failed to process TTS prompt");
    // Pieces that each fit, and together pass the 64 MiB a reply holds,
    // stop at the piece that passes it.
    let big: Vec<String> = (0..17).map(|i| format!("BIG{i:02} {}.", "x".repeat(190))).collect();
    let (status, code, msg) = refusal(speak(json!({"model": "voice", "input": big.join(" ")})).await.unwrap()).await;
    assert_eq!((status, code.as_str()), (502, "provider_refused"));
    assert!(msg.contains("longer than 4096 bytes"), "{msg}");
    let input =
        |r: &Seen| serde_json::from_slice::<Value>(&r.body).unwrap()["input"].as_str().unwrap_or("").to_string();
    assert_eq!(env.engine.requests("/tts").iter().filter(|r| input(r).starts_with("BIG")).count(), 17);
    // Only a text-to-speech model answers, and only for a key that names it.
    let (status, code, msg) = refusal(speak(json!({"model": "llama", "input": "Hi."})).await.unwrap()).await;
    assert_eq!((status, code.as_str(), msg.as_str()), (404, "model_not_found", "no text-to-speech model named llama"));
    let other = env.app_key(Some(vec!["llama"]));
    let r = env.post("/v1/audio/speech", &other, json!({"model": "voice", "input": "Hi."})).send().await.unwrap();
    assert_eq!(error_code(r).await, (403, "scope_denied".into()));
    let anyone =
        env.client.post(format!("{}/v1/audio/speech", env.api)).json(&json!({"model": "voice", "input": "Hi."}));
    assert_eq!(error_code(anyone.send().await.unwrap()).await, (401, "invalid_api_key".into()));
    env.running.stop().await;
}

#[tokio::test]
async fn speech_upstream_gets_the_request_with_its_model_name_and_key() {
    let env = setup().await;
    let key = env.app_key(None);
    let body = json!({"model": "gpt-tts", "input": "Hi.", "voice": "alloy", "response_format": "mp3"});
    let r = env.post("/v1/audio/speech", &key, body).send().await.unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(r.headers()["content-type"], "audio/mpeg");
    assert_eq!(r.text().await.unwrap(), "not really mp3");
    let seen = env.upstream.last("/v1/audio/speech");
    assert_eq!(seen.header("authorization"), Some(format!("Bearer {UPSTREAM_KEY}").as_str()));
    assert!(!seen.contains(&key));
    let sent: Value = serde_json::from_slice(&seen.body).unwrap();
    assert_eq!(sent, json!({"model": "tts-real", "input": "Hi.", "voice": "alloy", "response_format": "mp3"}));
    env.running.stop().await;
}

#[tokio::test]
async fn identity_answers_the_challenge_without_a_key() {
    let env = setup().await;
    let challenge = [0xabu8; 32];
    let hex = ai_models::hex(&challenge);
    let v: Value = env
        .client
        .get(format!("{}/ai/v1/identity?challenge={hex}", env.api))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(v["hmac"], ai_api::identity_hmac(OWNER, &challenge));
    let r = env.client.get(format!("{}/ai/v1/identity?challenge=12", env.api)).send().await.unwrap();
    assert_eq!(r.status(), 400);
}

#[tokio::test]
async fn keys_are_made_used_and_revoked_through_the_api() {
    let env = setup().await;
    let r = env
        .post("/ai/v1/keys", OWNER, json!({"name": "agent", "models": ["llama"], "expiresInDays": 7}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 201);
    let made: Value = r.json().await.unwrap();
    let key = made["key"].as_str().unwrap().to_string();
    assert!(key.starts_with("6529ai_"));
    let v: Value = env.get("/v1/models", &key).send().await.unwrap().json().await.unwrap();
    assert_eq!(v["data"].as_array().unwrap().len(), 1);

    let list: Value = env.get("/ai/v1/keys", OWNER).send().await.unwrap().json().await.unwrap();
    assert_eq!(list["data"][0]["name"], "agent");
    assert!(!list.to_string().contains(&key), "a key is shown only when made");

    let r = env.post("/ai/v1/keys", OWNER, json!({"name": "too long", "expiresInDays": 91})).send().await.unwrap();
    assert_eq!(r.status(), 400);

    let id = made["id"].as_i64().unwrap();
    let r = env.client.delete(format!("{}/ai/v1/keys/{id}", env.api)).bearer_auth(OWNER).send().await.unwrap();
    assert_eq!(r.status(), 200);
    let r = env.get("/v1/models", &key).send().await.unwrap();
    assert_eq!(r.status(), 401);
}

#[tokio::test]
async fn status_lists_engines_and_the_machine() {
    let env = setup().await;
    let v: Value = env.get("/ai/v1/status", OWNER).send().await.unwrap().json().await.unwrap();
    assert_eq!(v["mode"], "local");
    let engines = v["engines"].as_array().unwrap();
    let gpt = engines.iter().find(|e| e["model"] == "gpt").unwrap();
    assert_eq!(gpt["owned_by"], "upstream");
    assert_eq!(gpt["state"], "ready");
    assert!(!v.to_string().contains(UPSTREAM_KEY));
    assert!(!v.to_string().contains(ENGINE_KEY));
    assert!(v["models"].as_array().unwrap().iter().any(|m| m == "llama"));
    assert!(v["machine"].is_object());
    assert_eq!(v["suggestions"].as_array().unwrap().len(), 5);
}

#[tokio::test]
async fn only_the_matching_version_can_spend_a_chat_grant() {
    use sha2::{Digest, Sha256};

    let env = setup().await;
    let body = json!({"model":"llama","messages":[{"role":"user","content":"hi"}],"max_tokens":8});
    let grant = json!({"request":body,"uses":1,"expiresAt":ai_store::now_unix()+60});
    let reply: Value = env.post("/ai/v1/chat-grants", OWNER, grant).send().await.unwrap().json().await.unwrap();
    let current = reply["key"].as_str().unwrap();
    // Keep the same request bytes to isolate the hash domain.
    let bytes = br#"{"model":"llama","messages":[{"role":"user","content":"hi"}],"max_tokens":8}"#;
    let old_hash: [u8; 32] =
        Sha256::new().chain_update(b"6529-ai/local-chat/v1\0").chain_update(bytes).finalize().into();
    assert!(!env.store.take_chat_use(current, &old_hash).unwrap());
    let (id, old) = env.store.create_chat_grant("llama", &old_hash, 1, ai_store::now_unix() + 60).unwrap();
    let route = "/v1/chat/completions";
    assert_eq!(env.post(route, &old, body.clone()).send().await.unwrap().status(), 401);
    env.store.revoke_chat_grant(id).unwrap();
    assert!(!env.store.take_chat_use(&old, &old_hash).unwrap());
    assert_eq!(env.post(route, current, body).send().await.unwrap().status(), 200);
    assert_eq!(env.engine.requests(route).len(), 1);
    env.running.stop().await;
}

#[tokio::test]
async fn grants_require_an_authenticated_local_chat_engine_and_keep_its_kind() {
    let env = setup().await;
    let path = "/ai/v1/chat-grants";
    let route = "/v1/chat/completions";
    let body = json!({"model":"llama", "messages":[{"role":"user","content":"hi"}], "max_tokens":8});
    let grant = json!({"request":body,"uses":1,"expiresAt":ai_store::now_unix()+60});
    let made: Value = env.post(path, OWNER, grant.clone()).send().await.unwrap().json().await.unwrap();
    let key = made["key"].as_str().unwrap();
    let attach = |kind, base: &str, auth: Option<&str>| {
        let slot = env.state.engines.add("llama", Modality::Chat, kind, vec![]).unwrap();
        slot.attach(base.into(), auth.map(Secret::new));
    };
    for (kind, base, auth) in [
        (Engine::PyTorch, env.engine.base.as_str(), Some(ENGINE_KEY)),
        (Engine::LlamaCpp, env.engine.base.as_str(), None),
        (Engine::LlamaCpp, env.engine.base.as_str(), Some("")),
        (Engine::LlamaCpp, "http://192.0.2.1", Some(ENGINE_KEY)),
    ] {
        assert!(env.state.engines.remove("llama").await);
        attach(kind, base, auth);
        assert_eq!(env.post(path, OWNER, grant.clone()).send().await.unwrap().status(), 400);
        assert_eq!(env.post(route, key, body.clone()).send().await.unwrap().status(), 401);
    }
    assert!(env.state.engines.remove("llama").await);
    attach(Engine::Vllm, &env.engine.base, Some(ENGINE_KEY));
    assert_eq!(env.post(route, key, body.clone()).send().await.unwrap().status(), 401);
    assert!(env.engine.requests(route).is_empty());
    assert!(env.state.engines.remove("llama").await);
    attach(Engine::LlamaCpp, &env.engine.base, Some(ENGINE_KEY));
    assert_eq!(env.post(route, key, body).send().await.unwrap().status(), 200);
    assert_eq!(env.engine.requests(route).len(), 1);
    env.running.stop().await;
}

/// The chain export is the owner's, checks its action and account before
/// the chain, and answers `chain_off` while `[chain]` is off.
#[tokio::test]
async fn the_chain_export_is_the_owners_and_checks_its_request_first() {
    let env = setup().await;
    let path = "/ai/v1/chain/export";
    let account = format!("0x{}ab", "0".repeat(38));
    let grant = json!({"action": "grant", "account": account});
    let app = env.app_key(None);
    assert_eq!(env.post(path, &app, grant.clone()).send().await.unwrap().status(), 403);
    for action in ["open", "collect", "close", "claim", "transfer", "burn"] {
        let r = env.post(path, OWNER, json!({"action": action, "account": account})).send().await.unwrap();
        assert_eq!(r.status(), 400, "{action}");
    }
    let r = env.post(path, OWNER, json!({"action": "grant", "account": "0xab"})).send().await.unwrap();
    assert_eq!(r.status(), 400, "not an address");
    let extras = [
        ("model", json!("m")),
        ("to", json!(account)),
        ("amount", json!("1")),
        ("channel", json!("0x01")),
        ("days", json!(7)),
        ("hours", json!(1)),
    ];
    for (extra, value) in extras {
        let mut body = grant.clone();
        body[extra] = value;
        assert_eq!(env.post(path, OWNER, body).send().await.unwrap().status(), 400, "{extra}");
    }
    let r = env.post(path, OWNER, json!({"action": "model", "account": account})).send().await.unwrap();
    assert_eq!(r.status(), 400, "a model's entry names its model");
    let r = env.post(path, OWNER, grant).send().await.unwrap();
    assert_eq!(r.status(), 503);
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["error"]["code"], "chain_off");
    env.running.stop().await;
}

#[tokio::test]
async fn a_chat_grant_checks_the_whole_request_and_the_local_engine() {
    let env = setup().await;
    let path = "/ai/v1/chat-grants";
    let route = "/v1/chat/completions";
    let body = json!({"model":"llama", "messages":[{"role":"user","content":"draft"}], "max_tokens":10});
    let grant = json!({"request":body, "uses":2, "expiresAt":ai_store::now_unix()+60});
    let app = env.app_key(None);
    assert_eq!(env.post(path, &app, grant.clone()).send().await.unwrap().status(), 403);
    for model in ["gpt", "embed", "unknown"] {
        let mut invalid = grant.clone();
        invalid["request"]["model"] = json!(model);
        assert_eq!(env.post(path, OWNER, invalid).send().await.unwrap().status(), 400);
    }
    let response = env.post(path, OWNER, grant).send().await.unwrap();
    assert_eq!(response.status(), 201);
    let made: Value = response.json().await.unwrap();
    let key = made["key"].as_str().unwrap();
    let id = made["id"].as_i64().unwrap();
    for other in [path, "/ai/v1/keys", "/ai/v1/chain/wallet/send", "/ai/v1/vm/sessions", "/v1/embeddings"] {
        assert_eq!(env.post(other, key, body.clone()).send().await.unwrap().status(), 403);
    }
    for (field, value) in
        [("model", json!("gpt")), ("max_tokens", json!(11)), ("messages", json!([{"role":"user","content":"new"}]))]
    {
        let mut changed = body.clone();
        changed[field] = value;
        assert_eq!(env.post(route, key, changed).send().await.unwrap().status(), 401);
    }
    for extra in ["x6529", "tools", "stream", "n_predict"] {
        let mut changed = body.clone();
        changed[extra] = json!(true);
        assert_eq!(env.post(route, key, changed).send().await.unwrap().status(), 400);
    }
    let duplicate =
        r#"{"model":"llama","messages":[{"role":"user","content":"draft"}],"max_tokens":10,"max_tokens":10}"#;
    assert_eq!(env.post(route, key, json!({})).body(duplicate).send().await.unwrap().status(), 400);
    let cross = env.post(route, key, body.clone()).header("origin", "https://app.example").send().await.unwrap();
    assert_eq!(cross.status(), 403);
    let gw = serve_gateway(env.state.clone(), "127.0.0.1:0".parse().unwrap()).await.unwrap();
    let dest = format!("http://127.0.0.1:{}{route}", gw.port);
    assert_eq!(env.client.post(dest).bearer_auth(key).json(&body).send().await.unwrap().status(), 403);
    gw.stop().await;
    assert!(env.engine.requests(route).is_empty());
    assert!(env.upstream.requests(route).is_empty());
    assert_eq!(env.post(route, key, body.clone()).send().await.unwrap().status(), 200);
    let seen = env.engine.last(route);
    assert!(!seen.contains(key));
    assert_eq!(serde_json::from_slice::<Value>(&seen.body).unwrap(), body);
    let listed: Value = env.get(path, OWNER).send().await.unwrap().json().await.unwrap();
    assert_eq!(listed["data"][0]["usesLeft"], 1);
    assert!(!listed.to_string().contains(key));
    assert!(!listed.to_string().contains("draft"));
    let rotated: Value =
        env.post(&format!("{path}/{id}/rotate"), OWNER, json!({})).send().await.unwrap().json().await.unwrap();
    let next = rotated["key"].as_str().unwrap();
    assert_eq!(env.post(route, key, body.clone()).send().await.unwrap().status(), 401);
    let first = env.post(route, next, body.clone()).send();
    let second = env.post(route, next, body).send();
    let (a, b) = tokio::join!(first, second);
    let mut statuses = [a.unwrap().status().as_u16(), b.unwrap().status().as_u16()];
    statuses.sort();
    assert_eq!(statuses, [200, 401]);
    assert_eq!(env.engine.requests(route).len(), 2);
    env.running.stop().await;
}

async fn one_use_chat_grant(env: &Env, model: &str) -> (i64, String, Value) {
    let body = json!({"model":model,"messages":[{"role":"user","content":"hi"}],"max_tokens":8});
    let grant = json!({"request":body,"uses":1,"expiresAt":ai_store::now_unix()+60});
    let response = env.post("/ai/v1/chat-grants", OWNER, grant).send().await.unwrap();
    assert_eq!(response.status(), 201);
    let made: Value = response.json().await.unwrap();
    (made["id"].as_i64().unwrap(), made["key"].as_str().unwrap().to_owned(), body)
}

#[tokio::test]
async fn a_revoked_chat_grant_cannot_be_used_or_rotated() {
    let env = setup().await;
    let path = "/ai/v1/chat-grants";
    let route = "/v1/chat/completions";
    let (id, key, body) = one_use_chat_grant(&env, "llama").await;
    let revoke = env.client.delete(format!("{}{path}/{id}", env.api)).bearer_auth(OWNER).send().await.unwrap();
    assert_eq!(revoke.status(), 200);
    assert_eq!(env.post(route, &key, body).send().await.unwrap().status(), 401);
    assert_eq!(env.post(&format!("{path}/{id}/rotate"), OWNER, json!({})).send().await.unwrap().status(), 404);
    assert!(env.engine.requests(route).is_empty());
    env.running.stop().await;
}

#[tokio::test]
async fn a_chat_grant_keeps_its_use_while_the_engine_loads() {
    let env = setup().await;
    let route = "/v1/chat/completions";
    let slot = env.state.engines.add("starting", Modality::Chat, Engine::LlamaCpp, vec![]).unwrap();
    let (_, key, body) = one_use_chat_grant(&env, "starting").await;
    assert_eq!(env.post(route, &key, body.clone()).send().await.unwrap().status(), 503);
    assert!(env.engine.requests(route).is_empty());
    let list: Value = env.get("/ai/v1/chat-grants", OWNER).send().await.unwrap().json().await.unwrap();
    assert_eq!(list["data"][0]["usesLeft"], 1);
    slot.attach(env.engine.base.clone(), Some(Secret::new(ENGINE_KEY)));
    assert_eq!(env.post(route, &key, body.clone()).send().await.unwrap().status(), 200);
    assert_eq!(env.post(route, &key, body).send().await.unwrap().status(), 401);
    assert_eq!(env.engine.requests(route).len(), 1);
    env.running.stop().await;
}

#[tokio::test]
async fn a_chat_grant_counts_a_request_the_engine_receives_but_refuses() {
    let env = setup().await;
    let route = "/v1/chat/completions";
    let slot = env.state.engines.add("busy", Modality::Chat, Engine::LlamaCpp, vec![]).unwrap();
    slot.attach(env.engine.base.clone(), Some(Secret::new(ENGINE_KEY)));
    let (_, key, body) = one_use_chat_grant(&env, "busy").await;
    assert_eq!(env.post(route, &key, body.clone()).send().await.unwrap().status(), 503);
    assert_eq!(env.post(route, &key, body).send().await.unwrap().status(), 401);
    assert_eq!(env.engine.requests(route).len(), 1);
    env.running.stop().await;
}

#[tokio::test]
async fn a_chat_grant_stays_with_mlx() {
    let env = setup().await;
    let route = "/v1/chat/completions";
    let attach = |kind| {
        let slot = env.state.engines.add("apple", Modality::Chat, kind, vec![]).unwrap();
        slot.attach(env.engine.base.clone(), Some(Secret::new(ENGINE_KEY)));
    };
    attach(Engine::Mlx);
    let (_, key, body) = one_use_chat_grant(&env, "apple").await;
    for kind in [Engine::LlamaCpp, Engine::Vllm] {
        assert!(env.state.engines.remove("apple").await);
        attach(kind);
        assert_eq!(env.post(route, &key, body.clone()).send().await.unwrap().status(), 401);
    }
    assert!(env.engine.requests(route).is_empty());
    assert!(env.state.engines.remove("apple").await);
    attach(Engine::Mlx);
    assert_eq!(env.post(route, &key, body.clone()).send().await.unwrap().status(), 200);
    assert_eq!(env.engine.requests(route).len(), 1);
    let seen = env.engine.last(route);
    assert_eq!(serde_json::from_slice::<Value>(&seen.body).unwrap(), body);
    assert!(!seen.contains(&key));
    env.running.stop().await;
}

#[tokio::test]
async fn chat_grants_refuse_invalid_requests() {
    let env = setup().await;
    let path = "/ai/v1/chat-grants";
    for (messages, limit) in
        [(json!([{"role":"tool","content":"hi"}]), 8), (json!([]), 8), (json!([{"role":"user","content":"hi"}]), 0)]
    {
        let body = json!({"model":"llama","messages":messages,"max_tokens":limit});
        let grant = json!({"request":body,"uses":1,"expiresAt":ai_store::now_unix()+60});
        assert_eq!(env.post(path, OWNER, grant).send().await.unwrap().status(), 400);
    }
    let list: Value = env.get(path, OWNER).send().await.unwrap().json().await.unwrap();
    assert_eq!(list["data"], json!([]));
    env.running.stop().await;
}

#[tokio::test]
async fn chat_grants_refuse_get() {
    let env = setup().await;
    let route = "/v1/chat/completions";
    let (_, key, body) = one_use_chat_grant(&env, "llama").await;
    assert!(key.starts_with("6529task_"));
    for path in [route, "/v1/models"] {
        let response = env.get(path, &key).send().await.unwrap();
        assert_eq!(error_code(response).await, (403, "scope_denied".into()));
        assert!(env.engine.requests(path).is_empty());
        assert!(env.upstream.requests(path).iter().all(|seen| !seen.contains(&key)));
    }
    assert_eq!(env.post(route, &key, body).send().await.unwrap().status(), 200);
    env.running.stop().await;
}

#[tokio::test]
async fn a_gateway_takes_only_issued_keys_and_hides_management() {
    let env = setup().await;
    let gw = serve_gateway(env.state.clone(), "127.0.0.1:0".parse().unwrap()).await.unwrap();
    let base = format!("http://127.0.0.1:{}", gw.port);
    let r = env.client.get(format!("{base}/v1/models")).bearer_auth(OWNER).send().await.unwrap();
    assert_eq!(r.status(), 401, "the owner token is local only");
    let key = env.app_key(None);
    let r = env.client.get(format!("{base}/v1/models")).bearer_auth(&key).send().await.unwrap();
    assert_eq!(r.status(), 200);
    let r = env.client.get(format!("{base}/ai/v1/status")).bearer_auth(&key).send().await.unwrap();
    assert_eq!(r.status(), 404);
    let big = json!({"model": "llama", "messages": [{"role": "user", "content": "x".repeat(2 << 20)}]});
    let r = env.client.post(format!("{base}/v1/chat/completions")).bearer_auth(&key).json(&big).send().await.unwrap();
    assert_eq!(error_code(r).await, (413, "request_too_large".into()));
    gw.stop().await;
}

#[tokio::test]
async fn a_page_on_an_origin_a_key_lists_can_use_that_key() {
    let env = setup().await;
    let page = "http://127.0.0.1:3000";
    let now = ai_store::now_unix();
    let made = env
        .store
        .create_key(
            NewKey {
                name: "web app".into(),
                models: None,
                origins: vec![page.into()],
                expires_at: now + 3600,
                sessions: false,
                mcp: false,
            },
            now,
        )
        .unwrap();
    let preflight = |path: &str, origin: &str, headers: &str| {
        env.client
            .request(reqwest::Method::OPTIONS, format!("{}{path}", env.api))
            .header("origin", origin)
            .header("access-control-request-method", "POST")
            .header("access-control-request-headers", headers)
    };

    // The browser's check, with no key: yes for a listed origin.
    let r = preflight("/v1/chat/completions", page, "authorization, content-type").send().await.unwrap();
    assert_eq!(r.status(), 204);
    assert_eq!(r.headers()["access-control-allow-origin"], page);
    assert_eq!(r.headers()["access-control-allow-methods"], "GET, POST");
    assert!(r.headers().get("access-control-allow-credentials").is_none(), "never with cookies");

    // No for an origin no key lists, for the management API, and for other headers.
    let r = preflight("/v1/chat/completions", "https://evil.example", "authorization").send().await.unwrap();
    assert_eq!(r.status(), 403);
    assert!(r.headers().get("access-control-allow-origin").is_none());
    let r = preflight("/ai/v1/keys", page, "authorization").send().await.unwrap();
    assert_eq!(r.status(), 403);
    assert!(r.headers().get("access-control-allow-origin").is_none());
    let r = preflight("/v1/models", page, "authorization, x-extra").send().await.unwrap();
    assert_eq!(r.status(), 403);

    // The request itself: the listed key works, and the reply names the origin.
    let r = env.get("/v1/models", &made.key).header("origin", page).send().await.unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(r.headers()["access-control-allow-origin"], page);
    // A key that doesn't list the origin is refused, even from a listed one.
    let other = env.app_key(None);
    let r = env.get("/v1/models", &other).header("origin", page).send().await.unwrap();
    assert_eq!(error_code(r).await, (403, "scope_denied".into()));

    // Once the key is revoked, the origin is no longer listed.
    env.store.revoke_key(made.info.id, now).unwrap();
    let r = preflight("/v1/models", page, "authorization").send().await.unwrap();
    assert_eq!(r.status(), 403);
}
