//! The providers this computer uses. Each [`ProviderEntry`] has the shape
//! of the chain's provider record: a contact of at most 3 addresses, the
//! account when known, and the serving keys the record lists as active.
//! The entries come from the config's `providers`, from the page, and later
//! from the chain's reader of provider records, each a
//! [`crate::ProviderSource`]. [`ProviderList::new`] and
//! [`ProviderList::replace`] are the only places they come in, and the list
//! changes while the host runs.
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
use crate::sources::Source;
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

/// The providers list, and what came of each provider on it. The list
/// changes while the host runs ([`ProviderList::replace`]), so each entry
/// is named by an ID it keeps while it stays on the list, never by its
/// place in it.
pub(crate) struct ProviderList {
    slots: Mutex<Slots>,
    /// Woken when identify names this network for a listed provider, or the
    /// list changes, so documents are fetched and new entries dialed at once.
    pub wake: Notify,
}

struct Slots {
    /// The last ID given.
    last_id: u64,
    list: Vec<Slot>,
    /// The peers of entries that left the list, newest last, so an entry
    /// that comes back takes its peer, and the connection it may still
    /// have, again.
    forgotten: Vec<(ProviderEntry, PeerId)>,
}

/// The most entries whose peers the list remembers after they left it.
const MAX_FORGOTTEN: usize = 256;

/// What a list change did to the peers it knew.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Changed {
    /// The peers of the entries that left, leaving out any peer that an
    /// entry that stays has.
    pub gone: Vec<PeerId>,
    /// The peers of entries that came back to the list.
    pub back: Vec<PeerId>,
}

struct Slot {
    id: u64,
    entry: ProviderEntry,
    source: Source,
    state: State,
}

/// An entry on the list, as the page shows it.
pub(crate) struct Listed {
    pub entry: ProviderEntry,
    pub source: Source,
    pub peer: Option<PeerId>,
    pub fetched: Fetched,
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
    pub fn new(entries: Vec<(ProviderEntry, Source)>) -> Result<ProviderList, String> {
        let slots = Slots { last_id: 0, list: Vec::new(), forgotten: Vec::new() };
        let list = ProviderList { slots: Mutex::new(slots), wake: Notify::new() };
        list.replace(entries)?;
        Ok(list)
    }

    /// Puts `entries` in the list's place. An entry already on it keeps its
    /// ID, its peer and what came of it; an entry given twice is listed once,
    /// under its first source; an entry that left and comes back takes the
    /// peer it had. Returns the peers of the entries that left and came
    /// back.
    ///
    /// # Errors
    ///
    /// An entry whose contact [`ProviderEntry::check`] refuses. The list
    /// stays as it was.
    pub fn replace(&self, entries: Vec<(ProviderEntry, Source)>) -> Result<Changed, String> {
        for (i, (e, source)) in entries.iter().enumerate() {
            e.check().map_err(|why| format!("provider {} from the {source}: {why}", i + 1))?;
        }
        let mut slots = lock(&self.slots);
        let mut old = std::mem::take(&mut slots.list);
        let mut list: Vec<Slot> = Vec::with_capacity(entries.len());
        let mut back = Vec::new();
        for (entry, source) in entries {
            if list.iter().any(|s| s.entry == entry) {
                continue;
            }
            match old.iter().position(|s| s.entry == entry) {
                Some(at) => {
                    let mut s = old.swap_remove(at);
                    s.source = source;
                    list.push(s);
                }
                None => {
                    slots.last_id += 1;
                    let known = slots.forgotten.iter().position(|(e, _)| *e == entry);
                    let peer = match known {
                        Some(at) => {
                            let (_, p) = slots.forgotten.remove(at);
                            back.push(p);
                            Some(p)
                        }
                        None => entry.peer(),
                    };
                    let state = State { peer, ..State::default() };
                    list.push(Slot { id: slots.last_id, entry, source, state });
                }
            }
        }
        let mut gone: Vec<PeerId> = old.iter().filter_map(|s| s.state.peer).collect();
        gone.retain(|p| !list.iter().any(|s| s.state.peer == Some(*p)));
        gone.sort();
        gone.dedup();
        for s in old {
            if let Some(p) = s.state.peer {
                slots.forgotten.retain(|(e, _)| *e != s.entry);
                slots.forgotten.push((s.entry, p));
            }
        }
        let over = slots.forgotten.len().saturating_sub(MAX_FORGOTTEN);
        slots.forgotten.drain(..over);
        slots.list = list;
        drop(slots);
        self.wake.notify_one();
        Ok(Changed { gone, back })
    }

    fn with<T>(&self, id: u64, f: impl FnOnce(&mut Slot) -> T) -> Option<T> {
        lock(&self.slots).list.iter_mut().find(|s| s.id == id).map(f)
    }

    /// The IDs of the entries, in the list's order.
    pub fn ids(&self) -> Vec<u64> {
        lock(&self.slots).list.iter().map(|s| s.id).collect()
    }

    /// Whether entry `id` is still on the list.
    pub fn has(&self, id: u64) -> bool {
        self.with(id, |_| ()).is_some()
    }

    pub fn entry(&self, id: u64) -> Option<ProviderEntry> {
        self.with(id, |s| s.entry.clone())
    }

    /// Every entry, in the list's order, with what came of it.
    pub fn snapshot(&self) -> Vec<Listed> {
        lock(&self.slots)
            .list
            .iter()
            .map(|s| Listed {
                entry: s.entry.clone(),
                source: s.source,
                peer: s.state.peer,
                fetched: s.state.fetched.clone(),
            })
            .collect()
    }

    /// Entry `id`'s peer, once known.
    pub fn peer(&self, id: u64) -> Option<PeerId> {
        self.with(id, |s| s.state.peer).flatten()
    }

    /// The entry whose peer is `peer`.
    pub fn id_of(&self, peer: &PeerId) -> Option<u64> {
        lock(&self.slots).list.iter().find(|s| s.state.peer == Some(*peer)).map(|s| s.id)
    }

    pub fn listed(&self, peer: &PeerId) -> bool {
        self.id_of(peer).is_some()
    }

    /// The contact of the entry whose peer is `peer`.
    pub fn contact_of(&self, peer: &PeerId) -> Option<Vec<Multiaddr>> {
        lock(&self.slots).list.iter().find(|s| s.state.peer == Some(*peer)).map(|s| s.entry.contact.clone())
    }

    #[cfg(test)]
    pub fn fetched(&self, id: u64) -> Fetched {
        self.with(id, |s| s.state.fetched.clone()).unwrap_or_default()
    }

    /// Records a fetch's outcome for entry `id`.
    pub fn note(&self, id: u64, outcome: Result<(), String>) {
        self.with(id, |s| match outcome {
            Ok(()) => {
                s.state.fetched.at = Some(now_ms());
                s.state.fetched.problem = None;
            }
            Err(why) => s.state.fetched.problem = Some(why.chars().take(MAX_PROBLEM).collect()),
        });
    }

    /// Records a problem for every entry whose peer is `peer`.
    pub fn note_peer(&self, peer: &PeerId, why: &str) {
        for s in lock(&self.slots).list.iter_mut().filter(|s| s.state.peer == Some(*peer)) {
            s.state.fetched.problem = Some(why.chars().take(MAX_PROBLEM).collect());
        }
    }

    /// How to dial entry `id` at `addrs`, the contact addresses this
    /// computer's transport dials. None when a dial is under way, or the
    /// entry is this computer.
    pub fn plan(&self, id: u64, addrs: Vec<Multiaddr>, local: &PeerId) -> Option<Plan> {
        self.with(id, |s| {
            if s.state.dialing.is_some() || s.state.peer == Some(*local) || addrs.is_empty() {
                return None;
            }
            Some(match s.entry.peer() {
                Some(p) => Plan::Peer(p, addrs),
                None => Plan::Anyone(without_peer(&addrs[s.state.next % addrs.len()])),
            })
        })
        .flatten()
    }

    /// A dial to entry `id` started, as `conn`.
    pub fn dialing(&self, id: u64, conn: ConnectionId) {
        self.with(id, |s| s.state.dialing = Some(conn));
    }

    /// Connection `conn` came up with `peer`: the entry dialed as `conn` has
    /// that peer from now on.
    pub fn connected(&self, conn: ConnectionId, peer: PeerId) {
        if let Some(s) = lock(&self.slots).list.iter_mut().find(|s| s.state.dialing == Some(conn)) {
            s.state.dialing = None;
            s.state.peer = Some(peer);
        }
    }

    /// Dial `conn` failed: why, and whether it reached this computer itself.
    pub fn dial_failed(&self, conn: ConnectionId, why: String, local: Option<PeerId>) {
        if let Some(s) = lock(&self.slots).list.iter_mut().find(|s| s.state.dialing == Some(conn)) {
            s.state.dialing = None;
            s.state.next = s.state.next.wrapping_add(1);
            if local.is_some() {
                s.state.peer = local;
            } else {
                s.state.fetched.problem = Some(why.chars().take(MAX_PROBLEM).collect());
            }
        }
    }

    /// Records that entry `id`'s contact gives no address this computer
    /// dials.
    pub fn undialable(&self, id: u64, why: String) {
        self.with(id, |s| s.state.fetched.problem = Some(why));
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
        for id in inner.listed.ids() {
            let peer = inner.listed.peer(id);
            if peer == Some(inner.local_peer) {
                continue;
            }
            match peer.and_then(|p| due(&inner, &p).map(|d| (p, d))) {
                None => inner.send(Command::Dial(id)),
                Some((peer, true)) => {
                    let inner = inner.clone();
                    running.push(tokio::spawn(async move {
                        // A fetch that kept the document noted it already.
                        if let Err(why) = fetch(&inner, id, &peer).await {
                            log::info!("network: provider {peer}: {why}");
                            inner.listed.note(id, Err(why));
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

/// Asks `peer`, entry `id`'s, for its document and offers, and keeps what
/// passes.
async fn fetch(inner: &Arc<Inner>, id: u64, peer: &PeerId) -> Result<(), String> {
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
    take(inner, id, peer, answer, now_ms())
}

/// Keeps what `peer`, the peer of entry `id`, answered at `now`: its
/// document when it passes the checks the module names, and the offers
/// signed by that document's key. A document that fails is refused whole,
/// offers and all, before the book sees it. A document kept is noted as
/// the entry's fetch while the book is still locked, so the page never
/// shows the provider's document without the time it came. An entry that
/// left the list meanwhile keeps nothing.
pub(crate) fn take(inner: &Inner, id: u64, peer: &PeerId, answer: DocsAnswer, now: u64) -> Result<(), String> {
    let gone = || "it is no longer on the providers list".to_string();
    let entry = inner.listed.entry(id).ok_or_else(gone)?;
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
    // Checked with the book locked: a list change drops the documents of
    // the entries that left only after it changed the list.
    if !inner.listed.has(id) {
        return Err(gone());
    }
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
    inner.listed.note(id, Ok(()));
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

    fn config(entries: Vec<ProviderEntry>) -> Vec<(ProviderEntry, Source)> {
        entries.into_iter().map(|e| (e, Source::Config)).collect()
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
        let e = ProviderList::new(config(vec![entry(&[ONION]), entry(&[])])).err().unwrap();
        assert!(e.starts_with("provider 2 from the config: "), "{e}");
    }

    /// Without a peer ID, each failed dial tries the next address, and the
    /// peer that answers becomes the entry's.
    #[test]
    fn a_contact_without_a_peer_id_takes_the_peer_that_answers() {
        let local = libp2p::identity::Keypair::generate_ed25519().public().to_peer_id();
        let tcp = "/ip4/198.51.100.7/tcp/4529";
        let quic = "/ip4/198.51.100.7/udp/4529/quic-v1";
        let list = ProviderList::new(config(vec![entry(&[tcp, quic])])).unwrap();
        let id = list.ids()[0];
        let addrs = list.entry(id).unwrap().contact;
        let first = ConnectionId::new_unchecked(1);
        assert!(matches!(list.plan(id, addrs.clone(), &local), Some(Plan::Anyone(x)) if x == a(tcp)));
        list.dialing(id, first);
        assert!(list.plan(id, addrs.clone(), &local).is_none(), "one dial at a time");
        list.dial_failed(first, "dialing it failed: refused".into(), None);
        assert!(list.fetched(id).problem.unwrap().contains("refused"));
        assert!(matches!(list.plan(id, addrs.clone(), &local), Some(Plan::Anyone(x)) if x == a(quic)), "the next");
        let second = ConnectionId::new_unchecked(2);
        list.dialing(id, second);
        let peer: PeerId = PEER.parse().unwrap();
        list.connected(second, peer);
        assert_eq!((list.peer(id), list.id_of(&peer)), (Some(peer), Some(id)));
        assert_eq!(list.contact_of(&peer).unwrap(), addrs);
        // A contact that reaches this computer itself is never dialed again.
        let mine = ProviderList::new(config(vec![entry(&[tcp])])).unwrap();
        let id = mine.ids()[0];
        mine.dialing(id, first);
        mine.dial_failed(first, String::new(), Some(local));
        assert!(mine.plan(id, addrs, &local).is_none());
        assert_eq!(mine.fetched(id).problem, None);
    }

    /// A list change keeps an entry that stays, with its ID, its peer and
    /// what came of it; names the peers that left; lists an entry given
    /// twice once; and leaves the list as it was when an entry is refused.
    #[test]
    fn the_list_changes_and_keeps_what_stays() {
        let local = libp2p::identity::Keypair::generate_ed25519().public().to_peer_id();
        let other = libp2p::identity::Keypair::generate_ed25519().public().to_peer_id();
        let tcp = "/ip4/198.51.100.7/tcp/4529";
        let named = format!("/ip4/198.51.100.8/tcp/4529/p2p/{PEER}");
        let list = ProviderList::new(config(vec![entry(&[tcp]), entry(&[&named])])).unwrap();
        let ids = list.ids();
        let conn = ConnectionId::new_unchecked(7);
        list.dialing(ids[0], conn);
        list.connected(conn, other);
        list.note(ids[0], Ok(()));
        let fetched = list.fetched(ids[0]).at;
        assert!(fetched.is_some());

        let third = entry(&["/ip4/198.51.100.9/tcp/4529"]);
        let changed = list
            .replace(vec![(entry(&[tcp]), Source::Page), (third.clone(), Source::Chain), (third.clone(), Source::Page)])
            .unwrap();
        assert_eq!(changed.gone, vec![PEER.parse::<PeerId>().unwrap()], "the named entry left");
        assert!(changed.back.is_empty());
        let now = list.ids();
        assert_eq!(now.len(), 2, "the entry given twice is listed once");
        assert_eq!(now[0], ids[0], "the entry that stays keeps its ID");
        assert_eq!((list.peer(now[0]), list.fetched(now[0]).at), (Some(other), fetched));
        assert!(!list.has(ids[1]));
        let snap = list.snapshot();
        assert_eq!((snap[0].source, snap[1].source), (Source::Page, Source::Chain));
        assert!(list.plan(ids[1], vec![a(tcp)], &local).is_none(), "an entry that left isn't dialed");

        let e = list.replace(vec![(entry(&[]), Source::Page)]).unwrap_err();
        assert!(e.starts_with("provider 1 from the page: "), "{e}");
        assert_eq!(list.ids(), now, "a refused list leaves it as it was");

        // An entry that leaves and comes back takes the peer it had, with
        // no dial: its contact names no peer.
        let changed = list.replace(vec![(third.clone(), Source::Chain)]).unwrap();
        assert_eq!(changed.gone, vec![other], "the entry without a peer ID left");
        let changed = list.replace(vec![(third, Source::Chain), (entry(&[tcp]), Source::Page)]).unwrap();
        assert_eq!(changed.back, vec![other]);
        let id = list.ids()[1];
        assert_eq!(list.peer(id), Some(other));
    }
}
