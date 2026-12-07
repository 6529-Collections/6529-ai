//! A chat request through the API to a provider on the network: the
//! requester's API on one computer, a provider on another whose engine is a
//! fake llama-server, both on localhost.

use std::convert::Infallible;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ai_api::network::LocalEngines;
use ai_api::{serve_local, ApiState, Mode, Running};
use ai_engines::{Engines, Secret, SupervisorOptions};
use ai_keys::serving::ServingKey;
use ai_net::doc::{model_id, ModelManifest};
use ai_net::signed::hex32;
use ai_net::{Keypair, Net, NetConfig, NetworkId, OfferedModel, Policy, ProviderSetup, Timing};
use ai_store::{NewKey, Store};
use ai_types::{Engine, Modality};
use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response};
use hyper_util::rt::TokioIo;
use serde_json::{json, Value};
use tokio::net::TcpListener;

const OWNER: &str = "owner-token-for-tests";
const ENGINE_KEY: &str = "engine-key-for-tests";

/// A llama-server that streams a reply with reasoning, and its usage.
async fn fake_llama() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else { return };
            tokio::spawn(async move {
                let svc = service_fn(|req: Request<Incoming>| async move {
                    let auth =
                        req.headers().get("authorization").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
                    let body = req.into_body().collect().await.unwrap().to_bytes();
                    let v: Value = serde_json::from_slice(&body).unwrap_or_default();
                    let ok = auth == format!("Bearer {ENGINE_KEY}") && v["stream"] == true && v["model"] == "qwen";
                    let text = if ok {
                        [
                            r#"data: {"choices":[{"delta":{"reasoning_content":"Thinking."}}]}"#,
                            r#"data: {"choices":[{"delta":{"content":"Hel"}}]}"#,
                            r#"data: {"choices":[{"delta":{"content":"lo"},"finish_reason":"stop"}]}"#,
                            r#"data: {"choices":[],"usage":{"prompt_tokens":7,"completion_tokens":3}}"#,
                            "data: [DONE]",
                        ]
                        .join("\n\n")
                            + "\n\n"
                    } else {
                        format!("data: {{\"error\":{{\"message\":\"unexpected request {v}\"}}}}\n\n")
                    };
                    Ok::<_, Infallible>(
                        Response::builder()
                            .header("content-type", "text/event-stream")
                            .body(Full::new(Bytes::from(text)))
                            .unwrap(),
                    )
                });
                let _ = http1::Builder::new().serve_connection(TokioIo::new(stream), svc).await;
            });
        }
    });
    base
}

fn config(providers: Vec<ai_net::Multiaddr>) -> NetConfig {
    NetConfig {
        network: NetworkId::new("6529-ai-api-test").unwrap(),
        listen: vec!["/ip4/127.0.0.1/tcp/0".parse().unwrap()],
        announce: vec![],
        providers: providers.into_iter().map(ai_net::ProviderEntry::at).collect(),
        peer_key: Keypair::generate_ed25519(),
        policy: Policy::default(),
        prove_account: true,
        timing: Timing {
            first_token_floor: Duration::from_secs(4),
            stall: Duration::from_secs(2),
            refresh: Duration::from_secs(2),
            ..Timing::default()
        },
        software: "6529-ai/test".into(),
        data_dir: None,
        dialing: ai_net::Dialing::DIRECT,
        onion_service: false,
        dial_private_addrs: true,
        post_quantum: true,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_chat_request_goes_to_a_provider_on_the_network() {
    // The provider: a chat model on a fake llama-server, offered on the
    // network.
    let base = fake_llama().await;
    let provider_engines = Engines::new(SupervisorOptions::default()).unwrap();
    let slot = provider_engines.add("qwen", Modality::Chat, Engine::LlamaCpp, vec![]).unwrap();
    slot.attach(base, Some(Secret::new(ENGINE_KEY)));
    let provider = Net::start(config(vec![])).await.unwrap();
    let key = Arc::new(ServingKey::from_secret([3; 32]));
    let grant =
        ai_net::grant::sign_for_tests(&[0x42; 32], &NetworkId::new("6529-ai-api-test").unwrap(), 1, &[key.public()])
            .unwrap();
    let id = model_id(&ModelManifest { id: "qwen".into(), engine: "llama-cpp".into(), files: vec![], upstream: None });
    provider.set_provider(Some(ProviderSetup {
        key,
        grant: grant.clone(),
        models: vec![OfferedModel {
            name: "qwen".into(),
            model_id: id,
            class: "float".into(),
            modality: "chat".into(),
            max_context: 0,
        }],
        upstreams: vec![],
        engine: Arc::new(LocalEngines::new(provider_engines).unwrap()),
    }));

    // The requester: an API with no engines of its own.
    let addr = format!("{}/p2p/{}", provider.listening()[0], provider.peer_id()).parse().unwrap();
    let requester = Arc::new(Net::start(config(vec![addr])).await.unwrap());
    let store = Arc::new(Store::open_in_memory().unwrap());
    let state =
        ApiState::new(Engines::new(SupervisorOptions::default()).unwrap(), store.clone(), OWNER.into(), Mode::Local)
            .unwrap();
    state.set_network(Some(requester.clone()));
    let running = serve_local(state.clone(), 0).await.unwrap();
    let api = format!("http://127.0.0.1:{}", running.port);
    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    let deadline = Instant::now() + Duration::from_secs(30);
    let model = loop {
        let v: Value =
            client.get(format!("{api}/v1/models")).bearer_auth(OWNER).send().await.unwrap().json().await.unwrap();
        if let Some(m) = v["data"].as_array().and_then(|d| d.first()).cloned() {
            break m;
        }
        assert!(Instant::now() < deadline, "the network's model never showed: {v}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    assert_eq!(model["owned_by"], "network");
    assert_eq!(model["providers"], 1);
    let full_id = model["id"].as_str().unwrap().to_string();
    assert!(full_id.starts_with("qwen@"), "{full_id}");

    // Streamed, by name.
    let body = json!({"model": "qwen", "messages": [{"role": "user", "content": "hi"}], "stream": true,
        "stream_options": {"include_usage": true}});
    let r = client.post(format!("{api}/v1/chat/completions")).bearer_auth(OWNER).json(&body).send().await.unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(r.headers()["content-type"], "text/event-stream");
    let text = r.text().await.unwrap();
    let events: Vec<Value> = text
        .split("\n\n")
        .filter_map(|e| e.strip_prefix("data: "))
        .filter(|d| *d != "[DONE]")
        .map(|d| serde_json::from_str(d).unwrap())
        .collect();
    let content: String = events.iter().filter_map(|e| e["choices"][0]["delta"]["content"].as_str()).collect();
    let reasoning: String =
        events.iter().filter_map(|e| e["choices"][0]["delta"]["reasoning_content"].as_str()).collect();
    assert_eq!((content.as_str(), reasoning.as_str()), ("Hello", "Thinking."), "{text}");
    assert!(text.ends_with("data: [DONE]\n\n"));
    let usage = events.iter().find(|e| e["usage"].is_object()).expect("a usage chunk");
    assert_eq!(usage["usage"]["completion_tokens"], 3);
    let x = events.iter().rev().find(|e| e["x6529"].is_object()).expect("the x6529 chunk");
    assert_eq!(x["x6529"]["tier"], "network");
    assert_eq!(x["x6529"]["provider"]["account"], grant.account);
    assert_eq!(x["x6529"]["receipts"].as_array().unwrap().len(), 1);
    // The typed receipt: its CE in base64, 435 bytes, and nothing charged.
    use base64::Engine as _;
    let typed = &x["x6529"]["receipt"];
    let ce = base64::engine::general_purpose::STANDARD.decode(typed["ce"].as_str().unwrap()).unwrap();
    assert_eq!(ce.len(), 435, "{typed}");
    assert_eq!((x["x6529"]["charge"].as_str(), x["x6529"]["cumulative"].as_str()), (Some("0"), Some("0")));
    let digest = typed["digest"].as_str().unwrap().to_string();

    // Whole, by ID.
    let body = json!({"model": full_id, "messages": [{"role": "user", "content": "hi"}]});
    let v: Value = client
        .post(format!("{api}/v1/chat/completions"))
        .bearer_auth(OWNER)
        .json(&body)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(v["object"], "chat.completion");
    assert_eq!(v["choices"][0]["message"]["content"], "Hello");
    assert_eq!(v["choices"][0]["message"]["reasoning_content"], "Thinking.");
    assert_eq!(v["choices"][0]["finish_reason"], "stop");
    assert_eq!(v["usage"]["total_tokens"], 10);
    assert!(v["x6529"]["receipt"]["digest"].is_string(), "{v}");

    // The receipts this computer keeps, and one by its digest.
    let list: Value = client
        .get(format!("{api}/ai/v1/network/receipts?limit=5"))
        .bearer_auth(OWNER)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let data = list["data"].as_array().unwrap();
    assert_eq!(data.len(), 2, "{list}");
    assert!(data.iter().all(|r| r["status"] == "held" && r["route"] == "chat/completions" && r["tokensOut"] == 3));
    let one: Value = client
        .get(format!("{api}/ai/v1/network/receipts/{digest}"))
        .bearer_auth(OWNER)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(one["status"], "held");
    assert_eq!(ai_keys::hex::decode(one["ce"].as_str().unwrap()).unwrap(), ce);
    let r = client.get(format!("{api}/ai/v1/network/receipts/0x{}", "00".repeat(32))).bearer_auth(OWNER).send().await;
    assert_eq!(r.unwrap().status(), 404);

    // An app key that doesn't list the model can't use it, or see it.
    let now = ai_store::now_unix();
    let key = store
        .create_key(
            NewKey {
                name: "app".into(),
                models: Some(vec!["other".into()]),
                origins: vec![],
                expires_at: now + 600,
                sessions: false,
                mcp: false,
            },
            now,
        )
        .unwrap()
        .key;
    let r = client.post(format!("{api}/v1/chat/completions")).bearer_auth(&key).json(&body).send().await.unwrap();
    assert_eq!(r.status(), 403);
    let v: Value = client.get(format!("{api}/v1/models")).bearer_auth(&key).send().await.unwrap().json().await.unwrap();
    assert_eq!(v["data"], json!([]));

    // The page's view of the network.
    let v: Value =
        client.get(format!("{api}/ai/v1/network")).bearer_auth(OWNER).send().await.unwrap().json().await.unwrap();
    assert_eq!(v["enabled"], true);
    assert_eq!(v["status"]["models"][0]["id"], full_id);
    assert_eq!(v["status"]["counts"]["sent"], 2);
    assert_eq!(v["status"]["receipts"]["held"], 2);
    assert_eq!(provider.status().counts.served, 2);
    assert_eq!(provider.status().receipts.signed, 2);

    running.stop().await;
    requester.stop().await;
    provider.stop().await;
}

#[tokio::test]
async fn without_a_network_the_page_hears_so() {
    let store = Arc::new(Store::open_in_memory().unwrap());
    let state =
        ApiState::new(Engines::new(SupervisorOptions::default()).unwrap(), store, OWNER.into(), Mode::Local).unwrap();
    let running = serve_local(state, 0).await.unwrap();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let v: Value = client
        .get(format!("http://127.0.0.1:{}/ai/v1/network", running.port))
        .bearer_auth(OWNER)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(v, json!({"enabled": false, "status": null, "choice": null}));
    running.stop().await;
}

/// A provider that offers the model `manifest` names, as `qwen`, on the
/// fake llama-server at `base`, signing with the serving key `secret`.
async fn offer_qwen(base: &str, secret: u8, manifest: &str) -> (Net, [u8; 32]) {
    let engines = Engines::new(SupervisorOptions::default()).unwrap();
    let slot = engines.add("qwen", Modality::Chat, Engine::LlamaCpp, vec![]).unwrap();
    slot.attach(base.to_string(), Some(Secret::new(ENGINE_KEY)));
    let provider = Net::start(config(vec![])).await.unwrap();
    let key = Arc::new(ServingKey::from_secret([secret; 32]));
    let net = NetworkId::new("6529-ai-api-test").unwrap();
    let grant = ai_net::grant::sign_for_tests(&[secret; 32], &net, 1, &[key.public()]).unwrap();
    let id =
        model_id(&ModelManifest { id: manifest.into(), engine: "llama-cpp".into(), files: vec![], upstream: None });
    provider.set_provider(Some(ProviderSetup {
        key,
        grant,
        models: vec![OfferedModel {
            name: "qwen".into(),
            model_id: id,
            class: "float".into(),
            modality: "chat".into(),
            max_context: 0,
        }],
        upstreams: vec![],
        engine: Arc::new(LocalEngines::new(engines).unwrap()),
    }));
    (provider, id)
}

/// A requester that lists `providers`, its API, and the API's key store,
/// once the owner's `/v1/models` lists `models` network models.
async fn requester_api(providers: &[&Net], models: usize) -> (Arc<Net>, Running, String, Arc<Store>) {
    let addrs =
        providers.iter().map(|p| format!("{}/p2p/{}", p.listening()[0], p.peer_id()).parse().unwrap()).collect();
    let requester = Arc::new(Net::start(config(addrs)).await.unwrap());
    let store = Arc::new(Store::open_in_memory().unwrap());
    let state =
        ApiState::new(Engines::new(SupervisorOptions::default()).unwrap(), store.clone(), OWNER.into(), Mode::Local)
            .unwrap();
    state.set_network(Some(requester.clone()));
    let running = serve_local(state, 0).await.unwrap();
    let api = format!("http://127.0.0.1:{}", running.port);
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let v: Value =
            client.get(format!("{api}/v1/models")).bearer_auth(OWNER).send().await.unwrap().json().await.unwrap();
        if v["data"].as_array().is_some_and(|d| d.len() >= models) {
            break;
        }
        assert!(Instant::now() < deadline, "the network's models never showed: {v}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    (requester, running, api, store)
}

fn app_key(store: &Store, models: &[&str]) -> String {
    let now = ai_store::now_unix();
    let models = Some(models.iter().map(|m| m.to_string()).collect());
    let new =
        NewKey { name: "app".into(), models, origins: vec![], expires_at: now + 600, sessions: false, mcp: false };
    store.create_key(new, now).unwrap().key
}

/// Two providers give two models the name `qwen`. An app key reaches a
/// network model only by an ID that names that model: a bare name in the
/// key names a model on this computer, and any provider can give a model
/// any name.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_app_key_reaches_a_network_model_by_its_id_alone() {
    let base = fake_llama().await;
    let (honest, honest_id) = offer_qwen(&base, 0x31, "qwen").await;
    let (other, other_id) = offer_qwen(&base, 0x32, "qwen-other").await;
    let (requester, running, api, store) = requester_api(&[&honest, &other], 2).await;
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let tagged = |id: &[u8; 32]| format!("qwen@{}", &hex32(id)[2..10]);
    let chat = |key: String, model: String| {
        let client = client.clone();
        let url = format!("{api}/v1/chat/completions");
        async move {
            let body = json!({"model": model, "messages": [{"role": "user", "content": "hi"}]});
            let r = client.post(url).bearer_auth(key).json(&body).send().await.unwrap();
            (r.status().as_u16(), r.json::<Value>().await.unwrap())
        }
    };
    let listed = |key: String| {
        let client = client.clone();
        let url = format!("{api}/v1/models");
        async move {
            let v: Value = client.get(url).bearer_auth(key).send().await.unwrap().json().await.unwrap();
            v["data"].as_array().unwrap().iter().map(|m| m["id"].as_str().unwrap().to_string()).collect::<Vec<_>>()
        }
    };

    let bare = app_key(&store, &["qwen"]);
    for model in ["qwen".to_string(), tagged(&honest_id), tagged(&other_id), hex32(&other_id)] {
        let (status, v) = chat(bare.clone(), model.clone()).await;
        assert_eq!((status, v["error"]["code"].as_str()), (403, Some("scope_denied")), "{model}: {v}");
    }
    assert!(listed(bare).await.is_empty());

    let by_tag = app_key(&store, &[&tagged(&honest_id)]);
    let (status, v) = chat(by_tag.clone(), tagged(&honest_id)).await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(v["choices"][0]["message"]["content"], "Hello");
    assert_eq!(v["x6529"]["modelId"], hex32(&honest_id));
    for model in [tagged(&other_id), hex32(&other_id)] {
        assert_eq!(chat(by_tag.clone(), model.clone()).await.0, 403, "{model}");
    }
    assert_eq!(listed(by_tag).await, [tagged(&honest_id)]);

    let whole = app_key(&store, &[&hex32(&other_id)]);
    let (status, v) = chat(whole.clone(), hex32(&other_id)).await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(v["x6529"]["modelId"], hex32(&other_id));
    assert_eq!(chat(whole.clone(), tagged(&honest_id)).await.0, 403);
    assert_eq!(listed(whole).await, [tagged(&other_id)]);

    running.stop().await;
    requester.stop().await;
    other.stop().await;
    honest.stop().await;
}

/// A provider signs its receipts over the wrong output. A streamed reply
/// reaches the caller as it came, and its last chunk says so; a whole
/// reply, which nothing of has reached the caller yet, is withheld.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_reply_whose_receipt_does_not_check_is_marked_or_withheld() {
    let base = fake_llama().await;
    let (provider, _) = offer_qwen(&base, 0x33, "qwen").await;
    provider.sign_wrong_receipts(true);
    let (requester, running, api, _) = requester_api(&[&provider], 1).await;
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let url = format!("{api}/v1/chat/completions");

    let body = json!({"model": "qwen", "messages": [{"role": "user", "content": "hi"}], "stream": true});
    let r = client.post(&url).bearer_auth(OWNER).json(&body).send().await.unwrap();
    assert_eq!(r.status(), 200);
    let text = r.text().await.unwrap();
    let events: Vec<Value> = text
        .split("\n\n")
        .filter_map(|e| e.strip_prefix("data: "))
        .filter(|d| *d != "[DONE]")
        .map(|d| serde_json::from_str(d).unwrap())
        .collect();
    let content: String = events.iter().filter_map(|e| e["choices"][0]["delta"]["content"].as_str()).collect();
    assert_eq!(content, "Hello", "{text}");
    let x = events.iter().rev().find(|e| e["x6529"].is_object()).expect("the x6529 chunk");
    assert!(x["x6529"]["unverified"].as_str().unwrap().contains("its receipt doesn't check"), "{x}");
    assert_eq!(x["x6529"]["receipts"], json!([]));

    let body = json!({"model": "qwen", "messages": [{"role": "user", "content": "hi"}]});
    let r = client.post(&url).bearer_auth(OWNER).json(&body).send().await.unwrap();
    assert_eq!(r.status(), 502);
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["error"]["code"], "provider_refused");
    assert!(v["error"]["message"].as_str().unwrap().contains("withheld"), "{v}");

    running.stop().await;
    requester.stop().await;
    provider.stop().await;
}

/// A llama-server that streams `word` as its whole reply.
async fn fake_saying(word: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else { return };
            tokio::spawn(async move {
                let svc = service_fn(move |req: Request<Incoming>| async move {
                    let body = req.into_body().collect().await.unwrap().to_bytes();
                    let v: Value = serde_json::from_slice(&body).unwrap_or_default();
                    let usage = json!({"prompt_tokens": 2, "completion_tokens": 1});
                    // The network asks to stream; this computer's own route
                    // passes the request on as the caller sent it.
                    let (kind, text) = if v["stream"] == true {
                        let chunk = json!({"choices": [{"delta": {"content": word}, "finish_reason": "stop"}]});
                        let last = json!({"choices": [], "usage": usage});
                        ("text/event-stream", format!("data: {chunk}\n\ndata: {last}\n\ndata: [DONE]\n\n"))
                    } else {
                        let msg = json!({"role": "assistant", "content": word});
                        let choice = json!({"index": 0, "message": msg, "finish_reason": "stop"});
                        let whole = json!({"object": "chat.completion", "choices": [choice], "usage": usage});
                        ("application/json", whole.to_string())
                    };
                    Ok::<_, Infallible>(
                        Response::builder().header("content-type", kind).body(Full::new(Bytes::from(text))).unwrap(),
                    )
                });
                let _ = http1::Builder::new().serve_connection(TokioIo::new(stream), svc).await;
            });
        }
    });
    base
}

/// `x6529.tier`: with a model both this computer and a provider serve,
/// `auto` and `local` take this computer's engine and `network` the
/// provider's; `devices` and other values are refused, and `network` for a
/// model no provider offers is a 404.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn x6529_tier_picks_this_computer_or_the_network() {
    let net_id = NetworkId::new("6529-ai-api-test").unwrap();
    let provider_engines = Engines::new(SupervisorOptions::default()).unwrap();
    let slot = provider_engines.add("qwen", Modality::Chat, Engine::LlamaCpp, vec![]).unwrap();
    slot.attach(fake_saying("remote").await, None);
    let provider = Net::start(config(vec![])).await.unwrap();
    let key = Arc::new(ServingKey::from_secret([4; 32]));
    let grant = ai_net::grant::sign_for_tests(&[0x43; 32], &net_id, 1, &[key.public()]).unwrap();
    let id = model_id(&ModelManifest { id: "qwen".into(), engine: "llama-cpp".into(), files: vec![], upstream: None });
    provider.set_provider(Some(ProviderSetup {
        key,
        grant,
        models: vec![OfferedModel {
            name: "qwen".into(),
            model_id: id,
            class: "float".into(),
            modality: "chat".into(),
            max_context: 0,
        }],
        upstreams: vec![],
        engine: Arc::new(LocalEngines::new(provider_engines).unwrap()),
    }));
    let addr = format!("{}/p2p/{}", provider.listening()[0], provider.peer_id()).parse().unwrap();
    let requester = Arc::new(Net::start(config(vec![addr])).await.unwrap());
    let local = Engines::new(SupervisorOptions::default()).unwrap();
    local.add("qwen", Modality::Chat, Engine::LlamaCpp, vec![]).unwrap().attach(fake_saying("here").await, None);
    let store = Arc::new(Store::open_in_memory().unwrap());
    let state = ApiState::new(local, store, OWNER.into(), Mode::Local).unwrap();
    state.set_network(Some(requester.clone()));
    let running = serve_local(state.clone(), 0).await.unwrap();
    let api = format!("http://127.0.0.1:{}", running.port);
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while requester.models().is_empty() {
        assert!(Instant::now() < deadline, "the provider's model never showed");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let ask = |tier: Value, model: &str| {
        let body = json!({"model": model, "messages": [{"role": "user", "content": "hi"}], "x6529": {"tier": tier}});
        let (client, api) = (client.clone(), api.clone());
        async move {
            let r =
                client.post(format!("{api}/v1/chat/completions")).bearer_auth(OWNER).json(&body).send().await.unwrap();
            (r.status().as_u16(), r.json::<Value>().await.unwrap())
        }
    };
    let cases =
        [(json!("auto"), "here"), (Value::Null, "here"), (json!("local"), "here"), (json!("network"), "remote")];
    for (tier, want) in cases {
        let (status, v) = ask(tier.clone(), "qwen").await;
        assert_eq!(status, 200, "{tier}: {v}");
        assert_eq!(v["choices"][0]["message"]["content"], want, "{tier}: {v}");
    }
    let (_, v) = ask(json!("network"), "qwen").await;
    assert_eq!(v["x6529"]["tier"], "network");
    assert!(v["x6529"]["receipt"]["ce"].is_string(), "{v}");
    for bad in [json!("devices"), json!("everywhere"), json!(3)] {
        let (status, v) = ask(bad.clone(), "qwen").await;
        assert_eq!(status, 400, "{bad}: {v}");
    }
    let (status, v) = ask(json!("network"), "nothing-here").await;
    assert_eq!((status, v["error"]["code"].as_str()), (404, Some("model_not_found")), "{v}");
    running.stop().await;
    requester.stop().await;
    provider.stop().await;
}
