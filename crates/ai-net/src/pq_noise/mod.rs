//! The hybrid handshake: X25519 and ML-KEM-768 together, for TCP
//! connections and the connections inside Tor streams.
//!
//! A computer offers `/6529/noise-mlkem768/1` ([`PROTOCOL`]) first and
//! libp2p's `/noise` second, in multistream-select. Between two computers
//! that both offer it, the connection runs Noise's XX pattern with a
//! pre-shared key mixed in at the end of the third message,
//! `Noise_XXpsk3_25519_ChaChaPoly_SHA256`, and the pre-shared key is an
//! ML-KEM-768 shared secret (FIPS 203) the handshake itself makes:
//!
//! ```text
//! -> e                  payload: a fresh ML-KEM-768 encapsulation key
//! <- e, ee, s, es       payload: the ML-KEM ciphertext, then the identity
//! -> s, se, psk         payload: the identity
//! ```
//!
//! The responder encapsulates to the initiator's key, the initiator
//! decapsulates, and both mix the 32-byte secret into Noise's chaining key
//! as the `psk` token says. The session keys then depend on the X25519
//! results and on the ML-KEM secret: someone who records the traffic and
//! later breaks X25519, as a large enough quantum computer could, still
//! needs to break ML-KEM-768 to read it. The prologue is the protocol's
//! name. Each side's identity is its libp2p public key and that key's
//! signature over its static X25519 key, under
//! `6529-ai-noise-mlkem768-static-key:`,
//! as libp2p's Noise signs under its own. Who a peer is rests on that
//! classical signature and on X25519, as with `/noise`. Each handshake
//! makes a fresh static X25519 key. The responder's identity travels under
//! X25519 alone; the initiator's comes after the ML-KEM secret is mixed in.
//!
//! A peer that offers `/noise` alone, as 0.1.0-rc.10 and earlier do, gets
//! libp2p's Noise unchanged, X25519 alone ([`Security::Classical`]).
//! Multistream-select's choice isn't authenticated, so someone between two
//! computers that both offer the hybrid protocol can make them settle on
//! `/noise`. The host catches that once the peer's identify, sent inside
//! the connection, says the peer offers the hybrid protocol, and closes
//! the connection (`crate::host`).
//!
//! QUIC connections stay classical: libp2p's QUIC runs TLS 1.3 with its own
//! choice of key exchange, which this computer can't see or change
//! ([`Security::Quic`]). Tor's own circuits stay classical too: inside a
//! Tor stream this handshake runs as on TCP.
//!
//! ML-KEM comes from AWS-LC through aws-lc-rs, which rustls in this
//! workspace already builds. `io.rs`, `framed.rs` and `keys.rs` are changed
//! copies of libp2p-noise 0.47.0's files.

mod framed;
mod io;
mod keys;

use std::collections::VecDeque;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use asynchronous_codec::Framed;
use aws_lc_rs::kem::{Ciphertext, DecapsulationKey, EncapsulationKey, ML_KEM_768};
use futures::future::Either;
use futures::{AsyncRead, AsyncWrite, Future, SinkExt, StreamExt};
use libp2p::core::muxing::StreamMuxerBox;
use libp2p::core::upgrade::{InboundConnectionUpgrade, OutboundConnectionUpgrade, UpgradeInfo, Version};
use libp2p::core::ConnectedPoint;
use libp2p::identity::{self, Keypair};
use libp2p::{noise, yamux, Multiaddr, PeerId};
use serde::Serialize;

pub use io::Output;

use framed::Codec;

/// The hybrid protocol's name in multistream-select, and the prologue of
/// its handshake.
pub const PROTOCOL: &str = "/6529/noise-mlkem768/1";
/// libp2p's Noise, X25519 alone.
pub const CLASSICAL: &str = "/noise";
/// An ML-KEM-768 encapsulation key's length, in bytes.
pub const ENCAPSULATION_KEY_BYTES: usize = 1184;
/// An ML-KEM-768 ciphertext's length, in bytes.
pub const CIPHERTEXT_BYTES: usize = 1088;

/// What secures a connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "lowercase")]
pub enum Security {
    /// The hybrid handshake: X25519 and ML-KEM-768.
    Hybrid,
    /// libp2p's Noise: X25519 alone, with a peer that doesn't offer the
    /// hybrid protocol.
    Classical,
    /// QUIC's TLS 1.3, as libp2p's QUIC runs it: classical.
    Quic,
}

impl Security {
    /// Whether the session keys depend on a post-quantum secret.
    pub fn post_quantum(self) -> bool {
        self == Security::Hybrid
    }

    /// The key exchange, in words.
    pub fn words(self) -> &'static str {
        match self {
            Security::Hybrid => "X25519 and ML-KEM-768 (Noise)",
            Security::Classical => "X25519 (Noise)",
            Security::Quic => "TLS 1.3 (QUIC)",
        }
    }
}

/// This computer's side of the handshakes: its peer key, which signs a
/// fresh static X25519 key for each hybrid handshake, and libp2p's Noise
/// for peers that don't offer the hybrid protocol.
#[derive(Clone)]
pub struct Config {
    peer_key: Keypair,
    classical: noise::Config,
    /// Whether to offer [`PROTOCOL`]. Off, a computer offers `/noise`
    /// alone, as 0.1.0-rc.10 does.
    offer: Arc<AtomicBool>,
    table: Arc<SecurityTable>,
}

impl Config {
    /// The handshakes of `peer_key`.
    ///
    /// # Errors
    ///
    /// libp2p's Noise can't make its key.
    pub fn new(peer_key: &Keypair, offer: Arc<AtomicBool>, table: Arc<SecurityTable>) -> Result<Config, String> {
        let classical = noise::Config::new(peer_key).map_err(|e| format!("Noise: {e}"))?;
        Ok(Config { peer_key: peer_key.clone(), classical, offer, table })
    }

    /// A fresh static X25519 key for one handshake, signed by the peer key:
    /// someone who later breaks X25519 can't link two connections by it.
    fn static_key(&self) -> std::io::Result<keys::AuthenticKeypair> {
        keys::Keypair::new().and_then(|k| k.into_authentic(&self.peer_key)).map_err(|e| err("the static key", e))
    }
}

/// The security protocols to offer, in order.
fn offered(offer: bool) -> Vec<&'static str> {
    if offer {
        vec![PROTOCOL, CLASSICAL]
    } else {
        vec![CLASSICAL]
    }
}

fn err(what: &str, e: impl std::fmt::Display) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidData, format!("{what}: {e}"))
}

/// A connection's setup under way: its peer and its multiplexer once done.
pub type Upgrading = Pin<Box<dyn Future<Output = std::io::Result<(PeerId, StreamMuxerBox)>> + Send>>;

/// Secures and multiplexes one connection as libp2p's own upgrade does,
/// with the hybrid protocol offered before `/noise`, and records which one
/// ran in the config's [`SecurityTable`]. For `Transport::and_then`.
pub fn upgrade<C>(conn: C, endpoint: ConnectedPoint, cfg: Config) -> Upgrading
where
    C: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    Box::pin(async move {
        let dialer = matches!(&endpoint, ConnectedPoint::Dialer { role_override, .. } if role_override.is_dialer());
        let protocols = offered(cfg.offer.load(Ordering::Relaxed));
        let (protocol, io) = if dialer {
            multistream_select::dialer_select_proto(conn, protocols, Version::V1Lazy).await?
        } else {
            multistream_select::listener_select_proto(conn, protocols).await?
        };
        let (peer, secured, security) = if protocol == PROTOCOL {
            let (peer, out) = if dialer { initiator(&cfg, io).await? } else { responder(&cfg, io).await? };
            (peer, Either::Left(out), Security::Hybrid)
        } else {
            let noise = cfg.classical.clone();
            let (peer, out) = if dialer {
                noise.upgrade_outbound(io, CLASSICAL).await
            } else {
                noise.upgrade_inbound(io, CLASSICAL).await
            }
            .map_err(|e| err("Noise", e))?;
            (peer, Either::Right(out), Security::Classical)
        };
        let yamux = yamux::Config::default();
        let names: Vec<&'static str> = yamux.protocol_info().collect();
        let (name, io) = if dialer {
            multistream_select::dialer_select_proto(secured, names, Version::V1Lazy).await?
        } else {
            multistream_select::listener_select_proto(secured, names).await?
        };
        let muxer = if dialer { yamux.upgrade_outbound(io, name).await } else { yamux.upgrade_inbound(io, name).await }
            .map_err(|e| err("yamux", e))?;
        cfg.table.record(peer, &endpoint, security);
        Ok((peer, StreamMuxerBox::new(muxer)))
    })
}

/// FIPS 203's check of an ML-KEM-768 encapsulation key (7.2): each of its
/// 768 12-bit coefficients, packed in its first 1,152 bytes, is below
/// q = 3329, so that encoding them again gives the same bytes.
pub fn encapsulation_key_in_range(ek: &[u8]) -> bool {
    ek.len() == ENCAPSULATION_KEY_BYTES
        && ek[..1152].chunks_exact(3).all(|b| {
            let lo = u16::from(b[0]) | (u16::from(b[1] & 0x0f) << 8);
            let hi = u16::from(b[1] >> 4) | (u16::from(b[2]) << 4);
            lo < 3329 && hi < 3329
        })
}

/// A peer's identity in a handshake message: a 2-byte big-endian length,
/// its libp2p public key in protobuf, and the key's signature over the
/// static X25519 key.
fn identity_payload(id: &keys::KeypairIdentity) -> Vec<u8> {
    let key = id.public.encode_protobuf();
    let mut out = Vec::with_capacity(2 + key.len() + id.signature.len());
    out.extend_from_slice(&u16::try_from(key.len()).unwrap_or(u16::MAX).to_be_bytes());
    out.extend_from_slice(&key);
    out.extend_from_slice(&id.signature);
    out
}

/// The remote's identity from a handshake message, unchecked.
fn parse_identity(b: &[u8]) -> std::io::Result<(identity::PublicKey, Vec<u8>)> {
    let short = || err("the identity", "too short");
    let len = usize::from(u16::from_be_bytes(b.get(..2).ok_or_else(short)?.try_into().map_err(|_| short())?));
    let key = b.get(2..2 + len).ok_or_else(short)?;
    let key = identity::PublicKey::try_decode_protobuf(key).map_err(|e| err("the identity key", e))?;
    let sig = b[2 + len..].to_vec();
    if sig.is_empty() {
        return Err(err("the identity", "no signature"));
    }
    Ok((key, sig))
}

async fn recv<T: AsyncRead + Unpin>(
    framed: &mut Framed<T, Codec<snow::HandshakeState>>,
) -> std::io::Result<bytes::Bytes> {
    match framed.next().await {
        None => Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "eof")),
        Some(r) => r,
    }
}

fn session(dh: &keys::AuthenticKeypair, initiator: bool) -> std::io::Result<snow::HandshakeState> {
    let b = keys::noise_params_into_builder(keys::PARAMS_XX_PSK3.clone(), PROTOCOL.as_bytes(), dh.keypair.secret())
        .map_err(|e| err("Noise", e))?;
    let built = if initiator { b.build_initiator() } else { b.build_responder() };
    built.map_err(|e| err("Noise", e))
}

/// The initiator's side: makes the ML-KEM key, decapsulates the responder's
/// ciphertext, and mixes the secret in before the third message.
async fn initiator<T>(cfg: &Config, io: T) -> std::io::Result<(PeerId, Output<T>)>
where
    T: AsyncRead + AsyncWrite + Unpin,
{
    let dh = cfg.static_key()?;
    let mut framed = Framed::new(io, Codec::new(session(&dh, true)?));
    let dk = DecapsulationKey::generate(&ML_KEM_768).map_err(|e| err("ML-KEM-768", e))?;
    let ek = dk.encapsulation_key().and_then(|k| k.key_bytes()).map_err(|e| err("ML-KEM-768", e))?;
    framed.send(ek.as_ref()).await?;
    let msg = recv(&mut framed).await?;
    let (ct, identity) = msg
        .split_at_checked(CIPHERTEXT_BYTES)
        .ok_or_else(|| err("the second message", "shorter than its ciphertext"))?;
    let secret = dk.decapsulate(Ciphertext::from(ct)).map_err(|e| err("ML-KEM-768", e))?;
    framed.codec_mut().session.set_psk(3, secret.as_ref()).map_err(|e| err("Noise", e))?;
    let remote = parse_identity(identity)?;
    framed.send(identity_payload(&dh.identity).as_slice()).await?;
    finish(framed, remote)
}

/// The responder's side: encapsulates to the initiator's key and mixes the
/// secret in.
async fn responder<T>(cfg: &Config, io: T) -> std::io::Result<(PeerId, Output<T>)>
where
    T: AsyncRead + AsyncWrite + Unpin,
{
    let dh = cfg.static_key()?;
    let mut framed = Framed::new(io, Codec::new(session(&dh, false)?));
    let msg = recv(&mut framed).await?;
    if msg.len() != ENCAPSULATION_KEY_BYTES {
        return Err(err("the first message", format!("{} bytes, not an encapsulation key", msg.len())));
    }
    if !encapsulation_key_in_range(&msg) {
        return Err(err("the encapsulation key", "a coefficient is out of range"));
    }
    let ek = EncapsulationKey::new(&ML_KEM_768, &msg).map_err(|e| err("the encapsulation key", e))?;
    let (ct, secret) = ek.encapsulate().map_err(|e| err("ML-KEM-768", e))?;
    framed.codec_mut().session.set_psk(3, secret.as_ref()).map_err(|e| err("Noise", e))?;
    let mut payload = ct.as_ref().to_vec();
    payload.extend_from_slice(&identity_payload(&dh.identity));
    framed.send(&payload[..]).await?;
    let msg = recv(&mut framed).await?;
    let remote = parse_identity(&msg)?;
    finish(framed, remote)
}

/// Checks the remote identity's signature over the static key the
/// handshake used, and moves to transport mode with the read and write
/// buffers kept: the remote may write right after the handshake.
fn finish<T>(
    framed: Framed<T, Codec<snow::HandshakeState>>,
    (key, sig): (identity::PublicKey, Vec<u8>),
) -> std::io::Result<(PeerId, Output<T>)>
where
    T: AsyncRead + AsyncWrite,
{
    let mut parts = framed.into_parts().map_codec(Some);
    let codec = parts.codec.take().ok_or_else(|| err("Noise", "no session"))?;
    let remote = codec
        .session
        .get_remote_static()
        .and_then(keys::PublicKey::from_slice)
        .ok_or_else(|| err("Noise", "no static key"))?;
    if !key.verify(&[keys::STATIC_KEY_DOMAIN.as_bytes(), remote.as_ref()].concat(), &sig) {
        return Err(err("the identity", "its signature over the static key doesn't check"));
    }
    let transport = codec.session.into_transport_mode().map_err(|e| err("Noise", e))?;
    let framed = Framed::from_parts(parts.map_codec(|_| Codec::new(transport)));
    Ok((key.to_peer_id(), Output::new(framed)))
}

/// Which security each new connection got, from the transport until the
/// swarm reports the connection and the host takes it: keyed by the peer,
/// the side and the remote address the swarm reports with it.
#[derive(Default)]
pub struct SecurityTable {
    pending: Mutex<VecDeque<Pending>>,
}

struct Pending {
    at: Instant,
    peer: PeerId,
    dialer: bool,
    remote: Multiaddr,
    security: Security,
}

/// Entries older than this are dropped: a connection the swarm refused.
const PENDING_FOR: Duration = Duration::from_secs(120);
/// At most this many entries.
const MAX_PENDING: usize = 1024;

impl SecurityTable {
    fn record(&self, peer: PeerId, endpoint: &ConnectedPoint, security: Security) {
        let mut p = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        while p.front().is_some_and(|e| now.duration_since(e.at) > PENDING_FOR) || p.len() >= MAX_PENDING {
            p.pop_front();
        }
        p.push_back(Pending {
            at: now,
            peer,
            dialer: endpoint.is_dialer(),
            remote: endpoint.get_remote_address().clone(),
            security,
        });
    }

    /// The security of the connection the swarm reports as established
    /// with `peer` at `endpoint`. A QUIC connection is [`Security::Quic`].
    /// None when nothing was recorded for it.
    pub fn take(&self, peer: &PeerId, endpoint: &ConnectedPoint) -> Option<Security> {
        let remote = endpoint.get_remote_address();
        if is_quic(remote) {
            return Some(Security::Quic);
        }
        let mut p = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        let at = p.iter().rposition(|e| &e.peer == peer && e.dialer == endpoint.is_dialer() && &e.remote == remote)?;
        p.remove(at).map(|e| e.security)
    }
}

/// Whether an address is a QUIC one.
pub fn is_quic(a: &Multiaddr) -> bool {
    a.iter().any(|p| matches!(p, libp2p::multiaddr::Protocol::QuicV1 | libp2p::multiaddr::Protocol::Quic))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The handshake's own messages, without libp2p: three messages, both
    /// sides end with the same keys, and data goes both ways.
    fn handshake(psk_i: Option<[u8; 32]>, psk_r: Option<[u8; 32]>) -> Result<(), snow::Error> {
        let (ki, kr) = (keys::Keypair::new().unwrap(), keys::Keypair::new().unwrap());
        let p = keys::PARAMS_XX_PSK3.clone();
        let mut i = keys::noise_params_into_builder(p.clone(), b"x", ki.secret())?.build_initiator()?;
        let mut r = keys::noise_params_into_builder(p, b"x", kr.secret())?.build_responder()?;
        let (mut buf, mut out) = (vec![0u8; 65535], vec![0u8; 65535]);
        let n = i.write_message(&[1; ENCAPSULATION_KEY_BYTES], &mut buf)?;
        r.read_message(&buf[..n], &mut out)?;
        if let Some(k) = psk_r {
            r.set_psk(3, &k)?;
        }
        let n = r.write_message(&[2; CIPHERTEXT_BYTES], &mut buf)?;
        i.read_message(&buf[..n], &mut out)?;
        if let Some(k) = psk_i {
            i.set_psk(3, &k)?;
        }
        let n = i.write_message(b"id", &mut buf)?;
        r.read_message(&buf[..n], &mut out)?;
        let (mut ti, mut tr) = (i.into_transport_mode()?, r.into_transport_mode()?);
        let n = ti.write_message(b"hello", &mut buf)?;
        let m = tr.read_message(&buf[..n], &mut out)?;
        assert_eq!(&out[..m], b"hello");
        Ok(())
    }

    #[test]
    fn the_handshake_needs_the_same_secret_on_both_sides() {
        handshake(Some([7; 32]), Some([7; 32])).unwrap();
        assert!(matches!(handshake(Some([7; 32]), Some([8; 32])), Err(snow::Error::Decrypt)), "another secret");
        assert!(handshake(None, Some([7; 32])).is_err(), "no secret on one side");
    }

    #[test]
    fn an_identity_round_trips_and_a_cut_one_is_refused() {
        let k = Keypair::generate_ed25519();
        let a = keys::Keypair::new().unwrap().into_authentic(&k).unwrap();
        let b = identity_payload(&a.identity);
        let (key, sig) = parse_identity(&b).unwrap();
        assert_eq!(key, k.public());
        assert_eq!(sig, a.identity.signature);
        assert!(parse_identity(&b[..1]).is_err());
        assert!(parse_identity(&b[..b.len() - sig.len()]).is_err(), "no signature");
        assert!(parse_identity(&[0, 200, 1, 2]).is_err(), "a length past the end");
    }

    #[test]
    fn quic_is_told_apart_and_the_table_keeps_each_connection() {
        let t = SecurityTable::default();
        let peer = PeerId::random();
        let tcp: Multiaddr = "/ip4/192.0.2.1/tcp/4529".parse().unwrap();
        let quic: Multiaddr = "/ip4/192.0.2.1/udp/4529/quic-v1".parse().unwrap();
        let dial = |a: &Multiaddr| ConnectedPoint::Dialer {
            address: a.clone(),
            role_override: libp2p::core::Endpoint::Dialer,
            port_use: libp2p::core::transport::PortUse::New,
        };
        assert_eq!(t.take(&peer, &dial(&quic)), Some(Security::Quic));
        assert_eq!(t.take(&peer, &dial(&tcp)), None, "nothing recorded");
        t.record(peer, &dial(&tcp), Security::Hybrid);
        let inbound = ConnectedPoint::Listener {
            local_addr: tcp.clone(),
            send_back_addr: "/ip4/192.0.2.9/tcp/5000".parse().unwrap(),
        };
        t.record(peer, &inbound, Security::Classical);
        assert_eq!(t.take(&peer, &dial(&tcp)), Some(Security::Hybrid));
        assert_eq!(t.take(&peer, &inbound), Some(Security::Classical));
        assert_eq!(t.take(&peer, &inbound), None, "each taken once");
        assert!(
            Security::Hybrid.post_quantum() && !Security::Classical.post_quantum() && !Security::Quic.post_quantum()
        );
    }
}
