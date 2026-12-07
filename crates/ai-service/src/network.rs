//! The `[network]` section of the config, and the 6529 AI network while
//! the service runs it.
//!
//! With `enabled = true` the service runs a libp2p host on the named
//! network. A request on any `/v1` route for a model no engine here serves
//! goes to the providers that `providers` lists. Each entry has the shape
//! of the chain's provider record, which takes the list's place once the
//! chain carries it: a contact of 1 to 3 addresses, and the account when
//! known. A computer that only serves needs no list.
//!
//! A model `offer` names, from the catalog or the registry and of any
//! modality, is offered to others once the account's latest authorization
//! lists this computer's serving key, and while the model's engine takes
//! requests; `offer = ["*"]` offers every model served here. A registry
//! model whose license excludes the config's `territory` from serving is
//! not offered. An offer listed in `offers`, among `vm`, `hosting`, `ipfs`
//! and `internet-access`, is made on the network under the same
//! authorization while it runs here. The service checks all of it every 15
//! seconds.
//!
//! `transport` says how it connects. On `tor`, the default in local mode,
//! a computer that offers anything publishes an onion service and gives
//! only its onion address, and requests go to providers' onion addresses
//! through Tor. `direct`, gateway mode's default and the AWS configs',
//! uses TCP and QUIC only; `both` offers an onion address and direct ones.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ai_api::network::LocalEngines;
use ai_api::network_offers::{NetworkEgress, NetworkHold, NetworkSessions, SessionRules};
use ai_api::registry::LicenseHere;
use ai_api::{ApiState, Offers};
use ai_engines::Engines;
use ai_keys::serving::ServingKey;
use ai_keys::Address;
use ai_models::Catalog;
use ai_net::doc::{model_id, registry_model_id, ModelManifest};
use ai_net::services::SERVICE_OFFERS;
use ai_net::{
    Dialing, EgressHost, HoldBlocks, Keypair, Multiaddr, Net, NetConfig, NetServices, NetworkId, OfferedModel, PeerId,
    Policy, ProviderEntry, ProviderSetup, Providers, SessionHost, Timing, Transport,
};
use ai_types::{Engine, Offer, OfferState};
use serde::{Deserialize, Serialize};
use tokio::task::JoinHandle;

use crate::config::Serve;

/// An enum's name as the config and the catalog spell it.
fn name_of<T: Serialize>(t: &T) -> String {
    serde_json::to_value(t).ok().and_then(|v| v.as_str().map(String::from)).unwrap_or_default()
}

/// The port a provider listens on, TCP and UDP, unless `listen` says.
pub const DEFAULT_PORT: u16 = 4529;

/// In `offer`, every model this computer serves.
pub const EVERY_MODEL: &str = "*";

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NetworkConfig {
    #[serde(default)]
    pub enabled: bool,
    /// Whether the page shows the network: the first run's choice, the
    /// Network and Other providers sections, and the account that serving
    /// needs. The release's default configs set it to false, for a release
    /// that runs everything on the computer itself. The network's routes
    /// answer either way.
    #[serde(default = "yes")]
    pub show_in_page: bool,
    /// The network's name; its NETWORK_ID is derived from it.
    #[serde(default = "default_name")]
    pub name: String,
    /// Multiaddrs to listen on. Left out: TCP and QUIC on port 4529 on
    /// every address when `offer` lists a model, and nothing otherwise,
    /// since a computer that only requests dials out.
    pub listen: Option<Vec<String>>,
    /// The addresses this computer's provider document gives, when the
    /// ones it listens on aren't the ones others reach it at.
    #[serde(default)]
    pub announce: Vec<String>,
    /// The providers to use, each a contact address, or a table with
    /// `contact` and `account`.
    #[serde(default)]
    pub providers: Vec<ProviderSpec>,
    /// Models to offer to others: from `[[serve]]`, registry models served
    /// from the page, or `"*"` for every model served here.
    #[serde(default)]
    pub offer: Vec<String>,
    /// The other offers to make on the network while they run here: `vm`,
    /// `hosting`, `ipfs` and `internet-access`.
    #[serde(default)]
    pub offers: Vec<String>,
    #[serde(default)]
    pub allow_accounts: Vec<String>,
    #[serde(default)]
    pub deny_accounts: Vec<String>,
    #[serde(default)]
    pub allow_peers: Vec<String>,
    #[serde(default)]
    pub deny_peers: Vec<String>,
    /// Serve only requesters that prove their account.
    #[serde(default)]
    pub require_account: bool,
    #[serde(default = "default_max_concurrent")]
    pub max_concurrent: u32,
    #[serde(default = "default_max_concurrent_each")]
    pub max_concurrent_each: u32,
    #[serde(default = "default_requests_per_minute")]
    pub requests_per_minute: u32,
    /// Prove this computer's account to providers that serve only
    /// requesters that do.
    #[serde(default = "yes")]
    pub prove_account: bool,
    /// How this computer connects: `tor`, `direct` or `both`. Left out:
    /// `tor` in local mode, and `direct` in gateway mode, whose users'
    /// prompts the gateway sees anyway.
    pub transport: Option<Transport>,
    /// On `tor`: dial a provider's direct addresses when its document gives
    /// no onion address. That provider then sees this computer's IP
    /// address.
    #[serde(default)]
    pub allow_direct: bool,
    /// Dial the private and loopback addresses that other providers'
    /// documents give, from this computer and from its Kubo. Off by
    /// default, so a document can't make this computer connect into its
    /// own network; machines that reach each other on private addresses,
    /// such as one cloud's instances, turn it on.
    #[serde(default)]
    pub dial_private_addrs: bool,
    /// The user and group IDs a session that another computer starts here
    /// may run as. Left out, only 1000.
    #[serde(default = "default_session_uids")]
    pub session_uids: Vec<u32>,
    /// The most checkpoint data, in MiB, that one requester on the network
    /// keeps here. Past it, its checkpoints are refused.
    #[serde(default = "default_checkpoint_mb_each")]
    pub checkpoint_mb_each: u64,
    /// What a million input tokens of any model this computer offers cost,
    /// in $fake6529, such as "0.01". A priced model is served only on a
    /// payment channel of the 6529 chain. Free unless set.
    #[serde(default)]
    pub price_in_per_m: Option<String>,
    /// What a million output tokens cost, as `price_in_per_m`.
    #[serde(default)]
    pub price_out_per_m: Option<String>,
}

impl Default for NetworkConfig {
    fn default() -> NetworkConfig {
        NetworkConfig {
            enabled: false,
            show_in_page: true,
            name: default_name(),
            listen: None,
            announce: vec![],
            providers: vec![],
            offer: vec![],
            offers: vec![],
            allow_accounts: vec![],
            deny_accounts: vec![],
            allow_peers: vec![],
            deny_peers: vec![],
            require_account: false,
            max_concurrent: default_max_concurrent(),
            max_concurrent_each: default_max_concurrent_each(),
            requests_per_minute: default_requests_per_minute(),
            prove_account: true,
            transport: None,
            allow_direct: false,
            dial_private_addrs: false,
            session_uids: default_session_uids(),
            checkpoint_mb_each: default_checkpoint_mb_each(),
            price_in_per_m: None,
            price_out_per_m: None,
        }
    }
}

fn default_session_uids() -> Vec<u32> {
    SessionRules::default().uids
}

fn default_checkpoint_mb_each() -> u64 {
    ai_api::network_offers::CHECKPOINT_MB_EACH
}

fn default_name() -> String {
    ai_net::DEFAULT_NETWORK.into()
}

fn default_max_concurrent() -> u32 {
    Policy::default().max_concurrent
}

fn default_max_concurrent_each() -> u32 {
    Policy::default().max_concurrent_each
}

fn default_requests_per_minute() -> u32 {
    Policy::default().requests_per_minute
}

fn yes() -> bool {
    true
}

/// A provider in `providers`: one contact address as a string, or a table
/// with `contact`, 1 to 3 addresses, and `account`, as the chain's provider
/// record names them. A contact address may end in `/p2p/<peer ID>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderSpec {
    pub contact: Vec<String>,
    pub account: Option<String>,
}

impl<'de> Deserialize<'de> for ProviderSpec {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<ProviderSpec, D::Error> {
        use serde::de::Error;
        struct Spec;
        impl<'de> serde::de::Visitor<'de> for Spec {
            type Value = ProviderSpec;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a provider's contact address, or a table with contact and account")
            }
            fn visit_str<E: Error>(self, s: &str) -> Result<ProviderSpec, E> {
                Ok(ProviderSpec { contact: vec![s.to_string()], account: None })
            }
            fn visit_map<M: serde::de::MapAccess<'de>>(self, mut m: M) -> Result<ProviderSpec, M::Error> {
                let (mut contact, mut account) = (None, None);
                while let Some(k) = m.next_key::<String>()? {
                    match k.as_str() {
                        "contact" => contact = Some(m.next_value::<Vec<String>>()?),
                        "account" => account = Some(m.next_value::<String>()?),
                        other => {
                            return Err(M::Error::custom(format!(
                                "{other:?} is not a provider's key: a provider takes contact and account"
                            )))
                        }
                    }
                }
                let contact = contact.ok_or_else(|| M::Error::custom("a provider needs contact, its addresses"))?;
                Ok(ProviderSpec { contact, account })
            }
        }
        d.deserialize_any(Spec)
    }
}

impl ProviderSpec {
    /// The entry ai-net takes.
    pub(crate) fn entry(&self) -> Result<ProviderEntry, String> {
        let contact = self
            .contact
            .iter()
            .map(|a| a.parse::<Multiaddr>().map_err(|e| format!("{a:?} is not a multiaddr: {e}")))
            .collect::<Result<Vec<_>, _>>()?;
        let account = match &self.account {
            Some(a) => Some(Address::parse(a.trim()).map_err(|_| format!("account {a:?} is not a wallet address"))?),
            None => None,
        };
        let entry = ProviderEntry { contact, account, keys: Vec::new() };
        entry.check()?;
        Ok(entry)
    }
}

fn addrs(what: &str, list: &[String]) -> Result<Vec<Multiaddr>, String> {
    list.iter()
        .map(|a| a.parse::<Multiaddr>().map_err(|e| format!("network.{what}: {a:?} is not a multiaddr: {e}")))
        .collect()
}

fn accounts(what: &str, list: &[String]) -> Result<Vec<Address>, String> {
    list.iter()
        .map(|a| Address::parse(a.trim()).map_err(|_| format!("network.{what}: {a:?} is not a wallet address")))
        .collect()
}

fn peers(what: &str, list: &[String]) -> Result<Vec<PeerId>, String> {
    list.iter().map(|p| p.parse::<PeerId>().map_err(|_| format!("network.{what}: {p:?} is not a peer ID"))).collect()
}

impl NetworkConfig {
    /// Checks every value, whether or not the network is on. `registry` says
    /// whether the config has `[registry]`, whose models the page can serve.
    pub fn check(&self, serve: &[Serve], registry: bool) -> Result<(), String> {
        NetworkId::new(&self.name).map_err(|e| format!("network.name: {e}"))?;
        addrs("listen", self.listen.as_deref().unwrap_or_default())?;
        addrs("announce", &self.announce)?;
        let providers = self.provider_entries()?;
        accounts("allow_accounts", &self.allow_accounts)?;
        accounts("deny_accounts", &self.deny_accounts)?;
        peers("allow_peers", &self.allow_peers)?;
        peers("deny_peers", &self.deny_peers)?;
        if self.offer.iter().any(|m| m == EVERY_MODEL) && self.offer.len() > 1 {
            return Err("network.offer: \"*\" offers every model served here; list no other model with it".into());
        }
        for m in self.offer.iter().filter(|m| *m != EVERY_MODEL) {
            if !serve.iter().any(|s| &s.model == m) && !registry {
                return Err(format!(
                    "network.offer: {m} is not in [[serve]], and the config has no [registry] it could be served from; a computer offers only what it serves"
                ));
            }
        }
        for (i, o) in self.offers.iter().enumerate() {
            if o == "inference" {
                return Err("network.offers: inference is offered by model; list the models in network.offer".into());
            }
            if !SERVICE_OFFERS.contains(&o.as_str()) {
                return Err(format!(
                    "network.offers: {o:?} is not an offer; the offers are vm, hosting, ipfs and internet-access"
                ));
            }
            if self.offers[..i].contains(o) {
                return Err(format!("network.offers: {o} is listed twice"));
            }
        }
        if self.session_uids.is_empty() {
            return Err(format!(
                "network.session_uids lists no user; leave it out for {}",
                ai_api::network_offers::NETWORK_UID
            ));
        }
        if self.checkpoint_mb_each == 0 {
            return Err("network.checkpoint_mb_each must be at least 1".into());
        }
        if self.max_concurrent == 0 || self.max_concurrent_each == 0 || self.requests_per_minute == 0 {
            return Err(
                "network: max_concurrent, max_concurrent_each and requests_per_minute must be at least 1".into()
            );
        }
        let transport = self.transport();
        if self.enabled && transport == Transport::Tor {
            // Each of these would show this computer's IP address, which
            // transport = "tor" keeps from peers.
            if self.listen.is_some() || !self.announce.is_empty() {
                return Err(
                    "network.listen and network.announce give direct addresses, and transport = \"tor\" gives only an onion address: set transport = \"both\" to give them too, or leave them out".into()
                );
            }
            if !self.allow_direct {
                for (i, p) in providers.iter().enumerate() {
                    if !p.contact.iter().any(ai_net::onion::is_onion) {
                        return Err(format!(
                            "network.providers: provider {} gives no onion address, and transport = \"tor\" dials only onion addresses: give its onion address, or set allow_direct = true, which shows that provider this computer's IP address",
                            i + 1
                        ));
                    }
                }
            }
        } else if self.allow_direct && transport != Transport::Tor {
            return Err(format!(
                "network.allow_direct is for transport = \"tor\"; transport = \"{transport}\" dials direct addresses already"
            ));
        }
        if self.enabled
            && transport != Transport::Tor
            && self.listen.as_ref().is_some_and(Vec::is_empty)
            && self.offers_anything()
        {
            return Err(
                "network.offer and network.offers need an address to listen on: leave listen out, or name one".into()
            );
        }
        Ok(())
    }

    /// The providers list, as ai-net takes it: the one place the list comes
    /// from until the chain's provider records fill the same entries.
    pub fn provider_entries(&self) -> Result<Vec<ProviderEntry>, String> {
        self.providers
            .iter()
            .enumerate()
            .map(|(i, p)| p.entry().map_err(|why| format!("network.providers: provider {}: {why}", i + 1)))
            .collect()
    }

    /// The transport: the config's, or `tor` when it names none. Gateway
    /// mode's default, `direct`, is filled in when the config is read.
    pub fn transport(&self) -> Transport {
        self.transport.unwrap_or(Transport::Tor)
    }

    /// Whether this computer offers anything to others on the network.
    fn offers_anything(&self) -> bool {
        !self.offer.is_empty() || !self.offers.is_empty()
    }

    fn listen_addrs(&self) -> Result<Vec<Multiaddr>, String> {
        match &self.listen {
            Some(l) => addrs("listen", l),
            None if !self.offers_anything() || self.transport() == Transport::Tor => Ok(vec![]),
            None => addrs(
                "listen",
                &[format!("/ip4/0.0.0.0/tcp/{DEFAULT_PORT}"), format!("/ip4/0.0.0.0/udp/{DEFAULT_PORT}/quic-v1")],
            ),
        }
    }

    /// What sessions that other computers start here may do.
    /// The prices `price_in_per_m` and `price_out_per_m` set, in base units.
    ///
    /// # Errors
    ///
    /// A price that isn't an amount with at most 18 decimals.
    pub fn prices(&self) -> Result<ai_pay::tab::Prices, String> {
        let base = |name: &str, v: &Option<String>| match v {
            None => Ok(0),
            Some(t) => ai_chain::wallet::parse_amount(t).map_err(|e| format!("[network] {name} {e}")),
        };
        Ok(ai_pay::tab::Prices {
            in_per_m: base("price_in_per_m", &self.price_in_per_m)?,
            out_per_m: base("price_out_per_m", &self.price_out_per_m)?,
        })
    }

    pub fn session_rules(&self) -> SessionRules {
        SessionRules {
            uids: self.session_uids.clone(),
            checkpoint_bytes_each: self.checkpoint_mb_each.saturating_mul(1 << 20),
        }
    }

    fn policy(&self) -> Result<Policy, String> {
        Ok(Policy {
            allow_accounts: accounts("allow_accounts", &self.allow_accounts)?.into_iter().collect(),
            deny_accounts: accounts("deny_accounts", &self.deny_accounts)?.into_iter().collect(),
            allow_peers: peers("allow_peers", &self.allow_peers)?.into_iter().collect(),
            deny_peers: peers("deny_peers", &self.deny_peers)?.into_iter().collect(),
            require_account: self.require_account,
            max_concurrent: self.max_concurrent,
            max_concurrent_each: self.max_concurrent_each,
            requests_per_minute: self.requests_per_minute,
        })
    }
}

/// The network while the service runs it.
pub struct NetworkRuntime {
    net: Arc<Net>,
    refresh: JoinHandle<()>,
    /// Keeps the host's providers list in step with its sources.
    follow: JoinHandle<()>,
    state: Arc<ApiState>,
}

/// A model this computer offers now, and the upstream it passes to.
#[derive(Clone)]
struct Offered {
    model: OfferedModel,
    upstream: Option<String>,
}

/// The host of an upstream's base URL, as a document names it.
fn host_of(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    rest.split(['/', '?', '#']).next().unwrap_or(rest).to_string()
}

/// What the refresh needs to know about the models to offer.
struct Offering {
    /// The names `offer` lists, or None for every model served here.
    names: Option<Vec<String>>,
    catalog: Catalog,
    /// The `context` each `[[serve]]` entry gives.
    contexts: Vec<(String, u32)>,
    /// The last thing said in the log about each registry model's license,
    /// so a refresh every 15 seconds says it once.
    said: Mutex<HashMap<String, String>>,
}

impl Offering {
    fn new(cfg: &NetworkConfig, catalog: &Catalog, serve: &[Serve]) -> Offering {
        let every = cfg.offer.iter().any(|m| m == EVERY_MODEL);
        Offering {
            names: (!every).then(|| cfg.offer.clone()),
            catalog: catalog.clone(),
            contexts: serve.iter().filter_map(|s| s.context.map(|c| (s.model.clone(), c))).collect(),
            said: Mutex::new(HashMap::new()),
        }
    }

    /// Logs `line` about `name`'s license when it differs from the last
    /// one; None forgets the last one.
    fn say_license(&self, name: &str, line: Option<String>) {
        let mut said = self.said.lock().unwrap_or_else(|e| e.into_inner());
        match line {
            Some(l) if said.get(name) != Some(&l) => {
                log::warn!("{l}");
                said.insert(name.to_string(), l);
            }
            Some(_) => {}
            None => {
                said.remove(name);
            }
        }
    }

    fn is_empty(&self) -> bool {
        self.names.as_ref().is_some_and(Vec::is_empty)
    }

    /// The models to offer whose engines take requests now. A catalog
    /// model's ID comes from its catalog entry. A registry model's is its
    /// manifest's SHA-256, from the registry's index; while the index can't
    /// be read, the model waits. A registry model whose license excludes
    /// the config's territory from serving is left out, and one whose
    /// license excludes territories while the config states none is offered
    /// with a warning. Also the count of models it could offer.
    async fn ready(&self, engines: &Engines, state: &ApiState) -> (Vec<Offered>, usize) {
        let names: Vec<String> = match &self.names {
            Some(n) => n.clone(),
            None => engines.handles().into_iter().map(|h| h.model_id).collect(),
        };
        let mut out = Vec::new();
        for name in &names {
            let Some(h) = engines.find(name).filter(|h| h.state().accepts_requests()) else { continue };
            let max_context = self.contexts.iter().find(|(m, _)| m == name).map_or(0, |(_, c)| *c);
            let modality = name_of(&h.modality);
            // A provider document lists only the network's routes; text to
            // speech is not one of them, and would make the whole document
            // invalid.
            if !ai_net::call::MODALITIES.contains(&modality.as_str()) {
                continue;
            }
            if let Some(e) = self.catalog.get(name) {
                let m = &e.model;
                let manifest = ModelManifest {
                    id: m.id.clone(),
                    engine: name_of(&m.engine),
                    files: m.files.iter().map(|f| (f.name.clone(), f.sha256.to_ascii_lowercase(), f.bytes)).collect(),
                    upstream: e.upstream.as_ref().map(|u| u.model.clone()),
                };
                let class = if m.engine == Engine::Upstream { "upstream" } else { "float" };
                out.push(Offered {
                    model: OfferedModel {
                        name: name.clone(),
                        model_id: model_id(&manifest),
                        class: class.into(),
                        modality,
                        max_context,
                    },
                    upstream: e.upstream.as_ref().map(|u| host_of(&u.base_url)),
                });
                continue;
            }
            let Some(registry) = state.offers.registry() else { continue };
            let ipfs = state.offers.ipfs();
            let entry = match registry.index(ipfs.as_deref()).await {
                Ok(index) => index.get(name).cloned(),
                Err(e) => {
                    log::debug!("the network: {name} waits for the registry's index: {e}");
                    continue;
                }
            };
            let Some(entry) = entry else { continue };
            match registry.network_license(&entry, ipfs.as_deref()).await {
                Ok(LicenseHere::Clear) => self.say_license(name, None),
                Ok(LicenseHere::Unstated(why)) => self.say_license(
                    name,
                    Some(format!(
                        "the network: {name} is offered, but {why}; set territory in the config to the countries this computer runs in, as ISO 3166-1 codes"
                    )),
                ),
                Ok(LicenseHere::Excluded(why)) => {
                    self.say_license(name, Some(format!("the network: {name} is not offered: {why}")));
                    continue;
                }
                Err(e) => {
                    log::debug!("the network: {name} waits for its manifest, to check its license: {e}");
                    continue;
                }
            }
            match registry_model_id(&entry.manifest_sha256) {
                Ok(id) => out.push(Offered {
                    model: OfferedModel {
                        name: name.clone(),
                        model_id: id,
                        class: "float".into(),
                        modality,
                        max_context,
                    },
                    upstream: None,
                }),
                Err(e) => log::warn!("the network: {name}'s manifest SHA-256 in the index: {e}"),
            }
        }
        (out, names.len())
    }
}

impl NetworkRuntime {
    /// Starts the network when the config turns it on.
    /// `providers` gives the providers list, from every source, and the
    /// host follows it while it runs.
    pub async fn start(
        cfg: &NetworkConfig,
        data: &Path,
        engines: Engines,
        catalog: &Catalog,
        serve: &[Serve],
        state: Arc<ApiState>,
        providers: Arc<Providers>,
    ) -> Result<Option<NetworkRuntime>, String> {
        if !cfg.enabled {
            return Ok(None);
        }
        let peer_key = if !cfg.offers_anything() {
            Keypair::generate_ed25519()
        } else {
            ai_net::peer_key::load_or_create(data).map_err(|e| format!("the network's peer key: {e}"))?
        };
        let transport = cfg.transport();
        if transport == Transport::Tor && cfg.offers.iter().any(|o| o == "ipfs") {
            log::info!(
                "the network: on Tor, this computer's provider document gives no address of its Kubo, which takes connections directly; other computers fetch registry files from the gateways instead"
            );
        }
        let net = Net::start(NetConfig {
            network: NetworkId::new(&cfg.name)?,
            listen: cfg.listen_addrs()?,
            announce: addrs("announce", &cfg.announce)?,
            // The sources fill the list once the host runs, below.
            providers: vec![],
            peer_key,
            policy: cfg.policy()?,
            prove_account: cfg.prove_account,
            timing: Timing::for_transport(transport),
            software: format!("6529-ai/{}", env!("CARGO_PKG_VERSION")),
            data_dir: Some(data.to_path_buf()),
            dialing: Dialing { transport, allow_direct: cfg.allow_direct },
            onion_service: cfg.offers_anything() && transport.uses_tor(),
            dial_private_addrs: cfg.dial_private_addrs,
            post_quantum: true,
        })
        .await?;
        let net = Arc::new(net);
        net.set_prices(cfg.prices()?);
        // The chain's payment channels, while [chain] is on.
        net.set_channels(state.chain().map(|c| c as Arc<dyn ai_net::tabs::Channels>));
        let c = providers.current();
        net.set_providers(c.entries, c.sources)?;
        let follow = tokio::spawn(providers.follow(net.clone()));
        state.set_network(Some(net.clone()));
        let engine: Arc<dyn ai_net::Engine> = Arc::new(LocalEngines::new(engines.clone())?);
        let offering = Offering::new(cfg, catalog, serve);
        let others = Others {
            names: cfg.offers.clone(),
            offers: state.offers.clone(),
            sessions: Arc::new(
                NetworkSessions::new(state.offers.clone(), Arc::downgrade(&net)).with_rules(cfg.session_rules()),
            ),
            hold: Arc::new(NetworkHold::new(state.offers.clone())),
            egress: Arc::new(NetworkEgress::new(state.offers.clone())),
        };
        let refresh =
            tokio::spawn(refresh(net.clone(), data.to_path_buf(), engines, offering, state.clone(), engine, others));
        Ok(Some(NetworkRuntime { net, refresh, follow, state }))
    }

    /// Stops the host, and takes the network from the API.
    pub async fn stop(self) {
        self.refresh.abort();
        let _ = self.refresh.await;
        self.follow.abort();
        let _ = self.follow.await;
        self.state.set_network(None);
        self.net.stop().await;
    }
}

/// The offers beside inference that `[network]` names, and what serves
/// each one for others.
struct Others {
    names: Vec<String>,
    offers: Arc<Offers>,
    sessions: Arc<dyn SessionHost>,
    hold: Arc<dyn HoldBlocks>,
    egress: Arc<dyn EgressHost>,
}

impl Others {
    /// The offers named that run here now.
    fn running(&self) -> Vec<String> {
        let o = &self.offers;
        let runs = |offer: Offer| matches!(o.state(offer), OfferState::Running { .. });
        let hosts = |offer: Offer| runs(offer) && o.host().is_some_and(|h| h.offers().contains(&offer));
        self.names
            .iter()
            .filter(|name| match name.as_str() {
                "vm" => hosts(Offer::Vm),
                "hosting" => hosts(Offer::Hosting),
                "ipfs" => runs(Offer::Ipfs) && o.ipfs().is_some(),
                "internet-access" => runs(Offer::InternetAccess) && o.egress().is_some(),
                _ => false,
            })
            .cloned()
            .collect()
    }

    fn services(&self, running: Vec<String>) -> NetServices {
        let isolation = [(Offer::Vm, "vm"), (Offer::Hosting, "hosting")]
            .into_iter()
            .filter(|(_, name)| running.iter().any(|r| r == name))
            .filter_map(|(offer, name)| {
                let kind = self.offers.host()?.isolation(offer)?;
                (kind > 0).then(|| (name.to_string(), kind))
            })
            .collect();
        NetServices {
            offers: running,
            isolation,
            sessions: Some(self.sessions.clone()),
            hold: Some(self.hold.clone()),
            egress: Some(self.egress.clone()),
            ipfs: self.offers.ipfs().and_then(|i| i.peer.clone()),
        }
    }
}

/// Keeps what this computer serves in line with the account's
/// authorization, the engines' states and the offers that run.
async fn refresh(
    net: Arc<Net>,
    data: PathBuf,
    engines: Engines,
    offering: Offering,
    state: Arc<ApiState>,
    engine: Arc<dyn ai_net::Engine>,
    others: Others,
) {
    let mut tick = tokio::time::interval(Duration::from_secs(15));
    let mut key: Option<Arc<ServingKey>> = None;
    let mut said = String::new();
    loop {
        tick.tick().await;
        if key.is_none() {
            // A computer that offers nothing makes no key; it proves an
            // account only with a key the Keys screen made.
            let loaded = if offering.is_empty() && others.names.is_empty() {
                ServingKey::load(&ai_keys::serving::key_path(&data))
            } else {
                ServingKey::load_or_create(&data).map(Some)
            };
            match loaded {
                Ok(k) => key = k.map(Arc::new),
                Err(e) => {
                    say(&mut said, format!("the network: the serving key: {e}"));
                    continue;
                }
            }
        }
        let Some(key) = key.clone() else {
            net.set_identity(None);
            continue;
        };
        // Signed here, or on another computer of the account and carried
        // here in that computer's provider document, which this computer
        // fetches when its providers list names that computer: the later
        // one counts. One signed here for another network serves nowhere
        // here, and says so.
        let (here, stale) = match ai_net::grant::latest_listing(&data.join("account"), &key.public(), net.network()) {
            Ok(h) => (h, None),
            Err(why) => (None, Some(why)),
        };
        let carried = net.grant_listing(&key.public());
        let grant = match (here, carried) {
            (Some(h), Some(c)) => Some(if c.auth_version > h.auth_version && c.account == h.account { c } else { h }),
            (h, c) => h.or(c),
        };
        net.set_identity(grant.clone().map(|g| (key.clone(), g)));
        if offering.is_empty() && others.names.is_empty() {
            if let (None, Some(why)) = (&grant, &stale) {
                say(&mut said, format!("the network: this computer proves no account to providers: {why}"));
            }
            net.set_provider(None);
            continue;
        }
        let Some(grant) = grant else {
            let why = stale.unwrap_or_else(|| {
                "no signed authorization lists this computer's serving key: link it on the Keys screen".into()
            });
            say(&mut said, format!("the network: not serving: {why}"));
            net.set_waiting(why);
            continue;
        };
        let (ready, of) = offering.ready(&engines, &state).await;
        let mut upstreams: Vec<String> = ready.iter().filter_map(|o| o.upstream.clone()).collect();
        upstreams.sort();
        upstreams.dedup();
        let running = others.running();
        let also = if others.names.is_empty() {
            String::new()
        } else if running.is_empty() {
            format!(", and none of {} now", others.names.join(", "))
        } else {
            format!(", and {}", running.join(", "))
        };
        say(&mut said, format!("the network: offering {} of {of} models{also} for {}", ready.len(), grant.account));
        net.set_services(others.services(running));
        net.set_provider(Some(ProviderSetup {
            key: key.clone(),
            grant,
            models: ready.into_iter().map(|o| o.model).collect(),
            upstreams,
            engine: engine.clone(),
        }));
    }
}

/// Logs `line` when it differs from the last one said.
fn say(said: &mut String, line: String) {
    if *said != line {
        log::info!("{line}");
        *said = line;
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn prices_are_free_unless_set_and_read_in_fake6529() {
        assert!(NetworkConfig::default().prices().unwrap().is_free());
        let c: NetworkConfig = toml::from_str(
            "price_in_per_m = \"0.001\"
price_out_per_m = \"0.01\"
",
        )
        .unwrap();
        let p = c.prices().unwrap();
        assert_eq!((p.in_per_m, p.out_per_m), (1_000_000_000_000_000, 10_000_000_000_000_000));
        let bad: NetworkConfig = toml::from_str(
            "price_out_per_m = \"-1\"
",
        )
        .unwrap();
        assert!(bad.prices().unwrap_err().contains("price_out_per_m"));
    }

    use super::*;

    fn spec(contact: &[&str]) -> ProviderSpec {
        ProviderSpec { contact: contact.iter().map(|a| a.to_string()).collect(), account: None }
    }

    /// An entry is a contact address, or a table shaped as the chain's
    /// provider record: a contact of 1 to 3 addresses, `/p2p` optional, and
    /// the account.
    #[test]
    fn providers_are_addresses_or_tables_shaped_as_the_record() {
        let onion = "/onion3/2gzyxa5ihm7nsggfxnu52rck2vv4rvmdlkiu3zzui5du4xyclen53wid:4529";
        let account = "0x2222222222222222222222222222222222222222";
        let text = format!(
            "enabled = true\noffer = [\"qwen\"]\n\
             providers = [\"{onion}\", {{ contact = [\"{onion}\", \"/ip4/198.51.100.7/tcp/4529\"], account = \"{account}\" }}]\n"
        );
        let c: NetworkConfig = toml::from_str(&text).unwrap();
        c.check(&[serve("qwen")], false).unwrap();
        let entries = c.provider_entries().unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!((entries[0].contact.len(), entries[0].account, entries[0].peer()), (1, None, None));
        assert_eq!(entries[1].contact.len(), 2);
        assert_eq!(entries[1].account.map(|a| a.to_string()), Some(account.to_string()));
        // The same as tables.
        let tables: NetworkConfig = toml::from_str(&format!(
            "[[providers]]\ncontact = [\"{onion}\"]\n\n[[providers]]\ncontact = [\"{onion}\"]\naccount = \"{account}\"\n"
        ))
        .unwrap();
        assert_eq!(tables.providers.len(), 2);
        let e = toml::from_str::<NetworkConfig>("[[providers]]\naddress = \"x\"\n").unwrap_err().to_string();
        assert!(e.contains("not a provider's key"), "{e}");
        let e = toml::from_str::<NetworkConfig>("[[providers]]\naccount = \"0x22\"\n").unwrap_err().to_string();
        assert!(e.contains("needs contact"), "{e}");
        let four = NetworkConfig { providers: vec![spec(&[onion, onion, onion, onion])], ..c.clone() };
        let e = four.check(&[serve("qwen")], false).unwrap_err();
        assert!(e.contains("network.providers: provider 1: contact gives 4 addresses"), "{e}");
    }

    fn serve(model: &str) -> Serve {
        Serve { context: Some(8192), ..Serve::named(model) }
    }

    #[test]
    fn a_network_table_parses_and_its_mistakes_are_refused() {
        let ok: NetworkConfig = toml::from_str(
            "enabled = true\nname = \"lab-1\"\noffer = [\"qwen\"]\ntransport = \"direct\"\n\
             providers = [\"/ip4/198.51.100.7/tcp/4529/p2p/12D3KooWHxtAdzWjDiGZ6RnCMoNt3Aw1JuDszFJYeMXFbt1RsPDy\"]\n\
             deny_accounts = [\"0x2222222222222222222222222222222222222222\"]\n",
        )
        .unwrap();
        ok.check(&[serve("qwen")], false).unwrap();
        assert_eq!(ok.listen_addrs().unwrap().len(), 2, "a provider listens on TCP and QUIC by default");
        assert!(NetworkConfig { offer: vec![], ..ok.clone() }.listen_addrs().unwrap().is_empty());
        let sessions_only =
            NetworkConfig { offer: vec![], offers: vec!["vm".into(), "internet-access".into()], ..ok.clone() };
        sessions_only.check(&[], false).unwrap();
        assert_eq!(sessions_only.listen_addrs().unwrap().len(), 2, "a provider of sessions listens too");
        assert!(ok.prove_account);
        let bad = [
            NetworkConfig { name: "Lab One".into(), ..ok.clone() },
            NetworkConfig { offer: vec!["other".into()], ..ok.clone() },
            NetworkConfig { offer: vec!["*".into(), "qwen".into()], ..ok.clone() },
            NetworkConfig { providers: vec![spec(&["/ip4/198.51.100.7/tcp/4529/p2p/x"])], ..ok.clone() },
            NetworkConfig { providers: vec![spec(&[])], ..ok.clone() },
            NetworkConfig {
                providers: vec![ProviderSpec { account: Some("0x12".into()), ..spec(&["/ip4/198.51.100.7/tcp/4529"]) }],
                ..ok.clone()
            },
            NetworkConfig { deny_accounts: vec!["0x12".into()], ..ok.clone() },
            NetworkConfig { allow_peers: vec!["nope".into()], ..ok.clone() },
            NetworkConfig { listen: Some(vec!["127.0.0.1:4529".into()]), ..ok.clone() },
            NetworkConfig { listen: Some(vec![]), ..ok.clone() },
            NetworkConfig { max_concurrent: 0, ..ok.clone() },
            NetworkConfig { offers: vec!["inference".into()], ..ok.clone() },
            NetworkConfig { offers: vec!["vms".into()], ..ok.clone() },
            NetworkConfig { offers: vec!["ipfs".into(), "ipfs".into()], ..ok.clone() },
            NetworkConfig { offer: vec![], offers: vec!["vm".into()], listen: Some(vec![]), ..ok.clone() },
        ];
        for b in bad {
            assert!(b.check(&[serve("qwen")], false).is_err(), "accepted {b:?}");
        }
        // With a registry, a model the page serves can be offered, and "*"
        // offers every model served here.
        NetworkConfig { offer: vec!["qwen3-4b-gguf".into()], ..ok.clone() }.check(&[], true).unwrap();
        let every = NetworkConfig { offer: vec!["*".into()], ..ok.clone() };
        every.check(&[], false).unwrap();
        assert_eq!(every.listen_addrs().unwrap().len(), 2);
        assert!(toml::from_str::<NetworkConfig>("surprise = 1").is_err());
        assert_eq!(NetworkConfig::default().name, ai_net::DEFAULT_NETWORK);
        assert!(!NetworkConfig::default().enabled);
    }

    /// On Tor nothing in the config may give or dial a direct address,
    /// unless allow_direct lets this computer dial one.
    #[test]
    fn the_transport_and_what_tor_refuses() {
        let onion = "/onion3/2gzyxa5ihm7nsggfxnu52rck2vv4rvmdlkiu3zzui5du4xyclen53wid:4529/p2p/12D3KooWHxtAdzWjDiGZ6RnCMoNt3Aw1JuDszFJYeMXFbt1RsPDy";
        let direct = "/ip4/198.51.100.7/tcp/4529/p2p/12D3KooWHxtAdzWjDiGZ6RnCMoNt3Aw1JuDszFJYeMXFbt1RsPDy";
        let home: NetworkConfig =
            toml::from_str(&format!("enabled = true\noffer = [\"qwen\"]\nproviders = [\"{onion}\"]\n")).unwrap();
        home.check(&[serve("qwen")], false).unwrap();
        assert_eq!(home.transport(), Transport::Tor, "tor unless the config says otherwise");
        assert!(home.listen_addrs().unwrap().is_empty(), "on Tor a provider listens on its onion service only");
        let parsed: NetworkConfig = toml::from_str("transport = \"both\"\nallow_direct = false").unwrap();
        assert_eq!(parsed.transport(), Transport::Both);
        assert!(toml::from_str::<NetworkConfig>("transport = \"onion\"").is_err());
        let refused = [
            (NetworkConfig { providers: vec![spec(&[direct])], ..home.clone() }, "gives no onion address"),
            (NetworkConfig { listen: Some(vec!["/ip4/0.0.0.0/tcp/4529".into()]), ..home.clone() }, "listen"),
            (NetworkConfig { announce: vec!["/ip4/198.51.100.7/tcp/4529".into()], ..home.clone() }, "announce"),
            (
                NetworkConfig { transport: Some(Transport::Direct), allow_direct: true, ..home.clone() },
                "allow_direct is for transport",
            ),
        ];
        for (c, why) in refused {
            let e = c.check(&[serve("qwen")], false).unwrap_err();
            assert!(e.contains(why), "{why}: {e}");
        }
        // A provider that chose direct connections too gives its onion
        // address beside them, and a computer on Tor dials the onion one.
        NetworkConfig { providers: vec![spec(&[direct, onion])], ..home.clone() }
            .check(&[serve("qwen")], false)
            .unwrap();
        // allow_direct lets a computer on Tor dial a provider with no onion
        // address.
        NetworkConfig { providers: vec![spec(&[direct])], allow_direct: true, ..home.clone() }
            .check(&[serve("qwen")], false)
            .unwrap();
        // Off, nothing about Tor is refused.
        NetworkConfig { enabled: false, providers: vec![spec(&[direct])], ..home.clone() }
            .check(&[serve("qwen")], false)
            .unwrap();
        // On both, a provider listens on TCP and QUIC beside its onion service.
        let both = NetworkConfig { transport: Some(Transport::Both), providers: vec![spec(&[direct])], ..home };
        both.check(&[serve("qwen")], false).unwrap();
        assert_eq!(both.listen_addrs().unwrap().len(), 2);
    }

    #[test]
    fn what_others_sessions_and_documents_may_do_has_safe_defaults() {
        let d: NetworkConfig = toml::from_str("enabled = true").unwrap();
        assert!(!d.dial_private_addrs, "a document's private addresses aren't dialed unless asked");
        assert_eq!(d.session_rules(), SessionRules { uids: vec![1000], checkpoint_bytes_each: 8192 << 20 });
        let set: NetworkConfig =
            toml::from_str("dial_private_addrs = true\nsession_uids = [0, 1000]\ncheckpoint_mb_each = 100\n").unwrap();
        set.check(&[], false).unwrap();
        assert!(set.dial_private_addrs);
        assert_eq!(set.session_rules(), SessionRules { uids: vec![0, 1000], checkpoint_bytes_each: 100 << 20 });
        let e = NetworkConfig { session_uids: vec![], ..set.clone() }.check(&[], false).unwrap_err();
        assert!(e.contains("session_uids lists no user"), "{e}");
        let e = NetworkConfig { checkpoint_mb_each: 0, ..set }.check(&[], false).unwrap_err();
        assert!(e.contains("checkpoint_mb_each"), "{e}");
    }

    #[tokio::test]
    async fn a_registry_model_is_offered_under_its_manifests_sha256() {
        use ai_api::registry::{IndexRef, Registry, RegistrySettings};
        use ai_types::Modality;
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let dir = std::env::temp_dir().join(format!("ai-service-offering-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let settings = RegistrySettings {
            index: IndexRef::File(root.join("pins/registry/index.json")),
            gateways: vec![],
            peers: vec![],
            territory: vec![],
        };
        let fetcher = Arc::new(ai_models::Fetcher::new(dir.join("registry"), 0).unwrap());
        let registry = Registry::new(settings, fetcher, Arc::new(tokio::sync::Semaphore::new(1))).unwrap();
        let engines = Engines::new(ai_engines::SupervisorOptions::default()).unwrap();
        let store = Arc::new(ai_store::Store::open_in_memory().unwrap());
        let state = ApiState::new(engines.clone(), store, "t".into(), ai_api::Mode::Local).unwrap();
        state.offers.set_registry(Some(Arc::new(registry)));
        // An engine that takes requests for the registry model, one for a
        // model the catalog has, and one that isn't ready.
        engines
            .add("qwen3-4b-gguf", Modality::Chat, Engine::LlamaCpp, vec![])
            .unwrap()
            .attach("http://127.0.0.1:9".into(), None);
        engines
            .add("w", Modality::SpeechToText, Engine::WhisperCpp, vec![])
            .unwrap()
            .attach("http://127.0.0.1:9".into(), None);
        let _waiting = engines.add("later", Modality::Chat, Engine::LlamaCpp, vec![]).unwrap();
        engines
            .add("chatterbox-turbo", Modality::TextToSpeech, Engine::LlamaCpp, vec![])
            .unwrap()
            .attach("http://127.0.0.1:9".into(), None);
        let catalog = Catalog::parse(&format!(
            "[[model]]\nid = \"w\"\nengine = \"whisper-cpp\"\nmodality = \"speech-to-text\"\nlicense = \"MIT\"\n\
             [[model.file]]\nname = \"w.bin\"\nrole = \"model\"\nurl = \"https://x/w.bin\"\nsha256 = \"{}\"\nbytes = 1\n",
            "b".repeat(64)
        ))
        .unwrap();
        let every = NetworkConfig { offer: vec![EVERY_MODEL.into()], ..NetworkConfig::default() };
        let (ready, of) = Offering::new(&every, &catalog, &[serve("qwen3-4b-gguf")]).ready(&engines, &state).await;
        assert_eq!(of, 4, "every model served here");
        let index: serde_json::Value =
            serde_json::from_slice(&std::fs::read(root.join("pins/registry/index.json")).unwrap()).unwrap();
        let sha = index["models"].as_array().unwrap().iter().find(|m| m["name"] == "qwen3-4b-gguf").unwrap()
            ["manifestSha256"]
            .as_str()
            .unwrap()
            .to_string();
        let q = ready.iter().find(|o| o.model.name == "qwen3-4b-gguf").expect("the registry model");
        assert_eq!(q.model.model_id, registry_model_id(&sha).unwrap());
        assert_eq!((q.model.modality.as_str(), q.model.max_context), ("chat", 8192));
        let w = ready.iter().find(|o| o.model.name == "w").expect("the catalog model");
        assert_eq!(w.model.modality, "speech-to-text");
        assert!(ready.iter().all(|o| o.model.name != "later"), "an engine that takes no requests yet");
        assert!(ready.iter().all(|o| o.model.name != "chatterbox-turbo"), "the network has no speech route");
        // Named, a model the registry lacks waits.
        let named = NetworkConfig { offer: vec!["nope".into(), "w".into()], ..NetworkConfig::default() };
        engines
            .add("nope", Modality::Chat, Engine::LlamaCpp, vec![])
            .unwrap()
            .attach("http://127.0.0.1:9".into(), None);
        let (ready, of) = Offering::new(&named, &catalog, &[]).ready(&engines, &state).await;
        assert_eq!((ready.len(), of), (1, 2));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_registry_model_whose_license_excludes_the_territory_is_not_offered() {
        use ai_types::Modality;
        // hunyuanocr's license excludes EU, GB and KR from serving and
        // pinning; qwen3-4b-gguf's excludes nothing.
        let offered = |territory: &'static [&'static str], tag: &'static str| async move {
            let dir = std::env::temp_dir().join(format!("ai-service-territory-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let engines = Engines::new(ai_engines::SupervisorOptions::default()).unwrap();
            let store = Arc::new(ai_store::Store::open_in_memory().unwrap());
            let state = ApiState::new(engines.clone(), store, "t".into(), ai_api::Mode::Local).unwrap();
            crate::offers::tests::pinned_registry_in(&dir, &state.offers, territory).await;
            for name in ["hunyuanocr", "qwen3-4b-gguf"] {
                engines
                    .add(name, Modality::Chat, Engine::LlamaCpp, vec![])
                    .unwrap()
                    .attach("http://127.0.0.1:9".into(), None);
            }
            let every = NetworkConfig { offer: vec![EVERY_MODEL.into()], ..NetworkConfig::default() };
            let offering = Offering::new(&every, &Catalog { models: Vec::new() }, &[]);
            let (ready, of) = offering.ready(&engines, &state).await;
            // A second refresh says nothing new, and offers the same.
            let (again, _) = offering.ready(&engines, &state).await;
            assert_eq!(again.len(), ready.len());
            let said = offering.said.lock().unwrap().get("hunyuanocr").cloned();
            let _ = std::fs::remove_dir_all(&dir);
            let mut names: Vec<String> = ready.into_iter().map(|o| o.model.name).collect();
            names.sort();
            (names, of, said)
        };
        let (names, of, said) = offered(&["DE"], "de").await;
        assert_eq!((names, of), (vec!["qwen3-4b-gguf".to_string()], 2), "in the EU it is kept off the network");
        let said = said.unwrap();
        assert!(said.contains("hunyuanocr is not offered") && said.contains("DE (in the EU)"), "{said}");
        let (names, _, said) = offered(&[], "none").await;
        assert_eq!(names, ["hunyuanocr", "qwen3-4b-gguf"], "with no territory stated it is offered");
        assert!(said.unwrap().contains("the config states no territory"), "with a warning");
        let (names, _, said) = offered(&["US"], "us").await;
        assert_eq!(names, ["hunyuanocr", "qwen3-4b-gguf"], "the license leaves the US alone");
        assert_eq!(said, None);
    }

    #[test]
    fn upstream_hosts() {
        assert_eq!(host_of("https://api.openai.com/v1"), "api.openai.com");
        assert_eq!(host_of("http://127.0.0.1:8080"), "127.0.0.1:8080");
    }
}
