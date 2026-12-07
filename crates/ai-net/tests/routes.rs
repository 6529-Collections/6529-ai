//! Every route over the network, with computers on localhost ports in one
//! process: chat with tool calls, completions, embeddings, images and
//! speech to text, a registry model two providers offer under one ID, and
//! failover for a whole reply.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ai_keys::serving::ServingKey;
use ai_net::call::{assemble_tool_calls, MAX_UPLOAD_BYTES};
use ai_net::doc::{model_id, registry_model_id, ModelManifest};
use ai_net::frames::Receipt;
use ai_net::grant::{sign_for_tests, GrantProof};
use ai_net::signed::Signed;
use ai_net::{
    Call, ChatEvent, ChatOptions, Engine, Keypair, Net, NetConfig, NetworkId, OfferedModel, Piece, Pieces, Policy,
    ProviderEntry, ProviderSetup, Route, RouteError, Timing, Upload, Usage,
};
use libp2p::{Multiaddr, PeerId};
use serde_json::{json, Value};
use tokio::sync::mpsc;

fn timing() -> Timing {
    Timing {
        accept: Duration::from_secs(3),
        first_token_floor: Duration::from_secs(4),
        stall: Duration::from_secs(1),
        budget: Duration::from_secs(20),
        max_providers: 3,
        publish_every: Duration::from_secs(300),
        refresh: Duration::from_secs(2),
        connect: Duration::from_secs(5),
        last_first_token: Duration::from_secs(4),
        last_stall: Duration::from_secs(2),
        body_floor: Duration::from_secs(4),
        last_body: Duration::from_secs(6),
        identify: Duration::from_secs(30),
    }
}

fn routes_net() -> NetworkId {
    NetworkId::new("6529-ai-routes-test").unwrap()
}

async fn start(providers: Vec<Multiaddr>) -> Net {
    Net::start(NetConfig {
        network: routes_net(),
        listen: vec!["/ip4/127.0.0.1/tcp/0".parse().unwrap()],
        announce: vec![],
        providers: providers.into_iter().map(ProviderEntry::at).collect(),
        peer_key: Keypair::generate_ed25519(),
        policy: Policy::default(),
        prove_account: false,
        timing: timing(),
        software: "6529-ai/test".into(),
        data_dir: None,
        dialing: ai_net::Dialing::DIRECT,
        onion_service: false,
        dial_private_addrs: true,
        post_quantum: true,
    })
    .await
    .unwrap()
}

fn addr_of(n: &Net) -> Multiaddr {
    let a = n.listening().into_iter().next().expect("listening");
    format!("{a}/p2p/{}", n.peer_id()).parse().unwrap()
}

struct Account {
    key: Arc<ServingKey>,
    grant: GrantProof,
}

fn account(wallet: u8, key: u8) -> Account {
    let key = Arc::new(ServingKey::from_secret([key; 32]));
    let grant = sign_for_tests(&[wallet; 32], &routes_net(), 1, &[key.public()]).unwrap();
    Account { key, grant }
}

fn catalog_id(name: &str) -> [u8; 32] {
    model_id(&ModelManifest {
        id: name.into(),
        engine: "llama-cpp".into(),
        files: vec![(format!("{name}.gguf"), "ab".repeat(32), 1000)],
        upstream: None,
    })
}

fn offered(name: &str, modality: &str, id: [u8; 32]) -> OfferedModel {
    OfferedModel { name: name.into(), model_id: id, class: "float".into(), modality: modality.into(), max_context: 0 }
}

fn serve(n: &Net, a: &Account, models: Vec<OfferedModel>, engine: Arc<dyn Engine>) {
    n.set_provider(Some(ProviderSetup {
        key: a.key.clone(),
        grant: a.grant.clone(),
        models,
        upstreams: vec![],
        engine,
    }));
}

/// Waits until `n` sees `want` models with at least `providers` providers
/// each.
async fn wait_for(n: &Net, want: usize, providers: usize) {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let models = n.models();
        if models.iter().filter(|g| g.providers >= providers).count() >= want {
            return;
        }
        assert!(Instant::now() < deadline, "saw {models:?}, not {want} models of {providers} providers");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// The tool-call deltas the fake engine streams, as llama.cpp streams them.
fn tool_deltas() -> Vec<Value> {
    vec![
        json!({"index": 0, "id": "call_7", "type": "function", "function": {"name": "get_weather", "arguments": ""}}),
        json!({"index": 0, "function": {"arguments": "{\"city\": "}}),
        json!({"index": 0, "function": {"arguments": "\"Oslo\"}"}}),
    ]
}

/// An engine for every route. Chat answers a request with tools with a
/// tool call, and one whose last message is a tool's result with text.
/// `hang_after_tools` stops it after the tool call, for good. Images are
/// `image_bytes` long, and `made` hears when one is made.
#[derive(Clone)]
struct Multi {
    name: &'static str,
    image_bytes: usize,
    hang_after_tools: bool,
    seen: Arc<Mutex<Vec<Seen>>>,
    made: Option<mpsc::UnboundedSender<()>>,
}

/// A call as the engine got it: its route, request and upload.
type Seen = (Route, Value, Option<Upload>);

impl Multi {
    fn new(name: &'static str) -> Multi {
        Multi { name, image_bytes: 1000, hang_after_tools: false, seen: Arc::default(), made: None }
    }

    fn calls(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }
}

fn json_reply(v: &Value) -> Piece {
    Piece::Reply { status: 200, content_type: "application/json".into(), body: serde_json::to_vec(v).unwrap() }
}

impl Engine for Multi {
    fn run(&self, _model: &str, call: Call) -> Pieces {
        self.seen.lock().unwrap().push((call.route, call.request.clone(), call.upload.clone()));
        let (tx, rx) = mpsc::channel(16);
        let me = self.clone();
        tokio::spawn(async move {
            let r = &call.request;
            let mut pieces = Vec::new();
            let mut finish = "stop";
            match call.route {
                Route::Chat => {
                    let last_role = r["messages"].as_array().and_then(|m| m.last()).map(|m| m["role"].clone());
                    if last_role == Some(json!("tool")) {
                        pieces.push(Piece::Text {
                            text: format!("{}: 18 C in Oslo.", me.name),
                            reasoning: String::new(),
                        });
                    } else if r.get("tools").is_some() {
                        pieces.push(Piece::Text { text: String::new(), reasoning: "The user wants weather.".into() });
                        pieces.extend(tool_deltas().into_iter().map(|d| Piece::Tools(vec![d])));
                        finish = "tool_calls";
                    } else {
                        pieces.push(Piece::Text { text: format!("{}0 ", me.name), reasoning: String::new() });
                        pieces.push(Piece::Text { text: format!("{}1", me.name), reasoning: String::new() });
                    }
                }
                Route::Completions => {
                    pieces.push(Piece::Text { text: " one".into(), reasoning: String::new() });
                    pieces.push(Piece::Text { text: " two".into(), reasoning: String::new() });
                }
                Route::Embeddings if r["input"] == "bad" => {
                    let body = br#"{"error":{"message":"input is empty","type":"invalid_request_error"}}"#.to_vec();
                    pieces.push(Piece::Reply { status: 400, content_type: "application/json".into(), body });
                }
                Route::Embeddings => pieces.push(json_reply(&json!({
                    "object": "list", "model": r["model"],
                    "data": [{"object": "embedding", "index": 0, "embedding": [0.5, -0.25, 1e-7]}],
                    "usage": {"prompt_tokens": 3, "total_tokens": 3},
                }))),
                Route::Images => {
                    use base64::Engine as _;
                    let png: Vec<u8> = (0..me.image_bytes).map(|i| (i % 253) as u8).collect();
                    let b64 = base64::engine::general_purpose::STANDARD.encode(png);
                    pieces.push(json_reply(&json!({"created": 1, "data": [{"b64_json": b64}], "made_by": me.name})));
                }
                Route::Transcriptions => {
                    let u = call.upload.as_ref().expect("an upload");
                    let text = format!("{} bytes of {} as {}", u.bytes.len(), u.name, u.content_type);
                    pieces.push(json_reply(&json!({"text": text, "language": r["language"]})));
                }
            }
            for p in pieces {
                let tools = matches!(p, Piece::Tools(_));
                let whole = matches!(p, Piece::Reply { .. });
                if tx.send(Ok(p)).await.is_err() {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
                if tools && me.hang_after_tools {
                    std::future::pending::<()>().await;
                }
                if let (true, Some(m)) = (whole, &me.made) {
                    // The provider is sending the reply now.
                    let _ = m.send(());
                }
            }
            let usage = Usage { prompt_tokens: 5, completion_tokens: 2 };
            let _ = tx.send(Ok(Piece::Done { usage: Some(usage), finish: finish.into() })).await;
        });
        ai_net::pieces_from(rx)
    }
}

/// Every event of a routed request.
async fn events(mut rx: mpsc::Receiver<ChatEvent>) -> Vec<ChatEvent> {
    let mut out = Vec::new();
    while let Some(e) = tokio::time::timeout(Duration::from_secs(30), rx.recv()).await.expect("an event in 30 s") {
        let end = matches!(e, ChatEvent::Done { .. } | ChatEvent::Failed { .. });
        out.push(e);
        if end {
            break;
        }
    }
    out
}

fn text_of(events: &[ChatEvent]) -> String {
    events
        .iter()
        .filter_map(|e| if let ChatEvent::Delta { text, .. } = e { Some(text.as_str()) } else { None })
        .collect()
}

fn body_of(events: &[ChatEvent]) -> (u16, String, Vec<u8>) {
    events
        .iter()
        .find_map(|e| match e {
            ChatEvent::Body { status, content_type, body } => Some((*status, content_type.clone(), body.clone())),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no body in {events:?}"))
}

fn receipts_of(events: &[ChatEvent]) -> Vec<Signed<Receipt>> {
    match events.last() {
        Some(ChatEvent::Done { receipts, .. }) => receipts.clone(),
        other => panic!("ended with {other:?}"),
    }
}

fn providers_of(events: &[ChatEvent]) -> Vec<PeerId> {
    events.iter().filter_map(|e| if let ChatEvent::Provider { peer, .. } = e { Some(*peer) } else { None }).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_route_goes_over_the_network() {
    let a = account(0x11, 1);
    let engine = Multi { image_bytes: 600_000, ..Multi::new("p") };
    let p = start(vec![]).await;
    serve(
        &p,
        &a,
        vec![
            offered("m", "chat", catalog_id("m")),
            offered("e", "embeddings", catalog_id("e")),
            offered("i", "image", catalog_id("i")),
            offered("w", "speech-to-text", catalog_id("w")),
        ],
        Arc::new(engine.clone()),
    );
    let r = start(vec![addr_of(&p)]).await;
    wait_for(&r, 4, 1).await;
    let modalities: Vec<(String, String)> = r.models().into_iter().map(|g| (g.name, g.modality)).collect();
    assert_eq!(
        modalities,
        [("e", "embeddings"), ("i", "image"), ("m", "chat"), ("w", "speech-to-text")]
            .map(|(a, b)| (a.to_string(), b.to_string()))
    );
    let net = r.network().clone();
    let check = |events: &[ChatEvent], route: Route| {
        let receipts = receipts_of(events);
        assert_eq!(receipts.len(), 1);
        assert_eq!(receipts[0].verify(&net).unwrap(), a.key.public());
        assert_eq!(receipts[0].body.route, route);
    };

    // Chat and completions stream.
    let (_, rx) = r
        .chat("m", json!({"model": "m", "messages": [{"role": "user", "content": "hi"}]}), ChatOptions::default())
        .unwrap();
    let ev = events(rx).await;
    assert_eq!(text_of(&ev), "p0 p1");
    check(&ev, Route::Chat);
    let call = Call { route: Route::Completions, request: json!({"model": "m", "prompt": "Count:"}), upload: None };
    let ev = events(r.send("m", call, ChatOptions::default()).unwrap().1).await;
    assert_eq!(text_of(&ev), " one two");
    check(&ev, Route::Completions);
    // A streamed reply carries one choice, so the provider refuses to make
    // more, which it would pay for unseen.
    let before = engine.calls().len();
    for extra in [json!({"n": 8}), json!({"best_of": 5}), json!({"n": "4"})] {
        let mut request = json!({"model": "m", "prompt": "Count:"});
        request.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        let call = Call { route: Route::Completions, request, upload: None };
        let ev = events(r.send("m", call, ChatOptions::default()).unwrap().1).await;
        assert!(
            matches!(ev.last(), Some(ChatEvent::Failed { code: "provider_refused", .. })),
            "{extra}: {:?}",
            ev.last()
        );
    }
    assert_eq!(engine.calls().len(), before, "the engine never saw them");

    // Embeddings and images come whole.
    let call = Call { route: Route::Embeddings, request: json!({"model": "e", "input": "hello"}), upload: None };
    let ev = events(r.send("e", call, ChatOptions::default()).unwrap().1).await;
    let (status, ct, body) = body_of(&ev);
    assert_eq!((status, ct.as_str()), (200, "application/json"));
    let v: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(v["data"][0]["embedding"], json!([0.5, -0.25, 1e-7]));
    check(&ev, Route::Embeddings);
    let call =
        Call { route: Route::Images, request: json!({"model": "i", "prompt": "a cat", "stream": true}), upload: None };
    let ev = events(r.send("i", call, ChatOptions::default()).unwrap().1).await;
    let (status, _, body) = body_of(&ev);
    assert_eq!(status, 200);
    let v: Value = serde_json::from_slice(&body).unwrap();
    let png = {
        use base64::Engine as _;
        base64::engine::general_purpose::STANDARD.decode(v["data"][0]["b64_json"].as_str().unwrap()).unwrap()
    };
    assert_eq!(png.len(), 600_000, "a reply of several data frames comes whole");
    assert!(png.iter().enumerate().all(|(i, b)| *b == (i % 253) as u8));
    check(&ev, Route::Images);

    // Speech to text: the audio goes up after the provider accepts.
    let audio: Vec<u8> = (0..300_000u32).map(|i| (i % 7) as u8).collect();
    let upload = Upload { name: "speech.wav".into(), content_type: "audio/wav".into(), bytes: audio.clone() };
    let call = Call {
        route: Route::Transcriptions,
        request: json!({"model": "w", "language": "en", "response_format": "json"}),
        upload: Some(upload),
    };
    let ev = events(r.send("w", call, ChatOptions::default()).unwrap().1).await;
    let v: Value = serde_json::from_slice(&body_of(&ev).2).unwrap();
    assert_eq!(v, json!({"text": "300000 bytes of speech.wav as audio/wav", "language": "en"}));
    check(&ev, Route::Transcriptions);
    let calls = engine.calls();
    let (route, request, upload) = calls.last().unwrap();
    assert_eq!(*route, Route::Transcriptions);
    assert_eq!(upload.as_ref().unwrap().bytes, audio, "the engine got the audio as sent");
    assert!(request.get("file").is_none() && request["language"] == "en", "{request}");
    // The image request went to the engine without stream.
    let image = calls.iter().find(|(r, ..)| *r == Route::Images).unwrap();
    assert!(image.1.get("stream").is_none(), "{}", image.1);

    // An engine's own error comes back as it sent it.
    let call = Call { route: Route::Embeddings, request: json!({"model": "e", "input": "bad"}), upload: None };
    let ev = events(r.send("e", call, ChatOptions::default()).unwrap().1).await;
    let (status, _, body) = body_of(&ev);
    assert_eq!(status, 400);
    assert!(String::from_utf8_lossy(&body).contains("input is empty"));

    // A model offered for another route, a transcription with no file, and
    // one too large.
    let call = Call { route: Route::Embeddings, request: json!({"model": "m", "input": "x"}), upload: None };
    assert!(matches!(r.send("m", call, ChatOptions::default()), Err(RouteError::NotFound(_))));
    let call = Call { route: Route::Transcriptions, request: json!({"model": "w"}), upload: None };
    assert!(matches!(r.send("w", call, ChatOptions::default()), Err(RouteError::BadRequest(_))));
    let big = Upload { name: "big.wav".into(), content_type: "audio/wav".into(), bytes: vec![0; MAX_UPLOAD_BYTES + 1] };
    let call = Call { route: Route::Transcriptions, request: json!({"model": "w"}), upload: Some(big) };
    assert!(matches!(r.send("w", call, ChatOptions::default()), Err(RouteError::TooLarge(_))));
    assert_eq!(p.status().counts.served, 6);
    r.stop().await;
    p.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tool_calls_round_trip() {
    let engine = Multi::new("p");
    let p = start(vec![]).await;
    serve(&p, &account(0x11, 2), vec![offered("m", "chat", catalog_id("m"))], Arc::new(engine.clone()));
    let r = start(vec![addr_of(&p)]).await;
    wait_for(&r, 1, 1).await;
    let tools = json!([{"type": "function", "function": {"name": "get_weather", "parameters": {"type": "object",
        "properties": {"city": {"type": "string"}}, "required": ["city"]}}}]);
    let mut messages = vec![json!({"role": "user", "content": "Weather in Oslo?"})];
    let request = json!({"model": "m", "messages": messages, "tools": tools, "tool_choice": "auto"});
    let ev = events(r.chat("m", request, ChatOptions::default()).unwrap().1).await;
    let deltas: Vec<Value> =
        ev.iter().flat_map(|e| if let ChatEvent::Delta { tools, .. } = e { tools.clone() } else { vec![] }).collect();
    assert_eq!(deltas, tool_deltas(), "the deltas come as the engine sent them");
    let Some(ChatEvent::Done { finish, receipts, .. }) = ev.last() else { panic!("{ev:?}") };
    assert_eq!(finish, "tool_calls");
    assert!(receipts[0].verify(r.network()).is_ok());
    // The engine saw the tools as the caller sent them.
    assert_eq!(engine.calls()[0].1["tools"], tools);
    let calls = assemble_tool_calls(&deltas);
    assert_eq!(calls[0]["function"]["arguments"], "{\"city\": \"Oslo\"}");

    // The caller runs the tool and sends its result back.
    messages.push(json!({"role": "assistant", "content": null, "tool_calls": calls}));
    messages.push(json!({"role": "tool", "tool_call_id": "call_7", "content": "{\"celsius\": 18}"}));
    let request = json!({"model": "m", "messages": messages, "tools": tools});
    let ev = events(r.chat("m", request, ChatOptions::default()).unwrap().1).await;
    assert_eq!(text_of(&ev), "p: 18 C in Oslo.");
    let seen = &engine.calls()[1].1;
    assert_eq!(seen["messages"][1]["tool_calls"], json!(calls), "the tool call went back whole");
    assert_eq!(seen["messages"][2]["tool_call_id"], "call_7");

    // A provider that stops after a tool call: no other provider can go on
    // from a tool call, so the request ends there.
    let stuck = Multi { hang_after_tools: true, ..Multi::new("s") };
    let p2 = start(vec![]).await;
    serve(&p2, &account(0x22, 3), vec![offered("m", "chat", catalog_id("m"))], Arc::new(stuck));
    let r2 = start(vec![addr_of(&p2), addr_of(&p)]).await;
    wait_for(&r2, 1, 2).await;
    let request = json!({"model": "m", "messages": [{"role": "user", "content": "Weather?"}], "tools": tools});
    let ev =
        events(r2.chat("m", request, ChatOptions { pin: Some(p2.peer_id()), ..ChatOptions::default() }).unwrap().1)
            .await;
    match ev.last() {
        Some(ChatEvent::Failed { message, .. }) => assert!(message.contains("tool call"), "{message}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(providers_of(&ev), [p2.peer_id()], "no other provider was tried");
    for n in [r2, r, p2, p] {
        n.stop().await;
    }
}

/// The manifest SHA-256 of `qwen3-4b-gguf` in the committed registry index.
fn registry_sha256() -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../pins/registry/index.json");
    let index: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let entry = index["models"].as_array().unwrap().iter().find(|m| m["name"] == "qwen3-4b-gguf").unwrap();
    entry["manifestSha256"].as_str().unwrap().to_string()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_registry_model_offered_by_two_providers_has_one_id() {
    let sha = registry_sha256();
    let id = registry_model_id(&sha).unwrap();
    let (e1, e2) = (Multi::new("a"), Multi::new("b"));
    let p1 = start(vec![]).await;
    serve(&p1, &account(0x11, 4), vec![offered("qwen3-4b-gguf", "chat", id)], Arc::new(e1));
    let p2 = start(vec![]).await;
    serve(&p2, &account(0x22, 5), vec![offered("qwen3-4b-gguf", "chat", id)], Arc::new(e2));
    let r = start(vec![addr_of(&p1), addr_of(&p2)]).await;
    wait_for(&r, 1, 2).await;
    let models = r.models();
    assert_eq!(models.len(), 1, "{models:?}");
    let g = &models[0];
    assert_eq!(g.id, format!("qwen3-4b-gguf@{}", &sha[..8]));
    assert_eq!((g.model_id, g.providers), (id, 2));
    // By name, by name and tag, and by the whole ID, the manifest's SHA-256.
    for asked in ["qwen3-4b-gguf".to_string(), g.id.clone(), sha.clone(), format!("0x{sha}")] {
        assert_eq!(r.resolve(&asked, Route::Chat).map(|g| g.model_id), Some(id), "{asked}");
    }
    assert!(r.resolve("qwen3-4b-gguf", Route::Embeddings).is_none());
    for (pin, name) in [(p1.peer_id(), "a"), (p2.peer_id(), "b")] {
        let request = json!({"model": sha, "messages": [{"role": "user", "content": "hi"}]});
        let ev =
            events(r.chat(&sha, request, ChatOptions { pin: Some(pin), ..ChatOptions::default() }).unwrap().1).await;
        assert_eq!(text_of(&ev), format!("{name}0 {name}1"));
        let receipts = receipts_of(&ev);
        assert_eq!(receipts[0].body.model_id, ai_net::signed::hex32(&id));
    }
    for n in [r, p2, p1] {
        n.stop().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_whole_reply_that_breaks_off_starts_again_on_the_next_provider() {
    // The first provider's image is 24 MiB: it stops while the image is on
    // its way, and the second provider makes it again.
    let (made_tx, mut made) = mpsc::unbounded_channel();
    let big = Multi { image_bytes: 24 << 20, made: Some(made_tx), ..Multi::new("a") };
    let small = Multi { image_bytes: 5000, ..Multi::new("b") };
    let hub = start(vec![]).await;
    serve(&hub, &account(0x22, 7), vec![offered("i", "image", catalog_id("i"))], Arc::new(small));
    let p1 = start(vec![]).await;
    serve(&p1, &account(0x11, 6), vec![offered("i", "image", catalog_id("i"))], Arc::new(big));
    let r = start(vec![addr_of(&hub), addr_of(&p1)]).await;
    wait_for(&r, 1, 2).await;
    let call = Call { route: Route::Images, request: json!({"model": "i", "prompt": "a cat"}), upload: None };
    let (_, rx) = r.send("i", call, ChatOptions { pin: Some(p1.peer_id()), ..ChatOptions::default() }).unwrap();
    tokio::time::timeout(Duration::from_secs(20), made.recv()).await.unwrap().unwrap();
    p1.stop().await;
    let ev = events(rx).await;
    assert_eq!(providers_of(&ev), [p1.peer_id(), hub.peer_id()], "{ev:?}");
    let v: Value = serde_json::from_slice(&body_of(&ev).2).unwrap();
    assert_eq!(v["made_by"], "b", "the whole image of the second provider, none of the first's");
    assert_eq!(receipts_of(&ev).len(), 1);
    r.stop().await;
    hub.stop().await;
}

/// A provider whose receipts don't check: its whole reply is thrown away
/// and the next provider makes it again; its streamed reply reaches the
/// caller marked as unverified, without the receipt; and it ranks behind a
/// provider without failures from then on.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_receipt_that_does_not_check_is_not_taken() {
    let models = || vec![offered("e", "embeddings", catalog_id("e")), offered("c", "chat", catalog_id("c"))];
    let bad = start(vec![]).await;
    serve(&bad, &account(0x11, 8), models(), Arc::new(Multi::new("a")));
    bad.sign_wrong_receipts(true);
    let good = start(vec![]).await;
    let honest = account(0x22, 9);
    serve(&good, &honest, models(), Arc::new(Multi::new("b")));
    let r = start(vec![addr_of(&bad), addr_of(&good)]).await;
    wait_for(&r, 2, 2).await;

    let call = Call { route: Route::Embeddings, request: json!({"model": "e", "input": "hi"}), upload: None };
    let (_, rx) = r.send("e", call, ChatOptions { pin: Some(bad.peer_id()), ..ChatOptions::default() }).unwrap();
    let ev = events(rx).await;
    assert_eq!(providers_of(&ev), [bad.peer_id(), good.peer_id()], "{ev:?}");
    let receipts = receipts_of(&ev);
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0].verify(&routes_net()).unwrap(), honest.key.public(), "the second provider's");

    let call = Call::chat(json!({"model": "c", "messages": [{"role": "user", "content": "hi"}]}));
    let (_, rx) = r.send("c", call, ChatOptions { pin: Some(bad.peer_id()), ..ChatOptions::default() }).unwrap();
    let ev = events(rx).await;
    assert_eq!(text_of(&ev), "a0 a1");
    match ev.last() {
        Some(ChatEvent::Done { receipts, unverified: Some(why), .. }) => {
            assert!(receipts.is_empty(), "{receipts:?}");
            assert!(why.contains("its receipt doesn't check"), "{why}");
        }
        other => panic!("a reply whose receipt doesn't check ended with {other:?}"),
    }
    // Neither reply counted as served: the next request goes to the other
    // provider first.
    let call = Call::chat(json!({"model": "c", "messages": [{"role": "user", "content": "hi"}]}));
    let (_, rx) = r.send("c", call, ChatOptions::default()).unwrap();
    let ev = events(rx).await;
    assert_eq!(providers_of(&ev), [good.peer_id()], "{ev:?}");
    assert!(matches!(ev.last(), Some(ChatEvent::Done { unverified: None, .. })), "{ev:?}");
    for n in [r, good, bad] {
        n.stop().await;
    }
}
