//! Closed models added in the page, against a fake company on loopback: it
//! answers like OpenAI's API at `/v1` and like Anthropic's at
//! `/anthropic/v1`, records what it got, and fails or stalls on request.
//! Its model list changes while a test runs, and the daily read runs on a
//! schedule of milliseconds. No real company and no real key is involved.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Once};
use std::time::{Duration, Instant};

use ai_api::upstreams::{ReadSchedule, Timeouts, UpstreamKind};
use ai_api::{serve_gateway, serve_local, ApiState, Mode, Offers, Running};
use ai_engines::{Engines, SupervisorOptions};
use ai_store::{NewKey, Store};
use bytes::Bytes;
use http_body_util::combinators::UnsyncBoxBody;
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response};
use hyper_util::rt::TokioIo;
use serde_json::{json, Value};
use tokio::net::TcpListener;

const OWNER: &str = "owner-token-for-closed-model-tests";
/// The key the fake company takes. Made up: it opens nothing anywhere.
const GOOD: &str = "sk-test-good-0123456789abcdefXYZ1";
const BAD: &str = "sk-test-wrong-9876543210fedcbaQRS2";
const ANTHROPIC_GOOD: &str = "sk-ant-test-good-0123456789abcdefLMN3";

// --- Every log line, to check that no key reaches one -----------------------

static LOGS: Mutex<Vec<String>> = Mutex::new(Vec::new());

struct Capture;

impl log::Log for Capture {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }

    fn log(&self, record: &log::Record<'_>) {
        LOGS.lock().unwrap().push(format!("{} {}", record.target(), record.args()));
    }

    fn flush(&self) {}
}

static CAPTURE: Capture = Capture;
static INIT: Once = Once::new();

/// Every level, from every crate, as `AI_6529_LOG=trace` writes them.
fn capture_logs() {
    INIT.call_once(|| {
        log::set_logger(&CAPTURE).unwrap();
        log::set_max_level(log::LevelFilter::Trace);
    });
}

fn assert_no_key(what: &str, text: &str) {
    for key in [GOOD, BAD, ANTHROPIC_GOOD] {
        assert!(!text.contains(key), "{what} holds a key: {text}");
        // The masked form a company's error shows.
        assert!(!text.contains(&key[key.len() - 4..]), "{what} holds the end of a key: {text}");
    }
}

fn assert_logs_hold_no_key() {
    let logs = LOGS.lock().unwrap().join("\n");
    assert_no_key("the log", &logs);
}

// --- The fake company -------------------------------------------------------

#[derive(Clone, Debug)]
struct Seen {
    path: String,
    headers: Vec<(String, String)>,
    body: Bytes,
}

impl Seen {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }
}

type FakeBody = UnsyncBoxBody<Bytes, std::convert::Infallible>;

fn reply(status: u16, content_type: &str, body: impl Into<Bytes>) -> Response<FakeBody> {
    Response::builder()
        .status(status)
        .header("content-type", content_type)
        .body(Full::new(body.into()).boxed_unsync())
        .unwrap()
}

const OPENAI_STREAM: &str = "data: {\"choices\":[{\"delta\":{\"content\":\"Hel\"}}]}\n\n\
    data: {\"choices\":[{\"delta\":{\"content\":\"lo\"}}]}\n\ndata: [DONE]\n\n";

/// A streamed reply with a tool call, in OpenAI's shape.
const OPENAI_TOOL_STREAM: &str = "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"read_page\",\"arguments\":\"\"}}]}}]}\n\n\
    data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{\\\"url\\\":\\\"https://example.com/\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\ndata: [DONE]\n\n";

const ANTHROPIC_STREAM: &str = "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"model\":\"claude-test\",\"usage\":{\"input_tokens\":9}}}\n\n\
    event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n\
    event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Bon\"}}\n\n\
    event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"jour\"}}\n\n\
    event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":2}}\n\n\
    event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n";

/// How the fake answers for its model list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ListMode {
    Answer,
    /// As if the key were revoked since.
    Refuse,
    /// Drops the connection: a network error.
    Drop,
}

/// What the fake company keeps and how it behaves now.
#[derive(Clone)]
struct FakeState {
    seen: Arc<Mutex<Vec<Seen>>>,
    models: Arc<Mutex<Vec<String>>>,
    mode: Arc<Mutex<ListMode>>,
}

async fn company(req: Request<Incoming>, st: FakeState) -> Result<Response<FakeBody>, std::io::Error> {
    let path = req.uri().path().to_string();
    let query = req.uri().query().unwrap_or("").to_string();
    let headers: Vec<(String, String)> =
        req.headers().iter().map(|(k, v)| (k.as_str().to_string(), v.to_str().unwrap_or("").to_string())).collect();
    let body = req.into_body().collect().await.unwrap().to_bytes();
    let s = Seen { path: path.clone(), headers, body: body.clone() };
    let bearer = s.header("authorization").unwrap_or("").strip_prefix("Bearer ").unwrap_or("").to_string();
    let api_key = s.header("x-api-key").unwrap_or("").to_string();
    let version = s.header("anthropic-version").unwrap_or("").to_string();
    st.seen.lock().unwrap().push(s);
    let json_type = "application/json";
    // A wrong key's answer, the way OpenAI words it: the key in full and
    // masked, which 6529 AI must never pass on.
    let refused = |key: &str| {
        let masked = format!(
            "{}****************{}",
            key.get(..7).unwrap_or(""),
            key.get(key.len().saturating_sub(4)..).unwrap_or("")
        );
        let m = format!("Incorrect API key provided: {masked}. The key {key} is wrong.");
        reply(401, json_type, json!({"error": {"message": m, "type": "invalid_request_error"}}).to_string())
    };
    Ok(match path.as_str() {
        "/v1/models" if bearer == GOOD => {
            let mode = *st.mode.lock().unwrap();
            match mode {
                ListMode::Refuse => refused(&bearer),
                ListMode::Drop => return Err(std::io::Error::other("the fake drops the connection")),
                ListMode::Answer => {
                    let data: Vec<Value> =
                        st.models.lock().unwrap().iter().map(|m| json!({"id": m, "object": "model"})).collect();
                    reply(200, json_type, json!({"object": "list", "data": data}).to_string())
                }
            }
        }
        "/v1/models" if bearer == "sk-test-stalls-on-its-list-000000" => {
            tokio::time::sleep(Duration::from_secs(10)).await;
            reply(200, json_type, "{\"data\":[]}")
        }
        "/v1/models" => refused(&bearer),
        "/v1/chat/completions" => {
            if bearer != GOOD {
                return Ok(refused(&bearer));
            }
            let v: Value = serde_json::from_slice(&body).unwrap();
            match v["model"].as_str().unwrap_or("") {
                "slow" => {
                    tokio::time::sleep(Duration::from_secs(10)).await;
                    reply(200, json_type, "{}")
                }
                "broken" => reply(
                    500,
                    json_type,
                    json!({"error": {"message": format!("the server failed while it held {GOOD}")}}).to_string(),
                ),
                "revoked" => refused(GOOD),
                "tooly" => reply(200, "text/event-stream", OPENAI_TOOL_STREAM),
                _ if v["stream"] == json!(true) => reply(200, "text/event-stream", OPENAI_STREAM),
                m => reply(
                    200,
                    json_type,
                    json!({"object": "chat.completion", "model": m,
                        "choices": [{"message": {"role": "assistant", "content": "hello"}}]})
                    .to_string(),
                ),
            }
        }
        "/anthropic/v1/models" if api_key == ANTHROPIC_GOOD && version == "2026-10-21" && query == "limit=1000" => {
            reply(
                200,
                json_type,
                json!({"data": [{"type": "model", "id": "claude-test", "max_tokens": 64000,
                    "capabilities": {"image_input": {"supported": true}}}], "has_more": false})
                .to_string(),
            )
        }
        "/anthropic/v1/messages" if api_key == ANTHROPIC_GOOD && version == "2026-10-21" => {
            let v: Value = serde_json::from_slice(&body).unwrap();
            let answered = v["messages"]
                .as_array()
                .and_then(|m| m.last())
                .is_some_and(|m| m["content"][0]["type"] == "tool_result");
            if v["stream"] == json!(true) {
                reply(200, "text/event-stream", ANTHROPIC_STREAM)
            } else if v.get("tools").is_some() && !answered {
                reply(
                    200,
                    json_type,
                    json!({"id": "msg_t", "type": "message", "model": "claude-test",
                        "content": [
                            {"type": "thinking", "thinking": "", "signature": "sig-test"},
                            {"type": "tool_use", "id": "toolu_t1", "name": "read_page", "input": {"url": "https://example.com/"}}],
                        "stop_reason": "tool_use", "usage": {"input_tokens": 20, "output_tokens": 8}})
                    .to_string(),
                )
            } else {
                reply(
                    200,
                    json_type,
                    json!({"id": "msg_2", "type": "message", "model": "claude-test",
                        "content": [{"type": "text", "text": "Bonjour"}], "stop_reason": "end_turn",
                        "usage": {"input_tokens": 9, "output_tokens": 1}})
                    .to_string(),
                )
            }
        }
        "/anthropic/v1/models" | "/anthropic/v1/messages" => reply(
            401,
            json_type,
            "{\"type\":\"error\",\"error\":{\"type\":\"authentication_error\",\"message\":\"invalid x-api-key\"}}",
        ),
        _ => reply(404, json_type, "{}"),
    })
}

struct Company {
    base: String,
    seen: Arc<Mutex<Vec<Seen>>>,
    models: Arc<Mutex<Vec<String>>>,
    mode: Arc<Mutex<ListMode>>,
}

impl Company {
    fn requests(&self, path: &str) -> Vec<Seen> {
        self.seen.lock().unwrap().iter().filter(|s| s.path == path).cloned().collect()
    }

    /// Changes the model list the fake gives from now on.
    fn list(&self, names: &[&str]) {
        *self.models.lock().unwrap() = names.iter().map(|n| n.to_string()).collect();
    }

    fn answer(&self, mode: ListMode) {
        *self.mode.lock().unwrap() = mode;
    }
}

async fn fake_company() -> Company {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let st = FakeState {
        seen: Arc::new(Mutex::new(Vec::new())),
        models: Arc::new(Mutex::new(["model-a", "model-b", "slow", "broken", "revoked"].map(String::from).to_vec())),
        mode: Arc::new(Mutex::new(ListMode::Answer)),
    };
    let s = st.clone();
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else { return };
            let s = s.clone();
            tokio::spawn(async move {
                let svc = service_fn(move |req| company(req, s.clone()));
                let _ = http1::Builder::new().serve_connection(TokioIo::new(stream), svc).await;
            });
        }
    });
    Company { base, seen: st.seen, models: st.models, mode: st.mode }
}

// --- The service ------------------------------------------------------------

struct Env {
    api: String,
    client: reqwest::Client,
    company: Company,
    store: Arc<Store>,
    state: Arc<ApiState>,
    running: Running,
    dir: PathBuf,
}

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ai-api-upstreams-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

async fn start(dir: &Path, company: Company, store: Arc<Store>) -> Env {
    capture_logs();
    let engines = Engines::new(SupervisorOptions::default()).unwrap();
    let state = ApiState::with_offers(
        engines,
        store.clone(),
        OWNER.into(),
        Mode::Local,
        Offers::new(),
        Some(dir.to_path_buf()),
    )
    .unwrap();
    state.upstreams.set_base(UpstreamKind::Anthropic, &format!("{}/anthropic/v1", company.base)).unwrap();
    state.upstreams.set_timeouts(Timeouts { check: Duration::from_secs(2), answer: Duration::from_secs(1) });
    let running = serve_local(state.clone(), 0).await.unwrap();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    Env { api: format!("http://127.0.0.1:{}", running.port), client, company, store, state, running, dir: dir.into() }
}

async fn setup(name: &str) -> Env {
    let dir = temp(name);
    start(&dir, fake_company().await, Arc::new(Store::open_in_memory().unwrap())).await
}

impl Env {
    async fn call(&self, method: reqwest::Method, path: &str, key: &str, body: Option<Value>) -> (u16, String) {
        let mut rb = self.client.request(method, format!("{}{path}", self.api)).bearer_auth(key);
        if let Some(b) = body {
            rb = rb.json(&b);
        }
        let r = rb.send().await.unwrap();
        let status = r.status().as_u16();
        let text = r.text().await.unwrap();
        // Whatever the API answers, no key is in it.
        assert_no_key(&format!("the reply to {path}"), &text);
        (status, text)
    }

    async fn get(&self, path: &str, key: &str) -> (u16, Value) {
        let (s, t) = self.call(reqwest::Method::GET, path, key, None).await;
        (s, serde_json::from_str(&t).unwrap_or(Value::Null))
    }

    async fn post(&self, path: &str, key: &str, body: Value) -> (u16, Value) {
        let (s, t) = self.call(reqwest::Method::POST, path, key, Some(body)).await;
        (s, serde_json::from_str(&t).unwrap_or(Value::Null))
    }

    /// Adds the fake as another OpenAI-compatible API named Acme.
    async fn add_acme(&self, key: &str) -> (u16, Value) {
        let body = json!({"kind": "openai-compatible", "name": "Acme", "baseUrl": format!("{}/v1", self.company.base), "key": key});
        self.post("/ai/v1/upstreams", OWNER, body).await
    }

    async fn choose(&self, id: &str, models: &[&str]) -> (u16, Value) {
        self.post(&format!("/ai/v1/upstreams/{id}/models"), OWNER, json!({"models": models})).await
    }

    async fn model_ids(&self, key: &str) -> Vec<String> {
        let (s, v) = self.get("/v1/models", key).await;
        assert_eq!(s, 200, "{v}");
        v["data"].as_array().unwrap().iter().map(|m| m["id"].as_str().unwrap().to_string()).collect()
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

    async fn stop(self) {
        self.running.stop().await;
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn chat(model: &str, stream: bool) -> Value {
    json!({"model": model, "stream": stream, "messages": [{"role": "user", "content": "Say hello"}],
        "x6529": {"class": "any"}})
}

/// What `icacls` lists on `path`, in the system's language: the checks
/// hold on an English Windows.
#[cfg(windows)]
fn acl(path: &Path) -> String {
    let out = std::process::Command::new("icacls").arg(path).output().unwrap();
    String::from_utf8_lossy(&out.stdout).into_owned()
}

// --- The tests --------------------------------------------------------------

#[tokio::test]
async fn a_key_is_checked_with_one_call_and_kept_only_when_accepted() {
    let env = setup("check").await;
    let (s, v) = env.add_acme(BAD).await;
    assert_eq!(s, 400, "{v}");
    assert_eq!(v["error"]["code"], "upstream_key_refused");
    let m = v["error"]["message"].as_str().unwrap();
    assert!(m.starts_with("Acme refused the key (HTTP 401): Incorrect API key provided: [key]."), "{m}");
    assert_eq!(env.company.requests("/v1/models").len(), 1, "one call for the check");
    assert!(!env.dir.join("keys").join("upstream-acme.key").exists(), "a refused key is not kept");
    let (_, list) = env.get("/ai/v1/upstreams", OWNER).await;
    assert_eq!(list["data"], json!([]));

    let (s, v) = env.add_acme(GOOD).await;
    assert_eq!(s, 201, "{v}");
    assert_eq!(env.company.requests("/v1/models").len(), 2, "one more call for the check");
    assert_eq!(v["upstream"]["id"], "acme");
    assert_eq!(v["upstream"]["key"], "accepted");
    assert!(
        LOGS.lock().unwrap().iter().any(|l| l.contains("closed models: added Acme (acme)")),
        "the logger takes the service's lines, so the checks of the log mean something"
    );
    let names: Vec<&str> = v["available"].as_array().unwrap().iter().map(|m| m["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["broken", "model-a", "model-b", "revoked", "slow"]);
    assert_eq!(env.company.requests("/v1/models")[1].header("authorization"), Some(format!("Bearer {GOOD}").as_str()));

    // Only the owner adds, reads and removes them.
    let app = env.app_key(None);
    let (s, _) = env.get("/ai/v1/upstreams", &app).await;
    assert_eq!(s, 403);
    // A second API with the same name gets its own ID; the same company
    // twice is refused.
    let (s, v) = env.add_acme(GOOD).await;
    assert_eq!((s, v["upstream"]["id"].as_str()), (201, Some("acme-2")), "{v}");
    let (s, _) = env.call(reqwest::Method::DELETE, "/ai/v1/upstreams/acme-2", OWNER, None).await;
    assert_eq!(s, 200);
    let (s, v) =
        env.post("/ai/v1/upstreams", OWNER, json!({"kind": "anthropic", "key": BAD, "baseUrl": "https://x"})).await;
    assert_eq!(s, 400, "{v}");
    let (s, v) = env
        .post(
            "/ai/v1/upstreams",
            OWNER,
            json!({"kind": "openai-compatible", "name": "X", "key": GOOD, "baseUrl": "http://example.com/v1"}),
        )
        .await;
    assert_eq!(s, 400, "plain HTTP away from loopback: {v}");
    assert_logs_hold_no_key();
    env.stop().await;
}

#[tokio::test]
async fn the_key_is_kept_for_the_account_alone_and_the_choices_outlast_a_restart() {
    let env = setup("files").await;
    assert_eq!(env.add_acme(GOOD).await.0, 201);
    assert_eq!(env.choose("acme", &["model-a"]).await.0, 200);
    let key_file = env.dir.join("keys").join("upstream-acme.key");
    assert_eq!(std::fs::read_to_string(&key_file).unwrap().trim(), GOOD);
    let list = std::fs::read_to_string(env.dir.join("upstreams.json")).unwrap();
    assert!(list.contains("model-a") && !list.contains(GOOD), "{list}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&key_file), 0o600);
        assert_eq!(mode(&env.dir.join("keys")), 0o700);
        // A key file someone loosened is tightened at the next start.
        std::fs::set_permissions(&key_file, std::fs::Permissions::from_mode(0o644)).unwrap();
    }
    #[cfg(windows)]
    {
        for p in [env.dir.clone(), key_file.clone()] {
            let a = acl(&p);
            assert!(!a.contains("BUILTIN\\Users") && !a.contains("S-1-5-32-545"), "{a}");
            assert!(!a.contains("Everyone") && !a.contains("Authenticated Users"), "{a}");
        }
    }

    // A restart reads both files back, and checks nothing until asked.
    let Env { company, store, running, dir, .. } = env;
    running.stop().await;
    let calls = company.seen.lock().unwrap().len();
    let env = start(&dir, company, store).await;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&key_file).unwrap().permissions().mode() & 0o777, 0o600);
    }
    let (_, v) = env.get("/ai/v1/upstreams", OWNER).await;
    assert_eq!(v["data"][0]["key"], "unchecked");
    assert_eq!(
        v["data"][0]["models"],
        json!([{"id": "acme/model-a", "name": "model-a", "vision": false, "retired": false}])
    );
    assert!(env.model_ids(OWNER).await.contains(&"acme/model-a".to_string()));
    assert_eq!(env.company.seen.lock().unwrap().len(), calls, "no call at start");
    let (s, v) = env.get("/ai/v1/upstreams/acme/available", OWNER).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["upstream"]["key"], "accepted");
    assert_eq!(
        v["available"][1],
        json!({"name": "model-a", "vision": false, "chosen": true, "retired": false, "newModel": false})
    );
    assert_logs_hold_no_key();
    env.stop().await;
}

#[tokio::test]
async fn chosen_models_appear_beside_local_ones_and_chat_streams_through_the_company() {
    let env = setup("chat").await;
    assert_eq!(env.add_acme(GOOD).await.0, 201);
    assert!(env.model_ids(OWNER).await.is_empty(), "nothing shows until chosen");
    let (s, v) = env.choose("acme", &["model-a", "slow", "broken", "revoked"]).await;
    assert_eq!(s, 200, "{v}");
    let (s, v) = env.choose("acme", &["model-z"]).await;
    assert_eq!(s, 400, "a model the list lacks: {v}");

    let (_, list) = env.get("/v1/models", OWNER).await;
    let a = list["data"].as_array().unwrap().iter().find(|m| m["id"] == "acme/model-a").unwrap().clone();
    assert_eq!(a["owned_by"], "upstream");
    assert_eq!(a["upstream"], "Acme");
    assert_eq!(a["modality"], "chat");
    assert_eq!(a["state"], "ready");
    let (s, one) = env.get("/v1/models/acme/model-a", OWNER).await;
    assert_eq!((s, &one["id"]), (200, &json!("acme/model-a")));

    // Whole.
    let (s, v) = env.post("/v1/chat/completions", OWNER, chat("acme/model-a", false)).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["choices"][0]["message"]["content"], "hello");
    let sent = env.company.requests("/v1/chat/completions").pop().unwrap();
    assert_eq!(sent.header("authorization"), Some(format!("Bearer {GOOD}").as_str()));
    let body: Value = serde_json::from_slice(&sent.body).unwrap();
    assert_eq!(body["model"], "model-a", "the company's own name for it");
    assert!(body.get("x6529").is_none());
    assert!(sent.headers.iter().all(|(_, v)| !v.contains(OWNER)), "the caller's token stays here");

    // Streamed: the company's events pass through as they come.
    let r = env
        .client
        .post(format!("{}/v1/chat/completions", env.api))
        .bearer_auth(OWNER)
        .json(&chat("acme/model-a", true))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(r.headers()["content-type"], "text/event-stream");
    assert_eq!(r.text().await.unwrap(), OPENAI_STREAM);

    // Other routes are not passed.
    let (s, _) = env.post("/v1/completions", OWNER, json!({"model": "acme/model-a", "prompt": "x"})).await;
    assert_eq!(s, 400);
    assert_logs_hold_no_key();
    env.stop().await;
}

#[tokio::test]
async fn anthropic_gets_its_own_shape_and_the_reply_comes_back_in_openais() {
    let env = setup("anthropic").await;
    let (s, v) = env.post("/ai/v1/upstreams", OWNER, json!({"kind": "anthropic", "key": BAD})).await;
    assert_eq!(s, 400, "{v}");
    assert_eq!(v["error"]["message"], "Anthropic refused the key (HTTP 401): invalid x-api-key");
    let (s, v) = env.post("/ai/v1/upstreams", OWNER, json!({"kind": "anthropic", "key": ANTHROPIC_GOOD})).await;
    assert_eq!(s, 201, "{v}");
    assert_eq!(
        v["available"],
        json!([{"name": "claude-test", "vision": true, "chosen": false, "retired": false, "newModel": false}])
    );
    assert_eq!(env.choose("anthropic", &["claude-test"]).await.0, 200);
    let (_, list) = env.get("/v1/models", OWNER).await;
    let m = list["data"].as_array().unwrap().iter().find(|m| m["id"] == "anthropic/claude-test").unwrap().clone();
    assert_eq!((m["upstream"].as_str(), m["capabilities"].clone()), (Some("Anthropic"), json!(["vision", "tools"])));

    let mut req = chat("anthropic/claude-test", true);
    req["stream_options"] = json!({"include_usage": true});
    req["messages"] = json!([{"role": "system", "content": "Answer in French."}, {"role": "user", "content": [
        {"type": "text", "text": "Say hello"},
        {"type": "image_url", "image_url": {"url": "data:image/png;base64,iVBORw0KGgo="}}]}]);
    let r =
        env.client.post(format!("{}/v1/chat/completions", env.api)).bearer_auth(OWNER).json(&req).send().await.unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(r.headers()["content-type"], "text/event-stream");
    let text = r.text().await.unwrap();
    let events: Vec<&str> = text.split("\n\n").filter(|e| !e.is_empty()).collect();
    let content: String = events
        .iter()
        .filter_map(|e| serde_json::from_str::<Value>(e.strip_prefix("data: ").unwrap()).ok())
        .filter_map(|v| v["choices"][0]["delta"]["content"].as_str().map(str::to_string))
        .collect();
    assert_eq!(content, "Bonjour");
    assert!(text.contains("\"finish_reason\":\"stop\""), "{text}");
    assert!(text.contains("\"completion_tokens\":2"), "{text}");
    assert_eq!(events.last(), Some(&"data: [DONE]"));

    let sent = env.company.requests("/anthropic/v1/messages").pop().unwrap();
    assert_eq!(sent.header("x-api-key"), Some(ANTHROPIC_GOOD));
    assert_eq!(sent.header("anthropic-version"), Some("2026-10-21"));
    assert_eq!(sent.header("authorization"), None);
    let body: Value = serde_json::from_slice(&sent.body).unwrap();
    assert_eq!(body["model"], "claude-test");
    assert_eq!(body["system"], "Answer in French.");
    assert_eq!(body["max_tokens"], 64000, "the model's own limit, from its list");
    assert_eq!(body["messages"][0]["content"][1]["source"]["media_type"], "image/png");

    let (s, v) = env.post("/v1/chat/completions", OWNER, chat("anthropic/claude-test", false)).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["object"], "chat.completion");
    assert_eq!(v["choices"][0]["message"]["content"], "Bonjour");
    // A tool call comes back in OpenAI's shape, and goes back with its
    // result: the reply as Anthropic sent it, thinking and signature included.
    let defs = json!([{"type": "function", "function": {"name": "read_page", "description": "Read a page.",
        "parameters": {"type": "object", "properties": {"url": {"type": "string"}}, "required": ["url"]}}}]);
    let mut first = chat("anthropic/claude-test", false);
    first["tools"] = defs.clone();
    let (s, v) = env.post("/v1/chat/completions", OWNER, first.clone()).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["choices"][0]["finish_reason"], "tool_calls");
    let calls = v["choices"][0]["message"]["tool_calls"].clone();
    assert_eq!(
        calls,
        json!([{"id": "toolu_t1", "type": "function", "function": {"name": "read_page", "arguments": "{\"url\":\"https://example.com/\"}"}}])
    );
    let body: Value =
        serde_json::from_slice(&env.company.requests("/anthropic/v1/messages").pop().unwrap().body).unwrap();
    assert_eq!(
        body["tools"],
        json!([{"name": "read_page", "description": "Read a page.",
        "input_schema": {"type": "object", "properties": {"url": {"type": "string"}}, "required": ["url"]}}])
    );
    let mut next = first.clone();
    let mut msgs = first["messages"].as_array().unwrap().clone();
    msgs.push(json!({"role": "assistant", "content": "", "tool_calls": calls}));
    msgs.push(json!({"role": "tool", "tool_call_id": "toolu_t1", "content": "Example Domain"}));
    next["messages"] = Value::Array(msgs);
    let (s, v) = env.post("/v1/chat/completions", OWNER, next).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["choices"][0]["message"]["content"], "Bonjour");
    let body: Value =
        serde_json::from_slice(&env.company.requests("/anthropic/v1/messages").pop().unwrap().body).unwrap();
    let sent = body["messages"].as_array().unwrap();
    assert_eq!(
        sent[sent.len() - 2]["content"],
        json!([
        {"type": "thinking", "thinking": "", "signature": "sig-test"},
        {"type": "tool_use", "id": "toolu_t1", "name": "read_page", "input": {"url": "https://example.com/"}}])
    );
    assert_eq!(
        sent[sent.len() - 1],
        json!({"role": "user", "content": [
        {"type": "tool_result", "tool_use_id": "toolu_t1", "content": "Example Domain"}]})
    );

    // The older functions are still refused before anything is sent.
    let mut old = chat("anthropic/claude-test", false);
    old["functions"] = json!([{"name": "f"}]);
    let before = env.company.requests("/anthropic/v1/messages").len();
    let (s, _) = env.post("/v1/chat/completions", OWNER, old).await;
    assert_eq!(s, 400);
    assert_eq!(env.company.requests("/anthropic/v1/messages").len(), before, "refused before anything is sent");
    assert_logs_hold_no_key();
    env.stop().await;
}

#[tokio::test]
async fn openai_shaped_companies_get_tools_as_sent_and_their_tool_calls_come_back_unchanged() {
    let env = setup("openai-tools").await;
    env.company.list(&["model-a", "tooly"]);
    assert_eq!(env.add_acme(GOOD).await.0, 201);
    assert_eq!(env.choose("acme", &["model-a", "tooly"]).await.0, 200);
    let (_, list) = env.get("/v1/models", OWNER).await;
    let a = list["data"].as_array().unwrap().iter().find(|m| m["id"] == "acme/model-a").unwrap().clone();
    assert_eq!(a["capabilities"], json!([]), "another OpenAI-compatible API isn't marked as calling tools");
    let mut req = chat("acme/model-a", false);
    req["tools"] = json!([{"type": "function", "function": {"name": "read_page", "parameters": {"type": "object"}}}]);
    req["tool_choice"] = json!("auto");
    req["messages"] = json!([
        {"role": "user", "content": "Read it."},
        {"role": "assistant", "content": null, "tool_calls": [{"id": "call_1", "type": "function", "function": {"name": "read_page", "arguments": "{}"}}]},
        {"role": "tool", "tool_call_id": "call_1", "content": "Example Domain"},
    ]);
    let (s, v) = env.post("/v1/chat/completions", OWNER, req.clone()).await;
    assert_eq!(s, 200, "{v}");
    let body: Value =
        serde_json::from_slice(&env.company.requests("/v1/chat/completions").pop().unwrap().body).unwrap();
    for field in ["tools", "tool_choice", "messages"] {
        assert_eq!(body[field], req[field], "{field} goes as sent");
    }
    let mut stream = chat("acme/tooly", true);
    stream["tools"] = req["tools"].clone();
    let r = env
        .client
        .post(format!("{}/v1/chat/completions", env.api))
        .bearer_auth(OWNER)
        .json(&stream)
        .send()
        .await
        .unwrap();
    assert_eq!(r.text().await.unwrap(), OPENAI_TOOL_STREAM, "the company's tool calls stream back as they came");
    env.stop().await;
}

#[tokio::test]
async fn app_keys_use_only_the_closed_models_they_name() {
    let env = setup("keys").await;
    assert_eq!(env.add_acme(GOOD).await.0, 201);
    assert_eq!(env.choose("acme", &["model-a", "model-b"]).await.0, 200);
    let only_a = env.app_key(Some(vec!["acme/model-a"]));
    assert_eq!(env.model_ids(&only_a).await, ["acme/model-a"]);
    let (s, _) = env.post("/v1/chat/completions", &only_a, chat("acme/model-a", false)).await;
    assert_eq!(s, 200);
    let (s, v) = env.post("/v1/chat/completions", &only_a, chat("acme/model-b", false)).await;
    assert_eq!((s, v["error"]["code"].as_str()), (403, Some("scope_denied")));
    let (s, _) = env.get("/v1/models/acme/model-b", &only_a).await;
    assert_eq!(s, 404);
    let local_only = env.app_key(Some(vec!["qwen3-4b"]));
    assert!(env.model_ids(&local_only).await.is_empty());
    let (s, _) = env.post("/v1/chat/completions", &local_only, chat("acme/model-a", false)).await;
    assert_eq!(s, 403);
    // A key with no list takes every model, these too.
    let every = env.app_key(None);
    assert_eq!(env.model_ids(&every).await, ["acme/model-a", "acme/model-b"]);
    assert_logs_hold_no_key();
    env.stop().await;
}

#[tokio::test]
async fn a_removed_companys_models_disappear_with_its_key() {
    let env = setup("remove").await;
    assert_eq!(env.add_acme(GOOD).await.0, 201);
    assert_eq!(env.choose("acme", &["model-a"]).await.0, 200);
    assert_eq!(env.model_ids(OWNER).await, ["acme/model-a"]);
    let (s, _) = env.call(reqwest::Method::DELETE, "/ai/v1/upstreams/acme", OWNER, None).await;
    assert_eq!(s, 200);
    assert!(env.model_ids(OWNER).await.is_empty());
    let (s, v) = env.post("/v1/chat/completions", OWNER, chat("acme/model-a", false)).await;
    assert_eq!((s, v["error"]["code"].as_str()), (404, Some("model_not_found")));
    assert!(!env.dir.join("keys").join("upstream-acme.key").exists());
    assert_eq!(std::fs::read_to_string(env.dir.join("upstreams.json")).unwrap().trim(), "[]");
    let (s, _) = env.call(reqwest::Method::DELETE, "/ai/v1/upstreams/acme", OWNER, None).await;
    assert_eq!(s, 404);
    // Gone after a restart too.
    let (dir, store) = (env.dir.clone(), env.store.clone());
    env.running.stop().await;
    let env = start(&dir, fake_company().await, store).await;
    assert!(env.model_ids(OWNER).await.is_empty());
    env.stop().await;
}

#[tokio::test]
async fn a_company_that_fails_or_stalls_gives_a_clear_error() {
    let env = setup("fail").await;
    assert_eq!(env.add_acme(GOOD).await.0, 201);
    assert_eq!(env.choose("acme", &["slow", "broken", "revoked"]).await.0, 200);

    let (s, v) = env.post("/v1/chat/completions", OWNER, chat("acme/broken", false)).await;
    assert_eq!((s, v["error"]["code"].as_str()), (502, Some("upstream_failed")), "{v}");
    assert_eq!(v["error"]["message"], "Acme answered HTTP 500: the server failed while it held [key]");

    let started = Instant::now();
    let (s, v) = env.post("/v1/chat/completions", OWNER, chat("acme/slow", true)).await;
    assert_eq!((s, v["error"]["code"].as_str()), (504, Some("upstream_timeout")), "{v}");
    assert!(v["error"]["message"].as_str().unwrap().starts_with("Acme did not answer within 1 s"), "{v}");
    assert!(started.elapsed() < Duration::from_secs(5));

    let (s, v) = env.post("/v1/chat/completions", OWNER, chat("acme/revoked", false)).await;
    assert_eq!((s, v["error"]["code"].as_str()), (502, Some("upstream_key_refused")), "{v}");
    let m = v["error"]["message"].as_str().unwrap();
    assert!(
        m.starts_with("Acme refused the key (HTTP 401)") && m.ends_with("remove Acme and add it with a new key"),
        "{m}"
    );

    // A company nobody answers for, and one whose list never comes. Windows
    // takes about 2 s to give up on a closed port, so the check gets 4.
    env.state.upstreams.set_timeouts(Timeouts { check: Duration::from_secs(4), answer: Duration::from_secs(1) });
    let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let gone = format!("http://{}/v1", closed.local_addr().unwrap());
    drop(closed);
    let body = json!({"kind": "openai-compatible", "name": "Gone", "baseUrl": gone, "key": GOOD});
    let (s, v) = env.post("/ai/v1/upstreams", OWNER, body).await;
    assert_eq!((s, v["error"]["code"].as_str()), (502, Some("upstream_failed")), "{v}");
    assert!(v["error"]["message"].as_str().unwrap().starts_with("cannot reach Gone at http://127.0.0.1:"), "{v}");
    let body = json!({"kind": "openai-compatible", "name": "Stalls", "baseUrl": format!("{}/v1", env.company.base),
        "key": "sk-test-stalls-on-its-list-000000"});
    let started = Instant::now();
    let (s, v) = env.post("/ai/v1/upstreams", OWNER, body).await;
    assert_eq!((s, v["error"]["code"].as_str()), (504, Some("upstream_timeout")), "{v}");
    assert!(started.elapsed() < Duration::from_secs(8));
    let (_, list) = env.get("/ai/v1/upstreams", OWNER).await;
    assert_eq!(list["data"].as_array().unwrap().len(), 1, "neither was kept");
    assert_logs_hold_no_key();
    env.stop().await;
}

#[tokio::test]
async fn the_gateway_and_the_network_never_get_them() {
    let env = setup("gateway").await;
    assert_eq!(env.add_acme(GOOD).await.0, 201);
    assert_eq!(env.choose("acme", &["model-a"]).await.0, 200);
    // The network serves what the engines serve, and these are not among
    // them: ai_api::network::LocalEngines finds a model in the engines
    // alone, and the provider document lists the engines' models.
    assert!(env.state.engines.handles().is_empty());
    assert!(env.state.engines.find("acme/model-a").is_none());

    let gateway = serve_gateway(env.state.clone(), "127.0.0.1:0".parse().unwrap()).await.unwrap();
    let api_key = env.app_key(None);
    let url = format!("http://127.0.0.1:{}", gateway.port);
    let r = env.client.get(format!("{url}/v1/models")).bearer_auth(&api_key).send().await.unwrap();
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["data"], json!([]), "{v}");
    let r = env
        .client
        .post(format!("{url}/v1/chat/completions"))
        .bearer_auth(&api_key)
        .json(&chat("acme/model-a", false))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 404);
    let sent = env.company.requests("/v1/chat/completions");
    assert!(sent.is_empty(), "nothing went to the company from the gateway");
    gateway.stop().await;
    env.stop().await;
}

/// Waits up to `limit` for the fake to have had `n` requests for its model
/// list, and says how many it had.
async fn list_reads(company: &Company, n: usize, limit: Duration) -> usize {
    let started = Instant::now();
    loop {
        let got = company.requests("/v1/models").len();
        if got >= n || started.elapsed() > limit {
            return got;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn the_lists_are_read_after_the_start_and_daily_and_never_change_the_choice() {
    let env = setup("daily").await;
    assert_eq!(env.add_acme(GOOD).await.0, 201);
    assert_eq!(env.choose("acme", &["model-a", "model-b"]).await.0, 200);
    assert_eq!(env.company.requests("/v1/models").len(), 1, "the check when it was added");

    // A minute and a day, in milliseconds.
    let schedule =
        ReadSchedule { first: Duration::from_millis(150), every: Duration::from_millis(400), spread: Duration::ZERO };
    env.state.upstreams.set_schedule(schedule);
    let started = Instant::now();
    let reads = env.state.upstreams.spawn_reads();
    assert_eq!(list_reads(&env.company, 2, Duration::from_secs(5)).await, 2, "the read after the start");
    assert!(started.elapsed() >= Duration::from_millis(150), "not before the first wait");
    let read = env.company.requests("/v1/models").pop().unwrap();
    assert_eq!(read.header("authorization"), Some(format!("Bearer {GOOD}").as_str()));

    // The company adds a model and drops one the person chose.
    env.company.list(&["model-a", "model-c", "slow"]);
    let before_daily = Instant::now();
    assert_eq!(list_reads(&env.company, 3, Duration::from_secs(5)).await, 3, "the daily read");
    assert!(before_daily.elapsed() >= Duration::from_millis(300), "a day after the first read");
    // The fake counts the read when the request comes, before its answer
    // reaches the service, so the reads stop only once the list is kept.
    let started = Instant::now();
    let kept = || !env.state.upstreams.view("acme").unwrap().new_models.is_empty();
    while !kept() && started.elapsed() < Duration::from_secs(5) {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    reads.abort();

    let v = env.state.upstreams.view("acme").unwrap();
    assert_eq!(v.new_models, ["model-c"]);
    let retired: Vec<(&str, bool)> = v.models.iter().map(|m| (m.name.as_str(), m.retired)).collect();
    assert_eq!(retired, [("model-a", false), ("model-b", true)], "model-b stays chosen, marked");
    // Nothing joins Chat by itself, and a dropped model is marked there.
    let (_, list) = env.get("/v1/models", OWNER).await;
    let shown: Vec<(&str, bool)> = list["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| (m["id"].as_str().unwrap(), m["retired"].as_bool().unwrap()))
        .collect();
    assert_eq!(shown, [("acme/model-a", false), ("acme/model-b", true)]);
    let (_, page) = env.get("/ai/v1/upstreams", OWNER).await;
    assert_eq!(page["data"][0]["newModels"], json!(["model-c"]));

    // Opening Choose models marks what is new, then clears the notice.
    let (s, got) = env.get("/ai/v1/upstreams/acme/available", OWNER).await;
    assert_eq!(s, 200, "{got}");
    let marks: Vec<(&str, bool, bool, bool)> = got["available"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| {
            let flag = |f: &str| m[f].as_bool().unwrap();
            (m["name"].as_str().unwrap(), flag("chosen"), flag("newModel"), flag("retired"))
        })
        .collect();
    assert_eq!(
        marks,
        [
            ("model-a", true, false, false),
            ("model-c", false, true, false),
            ("slow", false, false, false),
            ("model-b", true, false, true),
        ]
    );
    assert!(env.state.upstreams.view("acme").unwrap().new_models.is_empty(), "the notice is cleared");

    // The marks outlast a restart.
    let Env { company, store, running, dir, .. } = env;
    running.stop().await;
    let env = start(&dir, company, store).await;
    let v = env.state.upstreams.view("acme").unwrap();
    assert!(v.new_models.is_empty());
    assert!(v.models.iter().any(|m| m.name == "model-b" && m.retired), "{v:?}");
    let (_, list) = env.get("/v1/models/acme/model-b", OWNER).await;
    assert_eq!(list["retired"], true);
    // A dropped model can stay chosen, and leaves when it is unticked.
    assert_eq!(env.choose("acme", &["model-a", "model-b"]).await.0, 200);
    assert_eq!(env.choose("acme", &["model-a"]).await.0, 200);
    assert_eq!(env.model_ids(OWNER).await, ["acme/model-a"]);
    let (s, _) = env.choose("acme", &["model-b"]).await;
    assert_eq!(s, 400, "once unticked, a model the list lacks can't come back");
    assert_logs_hold_no_key();
    env.stop().await;
}

#[tokio::test]
async fn a_daily_read_that_is_refused_or_cut_off() {
    let env = setup("daily-fail").await;
    assert_eq!(env.add_acme(GOOD).await.0, 201);
    assert_eq!(env.choose("acme", &["model-a"]).await.0, 200);

    // A key revoked at the company shows in the key's state, quietly.
    env.company.answer(ListMode::Refuse);
    env.state.upstreams.read_all().await;
    let v = env.state.upstreams.view("acme").unwrap();
    assert_eq!(v.key, "refused");
    let detail = v.key_detail.clone().unwrap();
    assert!(detail.starts_with("Acme refused the key (HTTP 401)"), "{detail}");
    assert_no_key("the key's state", &detail);
    assert_eq!(env.model_ids(OWNER).await, ["acme/model-a"], "the choice stays");
    env.company.answer(ListMode::Answer);
    env.state.upstreams.read_all().await;
    assert_eq!(env.state.upstreams.view("acme").unwrap().key, "accepted");

    // A lost connection changes nothing, in memory or on disk.
    let file = env.dir.join("upstreams.json");
    let (on_disk, before) = (std::fs::read(&file).unwrap(), format!("{:?}", env.state.upstreams.view("acme")));
    env.company.answer(ListMode::Drop);
    let calls = env.company.requests("/v1/models").len();
    env.state.upstreams.read_all().await;
    assert_eq!(env.company.requests("/v1/models").len(), calls + 1, "it was tried");
    assert_eq!(format!("{:?}", env.state.upstreams.view("acme")), before);
    assert_eq!(std::fs::read(&file).unwrap(), on_disk);
    assert!(
        LOGS.lock().unwrap().iter().any(|l| l.contains("Acme's model list didn't come")),
        "the log says the read will be tried again"
    );
    assert_logs_hold_no_key();
    env.stop().await;
}
