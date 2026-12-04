//! Sessions through this computer's own API: internet access off until a
//! session's list names a host, lists and credential routes changed while
//! it runs, time limits, the images, and app keys that reach only the
//! sessions they started. Against a sandbox backend that records its calls
//! and the real internet access proxy on loopback.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use ai_api::offers::{EgressOffer, HostBackend, HostOffer};
use ai_api::{serve_local, ApiState, Mode, Offers, Running};
use ai_egress::{Egress, EgressConfig, ProviderPolicy};
use ai_engines::{Engines, SupervisorOptions};
use ai_host::{
    Backend, BoxFuture, Checkpoint, ExecOutput, ExecRequest, GuestStatus, HostError, Limits, SessionId, SessionNet,
    SessionRange, SessionSpec,
};
use ai_store::{NewKey, Store};
use ai_types::{Offer, OfferState};
use serde_json::{json, Value};
use tokio::net::TcpListener;

const OWNER: &str = "owner-token-for-local-session-tests";

#[derive(Default)]
struct FakeBackend {
    calls: Mutex<Vec<String>>,
}

impl FakeBackend {
    fn call(&self, what: String) {
        self.calls.lock().unwrap().push(what);
    }
}

impl Backend for FakeBackend {
    fn name(&self) -> &'static str {
        "gvisor"
    }
    fn create<'a>(
        &'a self,
        spec: &'a SessionSpec,
        _: &'a SessionNet,
        _: Option<&'a Path>,
    ) -> BoxFuture<'a, Result<(), HostError>> {
        Box::pin(async move {
            self.call(format!("create {}", spec.id));
            Ok(())
        })
    }
    fn start<'a>(&'a self, id: &'a SessionId) -> BoxFuture<'a, Result<(), HostError>> {
        Box::pin(async move {
            self.call(format!("start {id}"));
            Ok(())
        })
    }
    fn exec<'a>(&'a self, id: &'a SessionId, req: &'a ExecRequest) -> BoxFuture<'a, Result<ExecOutput, HostError>> {
        Box::pin(async move {
            self.call(format!("exec {id} {}", req.argv.join(" ")));
            Ok(ExecOutput { code: Some(0), stdout: b"ok".to_vec(), stderr: Vec::new() })
        })
    }
    fn checkpoint<'a>(&'a self, id: &'a SessionId, dir: &'a Path) -> BoxFuture<'a, Result<Checkpoint, HostError>> {
        Box::pin(async move {
            self.call(format!("checkpoint {id}"));
            let sha256 = "cd".repeat(32);
            let path = dir.join(format!("{sha256}.tar"));
            std::fs::create_dir_all(dir)?;
            std::fs::write(&path, [0u8; 10_240])?;
            Ok(Checkpoint { path, sha256, bytes: 10_240 })
        })
    }
    fn status<'a>(&'a self, _: &'a SessionId) -> BoxFuture<'a, Result<GuestStatus, HostError>> {
        Box::pin(async { Ok(GuestStatus::Running) })
    }
    fn stop<'a>(&'a self, id: &'a SessionId) -> BoxFuture<'a, Result<(), HostError>> {
        Box::pin(async move {
            self.call(format!("stop {id}"));
            Ok(())
        })
    }
    fn destroy<'a>(&'a self, id: &'a SessionId) -> BoxFuture<'a, Result<(), HostError>> {
        Box::pin(async move {
            self.call(format!("destroy {id}"));
            Ok(())
        })
    }
}

struct Env {
    api: String,
    client: reqwest::Client,
    store: Arc<Store>,
    offers: Arc<Offers>,
    egress: Arc<EgressOffer>,
    _running: Running,
    dir: PathBuf,
}

fn temp_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ai-api-local-sessions-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A VM offer on the fake backend, with an image folder `rootfs`, and the
/// internet access proxy on loopback.
async fn setup(tag: &str) -> Env {
    let dir = temp_dir(tag);
    std::fs::create_dir_all(dir.join("images/rootfs/bin")).unwrap();
    std::fs::write(dir.join("images/rootfs/bin/sh"), "#!").unwrap();
    let mut config = EgressConfig::new(dir.join("egress"));
    config.provider = ProviderPolicy { refuse_non_public: false, ..ProviderPolicy::default() };
    config.routes_file = Some(dir.join("secrets/egress-routes.json"));
    let egress = Egress::new(config).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let listen = listener.local_addr().unwrap();
    let e = egress.clone();
    tokio::spawn(async move { e.serve(listener).await });
    let egress = Arc::new(EgressOffer { egress, listen, sessions_listen: None });
    let SocketAddr::V4(proxy) = listen else { panic!("an IPv4 proxy") };
    let max = Limits { cpu_millis: 2000, memory_bytes: 1 << 30, disk_bytes: 1 << 30, pids: 512 };
    let mut backends = BTreeMap::new();
    backends.insert(
        Offer::Vm,
        HostBackend {
            backend: Arc::new(FakeBackend::default()),
            max,
            images: dir.join("images"),
            max_sessions: 4,
            helper: None,
        },
    );
    let host = Arc::new(HostOffer::new(backends, dir.join("checkpoints"), SessionRange::DEFAULT, proxy));
    let offers = Offers::new();
    offers.set_state(Offer::Vm, OfferState::Running { detail: None });
    offers.set_host(Some(host));
    offers.set_egress(Some(egress.clone()));
    let engines = Engines::new(SupervisorOptions::default()).unwrap();
    let store = Arc::new(Store::open_in_memory().unwrap());
    let state = ApiState::with_offers(engines, store.clone(), OWNER.into(), Mode::Local, offers.clone(), None).unwrap();
    let running = serve_local(state, 0).await.unwrap();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    Env { api: format!("http://127.0.0.1:{}", running.port), client, store, offers, egress, _running: running, dir }
}

impl Env {
    async fn call(&self, method: &str, path: &str, token: &str, body: Option<Value>) -> (u16, Value) {
        let url = format!("{}{path}", self.api);
        let req = match method {
            "GET" => self.client.get(url),
            "DELETE" => self.client.delete(url),
            _ => self.client.post(url),
        };
        let req = req.bearer_auth(token);
        let req = match body {
            Some(b) => req.json(&b),
            None => req,
        };
        let r = req.send().await.unwrap();
        (r.status().as_u16(), r.json().await.unwrap_or(Value::Null))
    }

    async fn owner(&self, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        self.call(method, path, OWNER, body).await
    }

    fn key(&self, name: &str, sessions: bool) -> String {
        let now = ai_store::now_unix();
        let new =
            NewKey { name: name.into(), models: None, origins: vec![], expires_at: now + 3600, sessions, mcp: false };
        self.store.create_key(new, now).unwrap().key
    }
}

fn create(id: &str) -> Value {
    json!({
        "id": id,
        "image": {"digest": format!("sha256:{}", "0".repeat(64)), "path": "rootfs"},
        "process": {"argv": ["sleep", "infinity"]},
    })
}

#[tokio::test]
async fn a_session_here_reaches_no_host_until_its_list_names_one() {
    let env = setup("deny").await;
    let (status, v) = env.owner("POST", "/ai/v1/vm/sessions", Some(create("s1"))).await;
    assert_eq!(status, 201, "{v}");
    assert_eq!(v["policy"]["allow"], json!([]), "internet access starts off");
    assert_eq!(v["egressRecorded"], true, "the proxy knows it, to refuse and record");
    // `null` asks for the same: no hosts.
    let mut body = create("s2");
    body["policy"] = json!({"allow": null});
    let (_, v) = env.owner("POST", "/ai/v1/vm/sessions", Some(body)).await;
    assert_eq!(v["policy"]["allow"], json!([]));

    let (status, v) = env
        .owner("POST", "/ai/v1/vm/sessions/s1/internet", Some(json!({"allow": ["example.com", "*.example.org"]})))
        .await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(v["policy"]["allow"], json!(["example.com", "*.example.org"]));
    let (status, v) =
        env.owner("POST", "/ai/v1/vm/sessions/s1/internet", Some(json!({"deny": ["bad.example.com"]}))).await;
    assert_eq!((status, &v["policy"]["deny"]), (200, &json!(["bad.example.com"])), "{v}");
    assert_eq!(v["policy"]["allow"], json!(["example.com", "*.example.org"]), "what isn't named stays");
    let (status, _) = env.owner("POST", "/ai/v1/vm/sessions/s1/internet", Some(json!({"allow": ["*.*"]}))).await;
    assert_eq!(status, 400);
    let (status, _) = env.owner("POST", "/ai/v1/vm/sessions/s1/internet", Some(json!({"open": true}))).await;
    assert_eq!(status, 400);
    let (status, _) = env.owner("POST", "/ai/v1/vm/sessions/none/internet", Some(json!({"allow": []}))).await;
    assert_eq!(status, 404);
    let _ = std::fs::remove_dir_all(&env.dir);
}

#[tokio::test]
async fn a_session_started_without_internet_access_gets_it_when_its_list_changes() {
    let env = setup("later").await;
    env.offers.set_egress(None);
    let (status, v) = env.owner("POST", "/ai/v1/vm/sessions", Some(create("late"))).await;
    assert_eq!((status, &v["egressRecorded"]), (201, &json!(false)), "{v}");
    env.offers.set_egress(Some(env.egress.clone()));
    let (status, v) =
        env.owner("POST", "/ai/v1/vm/sessions/late/internet", Some(json!({"allow": ["example.com"]}))).await;
    assert_eq!((status, &v["egressRecorded"]), (200, &json!(true)), "{v}");
    let (status, v) = env.owner("GET", "/ai/v1/egress/sessions/late", None).await;
    assert_eq!((status, v["active"].as_bool()), (200, Some(true)), "{v}");

    // When the proxy starts again, the service hands it every session.
    let (_, v) = env.owner("POST", "/ai/v1/vm/sessions", Some(create("early"))).await;
    assert_eq!(v["egressRecorded"], true);
    assert!(env.egress.egress.unregister_all() >= 2);
    env.offers.host().unwrap().register_all(&env.egress).await;
    let (status, v) = env.owner("GET", "/ai/v1/egress/sessions/early", None).await;
    assert_eq!((status, v["active"].as_bool()), (200, Some(true)), "{v}");
    let _ = std::fs::remove_dir_all(&env.dir);
}

#[tokio::test]
async fn credential_routes_are_the_owners_to_give() {
    let env = setup("routes").await;
    let route = json!({"name": "code-host", "base": "https://api.example.com/v1", "inject": {"type": "bearer"}, "secret": "t0ken"});
    let (status, v) = env.owner("POST", "/ai/v1/egress/routes", Some(route)).await;
    assert_eq!(status, 201, "{v}");
    let mut body = create("r1");
    body["routes"] = json!(["code-host"]);
    let (status, v) = env.owner("POST", "/ai/v1/vm/sessions", Some(body.clone())).await;
    assert_eq!((status, &v["routes"]), (201, &json!(["code-host"])), "{v}");
    body["id"] = json!("r2");
    body["routes"] = json!(["missing"]);
    let (status, v) = env.owner("POST", "/ai/v1/vm/sessions", Some(body)).await;
    assert_eq!(status, 400, "{v}");
    assert!(v["error"]["message"].as_str().unwrap().contains("no credential route named missing"), "{v}");

    let (status, v) = env.owner("POST", "/ai/v1/vm/sessions/r1/internet", Some(json!({"routes": []}))).await;
    assert_eq!((status, &v["routes"]), (200, &json!([])), "{v}");
    let (status, v) = env.owner("POST", "/ai/v1/vm/sessions/r1/internet", Some(json!({"routes": ["code-host"]}))).await;
    assert_eq!((status, &v["routes"]), (200, &json!(["code-host"])), "{v}");
    // A route removed leaves the session's list at once.
    let (status, _) = env.owner("DELETE", "/ai/v1/egress/routes/code-host", None).await;
    assert_eq!(status, 200);
    let (status, v) = env.owner("POST", "/ai/v1/vm/sessions/r1/internet", Some(json!({}))).await;
    assert_eq!((status, &v["routes"]), (200, &json!([])), "{v}");
    let _ = std::fs::remove_dir_all(&env.dir);
}

#[tokio::test]
async fn an_app_key_reaches_only_the_sessions_it_started() {
    let env = setup("keys").await;
    let a = env.key("agent a", true);
    let b = env.key("agent b", true);
    let chat = env.key("chat app", false);
    let (status, v) = env.call("GET", "/ai/v1/vm/sessions", &chat, None).await;
    assert_eq!(status, 403, "{v}");
    assert!(v["error"]["message"].as_str().unwrap().contains("may not use sessions"), "{v}");

    let (status, v) = env.call("POST", "/ai/v1/vm/sessions", &a, Some(create("mine"))).await;
    assert_eq!(status, 201, "{v}");
    assert!(v["appKey"].as_i64().is_some());
    let (_, owners) = env.owner("POST", "/ai/v1/vm/sessions", Some(create("owners"))).await;
    assert!(owners["appKey"].is_null());

    let ids = |v: &Value| -> Vec<String> {
        v["data"].as_array().unwrap().iter().map(|s| s["id"].as_str().unwrap().to_string()).collect()
    };
    let (_, v) = env.call("GET", "/ai/v1/vm/sessions", &a, None).await;
    assert_eq!(ids(&v), ["mine"]);
    let (_, v) = env.call("GET", "/ai/v1/vm/sessions", &b, None).await;
    assert!(ids(&v).is_empty());
    let (_, v) = env.owner("GET", "/ai/v1/vm/sessions", None).await;
    assert_eq!(ids(&v).len(), 2, "the owner sees every session");

    for (method, path, body) in [
        ("GET", "/ai/v1/vm/sessions/mine", None),
        ("POST", "/ai/v1/vm/sessions/mine/exec", Some(json!({"argv": ["id"]}))),
        ("POST", "/ai/v1/vm/sessions/mine/stop", Some(json!({}))),
        ("POST", "/ai/v1/vm/sessions/owners/exec", Some(json!({"argv": ["id"]}))),
        ("GET", "/ai/v1/egress/sessions/mine", None),
    ] {
        let (status, v) = env.call(method, path, &b, body).await;
        assert_eq!(status, 404, "{method} {path}: another key's session is not there: {v}");
    }
    let (status, v) = env.call("POST", "/ai/v1/vm/sessions/mine/exec", &a, Some(json!({"argv": ["id"]}))).await;
    assert_eq!((status, &v["stdout"]), (200, &json!("ok")), "{v}");
    let (status, _) = env.call("GET", "/ai/v1/egress/sessions/mine", &a, None).await;
    assert_eq!(status, 200);
    let (status, v) =
        env.call("POST", "/ai/v1/vm/sessions/mine/internet", &a, Some(json!({"allow": ["example.com"]}))).await;
    assert_eq!(status, 200, "{v}");
    let (status, _) = env.call("POST", "/ai/v1/vm/sessions/mine/internet", &a, Some(json!({"routes": []}))).await;
    assert_eq!(status, 400, "routes are the owner's");
    let mut body = create("with-route");
    body["routes"] = json!(["any"]);
    let (status, _) = env.call("POST", "/ai/v1/vm/sessions", &a, Some(body)).await;
    assert_eq!(status, 400, "routes are the owner's");
    for (method, path) in [("GET", "/ai/v1/offers"), ("GET", "/ai/v1/keys"), ("GET", "/ai/v1/egress/routes")] {
        let (status, _) = env.call(method, path, &a, None).await;
        assert_eq!(status, 403, "{method} {path} is the owner's");
    }

    let (status, v) = env.call("POST", "/ai/v1/vm/sessions/mine/suspend", &a, Some(json!({}))).await;
    assert_eq!(status, 200, "{v}");
    let (_, v) = env.call("GET", "/ai/v1/vm/suspended", &b, None).await;
    assert!(ids(&v).is_empty());
    let (_, v) = env.call("GET", "/ai/v1/vm/suspended", &a, None).await;
    assert_eq!(ids(&v), ["mine"]);
    let (status, _) = env.call("DELETE", "/ai/v1/vm/suspended/mine", &b, None).await;
    assert_eq!(status, 404);
    // Another key can't resume it under its ID.
    let mut resume = create("mine");
    resume["restoreFrom"] = json!({"sha256": "cd".repeat(32)});
    let (status, v) = env.call("POST", "/ai/v1/vm/sessions", &b, Some(resume.clone())).await;
    assert_eq!(status, 400, "{v}");
    assert!(v["error"]["message"].as_str().unwrap().contains("taken"), "{v}");
    let (status, v) = env.call("POST", "/ai/v1/vm/sessions", &a, Some(resume)).await;
    assert_eq!(status, 201, "{v}");
    let _ = std::fs::remove_dir_all(&env.dir);
}

#[tokio::test]
async fn a_session_is_suspended_when_its_time_limit_runs_out() {
    let env = setup("limit").await;
    for secs in [0, 59, 30 * 24 * 3600 + 1] {
        let mut body = create("bad");
        body["timeLimitSecs"] = json!(secs);
        let (status, v) = env.owner("POST", "/ai/v1/vm/sessions", Some(body)).await;
        assert_eq!(status, 400, "{secs}: {v}");
    }
    let mut body = create("timed");
    body["timeLimitSecs"] = json!(3600);
    let (status, v) = env.owner("POST", "/ai/v1/vm/sessions", Some(body)).await;
    assert_eq!(status, 201, "{v}");
    assert_eq!(v["timeLimitSecs"], 3600);
    let ends = v["endsMs"].as_u64().unwrap();
    let started = v["record"]["started_ms"].as_u64().unwrap();
    assert!((3_599_000..=3_601_000).contains(&(ends - started)), "{ends} - {started}");

    let id = SessionId::new("timed").unwrap();
    // A deadline that isn't the session's own, as after its ID was reused,
    // leaves it alone.
    assert!(!ai_api::offers::suspend_at_time_limit(&env.offers, &id, ends + 1, 3600).await);
    assert!(ai_api::offers::suspend_at_time_limit(&env.offers, &id, ends, 3600).await);
    let (_, v) = env.owner("GET", "/ai/v1/vm/suspended", None).await;
    let s = &v["data"][0];
    assert_eq!((s["id"].as_str(), s["reason"].as_str()), (Some("timed"), Some("its time limit of 1 hour ran out")));
    assert_eq!(s["timeLimitSecs"], 3600, "a resume starts it again");
    assert!(!ai_api::offers::suspend_at_time_limit(&env.offers, &id, ends, 3600).await, "once only");
    assert_eq!(ai_api::offers::time_words(90 * 60), "90 minutes");
    assert_eq!(ai_api::offers::time_words(60), "1 minute");
    assert_eq!(ai_api::offers::time_words(7200), "2 hours");
    let _ = std::fs::remove_dir_all(&env.dir);
}

#[tokio::test]
async fn the_images_are_listed_with_their_digests() {
    let env = setup("images").await;
    std::fs::write(env.dir.join("images/.hidden"), "x").unwrap();
    std::fs::write(env.dir.join("images/not-a-folder.ext4"), "x").unwrap();
    let a = env.key("agent", true);
    let (status, v) = env.call("GET", "/ai/v1/vm/images", &a, None).await;
    assert_eq!(status, 200, "{v}");
    let list = v["data"].as_array().unwrap();
    assert_eq!(list.len(), 1, "{v}");
    assert_eq!((list[0]["name"].as_str(), list[0]["kind"].as_str()), (Some("rootfs"), Some("folder")));
    assert!(list[0]["digest"].as_str().unwrap().starts_with("sha256:"));
    let _ = std::fs::remove_dir_all(&env.dir);
}

#[tokio::test]
async fn an_app_key_starts_only_from_checkpoints_its_own_sessions_wrote() {
    let env = setup("restore-keys").await;
    let a = env.key("agent a", true);
    let b = env.key("agent b", true);
    let (status, v) = env.call("POST", "/ai/v1/vm/sessions", &a, Some(create("a-1"))).await;
    assert_eq!(status, 201, "{v}");
    let (status, cp) = env.call("POST", "/ai/v1/vm/sessions/a-1/checkpoint", &a, None).await;
    assert_eq!(status, 200, "{cp}");
    let sha = cp["sha256"].as_str().unwrap().to_string();
    let from = |id: &str, extra: Value| {
        let mut body = create(id);
        body["restoreFrom"] = json!({"sha256": sha});
        if let (Some(r), Some(more)) = (body["restoreFrom"].as_object_mut(), extra.as_object()) {
            r.extend(more.clone());
        }
        body
    };

    // Another key that knows the digest finds no checkpoint, and none is
    // fetched for it with this computer's key, whatever CID it names.
    let cid = json!({"cid": "bafkreibm6jg3ux5qumhcn2b3flc3tyu6dmlb4xa7u5bf44yegnrjhc4yeq"});
    for extra in [json!({}), cid] {
        let (status, v) = env.call("POST", "/ai/v1/vm/sessions", &b, Some(from("b-1", extra))).await;
        assert_eq!(status, 400, "{v}");
        let message = v["error"]["message"].as_str().unwrap();
        assert!(message.contains(&format!("no checkpoint {sha} of yours")), "{v}");
    }

    // The key whose session wrote it starts from it, and so does the owner.
    let (status, v) = env.call("POST", "/ai/v1/vm/sessions", &a, Some(from("a-2", json!({})))).await;
    assert_eq!(status, 201, "{v}");
    assert_eq!(v["record"]["restored_from"]["sha256"], json!(sha));
    let (status, v) = env.owner("POST", "/ai/v1/vm/sessions", Some(from("o-1", json!({})))).await;
    assert_eq!(status, 201, "{v}");
    let (status, v) = env.call("POST", "/ai/v1/vm/sessions", &b, Some(create("b-2"))).await;
    assert_eq!(status, 201, "the refusals took nothing: {v}");
    let _ = std::fs::remove_dir_all(&env.dir);
}

#[tokio::test]
async fn a_session_that_takes_a_freed_id_starts_records_of_its_own() {
    let env = setup("reused-id").await;
    let a = env.key("agent a", true);
    let b = env.key("agent b", true);
    let mut body = create("net-1");
    body["policy"] = json!({"allow": ["example.com"]});
    let (status, v) = env.call("POST", "/ai/v1/vm/sessions", &a, Some(body.clone())).await;
    assert_eq!(status, 201, "{v}");
    let (status, ended) = env.call("POST", "/ai/v1/vm/sessions/net-1/stop", &a, Some(json!({}))).await;
    assert_eq!(status, 200, "{ended}");
    // A request of the first session's guest, written where the proxy kept
    // that run's records, as the proxy would have written it.
    let name = ended["egress_log"].as_str().unwrap_or("net-1");
    let file = env.dir.join("egress").join("sessions").join(format!("{name}.jsonl"));
    let log = ai_egress::records::SessionLog::open(&file).unwrap();
    let request = ai_egress::Record {
        session: name.to_string(),
        method: "GET".into(),
        host: "example.com".into(),
        port: 80,
        path: Some("/private/first-session".into()),
        status: 200,
        ..ai_egress::Record::default()
    };
    log.append(request).unwrap();
    drop(log);

    // Another key starts a session under the freed ID: it reads its own
    // run's records, and none of the first session's.
    let (status, v) = env.call("POST", "/ai/v1/vm/sessions", &b, Some(body)).await;
    assert_eq!(status, 201, "{v}");
    let (status, r) = env.call("GET", "/ai/v1/egress/sessions/net-1", &b, None).await;
    assert_eq!(status, 200, "{r}");
    assert_eq!((r["active"].as_bool(), &r["head"]["records"], &r["records"]), (Some(true), &json!(0), &json!([])));
    assert_ne!(v["record"]["egress_log"], ended["egress_log"]);
    // The first run's records stay, under their own name, for the owner.
    let (status, r) = env.owner("GET", &format!("/ai/v1/egress/sessions/{name}"), None).await;
    assert_eq!((status, &r["records"][0]["path"]), (200, &json!("/private/first-session")), "{r}");
    let (status, _) = env.call("GET", &format!("/ai/v1/egress/sessions/{name}"), &b, None).await;
    assert_eq!(status, 404, "an app key reads its sessions' records by their IDs only");
    let _ = std::fs::remove_dir_all(&env.dir);
}
