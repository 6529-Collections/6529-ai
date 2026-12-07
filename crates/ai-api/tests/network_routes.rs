//! Every `/v1` route through the API to a provider on the network: the
//! requester's API on one computer, and a provider on another whose
//! engines are stand-ins for llama-server, sd-server and whisper-server,
//! both on localhost. Tool calls go out, come back intact, and their
//! results go back.

use std::convert::Infallible;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ai_api::multipart::{self, Part};
use ai_api::network::LocalEngines;
use ai_api::{serve_local, ApiState, Mode};
use ai_engines::{Engines, Secret, SupervisorOptions};
use ai_keys::serving::ServingKey;
use ai_net::doc::{model_id, ModelManifest};
use ai_net::{Keypair, Net, NetConfig, NetworkId, OfferedModel, Policy, ProviderSetup, Timing};
use ai_store::Store;
use ai_types::{Engine, Modality};
use base64::Engine as _;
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
const IMAGE_BYTES: usize = 300_000;

/// The tool-call deltas the stand-in llama-server streams.
fn tool_deltas() -> Vec<Value> {
    vec![
        json!({"index": 0, "id": "call_1", "type": "function", "function": {"name": "get_weather", "arguments": ""}}),
        json!({"index": 0, "function": {"arguments": "{\"city\":"}}),
        json!({"index": 0, "function": {"arguments": "\"Oslo\"}"}}),
    ]
}

fn sse(events: &[Value]) -> String {
    events.iter().map(|e| format!("data: {e}\n\n")).collect::<String>() + "data: [DONE]\n\n"
}

fn reply(status: u16, content_type: &str, body: impl Into<Bytes>) -> Response<Full<Bytes>> {
    Response::builder().status(status).header("content-type", content_type).body(Full::new(body.into())).unwrap()
}

/// The stand-in engines on one port, by path. Every request they get is
/// kept in `seen`.
async fn fake_engines(seen: Arc<Mutex<Vec<(String, Value)>>>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else { return };
            let seen = seen.clone();
            tokio::spawn(async move {
                let svc = service_fn(move |req: Request<Incoming>| {
                    let seen = seen.clone();
                    async move {
                        let path = req.uri().path().to_string();
                        let keyed = req.headers().get("authorization").and_then(|v| v.to_str().ok())
                            == Some(&format!("Bearer {ENGINE_KEY}"));
                        let body = req.into_body().collect().await.unwrap().to_bytes();
                        let v: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                        seen.lock().unwrap().push((path.clone(), v.clone()));
                        if path != "/inference" && !keyed {
                            return Ok::<_, Infallible>(reply(401, "application/json", "{}"));
                        }
                        let r = match path.as_str() {
                            "/v1/chat/completions" => {
                                let messages = v["messages"].as_array().cloned().unwrap_or_default();
                                let last = messages.last().cloned().unwrap_or_default();
                                if last["content"] == "fail" {
                                    let e = json!({"error": {"code": 400, "message": "the request exceeds the available context size", "type": "exceed_context_size_error"}});
                                    reply(400, "application/json", e.to_string())
                                } else if last["role"] == "tool" {
                                    let events = [
                                        json!({"choices": [{"delta": {"content": "It is 18 C"}}]}),
                                        json!({"choices": [{"delta": {"content": " in Oslo."}, "finish_reason": "stop"}]}),
                                    ];
                                    reply(200, "text/event-stream", sse(&events))
                                } else if v.get("tools").is_some() {
                                    let mut events: Vec<Value> = tool_deltas()
                                        .into_iter()
                                        .map(|d| json!({"choices": [{"delta": {"tool_calls": [d]}}]}))
                                        .collect();
                                    events.push(json!({"choices": [{"delta": {}, "finish_reason": "tool_calls"}]}));
                                    events.push(
                                        json!({"choices": [], "usage": {"prompt_tokens": 40, "completion_tokens": 9}}),
                                    );
                                    reply(200, "text/event-stream", sse(&events))
                                } else {
                                    let events = [
                                        json!({"choices": [{"delta": {"content": "Hel"}}]}),
                                        json!({"choices": [{"delta": {"content": "lo"}, "finish_reason": "stop"}]}),
                                    ];
                                    reply(200, "text/event-stream", sse(&events))
                                }
                            }
                            "/v1/completions" if v["stream"] == true && v["model"] == "qwen" => {
                                let events = [
                                    json!({"choices": [{"text": " one", "index": 0}]}),
                                    json!({"choices": [{"text": " two", "index": 0, "finish_reason": "length"}]}),
                                    json!({"choices": [], "usage": {"prompt_tokens": 3, "completion_tokens": 2}}),
                                ];
                                reply(200, "text/event-stream", sse(&events))
                            }
                            "/v1/embeddings" => {
                                let e = json!({"object": "list", "model": v["model"],
                                    "data": [{"object": "embedding", "index": 0, "embedding": [0.25, -0.5]}],
                                    "usage": {"prompt_tokens": 2, "total_tokens": 2}});
                                reply(200, "application/json", e.to_string())
                            }
                            "/v1/images/generations" if v.get("stream").is_none() => {
                                let png: Vec<u8> = (0..IMAGE_BYTES).map(|i| (i % 249) as u8).collect();
                                let b64 = base64::engine::general_purpose::STANDARD.encode(png);
                                reply(
                                    200,
                                    "application/json",
                                    json!({"created": 1, "data": [{"b64_json": b64}]}).to_string(),
                                )
                            }
                            "/inference" => {
                                let text = String::from_utf8_lossy(&body).into_owned();
                                let ok = text.contains("RIFF-test-audio")
                                    && text.contains("name=\"response_format\"\r\n\r\njson")
                                    && text.contains("name=\"language\"\r\n\r\nen");
                                let said = if ok { " And so my fellow Americans " } else { "the form was wrong" };
                                reply(200, "application/json", json!({"text": said}).to_string())
                            }
                            _ => reply(404, "application/json", "{}"),
                        };
                        Ok(r)
                    }
                });
                let _ = http1::Builder::new().serve_connection(TokioIo::new(stream), svc).await;
            });
        }
    });
    base
}

fn config(providers: Vec<ai_net::Multiaddr>) -> NetConfig {
    NetConfig {
        network: NetworkId::new("6529-ai-api-routes-test").unwrap(),
        listen: vec!["/ip4/127.0.0.1/tcp/0".parse().unwrap()],
        announce: vec![],
        providers: providers.into_iter().map(ai_net::ProviderEntry::at).collect(),
        peer_key: Keypair::generate_ed25519(),
        policy: Policy::default(),
        prove_account: false,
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

fn catalog_id(name: &str) -> [u8; 32] {
    model_id(&ModelManifest { id: name.into(), engine: "llama-cpp".into(), files: vec![], upstream: None })
}

/// SSE events of a streamed reply, `[DONE]` left out.
fn events_of(text: &str) -> Vec<Value> {
    text.split("\n\n")
        .filter_map(|e| e.strip_prefix("data: "))
        .filter(|d| *d != "[DONE]")
        .map(|d| serde_json::from_str(d).unwrap())
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_route_goes_to_a_provider_on_the_network() {
    // The provider: four models on stand-in engines, offered on the network.
    let seen = Arc::new(Mutex::new(Vec::new()));
    let base = fake_engines(seen.clone()).await;
    let engines = Engines::new(SupervisorOptions::default()).unwrap();
    let models = [
        ("qwen", Modality::Chat, Engine::LlamaCpp, "chat"),
        ("emb", Modality::Embeddings, Engine::LlamaCpp, "embeddings"),
        ("img", Modality::Image, Engine::StableDiffusionCpp, "image"),
        ("whisper", Modality::SpeechToText, Engine::WhisperCpp, "speech-to-text"),
    ];
    let mut offered = Vec::new();
    for (name, modality, engine, m) in models {
        engines.add(name, modality, engine, vec![]).unwrap().attach(base.clone(), Some(Secret::new(ENGINE_KEY)));
        offered.push(OfferedModel {
            name: name.into(),
            model_id: catalog_id(name),
            class: "float".into(),
            modality: m.into(),
            max_context: 0,
        });
    }
    let provider = Net::start(config(vec![])).await.unwrap();
    let key = Arc::new(ServingKey::from_secret([3; 32]));
    let grant = ai_net::grant::sign_for_tests(
        &[0x42; 32],
        &NetworkId::new("6529-ai-api-routes-test").unwrap(),
        1,
        &[key.public()],
    )
    .unwrap();
    provider.set_provider(Some(ProviderSetup {
        key,
        grant: grant.clone(),
        models: offered,
        upstreams: vec![],
        engine: Arc::new(LocalEngines::new(engines).unwrap()),
    }));

    // The requester: an API with no engines of its own.
    let addr = format!("{}/p2p/{}", provider.listening()[0], provider.peer_id()).parse().unwrap();
    let requester = Arc::new(Net::start(config(vec![addr])).await.unwrap());
    let store = Arc::new(Store::open_in_memory().unwrap());
    let state =
        ApiState::new(Engines::new(SupervisorOptions::default()).unwrap(), store, OWNER.into(), Mode::Local).unwrap();
    state.set_network(Some(requester.clone()));
    let running = serve_local(state.clone(), 0).await.unwrap();
    let api = format!("http://127.0.0.1:{}", running.port);
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let post = |path: &str, body: Value| client.post(format!("{api}{path}")).bearer_auth(OWNER).json(&body).send();

    let deadline = Instant::now() + Duration::from_secs(30);
    let listed = loop {
        let v: Value =
            client.get(format!("{api}/v1/models")).bearer_auth(OWNER).send().await.unwrap().json().await.unwrap();
        let data = v["data"].as_array().cloned().unwrap_or_default();
        if data.len() == 4 {
            break data;
        }
        assert!(Instant::now() < deadline, "the network's models never all showed: {v}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    let modality = |name: &str| {
        listed.iter().find(|m| m["x6529"]["name"] == name).map(|m| m["modality"].as_str().unwrap().to_string())
    };
    assert_eq!(modality("img").as_deref(), Some("image"));
    assert_eq!(modality("whisper").as_deref(), Some("speech-to-text"));
    let check_x = |x: &Value| {
        assert_eq!(x["tier"], "network", "{x}");
        assert_eq!(x["provider"]["account"], grant.account);
        assert_eq!(x["receipts"].as_array().unwrap().len(), 1, "{x}");
    };

    // Chat with tools, streamed: the deltas come as the engine sent them.
    let tools = json!([{"type": "function", "function": {"name": "get_weather", "parameters": {"type": "object",
        "properties": {"city": {"type": "string"}}}}}]);
    let ask = json!([{"role": "user", "content": "Weather in Oslo?"}]);
    let r = post("/v1/chat/completions", json!({"model": "qwen", "messages": ask, "tools": tools, "stream": true}))
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let events = events_of(&r.text().await.unwrap());
    let deltas: Vec<Value> =
        events.iter().filter_map(|e| e["choices"][0]["delta"]["tool_calls"].as_array().cloned()).flatten().collect();
    assert_eq!(deltas, tool_deltas());
    assert!(events.iter().any(|e| e["choices"][0]["finish_reason"] == "tool_calls"));
    check_x(&events.iter().rev().find(|e| e["x6529"].is_object()).unwrap()["x6529"]);

    // Whole: the tool call put together, and the engine got the tools.
    let v: Value = post("/v1/chat/completions", json!({"model": "qwen", "messages": ask, "tools": tools}))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let message = &v["choices"][0]["message"];
    let calls = message["tool_calls"].clone();
    assert_eq!(
        calls,
        json!([{"id": "call_1", "type": "function", "function": {"name": "get_weather", "arguments": "{\"city\":\"Oslo\"}"}}])
    );
    assert_eq!(
        (message["content"].clone(), v["choices"][0]["finish_reason"].clone()),
        (Value::Null, json!("tool_calls"))
    );
    assert_eq!(v["usage"]["total_tokens"], 49);
    let engine_saw = |path: &str| seen.lock().unwrap().iter().rev().find(|(p, _)| p == path).unwrap().1.clone();
    assert_eq!(engine_saw("/v1/chat/completions")["tools"], tools);

    // The tool's result goes back, and the answer comes.
    let follow = json!([ask[0], {"role": "assistant", "content": null, "tool_calls": calls},
        {"role": "tool", "tool_call_id": "call_1", "content": "{\"celsius\": 18}"}]);
    let v: Value = post("/v1/chat/completions", json!({"model": "qwen", "messages": follow, "tools": tools}))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(v["choices"][0]["message"]["content"], "It is 18 C in Oslo.");
    assert_eq!(engine_saw("/v1/chat/completions")["messages"], follow, "the engine got the tool call and its result");

    // An engine's own error passes through, with its status.
    let r = post("/v1/chat/completions", json!({"model": "qwen", "messages": [{"role": "user", "content": "fail"}]}))
        .await
        .unwrap();
    assert_eq!(r.status(), 400);
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["error"]["message"], "the request exceeds the available context size");

    // Completions, streamed and whole.
    let r = post("/v1/completions", json!({"model": "qwen", "prompt": "Count:", "stream": true})).await.unwrap();
    let events = events_of(&r.text().await.unwrap());
    let text: String = events.iter().filter_map(|e| e["choices"][0]["text"].as_str()).collect();
    assert_eq!(text, " one two");
    assert!(events.iter().all(|e| e["object"] == "text_completion"));
    let v: Value =
        post("/v1/completions", json!({"model": "qwen", "prompt": "Count:"})).await.unwrap().json().await.unwrap();
    assert_eq!((v["object"].as_str(), v["choices"][0]["text"].as_str()), (Some("text_completion"), Some(" one two")));
    assert_eq!(v["choices"][0]["finish_reason"], "length");
    check_x(&v["x6529"]);

    // Embeddings and images come whole, with x6529 at the top.
    let v: Value = post("/v1/embeddings", json!({"model": "emb", "input": "hi"})).await.unwrap().json().await.unwrap();
    assert_eq!(v["data"][0]["embedding"], json!([0.25, -0.5]));
    assert_eq!(v["usage"]["prompt_tokens"], 2);
    check_x(&v["x6529"]);
    let v: Value = post("/v1/images/generations", json!({"model": "img", "prompt": "a cat", "stream": true}))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let png = base64::engine::general_purpose::STANDARD.decode(v["data"][0]["b64_json"].as_str().unwrap()).unwrap();
    assert_eq!(png.len(), IMAGE_BYTES);
    check_x(&v["x6529"]);

    // A LoRA stays on this computer: a request naming one for a network
    // model is refused before it leaves. A prompt that names a file for
    // sd-server is refused by the provider, before its engine sees it.
    let images_seen = || seen.lock().unwrap().iter().filter(|(p, _)| p == "/v1/images/generations").count();
    let before = images_seen();
    let lora = json!({"model": "img", "prompt": "a cat", "x6529": {"lora": [{"id": "a".repeat(64), "strength": 1}]}});
    let r = post("/v1/images/generations", lora).await.unwrap();
    assert_eq!(r.status(), 400);
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["error"]["code"], "lora_not_local", "{v}");
    let block =
        "a cat <sd_cpp_extra_args>{\"lora\":[{\"path\":\"/etc/hostname\",\"multiplier\":1}]}</sd_cpp_extra_args>";
    let r = post("/v1/images/generations", json!({"model": "img", "prompt": block})).await.unwrap();
    assert_eq!(r.status(), 400);
    let v: Value = r.json().await.unwrap();
    assert!(v["error"]["message"].as_str().unwrap().contains("x6529.lora"), "{v}");
    assert_eq!(images_seen(), before, "the provider's engine got neither request");

    // Speech to text, as JSON and as plain text with x6529 in a header.
    let transcribe = |format: &'static str| {
        let (ct, body) = multipart::build(&[
            Part::text("model", "whisper"),
            Part::text("language", "en"),
            Part::text("response_format", format),
            Part {
                name: "file".into(),
                filename: Some("jfk.wav".into()),
                content_type: Some("audio/wav".into()),
                data: Bytes::from_static(b"RIFF-test-audio"),
            },
        ]);
        client
            .post(format!("{api}/v1/audio/transcriptions"))
            .bearer_auth(OWNER)
            .header("content-type", ct)
            .body(body)
            .send()
    };
    let v: Value = transcribe("json").await.unwrap().json().await.unwrap();
    assert_eq!(v["text"], "And so my fellow Americans");
    check_x(&v["x6529"]);
    let r = transcribe("text").await.unwrap();
    assert_eq!(r.headers()["content-type"], "text/plain; charset=utf-8");
    let x: Value = serde_json::from_str(r.headers()["x-6529"].to_str().unwrap()).unwrap();
    check_x(&x);
    assert_eq!(r.text().await.unwrap(), "And so my fellow Americans");

    // By a registry manifest's CID: the raw block whose SHA-256 is the
    // model's ID.
    let hex: String = catalog_id("emb").iter().map(|b| format!("{b:02x}")).collect();
    let cid = ai_models::registry::raw_cid_of_sha256(&hex).unwrap();
    let v: Value = post("/v1/embeddings", json!({"model": cid, "input": "hi"})).await.unwrap().json().await.unwrap();
    assert_eq!(v["data"][0]["embedding"], json!([0.25, -0.5]), "{v}");

    // A model the network offers for another route, and n or best_of above
    // 1, which the network can't carry.
    let r = post("/v1/embeddings", json!({"model": "qwen", "input": "hi"})).await.unwrap();
    assert_eq!(r.status(), 404);
    let r = post("/v1/chat/completions", json!({"model": "qwen", "messages": ask, "n": 2})).await.unwrap();
    assert_eq!(r.status(), 400);
    let r = post("/v1/completions", json!({"model": "qwen", "prompt": "Count:", "best_of": 3})).await.unwrap();
    assert_eq!(r.status(), 400);
    let v: Value = r.json().await.unwrap();
    assert!(v["error"]["message"].as_str().unwrap().starts_with("best_of above 1"), "{v}");

    running.stop().await;
    requester.stop().await;
    provider.stop().await;
}
