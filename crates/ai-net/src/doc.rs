//! Provider documents (AiProviderDoc, the specification's section 4.1) and
//! standing inference offers (AiOffer, 3.4), as the network carries them
//! without the chain, and what makes each one valid.
//!
//! A document is valid when its serving key signed it, it carries the
//! account's authorization, the authorization's wallet signature recovers
//! to the account, and the authorization lists the signing key. Without
//! the chain there is no provider record, so nothing checks that the
//! account is ACTIVE, has a bond, or posted the authorization on chain.
//!
//! An offer is valid when its serving key signed it and the computer holds a
//! valid document from the same key, for the same account and peer.

use ai_keys::{keccak256, Address, B32};
use libp2p::{Multiaddr, PeerId};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::grant::GrantProof;
use crate::network::NetworkId;
use crate::signed::{canonical, hex32, parse32, Signed, SignedKind};

/// How far ahead of this computer's clock a signing time may be.
pub const CLOCK_SKEW_MS: u64 = 5 * 60_000;
/// The longest a document or an offer counts after it is signed.
pub const MAX_LIFETIME_MS: u64 = 30 * 60_000;
/// How long a provider's own documents and offers count: three times the
/// interval it signs them at.
pub const LIFETIME_MS: u64 = 15 * 60_000;
/// At most this many addresses in a document.
pub const MAX_ADDRS: usize = 16;
/// At most this many models in a document.
pub const MAX_MODELS: usize = 64;

/// Inference, as a document names it. The other offers a document can
/// name are [`crate::services::SERVICE_OFFERS`].
pub const INFERENCE: &str = "inference";

/// Inference classes on the network: the float class runs open weights on
/// any engine; the upstream class passes requests to a closed model's API.
pub const CLASSES: [&str; 2] = ["float", "upstream"];

/// A provider document.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderDoc {
    /// Unix milliseconds when it was signed. A newer document from the
    /// same key has a higher one.
    pub version: u64,
    /// Unix milliseconds after which it no longer counts.
    pub expires: u64,
    /// The account's latest authorization, which lists the signing key.
    pub grant: GrantProof,
    /// The provider's stable libp2p peer ID.
    pub peer: String,
    /// Where to dial it, multiaddrs without `/p2p`: its onion service's
    /// `/onion3/<address>:<port>` on Tor, and addresses for TCP or QUIC
    /// when it gives direct ones. At most one onion address.
    pub addrs: Vec<String>,
    /// The offers it makes on the network: `inference` while it offers
    /// models, and any of `vm`, `hosting`, `ipfs` and `internet-access`.
    pub offers: Vec<String>,
    /// While `offers` names `ipfs`: where its Kubo takes connections from
    /// other IPFS peers, multiaddrs ending in `/p2p/<Kubo's peer ID>`. A
    /// computer that fetches a registry file has its own Kubo dial them.
    /// Left out of the JSON when empty, so a computer that doesn't know
    /// the field still takes a document that doesn't use it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ipfs_addrs: Vec<String>,
    /// While `offers` names `vm` or `hosting`: the sandbox each runs its
    /// sessions in, by offer name, numbered as an offer's `isolation`
    /// (specification, section 3.4): 1 a microVM, 2 gVisor, 3 Apple's
    /// Virtualization framework, 4 a confidential VM, 5 OpenVMM on
    /// Windows, 6 gVisor inside WSL2. Left out of the JSON when empty, as
    /// `ipfs_addrs` is.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub isolation: std::collections::BTreeMap<String, u8>,
    /// The models it keeps standing offers for.
    pub models: Vec<DocModel>,
    /// The hosts of the closed model providers it passes inference to.
    pub upstreams: Vec<String>,
    /// Whether it serves only requesters that prove their account.
    pub require_account: bool,
    /// The program and its version, such as `6529-ai/0.1.0`.
    pub software: String,
}

/// One model in a document.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DocModel {
    /// The model's name in the provider's catalog or in the registry, such
    /// as `qwen3-4b`.
    pub name: String,
    /// [`model_id`], `0x` hex.
    pub model_id: String,
    /// `float` or `upstream`.
    pub class: String,
}

impl SignedKind for ProviderDoc {
    const TAG: &'static str = "6529.AI.ProviderDoc.v1";
}

/// The highest isolation kind the specification numbers (section 3.4).
pub const MAX_ISOLATION: u8 = 6;

/// A standing inference offer: one model, one provider machine.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Offer {
    /// The provider's account, `0x` hex.
    pub account: String,
    /// The provider's peer ID.
    pub peer: String,
    /// The model's name, such as `qwen3-4b`.
    pub model: String,
    /// [`model_id`], `0x` hex.
    pub model_id: String,
    /// `float` or `upstream`.
    pub class: String,
    /// One of [`crate::call::MODALITIES`]: which routes the model answers.
    pub modality: String,
    /// The longest request it takes, in tokens; 0 when the engine doesn't say.
    pub max_context: u32,
    /// Requests it runs at once for everyone.
    pub max_concurrent: u32,
    /// Its own 95th percentile of the time to the first token over its last
    /// 100 requests, in milliseconds; 0 before it has served any.
    pub ttft_p95_ms: u32,
    /// Its own median of output tokens a second; 0 before it has served any.
    pub tokens_per_sec: u32,
    /// Whether it serves only requesters that prove their account.
    pub require_account: bool,
    /// Unix milliseconds when it was signed.
    pub issued: u64,
    /// Unix milliseconds after which it no longer counts.
    pub valid_until: u64,
    /// What a million input tokens cost, in base units of the chain's
    /// currency, as a decimal. Left out when the model is free, so a free
    /// offer reads and hashes as before prices came.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price_in_per_m: Option<String>,
    /// What a million output tokens cost, as `price_in_per_m`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price_out_per_m: Option<String>,
}

/// A price as an offer gives it: a decimal of base units, at most 39
/// digits, with no sign or leading zero.
fn price_of(text: &Option<String>, what: &str) -> Result<u128, String> {
    match text {
        None => Ok(0),
        Some(t)
            if t.is_empty()
                || t.len() > 39
                || !t.bytes().all(|b| b.is_ascii_digit())
                || (t.len() > 1 && t.starts_with('0')) =>
        {
            Err(format!("{what} {t:?}: a decimal of base units"))
        }
        Some(t) => t.parse().map_err(|_| format!("{what} {t:?}: over 128 bits")),
    }
}

/// A price as an offer writes it: none for 0.
pub fn price_text(base: u128) -> Option<String> {
    (base != 0).then(|| base.to_string())
}

impl Offer {
    /// The offer's prices; free when it gives none.
    ///
    /// # Errors
    ///
    /// A price that isn't a decimal of base units.
    pub fn prices(&self) -> Result<ai_pay::tab::Prices, String> {
        Ok(ai_pay::tab::Prices {
            in_per_m: price_of(&self.price_in_per_m, "priceInPerM")?,
            out_per_m: price_of(&self.price_out_per_m, "priceOutPerM")?,
        })
    }
}

impl SignedKind for Offer {
    const TAG: &'static str = "6529.AI.Offer.v1";
}

/// What a model's ID is made from: the catalog entry's name, engine and
/// files, or its upstream's model name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelManifest {
    pub id: String,
    pub engine: String,
    /// Each file's name, SHA-256 in lowercase hex, and size.
    pub files: Vec<(String, String, u64)>,
    /// The model's name at its upstream, for the upstream class.
    pub upstream: Option<String>,
}

/// A catalog model's ID on the network: `keccak256` of the RFC 8785
/// canonical JSON of
/// `{"engine", "files": [{"bytes", "name", "sha256"}], "id", "upstream"}`,
/// the files sorted by name. Two providers get the same ID when their
/// catalogs name the same files under the same name. Nothing checks that a
/// provider runs those files. A registry model's ID is
/// [`registry_model_id`].
pub fn model_id(m: &ModelManifest) -> B32 {
    let mut files = m.files.clone();
    files.sort();
    let files: Vec<serde_json::Value> =
        files.iter().map(|(name, sha, bytes)| json!({"name": name, "sha256": sha, "bytes": bytes})).collect();
    let v = json!({"id": m.id, "engine": m.engine, "files": files, "upstream": m.upstream});
    // A file over 2^53 - 1 bytes doesn't exist; hash the plain JSON then.
    keccak256(&canonical(&v).unwrap_or_else(|_| v.to_string().into_bytes()))
}

/// A registry model's ID on the network: its manifest's SHA-256, as the
/// registry's index gives it in `manifestSha256`. Every provider that
/// serves the model from an index that lists the same manifest offers the
/// same ID. The manifest's CID is the raw block of the same SHA-256, and
/// the chain's `modelId` is derived from it, so the three name one
/// manifest. Nothing checks that a provider runs the manifest's files.
///
/// # Errors
///
/// `sha256` is not 64 hex digits.
pub fn registry_model_id(sha256: &str) -> Result<B32, String> {
    if sha256.len() != 64 {
        return Err(format!("{sha256:?} is not a SHA-256 of 64 hex digits"));
    }
    parse32(&format!("0x{sha256}")).map_err(|e| format!("{sha256:?} is not a SHA-256 of 64 hex digits: {e}"))
}

/// The ID a requester asks for: `<name>@<first 8 hex of the model's ID>`,
/// the form the specification's section 2.2 gives network models.
pub fn network_model_id(name: &str, model_id: &B32) -> String {
    format!("{name}@{}", &hex32(model_id)[2..10])
}

/// Whether a document's address leads to the public internet: its first
/// part is an IPv4 or IPv6 address outside the loopback, private,
/// link-local, shared, unique-local, documentation, benchmarking, multicast
/// and other ranges reserved from it, or an onion address, which Tor
/// reaches and no host on this computer's own network can answer. A name
/// such as `/dns4/...` can resolve to any address, so it counts as not
/// public.
pub fn public_addr(addr: &Multiaddr) -> bool {
    use libp2p::multiaddr::Protocol;
    use std::net::{Ipv4Addr, Ipv6Addr};
    let v4 = |ip: Ipv4Addr| {
        let o = ip.octets();
        !(ip.is_unspecified()
            || ip.is_loopback()
            || ip.is_private()
            || ip.is_link_local()
            || ip.is_broadcast()
            || ip.is_multicast()
            || ip.is_documentation()
            || o[0] == 0
            || o[0] >= 240
            // 100.64.0.0/10, shared address space, often a cloud's own.
            || (o[0] == 100 && (o[1] & 0xc0) == 64)
            // 192.0.0.0/24, protocol assignments; 198.18.0.0/15, benchmarking.
            || (o[0] == 192 && o[1] == 0 && o[2] == 0)
            || (o[0] == 198 && (o[1] & 0xfe) == 18))
    };
    let v6 = |ip: Ipv6Addr| {
        if let Some(mapped) = ip.to_ipv4_mapped() {
            return v4(mapped);
        }
        let s = ip.segments();
        !(ip.is_unspecified()
            || ip.is_loopback()
            || ip.is_multicast()
            // fc00::/7, unique local; fe80::/10, link-local.
            || (s[0] & 0xfe00) == 0xfc00
            || (s[0] & 0xffc0) == 0xfe80
            // 2001:db8::/32, documentation; 64:ff9b:1::/48, local NAT64.
            || (s[0] == 0x2001 && s[1] == 0x0db8)
            || (s[0] == 0x64 && s[1] == 0xff9b && s[2] == 1))
    };
    match addr.iter().next() {
        Some(Protocol::Ip4(ip)) => v4(ip),
        Some(Protocol::Ip6(ip)) => v6(ip),
        Some(Protocol::Onion3(_)) => true,
        _ => false,
    }
}

/// The addresses of `addrs` this computer dials: all of them with
/// `private` on, the public ones ([`public_addr`]) otherwise.
pub fn dialable<T: AsRef<str>>(addrs: impl IntoIterator<Item = T>, private: bool) -> Vec<String> {
    addrs
        .into_iter()
        .map(|a| a.as_ref().to_string())
        .filter(|a| private || a.parse::<Multiaddr>().is_ok_and(|m| public_addr(&m)))
        .collect()
}

/// A document that passed [`check_doc`].
#[derive(Clone, Debug)]
pub struct CheckedDoc {
    pub key: [u8; 32],
    pub account: Address,
    pub auth_version: u64,
    pub grant_keys: Vec<[u8; 32]>,
    pub peer: PeerId,
    pub addrs: Vec<Multiaddr>,
    pub models: Vec<(String, B32)>,
}

fn bounded(what: &str, s: &str, max: usize) -> Result<(), String> {
    if s.is_empty() || s.len() > max || s.chars().any(char::is_control) {
        return Err(format!("{what} must be 1 to {max} characters without control characters"));
    }
    Ok(())
}

fn times(issued: u64, until: u64, now: u64) -> Result<(), String> {
    if issued > now + CLOCK_SKEW_MS {
        return Err(format!("signed {} s in the future: check this computer's clock", (issued - now) / 1000));
    }
    if until <= now {
        return Err("expired".into());
    }
    if until.saturating_sub(issued) > MAX_LIFETIME_MS {
        return Err(format!("counts for more than {} minutes", MAX_LIFETIME_MS / 60_000));
    }
    Ok(())
}

/// The onion service's address among a document's addresses,
/// `/onion3/<address>:<port>`, if it gives one.
pub fn onion_addr(addrs: &[Multiaddr]) -> Option<&Multiaddr> {
    addrs.iter().find(|a| crate::onion::is_onion(a))
}

/// An onion address in a document is a version 3 address whose checksum
/// holds, with a port and nothing after it. Any other address passes.
fn check_onion(addr: &Multiaddr) -> Result<(), String> {
    use libp2p::multiaddr::Protocol;
    let mut it = addr.iter();
    match it.next() {
        Some(Protocol::Onion3(o)) => {
            // The multiaddr's parser has refused port 0 already.
            if it.next().is_some() {
                return Err("an onion address with more after it".into());
            }
            let host = crate::onion::onion3_host(&o);
            host.parse::<tor_hscrypto::pk::HsId>().map_err(|e| format!("not an onion address: {e}"))?;
            Ok(())
        }
        Some(Protocol::Onion(..)) => Err("a version 2 onion address, which Tor no longer serves".into()),
        _ => Ok(()),
    }
}

/// Checks a document at `now` (Unix milliseconds) on `net`.
///
/// # Errors
///
/// What is wrong with it, in words.
pub fn check_doc(doc: &Signed<ProviderDoc>, net: &NetworkId, now: u64) -> Result<CheckedDoc, String> {
    let key = doc.verify(net)?;
    let d = &doc.body;
    let grant = d.grant.verify(net)?;
    if !grant.lists(&key) {
        return Err(format!(
            "authorization {} of {} doesn't list the signing key {}",
            grant.auth_version,
            grant.account,
            crate::signed::short_key(&key)
        ));
    }
    times(d.version, d.expires, now)?;
    let peer: PeerId = d.peer.parse().map_err(|e| format!("peer ID {:?}: {e}", d.peer))?;
    if d.addrs.len() > MAX_ADDRS {
        return Err(format!("{} addresses, more than {MAX_ADDRS}", d.addrs.len()));
    }
    let mut addrs = Vec::with_capacity(d.addrs.len());
    for a in &d.addrs {
        bounded("an address", a, 256)?;
        let addr = a.parse::<Multiaddr>().map_err(|e| format!("address {a:?}: {e}"))?;
        check_onion(&addr).map_err(|e| format!("address {a:?}: {e}"))?;
        addrs.push(addr);
    }
    if addrs.iter().filter(|a| crate::onion::is_onion(a)).count() > 1 {
        return Err("more than one onion address: a provider runs one onion service".into());
    }
    for (i, o) in d.offers.iter().enumerate() {
        if o != INFERENCE && !crate::services::SERVICE_OFFERS.contains(&o.as_str()) {
            return Err(format!(
                "offer {o:?}: the offers on the network are inference, vm, hosting, ipfs and internet-access"
            ));
        }
        if d.offers[..i].contains(o) {
            return Err(format!("the offer {o} is named twice"));
        }
    }
    if d.ipfs_addrs.len() > MAX_ADDRS {
        return Err(format!("{} IPFS addresses, more than {MAX_ADDRS}", d.ipfs_addrs.len()));
    }
    for a in &d.ipfs_addrs {
        bounded("an IPFS address", a, 256)?;
        let addr = a.parse::<Multiaddr>().map_err(|e| format!("IPFS address {a:?}: {e}"))?;
        if !matches!(addr.iter().last(), Some(libp2p::multiaddr::Protocol::P2p(_))) {
            return Err(format!("IPFS address {a:?} doesn't end in /p2p/<peer ID>"));
        }
    }
    for (offer, kind) in &d.isolation {
        if !matches!(offer.as_str(), crate::services::VM | crate::services::HOSTING) {
            return Err(format!("isolation is given for {offer:?}; only vm and hosting run sessions"));
        }
        if !d.offers.contains(offer) {
            return Err(format!("isolation is given for {offer}, an offer the document doesn't name"));
        }
        if !(1..=MAX_ISOLATION).contains(kind) {
            return Err(format!("isolation {kind} for {offer}: the kinds are 1 to {MAX_ISOLATION}"));
        }
    }
    if d.models.len() > MAX_MODELS {
        return Err(format!("{} models, more than {MAX_MODELS}", d.models.len()));
    }
    let mut models = Vec::with_capacity(d.models.len());
    for m in &d.models {
        bounded("a model's name", &m.name, 128)?;
        if !CLASSES.contains(&m.class.as_str()) {
            return Err(format!("class {:?} of {}: the classes are float and upstream", m.class, m.name));
        }
        models.push((m.name.clone(), parse32(&m.model_id).map_err(|e| format!("{}'s model ID: {e}", m.name))?));
    }
    if d.upstreams.len() > 16 {
        return Err("more than 16 upstreams".into());
    }
    for u in &d.upstreams {
        bounded("an upstream's host", u, 253)?;
    }
    bounded("the software", &d.software, 64)?;
    Ok(CheckedDoc {
        key,
        account: grant.account,
        auth_version: grant.auth_version,
        grant_keys: grant.keys,
        peer,
        addrs,
        models,
    })
}

/// An offer that passed [`check_offer`]; the book then matches it with its
/// document.
#[derive(Clone, Debug)]
pub struct CheckedOffer {
    pub key: [u8; 32],
    pub account: Address,
    pub peer: PeerId,
    pub model_id: B32,
}

/// Checks an offer by itself at `now` on `net`.
///
/// # Errors
///
/// What is wrong with it, in words.
pub fn check_offer(offer: &Signed<Offer>, net: &NetworkId, now: u64) -> Result<CheckedOffer, String> {
    let key = offer.verify(net)?;
    let o = &offer.body;
    let account = Address::parse(&o.account).map_err(|e| format!("the offer's account: {e}"))?;
    let peer: PeerId = o.peer.parse().map_err(|e| format!("peer ID {:?}: {e}", o.peer))?;
    bounded("a model's name", &o.model, 128)?;
    let model_id = parse32(&o.model_id).map_err(|e| format!("the offer's model ID: {e}"))?;
    if !CLASSES.contains(&o.class.as_str()) {
        return Err(format!("class {:?}: the classes are float and upstream", o.class));
    }
    if !crate::call::MODALITIES.contains(&o.modality.as_str()) {
        return Err(format!("modality {:?}: the modalities are {:?}", o.modality, crate::call::MODALITIES));
    }
    times(o.issued, o.valid_until, now)?;
    o.prices()?;
    Ok(CheckedOffer { key, account, peer, model_id })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_ids_follow_the_files() {
        let m = ModelManifest {
            id: "qwen3-4b".into(),
            engine: "llama-cpp".into(),
            files: vec![("b.gguf".into(), "bb".repeat(32), 2), ("a.gguf".into(), "aa".repeat(32), 1)],
            upstream: None,
        };
        let mut reordered = m.clone();
        reordered.files.reverse();
        assert_eq!(model_id(&m), model_id(&reordered), "file order doesn't count");
        let mut other = m.clone();
        other.files[0].1 = "cc".repeat(32);
        assert_ne!(model_id(&m), model_id(&other), "other weights, another model");
        let id = network_model_id("qwen3-4b", &model_id(&m));
        assert!(id.starts_with("qwen3-4b@") && id.len() == "qwen3-4b@".len() + 8, "{id}");
    }

    #[test]
    fn only_public_addresses_count_as_public() {
        // A documentation address, then two public resolvers' addresses.
        let public =
            ["/ip4/203.0.113.7/tcp/4529", "/ip4/8.8.8.8/udp/4529/quic-v1", "/ip6/2606:4700:4700::1111/tcp/4529"];
        let not = [
            "/ip4/127.0.0.1/tcp/4529",
            "/ip4/10.1.2.3/tcp/4001",
            "/ip4/172.16.0.9/tcp/4001",
            "/ip4/192.168.1.5/tcp/4001",
            "/ip4/169.254.169.254/tcp/80",
            "/ip4/100.64.0.1/tcp/1",
            "/ip4/0.0.0.0/tcp/1",
            "/ip4/198.18.0.1/tcp/1",
            "/ip6/::1/tcp/4529",
            "/ip6/fe80::1/tcp/4529",
            "/ip6/fd00::1/tcp/4529",
            "/ip6/::ffff:10.0.0.1/tcp/4529",
            "/dns4/localhost/tcp/4001",
        ];
        let p = |a: &str| public_addr(&a.parse().unwrap());
        assert!(p(public[1]) && p(public[2]), "public addresses");
        let onion = "/onion3/vww6ybal4bd7szmgncyruucpgfkqahzddi37ktceo3ah7ngmcopnpyyd:4529";
        assert!(p(onion), "an onion address goes through Tor, never to this computer's network");
        assert!(!p(public[0]), "a documentation address isn't on the internet");
        for a in not {
            assert!(!p(a), "{a}");
        }
        let all = ["/ip4/10.1.2.3/tcp/4001", public[1]];
        assert_eq!(dialable(all, false), [public[1]]);
        assert_eq!(dialable(all, true), all);
    }

    #[test]
    fn a_registry_models_id_is_its_manifests_sha256() {
        let sha = "ab".repeat(32);
        let id = registry_model_id(&sha).unwrap();
        assert_eq!(id, [0xab; 32]);
        assert_eq!(network_model_id("qwen3-4b-gguf", &id), "qwen3-4b-gguf@abababab");
        for bad in ["", "ab", &"zz".repeat(32), &format!("0x{}", "ab".repeat(31))] {
            assert!(registry_model_id(bad).is_err(), "{bad}");
        }
    }
}
