//! The providers this computer uses. Each [`ProviderEntry`] has the shape
//! of the chain's provider record: a contact of at most 3 addresses, the
//! account when known, and the serving keys the record lists as active.
//! Without the chain the entries come from the config's `providers`;
//! [`ProviderList::new`] is the one place they come in, and the chain's
//! reader of provider records fills the same type in their place.
//!
//! This computer dials a listed provider at its contact addresses and at no
//! other, and asks it on `/6529/ai/1/docs` for its own document and
//! standing offers. A contact address may end in `/p2p/<peer ID>`, and then
//! only that peer is taken. Without it, the peer that answers at the
//! address is the provider: an onion address proves its service's key, and
//! libp2p's handshake gives the peer ID. A direct address proves nothing
//! of who answers. The document counts when it names that peer, its
//! authorization recovers to an account and lists the signing key, the
//! account is the entry's when the entry names one, and the signing key
//! is one of the entry's keys when it lists any. Only the offers signed by
//! the document's key are kept.
//!
//! It asks again every [`crate::Timing::refresh`], 5 minutes unless a test
//! shortens it, and whenever a new connection to the provider comes up. A
//! provider that served no document is asked again within 30 s. A computer
//! with no list fetches nothing, and still answers those that ask it for
//! its own document.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use ai_keys::Address;
use futures::io::AsyncWriteExt as _;
use libp2p::multiaddr::Protocol;
use libp2p::swarm::ConnectionId;
use libp2p::{Multiaddr, PeerId};
use tokio::sync::{watch, Notify};
use tokio::task::JoinHandle;

use crate::book::Verdict;
use crate::doc::check_doc;
use crate::frames::{DocsAnswer, DocsRequest, MAX_DOCS_ANSWER, VERSION};
use crate::host::{lock, now_ms, peer_of, Command, Inner};
use crate::network::DOCS_PROTOCOL;
use crate::signed::{parse32, short_key};
use crate::wire::{read_frame, write_frame};

/// The most addresses in a contact, as in the chain's provider record.
pub const MAX_CONTACT: usize = 3;
/// The most bytes of one contact address, without `/p2p`, in the binary
/// form the chain's provider record holds.
pub const MAX_CONTACT_BYTES: usize = 64;
/// A provider that served no document, or whose answer was refused, is
/// asked again after this, or after the refresh when that is sooner.
const RETRY: Duration = Duration::from_secs(30);
/// The most time one fetch may take, the stream's opening included.
const FETCH_WAIT: Duration = Duration::from_secs(20);
/// The longest problem kept for the page, in characters.
const MAX_PROBLEM: usize = 300;

/// A provider to use, shaped as the chain's provider record names one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderEntry {
    /// Where it takes connections: 1 to 3 multiaddrs, its onion address
    /// unless it chose direct connections too. Each may end in
    /// `/p2p/<peer ID>`, and then names the only peer taken; all that do
    /// name the same one.
    pub contact: Vec<Multiaddr>,
    /// The account its document must carry, when known.
    pub account: Option<Address>,
    /// The serving keys its document may be signed by: the record's active
    /// keys, once the chain's reader fills them. Empty takes any key the
    /// document's authorization lists, as the config's entries do.
    pub keys: Vec<[u8; 32]>,
}

impl ProviderEntry {
    /// An entry with one contact address and nothing else.
    pub fn at(addr: Multiaddr) -> ProviderEntry {
        ProviderEntry { contact: vec![addr], account: None, keys: Vec::new() }
    }

    /// The peer ID its contact names, if any.
    pub fn peer(&self) -> Option<PeerId> {
        self.contact.iter().find_map(peer_of)
    }

    /// Checks the contact.
    ///
    /// # Errors
    ///
    /// None or more than 3 addresses, one over 64 bytes, or two peer IDs.
    pub fn check(&self) -> Result<(), String> {
        let n = self.contact.len();
        if n == 0 || n > MAX_CONTACT {
            return Err(format!("contact gives {n} addresses, and takes 1 to {MAX_CONTACT}"));
        }
        let peer = self.peer();
        for a in &self.contact {
            let bare = without_peer(a);
            if bare.is_empty() {
                return Err(format!("contact address {a} has no address before /p2p"));
            }
            if bare.to_vec().len() > MAX_CONTACT_BYTES {
                return Err(format!(
                    "contact address {bare} is {} bytes, over the {MAX_CONTACT_BYTES} a provider record holds",
                    bare.to_vec().len()
                ));
            }
            if peer_of(a).is_some_and(|p| Some(p) != peer) {
                return Err(format!(
                    "contact names two peer IDs, {} and {}",
                    peer.map(|p| p.to_string()).unwrap_or_default(),
                    a
                ));
            }
        }
        Ok(())
    }
}

/// `addr` without its `/p2p/<peer ID>`.
fn without_peer(addr: &Multiaddr) -> Multiaddr {
    addr.iter().filter(|p| !matches!(p, Protocol::P2p(_))).collect()
}

/// What this computer got from a listed provider.
#[derive(Clone, Debug, Default)]
pub(crate) struct Fetched {
    /// Unix milliseconds of the last answer whose document it kept.
    pub at: Option<u64>,
    /// Why the last dial or fetch failed, until a fetch succeeds.
    pub problem: Option<String>,
}

/// One entry's state.
#[derive(Clone, Debug, Default)]
struct State {
    /// Its peer: the contact's `/p2p`, or the peer that answered the last
    /// dial to the contact.
    peer: Option<PeerId>,
    /// The dial to the contact under way.
    dialing: Option<ConnectionId>,
    /// Without a peer ID in the contact, the address dialed next: each
    /// failed dial moves on to the next.
    next: usize,
    fetched: Fetched,
}

/// The providers list, and what came of each provider on it.
pub(crate) struct ProviderList {
    entries: Vec<ProviderEntry>,
    states: Mutex<Vec<State>>,
    /// Woken when identify names this network for a listed provider, so its
    /// document is fetched at once.
    pub wake: Notify,
}

/// How to dial an entry, as [`ProviderList::plan`] gives it.
pub(crate) enum Plan {
    /// The contact names this peer: dial it at these addresses.
    Peer(PeerId, Vec<Multiaddr>),
    /// The contact names no peer: dial whoever answers at this address.
    Anyone(Multiaddr),
}

impl ProviderList {
    /// The list of `entries`.
    ///
    /// # Errors
    ///
    /// An entry whose contact [`ProviderEntry::check`] refuses.
    pub fn new(entries: Vec<ProviderEntry>) -> Result<ProviderList, String> {
        for (i, e) in entries.iter().enumerate() {
            e.check().map_err(|why| format!("provider {}: {why}", i + 1))?;
        }
        let states = entries.iter().map(|e| State { peer: e.peer(), ..State::default() }).collect();
        Ok(ProviderList { entries, states: Mutex::new(states), wake: Notify::new() })
    }

    pub fn entries(&self) -> &[ProviderEntry] {
        &self.entries
    }

    /// Entry `i`'s peer, once known.
    pub fn peer(&self, i: usize) -> Option<PeerId> {
        lock(&self.states).get(i).and_then(|s| s.peer)
    }

    /// The entry whose peer is `peer`.
    pub fn index_of(&self, peer: &PeerId) -> Option<usize> {
        lock(&self.states).iter().position(|s| s.peer == Some(*peer))
    }

    pub fn listed(&self, peer: &PeerId) -> bool {
        self.index_of(peer).is_some()
    }

    /// The contact of the entry whose peer is `peer`.
    pub fn contact_of(&self, peer: &PeerId) -> Option<&[Multiaddr]> {
        self.index_of(peer).map(|i| self.entries[i].contact.as_slice())
    }

    pub fn fetched(&self, i: usize) -> Fetched {
        lock(&self.states).get(i).map(|s| s.fetched.clone()).unwrap_or_default()
    }

    /// Records a fetch's outcome for entry `i`.
    pub fn note(&self, i: usize, outcome: Result<(), String>) {
        if let Some(s) = lock(&self.states).get_mut(i) {
            match outcome {
                Ok(()) => {
                    s.fetched.at = Some(now_ms());
                    s.fetched.problem = None;
                }
                Err(why) => s.fetched.problem = Some(why.chars().take(MAX_PROBLEM).collect()),
            }
        }
    }

    /// Records a problem for every entry whose peer is `peer`.
    pub fn note_peer(&self, peer: &PeerId, why: &str) {
        for s in lock(&self.states).iter_mut().filter(|s| s.peer == Some(*peer)) {
            s.fetched.problem = Some(why.chars().take(MAX_PROBLEM).collect());
        }
    }

    /// How to dial entry `i` at `addrs`, the contact addresses this
    /// computer's transport dials. None when a dial is under way, or the
    /// entry is this computer.
    pub fn plan(&self, i: usize, addrs: Vec<Multiaddr>, local: &PeerId) -> Option<Plan> {
        let mut states = lock(&self.states);
        let s = states.get_mut(i)?;
        if s.dialing.is_some() || s.peer == Some(*local) {
            return None;
        }
        if addrs.is_empty() {
            return None;
        }
        Some(match self.entries[i].peer() {
            Some(p) => Plan::Peer(p, addrs),
            None => Plan::Anyone(without_peer(&addrs[s.next % addrs.len()])),
        })
    }

    /// A dial to entry `i` started, as `id`.
    pub fn dialing(&self, i: usize, id: ConnectionId) {
        if let Some(s) = lock(&self.states).get_mut(i) {
            s.dialing = Some(id);
        }
    }

    /// Connection `id` came up with `peer`: the entry dialed as `id` has
    /// that peer from now on.
    pub fn connected(&self, id: ConnectionId, peer: PeerId) {
        if let Some(s) = lock(&self.states).iter_mut().find(|s| s.dialing == Some(id)) {
            s.dialing = None;
            s.peer = Some(peer);
        }
    }

    /// Dial `id` failed: why, and whether it reached this computer itself.
    pub fn dial_failed(&self, id: ConnectionId, why: String, local: Option<PeerId>) {
        if let Some(s) = lock(&self.states).iter_mut().find(|s| s.dialing == Some(id)) {
            s.dialing = None;
            s.next = s.next.wrapping_add(1);
            if local.is_some() {
                s.peer = local;
            } else {
                s.fetched.problem = Some(why.chars().take(MAX_PROBLEM).collect());
            }
        }
    }

    /// Records that entry `i`'s contact gives no address this computer
    /// dials.
    pub fn undialable(&self, i: usize, why: String) {
        if let Some(s) = lock(&self.states).get_mut(i) {
            s.fetched.problem = Some(why);
        }
    }
}

/// The length of `v` as JSON, as a provider measures what it signs.
fn encoded_len(v: &impl serde::Serialize) -> usize {
    serde_json::to_vec(v).map_or(usize::MAX, |b| b.len())
}

/// Dials each listed provider that has no connection, every 10 s, and
/// fetches each one's document when it is due. With a refresh shorter
/// than 10 s, as in tests, it looks that often instead, so a retry isn't
/// held back to the next 10 s.
pub(crate) async fn keep(inner: Arc<Inner>, mut stop: watch::Receiver<bool>) {
    let every = inner.timing.refresh.clamp(Duration::from_millis(100), Duration::from_secs(10));
    let mut tick = tokio::time::interval(every);
    let mut running: Vec<JoinHandle<()>> = Vec::new();
    loop {
        tokio::select! {
            _ = stop.changed() => break,
            _ = tick.tick() => {}
            _ = inner.listed.wake.notified() => {}
        }
        running.retain(|h| !h.is_finished());
        for i in 0..inner.listed.entries().len() {
            let peer = inner.listed.peer(i);
            if peer == Some(inner.local_peer) {
                continue;
            }
            match peer.and_then(|p| due(&inner, &p).map(|d| (p, d))) {
                None => inner.send(Command::Dial(i)),
                Some((peer, true)) => {
                    let inner = inner.clone();
                    running.push(tokio::spawn(async move {
                        // A fetch that kept the document noted it already.
                        if let Err(why) = fetch(&inner, i, &peer).await {
                            log::info!("network: provider {peer}: {why}");
                            inner.listed.note(i, Err(why));
                        }
                    }));
                }
                Some((_, false)) => {}
            }
        }
    }
    for h in running {
        h.abort();
    }
}

/// None when `peer` has no connection; else whether its document is due,
/// marking the fetch as started when it is. A new connection starts with
/// none fetched, so each one fetches once identify names this network.
fn due(inner: &Inner, peer: &PeerId) -> Option<bool> {
    let held = lock(&inner.book).holds_peer(peer);
    let wait = if held { inner.timing.refresh } else { inner.timing.refresh.min(RETRY) };
    let mut peers = lock(&inner.peers);
    let p = peers.get_mut(peer).filter(|p| p.connections > 0)?;
    let due = p.identified == Some(true) && p.synced.is_none_or(|t| t.elapsed() >= wait);
    if due {
        p.synced = Some(std::time::Instant::now());
    }
    Some(due)
}

/// Asks `peer`, entry `i`'s, for its document and offers, and keeps what
/// passes.
async fn fetch(inner: &Arc<Inner>, i: usize, peer: &PeerId) -> Result<(), String> {
    let work = async {
        let mut stream =
            inner.control().open_stream(*peer, DOCS_PROTOCOL).await.map_err(|e| format!("no docs stream: {e}"))?;
        write_frame(&mut stream, &DocsRequest { version: VERSION }, 1024).await.map_err(|e| e.to_string())?;
        let answer: DocsAnswer = read_frame(&mut stream, MAX_DOCS_ANSWER).await.map_err(|e| e.to_string())?;
        let _ = stream.close().await;
        Ok::<DocsAnswer, String>(answer)
    };
    let answer = tokio::time::timeout(FETCH_WAIT, work)
        .await
        .map_err(|_| format!("no answer on {DOCS_PROTOCOL} in {} s", FETCH_WAIT.as_secs()))??;
    take(inner, i, peer, answer, now_ms())
}

/// Keeps what `peer`, the peer of entry `i`, answered at `now`: its
/// document when it passes the checks the module names, and the offers
/// signed by that document's key. A document that fails is refused whole,
/// offers and all, before the book sees it. A document kept is noted as
/// the entry's fetch while the book is still locked, so the page never
/// shows the provider's document without the time it came.
pub(crate) fn take(inner: &Inner, i: usize, peer: &PeerId, answer: DocsAnswer, now: u64) -> Result<(), String> {
    let entry = &inner.listed.entries()[i];
    let Some(doc) = answer.doc else {
        // Only the peer itself can say so, over its own connection.
        lock(&inner.book).drop_peer(peer);
        return Err("it serves no provider document now".into());
    };
    if doc.body.peer.parse::<PeerId>().ok() != Some(*peer) {
        let named: String = doc.body.peer.chars().take(64).collect();
        return Err(format!("it answered with a document for peer {named:?}, not for {peer}, the peer that answered"));
    }
    // A provider publishes no larger document or offer than these, so a
    // requester takes none.
    let size = encoded_len(&doc);
    if size > crate::MAX_DOC_BYTES {
        return Err(format!(
            "its document is refused: {size} bytes, over the {} a provider signs",
            crate::MAX_DOC_BYTES
        ));
    }
    let c = check_doc(&doc, &inner.net, now).map_err(|why| format!("its document is refused: {why}"))?;
    if let Some(want) = entry.account.filter(|a| *a != c.account) {
        return Err(format!("its document is for account {}, and the list names {want}", c.account));
    }
    // With the chain, the record's active serving keys fill `keys`, and a
    // document signed by any other key, even one its authorization lists,
    // is refused here.
    if !entry.keys.is_empty() && !entry.keys.contains(&c.key) {
        return Err(format!(
            "its document is signed by key {}, which is not among the provider's active keys",
            short_key(&c.key)
        ));
    }
    let mut book = lock(&inner.book);
    let why = match book.accept_doc(doc, now) {
        Verdict::Accept => None,
        // The document held already, or one signed too soon after it.
        Verdict::Ignore(why) => Some(why),
        Verdict::Reject(why) => return Err(format!("its document is refused: {why}")),
    };
    let Some(key) = book.key_of_peer(peer) else {
        return Err(format!("its document is not kept: {}", why.unwrap_or_default()));
    };
    let mut kept = 0usize;
    for offer in answer.offers {
        if parse32(&offer.key).ok() != Some(key) {
            log::debug!("network: {peer} answered with an offer of another key; dropped");
            continue;
        }
        let size = encoded_len(&offer);
        if size > crate::MAX_OFFER_BYTES {
            log::info!(
                "network: {peer}'s offer is {size} bytes, over the {} a provider signs; dropped",
                crate::MAX_OFFER_BYTES
            );
            continue;
        }
        match book.accept_offer(offer, now) {
            Verdict::Accept => kept += 1,
            Verdict::Ignore(_) => {}
            Verdict::Reject(why) => log::info!("network: {peer}'s offer is refused: {why}"),
        }
    }
    inner.listed.note(i, Ok(()));
    drop(book);
    log::debug!("network: kept {peer}'s document and {kept} new offers");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const PEER: &str = "12D3KooWHxtAdzWjDiGZ6RnCMoNt3Aw1JuDszFJYeMXFbt1RsPDy";
    const ONION: &str = "/onion3/2gzyxa5ihm7nsggfxnu52rck2vv4rvmdlkiu3zzui5du4xyclen53wid:4529";

    fn a(s: &str) -> Multiaddr {
        s.parse().unwrap()
    }

    fn entry(contact: &[&str]) -> ProviderEntry {
        ProviderEntry { contact: contact.iter().map(|s| a(s)).collect(), account: None, keys: vec![] }
    }

    /// A contact holds what a provider record holds: 1 to 3 addresses of at
    /// most 64 bytes, with or without one peer ID.
    #[test]
    fn a_contact_is_shaped_as_the_records() {
        let other = libp2p::identity::Keypair::generate_ed25519().public().to_peer_id();
        let tcp = "/ip4/198.51.100.7/tcp/4529";
        let quic = "/ip6/2001:db8::7/udp/4529/quic-v1";
        for ok in [vec![ONION], vec![ONION, tcp, quic], vec![&format!("{ONION}/p2p/{PEER}") as &str, tcp]] {
            entry(&ok).check().unwrap();
        }
        assert_eq!(entry(&[ONION]).peer(), None, "an onion address alone names no peer");
        assert_eq!(entry(&[tcp, &format!("{tcp}/p2p/{PEER}")]).peer(), Some(PEER.parse().unwrap()));
        let two_peers = [format!("{tcp}/p2p/{PEER}"), format!("{quic}/p2p/{other}")];
        for (bad, why) in [
            (vec![], "takes 1 to 3"),
            (vec![ONION, tcp, quic, tcp], "takes 1 to 3"),
            (vec![two_peers[0].as_str(), two_peers[1].as_str()], "two peer IDs"),
            (
                vec!["/dns4/a-host-name-far-too-long-for-the-sixty-four-bytes-of-a-record.example.org/tcp/4529"],
                "over the 64",
            ),
        ] {
            let e = entry(&bad).check().unwrap_err();
            assert!(e.contains(why), "{why}: {e}");
        }
        let e = ProviderList::new(vec![entry(&[ONION]), entry(&[])]).err().unwrap();
        assert!(e.starts_with("provider 2: "), "{e}");
    }

    /// Without a peer ID, each failed dial tries the next address, and the
    /// peer that answers becomes the entry's.
    #[test]
    fn a_contact_without_a_peer_id_takes_the_peer_that_answers() {
        let local = libp2p::identity::Keypair::generate_ed25519().public().to_peer_id();
        let tcp = "/ip4/198.51.100.7/tcp/4529";
        let quic = "/ip4/198.51.100.7/udp/4529/quic-v1";
        let list = ProviderList::new(vec![entry(&[tcp, quic])]).unwrap();
        let addrs = list.entries()[0].contact.clone();
        let first = ConnectionId::new_unchecked(1);
        assert!(matches!(list.plan(0, addrs.clone(), &local), Some(Plan::Anyone(x)) if x == a(tcp)));
        list.dialing(0, first);
        assert!(list.plan(0, addrs.clone(), &local).is_none(), "one dial at a time");
        list.dial_failed(first, "dialing it failed: refused".into(), None);
        assert!(list.fetched(0).problem.unwrap().contains("refused"));
        assert!(matches!(list.plan(0, addrs.clone(), &local), Some(Plan::Anyone(x)) if x == a(quic)), "the next");
        let second = ConnectionId::new_unchecked(2);
        list.dialing(0, second);
        let peer: PeerId = PEER.parse().unwrap();
        list.connected(second, peer);
        assert_eq!((list.peer(0), list.index_of(&peer)), (Some(peer), Some(0)));
        assert_eq!(list.contact_of(&peer).unwrap(), &addrs[..]);
        // A contact that reaches this computer itself is never dialed again.
        let mine = ProviderList::new(vec![entry(&[tcp])]).unwrap();
        mine.dialing(0, first);
        mine.dial_failed(first, String::new(), Some(local));
        assert!(mine.plan(0, addrs, &local).is_none());
        assert_eq!(mine.fetched(0).problem, None);
    }
}
