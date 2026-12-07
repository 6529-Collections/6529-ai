//! The session, hold and egress protocols between computers on localhost
//! ports, in one process: a provider whose sessions, IPFS store and proxy
//! are stand-ins, and requesters that use them.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ai_keys::serving::ServingKey;
use ai_net::frames::RefuseCode;
use ai_net::grant::{sign_for_tests, GrantProof};
use ai_net::hold::HoldTamper;
use ai_net::services::BoxFuture;
use ai_net::{
    BoxIo, EgressError, EgressHost, Engine, HoldBlocks, HoldVerdict, Keypair, Net, NetConfig, NetServices, NetworkId,
    Pieces, Pipe, Policy, ProviderEntry, ProviderSetup, RemoteError, Requester, SessionCall, SessionError, SessionHost,
    Timing,
};
use ai_storage::dagpb::{PbLink, PbNode};
use ai_storage::MemoryBlocks;
use cid::Cid;
use libp2p::{Multiaddr, PeerId};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

fn timing() -> Timing {
    Timing {
        publish_every: Duration::from_secs(300),
        refresh: Duration::from_secs(2),
        connect: Duration::from_secs(5),
        ..Timing::default()
    }
}

fn services_net() -> NetworkId {
    NetworkId::new("6529-ai-test-services").unwrap()
}

async fn start(policy: Policy, providers: Vec<Multiaddr>) -> Net {
    start_in(policy, providers, None).await
}

/// A computer with a fresh peer key, whose data folder is `data_dir`, that
/// uses `providers`.
async fn start_in(policy: Policy, providers: Vec<Multiaddr>, data_dir: Option<PathBuf>) -> Net {
    start_dialing(policy, providers, data_dir, true).await
}

/// As `start_in`, dialing the loopback addresses of documents only when
/// `private` is set. Every computer in these tests is on loopback.
async fn start_dialing(policy: Policy, providers: Vec<Multiaddr>, data_dir: Option<PathBuf>, private: bool) -> Net {
    Net::start(NetConfig {
        network: services_net(),
        listen: vec!["/ip4/127.0.0.1/tcp/0".parse().unwrap()],
        announce: vec![],
        providers: providers.into_iter().map(ProviderEntry::at).collect(),
        peer_key: Keypair::generate_ed25519(),
        policy,
        prove_account: true,
        timing: timing(),
        software: "6529-ai/test".into(),
        data_dir,
        dialing: ai_net::Dialing::DIRECT,
        onion_service: false,
        dial_private_addrs: private,
        post_quantum: true,
    })
    .await
    .unwrap()
}

fn temp_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ai-net-services-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

/// The secret `keys/sessions.json` in `dir` holds for the session `id`.
fn secret_in(dir: &Path, id: &str) -> Option<[u8; 32]> {
    let text = std::fs::read_to_string(ai_net::session_secrets::path(dir)).ok()?;
    let v: Value = serde_json::from_str(&text).unwrap();
    let s = v["sessions"].as_array().unwrap().iter().find(|s| s["id"] == id)?;
    Some(ai_keys::hex::decode_fixed::<32>(s["secret"].as_str().unwrap()).unwrap())
}

fn not_found<T, E: std::borrow::Borrow<RemoteError>>(r: Result<T, E>) -> bool {
    matches!(r.as_ref().map_err(|e| e.borrow()), Err(RemoteError::Failed { code, .. }) if code == "not_found")
}

fn addr_of(n: &Net) -> Multiaddr {
    let a = n.listening().into_iter().next().expect("listening");
    format!("{a}/p2p/{}", n.peer_id()).parse().unwrap()
}

struct NoEngine;

impl Engine for NoEngine {
    fn run(&self, _: &str, _: ai_net::Call) -> Pieces {
        Box::pin(futures::stream::empty())
    }
}

fn account(wallet: u8, key: u8) -> (Arc<ServingKey>, GrantProof) {
    let key = Arc::new(ServingKey::from_secret([key; 32]));
    let grant = sign_for_tests(&[wallet; 32], &services_net(), 1, &[key.public()]).unwrap();
    (key, grant)
}

/// Serves no model, and `services`.
fn provide(n: &Net, services: NetServices) {
    let (key, grant) = account(0x51, 51);
    n.set_services(services);
    n.set_provider(Some(ProviderSetup { key, grant, models: vec![], upstreams: vec![], engine: Arc::new(NoEngine) }));
}

/// Waits until `n` holds a document that names `offer` from another
/// computer, and is connected to it.
async fn wait_for_offer(n: &Net, offer: &str) -> PeerId {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(p) = n.providers_offering(offer).into_iter().find(|p| p.connected) {
            return p.peer_id.parse().unwrap();
        }
        assert!(Instant::now() < deadline, "no provider of {offer}: {:#?}", n.status().providers);
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

// Sessions.

/// The SHA-256 of the checkpoint every suspend of the stand-in takes.
const FAKE_CHECKPOINT: &str = "cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd";

/// Sessions as a map: a start records the request, or resumes a suspended
/// session, exec echoes its argv, and every session's port is one echo
/// server.
#[derive(Default)]
struct FakeSessions {
    sessions: Mutex<BTreeMap<String, (String, Value)>>,
    echo: Mutex<Option<SocketAddr>>,
}

impl SessionHost for FakeSessions {
    fn call<'a>(&'a self, call: SessionCall, who: &'a Requester) -> BoxFuture<'a, Result<Value, SessionError>> {
        Box::pin(async move {
            let mut s = self.sessions.lock().unwrap();
            let missing = |id: &str| SessionError::new("not_found", format!("no session {id}"));
            match call {
                SessionCall::Start { id: Some(id), request } => {
                    if s.get(&id).is_some_and(|(state, _)| state == "running") {
                        return Err(SessionError::new("invalid_request", format!("a session {id} already runs")));
                    }
                    s.insert(id.clone(), ("running".into(), request.clone()));
                    Ok(json!({"id": id, "state": "running", "requester": who.describe(), "request": request}))
                }
                SessionCall::List { ids } => {
                    let of = |want: &str| -> Vec<Value> {
                        s.iter()
                            .filter(|(id, (state, _))| ids.contains(id) && state == want)
                            .map(|(id, (state, _))| json!({"id": id, "state": state}))
                            .collect()
                    };
                    Ok(json!({"sessions": of("running"), "suspended": of("suspended")}))
                }
                SessionCall::Get { id } => {
                    let (state, _) = s.get(&id).ok_or_else(|| missing(&id))?;
                    Ok(json!({"id": id, "state": state}))
                }
                SessionCall::Suspend { id } => {
                    let (state, _) = s.get_mut(&id).ok_or_else(|| missing(&id))?;
                    *state = "suspended".into();
                    Ok(json!({"id": id, "checkpoint": {"sha256": FAKE_CHECKPOINT}}))
                }
                SessionCall::Exec { id, request } => {
                    s.get(&id).ok_or_else(|| missing(&id))?;
                    let argv: Vec<String> = serde_json::from_value(request["argv"].clone()).unwrap_or_default();
                    Ok(json!({"code": 0, "stdout": argv.join(" "), "stderr": ""}))
                }
                SessionCall::Stop { id } => {
                    s.remove(&id).ok_or_else(|| missing(&id))?;
                    Ok(json!({"session": id, "run_ms": 1}))
                }
                other => Err(SessionError::new("not_supported", format!("{other:?}"))),
            }
        })
    }

    fn port<'a>(&'a self, id: &'a str, _port: u16) -> BoxFuture<'a, Result<SocketAddr, SessionError>> {
        Box::pin(async move {
            if !self.sessions.lock().unwrap().contains_key(id) {
                return Err(SessionError::new("not_found", format!("no session {id}")));
            }
            Ok(self.echo.lock().unwrap().expect("the echo server"))
        })
    }
}

async fn echo_server() -> SocketAddr {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = l.accept().await else { return };
            tokio::spawn(async move {
                let (mut r, mut w) = s.split();
                let _ = tokio::io::copy(&mut r, &mut w).await;
            });
        }
    });
    addr
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_session_is_started_run_and_stopped_from_another_computer() {
    let host = Arc::new(FakeSessions::default());
    *host.echo.lock().unwrap() = Some(echo_server().await);
    let provider = start(Policy::default(), vec![]).await;
    provide(
        &provider,
        NetServices { offers: vec!["vm".into()], sessions: Some(host.clone()), ..NetServices::default() },
    );
    let requester = start(Policy::default(), vec![addr_of(&provider)]).await;
    let p = wait_for_offer(&requester, "vm").await;
    assert!(requester.providers_offering("hosting").is_empty(), "the document names only the VM offer");

    let started = requester
        .session(p, SessionCall::Start { id: None, request: json!({"image": {"path": "base"}, "process": {}}) })
        .await
        .unwrap();
    let id = started["id"].as_str().unwrap().to_string();
    assert!(id.starts_with("n-") && id.len() == 34, "{id}: n- and 32 hex digits of the key's hash");
    assert!(started["requester"].as_str().unwrap().starts_with("peer "), "{started}");
    assert_eq!(requester.session_providers(), vec![p], "it holds the session's secret");

    let out = requester
        .session(p, SessionCall::Exec { id: id.clone(), request: json!({"argv": ["echo", "hi"]}) })
        .await
        .unwrap();
    assert_eq!(out["stdout"], "echo hi");
    assert_eq!(requester.session(p, SessionCall::Get { id: id.clone() }).await.unwrap()["state"], "running");
    let list = requester.sessions_at(p).await.unwrap();
    assert_eq!(list["sessions"].as_array().unwrap().len(), 1);

    // The session's port, through the network.
    let mut io: BoxIo = requester.session_port(p, &id, 8080).await.unwrap();
    io.write_all(b"ping").await.unwrap();
    let mut buf = [0u8; 4];
    io.read_exact(&mut buf).await.unwrap();
    assert_eq!(&buf, b"ping");
    drop(io);

    // Another computer can't reach it, and hears what it would hear of a
    // session that doesn't exist.
    let other = start(Policy::default(), vec![addr_of(&provider)]).await;
    wait_for_offer(&other, "vm").await;
    for call in [SessionCall::Get { id: id.clone() }, SessionCall::Stop { id: id.clone() }] {
        let r = other.session(p, call).await;
        assert!(not_found(r.as_ref()), "another computer reached the session: {r:?}");
    }
    assert!(not_found(other.session_port(p, &id, 8080).await.map(|_| ())));
    assert_eq!(other.sessions_at(p).await.unwrap()["sessions"], json!([]));

    // A hosting session needs the hosting offer, which this provider
    // doesn't make.
    let refused =
        requester.session(p, SessionCall::Start { id: None, request: json!({"kind": "service"}) }).await.unwrap_err();
    assert!(matches!(refused, RemoteError::Refused { code: RefuseCode::Offer, .. }), "{refused:?}");

    // The provider's page lists the session it serves, and its requester.
    let served = provider.status().services;
    assert_eq!(served.offers, ["vm"]);
    assert_eq!(served.sessions.len(), 1);
    assert_eq!(served.sessions[0].id, id);
    assert_eq!(served.sessions[0].requester, format!("peer {}", requester.peer_id()));

    let stopped = requester.session(p, SessionCall::Stop { id: id.clone() }).await.unwrap();
    assert_eq!(stopped["session"], id);
    assert!(provider.status().services.sessions.is_empty());
    assert!(host.sessions.lock().unwrap().is_empty());
    assert!(requester.session_providers().is_empty(), "a stopped session's secret is dropped");
    other.stop().await;
    requester.stop().await;
    provider.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_session_is_reached_again_after_the_requester_restarts_with_a_new_peer_id() {
    let dir = temp_dir("restart");
    let host = Arc::new(FakeSessions::default());
    *host.echo.lock().unwrap() = Some(echo_server().await);
    let provider = start(Policy::default(), vec![]).await;
    provide(
        &provider,
        NetServices { offers: vec!["vm".into()], sessions: Some(host.clone()), ..NetServices::default() },
    );
    let first = start_in(Policy::default(), vec![addr_of(&provider)], Some(dir.clone())).await;
    // It has an account, but the provider doesn't ask for one, so it
    // proves none.
    first.set_identity(Some(account(0x71, 71)));
    let p = wait_for_offer(&first, "vm").await;
    let started = first.session(p, SessionCall::Start { id: None, request: json!({"image": "base"}) }).await.unwrap();
    let id = started["id"].as_str().unwrap().to_string();
    assert_eq!(started["requester"], format!("peer {}", first.peer_id()), "no account proof unasked");
    let secret = secret_in(&dir, &id).expect("the secret is in the data folder");
    let key = ServingKey::from_secret(secret).public();
    assert_eq!(id, ai_net::session::session_id(&key, None), "the ID is the key's hash");
    // The start carries the session's checkpoint key, derived from the
    // secret, which the secret can't be derived back from.
    let checkpoint_key = ai_keys::hex::encode0x(&ai_net::session::checkpoint_key(&secret));
    assert_eq!(started["request"]["checkpointKey"], checkpoint_key);
    assert_ne!(checkpoint_key, ai_keys::hex::encode0x(&secret));
    let first_peer = first.peer_id();
    first.stop().await;
    drop(first);
    // A secret for a session that ended long ago, which a list drops.
    let file = ai_net::session_secrets::path(&dir);
    let mut held: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    let gone = format!("n-{}", "0".repeat(32));
    held["sessions"].as_array_mut().unwrap().push(json!({
        "provider": p.to_string(), "id": gone, "secret": format!("0x{}", "11".repeat(32)), "startedMs": 0
    }));
    std::fs::write(&file, serde_json::to_vec(&held).unwrap()).unwrap();

    // The service starts again: a new peer key, the same data folder.
    let again = start_in(Policy::default(), vec![addr_of(&provider)], Some(dir.clone())).await;
    assert_ne!(again.peer_id(), first_peer);
    wait_for_offer(&again, "vm").await;
    assert_eq!(again.session_providers(), vec![p]);
    assert_eq!(again.session(p, SessionCall::Get { id: id.clone() }).await.unwrap()["state"], "running");
    let out = again
        .session(p, SessionCall::Exec { id: id.clone(), request: json!({"argv": ["echo", "again"]}) })
        .await
        .unwrap();
    assert_eq!(out["stdout"], "echo again");
    let mut io = again.session_port(p, &id, 8080).await.unwrap();
    io.write_all(b"pong").await.unwrap();
    let mut buf = [0u8; 4];
    io.read_exact(&mut buf).await.unwrap();
    assert_eq!(&buf, b"pong");
    drop(io);
    // Suspended, listed, and resumed.
    again.session(p, SessionCall::Suspend { id: id.clone() }).await.unwrap();
    assert!(secret_in(&dir, &gone).is_some());
    let list = again.sessions_at(p).await.unwrap();
    assert_eq!((list["sessions"].clone(), list["suspended"][0]["id"].clone()), (json!([]), json!(id)));
    assert_eq!(secret_in(&dir, &gone), None, "the provider left it out, 20 minutes after its start");
    assert!(secret_in(&dir, &id).is_some(), "a session it listed keeps its secret");
    // A resume carries the same checkpoint key, and the key of the
    // checkpoint it restores, which this computer kept from the suspend's
    // answer.
    let file_key = ai_net::session::checkpoint_file_key(
        &ai_net::session::checkpoint_key(&secret),
        &ai_keys::hex::decode_fixed::<32>(FAKE_CHECKPOINT).unwrap(),
    );
    let request = json!({"image": "base", "restoreFrom": {"sha256": FAKE_CHECKPOINT}});
    let resumed = again.session(p, SessionCall::Start { id: Some(id.clone()), request }).await.unwrap();
    assert_eq!(resumed["state"], "running");
    assert_eq!(resumed["request"]["checkpointKey"], checkpoint_key);
    assert_eq!(resumed["request"]["restoreFrom"]["key"], ai_keys::hex::encode0x(&file_key));

    // A third computer holds no secret, and gets what it would get for a
    // session that doesn't exist.
    let third = start(Policy::default(), vec![addr_of(&provider)]).await;
    wait_for_offer(&third, "vm").await;
    for call in [
        SessionCall::Get { id: id.clone() },
        SessionCall::Exec { id: id.clone(), request: json!({"argv": ["true"]}) },
        SessionCall::Suspend { id: id.clone() },
        SessionCall::Stop { id: id.clone() },
        SessionCall::Start { id: Some(id.clone()), request: json!({"image": "base"}) },
    ] {
        let r = third.session(p, call.clone()).await;
        assert!(not_found(r.as_ref()), "{call:?} reached the session: {r:?}");
    }
    assert!(not_found(third.session_port(p, &id, 8080).await.map(|_| ())));
    // A list that names the session without a proof for it is refused.
    let mut named = third.session_request(p, SessionCall::List { ids: vec![] }).unwrap();
    named.call = SessionCall::List { ids: vec![id.clone()] };
    let e = third.send_session_request(p, &named).await.unwrap_err();
    assert!(matches!(e, RemoteError::Failed { ref code, .. } if code == "invalid_request"), "{e:?}");

    again.session(p, SessionCall::Stop { id: id.clone() }).await.unwrap();
    assert_eq!(secret_in(&dir, &id), None, "the stop dropped the secret from the file");
    third.stop().await;
    again.stop().await;
    provider.stop().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_replayed_or_changed_proof_is_refused() {
    let dir = temp_dir("replay");
    let host = Arc::new(FakeSessions::default());
    let provider = start(Policy::default(), vec![]).await;
    provide(
        &provider,
        NetServices { offers: vec!["vm".into()], sessions: Some(host.clone()), ..NetServices::default() },
    );
    let requester = start_in(Policy::default(), vec![addr_of(&provider)], Some(dir.clone())).await;
    let p = wait_for_offer(&requester, "vm").await;
    let start_call = || SessionCall::Start { id: None, request: json!({"image": "base"}) };
    let id = requester.session(p, start_call()).await.unwrap()["id"].as_str().unwrap().to_string();
    let id2 = requester.session(p, start_call()).await.unwrap()["id"].as_str().unwrap().to_string();
    assert_ne!(id, id2, "each start draws its own secret");

    // A signed request, as the requester sends it.
    let exec = SessionCall::Exec { id: id.clone(), request: json!({"argv": ["echo", "once"]}) };
    let req = requester.session_request(p, exec).unwrap();
    assert_eq!(req.sessions.len(), 1);
    assert!(!serde_json::to_string(&req).unwrap().contains(&ai_keys::hex::encode0x(&secret_in(&dir, &id).unwrap())));
    assert_eq!(requester.send_session_request(p, &req).await.unwrap()["stdout"], "echo once");

    // The same bytes from another computer: its peer ID isn't the one the
    // proof names.
    let other = start(Policy::default(), vec![addr_of(&provider)]).await;
    wait_for_offer(&other, "vm").await;
    assert!(not_found(other.send_session_request(p, &req).await));

    // The proof with another call, or for another session.
    let mut changed = req.clone();
    changed.call = SessionCall::Stop { id: id.clone() };
    assert!(not_found(requester.send_session_request(p, &changed).await));
    let mut elsewhere = req.clone();
    elsewhere.call = SessionCall::Get { id: id2.clone() };
    assert!(not_found(requester.send_session_request(p, &elsewhere).await));
    // A new start can't reuse it either: the proof signs the call, which
    // names no ID here.
    let mut restart = req.clone();
    restart.call = SessionCall::Start { id: None, request: json!({"image": "base"}) };
    let e = requester.send_session_request(p, &restart).await.unwrap_err();
    assert!(matches!(e, RemoteError::Failed { ref code, .. } if code == "invalid_request"), "{e:?}");
    // Without its proof, the call reaches nothing.
    let mut bare = req.clone();
    bare.sessions.clear();
    assert!(not_found(requester.send_session_request(p, &bare).await));
    assert_eq!(host.sessions.lock().unwrap()[&id].0, "running", "nothing stopped it");

    // The requester starts again under a new peer ID: its old request no
    // longer checks, on a new connection from the same data folder.
    requester.stop().await;
    drop(requester);
    let again = start_in(Policy::default(), vec![addr_of(&provider)], Some(dir.clone())).await;
    wait_for_offer(&again, "vm").await;
    assert!(not_found(again.send_session_request(p, &req).await));
    assert_eq!(again.session(p, SessionCall::Get { id: id.clone() }).await.unwrap()["state"], "running");
    other.stop().await;
    again.stop().await;
    provider.stop().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_providers_lists_and_its_account_rule_apply_to_sessions() {
    let host = Arc::new(FakeSessions::default());
    let (wallet, key) = (0x61, 61);
    let (rkey, rgrant) = account(wallet, key);
    let wallet_account = ai_keys::Address::parse(&rgrant.account).unwrap();
    let policy = Policy { require_account: true, ..Policy::default() };
    let provider = start(policy, vec![]).await;
    // A Mac's VMs: its document says so for both offers, and for no other.
    let isolation = [("vm".to_string(), 3), ("hosting".to_string(), 3), ("ipfs".to_string(), 2)].into();
    provide(
        &provider,
        NetServices {
            offers: vec!["vm".into(), "hosting".into()],
            sessions: Some(host),
            isolation,
            ..NetServices::default()
        },
    );
    // One requester proves an account; one proves none.
    let dir = temp_dir("account");
    let with = start_in(Policy::default(), vec![addr_of(&provider)], Some(dir.clone())).await;
    with.set_identity(Some((rkey, rgrant)));
    let without = start(Policy::default(), vec![addr_of(&provider)]).await;
    let p = wait_for_offer(&with, "hosting").await;
    wait_for_offer(&without, "vm").await;
    let seen = with.providers_offering("vm");
    let want: std::collections::BTreeMap<String, u8> = [("hosting".to_string(), 3), ("vm".to_string(), 3)].into();
    assert_eq!(seen[0].isolation, want, "the document gives the offers it names");

    let start_call = || SessionCall::Start { id: None, request: json!({"kind": "service"}) };
    let refused = without.session(p, start_call()).await.unwrap_err();
    assert!(matches!(refused, RemoteError::Refused { code: RefuseCode::Policy, .. }), "{refused:?}");
    let started = with.session(p, start_call()).await.unwrap();
    assert_eq!(started["requester"], format!("account {wallet_account}"));
    let id = started["id"].as_str().unwrap().to_string();
    // The provider asked for the account, so the session's ID names it
    // beside the key.
    let key_of = |dir: &Path| ServingKey::from_secret(secret_in(dir, &id).unwrap()).public();
    assert_eq!(id, ai_net::session::session_id(&key_of(&dir), Some(&wallet_account)));
    assert_ne!(id, ai_net::session::session_id(&key_of(&dir), None));

    // A computer of the same account without the secret doesn't reach it.
    let (k2, g2) = account(wallet, key);
    let same = start(Policy::default(), vec![addr_of(&provider)]).await;
    same.set_identity(Some((k2.clone(), g2.clone())));
    wait_for_offer(&same, "vm").await;
    assert!(not_found(same.session(p, SessionCall::Get { id: id.clone() }).await));

    // With the secret, a computer that proves another account doesn't
    // either: the session is tied to the account that started it.
    let copied = |tag: &str| {
        let d = temp_dir(tag);
        std::fs::create_dir_all(d.join("keys")).unwrap();
        std::fs::copy(ai_net::session_secrets::path(&dir), ai_net::session_secrets::path(&d)).unwrap();
        d
    };
    let other_dir = copied("account-other");
    let other = start_in(Policy::default(), vec![addr_of(&provider)], Some(other_dir.clone())).await;
    other.set_identity(Some(account(0x62, 62)));
    wait_for_offer(&other, "vm").await;
    assert!(not_found(other.session(p, SessionCall::Get { id: id.clone() }).await));
    // A computer with the secret that proves the same account does.
    let same_dir = copied("account-same");
    let restarted = start_in(Policy::default(), vec![addr_of(&provider)], Some(same_dir.clone())).await;
    restarted.set_identity(Some((k2, g2)));
    wait_for_offer(&restarted, "vm").await;
    assert_eq!(restarted.session(p, SessionCall::Get { id: id.clone() }).await.unwrap()["state"], "running");
    for n in [same, with, without, other, restarted] {
        n.stop().await;
    }
    provider.stop().await;
    for d in [dir, other_dir, same_dir] {
        let _ = std::fs::remove_dir_all(d);
    }
}

// Proofs of holding.

/// An IPFS store in memory, holding one pinned DAG.
struct Store {
    blocks: Mutex<MemoryBlocks>,
    pinned: Cid,
}

impl HoldBlocks for Store {
    fn pinned(&self, root: &Cid) -> bool {
        *root == self.pinned
    }

    fn block<'a>(&'a self, cid: &'a Cid) -> BoxFuture<'a, Result<Option<Vec<u8>>, String>> {
        Box::pin(async move { Ok(self.blocks.lock().unwrap().get(cid).cloned()) })
    }
}

/// A file of 60 raw leaves under two dag-pb nodes and a root.
fn dag() -> (MemoryBlocks, Cid, Vec<Cid>) {
    let mut store = MemoryBlocks::new();
    let leaves: Vec<Cid> = (0..60).map(|i| store.put_raw(format!("chunk {i} of the file").as_bytes())).collect();
    let node = |links: &[Cid]| PbNode {
        links: links.iter().map(|c| PbLink { cid: *c, name: None, tsize: Some(20) }).collect(),
        data: Some(vec![8, 2]),
    };
    let a = store.put_dag_pb(&node(&leaves[..30]));
    let b = store.put_dag_pb(&node(&leaves[30..]));
    let root = store.put_dag_pb(&node(&[a, b]));
    (store, root, leaves)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_proof_of_holding_passes_and_a_wrong_block_fails() {
    let (blocks, root, leaves) = dag();
    let store = Arc::new(Store { blocks: Mutex::new(blocks), pinned: root });
    let provider = start(Policy::default(), vec![]).await;
    provide(
        &provider,
        NetServices { offers: vec!["ipfs".into()], hold: Some(store.clone()), ..NetServices::default() },
    );
    let requester = start(Policy::default(), vec![addr_of(&provider)]).await;
    let p = wait_for_offer(&requester, "ipfs").await;
    let within = Duration::from_secs(10);

    // The first check takes the DAG's nodes from the provider; the second
    // has their order already.
    let first = requester.check_hold(p, root, 8, within).await.unwrap();
    assert_eq!(first.verdict, HoldVerdict::Held, "{first:?}");
    assert_eq!((first.asked, first.answered, first.dag_blocks), (8, 8, 63));
    assert_eq!(serde_json::to_value(&first).unwrap()["orderFrom"], "provider");
    let second = requester.check_hold(p, root, 8, within).await.unwrap();
    assert_eq!(second.verdict, HoldVerdict::Held, "{second:?}");
    assert_eq!(serde_json::to_value(&second).unwrap()["orderFrom"], "earlier");
    assert_ne!(first.seed, second.seed, "each check draws its own seed");

    // A provider that sends a block the seed didn't choose fails.
    provider.tamper_holds(Some(HoldTamper::WrongBlock));
    let wrong = requester.check_hold(p, root, 8, within).await.unwrap();
    assert_eq!(wrong.verdict, HoldVerdict::Failed, "{wrong:?}");
    assert!(wrong.detail.as_deref().unwrap().contains("the seed chose"), "{wrong:?}");

    // So does one too slow for the deadline.
    provider.tamper_holds(Some(HoldTamper::Late(Duration::from_millis(600))));
    let late = requester.check_hold(p, root, 8, Duration::from_millis(300)).await.unwrap();
    assert_eq!(late.verdict, HoldVerdict::Failed, "{late:?}");
    assert!(late.detail.as_deref().unwrap().contains("allowed 300 ms"), "{late:?}");
    provider.tamper_holds(None);

    // And one that lost a block it was asked for. All 60 leaves are asked
    // for, so the lost one is among them.
    store.blocks.lock().unwrap().remove(&leaves[17]);
    let lost = requester.check_hold(p, root, 64, within).await.unwrap();
    assert_eq!(lost.verdict, HoldVerdict::Failed, "{lost:?}");
    assert!(lost.detail.as_deref().unwrap().contains("couldn't answer"), "{lost:?}");

    // A root it doesn't pin.
    let other = MemoryBlocks::new().put_raw(b"not pinned");
    let unpinned = requester.check_hold(p, other, 8, within).await.unwrap();
    assert_eq!(unpinned.verdict, HoldVerdict::Failed);
    assert!(unpinned.detail.as_deref().unwrap().contains("not pinned here"), "{unpinned:?}");

    let s = provider.status().services;
    assert_eq!((s.holds_answered, s.holds_failed), (4, 2));
    assert_eq!(requester.status().services.holds_checked, 6);
    requester.stop().await;
    provider.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_provider_of_ipfs_gives_its_kubos_addresses() {
    let (blocks, root, _) = dag();
    let store = Arc::new(Store { blocks: Mutex::new(blocks), pinned: root });
    let kubo = Keypair::generate_ed25519().public().to_peer_id();
    let node = ai_net::IpfsPeer { peer: kubo.to_string(), port: 4111, announce: vec![] };
    let provider = start(Policy::default(), vec![]).await;
    provide(
        &provider,
        NetServices {
            offers: vec!["ipfs".into()],
            hold: Some(store.clone()),
            ipfs: Some(node.clone()),
            ..NetServices::default()
        },
    );
    // Kubo's addresses go in only with the IPFS offer: this one makes VMs.
    let vm_only = start(Policy::default(), vec![addr_of(&provider)]).await;
    let sessions = Arc::new(FakeSessions::default());
    vm_only.set_services(NetServices {
        offers: vec!["vm".into()],
        sessions: Some(sessions),
        ipfs: Some(node),
        ..NetServices::default()
    });
    let (key, grant) = account(0x52, 52);
    vm_only.set_provider(Some(ProviderSetup {
        key,
        grant,
        models: vec![],
        upstreams: vec![],
        engine: Arc::new(NoEngine),
    }));
    let requester = start(Policy::default(), vec![addr_of(&provider), addr_of(&vm_only)]).await;
    wait_for_offer(&requester, "ipfs").await;
    wait_for_offer(&requester, "vm").await;
    // The provider's network address, with Kubo's port and peer ID.
    let listen = provider.listening()[0].to_string();
    let (host, _) = listen.rsplit_once('/').unwrap();
    assert_eq!(requester.ipfs_peers(), [format!("{host}/4111/p2p/{kubo}")]);
    assert!(provider.ipfs_peers().is_empty(), "a computer leaves its own Kubo out");
    requester.stop().await;
    vm_only.stop().await;
    provider.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_listed_contact_is_dialed_as_listed_and_a_documents_private_addresses_only_when_allowed() {
    // The provider's document gives its loopback address, and Kubo's.
    let provider = start(Policy::default(), vec![]).await;
    let kubo = Keypair::generate_ed25519().public().to_peer_id();
    let (blocks, root, _) = dag();
    provide(
        &provider,
        NetServices {
            offers: vec!["vm".into(), "ipfs".into()],
            sessions: Some(Arc::new(FakeSessions::default())),
            hold: Some(Arc::new(Store { blocks: Mutex::new(blocks), pinned: root })),
            ipfs: Some(ai_net::IpfsPeer { peer: kubo.to_string(), port: 4111, announce: vec![] }),
            ..NetServices::default()
        },
    );
    let p = provider.peer_id();
    let start_call = || SessionCall::Start { id: None, request: json!({"image": "base"}) };

    // A computer that dials no private address from a document still dials
    // the loopback address its list gives, as listed.
    let wary = start_dialing(Policy::default(), vec![addr_of(&provider)], None, false).await;
    wait_for_offer(&wary, "vm").await;
    let started = wary.session(p, start_call()).await.unwrap();
    assert!(started["id"].as_str().unwrap().starts_with("n-"));
    assert!(wary.ipfs_peers().is_empty(), "its Kubo isn't given the document's loopback address");

    let trusting = start_dialing(Policy::default(), vec![addr_of(&provider)], None, true).await;
    wait_for_offer(&trusting, "ipfs").await;
    assert_eq!(trusting.ipfs_peers().len(), 1);

    // A computer whose list doesn't name the provider has no address for it.
    let stranger = start(Policy::default(), vec![]).await;
    let e = stranger.session(p, start_call()).await.unwrap_err();
    assert!(matches!(&e, RemoteError::Unreachable(m) if m.contains("not on this computer's providers list")), "{e:?}");
    for n in [stranger, trusting, wary, provider] {
        n.stop().await;
    }
}

// The egress tunnel.

/// A proxy that connects from this computer, and keeps what it was asked.
#[derive(Default)]
struct FakeProxy {
    opened: Mutex<Vec<(String, Value)>>,
    connections: Mutex<Vec<(String, String, u16)>>,
}

struct TcpPipe(TcpStream);

impl Pipe for TcpPipe {
    fn run(self: Box<Self>, mut io: BoxIo) -> BoxFuture<'static, ()> {
        Box::pin(async move {
            let mut t = self.0;
            let _ = tokio::io::copy_bidirectional(&mut io, &mut t).await;
        })
    }
}

impl EgressHost for FakeProxy {
    fn open(&self, client: &str, policy: Value) -> Result<(), EgressError> {
        self.opened.lock().unwrap().push((client.to_string(), policy));
        Ok(())
    }

    fn connect<'a>(
        &'a self,
        client: &'a str,
        host: &'a str,
        port: u16,
    ) -> BoxFuture<'a, Result<Box<dyn Pipe>, EgressError>> {
        Box::pin(async move {
            self.connections.lock().unwrap().push((client.to_string(), host.to_string(), port));
            if host == "refused.example" {
                return Err(EgressError { status: 403, message: "host refused by the provider".into() });
            }
            let t = TcpStream::connect((host, port))
                .await
                .map_err(|e| EgressError { status: 502, message: e.to_string() })?;
            Ok(Box::new(TcpPipe(t)) as Box<dyn Pipe>)
        })
    }

    fn close(&self, client: &str) -> Option<Value> {
        let n = self.connections.lock().unwrap().iter().filter(|(c, ..)| c == client).count();
        Some(json!({"records": n, "sha256": "00"}))
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_vm_hosts_connections_go_through_another_providers_proxy() {
    let echo = echo_server().await;
    let proxy = Arc::new(FakeProxy::default());
    let exit = start(Policy::default(), vec![]).await;
    provide(
        &exit,
        NetServices { offers: vec!["internet-access".into()], egress: Some(proxy.clone()), ..NetServices::default() },
    );
    let vm_host = start(Policy::default(), vec![addr_of(&exit)]).await;
    let p = wait_for_offer(&vm_host, "internet-access").await;

    // A connection before the tunnel opens is refused with the status that
    // says to open it.
    match vm_host.egress_connect(p, "s-1", "127.0.0.1", echo.port()).await {
        Err(RemoteError::Failed { status, .. }) => assert_eq!(status, Some(ai_net::egress::STATUS_NOT_OPEN)),
        r => panic!("{:?}", r.map(|_| ())),
    }
    let client = vm_host.egress_open(p, "s-1", json!({"deny": ["example.org"]})).await.unwrap();
    assert_eq!(client, ai_net::egress::client_id(&vm_host.peer_id(), "s-1"));
    assert_eq!(proxy.opened.lock().unwrap()[0], (client.clone(), json!({"deny": ["example.org"]})));

    let mut io = vm_host.egress_connect(p, "s-1", "127.0.0.1", echo.port()).await.unwrap();
    io.write_all(b"through the tunnel").await.unwrap();
    let mut buf = vec![0u8; 18];
    io.read_exact(&mut buf).await.unwrap();
    assert_eq!(buf, b"through the tunnel");
    let tunnels = exit.status().services.tunnels;
    assert_eq!(tunnels.len(), 1);
    assert_eq!((tunnels[0].session.as_str(), tunnels[0].open_now, tunnels[0].connections), ("s-1", 1, 1));
    drop(io);

    match vm_host.egress_connect(p, "s-1", "refused.example", 443).await {
        Err(RemoteError::Failed { status, message, .. }) => {
            assert_eq!(status, Some(403));
            assert_eq!(message, "host refused by the provider");
        }
        r => panic!("{:?}", r.map(|_| ())),
    }
    let head = vm_host.egress_close(p, "s-1").await.unwrap();
    assert_eq!(head["records"], 2);
    assert!(exit.status().services.tunnels.is_empty());
    assert_eq!(proxy.connections.lock().unwrap().len(), 2, "the call before the open never reached the proxy");
    vm_host.stop().await;
    exit.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tunnels_are_bounded_and_the_idle_one_makes_room() {
    let echo = echo_server().await;
    let proxy = Arc::new(FakeProxy::default());
    let exit = start(Policy::default(), vec![]).await;
    exit.set_tunnel_limit(2);
    provide(
        &exit,
        NetServices { offers: vec!["internet-access".into()], egress: Some(proxy.clone()), ..NetServices::default() },
    );
    let vm_host = start(Policy::default(), vec![addr_of(&exit)]).await;
    let p = wait_for_offer(&vm_host, "internet-access").await;
    let sessions = |n: &Net| {
        let mut s: Vec<String> = n.status().services.tunnels.into_iter().map(|t| t.session).collect();
        s.sort();
        s
    };

    vm_host.egress_open(p, "s-1", json!({})).await.unwrap();
    tokio::time::sleep(Duration::from_millis(5)).await;
    vm_host.egress_open(p, "s-2", json!({})).await.unwrap();
    // At the limit, the tunnel idle longest makes room for the new one.
    vm_host.egress_open(p, "s-3", json!({})).await.unwrap();
    assert_eq!(sessions(&exit), ["s-2", "s-3"]);
    match vm_host.egress_connect(p, "s-1", "127.0.0.1", echo.port()).await {
        Err(RemoteError::Failed { status, .. }) => assert_eq!(status, Some(ai_net::egress::STATUS_NOT_OPEN)),
        r => panic!("{:?}", r.map(|_| ())),
    }

    // With a connection open on each, no tunnel is idle, and a new one is
    // refused.
    let a = vm_host.egress_connect(p, "s-2", "127.0.0.1", echo.port()).await.unwrap();
    let b = vm_host.egress_connect(p, "s-3", "127.0.0.1", echo.port()).await.unwrap();
    let e = vm_host.egress_open(p, "s-4", json!({})).await.unwrap_err();
    assert!(matches!(e, RemoteError::Refused { code: RefuseCode::Capacity, .. }), "{e:?}");
    drop((a, b));

    // A host no DNS name can be, such as one of a megabyte, is refused
    // before anything is recorded.
    let before = proxy.connections.lock().unwrap().len();
    match vm_host.egress_connect(p, "s-2", &"a".repeat(300), 443).await {
        Err(RemoteError::Failed { status, .. }) => assert_eq!(status, Some(400)),
        r => panic!("{:?}", r.map(|_| ())),
    }
    assert_eq!(proxy.connections.lock().unwrap().len(), before, "the proxy never saw it");
    vm_host.stop().await;
    exit.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_provider_that_makes_no_such_offer_refuses() {
    let provider = start(Policy::default(), vec![]).await;
    provide(&provider, NetServices { offers: vec!["vm".into()], ..NetServices::default() });
    let requester = start(Policy::default(), vec![addr_of(&provider)]).await;
    // Its document names nothing: no session host runs.
    let deadline = Instant::now() + Duration::from_secs(30);
    let p = loop {
        if let Some(d) = requester.status().providers.into_iter().find(|d| !d.this_computer && d.connected) {
            assert!(d.offers.is_empty(), "{:?}", d.offers);
            break d.peer_id.parse::<PeerId>().unwrap();
        }
        assert!(Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    let e = requester.egress_open(p, "s-1", json!({})).await.unwrap_err();
    assert!(matches!(e, RemoteError::Refused { code: RefuseCode::Offer, .. }), "{e:?}");
    let root = MemoryBlocks::new().put_raw(b"x");
    let e = requester.check_hold(p, root, 1, Duration::from_secs(5)).await.unwrap_err();
    assert!(matches!(e, RemoteError::Refused { code: RefuseCode::Offer, .. }), "{e:?}");
    let e = requester.session(p, SessionCall::List { ids: vec![] }).await.unwrap_err();
    assert!(matches!(e, RemoteError::Refused { code: RefuseCode::Offer, .. }), "{e:?}");
    requester.stop().await;
    provider.stop().await;
}

// Admission.

/// A key that a newer authorization of its account leaves out reaches no
/// offer, and the stream to a session's port that its proof opened ends.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_key_a_newer_authorization_leaves_out_loses_its_port_stream() {
    let host = Arc::new(FakeSessions::default());
    *host.echo.lock().unwrap() = Some(echo_server().await);
    let provider = start(Policy { require_account: true, ..Policy::default() }, vec![]).await;
    provide(&provider, NetServices { offers: vec!["vm".into()], sessions: Some(host), ..NetServices::default() });
    let wallet = [0x63; 32];
    let (old_key, new_key) = (Arc::new(ServingKey::from_secret([63; 32])), Arc::new(ServingKey::from_secret([64; 32])));
    let first = sign_for_tests(&wallet, &services_net(), 1, &[old_key.public()]).unwrap();
    let second = sign_for_tests(&wallet, &services_net(), 2, &[new_key.public()]).unwrap();
    let old = start(Policy::default(), vec![addr_of(&provider)]).await;
    old.set_identity(Some((old_key, first)));
    let new = start(Policy::default(), vec![addr_of(&provider)]).await;
    new.set_identity(Some((new_key, second)));
    let p = wait_for_offer(&old, "vm").await;
    wait_for_offer(&new, "vm").await;

    let started = old.session(p, SessionCall::Start { id: None, request: json!({"process": {}}) }).await.unwrap();
    let id = started["id"].as_str().unwrap().to_string();
    let mut io: BoxIo = old.session_port(p, &id, 8080).await.unwrap();
    io.write_all(b"ping").await.unwrap();
    let mut buf = [0u8; 4];
    io.read_exact(&mut buf).await.unwrap();
    assert_eq!(&buf, b"ping");

    // The account's second computer proves it under the newer one.
    assert_eq!(new.sessions_at(p).await.unwrap()["sessions"], json!([]));
    // The old key's port stream ends, and its calls are refused.
    let end = tokio::time::timeout(Duration::from_secs(10), io.read(&mut buf)).await.expect("the port stream ends");
    assert!(matches!(end, Ok(0) | Err(_)), "{end:?}");
    let refused = old.session(p, SessionCall::Get { id }).await.unwrap_err();
    assert!(
        matches!(&refused, RemoteError::Refused { code: RefuseCode::Policy, reason } if reason.contains("leaves this key out")),
        "{refused:?}"
    );
    for n in [old, new, provider] {
        n.stop().await;
    }
}

/// Each stream takes a place among those a provider hasn't admitted yet,
/// before its task starts, until its requester is admitted. Past a peer's
/// share, its next stream is closed unread; another peer still has its
/// own; and the places come back when the streams end.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn streams_not_admitted_yet_take_a_bounded_share() {
    let provider = start(Policy::default(), vec![]).await;
    let host = Arc::new(FakeSessions::default());
    provide(&provider, NetServices { offers: vec!["vm".into()], sessions: Some(host), ..NetServices::default() });
    let r = start(Policy::default(), vec![addr_of(&provider)]).await;
    let other = start(Policy::default(), vec![addr_of(&provider)]).await;
    let p = wait_for_offer(&r, "vm").await;
    wait_for_offer(&other, "vm").await;
    assert_eq!(r.sessions_at(p).await.unwrap()["sessions"], json!([]));

    // Streams that each say a request of a megabyte follows, and send 4
    // bytes of it.
    let share = ai_net::UNADMITTED_BYTES_EACH / ai_net::services::MAX_REQUEST_FRAME;
    assert_eq!(share, 7);
    let mut held = Vec::new();
    for _ in 0..share {
        let mut s = r.raw_stream(p, "/6529/ai/1/session").await.unwrap();
        futures::AsyncWriteExt::write_all(&mut s, &(1u32 << 20).to_be_bytes()).await.unwrap();
        futures::AsyncWriteExt::write_all(&mut s, b"{\"ve").await.unwrap();
        futures::AsyncWriteExt::flush(&mut s).await.unwrap();
        held.push(s);
    }
    let full = r.sessions_at(p).await;
    assert!(matches!(&full, Err(RemoteError::Broken(_))), "the peer's share is taken: {full:?}");
    assert_eq!(other.sessions_at(p).await.unwrap()["sessions"], json!([]), "another peer has its own");
    drop(held);
    // The provider sees the streams end, and their places come back.
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match r.sessions_at(p).await {
            Ok(v) => {
                assert_eq!(v["sessions"], json!([]));
                break;
            }
            Err(e) => assert!(Instant::now() < deadline, "the places never came back: {e}"),
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    for n in [r, other, provider] {
        n.stop().await;
    }
}
