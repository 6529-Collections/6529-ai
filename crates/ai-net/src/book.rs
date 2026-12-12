//! What a computer knows of the network: the valid provider documents and
//! standing offers it holds, its own and those the listed providers
//! answered with on `/6529/ai/1/docs`.
//!
//! The rules, for each key and account:
//! - A document replaces the one held from its key only when its version is
//!   higher, and at most once a minute.
//! - An account's latest authorization counts, whether a document or a
//!   requester's proof of its account carried it. A document that carries
//!   an older `authVersion` than one already seen for its account is
//!   ignored, unless the latest still lists its key, and so is a
//!   requester's proof. A newer authorization drops every held document of
//!   the account whose key it no longer lists, with that key's offers.
//! - The latest authorization of an account outlives its documents, for at
//!   most [`MAX_GRANTS`] accounts without one.
//! - An offer needs a held document from its key, for the same account and
//!   peer, that lists its model. It replaces the one held for its key and
//!   model at most once every 5 minutes, unless the held one expired.
//! - Everything else expires at the time it carries.

use std::collections::{BTreeMap, HashMap, HashSet};

use ai_keys::{Address, B32};
use libp2p::PeerId;
use tokio::sync::watch;

use crate::doc::{check_doc, check_offer, network_model_id, CheckedDoc, CheckedOffer, Offer, ProviderDoc, MAX_MODELS};
use crate::grant::{outranks, GrantProof, VerifiedGrant};
use crate::network::NetworkId;
use crate::signed::{hex32, Signed};

/// A new document from one key counts at most this often.
pub const DOC_INTERVAL_MS: u64 = 60_000;
/// A new offer for one key and model counts at most this often.
pub const OFFER_INTERVAL_MS: u64 = 5 * 60_000;
/// The most documents a computer holds; past it, new keys are ignored.
pub const MAX_DOCS: usize = 4096;
/// The most accounts whose latest authorization a computer keeps with no
/// document of theirs held. Past it, the one seen longest ago is forgotten,
/// and a key it left out counts again on this computer until a document or
/// a proof carries that authorization again.
pub const MAX_GRANTS: usize = 4096;

/// What came of a document or an offer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Valid and new: kept.
    Accept,
    /// Valid, but old, early or not useful now: dropped.
    Ignore(String),
    /// Invalid: dropped, and the page says why beside the provider that
    /// sent it.
    Reject(String),
}

struct HeldDoc {
    signed: Signed<ProviderDoc>,
    checked: CheckedDoc,
}

struct HeldOffer {
    signed: Signed<Offer>,
    checked: CheckedOffer,
}

/// One provider that offers a model, as routing sees it. Routing dials it
/// at the addresses the providers list gives, never at its document's.
#[derive(Clone, Debug)]
pub struct Candidate {
    pub key: [u8; 32],
    pub account: Address,
    pub peer: PeerId,
    pub offer: Offer,
    /// The key's place in the authorization the provider's document
    /// carries, which its typed receipts name as `keyIndex`.
    pub key_index: u16,
}

/// A model on the network, with how many providers offer it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelGroup {
    /// `<name>@<first 8 hex of the model's ID>`.
    pub id: String,
    /// The name most of its providers give it.
    pub name: String,
    /// Every name its providers give it: two registry indexes can list one
    /// manifest under two names.
    pub names: Vec<String>,
    pub model_id: B32,
    pub class: String,
    /// What it does, as most of its providers say: one of
    /// [`crate::call::MODALITIES`].
    pub modality: String,
    pub providers: usize,
    /// The lowest prices any of its providers asks, per million tokens in
    /// base units: 0 when one serves it free.
    pub prices: ai_pay::tab::Prices,
}

/// The latest authorization known for an account.
struct Latest {
    grant: GrantProof,
    /// The keys it lists.
    keys: Vec<[u8; 32]>,
    /// When a document or a proof last carried it, Unix milliseconds.
    seen: u64,
}

/// The documents and offers a computer holds.
pub struct Book {
    net: NetworkId,
    docs: HashMap<[u8; 32], HeldDoc>,
    /// Each account's latest authorization seen in a valid document or a
    /// requester's proof.
    latest: HashMap<Address, Latest>,
    offers: HashMap<([u8; 32], B32), HeldOffer>,
    /// Counts the newer authorizations taken, so the streams that a
    /// requester's proof opened check their key again.
    newer: watch::Sender<u64>,
}

impl Book {
    pub fn new(net: NetworkId) -> Book {
        Book { net, docs: HashMap::new(), latest: HashMap::new(), offers: HashMap::new(), newer: watch::channel(0).0 }
    }

    /// Takes a document received at `now`, Unix milliseconds.
    pub fn accept_doc(&mut self, doc: Signed<ProviderDoc>, now: u64) -> Verdict {
        let c = match check_doc(&doc, &self.net, now) {
            Ok(c) => c,
            Err(e) => return Verdict::Reject(e),
        };
        // A verified authorization can settle a tie even when the key's
        // document is too soon to replace the one held.
        let tie = self.latest.get(&c.account).is_some_and(|l| l.grant.auth_version == c.auth_version);
        if tie {
            self.note_grant(c.account, &doc.body.grant, &c.grant_keys, now);
        }
        if let Some(why) = self.revoked(&c.account, &c.key, c.auth_version) {
            return Verdict::Ignore(why);
        }
        if let Some(held) = self.docs.get(&c.key) {
            let v = held.signed.body.version;
            if doc.body.version <= v {
                return Verdict::Ignore("not newer than the document held".into());
            }
            if doc.body.version < v + DOC_INTERVAL_MS && held.checked.auth_version == c.auth_version {
                return Verdict::Ignore("a key's documents count at most once a minute".into());
            }
        } else if self.docs.len() >= MAX_DOCS {
            return Verdict::Ignore(format!("this computer holds {MAX_DOCS} documents already"));
        }
        if !tie {
            self.note_grant(c.account, &doc.body.grant, &c.grant_keys, now);
        }
        let models: Vec<B32> = c.models.iter().map(|(_, id)| *id).collect();
        self.offers.retain(|(k, m), _| *k != c.key || models.contains(m));
        self.docs.insert(c.key, HeldDoc { signed: doc, checked: c });
        Verdict::Accept
    }

    /// Takes `grant`, which lists `keys`, as its account's latest when it
    /// outranks the one known, at `now`. Keys the chosen authorization
    /// still lists keep their documents and offers until their own next
    /// document carries it; the others lose theirs, and the streams that
    /// requesters' proofs opened check their keys again.
    fn note_grant(&mut self, account: Address, grant: &GrantProof, keys: &[[u8; 32]], now: u64) {
        if let Some(l) = self.latest.get_mut(&account) {
            if !outranks(grant.auth_version, keys, l.grant.auth_version, &l.keys) {
                if grant.auth_version == l.grant.auth_version && keys == l.keys {
                    l.seen = l.seen.max(now);
                }
                return;
            }
        }
        self.latest.insert(account, Latest { grant: grant.clone(), keys: keys.to_vec(), seen: now });
        let stale: Vec<[u8; 32]> = self
            .docs
            .iter()
            .filter(|(k, h)| h.checked.account == account && !keys.contains(k))
            .map(|(k, _)| *k)
            .collect();
        for k in stale {
            self.drop_key(&k);
        }
        self.newer.send_modify(|n| *n = n.wrapping_add(1));
        self.forget_grants();
    }

    /// Forgets the authorizations of accounts with no document held, the
    /// ones seen longest ago first, past [`MAX_GRANTS`].
    fn forget_grants(&mut self) {
        let with_docs: HashSet<Address> = self.docs.values().map(|h| h.checked.account).collect();
        let mut without: Vec<(u64, Address)> =
            self.latest.iter().filter(|(a, _)| !with_docs.contains(a)).map(|(a, l)| (l.seen, *a)).collect();
        if without.len() <= MAX_GRANTS {
            return;
        }
        without.sort_unstable();
        let extra = without.len() - MAX_GRANTS;
        for (_, a) in without.into_iter().take(extra) {
            self.latest.remove(&a);
        }
    }

    /// Why `key`, under authorization `version` of `account`, no longer
    /// counts here: the winning authorization here leaves it out. None
    /// while it counts.
    pub fn revoked(&self, account: &Address, key: &[u8; 32], version: u64) -> Option<String> {
        let l = self.latest.get(account)?;
        (l.grant.auth_version >= version && !l.keys.contains(key))
            .then(|| format!("authorization {} of {account} leaves this key out", l.grant.auth_version))
    }

    /// Checks a requester's proof of its account, made by `key` under
    /// `grant`, which checked as `v`, at `now`: refused when a newer
    /// authorization known here leaves the key out. An authorization newer
    /// than any known here counts from now on, as one in a document does.
    ///
    /// # Errors
    ///
    /// Why the key no longer counts, in words the requester sees.
    pub fn check_proof(
        &mut self,
        grant: &GrantProof,
        v: &VerifiedGrant,
        key: &[u8; 32],
        now: u64,
    ) -> Result<(), String> {
        self.note_grant(v.account, grant, &v.keys, now);
        if let Some(why) = self.revoked(&v.account, key, v.auth_version) {
            return Err(why);
        }
        Ok(())
    }

    /// Changes each time a newer authorization counts, so a stream that a
    /// requester's proof opened can check its key again with
    /// [`Book::revoked`].
    pub fn newer_grants(&self) -> watch::Receiver<u64> {
        self.newer.subscribe()
    }

    fn drop_key(&mut self, key: &[u8; 32]) {
        self.docs.remove(key);
        self.offers.retain(|(k, _), _| k != key);
    }

    /// Drops the documents that name `peer`, with their offers: the peer
    /// said it serves none now.
    pub fn drop_peer(&mut self, peer: &PeerId) {
        let keys: Vec<[u8; 32]> = self.docs.iter().filter(|(_, h)| h.checked.peer == *peer).map(|(k, _)| *k).collect();
        for k in keys {
            self.drop_key(&k);
        }
    }

    /// Takes an offer received at `now`.
    pub fn accept_offer(&mut self, offer: Signed<Offer>, now: u64) -> Verdict {
        let c = match check_offer(&offer, &self.net, now) {
            Ok(c) => c,
            Err(e) => return Verdict::Reject(e),
        };
        let Some(doc) = self.docs.get(&c.key) else {
            return Verdict::Ignore("no document from this key yet".into());
        };
        if doc.checked.account != c.account || doc.checked.peer != c.peer {
            return Verdict::Reject("the offer's account or peer differs from its document's".into());
        }
        if !doc.checked.models.iter().any(|(_, id)| *id == c.model_id) {
            return Verdict::Ignore(format!("the document doesn't list {}", offer.body.model));
        }
        let slot = (c.key, c.model_id);
        if let Some(held) = self.offers.get(&slot) {
            let h = &held.signed.body;
            if offer.body.issued <= h.issued {
                return Verdict::Ignore("not newer than the offer held".into());
            }
            if offer.body.issued < h.issued + OFFER_INTERVAL_MS && h.valid_until > now {
                return Verdict::Ignore("one offer per model and key every 5 minutes".into());
            }
        } else if self.offers.keys().filter(|(k, _)| *k == c.key).count() >= MAX_MODELS {
            return Verdict::Ignore(format!("{MAX_MODELS} offers held from this key already"));
        }
        self.offers.insert(slot, HeldOffer { signed: offer, checked: c });
        Verdict::Accept
    }

    /// Drops what expired before `now`.
    pub fn expire(&mut self, now: u64) {
        let gone: Vec<[u8; 32]> =
            self.docs.iter().filter(|(_, h)| h.signed.body.expires <= now).map(|(k, _)| *k).collect();
        for k in gone {
            self.drop_key(&k);
        }
        self.offers.retain(|_, h| h.signed.body.valid_until > now);
        // An account's latest authorization outlives its documents, so a
        // key it left out stays refused, within MAX_GRANTS.
        self.forget_grants();
    }

    /// The document held from `key` and its offers, unexpired at `now`:
    /// this computer's own, for a peer that asks.
    pub fn from_key(&self, key: &[u8; 32], now: u64) -> (Option<Signed<ProviderDoc>>, Vec<Signed<Offer>>) {
        let doc = self.docs.get(key).filter(|h| h.signed.body.expires > now).map(|h| h.signed.clone());
        let mut offers: Vec<Signed<Offer>> = self
            .offers
            .iter()
            .filter(|((k, _), h)| k == key && h.signed.body.valid_until > now)
            .map(|(_, h)| h.signed.clone())
            .collect();
        offers.sort_by(|a, b| a.body.model_id.cmp(&b.body.model_id));
        (doc, offers)
    }

    /// Whether a document that names `peer` is held.
    pub fn holds_peer(&self, peer: &PeerId) -> bool {
        self.key_of_peer(peer).is_some()
    }

    /// The key of the document held that names `peer`, the newest when
    /// there are more.
    pub fn key_of_peer(&self, peer: &PeerId) -> Option<[u8; 32]> {
        self.docs
            .values()
            .filter(|h| h.checked.peer == *peer)
            .max_by_key(|h| h.signed.body.version)
            .map(|h| h.checked.key)
    }

    /// The account's latest authorization known here, from a document or a
    /// requester's proof.
    pub fn latest_grant(&self, account: &Address) -> Option<GrantProof> {
        self.latest.get(account).map(|l| l.grant.clone())
    }

    /// The latest authorization in a document held that lists `key`, of
    /// any account: how a computer added on another computer learns that
    /// it may serve.
    pub fn grant_listing(&self, key: &[u8; 32]) -> Option<GrantProof> {
        self.latest
            .iter()
            .filter(|(a, l)| l.keys.contains(key) && self.docs.values().any(|h| h.checked.account == **a))
            .map(|(_, l)| &l.grant)
            .max_by_key(|g| g.auth_version)
            .cloned()
    }

    /// The document held from `key`.
    pub fn doc(&self, key: &[u8; 32]) -> Option<Signed<ProviderDoc>> {
        self.docs.get(key).map(|h| h.signed.clone())
    }

    /// The account of the document held from `key`, and the key's place in
    /// the authorization it carries: what a typed receipt names as
    /// `provider` and `keyIndex` until the chain's ServingKey records do.
    pub fn key_place(&self, key: &[u8; 32]) -> Option<(Address, u16)> {
        let h = self.docs.get(key)?;
        let i = h.checked.grant_keys.iter().position(|k| k == key)?;
        Some((h.checked.account, u16::try_from(i).ok()?))
    }

    /// The name most providers give the model `model_id`, when one offers
    /// it now: for the page's list of receipts.
    pub fn model_name(&self, model_id: &B32, now: u64) -> Option<String> {
        self.models(now, None).into_iter().find(|g| g.model_id == *model_id).map(|g| g.name)
    }

    /// Every document held, with its checked fields.
    pub fn docs(&self) -> Vec<(Signed<ProviderDoc>, CheckedDoc)> {
        let mut out: Vec<_> = self.docs.values().map(|h| (h.signed.clone(), h.checked.clone())).collect();
        out.sort_by(|a, b| a.1.account.cmp(&b.1.account).then(a.1.key.cmp(&b.1.key)));
        out
    }

    /// How many offers are held.
    pub fn offer_count(&self) -> usize {
        self.offers.len()
    }

    /// The models offered at `now`, by ID, leaving out the offers of
    /// `skip`, this computer's own peer.
    pub fn models(&self, now: u64, skip: Option<&PeerId>) -> Vec<ModelGroup> {
        // Per model: how many offers give each name, class and modality.
        type Tally = BTreeMap<String, usize>;
        let mut groups: BTreeMap<B32, (Tally, Tally, Tally, usize, Option<ai_pay::tab::Prices>)> = BTreeMap::new();
        for h in self.offers.values() {
            let o = &h.signed.body;
            if o.valid_until <= now || skip == Some(&h.checked.peer) {
                continue;
            }
            let g = groups.entry(h.checked.model_id).or_default();
            *g.0.entry(o.model.clone()).or_default() += 1;
            *g.1.entry(o.class.clone()).or_default() += 1;
            *g.2.entry(o.modality.clone()).or_default() += 1;
            g.3 += 1;
            // The cheapest by its output price, then its input price.
            let p = o.prices().unwrap_or_default();
            if g.4.is_none_or(|q| (p.out_per_m, p.in_per_m) < (q.out_per_m, q.in_per_m)) {
                g.4 = Some(p);
            }
        }
        // The most given; on a tie, the first in order.
        let most = |t: &Tally| {
            t.iter().max_by(|a, b| a.1.cmp(b.1).then_with(|| b.0.cmp(a.0))).map(|(k, _)| k.clone()).unwrap_or_default()
        };
        let mut out: Vec<ModelGroup> = groups
            .into_iter()
            .map(|(model_id, (names, classes, modalities, providers, prices))| {
                let name = most(&names);
                ModelGroup {
                    id: network_model_id(&name, &model_id),
                    name,
                    names: names.into_keys().collect(),
                    model_id,
                    class: most(&classes),
                    modality: most(&modalities),
                    providers,
                    prices: prices.unwrap_or_default(),
                }
            })
            .collect();
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out
    }

    /// Which model a requester means, among those of `modality` when it is
    /// given: the whole ID in hex names one; `<name>@<8 hex>` names one
    /// ID by any of its names, and none when two IDs share those 8 hex
    /// digits and that name; a bare name means the ID with that name that
    /// the most providers offer.
    pub fn resolve(&self, asked: &str, modality: Option<&str>, now: u64, skip: Option<&PeerId>) -> Option<ModelGroup> {
        let models: Vec<ModelGroup> =
            self.models(now, skip).into_iter().filter(|g| modality.is_none_or(|m| g.modality == m)).collect();
        if let Some(g) = full_id(asked).and_then(|id| models.iter().find(|g| g.model_id == id)) {
            return Some(g.clone());
        }
        match tagged(&models, asked) {
            Tagged::One(g) => return Some(g.clone()),
            Tagged::Many => return None,
            Tagged::None => {}
        }
        models
            .into_iter()
            .filter(|g| g.names.iter().any(|n| n == asked))
            .max_by(|a, b| a.providers.cmp(&b.providers).then_with(|| b.id.cmp(&a.id)))
    }

    /// The network models that `entries`, the models an app key names,
    /// name at `now`: each entry its whole ID in hex, or the ID that
    /// `<name>@<8 hex>` names alone among every modality's models. A bare
    /// name names none: a provider can give any model any name.
    pub fn models_named(&self, entries: &[String], now: u64, skip: Option<&PeerId>) -> HashSet<B32> {
        let models = self.models(now, skip);
        entries
            .iter()
            .filter_map(|e| match (full_id(e), tagged(&models, e)) {
                (Some(id), _) => Some(id),
                (None, Tagged::One(g)) => Some(g.model_id),
                (None, _) => None,
            })
            .collect()
    }

    /// The providers that offer `model_id` at `now`, but `skip`.
    pub fn candidates(&self, model_id: &B32, now: u64, skip: Option<&PeerId>) -> Vec<Candidate> {
        let mut out: Vec<Candidate> = self
            .offers
            .values()
            .filter(|h| h.checked.model_id == *model_id && h.signed.body.valid_until > now)
            .filter(|h| skip != Some(&h.checked.peer))
            .filter_map(|h| {
                let (_, key_index) = self.key_place(&h.checked.key)?;
                Some(Candidate {
                    key: h.checked.key,
                    account: h.checked.account,
                    peer: h.checked.peer,
                    offer: h.signed.body.clone(),
                    key_index,
                })
            })
            .collect();
        out.sort_by_key(|c| c.peer);
        out
    }

    /// The model ID as `0x` hex, for logs.
    pub fn id_text(model_id: &B32) -> String {
        hex32(model_id)
    }
}

/// A whole model ID: 64 hex digits, with or without `0x`.
fn full_id(asked: &str) -> Option<B32> {
    let hex = asked.strip_prefix("0x").unwrap_or(asked);
    (hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| crate::signed::parse32(&format!("0x{}", hex.to_ascii_lowercase())).ok())
        .flatten()
}

/// The 8 lowercase hex digits after the `@` of `<name>@<8 hex>`.
fn is_tag(t: &str) -> bool {
    t.len() == 8 && t.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// What `<name>@<8 hex>` names among `models`.
enum Tagged<'a> {
    /// It isn't of that form, or names no model.
    None,
    One(&'a ModelGroup),
    /// Two model IDs or more share the 8 hex digits and the name.
    Many,
}

fn tagged<'a>(models: &'a [ModelGroup], asked: &str) -> Tagged<'a> {
    let Some((name, tag)) = asked.rsplit_once('@').filter(|(n, t)| !n.is_empty() && is_tag(t)) else {
        return Tagged::None;
    };
    let mut found = models.iter().filter(|g| hex32(&g.model_id)[2..10] == *tag && g.names.iter().any(|n| n == name));
    match (found.next(), found.next()) {
        (None, _) => Tagged::None,
        (Some(g), None) => Tagged::One(g),
        (Some(_), Some(_)) => Tagged::Many,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::{model_id, DocModel, ModelManifest, LIFETIME_MS};
    use crate::grant::sign_for_tests;
    use ai_keys::serving::ServingKey;
    use libp2p::identity::Keypair;

    const NOW: u64 = 1_800_000_000_000;

    struct Machine {
        key: ServingKey,
        peer: PeerId,
    }

    fn machine(n: u8) -> Machine {
        Machine { key: ServingKey::from_secret([n; 32]), peer: Keypair::generate_ed25519().public().to_peer_id() }
    }

    fn mid() -> B32 {
        model_id(&ModelManifest { id: "m".into(), engine: "llama-cpp".into(), files: vec![], upstream: None })
    }

    fn doc(m: &Machine, grant: &GrantProof, version: u64, net: &NetworkId) -> Signed<ProviderDoc> {
        doc_of(m, grant, version, net, &mid())
    }

    fn doc_of(m: &Machine, grant: &GrantProof, version: u64, net: &NetworkId, model: &B32) -> Signed<ProviderDoc> {
        let body = ProviderDoc {
            version,
            expires: version + LIFETIME_MS,
            grant: grant.clone(),
            peer: m.peer.to_string(),
            addrs: vec!["/ip4/127.0.0.1/tcp/1".into()],
            offers: vec!["inference".into()],
            ipfs_addrs: vec![],
            isolation: Default::default(),
            models: vec![DocModel { name: "m".into(), model_id: hex32(model), class: "float".into() }],
            upstreams: vec![],
            require_account: false,
            software: "6529-ai/test".into(),
        };
        Signed::sign(body, &m.key, net).unwrap()
    }

    fn offer(m: &Machine, account: &str, issued: u64, net: &NetworkId) -> Signed<Offer> {
        offer_of(m, account, issued, net, &mid())
    }

    fn offer_of(m: &Machine, account: &str, issued: u64, net: &NetworkId, model: &B32) -> Signed<Offer> {
        let body = Offer {
            account: account.into(),
            peer: m.peer.to_string(),
            model: "m".into(),
            model_id: hex32(model),
            class: "float".into(),
            modality: "chat".into(),
            max_context: 0,
            max_concurrent: 4,
            ttft_p95_ms: 0,
            tokens_per_sec: 0,
            require_account: false,
            issued,
            valid_until: issued + LIFETIME_MS,
            price_in_per_m: None,
            price_out_per_m: None,
        };
        Signed::sign(body, &m.key, net).unwrap()
    }

    #[test]
    fn a_tie_converges_in_both_orders_and_excludes_the_other_key() {
        let net = NetworkId::new("t").unwrap();
        let (a, b) = (machine(1), machine(2));
        let (winner, loser) = if a.key.public() < b.key.public() { (&a, &b) } else { (&b, &a) };
        let wallet = [0x42; 32];
        let win = sign_for_tests(&wallet, &net, 1, &[winner.key.public()]).unwrap();
        let lose = sign_for_tests(&wallet, &net, 1, &[loser.key.public()]).unwrap();
        let v = lose.verify(&net).unwrap();
        for first_wins in [true, false] {
            let mut book = Book::new(net.clone());
            let (first, second) =
                if first_wins { ((winner, &win), (loser, &lose)) } else { ((loser, &lose), (winner, &win)) };
            assert_eq!(book.accept_doc(doc(first.0, first.1, NOW, &net), NOW), Verdict::Accept);
            let watched = book.newer_grants();
            book.accept_doc(doc(second.0, second.1, NOW, &net), NOW);
            assert_eq!(book.latest_grant(&v.account), Some(win.clone()));
            assert_eq!(watched.has_changed().unwrap(), !first_wins);
            assert!(book.doc(&winner.key.public()).is_some());
            assert!(book.doc(&loser.key.public()).is_none());
            assert!(book.revoked(&v.account, &loser.key.public(), 1).is_some());
            assert!(book.check_proof(&lose, &v, &loser.key.public(), NOW).is_err());
            let next = sign_for_tests(&wallet, &net, 2, &[loser.key.public()]).unwrap();
            assert_eq!(book.accept_doc(doc(loser, &next, NOW + 1, &net), NOW), Verdict::Accept);
            assert_eq!(book.latest_grant(&v.account), Some(next));
        }
    }

    #[test]
    fn a_tie_seen_in_a_proof_agrees_with_a_document() {
        let net = NetworkId::new("t").unwrap();
        let (a, b) = (machine(1), machine(2));
        let wallet = [0x42; 32];
        let both = sign_for_tests(&wallet, &net, 1, &[a.key.public(), b.key.public()]).unwrap();
        let one = sign_for_tests(&wallet, &net, 1, &[b.key.public()]).unwrap();
        let v = one.verify(&net).unwrap();
        for doc_first in [true, false] {
            let mut book = Book::new(net.clone());
            if doc_first {
                assert_eq!(book.accept_doc(doc(&a, &both, NOW, &net), NOW), Verdict::Accept);
                assert_eq!(book.accept_offer(offer(&a, &both.account, NOW, &net), NOW), Verdict::Accept);
            }
            assert_eq!(book.check_proof(&one, &v, &b.key.public(), NOW), Ok(()));
            assert!(matches!(book.accept_doc(doc(&a, &both, NOW + 1, &net), NOW), Verdict::Ignore(_)));
            assert_eq!(book.offer_count(), 0);
            assert_eq!(book.latest_grant(&v.account), Some(one.clone()));
        }
    }

    #[test]
    fn documents_count_by_version_and_the_latest_authorization() {
        let net = NetworkId::new("t").unwrap();
        let mut book = Book::new(net.clone());
        let (a, b) = (machine(1), machine(2));
        let wallet = [0x42; 32];
        let g1 = sign_for_tests(&wallet, &net, 1, &[a.key.public(), b.key.public()]).unwrap();
        assert_eq!(book.accept_doc(doc(&a, &g1, NOW, &net), NOW), Verdict::Accept);
        assert_eq!(book.accept_doc(doc(&b, &g1, NOW, &net), NOW), Verdict::Accept);
        assert!(matches!(book.accept_doc(doc(&a, &g1, NOW, &net), NOW), Verdict::Ignore(_)), "the same again");
        assert!(matches!(book.accept_doc(doc(&a, &g1, NOW + 10, &net), NOW), Verdict::Ignore(_)), "too soon");
        assert_eq!(book.accept_doc(doc(&a, &g1, NOW + DOC_INTERVAL_MS, &net), NOW), Verdict::Accept);
        assert!(matches!(book.accept_doc(doc(&a, &g1, NOW, &net), NOW), Verdict::Ignore(_)), "older");
        // A key's offers outlive its own newer document, and a newer
        // authorization that still lists a key keeps that key's document.
        assert_eq!(book.accept_offer(offer(&a, &g1.account, NOW, &net), NOW), Verdict::Accept);
        let c = machine(3);
        let g2 = sign_for_tests(&wallet, &net, 2, &[a.key.public(), b.key.public(), c.key.public()]).unwrap();
        assert_eq!(book.accept_doc(doc(&a, &g2, NOW + DOC_INTERVAL_MS + 1, &net), NOW), Verdict::Accept);
        assert_eq!(book.offer_count(), 1, "a's offer stays");
        assert!(book.doc(&b.key.public()).is_some(), "b is still listed");
        assert_eq!(book.grant_listing(&c.key.public()), Some(g2.clone()), "c learns it may serve");
        // A third leaves b out: b's document goes, and an older one of b's
        // is ignored from now on.
        let g3 = sign_for_tests(&wallet, &net, 3, &[a.key.public()]).unwrap();
        assert_eq!(book.accept_doc(doc(&a, &g3, NOW + DOC_INTERVAL_MS + 2, &net), NOW), Verdict::Accept);
        assert!(book.doc(&b.key.public()).is_none(), "the key the newer authorization leaves out");
        assert_eq!(book.offer_count(), 1, "a's offer stays");
        assert!(matches!(book.accept_doc(doc(&b, &g1, NOW + 5, &net), NOW), Verdict::Ignore(_)), "an older one");
        assert!(matches!(book.accept_doc(doc(&b, &g3, NOW + 5, &net), NOW), Verdict::Reject(_)), "not listed");
        // c, listed by 2 but not by 3, with authorization 2: ignored.
        assert!(matches!(book.accept_doc(doc(&c, &g2, NOW + 5, &net), NOW), Verdict::Ignore(_)));
        assert_eq!(book.latest_grant(&g3.verify(&net).unwrap().account), Some(g3));
        // Expired.
        book.expire(NOW + DOC_INTERVAL_MS + 2 + LIFETIME_MS);
        assert!(book.docs().is_empty());
    }

    /// A requester's proof by a key that a newer authorization leaves out
    /// is refused, whether another proof or a document carried the newer
    /// one, and after the account's documents expire.
    #[test]
    fn a_proof_by_a_key_a_newer_authorization_leaves_out_is_refused() {
        let net = NetworkId::new("t").unwrap();
        let mut book = Book::new(net.clone());
        let wallet = [0x42; 32];
        let (k1, k2, k3) = (machine(1), machine(2), machine(3));
        let g1 = sign_for_tests(&wallet, &net, 1, &[k1.key.public()]).unwrap();
        let g2 = sign_for_tests(&wallet, &net, 2, &[k2.key.public()]).unwrap();
        let (v1, v2) = (g1.verify(&net).unwrap(), g2.verify(&net).unwrap());
        let mut newer = book.newer_grants();
        assert_eq!(book.check_proof(&g1, &v1, &k1.key.public(), NOW), Ok(()));
        assert_eq!(book.accept_doc(doc(&k1, &g1, NOW, &net), NOW), Verdict::Accept);
        newer.borrow_and_update();
        // Another computer of the account proves it under the newer one.
        assert_eq!(book.check_proof(&g2, &v2, &k2.key.public(), NOW), Ok(()));
        assert!(newer.has_changed().unwrap(), "the streams opened by proofs check again");
        let e = book.check_proof(&g1, &v1, &k1.key.public(), NOW).unwrap_err();
        assert!(e.contains(&format!("authorization 2 of {} leaves this key out", v1.account)), "{e}");
        assert!(book.doc(&k1.key.public()).is_none(), "the old key's document goes");
        assert!(matches!(book.accept_doc(doc(&k1, &g1, NOW + 1, &net), NOW), Verdict::Ignore(_)));
        assert_eq!(book.revoked(&v2.account, &k2.key.public(), 2), None);
        assert_eq!(book.check_proof(&g2, &v2, &k2.key.public(), NOW), Ok(()), "the same one again");
        // Every document of the account expired: the newer one still counts.
        book.expire(NOW + 10 * LIFETIME_MS);
        assert!(book.docs().is_empty());
        assert!(book.check_proof(&g1, &v1, &k1.key.public(), NOW).is_err(), "after the documents expired");
        // A document carries a third, which leaves the second key out.
        let g3 = sign_for_tests(&wallet, &net, 3, &[k3.key.public()]).unwrap();
        let later = NOW + 10 * LIFETIME_MS;
        assert_eq!(book.accept_doc(doc(&k3, &g3, later, &net), later), Verdict::Accept);
        assert!(book.check_proof(&g2, &v2, &k2.key.public(), later).unwrap_err().contains("authorization 3"));
        assert_eq!(book.grant_listing(&k3.key.public()), Some(g3));
    }

    /// Past MAX_GRANTS accounts with no document held, the one seen
    /// longest ago is forgotten; an account with a document stays.
    #[test]
    fn the_authorizations_kept_without_a_document_are_bounded() {
        let net = NetworkId::new("t").unwrap();
        let mut book = Book::new(net.clone());
        let a = machine(1);
        let g = sign_for_tests(&[0x42; 32], &net, 1, &[a.key.public()]).unwrap();
        assert_eq!(book.accept_doc(doc(&a, &g, NOW, &net), NOW), Verdict::Accept);
        let with_doc = g.verify(&net).unwrap().account;
        let grant = |n: u32| {
            let mut b = [0u8; 20];
            b[..4].copy_from_slice(&n.to_be_bytes());
            let account = Address(b);
            let proof = GrantProof {
                account: account.to_string(),
                network_id: String::new(),
                auth_version: 1,
                keys: vec![],
                signature: String::new(),
            };
            (account, proof)
        };
        for n in 0..=MAX_GRANTS as u32 {
            let (account, proof) = grant(n);
            book.note_grant(account, &proof, &[[n as u8; 32]], NOW + 1 + u64::from(n));
        }
        assert_eq!(book.latest.len(), MAX_GRANTS + 1, "MAX_GRANTS without a document, and the one with");
        assert!(book.latest_grant(&grant(0).0).is_none(), "the one seen longest ago");
        assert!(book.latest_grant(&grant(1).0).is_some());
        assert!(book.latest_grant(&with_doc).is_some());
    }

    /// An app key's entry names a network model by its whole ID, or by
    /// `<name>@<8 hex>` while that names one ID alone; never by a bare
    /// name, which any provider can give a model.
    #[test]
    fn an_app_keys_entry_names_a_network_model_by_its_id() {
        let net = NetworkId::new("t").unwrap();
        let mut book = Book::new(net.clone());
        let honest = mid();
        let mut lookalike = honest;
        lookalike[31] ^= 1;
        let other = [7u8; 32];
        let (a, b, c) = (machine(1), machine(2), machine(3));
        for (m, wallet, model) in [(&a, 0x41, honest), (&b, 0x42, other)] {
            let g = sign_for_tests(&[wallet; 32], &net, 1, &[m.key.public()]).unwrap();
            assert_eq!(book.accept_doc(doc_of(m, &g, NOW, &net, &model), NOW), Verdict::Accept);
            assert_eq!(book.accept_offer(offer_of(m, &g.account, NOW, &net, &model), NOW), Verdict::Accept);
        }
        let tagged = network_model_id("m", &honest);
        let named = |book: &Book, entries: &[&str]| {
            let entries: Vec<String> = entries.iter().map(|e| e.to_string()).collect();
            let mut ids: Vec<B32> = book.models_named(&entries, NOW, None).into_iter().collect();
            ids.sort_unstable();
            ids
        };
        assert!(named(&book, &["m"]).is_empty(), "a bare name");
        assert_eq!(named(&book, &[&hex32(&honest)]), [honest]);
        assert_eq!(named(&book, &[&hex32(&honest)[2..]]), [honest], "without 0x");
        assert_eq!(named(&book, &[&tagged]), [honest], "not the other ID under the same name");
        let mut both = vec![honest, other];
        both.sort_unstable();
        assert_eq!(named(&book, &[&tagged, &hex32(&other), "m"]), both);
        assert_eq!(book.resolve(&tagged, None, NOW, None).map(|g| g.model_id), Some(honest));
        // A third provider offers another ID with the same 8 hex digits
        // and name: the tag names neither.
        let g = sign_for_tests(&[0x43; 32], &net, 1, &[c.key.public()]).unwrap();
        assert_eq!(book.accept_doc(doc_of(&c, &g, NOW, &net, &lookalike), NOW), Verdict::Accept);
        assert_eq!(book.accept_offer(offer_of(&c, &g.account, NOW, &net, &lookalike), NOW), Verdict::Accept);
        assert_eq!(network_model_id("m", &lookalike), tagged);
        assert!(named(&book, &[&tagged]).is_empty(), "two IDs share it");
        assert!(book.resolve(&tagged, None, NOW, None).is_none());
        assert_eq!(named(&book, &[&hex32(&honest)]), [honest], "the whole ID still names one");
    }

    #[test]
    fn a_bad_authorization_is_rejected() {
        let net = NetworkId::new("t").unwrap();
        let mut book = Book::new(net.clone());
        let a = machine(1);
        let mut g = sign_for_tests(&[0x42; 32], &net, 1, &[a.key.public()]).unwrap();
        g.auth_version = 2;
        assert!(
            matches!(book.accept_doc(doc(&a, &g, NOW, &net), NOW), Verdict::Reject(e) if e.contains("recovers to"))
        );
        let other = sign_for_tests(&[0x42; 32], &net, 1, &[machine(3).key.public()]).unwrap();
        assert!(
            matches!(book.accept_doc(doc(&a, &other, NOW, &net), NOW), Verdict::Reject(e) if e.contains("doesn't list"))
        );
        let good = sign_for_tests(&[0x42; 32], &net, 1, &[a.key.public()]).unwrap();
        let mut forged = doc(&a, &good, NOW, &net);
        forged.body.addrs.push("/ip4/198.51.100.1/tcp/1".into());
        assert!(matches!(book.accept_doc(forged, NOW), Verdict::Reject(_)), "changed after signing");
        let other_net = NetworkId::new("u").unwrap();
        assert!(matches!(book.accept_doc(doc(&a, &good, NOW, &other_net), NOW), Verdict::Reject(_)), "another net");
        // Signed for this network by a key whose authorization is for another.
        let elsewhere = sign_for_tests(&[0x42; 32], &other_net, 1, &[a.key.public()]).unwrap();
        assert!(matches!(
            book.accept_doc(doc(&a, &elsewhere, NOW, &net), NOW),
            Verdict::Reject(e) if e.contains("is for the network")
        ));
    }

    #[test]
    fn a_documents_ipfs_addresses_name_their_peer() {
        let net = NetworkId::new("t").unwrap();
        let a = machine(1);
        let g = sign_for_tests(&[0x42; 32], &net, 1, &[a.key.public()]).unwrap();
        let kubo = Keypair::generate_ed25519().public().to_peer_id();
        let with = |addrs: Vec<String>| {
            let mut body = doc(&a, &g, NOW, &net).body;
            body.offers.push("ipfs".into());
            body.ipfs_addrs = addrs;
            Signed::sign(body, &a.key, &net).unwrap()
        };
        let good = with(vec![format!("/ip4/203.0.113.7/tcp/4001/p2p/{kubo}")]);
        assert_eq!(Book::new(net.clone()).accept_doc(good.clone(), NOW), Verdict::Accept);
        let json = serde_json::to_string(&good.body).unwrap();
        assert!(json.contains("\"ipfsAddrs\":[\"/ip4/203.0.113.7/tcp/4001/p2p/"), "{json}");
        // Without addresses the field stays out, so a computer that
        // doesn't know it still takes the document.
        let plain = serde_json::to_string(&doc(&a, &g, NOW, &net).body).unwrap();
        assert!(!plain.contains("ipfsAddrs"), "{plain}");
        for (bad, why) in [
            (vec!["/ip4/203.0.113.7/tcp/4001".to_string()], "doesn't end in /p2p/"),
            (vec!["not a multiaddr".to_string()], "IPFS address"),
            (vec![format!("/ip4/203.0.113.7/tcp/4001/p2p/{kubo}"); 17], "more than 16"),
        ] {
            let v = Book::new(net.clone()).accept_doc(with(bad), NOW);
            assert!(matches!(&v, Verdict::Reject(e) if e.contains(why)), "{why}: {v:?}");
        }
    }

    #[test]
    fn a_documents_isolation_names_its_session_offers() {
        let net = NetworkId::new("t").unwrap();
        let a = machine(1);
        let g = sign_for_tests(&[0x42; 32], &net, 1, &[a.key.public()]).unwrap();
        let with = |offers: &[&str], isolation: &[(&str, u8)]| {
            let mut body = doc(&a, &g, NOW, &net).body;
            body.offers.extend(offers.iter().map(|o| o.to_string()));
            body.isolation = isolation.iter().map(|(o, k)| (o.to_string(), *k)).collect();
            Signed::sign(body, &a.key, &net).unwrap()
        };
        // A Mac's VMs, on Apple's Virtualization framework.
        let mac = with(&["vm", "hosting"], &[("vm", 3), ("hosting", 3)]);
        assert_eq!(Book::new(net.clone()).accept_doc(mac.clone(), NOW), Verdict::Accept);
        let json = serde_json::to_string(&mac.body).unwrap();
        assert!(json.contains("\"isolation\":{\"hosting\":3,\"vm\":3}"), "{json}");
        let plain = serde_json::to_string(&doc(&a, &g, NOW, &net).body).unwrap();
        assert!(!plain.contains("isolation"), "{plain}");
        for (offers, isolation, why) in [
            (&["vm"][..], &[("ipfs", 2)][..], "only vm and hosting run sessions"),
            (&["vm"][..], &[("hosting", 2)][..], "an offer the document doesn't name"),
            (&["vm"][..], &[("vm", 0)][..], "the kinds are 1 to 6"),
            (&["vm"][..], &[("vm", 7)][..], "the kinds are 1 to 6"),
        ] {
            let v = Book::new(net.clone()).accept_doc(with(offers, isolation), NOW);
            assert!(matches!(&v, Verdict::Reject(e) if e.contains(why)), "{why}: {v:?}");
        }
    }

    /// A document on Tor gives one version 3 onion address, whose checksum
    /// holds; a requester finds it among the addresses and dials it.
    #[test]
    fn a_documents_onion_address() {
        // The Tor Project's onion service,
        // 2gzyxa5ihm7nsggfxnu52rck2vv4rvmdlkiu3zzui5du4xyclen53wid.onion
        let onion = "/onion3/2gzyxa5ihm7nsggfxnu52rck2vv4rvmdlkiu3zzui5du4xyclen53wid:4529";
        let net = NetworkId::new("t").unwrap();
        let a = machine(1);
        let g = sign_for_tests(&[0x42; 32], &net, 1, &[a.key.public()]).unwrap();
        let with = |addrs: Vec<String>| {
            let mut body = doc(&a, &g, NOW, &net).body;
            body.addrs = addrs;
            Signed::sign(body, &a.key, &net).unwrap()
        };
        let mut book = Book::new(net.clone());
        assert_eq!(book.accept_doc(with(vec![onion.into()]), NOW), Verdict::Accept);
        let held = book.docs().into_iter().next().unwrap().1.addrs;
        assert_eq!(crate::doc::onion_addr(&held).map(ToString::to_string).as_deref(), Some(onion));
        let both = with(vec![onion.into(), "/ip4/203.0.113.7/tcp/4529".into()]);
        assert_eq!(Book::new(net.clone()).accept_doc(both, NOW), Verdict::Accept, "beside direct addresses");
        let direct = with(vec!["/ip4/203.0.113.7/tcp/4529".into()]);
        assert_eq!(crate::doc::onion_addr(&crate::doc::check_doc(&direct, &net, NOW).unwrap().addrs), None);
        // One letter changed: the checksum fails.
        let typo = onion.replace("2gzy", "3gzy");
        let pid = Keypair::generate_ed25519().public().to_peer_id();
        for (bad, why) in [
            (vec![typo], "not an onion address"),
            (vec![onion.into(), onion.replace(":4529", ":4530")], "more than one onion address"),
            (vec![format!("{onion}/p2p/{pid}")], "more after it"),
            (vec![onion.replace(":4529", ":0")], "invalid multiaddr"),
        ] {
            let v = Book::new(net.clone()).accept_doc(with(bad), NOW);
            assert!(matches!(&v, Verdict::Reject(e) if e.contains(why)), "{why}: {v:?}");
        }
    }

    #[test]
    fn offers_need_their_document_and_wait_5_minutes() {
        let net = NetworkId::new("t").unwrap();
        let mut book = Book::new(net.clone());
        let a = machine(1);
        let g = sign_for_tests(&[0x42; 32], &net, 1, &[a.key.public()]).unwrap();
        let o = offer(&a, &g.account, NOW, &net);
        assert!(matches!(book.accept_offer(o.clone(), NOW), Verdict::Ignore(_)), "no document yet");
        book.accept_doc(doc(&a, &g, NOW, &net), NOW);
        assert_eq!(book.accept_offer(o.clone(), NOW), Verdict::Accept);
        assert!(matches!(book.accept_offer(offer(&a, &g.account, NOW + 1000, &net), NOW), Verdict::Ignore(_)));
        assert_eq!(book.accept_offer(offer(&a, &g.account, NOW + OFFER_INTERVAL_MS, &net), NOW), Verdict::Accept);
        // A peer that asks for this computer's own gets its document and
        // its newest offer, and nothing of another key's.
        let (own, own_offers) = book.from_key(&a.key.public(), NOW);
        assert_eq!(own.map(|d| d.body.peer), Some(a.peer.to_string()));
        assert_eq!(own_offers.len(), 1);
        assert_eq!(own_offers[0].body.issued, NOW + OFFER_INTERVAL_MS);
        assert_eq!(book.from_key(&machine(9).key.public(), NOW), (None, vec![]));
        assert_eq!(book.key_of_peer(&a.peer), Some(a.key.public()));
        let groups = book.models(NOW, None);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].providers, 1);
        assert_eq!(groups[0].modality, "chat");
        assert_eq!(book.resolve("m", None, NOW, None).unwrap().model_id, mid());
        assert_eq!(book.resolve(&groups[0].id, None, NOW, None).unwrap().model_id, mid());
        assert_eq!(book.resolve(&hex32(&mid()), None, NOW, None).unwrap().model_id, mid(), "by the whole ID");
        assert_eq!(book.resolve(&hex32(&mid())[2..], Some("chat"), NOW, None).unwrap().model_id, mid());
        assert!(book.resolve("m", Some("image"), NOW, None).is_none(), "another modality");
        assert!(book.resolve("m@00000000", None, NOW, None).is_none());
        assert_eq!(book.candidates(&mid(), NOW, None).len(), 1);
        assert!(book.candidates(&mid(), NOW, Some(&a.peer)).is_empty(), "this computer's own offers");
        let mut wrong = offer(&a, &g.account, NOW + 2 * OFFER_INTERVAL_MS, &net);
        wrong.body.account = Address([9; 20]).to_string();
        let wrong = Signed::sign(wrong.body, &a.key, &net).unwrap();
        assert!(matches!(book.accept_offer(wrong, NOW), Verdict::Reject(_)), "another account");
        let mut odd = offer(&a, &g.account, NOW + 3 * OFFER_INTERVAL_MS, &net).body;
        odd.modality = "video".into();
        let odd = Signed::sign(odd, &a.key, &net).unwrap();
        assert!(matches!(book.accept_offer(odd, NOW), Verdict::Reject(_)), "a modality the network lacks");
        // A peer that says it serves nothing loses its document and offers.
        book.drop_peer(&a.peer);
        assert!(!book.holds_peer(&a.peer));
        assert_eq!(book.offer_count(), 0);
    }

    #[test]
    fn one_id_under_two_names_is_one_model() {
        // Two registry indexes can list one manifest under two names.
        let net = NetworkId::new("t").unwrap();
        let mut book = Book::new(net.clone());
        let (a, b) = (machine(1), machine(2));
        let ga = sign_for_tests(&[0x42; 32], &net, 1, &[a.key.public()]).unwrap();
        let gb = sign_for_tests(&[0x43; 32], &net, 1, &[b.key.public()]).unwrap();
        assert_eq!(book.accept_doc(doc(&a, &ga, NOW, &net), NOW), Verdict::Accept);
        assert_eq!(book.accept_doc(doc(&b, &gb, NOW, &net), NOW), Verdict::Accept);
        assert_eq!(book.accept_offer(offer(&a, &ga.account, NOW, &net), NOW), Verdict::Accept);
        let mut renamed = offer(&b, &gb.account, NOW, &net).body;
        renamed.model = "m-other".into();
        assert_eq!(book.accept_offer(Signed::sign(renamed, &b.key, &net).unwrap(), NOW), Verdict::Accept);
        let groups = book.models(NOW, None);
        assert_eq!(groups.len(), 1);
        assert_eq!((groups[0].name.as_str(), groups[0].providers), ("m", 2));
        assert_eq!(groups[0].names, ["m", "m-other"]);
        let tag = &hex32(&mid())[2..10];
        for asked in ["m", "m-other", &format!("m@{tag}"), &format!("m-other@{tag}")] {
            assert_eq!(book.resolve(asked, None, NOW, None).map(|g| g.model_id), Some(mid()), "{asked}");
        }
        assert_eq!(book.candidates(&mid(), NOW, None).len(), 2);
    }
}
