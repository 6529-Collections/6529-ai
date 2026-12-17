//! Computers on localhost ports, in one process: providers with a fake engine
//! that streams tokens, and requesters that route to the providers they
//! list.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ai_keys::serving::ServingKey;
use ai_keys::Address;
use ai_net::call::MAX_STREAMED_BYTES;
use ai_net::doc::{model_id, DocModel, ModelManifest, Offer, ProviderDoc};
use ai_net::frames::{DocsAnswer, Frame, Open, QuoteAnswer, MAX_OPEN_BYTES, MAX_PROVIDER_FRAME};
use ai_net::grant::{sign_for_tests, GrantProof};
use ai_net::pq_noise::Security;
use ai_net::signed::{hex32, Signed};
use ai_net::sources::{entry_key, ListSource};
use ai_net::status::{ListedState, ListedView};
use ai_net::{
    Call, ChatEvent, ChatOptions, Engine, Keypair, Net, NetConfig, NetworkId, OfferedModel, Piece, Pieces, Policy,
    ProviderEntry, ProviderSetup, Providers, Source, Timing, Usage,
};
use libp2p::Multiaddr;
use serde_json::{json, Value};

/// An engine that streams `tokens` pieces, `name0 name1 ...`, one every
/// `delay`, and hangs for good before piece `hang_at` when set. A request's
/// `max_tokens` makes it fewer.
#[derive(Clone)]
struct Fake {
    name: &'static str,
    tokens: usize,
    hang_at: Option<usize>,
    delay: Duration,
    /// Before the first piece, on top of `delay`.
    first_delay: Duration,
    seen: Arc<Mutex<Vec<Value>>>,
}

impl Fake {
    fn new(name: &'static str) -> Fake {
        Fake {
            name,
            tokens: 6,
            hang_at: None,
            delay: Duration::from_millis(20),
            first_delay: Duration::ZERO,
            seen: Arc::default(),
        }
    }

    fn requests(&self) -> Vec<Value> {
        self.seen.lock().unwrap().clone()
    }
}

impl Engine for Fake {
    fn run(&self, _model: &str, call: Call) -> Pieces {
        let tokens = call.request["max_tokens"].as_u64().map_or(self.tokens, |m| self.tokens.min(m as usize));
        self.seen.lock().unwrap().push(call.request);
        let (tx, mut rx) = tokio::sync::mpsc::channel(16);
        let me = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(me.first_delay).await;
            for i in 0..tokens {
                if me.hang_at == Some(i) {
                    std::future::pending::<()>().await;
                }
                tokio::time::sleep(me.delay).await;
                let piece = Piece::Text { text: format!("{}{i} ", me.name), reasoning: String::new() };
                if tx.send(Ok(piece)).await.is_err() {
                    return;
                }
            }
            let usage = Usage { prompt_tokens: 5, completion_tokens: tokens as u64 };
            let _ = tx.send(Ok(Piece::Done { usage: Some(usage), finish: "stop".into() })).await;
        });
        Box::pin(futures::stream::poll_fn(move |cx| rx.poll_recv(cx)))
    }
}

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
        last_stall: Duration::from_secs(3),
        body_floor: Duration::from_secs(4),
        last_body: Duration::from_secs(4),
        identify: Duration::from_secs(30),
    }
}

fn net() -> NetworkId {
    NetworkId::new("6529-ai-test-net").unwrap()
}

async fn start(policy: Policy, providers: Vec<Multiaddr>, quic: bool) -> Net {
    start_with(policy, providers.into_iter().map(ProviderEntry::at).collect(), quic, timing()).await
}

async fn start_with(policy: Policy, providers: Vec<ProviderEntry>, quic: bool, timing: Timing) -> Net {
    start_as(policy, providers, quic, timing, true, Keypair::generate_ed25519()).await
}

/// A computer that speaks as 0.1.0-rc.10 does: no `/6529/ai/3/infer`.
async fn start_classical(providers: Vec<Multiaddr>) -> Net {
    start_as(
        Policy::default(),
        providers.into_iter().map(ProviderEntry::at).collect(),
        false,
        timing(),
        false,
        Keypair::generate_ed25519(),
    )
    .await
}

async fn start_as(
    policy: Policy,
    providers: Vec<ProviderEntry>,
    quic: bool,
    timing: Timing,
    post_quantum: bool,
    peer_key: Keypair,
) -> Net {
    let listen = if quic { "/ip4/127.0.0.1/udp/0/quic-v1" } else { "/ip4/127.0.0.1/tcp/0" };
    Net::start(NetConfig {
        network: net(),
        listen: vec![listen.parse().unwrap()],
        announce: vec![],
        providers,
        peer_key,
        policy,
        prove_account: true,
        timing,
        software: "6529-ai/test".into(),
        data_dir: None,
        dialing: ai_net::Dialing::DIRECT,
        onion_service: false,
        dial_private_addrs: true,
        post_quantum,
    })
    .await
    .unwrap()
}

/// A computer's address with its peer ID.
fn addr_of(n: &Net) -> Multiaddr {
    format!("{}/p2p/{}", contact_of(n), n.peer_id()).parse().unwrap()
}

/// A computer's address alone, as a provider record's contact gives it.
fn contact_of(n: &Net) -> Multiaddr {
    n.listening().into_iter().next().expect("listening")
}

fn the_model() -> [u8; 32] {
    model_id(&ModelManifest {
        id: "m".into(),
        engine: "llama-cpp".into(),
        files: vec![("m.gguf".into(), "ab".repeat(32), 1000)],
        upstream: None,
    })
}

/// An account: its wallet secret, and a serving key the account's
/// authorization lists.
struct Account {
    key: Arc<ServingKey>,
    grant: GrantProof,
}

fn account(wallet: u8, key: u8) -> Account {
    let key = Arc::new(ServingKey::from_secret([key; 32]));
    let grant = sign_for_tests(&[wallet; 32], &net(), 1, &[key.public()]).unwrap();
    Account { key, grant }
}

fn serve(n: &Net, a: &Account, engine: &Fake) {
    serve_with(n, a, Arc::new(engine.clone()));
}

fn serve_with(n: &Net, a: &Account, engine: Arc<dyn Engine>) {
    n.set_provider(Some(ProviderSetup {
        key: a.key.clone(),
        grant: a.grant.clone(),
        models: vec![OfferedModel {
            name: "m".into(),
            model_id: the_model(),
            class: "float".into(),
            modality: "chat".into(),
            max_context: 4096,
        }],
        upstreams: vec![],
        engine,
    }));
}

/// Waits until `n` sees `want` providers of the model.
async fn wait_for_providers(n: &Net, want: usize) {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let got = n.models().iter().find(|g| g.name == "m").map_or(0, |g| g.providers);
        if got >= want {
            return;
        }
        assert!(Instant::now() < deadline, "saw {got} providers of m, not {want}: {:#?}", n.status());
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Waits until each of `n`'s listed providers passes `done`, and returns
/// them.
async fn wait_listed(n: &Net, done: impl Fn(&ListedView) -> bool) -> Vec<ListedView> {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let listed = n.status().listed;
        if listed.iter().all(&done) {
            return listed;
        }
        assert!(Instant::now() < deadline, "the listed providers: {listed:#?}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// A document `key` signed under `grant`, naming `peer`, with the model.
fn doc_for(key: &ServingKey, grant: &GrantProof, peer: &libp2p::PeerId, n: &Net) -> Signed<ProviderDoc> {
    let now = ai_net::now_ms();
    let body = ProviderDoc {
        version: now,
        expires: now + 600_000,
        grant: grant.clone(),
        peer: peer.to_string(),
        addrs: vec![],
        offers: vec!["inference".into()],
        ipfs_addrs: vec![],
        isolation: Default::default(),
        models: vec![DocModel { name: "m".into(), model_id: hex32(&the_model()), class: "float".into() }],
        upstreams: vec![],
        require_account: false,
        software: "6529-ai/test".into(),
    };
    Signed::sign(body, key, n.network()).unwrap()
}

/// A standing offer of the model, signed by `key`.
fn offer_for(key: &ServingKey, account: &str, peer: &libp2p::PeerId, n: &Net) -> Signed<Offer> {
    let now = ai_net::now_ms();
    let body = Offer {
        account: account.into(),
        peer: peer.to_string(),
        model: "m".into(),
        model_id: hex32(&the_model()),
        class: "float".into(),
        modality: "chat".into(),
        max_context: 0,
        max_concurrent: 1,
        ttft_p95_ms: 0,
        tokens_per_sec: 0,
        require_account: false,
        issued: now,
        valid_until: now + 600_000,
        price_in_per_m: None,
        price_out_per_m: None,
    };
    Signed::sign(body, key, n.network()).unwrap()
}

fn request() -> Value {
    json!({"model": "m", "messages": [{"role": "user", "content": "hi"}], "max_tokens": 16})
}

/// Every event of a routed request, with the text put together.
async fn collect(mut rx: tokio::sync::mpsc::Receiver<ChatEvent>) -> (Vec<ChatEvent>, String) {
    let mut events = Vec::new();
    let mut text = String::new();
    while let Some(e) = tokio::time::timeout(Duration::from_secs(30), rx.recv()).await.expect("an event in 30 s") {
        if let ChatEvent::Delta { text: t, .. } = &e {
            text.push_str(t);
        }
        let end = matches!(e, ChatEvent::Done { .. } | ChatEvent::Failed { .. });
        events.push(e);
        if end {
            break;
        }
    }
    (events, text)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_requester_routes_to_the_providers_it_lists() {
    let (pa, pb) = (account(0x11, 1), account(0x22, 2));
    let (ea, eb) = (Fake::new("a"), Fake::new("b"));
    // Two providers with no list, which serve all the same; the second
    // listens on QUIC, so both transports carry requests.
    let p1 = start(Policy::default(), vec![], false).await;
    serve(&p1, &pa, &ea);
    let p2 = start(Policy::default(), vec![], true).await;
    serve(&p2, &pb, &eb);
    // The first is listed by its address alone, as a provider record's
    // contact gives it; the second with its peer ID.
    let r = start(Policy::default(), vec![contact_of(&p1), addr_of(&p2)], false).await;
    wait_for_providers(&r, 2).await;
    let listed = wait_listed(&r, |l| l.state == ListedState::Reached).await;
    // A provider shows as reached once its document is kept, and the fetch
    // that kept it is noted with it.
    assert!(listed.iter().all(|l| l.problem.is_none() && l.fetched.is_some()), "{listed:#?}");
    let peers: Vec<Option<String>> = listed.iter().map(|l| l.peer_id.clone()).collect();
    assert_eq!(peers, [Some(p1.peer_id().to_string()), Some(p2.peer_id().to_string())], "the peers that answered");
    assert_eq!(listed[0].contact, [contact_of(&p1).to_string()]);
    assert_eq!(
        (listed[0].account.as_deref(), listed[0].models.as_slice()),
        (Some(pa.grant.account.as_str()), &["m".to_string()][..])
    );
    assert!(p1.status().listed.is_empty() && p2.status().listed.is_empty(), "a provider needs no list");

    let models = r.models();
    assert_eq!(models.len(), 1);
    assert!(models[0].id.starts_with("m@"), "{}", models[0].id);
    for pin in [p1.peer_id(), p2.peer_id()] {
        let (group, rx) = r.chat("m", request(), ChatOptions { pin: Some(pin), ..ChatOptions::default() }).unwrap();
        assert_eq!(group.model_id, the_model());
        let (events, text) = collect(rx).await;
        let ChatEvent::Provider { peer, account, continued, .. } = &events[0] else { panic!("{events:?}") };
        assert_eq!(*peer, pin);
        assert!(!continued);
        let (want_account, name) = if pin == p1.peer_id() { (&pa, "a") } else { (&pb, "b") };
        assert_eq!(account.to_string(), want_account.grant.account);
        assert_eq!(text, format!("{name}0 {name}1 {name}2 {name}3 {name}4 {name}5 "));
        let Some(ChatEvent::Done { usage, finish, receipts, unverified: None, typed }) = events.last() else {
            panic!("{events:?}")
        };
        assert_eq!((usage.completion_tokens, finish.as_str()), (6, "stop"));
        assert_eq!(receipts.len(), 1);
        assert_eq!(receipts[0].verify(r.network()).unwrap(), want_account.key.public(), "signed by its serving key");
        let [ai_net::Typed::Kept(t)] = typed.as_slice() else { panic!("{typed:?}") };
        assert!(t.verify(&want_account.key.public(), r.network().id()), "a typed receipt, signed by the serving key");
    }
    // The provider got the request with its own model name and no x6529.
    assert_eq!(ea.requests()[0]["model"], "m");
    assert_eq!(ea.requests()[0]["stream"], true);
    // By ID, and a quote.
    let id = r.models()[0].id.clone();
    let (_, rx) = r.chat(&id, request(), ChatOptions::default()).unwrap();
    assert!(matches!(collect(rx).await.0.last(), Some(ChatEvent::Done { .. })));
    match r.quote(p2.peer_id(), Some(the_model())).await.unwrap() {
        QuoteAnswer::Offers { offers, .. } => {
            assert_eq!(offers.len(), 1);
            assert_eq!(offers[0].body.peer, p2.peer_id().to_string());
        }
        other => panic!("{other:?}"),
    }
    assert!(r.chat("nope", request(), ChatOptions::default()).is_err(), "a model nobody offers");
    let s1 = p1.status();
    let s2 = p2.status();
    assert_eq!(s1.counts.served + s2.counts.served, 3);
    assert_eq!(r.status().counts.sent, 3);
    assert_eq!(r.status().providers.len(), 2);
    assert!(s1.providers.iter().all(|p| p.this_computer), "a computer with no list holds only its own document");
    for n in [r, p2, p1] {
        n.stop().await;
    }
}

/// The providers list follows its sources while the host runs: a provider
/// the page adds is dialed and used with no restart, its round trip shows,
/// a provider the page removes loses its document and gets no new request,
/// and once back on the list it is used again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_providers_list_follows_its_sources_while_the_host_runs() {
    let (pa, pb) = (account(0x11, 41), account(0x22, 42));
    let (ea, eb) = (Fake::new("a"), Fake::new("b"));
    let p1 = start(Policy::default(), vec![], false).await;
    serve(&p1, &pa, &ea);
    let p2 = start(Policy::default(), vec![], true).await;
    serve(&p2, &pb, &eb);
    // The config lists the first provider, and the page none yet.
    let first = ProviderEntry::at(contact_of(&p1));
    let r = Arc::new(start(Policy::default(), vec![contact_of(&p1)], false).await);
    let config = ListSource::new(Source::Config, vec![first.clone()]);
    let page = ListSource::new(Source::Page, vec![]);
    let providers = Providers::new(vec![config, page.clone()], BTreeSet::new());
    let follow = tokio::spawn(providers.clone().follow(r.clone()));
    wait_for_providers(&r, 1).await;

    page.set(vec![ProviderEntry::at(addr_of(&p2))]);
    wait_for_providers(&r, 2).await;
    let s = r.status();
    assert_eq!(s.listed.iter().map(|l| l.source).collect::<Vec<_>>(), [Source::Config, Source::Page]);
    let counts: Vec<(Source, u32)> = s.sources.iter().map(|v| (v.source, v.entries)).collect();
    assert_eq!(counts, [(Source::Config, 1), (Source::Page, 1)]);
    assert_eq!(s.listed[1].key, p2.peer_id().to_string(), "a contact with a peer ID is named by it");
    let (_, rx) = r.chat("m", request(), ChatOptions { pin: Some(p2.peer_id()), ..ChatOptions::default() }).unwrap();
    assert_eq!(collect(rx).await.1, "b0 b1 b2 b3 b4 b5 ");
    // libp2p's ping gives each reached provider a round trip.
    let listed = wait_listed(&r, |l| l.rtt_ms.is_some()).await;
    assert!(listed.iter().all(|l| l.state == ListedState::Reached), "{listed:#?}");

    providers.set_removed([entry_key(&first)].into());
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let s = r.status();
        let held = s.providers.iter().any(|p| p.peer_id == p1.peer_id().to_string());
        if s.listed.len() == 1 && !held {
            assert_eq!(s.sources[0].removed, 1);
            break;
        }
        assert!(Instant::now() < deadline, "the removed provider stays: {s:#?}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let served_before = ea.requests().len();
    for _ in 0..3 {
        let (_, rx) = r.chat("m", request(), ChatOptions::default()).unwrap();
        assert_eq!(collect(rx).await.1, "b0 b1 b2 b3 b4 b5 ");
    }
    assert_eq!(ea.requests().len(), served_before, "no new request goes to the removed provider");
    assert_eq!(r.models()[0].providers, 1);

    // Back on the list, it is used again, with no restart.
    providers.set_removed(BTreeSet::new());
    wait_for_providers(&r, 2).await;
    follow.abort();
    for n in [p2, p1] {
        n.stop().await;
    }
    r.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_second_computer_of_the_account_learns_its_authorization_from_the_first() {
    // The account's wallet signed, on the first computer, an authorization
    // that lists both computers' keys. The second holds none of its own.
    let (first_key, second_key) = (Arc::new(ServingKey::from_secret([31; 32])), ServingKey::from_secret([32; 32]));
    let grant = sign_for_tests(&[0x77; 32], &net(), 2, &[first_key.public(), second_key.public()]).unwrap();
    let first = start(Policy::default(), vec![], false).await;
    serve(&first, &Account { key: first_key, grant: grant.clone() }, &Fake::new("f"));
    let second = start(Policy::default(), vec![contact_of(&first)], false).await;
    let unlisted = start(Policy::default(), vec![], false).await;
    let deadline = Instant::now() + Duration::from_secs(30);
    while second.grant_listing(&second_key.public()).is_none() {
        assert!(Instant::now() < deadline, "the second computer never learned it: {:#?}", second.status().listed);
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(second.grant_listing(&second_key.public()), Some(grant));
    assert_eq!(second.grant_listing(&ServingKey::from_secret([99; 32]).public()), None);
    assert_eq!(unlisted.grant_listing(&second_key.public()), None, "a computer that doesn't list the first");
    for n in [unlisted, second, first] {
        n.stop().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_request_fails_over_between_two_listed_providers() {
    let (pa, pb) = (account(0x11, 3), account(0x22, 4));
    // The first provider stops answering after 3 tokens, and then drops
    // off the network.
    let ea = Fake { hang_at: Some(3), ..Fake::new("a") };
    let eb = Fake::new("b");
    let hub = start(Policy::default(), vec![], false).await;
    serve(&hub, &pb, &eb);
    let p1 = start(Policy::default(), vec![], false).await;
    serve(&p1, &pa, &ea);
    let r = start(Policy::default(), vec![addr_of(&hub), contact_of(&p1)], false).await;
    wait_for_providers(&r, 2).await;

    let (_, mut rx) =
        r.chat("m", request(), ChatOptions { pin: Some(p1.peer_id()), ..ChatOptions::default() }).unwrap();
    let mut events = Vec::new();
    let mut text = String::new();
    while text.len() < "a0 a1 a2 ".len() {
        let e = tokio::time::timeout(Duration::from_secs(10), rx.recv()).await.unwrap().unwrap();
        if let ChatEvent::Delta { text: t, .. } = &e {
            text.push_str(t);
        }
        events.push(e);
    }
    assert_eq!(text, "a0 a1 a2 ");
    p1.stop().await;
    let (rest, more) = collect(rx).await;
    events.extend(rest);
    text.push_str(&more);
    let providers: Vec<(libp2p::PeerId, bool)> = events
        .iter()
        .filter_map(|e| match e {
            ChatEvent::Provider { peer, continued, .. } => Some((*peer, *continued)),
            _ => None,
        })
        .collect();
    assert_eq!(providers, vec![(p1.peer_id(), false), (hub.peer_id(), true)], "{events:?}");
    assert_eq!(text, "a0 a1 a2 b0 b1 b2 b3 b4 b5 ");
    assert!(matches!(events.last(), Some(ChatEvent::Done { .. })), "{events:?}");
    // The second provider got the reply so far as the assistant's message.
    let sent = eb.requests().pop().unwrap();
    let last = sent["messages"].as_array().unwrap().last().unwrap().clone();
    assert_eq!(last, json!({"role": "assistant", "content": "a0 a1 a2 "}));
    assert_eq!(r.status().counts.failovers, 1);

    // The provider that dropped off is still in the book until its offer
    // expires, and the list shows that no connection is up.
    let gone = Some(p1.peer_id().to_string());
    let listed = wait_listed(&r, |l| l.peer_id != gone || l.state == ListedState::Unreached).await;
    assert_eq!((listed[0].state, listed[1].models.as_slice()), (ListedState::Reached, &["m".to_string()][..]));

    // A provider that stalls without dropping is left after the stall time.
    let ec = Fake { hang_at: Some(2), ..Fake::new("c") };
    let p3 = start(Policy::default(), vec![], false).await;
    serve(&p3, &account(0x33, 5), &ec);
    let r2 = start(Policy::default(), vec![contact_of(&p3), contact_of(&hub)], false).await;
    wait_for_providers(&r2, 2).await;
    let (_, rx) = r2.chat("m", request(), ChatOptions { pin: Some(p3.peer_id()), ..ChatOptions::default() }).unwrap();
    let (events, text) = collect(rx).await;
    assert_eq!(text, "c0 c1 b0 b1 b2 b3 b4 b5 ", "{events:?}");
    for n in [r2, r, p3, hub] {
        n.stop().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_provider_hands_out_only_its_own_document() {
    // The first provider lists the second, so it holds the second's
    // document; a requester that lists only the first never gets it.
    let (pa, pb) = (account(0x11, 14), account(0x22, 15));
    let second = start(Policy::default(), vec![], false).await;
    serve(&second, &pb, &Fake::new("b"));
    let first = start(Policy::default(), vec![contact_of(&second)], false).await;
    serve(&first, &pa, &Fake::new("a"));
    wait_for_providers(&first, 1).await;
    // The model list can show the second provider before the status does.
    let deadline = Instant::now() + Duration::from_secs(30);
    while first.status().providers.len() < 2 {
        assert!(Instant::now() < deadline, "its own and the second's: {:#?}", first.status().providers);
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(first.status().providers.len(), 2, "its own and the second's");
    let r = start(Policy::default(), vec![contact_of(&first)], false).await;
    wait_for_providers(&r, 1).await;
    // Two rounds of the requester's refresh, 2 s each.
    tokio::time::sleep(Duration::from_secs(5)).await;
    let s = r.status();
    assert_eq!(s.providers.len(), 1, "{:#?}", s.providers);
    assert_eq!(s.providers[0].peer_id, first.peer_id().to_string());
    assert_eq!(r.models()[0].providers, 1);
    let (_, rx) =
        r.chat("m", request(), ChatOptions { pin: Some(second.peer_id()), ..ChatOptions::default() }).unwrap();
    let ChatEvent::Provider { peer, .. } = collect(rx).await.0.remove(0) else { panic!("no provider") };
    assert_eq!(peer, first.peer_id(), "the pin names a provider this computer doesn't hold");
    for n in [r, first, second] {
        n.stop().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_document_that_fails_the_lists_checks_is_refused() {
    let good = account(0x11, 16);
    let stranger = libp2p::identity::Keypair::generate_ed25519().public().to_peer_id();
    // One answers with a valid document that names another peer, with its
    // offer.
    let liar = start(Policy::default(), vec![], false).await;
    let doc = doc_for(&good.key, &good.grant, &stranger, &liar);
    let offer = offer_for(&good.key, &good.grant.account, &stranger, &liar);
    liar.answer_docs_with(Some(DocsAnswer { doc: Some(doc), offers: vec![offer] }));
    // One with an authorization changed after the wallet signed it: its
    // signature recovers to another address.
    let forger = start(Policy::default(), vec![], false).await;
    let key = ServingKey::from_secret([7; 32]);
    let mut forged = sign_for_tests(&[0x44; 32], &net(), 1, &[ServingKey::from_secret([8; 32]).public()]).unwrap();
    forged.keys = vec![ai_keys::hex::encode0x(&key.public())];
    forger.answer_docs_with(Some(DocsAnswer {
        doc: Some(doc_for(&key, &forged, &forger.peer_id(), &forger)),
        offers: vec![],
    }));
    // One that serves for its own account, listed under another.
    let honest = start(Policy::default(), vec![], false).await;
    serve(&honest, &good, &Fake::new("h"));
    let elsewhere = ProviderEntry { account: Some(Address([0x42; 20])), ..ProviderEntry::at(contact_of(&honest)) };
    // One whose document is signed by a key the provider's record wouldn't
    // list as active.
    let rotated = start(Policy::default(), vec![], false).await;
    let other = account(0x55, 17);
    serve(&rotated, &other, &Fake::new("o"));
    let inactive = ProviderEntry { keys: vec![[9; 32]], ..ProviderEntry::at(contact_of(&rotated)) };
    // One whose document passes every other check, and is larger than any
    // a provider signs.
    let bloated = start(Policy::default(), vec![], false).await;
    let big = account(0x66, 18);
    let mut body = doc_for(&big.key, &big.grant, &bloated.peer_id(), &bloated).body;
    body.models = (0..64u8)
        .map(|i| DocModel { name: format!("{i:0>128}"), model_id: hex32(&[i; 32]), class: "float".into() })
        .collect();
    body.addrs = (0..16).map(|i| format!("/dns4/{}{i:0>3}.example/tcp/4529", "a".repeat(200))).collect();
    let signed = Signed::sign(body, &big.key, bloated.network()).unwrap();
    assert!(serde_json::to_vec(&signed).unwrap().len() > ai_net::MAX_DOC_BYTES);
    ai_net::doc::check_doc(&signed, bloated.network(), ai_net::now_ms()).expect("every other check passes");
    bloated.answer_docs_with(Some(DocsAnswer { doc: Some(signed), offers: vec![] }));
    let entries = vec![
        ProviderEntry::at(contact_of(&liar)),
        ProviderEntry::at(addr_of(&forger)),
        elsewhere,
        inactive,
        ProviderEntry::at(addr_of(&bloated)),
    ];
    let r = start_with(Policy::default(), entries, false, timing()).await;
    // A provider that hasn't signed its document yet says it serves none.
    let refused = |l: &ListedView| l.problem.as_deref().is_some_and(|p| !p.contains("serves no provider document"));
    let listed = wait_listed(&r, refused).await;
    let problems: Vec<String> = listed.iter().map(|l| l.problem.clone().unwrap()).collect();
    assert!(problems[0].contains(&format!("a document for peer \"{stranger}\"")), "{}", problems[0]);
    assert!(problems[1].contains("its document is refused") && problems[1].contains("recovers to"), "{}", problems[1]);
    assert!(problems[2].contains("the list names 0x4242"), "{}", problems[2]);
    assert!(problems[3].contains("not among the provider's active keys"), "{}", problems[3]);
    assert!(problems[4].contains(&format!("over the {} a provider signs", ai_net::MAX_DOC_BYTES)), "{}", problems[4]);
    assert!(listed.iter().all(|l| l.state == ListedState::Connected), "{listed:#?}");
    let s = r.status();
    assert!(s.providers.is_empty() && r.models().is_empty(), "{:#?}", s.providers);
    // Listed as it is, the honest one is taken.
    let fair = start(Policy::default(), vec![contact_of(&honest)], false).await;
    wait_for_providers(&fair, 1).await;
    for n in [fair, r, bloated, rotated, honest, forger, liar] {
        n.stop().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_denied_account_is_refused() {
    let provider = account(0x11, 9);
    let denied = account(0x55, 10);
    let allowed = account(0x66, 11);
    let denied_address = Address::parse(&denied.grant.account).unwrap();
    let policy = Policy { require_account: true, deny_accounts: [denied_address].into(), ..Policy::default() };
    let p = start(policy, vec![], false).await;
    serve(&p, &provider, &Fake::new("p"));
    let mut requesters = Vec::new();
    for who in [Some(&denied), Some(&allowed), None] {
        let r = start(Policy::default(), vec![addr_of(&p)], false).await;
        r.set_identity(who.map(|a| (a.key.clone(), a.grant.clone())));
        wait_for_providers(&r, 1).await;
        requesters.push(r);
    }
    let mut outcomes = Vec::new();
    for r in &requesters {
        let (_, rx) = r.chat("m", request(), ChatOptions::default()).unwrap();
        outcomes.push(collect(rx).await.0.pop().unwrap());
    }
    match &outcomes[0] {
        ChatEvent::Failed { code, message } => {
            assert_eq!(*code, "provider_refused");
            assert!(message.contains(&format!("doesn't serve {}", denied.grant.account)), "{message}");
        }
        other => panic!("the denied account was served: {other:?}"),
    }
    assert!(matches!(outcomes[1], ChatEvent::Done { .. }), "{:?}", outcomes[1]);
    match &outcomes[2] {
        ChatEvent::Failed { message, .. } => assert!(message.contains("prove their account"), "{message}"),
        other => panic!("a requester without an account was served: {other:?}"),
    }
    assert_eq!(p.status().counts.refused, 2);
    assert_eq!(p.status().counts.served, 1);
    for r in requesters {
        r.stop().await;
    }
    p.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn computers_on_another_network_are_dropped() {
    let other = Net::start(NetConfig {
        network: NetworkId::new("another-net").unwrap(),
        listen: vec!["/ip4/127.0.0.1/tcp/0".parse().unwrap()],
        announce: vec![],
        providers: vec![],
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
    .unwrap();
    serve(&other, &account(0x11, 12), &Fake::new("o"));
    let a = start(Policy::default(), vec![contact_of(&other)], false).await;
    let listed = wait_listed(&a, |l| l.problem.as_deref().is_some_and(|p| p.contains("another network"))).await;
    assert_ne!(listed[0].state, ListedState::Reached);
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(a.status().providers.is_empty(), "a document from another network");
    assert!(a.models().is_empty());
    other.stop().await;
    a.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_slow_provider_left_alone_gets_to_finish() {
    // The only provider takes longer to its first token, and between
    // tokens, than the limits that move a request on. With nobody to move
    // on to, the requester waits up to the longer limits instead.
    let slow = Fake {
        tokens: 3,
        delay: Duration::from_millis(900),
        first_delay: Duration::from_millis(1500),
        ..Fake::new("s")
    };
    let short = Timing {
        first_token_floor: Duration::from_millis(500),
        stall: Duration::from_millis(400),
        last_first_token: Duration::from_secs(10),
        last_stall: Duration::from_secs(5),
        ..timing()
    };
    let p = start_with(Policy::default(), vec![], false, short.clone()).await;
    serve(&p, &account(0x11, 13), &slow);
    let r = start_with(Policy::default(), vec![ProviderEntry::at(addr_of(&p))], false, short).await;
    wait_for_providers(&r, 1).await;
    let (_, rx) = r.chat("m", request(), ChatOptions::default()).unwrap();
    let (events, text) = collect(rx).await;
    assert_eq!(text, "s0 s1 s2 ", "{events:?}");
    assert!(matches!(events.last(), Some(ChatEvent::Done { .. })));
    r.stop().await;
    p.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_provider_slow_to_accept_is_left_for_another_and_waited_for_alone() {
    // The provider answers `open` after longer than `accept`, as over a Tor
    // circuit whose round trip takes seconds. With another provider to try,
    // the requester moves on; with none, it waits, since giving up would
    // only end the request.
    let t = Timing { last_first_token: Duration::from_secs(10), ..timing() };
    let slow = start_with(Policy::default(), vec![], false, t.clone()).await;
    serve(&slow, &account(0x11, 15), &Fake::new("s"));
    slow.delay_accepted_by(Duration::from_secs(4));
    let quick = start_with(Policy::default(), vec![], false, t.clone()).await;
    serve(&quick, &account(0x22, 16), &Fake::new("q"));
    let both = vec![ProviderEntry::at(addr_of(&slow)), ProviderEntry::at(addr_of(&quick))];
    let r = start_with(Policy::default(), both, false, t.clone()).await;
    wait_for_providers(&r, 2).await;
    let (_, rx) = r.chat("m", request(), ChatOptions { pin: Some(slow.peer_id()), ..ChatOptions::default() }).unwrap();
    let (events, text) = collect(rx).await;
    assert_eq!(text, "q0 q1 q2 q3 q4 q5 ", "left after accept, 3 s: {events:?}");

    let alone = start_with(Policy::default(), vec![ProviderEntry::at(addr_of(&slow))], false, t).await;
    wait_for_providers(&alone, 1).await;
    let began = Instant::now();
    let (_, rx) = alone.chat("m", request(), ChatOptions::default()).unwrap();
    let (events, text) = collect(rx).await;
    assert_eq!(text, "s0 s1 s2 s3 s4 s5 ", "the lone provider served: {events:?}");
    assert!(began.elapsed() >= Duration::from_secs(4), "it waited for the late accepted");
    for n in [alone, r, quick, slow] {
        n.stop().await;
    }
}

/// An engine that streams pieces of 8 KiB as fast as it can, for good,
/// counts those taken, and notes when nobody takes them any more.
#[derive(Default)]
struct Endless {
    stopped: Arc<AtomicBool>,
    sent: Arc<AtomicUsize>,
}

impl Engine for Endless {
    fn run(&self, _model: &str, _call: Call) -> Pieces {
        let (tx, rx) = tokio::sync::mpsc::channel(16);
        let (stopped, sent) = (self.stopped.clone(), self.sent.clone());
        tokio::spawn(async move {
            let piece = "x".repeat(8 << 10);
            loop {
                if tx.send(Ok(Piece::Text { text: piece.clone(), reasoning: String::new() })).await.is_err() {
                    stopped.store(true, Ordering::SeqCst);
                    return;
                }
                sent.fetch_add(1, Ordering::SeqCst);
            }
        });
        ai_net::pieces_from(rx)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_reply_that_streams_without_end_stops_at_the_requesters_bound() {
    let stopped = Arc::new(AtomicBool::new(false));
    let p = start(Policy::default(), vec![], false).await;
    serve_with(&p, &account(0x11, 43), Arc::new(Endless { stopped: stopped.clone(), ..Endless::default() }));
    let r = start(Policy::default(), vec![addr_of(&p)], false).await;
    wait_for_providers(&r, 1).await;
    let (_, mut rx) = r.chat("m", request(), ChatOptions::default()).unwrap();
    let mut got = 0usize;
    let end = loop {
        match tokio::time::timeout(Duration::from_secs(30), rx.recv()).await.expect("an event in 30 s") {
            Some(ChatEvent::Delta { text, .. }) => {
                got += text.len();
                assert!(got <= MAX_STREAMED_BYTES, "the caller got {got} bytes, past the bound");
            }
            Some(ChatEvent::Provider { .. }) => {}
            Some(e) => break e,
            None => panic!("the request ended without a last event"),
        }
    };
    match &end {
        ChatEvent::Failed { code, message } => {
            assert_eq!(*code, "no_provider");
            assert!(message.contains(&format!("a streamed reply of over {MAX_STREAMED_BYTES} bytes")), "{message}");
        }
        other => panic!("an endless reply ended with {other:?}"),
    }
    assert!(got > MAX_STREAMED_BYTES - (256 << 10), "the caller got the reply up to the bound, {got} bytes");
    // The provider hears the cancel, and stops its engine.
    let deadline = Instant::now() + Duration::from_secs(10);
    while !stopped.load(Ordering::SeqCst) {
        assert!(Instant::now() < deadline, "the provider's engine still streams");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    r.stop().await;
    p.stop().await;
}

/// The account's wallet signs a second authorization, which leaves the
/// first computer's key out. Once a provider learns of it, here from the
/// proof the account's second computer sends, it refuses the first key and
/// ends the request that key's proof opened.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_key_a_newer_authorization_leaves_out_is_refused_and_its_request_ends() {
    let wallet = [0x78; 32];
    let (old_key, new_key) = (Arc::new(ServingKey::from_secret([44; 32])), Arc::new(ServingKey::from_secret([45; 32])));
    let first = sign_for_tests(&wallet, &net(), 1, &[old_key.public()]).unwrap();
    let second = sign_for_tests(&wallet, &net(), 2, &[new_key.public()]).unwrap();
    let slow = Fake { tokens: 1000, delay: Duration::from_millis(50), ..Fake::new("p") };
    let p = start(Policy { require_account: true, ..Policy::default() }, vec![], false).await;
    serve(&p, &account(0x11, 46), &slow);
    let old = start(Policy::default(), vec![addr_of(&p)], false).await;
    old.set_identity(Some((old_key, first)));
    let new = start(Policy::default(), vec![addr_of(&p)], false).await;
    new.set_identity(Some((new_key, second)));
    wait_for_providers(&old, 1).await;
    wait_for_providers(&new, 1).await;

    // The old key's long request runs.
    let long = json!({"model": "m", "messages": [{"role": "user", "content": "hi"}], "max_tokens": 1000});
    let (_, mut running) = old.chat("m", long, ChatOptions::default()).unwrap();
    loop {
        match tokio::time::timeout(Duration::from_secs(30), running.recv()).await.expect("an event in 30 s") {
            Some(ChatEvent::Delta { .. }) => break,
            Some(ChatEvent::Provider { .. }) => {}
            other => panic!("the old key's request didn't start: {other:?}"),
        }
    }
    // The second computer's request carries the newer authorization.
    let (_, rx) = new.chat("m", request(), ChatOptions::default()).unwrap();
    let (events, _) = collect(rx).await;
    assert!(matches!(events.last(), Some(ChatEvent::Done { .. })), "{events:?}");
    // The running request ends, long before its 1000 tokens.
    let (events, _) = collect(running).await;
    match events.last() {
        Some(ChatEvent::Failed { message, .. }) => {
            assert!(message.contains("the account proof no longer counts"), "{message}");
            assert!(message.contains("authorization 2 of"), "{message}");
        }
        other => panic!("the old key's request ran on: {other:?}"),
    }
    // A new request by the old key is refused.
    let (_, rx) = old.chat("m", request(), ChatOptions::default()).unwrap();
    match collect(rx).await.0.last() {
        Some(ChatEvent::Failed { code, message }) => {
            assert_eq!(*code, "provider_refused");
            assert!(message.contains("leaves this key out"), "{message}");
        }
        other => panic!("the old key was served: {other:?}"),
    }
    for n in [old, new, p] {
        n.stop().await;
    }
}

/// A requester stops reading, so the provider's stream runs out of room
/// and its write waits, then cancels and closes its side. The provider
/// leaves the write that waits, and its engine stops.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_provider_stops_when_a_requester_that_stopped_reading_cancels() {
    let engine = Endless::default();
    let (stopped, sent) = (engine.stopped.clone(), engine.sent.clone());
    let p = start(Policy::default(), vec![], false).await;
    serve_with(&p, &account(0x11, 47), Arc::new(engine));
    let r = start(Policy::default(), vec![addr_of(&p)], false).await;
    wait_for_providers(&r, 1).await;
    let mut s = r.raw_stream(p.peer_id(), "/6529/ai/1/infer").await.unwrap();
    let open = Open {
        version: 1,
        request_id: hex32(&[1; 32]),
        model_id: hex32(&the_model()),
        route: Default::default(),
        request: request(),
        salt_in: hex32(&[2; 32]),
        salt_out: hex32(&[3; 32]),
        requester: None,
        voucher: None,
        pq_key: None,
    };
    ai_net::wire::write_frame(&mut s, &Frame::Open(Box::new(open)), MAX_OPEN_BYTES).await.unwrap();
    let accepted: Frame = ai_net::wire::read_frame(&mut s, MAX_PROVIDER_FRAME).await.unwrap();
    assert!(matches!(accepted, Frame::Accepted { .. }), "{accepted:?}");
    // Nothing more is read: once the stream has no room, the provider's
    // write waits, and its engine stops being taken from.
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut last = 0;
    loop {
        tokio::time::sleep(Duration::from_millis(500)).await;
        let now = sent.load(Ordering::SeqCst);
        if now == last {
            break;
        }
        assert!(Instant::now() < deadline, "the provider still sends, {now} pieces");
        last = now;
    }
    ai_net::wire::write_frame(&mut s, &Frame::Cancel { reason: "enough".into() }, 4096).await.unwrap();
    futures::AsyncWriteExt::close(&mut s).await.unwrap();
    drop(s);
    let deadline = Instant::now() + Duration::from_secs(10);
    while !stopped.load(Ordering::SeqCst) {
        assert!(Instant::now() < deadline, "the provider's engine still waits, after {last} pieces");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    r.stop().await;
    p.stop().await;
}

/// The typed receipt of each event list's `Done`, by what came of it.
fn typed_of(events: &[ChatEvent]) -> Vec<ai_net::Typed> {
    match events.last() {
        Some(ChatEvent::Done { typed, .. }) => typed.clone(),
        other => panic!("{other:?}"),
    }
}

/// Waits until `n`'s receipt counts pass `done`.
async fn wait_receipts(n: &Net, done: impl Fn(&ai_net::status::ReceiptsView) -> bool) -> ai_net::status::ReceiptsView {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let r = n.status().receipts;
        if done(&r) {
            return r;
        }
        assert!(Instant::now() < deadline, "the receipt counts: {r:#?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Two requests to a provider on /6529/ai/2/infer: each comes with a typed
/// receipt that the requester checks, keeps and acknowledges, the second
/// chained to the first on the same tab, with an opening voucher for 0
/// each. After the hour, the provider signs its leaf and each receipt's
/// path to it checks.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn typed_receipts_come_with_vouchers_chain_on_a_tab_and_reach_their_leaf() {
    let p = start(Policy::default(), vec![], false).await;
    let pa = account(0x21, 61);
    serve(&p, &pa, &Fake::new("a"));
    let r = start(Policy::default(), vec![addr_of(&p)], false).await;
    wait_for_providers(&r, 1).await;
    let mut kept = Vec::new();
    for i in 0..2u64 {
        let (_, rx) = r.chat("m", request(), ChatOptions::default()).unwrap();
        let (events, text) = collect(rx).await;
        assert_eq!(text, "a0 a1 a2 a3 a4 a5 ");
        let typed = typed_of(&events);
        let [ai_net::Typed::Kept(t)] = typed.as_slice() else { panic!("{events:?}") };
        kept.push(*t.clone());
        // The provider takes the ack before the next request's opening
        // voucher, whose seq would make the ack a stale one.
        wait_receipts(&p, |x| x.acks == i + 1).await;
    }
    let (one, two) = (&kept[0].receipt, &kept[1].receipt);
    assert_ne!(one.channel_id, [0; 32], "on a tab");
    assert_eq!(one.channel_id, two.channel_id, "the same tab for the next request");
    assert_eq!(one.prev_receipt, [0; 32]);
    assert_eq!(two.prev_receipt, one.digest(r.network().id()), "chained to the first");
    assert_eq!((two.n_out, two.n_in, two.charge, two.cumulative), (6, 5, 0, 0), "six tokens out, nothing charged");
    assert_eq!(two.provider[12..], ai_keys::Address::parse(&pa.grant.account).unwrap().0[..]);
    let seen = wait_receipts(&p, |x| x.acks == 2).await;
    assert_eq!((seen.signed, seen.vouchers_taken, seen.vouchers_refused, seen.tabs), (2, 2, 0, 1), "{seen:#?}");
    let held = r.status().receipts;
    assert_eq!((held.held, held.without, held.unchecked), (2, 0, 0), "{held:#?}");
    let listed = r.receipts(10);
    assert_eq!(listed.len(), 2);
    assert!(listed.iter().all(|v| v.status == "held" && v.route.as_deref() == Some("chat/completions")), "{listed:#?}");
    // An hour and more later: the provider signs the hour's leaf, and the
    // requester asks for each receipt's path and finds it under the leaf.
    let later = ai_net::now_ms() + 2 * 3_600_000;
    p.receipt_work_at(later).await;
    r.receipt_work_at(later).await;
    let after = r.status().receipts;
    assert_eq!((after.included, after.held, after.paths_asked), (2, 0, 2), "{after:#?}");
    assert_eq!(p.status().receipts.paths_answered, 2);
    for n in [r, p] {
        n.stop().await;
    }
}

/// The same peer and serving key can return without the old free tab.
/// The requester checks and acknowledges both receipts on the first try.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_restarted_provider_gets_a_new_free_tab() {
    let key = Keypair::generate_ed25519();
    let account = account(0x21, 61);
    let engine = Fake::new("a");
    let r = start(Policy::default(), vec![], false).await;
    let mut tabs = Vec::new();
    for peer_key in [key.clone(), key] {
        let p = start_as(Policy::default(), vec![], false, timing(), true, peer_key).await;
        serve(&p, &account, &engine);
        r.set_providers(vec![(ProviderEntry::at(addr_of(&p)), Source::Config)], vec![]).unwrap();
        let listed = wait_listed(&r, |l| l.state == ListedState::Reached && l.fetched.is_some()).await;
        assert_eq!(listed.len(), 1);
        wait_for_providers(&r, 1).await;

        let (_, rx) = r.chat("m", request(), ChatOptions::default()).unwrap();
        let (events, _) = collect(rx).await;
        let typed = typed_of(&events);
        let [ai_net::Typed::Kept(t)] = typed.as_slice() else { panic!("{events:?}") };
        assert_ne!(t.receipt.channel_id, [0; 32]);
        assert_eq!(t.receipt.prev_receipt, [0; 32]);
        assert_eq!((t.receipt.charge, t.receipt.cumulative), (0, 0));
        tabs.push(t.receipt.channel_id);
        let seen = wait_receipts(&p, |x| x.acks == 1).await;
        assert_eq!((seen.signed, seen.vouchers_taken, seen.vouchers_refused), (1, 1, 0));
        p.stop().await;
        wait_listed(&r, |l| l.state == ListedState::Unreached).await;
    }
    assert_ne!(tabs[0], tabs[1]);
    assert_eq!(engine.requests().len(), 2);
    assert_eq!(r.receipts(10).len(), 2);
    assert_eq!(r.status().receipts.unchecked, 0);
    r.stop().await;
}

/// A requester that opens /6529/ai/1/infer, as 0.1.0-rc.9.1 does, is
/// served as before, with the JSON receipt and no typed one, and the
/// requester records the request as served without one.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_requester_on_the_first_protocol_is_served_and_records_no_typed_receipt() {
    let p = start(Policy::default(), vec![], false).await;
    serve(&p, &account(0x23, 63), &Fake::new("a"));
    let r = start(Policy::default(), vec![addr_of(&p)], false).await;
    wait_for_providers(&r, 1).await;
    r.speak_v1_only(true);
    let (_, rx) = r.chat("m", request(), ChatOptions::default()).unwrap();
    let (events, text) = collect(rx).await;
    assert_eq!(text, "a0 a1 a2 a3 a4 a5 ");
    let Some(ChatEvent::Done { receipts, unverified: None, .. }) = events.last() else { panic!("{events:?}") };
    assert_eq!(receipts.len(), 1, "the JSON receipt still comes");
    let typed = typed_of(&events);
    let [ai_net::Typed::Without(why)] = typed.as_slice() else { panic!("{events:?}") };
    assert!(why.contains("/6529/ai/1/infer only"), "{why}");
    let held = r.status().receipts;
    assert_eq!((held.held, held.without), (0, 1), "{held:#?}");
    assert_eq!(r.receipts(5)[0].status, "without");
    let seen = p.status().receipts;
    assert_eq!((seen.signed, seen.vouchers_taken), (0, 0), "{seen:#?}");
    for n in [r, p] {
        n.stop().await;
    }
}

/// Two requests between computers that both offer `/6529/ai/3/infer`: each
/// typed receipt carries the serving key's ML-DSA-65 signature, which the
/// requester checks and keeps beside the Ed25519 one, with the key's
/// binding. The page lists both receipts as post-quantum.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn typed_receipts_carry_an_ml_dsa_signature_between_computers_that_offer_it() {
    let p = start(Policy::default(), vec![], false).await;
    let pa = account(0x31, 71);
    serve(&p, &pa, &Fake::new("a"));
    let r = start(Policy::default(), vec![addr_of(&p)], false).await;
    wait_for_providers(&r, 1).await;
    for n in 1..=2u64 {
        let (_, rx) = r.chat("m", request(), ChatOptions::default()).unwrap();
        let (events, text) = collect(rx).await;
        assert_eq!(text, "a0 a1 a2 a3 a4 a5 ");
        let typed = typed_of(&events);
        let [ai_net::Typed::Kept(_)] = typed.as_slice() else { panic!("{events:?}") };
        let seen = wait_receipts(&p, |x| x.acks == n).await;
        assert_eq!((seen.signed, seen.pq_signed), (n, n), "{seen:#?}");
    }
    let held = r.status().receipts;
    assert_eq!((held.held, held.post_quantum, held.unchecked), (2, 2, 0), "{held:#?}");
    let list = r.receipts(5);
    assert!(list.iter().all(|v| v.post_quantum), "{list:#?}");
    let pq = ai_receipts::pq::PqKey::of(&pa.key).unwrap();
    for v in &list {
        let d = ai_net::signed::parse32(v.digest.as_deref().unwrap()).unwrap();
        let h = r.receipt(&d).unwrap();
        let sig = h.pq.expect("an ML-DSA signature");
        assert_eq!(sig.key_id, pq.id(), "the provider's serving key's own ML-DSA key");
        assert!(ai_receipts::pq::verify_receipt(pq.public(), &h.receipt.receipt, net().id(), &sig.sig));
    }
    for n in [r, p] {
        n.stop().await;
    }
}

/// Mixed versions, both ways. A provider that speaks as 0.1.0-rc.10 does
/// serves a requester that offers `/6529/ai/3/infer` on `/6529/ai/2/infer`,
/// and the requester keeps its Ed25519-only receipt as classical. A
/// requester that speaks as 0.1.0-rc.10 does is served on `/6529/ai/2/infer`
/// by a provider that offers more, and gets no ML-DSA signature.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn computers_of_mixed_versions_keep_classical_receipts_both_ways() {
    let old = start_classical(vec![]).await;
    serve(&old, &account(0x32, 72), &Fake::new("a"));
    let new = start(Policy::default(), vec![addr_of(&old)], false).await;
    wait_for_providers(&new, 1).await;
    let (_, rx) = new.chat("m", request(), ChatOptions::default()).unwrap();
    let (events, text) = collect(rx).await;
    assert_eq!(text, "a0 a1 a2 a3 a4 a5 ");
    let typed = typed_of(&events);
    let [ai_net::Typed::Kept(_)] = typed.as_slice() else { panic!("{events:?}") };
    let held = new.status().receipts;
    assert_eq!((held.held, held.post_quantum), (1, 0), "{held:#?}");
    assert!(!new.receipts(1)[0].post_quantum);
    let seen = wait_receipts(&old, |x| x.acks == 1).await;
    assert_eq!((seen.signed, seen.pq_signed), (1, 0), "{seen:#?}");
    for n in [new, old] {
        n.stop().await;
    }

    let p = start(Policy::default(), vec![], false).await;
    serve(&p, &account(0x33, 73), &Fake::new("b"));
    let r = start_classical(vec![addr_of(&p)]).await;
    wait_for_providers(&r, 1).await;
    let (_, rx) = r.chat("m", request(), ChatOptions::default()).unwrap();
    let (events, text) = collect(rx).await;
    assert_eq!(text, "b0 b1 b2 b3 b4 b5 ");
    let typed = typed_of(&events);
    let [ai_net::Typed::Kept(_)] = typed.as_slice() else { panic!("{events:?}") };
    assert_eq!(r.status().receipts.post_quantum, 0);
    let seen = wait_receipts(&p, |x| x.acks == 1).await;
    assert_eq!((seen.signed, seen.pq_signed), (1, 0), "{seen:#?}");
    for n in [r, p] {
        n.stop().await;
    }
}

/// An ML-DSA signature that doesn't check: the reply still reaches the
/// caller, and the requester records the receipt as unchecked, as it does
/// one whose Ed25519 signature fails.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_receipt_whose_ml_dsa_signature_doesnt_check_is_recorded_unchecked() {
    let p = start(Policy::default(), vec![], false).await;
    serve(&p, &account(0x34, 74), &Fake::new("a"));
    let r = start(Policy::default(), vec![addr_of(&p)], false).await;
    wait_for_providers(&r, 1).await;
    p.sign_wrong_pq_receipts(true);
    let (_, rx) = r.chat("m", request(), ChatOptions::default()).unwrap();
    let (events, text) = collect(rx).await;
    assert_eq!(text, "a0 a1 a2 a3 a4 a5 ", "the reply still comes");
    let typed = typed_of(&events);
    let [ai_net::Typed::Unchecked(why)] = typed.as_slice() else { panic!("{events:?}") };
    assert!(why.contains("ML-DSA signature doesn't check"), "{why}");
    let held = r.status().receipts;
    assert_eq!((held.held, held.unchecked), (0, 1), "{held:#?}");
    for n in [r, p] {
        n.stop().await;
    }
}

/// What secures each of `n`'s connections to `peer`.
fn security_to(n: &Net, peer: &libp2p::PeerId) -> Vec<Option<Security>> {
    let peers = n.status().peers;
    peers
        .iter()
        .find(|v| v.peer_id == peer.to_string())
        .map_or_else(Vec::new, |v| v.connections.iter().map(|c| c.security).collect())
}

/// Waits until `n` has a connection to `peer`, and returns what secures
/// each one.
async fn wait_security(n: &Net, peer: &libp2p::PeerId) -> Vec<Option<Security>> {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let s = security_to(n, peer);
        if !s.is_empty() {
            return s;
        }
        assert!(Instant::now() < deadline, "no connection to {peer}: {:#?}", n.status().peers);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Two computers that offer the hybrid handshake connect with X25519 and
/// ML-KEM-768, and both say so. With a computer that speaks as
/// 0.1.0-rc.10 does, either way round, they settle on libp2p's Noise, and
/// requests are served as before.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn connections_are_hybrid_where_both_offer_it_and_noise_otherwise() {
    let p = start(Policy::default(), vec![], false).await;
    serve(&p, &account(0x35, 75), &Fake::new("a"));
    let r = start(Policy::default(), vec![addr_of(&p)], false).await;
    wait_for_providers(&r, 1).await;
    assert_eq!(wait_security(&r, &p.peer_id()).await, vec![Some(Security::Hybrid)]);
    assert_eq!(wait_security(&p, &r.peer_id()).await, vec![Some(Security::Hybrid)]);
    let view = r.status().peers.into_iter().find(|v| v.peer_id == p.peer_id().to_string()).unwrap();
    let c = &view.connections[0];
    assert!(c.post_quantum && !c.inbound, "{c:?}");
    assert_eq!(c.key_exchange.as_deref(), Some("X25519 and ML-KEM-768 (Noise)"));
    let (_, rx) = r.chat("m", request(), ChatOptions::default()).unwrap();
    assert_eq!(collect(rx).await.1, "a0 a1 a2 a3 a4 a5 ");

    // A requester that speaks as 0.1.0-rc.10 does.
    let old = start_classical(vec![addr_of(&p)]).await;
    wait_for_providers(&old, 1).await;
    assert_eq!(wait_security(&old, &p.peer_id()).await, vec![Some(Security::Classical)]);
    assert_eq!(wait_security(&p, &old.peer_id()).await, vec![Some(Security::Classical)]);
    let (_, rx) = old.chat("m", request(), ChatOptions::default()).unwrap();
    assert_eq!(collect(rx).await.1, "a0 a1 a2 a3 a4 a5 ");

    // A provider that speaks as 0.1.0-rc.10 does.
    let oldp = start_classical(vec![]).await;
    serve(&oldp, &account(0x36, 76), &Fake::new("b"));
    let r2 = start(Policy::default(), vec![addr_of(&oldp)], false).await;
    wait_for_providers(&r2, 1).await;
    assert_eq!(wait_security(&r2, &oldp.peer_id()).await, vec![Some(Security::Classical)]);
    let (_, rx) = r2.chat("m", request(), ChatOptions::default()).unwrap();
    assert_eq!(collect(rx).await.1, "b0 b1 b2 b3 b4 b5 ");
    for n in [r, old, r2, oldp, p] {
        n.stop().await;
    }
}

/// A computer whose identify lists the hybrid handshake, on a connection
/// that settled on `/noise` alone, as when someone between takes the
/// offer out: both sides close the connection once identify comes, so no
/// such connection stays up.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_connection_downgraded_to_noise_is_closed() {
    let p = start(Policy::default(), vec![], false).await;
    p.offer_hybrid(false);
    serve(&p, &account(0x37, 77), &Fake::new("a"));
    let r = start(Policy::default(), vec![addr_of(&p)], false).await;
    // A connection forms, settles on /noise, and is closed for it.
    let deadline = Instant::now() + Duration::from_secs(20);
    while r.status().counts.downgraded + p.status().counts.downgraded == 0 {
        assert!(Instant::now() < deadline, "no downgraded connection closed: {:#?}", r.status().peers);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let now = || std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;
    for _ in 0..20 {
        for (n, other) in [(&p, r.peer_id()), (&r, p.peer_id())] {
            for v in n.status().peers.iter().filter(|v| v.peer_id == other.to_string()) {
                for c in &v.connections {
                    assert_ne!(c.security, Some(Security::Hybrid), "{v:?}");
                    assert!(now().saturating_sub(c.since) < 1500, "a downgraded connection stays up: {v:?}");
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    // Offered again, the next connection is hybrid.
    p.offer_hybrid(true);
    assert_eq!(wait_security(&r, &p.peer_id()).await, vec![Some(Security::Hybrid)]);
    for n in [r, p] {
        n.stop().await;
    }
}

/// A receipt without its ML-DSA signature doesn't check on
/// `/6529/ai/3/infer`, nor on `/6529/ai/2/infer` from a serving key whose
/// ML-DSA key the requester holds: an Ed25519 forger would leave it out.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_receipt_without_its_ml_dsa_signature_is_unchecked_where_one_is_due() {
    let p = start(Policy::default(), vec![], false).await;
    serve(&p, &account(0x38, 78), &Fake::new("a"));
    let r = start(Policy::default(), vec![addr_of(&p)], false).await;
    wait_for_providers(&r, 1).await;
    let ask = |r: &Net| r.chat("m", request(), ChatOptions::default()).unwrap().1;
    // The first receipt binds the provider's ML-DSA key.
    let typed = typed_of(&collect(ask(&r)).await.0);
    let [ai_net::Typed::Kept(_)] = typed.as_slice() else { panic!("{typed:?}") };
    p.omit_pq_signatures(true);
    let (events, text) = collect(ask(&r)).await;
    assert_eq!(text, "a0 a1 a2 a3 a4 a5 ", "the reply still comes");
    let typed = typed_of(&events);
    let [ai_net::Typed::Unchecked(why)] = typed.as_slice() else { panic!("{events:?}") };
    assert!(why.contains("no ML-DSA signature on /6529/ai/3/infer"), "{why}");
    // On /6529/ai/2/infer, where no ML-DSA signature comes: the binding held
    // still asks for one.
    r.speak_v2_at_most(true);
    let typed = typed_of(&collect(ask(&r)).await.0);
    let [ai_net::Typed::Unchecked(why)] = typed.as_slice() else { panic!("{typed:?}") };
    assert!(why.contains("whose ML-DSA key this computer holds"), "{why}");
    let held = r.status().receipts;
    assert_eq!((held.held, held.post_quantum, held.unchecked), (1, 1, 2), "{held:#?}");
    for n in [r, p] {
        n.stop().await;
    }
}

/// A typed receipt over another output: the reply reaches the caller, the
/// requester records the receipt as unchecked and sends no ack, and its
/// next request starts a new tab.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_typed_receipt_that_doesnt_check_is_recorded_and_its_tab_dropped() {
    let p = start(Policy::default(), vec![], false).await;
    serve(&p, &account(0x24, 64), &Fake::new("a"));
    let r = start(Policy::default(), vec![addr_of(&p)], false).await;
    wait_for_providers(&r, 1).await;
    p.sign_wrong_typed_receipts(true);
    let (_, rx) = r.chat("m", request(), ChatOptions::default()).unwrap();
    let (events, text) = collect(rx).await;
    assert_eq!(text, "a0 a1 a2 a3 a4 a5 ", "the reply still comes");
    let typed = typed_of(&events);
    let [ai_net::Typed::Unchecked(why)] = typed.as_slice() else { panic!("{events:?}") };
    assert!(why.contains("output commitment"), "{why}");
    let held = r.status().receipts;
    assert_eq!((held.held, held.unchecked), (0, 1), "{held:#?}");
    p.sign_wrong_typed_receipts(false);
    let (_, rx) = r.chat("m", request(), ChatOptions::default()).unwrap();
    let (events, _) = collect(rx).await;
    let typed = typed_of(&events);
    let [ai_net::Typed::Kept(t)] = typed.as_slice() else { panic!("{events:?}") };
    assert_eq!(t.receipt.prev_receipt, [0; 32], "a new tab, whose first receipt follows none");
    let seen = wait_receipts(&p, |x| x.acks == 1).await;
    assert_eq!((seen.signed, seen.tabs), (2, 2), "{seen:#?}");
    for n in [r, p] {
        n.stop().await;
    }
}

/// A requester the provider refuses, here past its requests a minute,
/// leaves the provider's tabs as they were: the opening voucher reaches
/// the tabs only once the request is admitted.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_refused_requesters_voucher_adds_no_tab() {
    let p = start(Policy { requests_per_minute: 1, ..Policy::default() }, vec![], false).await;
    serve(&p, &account(0x25, 65), &Fake::new("a"));
    let r = start(Policy::default(), vec![addr_of(&p)], false).await;
    wait_for_providers(&r, 1).await;
    let (_, rx) = r.chat("m", request(), ChatOptions::default()).unwrap();
    let (events, _) = collect(rx).await;
    assert!(matches!(events.last(), Some(ChatEvent::Done { .. })), "{events:?}");
    let seen = wait_receipts(&p, |x| x.acks == 1).await;
    assert_eq!(seen.tabs, 1);
    for _ in 0..3 {
        let (_, rx) = r.chat("m", request(), ChatOptions::default()).unwrap();
        let (events, _) = collect(rx).await;
        let Some(ChatEvent::Failed { code, .. }) = events.last() else { panic!("{events:?}") };
        assert_eq!(*code, "provider_refused");
    }
    let seen = p.status().receipts;
    assert_eq!((seen.tabs, seen.vouchers_taken, seen.vouchers_refused), (1, 1, 0), "{seen:#?}");
    for n in [r, p] {
        n.stop().await;
    }
}

/// One chain channel both sides see, as the service's channel book would
/// give it: the requester pays on it, the provider reads it, and each keeps
/// its progress here.
struct OneChannel {
    channel: ai_net::tabs::ChainChannel,
    /// The provider's wallet secret, which signs its closes.
    provider_wallet: [u8; 32],
    st: Mutex<ChannelSt>,
    /// The chain's clock, Unix ms; while 0, this computer's less `lag_ms`.
    chain_now: AtomicU64,
    lag_ms: u64,
    /// The newest block time the requester read, which its vouchers carry;
    /// the chain's clock while 0.
    issued_at: AtomicU64,
    /// How far past its view of the chain's time the provider takes a
    /// voucher's date.
    ahead_ms: u64,
}

impl OneChannel {
    fn new(channel: ai_net::tabs::ChainChannel, provider_wallet: [u8; 32], chain_now: u64) -> OneChannel {
        OneChannel {
            channel,
            provider_wallet,
            st: Mutex::default(),
            chain_now: AtomicU64::new(chain_now),
            lag_ms: 0,
            issued_at: AtomicU64::new(0),
            ahead_ms: ai_pay::tab::ISSUED_AHEAD_MS,
        }
    }
}

#[derive(Default)]
struct ChannelSt {
    payer: ai_pay::tab::Progress,
    provider: ai_pay::tab::Progress,
    best: Option<ai_pay::tab::SignedVoucher>,
    close: Option<(ai_pay::messages::AiChannelClose, Vec<u8>)>,
}

impl ai_net::tabs::Channels for OneChannel {
    fn payer_channel(
        &self,
        provider: &[u8; 32],
        payer: Option<&[u8; 32]>,
        _now: u64,
    ) -> Option<(ai_net::tabs::ChainChannel, ai_pay::tab::Progress)> {
        (*provider == self.channel.provider && payer.is_none_or(|p| *p == self.channel.payer))
            .then(|| (self.channel.clone(), self.st.lock().unwrap().payer.clone()))
    }
    fn payer_progress(&self, _id: &[u8; 32], p: &ai_pay::tab::Progress) {
        self.st.lock().unwrap().payer = p.clone();
    }
    fn payer_close(&self, close: &ai_pay::messages::AiChannelClose, sig: &[u8]) {
        self.st.lock().unwrap().close = Some((close.clone(), sig.to_vec()));
    }
    fn provider_channel<'a>(
        &'a self,
        id: &'a [u8; 32],
    ) -> ai_net::services::BoxFuture<'a, Option<ai_net::tabs::ServedChannel>> {
        Box::pin(async move {
            let st = self.st.lock().unwrap();
            (*id == self.channel.channel_id).then(|| ai_net::tabs::ServedChannel {
                channel: self.channel.clone(),
                progress: st.provider.clone(),
                best: st.best.clone(),
                issued_ahead_ms: self.ahead_ms,
            })
        })
    }
    fn provider_progress(&self, _id: &[u8; 32], p: &ai_pay::tab::Progress, best: Option<&ai_pay::tab::SignedVoucher>) {
        let mut st = self.st.lock().unwrap();
        st.provider = p.clone();
        st.best = best.cloned();
    }
    fn provider_close(&self, close: &ai_pay::messages::AiChannelClose) -> Option<Vec<u8>> {
        ai_keys::eip712::sign(&self.provider_wallet, &close.digest(&self.channel.network_id)).ok().map(|s| s.to_vec())
    }
    fn chain_now_ms(&self) -> u64 {
        match self.chain_now.load(Ordering::Relaxed) {
            0 => ai_net::now_ms() - self.lag_ms,
            t => t,
        }
    }
    fn issued_at_ms(&self) -> u64 {
        match self.issued_at.load(Ordering::Relaxed) {
            0 => self.chain_now_ms(),
            t => t,
        }
    }
}

/// The provider's meter checks a chain channel's end date on the chain's
/// clock: past the end by it, a voucher is refused though this computer's
/// clock is still before the end.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_chain_channel_ends_by_the_chain_s_clock() {
    let p = start(Policy::default(), vec![], false).await;
    let pa = account(0x33, 73);
    let prices = ai_pay::tab::Prices { in_per_m: 1_000_000_000_000, out_per_m: 1_000_000_000_000_000 };
    p.set_prices(prices);
    serve(&p, &pa, &Fake::new("a"));
    let r = start(Policy::default(), vec![addr_of(&p)], false).await;
    let provider = Address::parse(&pa.grant.account).unwrap();
    let mut word = [0u8; 32];
    word[12..].copy_from_slice(&provider.0);
    let end = ai_net::now_ms() + 3_600_000;
    let one = Arc::new(OneChannel::new(
        ai_net::tabs::ChainChannel {
            network_id: [0xc5; 32],
            channel_id: [6; 32],
            payer: [0; 32],
            provider: word,
            deposited: 1_000_000_000_000_000_000,
            paid: 0,
            key: r.pay_key(),
            expires_at: end,
            settle_at: end + 3_600_000,
        },
        [0x33; 32],
        end + 1,
    ));
    p.set_channels(Some(one.clone()));
    r.set_channels(Some(one.clone()));
    wait_for_providers(&r, 1).await;
    let (_, rx) = r.chat("m", request(), ChatOptions::default()).unwrap();
    let (events, _) = collect(rx).await;
    assert!(!matches!(events.last(), Some(ChatEvent::Done { .. })), "served past the end: {events:?}");
    assert!(p.status().receipts.vouchers_refused >= 1);
    // Before the end by the chain's clock, the same channel pays.
    one.chain_now.store(end - 600_000, Ordering::Relaxed);
    let (_, rx) = r.chat("m", request(), ChatOptions::default()).unwrap();
    let (_, text) = collect(rx).await;
    assert_eq!(text, "a0 a1 a2 a3 a4 a5 ");
    for n in [r, p] {
        n.stop().await;
    }
}

/// A provider and a requester on a chain channel, the provider's word for
/// its account, and the channel's ID.
async fn chain_pair(wallet: u8, key: u8, id: u8) -> (Net, Net, ai_net::tabs::ChainChannel) {
    let p = start(Policy::default(), vec![], false).await;
    let pa = account(wallet, key);
    p.set_prices(ai_pay::tab::Prices { in_per_m: 1_000_000_000_000, out_per_m: 1_000_000_000_000_000 });
    serve(&p, &pa, &Fake::new("a"));
    let r = start(Policy::default(), vec![addr_of(&p)], false).await;
    let provider = Address::parse(&pa.grant.account).unwrap();
    let mut word = [0u8; 32];
    word[12..].copy_from_slice(&provider.0);
    let channel = ai_net::tabs::ChainChannel {
        network_id: [0xc6; 32],
        channel_id: [id; 32],
        payer: [0; 32],
        provider: word,
        deposited: 1_000_000_000_000_000_000,
        paid: 0,
        key: r.pay_key(),
        expires_at: 0,
        settle_at: 0,
    };
    (p, r, channel)
}

/// A test chain whose clock runs at 150 times real time, 34 hours behind
/// this computer's, with the provider's view of it a 5-minute slot behind
/// the newest block the requester read. The requester dates its vouchers
/// at that block, and the provider takes the first one, within 60 real
/// seconds at the chain's pace. Dated at this computer's clock, as
/// requesters dated them before, the provider refused it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_chain_clock_behind_this_computer_s_takes_the_first_voucher() {
    let (p, r, mut channel) = chain_pair(0x39, 79, 7).await;
    let newest = ai_net::now_ms() - 34 * 3_600_000;
    channel.expires_at = newest + 48 * 3_600_000;
    channel.settle_at = newest + 72 * 3_600_000;
    let one = Arc::new(OneChannel {
        issued_at: AtomicU64::new(newest),
        ahead_ms: 150 * ai_pay::tab::ISSUED_AHEAD_MS,
        ..OneChannel::new(channel, [0x39; 32], newest - 300_000)
    });
    p.set_channels(Some(one.clone()));
    r.set_channels(Some(one.clone()));
    wait_for_providers(&r, 1).await;
    let (_, rx) = r.chat("m", request(), ChatOptions::default()).unwrap();
    let (events, text) = collect(rx).await;
    assert!(matches!(events.last(), Some(ChatEvent::Done { .. })), "{events:?}");
    assert_eq!(text, "a0 a1 a2 a3 a4 a5 ");
    let seen = p.status().receipts;
    assert_eq!(seen.vouchers_refused, 0, "{seen:#?}");
    let best = one.st.lock().unwrap().best.clone().unwrap();
    assert_eq!(best.voucher.issued_at, newest, "dated at the requester's newest block");
    assert!(ai_pay::tab::claimable_at(best.voucher.issued_at, newest));
    for n in [r, p] {
        n.stop().await;
    }
}

/// A provider that refuses the opening voucher as dated past its view of
/// the chain's time gets the request once more, after the chain's time has
/// passed the voucher's date, and serves it then. Here the provider's view
/// runs 3 s behind the requester's newest block and takes no date past it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_voucher_refused_as_too_late_is_sent_once_more() {
    let (p, r, mut channel) = chain_pair(0x3a, 80, 8).await;
    channel.expires_at = ai_net::now_ms() + 3_600_000;
    channel.settle_at = ai_net::now_ms() + 7_200_000;
    let one = Arc::new(OneChannel { lag_ms: 3_000, ahead_ms: 0, ..OneChannel::new(channel.clone(), [0x3a; 32], 0) });
    p.set_channels(Some(one.clone()));
    r.set_channels(Some(one.clone()));
    wait_for_providers(&r, 1).await;
    one.issued_at.store(ai_net::now_ms(), Ordering::Relaxed);
    let began = Instant::now();
    let (_, rx) = r.chat("m", request(), ChatOptions::default()).unwrap();
    let (events, text) = collect(rx).await;
    assert!(matches!(events.last(), Some(ChatEvent::Done { .. })), "{events:?}");
    assert_eq!(text, "a0 a1 a2 a3 a4 a5 ");
    assert!(began.elapsed() >= Duration::from_secs(5), "it waited before the second try");
    let seen = p.status().receipts;
    assert_eq!(seen.vouchers_refused, 1, "{seen:#?}");
    // A provider whose view of the chain's time stays an hour behind
    // refuses the second try too, and the request ends there.
    let slow = Arc::new(OneChannel { lag_ms: 3_600_000, ahead_ms: 0, ..OneChannel::new(channel, [0x3a; 32], 0) });
    p.set_channels(Some(slow));
    let began = Instant::now();
    let (_, rx) = r.chat("m", request(), ChatOptions::default()).unwrap();
    let (events, _) = collect(rx).await;
    let Some(ChatEvent::Failed { message, .. }) = events.last() else { panic!("{events:?}") };
    assert!(message.contains(ai_pay::tab::DATED_AHEAD), "{message}");
    assert!(began.elapsed() >= Duration::from_secs(5));
    assert_eq!(p.status().receipts.vouchers_refused, 3, "two tries, not more");
    for n in [r, p] {
        n.stop().await;
    }
}

/// A priced model is paid on a chain channel: the offer names the price,
/// the vouchers carry real totals signed for the chain's network, the
/// receipt charges the request at the price, the provider keeps its best
/// voucher, and it signs a close at what it charged, which the requester
/// keeps. A requester with no channel is refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_priced_model_is_paid_on_a_chain_channel_and_the_provider_signs_a_close() {
    const CHAIN: [u8; 32] = [0xc4; 32];
    let p = start(Policy::default(), vec![], false).await;
    let pa = account(0x31, 71);
    let prices = ai_pay::tab::Prices { in_per_m: 1_000_000_000_000, out_per_m: 1_000_000_000_000_000 };
    p.set_prices(prices);
    serve(&p, &pa, &Fake::new("a"));
    let r = start(Policy::default(), vec![addr_of(&p)], false).await;
    let provider = Address::parse(&pa.grant.account).unwrap();
    let mut word = [0u8; 32];
    word[12..].copy_from_slice(&provider.0);
    let one = Arc::new(OneChannel::new(
        ai_net::tabs::ChainChannel {
            network_id: CHAIN,
            channel_id: [5; 32],
            payer: [0; 32],
            provider: word,
            deposited: 1_000_000_000_000_000_000,
            paid: 0,
            key: r.pay_key(),
            expires_at: ai_net::now_ms() + 3_600_000,
            settle_at: ai_net::now_ms() + 7_200_000,
        },
        [0x31; 32],
        0,
    ));
    p.set_channels(Some(one.clone()));
    wait_for_providers(&r, 1).await;
    let model = r.models().into_iter().find(|g| g.name == "m").unwrap();
    assert_eq!(model.prices, prices, "the offer names the price");
    // Without a channel, the priced model refuses the request.
    let (_, rx) = r.chat("m", request(), ChatOptions::default()).unwrap();
    let (events, _) = collect(rx).await;
    assert!(!matches!(events.last(), Some(ChatEvent::Done { .. })), "served unpaid: {events:?}");
    r.set_channels(Some(one.clone()));
    let (_, rx) = r.chat("m", request(), ChatOptions::default()).unwrap();
    let (events, text) = collect(rx).await;
    assert_eq!(text, "a0 a1 a2 a3 a4 a5 ");
    let typed = typed_of(&events);
    let [ai_net::Typed::Kept(t)] = typed.as_slice() else { panic!("{events:?}") };
    let x = &t.receipt;
    assert_eq!(x.channel_id, [5; 32], "on the chain's channel");
    let charge = prices.charge(u64::from(x.n_in), u64::from(x.n_out));
    assert!(charge > 0);
    assert_eq!((x.charge, x.cumulative, x.price_out_per_m), (charge, charge, prices.out_per_m));
    wait_receipts(&p, |c| c.acks == 1).await;
    let deadline = Instant::now() + Duration::from_secs(10);
    while one.st.lock().unwrap().close.is_none() {
        assert!(Instant::now() < deadline, "no close reached the requester");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    {
        let st = one.st.lock().unwrap();
        assert_eq!(st.payer.charged, charge, "the requester keeps what it was charged");
        assert!(st.payer.authorized >= charge);
        let best = st.best.as_ref().expect("the provider keeps its best voucher");
        assert_eq!(best.voucher.cumulative, st.payer.authorized, "the best voucher is the newest total");
        assert!(r.pay_key().verifies(&best.voucher.digest(&CHAIN), &best.sig), "signed for the chain's network");
        let (close, sig) = st.close.clone().unwrap();
        assert_eq!(
            (close.channel_id, close.final_paid),
            ([5; 32], st.payer.authorized),
            "a close at the newest voucher's total, which the provider claims"
        );
        let sig = <[u8; 65]>::try_from(sig.as_slice()).unwrap();
        assert_eq!(ai_keys::eip712::recover(&close.digest(&CHAIN), &sig).unwrap(), provider);
    }
    for n in [r, p] {
        n.stop().await;
    }
}
