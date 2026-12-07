//! Computers on Tor, in one process, each with its own Arti client and
//! state folder: a provider with an onion service, and requesters that
//! reach it only through Tor. It needs the Tor network, so it is ignored
//! unless asked for, and it stops early, saying so, when Tor can't connect
//! from the machine it runs on:
//!
//! ```text
//! cargo test -p ai-net --test tor -- --ignored --nocapture
//! ```
//!
//! It prints what it measured on the way: Tor's bootstrap, the first onion
//! connection, and the time to the first token over a warm onion
//! connection, beside the same over a direct connection on loopback.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ai_keys::serving::ServingKey;
use ai_net::doc::{model_id, ModelManifest};
use ai_net::grant::sign_for_tests;
use ai_net::{
    Call, ChatEvent, ChatOptions, Dialing, Engine, Keypair, Net, NetConfig, NetworkId, OfferedModel, Piece, Pieces,
    Policy, ProviderSetup, Timing, Transport, Usage,
};
use libp2p::Multiaddr;
use serde_json::json;

/// An engine that streams six pieces, 5 ms apart.
struct Fake;

impl Engine for Fake {
    fn run(&self, _model: &str, _call: Call) -> Pieces {
        let (tx, mut rx) = tokio::sync::mpsc::channel(16);
        tokio::spawn(async move {
            for i in 0..6 {
                tokio::time::sleep(Duration::from_millis(5)).await;
                let piece = Piece::Text { text: format!("t{i} "), reasoning: String::new() };
                if tx.send(Ok(piece)).await.is_err() {
                    return;
                }
            }
            let usage = Usage { prompt_tokens: 5, completion_tokens: 6 };
            let _ = tx.send(Ok(Piece::Done { usage: Some(usage), finish: "stop".into() })).await;
        });
        Box::pin(futures::stream::poll_fn(move |cx| rx.poll_recv(cx)))
    }
}

fn the_model() -> [u8; 32] {
    model_id(&ModelManifest {
        id: "m".into(),
        engine: "llama-cpp".into(),
        files: vec![("m.gguf".into(), "ab".repeat(32), 1000)],
        upstream: None,
    })
}

fn tor_net() -> NetworkId {
    NetworkId::new("6529-ai-test-tor").unwrap()
}

fn serve(n: &Net) {
    let key = Arc::new(ServingKey::from_secret([7; 32]));
    let grant = sign_for_tests(&[0x77; 32], &tor_net(), 1, &[key.public()]).unwrap();
    n.set_provider(Some(ProviderSetup {
        key,
        grant,
        models: vec![OfferedModel {
            name: "m".into(),
            model_id: the_model(),
            class: "float".into(),
            modality: "chat".into(),
            max_context: 4096,
        }],
        upstreams: vec![],
        engine: Arc::new(Fake),
    }));
}

/// A fresh data folder for one computer.
fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ai-net-tor-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

async fn start(transport: Transport, onion_service: bool, providers: Vec<Multiaddr>, data: Option<PathBuf>) -> Net {
    let listen = if transport == Transport::Direct { vec!["/ip4/127.0.0.1/tcp/0".parse().unwrap()] } else { vec![] };
    Net::start(NetConfig {
        network: tor_net(),
        listen,
        announce: vec![],
        providers: providers.into_iter().map(ai_net::ProviderEntry::at).collect(),
        peer_key: Keypair::generate_ed25519(),
        policy: Policy::default(),
        prove_account: true,
        timing: Timing { publish_every: Duration::from_secs(300), ..Timing::for_transport(transport) },
        software: "6529-ai/test".into(),
        data_dir: data,
        dialing: Dialing { transport, allow_direct: false },
        onion_service,
        // Loopback on direct; on Tor, onion addresses pass the filter as they are.
        dial_private_addrs: transport == Transport::Direct,
        post_quantum: true,
    })
    .await
    .unwrap()
}

/// Waits for `check`, every half second, at most `limit`. False when it
/// never held.
async fn wait(limit: Duration, mut check: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + limit;
    while Instant::now() < deadline {
        if check() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    check()
}

fn tor_connected(n: &Net) -> bool {
    n.status().transport.tor.is_some_and(|t| t.connected_ms.is_some())
}

/// Sends one request for the model; the time to the first token, and the
/// whole reply's.
async fn timed_request(n: &Net) -> (Duration, Duration, String) {
    let started = Instant::now();
    let request = json!({"model": "m", "messages": [{"role": "user", "content": "hi"}]});
    let (_, mut rx) = n.chat("m", request, ChatOptions::default()).expect("routed");
    let mut first = None;
    let mut text = String::new();
    while let Some(e) = tokio::time::timeout(Duration::from_secs(120), rx.recv()).await.expect("an event in 120 s") {
        match e {
            ChatEvent::Delta { text: t, .. } => {
                first.get_or_insert_with(|| started.elapsed());
                text.push_str(&t);
            }
            ChatEvent::Done { .. } => break,
            ChatEvent::Failed { code, message } => panic!("{code}: {message}"),
            _ => {}
        }
    }
    (first.expect("a token"), started.elapsed(), text)
}

fn ms(d: Duration) -> String {
    format!("{} ms", d.as_millis())
}

/// The median of `xs`.
fn median(mut xs: Vec<Duration>) -> Duration {
    xs.sort();
    xs[xs.len() / 2]
}

/// Five requests over an open connection: each one's time to the first
/// token and to the end.
async fn warm(n: &Net) -> (Vec<Duration>, Vec<Duration>) {
    let mut firsts = Vec::new();
    let mut wholes = Vec::new();
    for _ in 0..5 {
        let (first, whole, text) = timed_request(n).await;
        assert_eq!(text, "t0 t1 t2 t3 t4 t5 ");
        firsts.push(first);
        wholes.push(whole);
    }
    (firsts, wholes)
}

/// Prints ai-net's log at debug, and Arti's onion-service events at info,
/// to stderr.
fn print_logs() {
    use tracing_subscriber::filter::{LevelFilter, Targets};
    use tracing_subscriber::prelude::*;
    let targets = Targets::new()
        .with_target("ai_net", LevelFilter::DEBUG)
        .with_target("tor_hsservice", LevelFilter::INFO)
        .with_target("tor_hsclient", LevelFilter::INFO)
        .with_default(LevelFilter::WARN);
    let _ = tracing_subscriber::registry()
        .with(tracing_subscriber::fmt::layer().with_writer(std::io::stderr).with_ansi(false))
        .with(targets)
        .try_init();
}

/// Waits until `n` has a peer, saying every 30 s how far it got. False
/// when it has none after `limit`.
async fn wait_for_peer(name: &str, n: &Net, limit: Duration) -> bool {
    let begun = Instant::now();
    let mut said = Instant::now();
    wait(limit, || {
        if said.elapsed() >= Duration::from_secs(30) {
            let t = n.status().transport.tor.unwrap();
            eprintln!("{name}: no peer after {} s; Tor {}%: {}", begun.elapsed().as_secs(), t.percent, t.progress);
            said = Instant::now();
        }
        !n.status().peers.is_empty()
    })
    .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore = "needs the Tor network: cargo test -p ai-net --test tor -- --ignored --nocapture"]
async fn a_request_goes_over_onion_services_between_computers() {
    print_logs();
    let started = Instant::now();
    let provider = start(Transport::Tor, true, vec![], Some(folder("provider"))).await;
    serve(&provider);
    let onion = provider.status().transport.onion.expect("the provider's onion service");
    assert!(onion.starts_with("/onion3/") && onion.ends_with(":4529"), "{onion}");
    assert_eq!(provider.listening(), [onion.parse::<Multiaddr>().unwrap()], "it listens on nothing else");
    if !wait(Duration::from_secs(300), || tor_connected(&provider)).await {
        let t = provider.status().transport.tor.unwrap();
        eprintln!(
            "SKIPPED: Tor did not connect from this machine in 300 s ({}%: {}; {})",
            t.percent,
            t.progress,
            t.blocked.unwrap_or_default()
        );
        provider.stop().await;
        return;
    }
    let provider_tor = Duration::from_millis(provider.status().transport.tor.unwrap().connected_ms.unwrap());
    eprintln!("provider: Tor connected in {}", ms(provider_tor));
    // The descriptor must reach the directories before anyone can dial it.
    let mut said = String::new();
    let published = wait(Duration::from_secs(600), || {
        let t = provider.status().transport;
        let now = format!("{:?} {:?}", t.onion_state, t.onion_problem);
        if now != said {
            eprintln!("provider: onion service {now} at {}", ms(started.elapsed()));
            said = now;
        }
        t.onion_state.as_deref().is_some_and(|s| s == "running" || s == "degraded-reachable")
    })
    .await;
    assert!(published, "the onion service never ran: {:?}", provider.status().transport);
    eprintln!("provider: onion service running {} after the start", ms(started.elapsed()));
    // Its document gives the onion address alone.
    let doc = provider.status().providers.into_iter().find(|p| p.this_computer);
    assert_eq!(doc.map(|d| d.addresses), Some(vec![onion.clone()]));

    // Listed by its onion address alone, as a provider record's contact
    // gives it: the onion service's key proves the service.
    let contact: Multiaddr = onion.parse().unwrap();
    let mut onion_dials = Vec::new();
    let mut requesters = Vec::new();
    for name in ["requester-1", "requester-2"] {
        let begun = Instant::now();
        let r = start(Transport::Tor, false, vec![contact.clone()], Some(folder(name))).await;
        assert!(r.status().transport.onion.is_none(), "a requester runs no onion service");
        assert!(wait(Duration::from_secs(300), || tor_connected(&r)).await, "{name}'s Tor never connected");
        let tor = begun.elapsed();
        assert!(wait_for_peer(name, &r, Duration::from_secs(300)).await, "{name} never reached the provider");
        let dial = begun.elapsed() - tor;
        eprintln!("{name}: Tor connected in {}, then the onion connection took {}", ms(tor), ms(dial));
        onion_dials.push(dial);
        let peer = r.status().peers.into_iter().next().unwrap();
        assert_eq!(peer.peer_id, provider.peer_id().to_string());
        assert!(peer.address.as_deref().is_some_and(|a| a.starts_with("/onion3/")), "{peer:?}");
        assert!(wait(Duration::from_secs(60), || r.models().iter().any(|g| g.name == "m")).await, "no offer");
        requesters.push(r);
    }
    // The provider sees no address for either requester: an onion client
    // has none.
    let peers = provider.status().peers;
    assert_eq!(peers.len(), 2, "{peers:?}");
    for p in peers {
        assert_eq!(p.address, None, "{p:?}");
    }
    let (tor_first, tor_whole) = warm(&requesters[0]).await;
    // libp2p's ping measures a round trip every 15 s.
    let rtt = |n: &Net| n.status().peers.first().and_then(|p| p.rtt_ms);
    assert!(wait(Duration::from_secs(60), || rtt(&requesters[0]).is_some()).await, "no ping over Tor");
    let mut tor_rtts = Vec::new();
    for _ in 0..4 {
        tor_rtts.extend(rtt(&requesters[0]).map(Duration::from_millis));
        tokio::time::sleep(Duration::from_secs(16)).await;
    }

    // The same over a direct connection on loopback.
    let direct_provider = start(Transport::Direct, false, vec![], None).await;
    serve(&direct_provider);
    // A requester that connects before the provider has signed its document
    // gets none, and asks again only after listed.rs's 30 s retry.
    assert!(wait(Duration::from_secs(30), || direct_provider.serving()).await, "the direct provider never served");
    let a = direct_provider.listening().into_iter().next().unwrap();
    let direct_contact: Multiaddr = format!("{a}/p2p/{}", direct_provider.peer_id()).parse().unwrap();
    let begun = Instant::now();
    let direct = start(Transport::Direct, false, vec![direct_contact], None).await;
    assert!(wait(Duration::from_secs(30), || !direct.status().peers.is_empty()).await);
    let direct_dial = begun.elapsed();
    assert!(wait(Duration::from_secs(30), || direct.models().iter().any(|g| g.name == "m")).await);
    let (direct_first, direct_whole) = warm(&direct).await;
    assert!(wait(Duration::from_secs(30), || rtt(&direct).is_some()).await, "no ping on loopback");
    let direct_rtt = Duration::from_millis(rtt(&direct).unwrap());

    eprintln!(
        "connection: onion {:?} beside direct {}",
        onion_dials.iter().map(|d| ms(*d)).collect::<Vec<_>>(),
        ms(direct_dial)
    );
    eprintln!(
        "first token, median of 5 warm requests: onion {} beside direct {}; added {}",
        ms(median(tor_first.clone())),
        ms(median(direct_first.clone())),
        ms(median(tor_first.clone()).saturating_sub(median(direct_first.clone())))
    );
    eprintln!("whole reply, median of 5: onion {} beside direct {}", ms(median(tor_whole)), ms(median(direct_whole)));
    eprintln!("each onion first token: {:?}", tor_first.iter().map(|d| ms(*d)).collect::<Vec<_>>());
    eprintln!(
        "ping round trip: onion {:?} beside direct {}",
        tor_rtts.iter().map(|d| ms(*d)).collect::<Vec<_>>(),
        ms(direct_rtt)
    );
    for n in requesters.iter().chain([&provider, &direct, &direct_provider]) {
        n.stop().await;
    }
}
