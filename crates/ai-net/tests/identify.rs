//! A listed provider whose first identify answer never comes: the
//! requester asks again on `Timing::identify`, and takes the provider as on
//! this network once it answers. With libp2p's own interval of 5 minutes,
//! a Tor connection whose first identify request missed its limit sat
//! unused that long, since both sides serve no request before identify.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ai_net::status::PeerNetwork;
use ai_net::{Keypair, Net, NetConfig, NetworkId, Policy, ProviderEntry, Timing};
use futures::{AsyncWriteExt, StreamExt};
use libp2p::swarm::SwarmEvent;
use libp2p::{Multiaddr, PeerId, StreamProtocol};

fn varint(mut n: usize, out: &mut Vec<u8>) {
    loop {
        let low = (n & 0x7f) as u8;
        n >>= 7;
        if n == 0 {
            out.push(low);
            return;
        }
        out.push(low | 0x80);
    }
}

/// An identify answer as libp2p's identify protocol frames it: a varint
/// length, then the protobuf message with the public key (field 1), the
/// protocol version (field 5) and the agent (field 6).
fn identify_answer(key: &libp2p::identity::PublicKey, version: &str) -> Vec<u8> {
    let mut msg = Vec::new();
    for (tag, bytes) in [(0x0a, key.encode_protobuf()), (0x2a, version.as_bytes().to_vec()), (0x32, b"stub/1".to_vec())]
    {
        msg.push(tag);
        varint(bytes.len(), &mut msg);
        msg.extend_from_slice(&bytes);
    }
    let mut out = Vec::new();
    varint(msg.len(), &mut out);
    out.extend(msg);
    out
}

/// A provider that speaks identify alone, by hand: it closes the first
/// identify stream with no answer, and answers each one after that with
/// `version`. Its address with its peer ID, and how many identify streams
/// it got.
async fn stub(version: String) -> (Multiaddr, PeerId, Arc<AtomicUsize>, tokio::task::JoinHandle<()>) {
    let key = libp2p::identity::Keypair::generate_ed25519();
    let public = key.public();
    let mut swarm = libp2p::SwarmBuilder::with_existing_identity(key)
        .with_tokio()
        .with_tcp(libp2p::tcp::Config::default(), libp2p::noise::Config::new, libp2p::yamux::Config::default)
        .unwrap()
        .with_behaviour(|_| libp2p_stream::Behaviour::new())
        .unwrap()
        .with_swarm_config(|c| c.with_idle_connection_timeout(Duration::from_secs(60)))
        .build();
    let mut incoming = swarm.behaviour().new_control().accept(StreamProtocol::new("/ipfs/id/1.0.0")).unwrap();
    swarm.listen_on("/ip4/127.0.0.1/tcp/0".parse().unwrap()).unwrap();
    let addr = loop {
        if let SwarmEvent::NewListenAddr { address, .. } = swarm.select_next_some().await {
            break address;
        }
    };
    let peer = *swarm.local_peer_id();
    let asked = Arc::new(AtomicUsize::new(0));
    let count = asked.clone();
    let task = tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = swarm.select_next_some() => {}
                Some((_, mut stream)) = incoming.next() => {
                    let first = count.fetch_add(1, Ordering::SeqCst) == 0;
                    let answer = identify_answer(&public, &version);
                    tokio::spawn(async move {
                        if !first {
                            let _ = stream.write_all(&answer).await;
                        }
                        let _ = stream.close().await;
                    });
                }
            }
        }
    });
    (format!("{addr}/p2p/{peer}").parse().unwrap(), peer, asked, task)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn identify_asks_again_after_a_request_that_got_no_answer() {
    let network = NetworkId::new("6529-ai-test-identify").unwrap();
    let (addr, peer, asked, task) = stub(network.identify_version()).await;
    let n = Net::start(NetConfig {
        network,
        listen: vec![],
        announce: vec![],
        providers: vec![ProviderEntry::at(addr)],
        peer_key: Keypair::generate_ed25519(),
        policy: Policy::default(),
        prove_account: true,
        timing: Timing { identify: Duration::from_secs(1), refresh: Duration::from_secs(2), ..Timing::default() },
        software: "6529-ai/test".into(),
        data_dir: None,
        dialing: ai_net::Dialing::DIRECT,
        onion_service: false,
        dial_private_addrs: true,
        post_quantum: true,
    })
    .await
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let status = n.status();
        let seen = status.peers.iter().find(|p| p.peer_id == peer.to_string());
        if seen.is_some_and(|p| p.network == PeerNetwork::This) {
            assert_eq!(seen.unwrap().agent, "stub/1");
            break;
        }
        assert!(
            Instant::now() < deadline,
            "identify asked {} times and never took the provider: {:#?}",
            asked.load(Ordering::SeqCst),
            status.peers
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(asked.load(Ordering::SeqCst) >= 2, "the first request went unanswered, so a second one came");
    n.stop().await;
    task.abort();
}
