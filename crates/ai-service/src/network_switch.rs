//! The network as the page starts, stops and changes it: `[network]` in the
//! config gives the name, the providers to use, the addresses and the
//! limits, and the page's choice in `network.json`, when there is one, says
//! whether this computer uses the network and whether it serves on it.
//!
//! Using the network turns `[network]` on with nothing offered: this
//! computer dials out and listens on nothing. Serving offers every model
//! served here, unless `offer` names some, and each offer beside inference
//! while it runs here, unless `offers` names some. A change stops the
//! network and starts it again, so connections and requests under way end.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ai_api::setup::{self, NetworkChoice, NetworkChoiceView, NetworkSwitch};
use ai_api::{offers::SwitchFuture, ApiState};
use ai_engines::Engines;
use ai_models::Catalog;
use ai_net::services::SERVICE_OFFERS;
use tokio::sync::Mutex as AsyncMutex;

use crate::config::Serve;
use crate::network::{NetworkConfig, NetworkRuntime, EVERY_MODEL};

/// What `NetworkRuntime::start` needs beside the config.
struct Parts {
    data: PathBuf,
    engines: Engines,
    catalog: Catalog,
    serve: Vec<Serve>,
    registry: bool,
    state: Arc<ApiState>,
}

pub struct Switch {
    base: NetworkConfig,
    parts: Parts,
    running: AsyncMutex<Option<NetworkRuntime>>,
    /// The choice in force, and whether the page made it.
    choice: Mutex<(NetworkChoice, bool)>,
    /// Why the network last failed to start, until it starts again.
    failed: Mutex<Option<String>>,
}

/// After a stop, the old host's sockets can take a moment to close, so a
/// start that can't listen is tried again this often, this many times.
const RELISTEN_WAIT: Duration = Duration::from_millis(300);
const RELISTEN_TRIES: u32 = 20;

/// The choice the config makes when the page has made none.
fn from_config(base: &NetworkConfig) -> NetworkChoice {
    let serves = !base.offer.is_empty() || !base.offers.is_empty();
    NetworkChoice { use_network: base.enabled, serve: base.enabled && serves }
}

/// `[network]` as `choice` runs it.
fn effective(base: &NetworkConfig, choice: NetworkChoice) -> NetworkConfig {
    let choice = choice.normalized();
    let mut cfg = base.clone();
    cfg.enabled = choice.use_network;
    if choice.serve {
        if cfg.offer.is_empty() {
            cfg.offer = vec![EVERY_MODEL.to_string()];
        }
        if cfg.offers.is_empty() {
            cfg.offers = SERVICE_OFFERS.iter().map(|o| o.to_string()).collect();
        }
    } else {
        cfg.offer.clear();
        cfg.offers.clear();
    }
    cfg
}

impl Switch {
    /// Starts the network as network.json, else the config, says, and
    /// gives the page the switch.
    pub async fn start(
        base: &NetworkConfig,
        data: PathBuf,
        engines: Engines,
        catalog: &Catalog,
        serve: &[Serve],
        registry: bool,
        state: Arc<ApiState>,
    ) -> Result<Arc<Switch>, String> {
        let page = setup::load_network(&data).unwrap_or_else(|e| {
            log::error!("{e}; the config's [network] decides until the page chooses again");
            None
        });
        let choice = page.unwrap_or_else(|| from_config(base));
        let parts = Parts { data, engines, catalog: catalog.clone(), serve: serve.to_vec(), registry, state };
        let cfg = effective(base, choice);
        cfg.check(&parts.serve, parts.registry)?;
        let running = parts.start(&cfg).await?;
        if page.is_some() {
            log::info!("the network: {}, as the owner chose; kept in {}", words(choice), setup::NETWORK_FILE);
        }
        let switch = Arc::new(Switch {
            base: base.clone(),
            parts,
            running: AsyncMutex::new(running),
            choice: Mutex::new((choice, page.is_some())),
            failed: Mutex::new(None),
        });
        switch.parts.state.set_network_switch(Some(switch.clone()));
        Ok(switch)
    }

    /// Takes the switch from the page and stops the network.
    pub async fn stop(&self) {
        self.parts.state.set_network_switch(None);
        if let Some(n) = self.running.lock().await.take() {
            n.stop().await;
        }
    }

    fn current(&self) -> (NetworkChoice, bool) {
        *self.choice.lock().unwrap_or_else(|e| e.into_inner())
    }

    async fn change(&self, choice: NetworkChoice) -> Result<(), String> {
        let choice = choice.normalized();
        let mut running = self.running.lock().await;
        let (before, from_page) = self.current();
        let cfg = effective(&self.base, choice);
        cfg.check(&self.parts.serve, self.parts.registry)?;
        setup::save_network(&self.parts.data, choice)?;
        // The new host binds the same ports, so the old one stops first.
        if let Some(n) = running.take() {
            n.stop().await;
        }
        match self.parts.start_again(&cfg).await {
            Ok(n) => {
                *running = n;
                *self.failed.lock().unwrap_or_else(|e| e.into_inner()) = None;
                *self.choice.lock().unwrap_or_else(|e| e.into_inner()) = (choice, true);
                log::info!("the network: {}, as the owner chose; kept in {}", words(choice), setup::NETWORK_FILE);
                Ok(())
            }
            Err(e) => {
                // Back as it was: the old choice's file, and its network.
                let restored = if from_page {
                    setup::save_network(&self.parts.data, before)
                } else {
                    std::fs::remove_file(self.parts.data.join(setup::NETWORK_FILE)).map_err(|e| e.to_string())
                };
                if let Err(r) = restored {
                    log::warn!("the network: cannot put the earlier choice back in {}: {r}", setup::NETWORK_FILE);
                }
                let why = match self.parts.start_again(&effective(&self.base, before)).await {
                    Ok(n) => {
                        *running = n;
                        format!("the network didn't start: {e}; it stays as it was")
                    }
                    Err(again) => {
                        log::error!("the network: it didn't start again as it was: {again}");
                        let held = if e.contains("cannot listen on") {
                            "; the network's last run still holds that address"
                        } else {
                            ""
                        };
                        format!("the network didn't start: {e}{held}; it is off until 6529 AI starts again")
                    }
                };
                *self.failed.lock().unwrap_or_else(|e| e.into_inner()) = Some(why.clone());
                Err(why)
            }
        }
    }
}

impl Parts {
    async fn start(&self, cfg: &NetworkConfig) -> Result<Option<NetworkRuntime>, String> {
        NetworkRuntime::start(cfg, &self.data, self.engines.clone(), &self.catalog, &self.serve, self.state.clone())
            .await
    }

    /// A start right after a stop: an address still held by the old host
    /// is tried again until it is free.
    async fn start_again(&self, cfg: &NetworkConfig) -> Result<Option<NetworkRuntime>, String> {
        let mut tries = 1;
        loop {
            match self.start(cfg).await {
                Err(e) if e.contains("cannot listen on") && tries < RELISTEN_TRIES => {
                    tries += 1;
                    tokio::time::sleep(RELISTEN_WAIT).await;
                }
                other => return other,
            }
        }
    }
}

/// The choice in a few words, for the log.
fn words(choice: NetworkChoice) -> &'static str {
    match (choice.use_network, choice.serve) {
        (_, true) => "using it and serving on it",
        (true, false) => "using it, serving nothing",
        _ => "off",
    }
}

impl NetworkSwitch for Switch {
    fn choice(&self) -> NetworkChoiceView {
        let (choice, from_page) = self.current();
        NetworkChoiceView {
            use_network: choice.use_network,
            serve: choice.serve,
            from_page,
            name: self.base.name.clone(),
            providers: self.base.providers.len(),
            transport: self.base.transport().to_string(),
            failed: self.failed.lock().unwrap_or_else(|e| e.into_inner()).clone(),
        }
    }

    fn set(&self, choice: NetworkChoice) -> SwitchFuture<'_> {
        Box::pin(self.change(choice))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_choice_turns_the_config_on_and_off_and_chooses_what_it_offers() {
        let base = NetworkConfig {
            providers: vec![crate::network::ProviderSpec {
                contact: vec!["/ip4/198.51.100.7/tcp/4529".into()],
                account: None,
            }],
            transport: Some(ai_net::Transport::Direct),
            ..NetworkConfig::default()
        };
        assert_eq!(from_config(&base), NetworkChoice { use_network: false, serve: false });
        let off = effective(&base, NetworkChoice::default());
        assert!(!off.enabled);
        let using = effective(&base, NetworkChoice { use_network: true, serve: false });
        assert!(using.enabled && using.offer.is_empty() && using.offers.is_empty());
        assert_eq!(using.providers, base.providers, "the config's providers stay");
        let serving = effective(&base, NetworkChoice { use_network: false, serve: true });
        assert!(serving.enabled, "serving uses the network");
        assert_eq!(serving.offer, [EVERY_MODEL]);
        assert_eq!(serving.offers, ["vm", "hosting", "ipfs", "internet-access"]);
        serving.check(&[], false).unwrap();
        // What the config names stays, and using alone offers nothing.
        let named = NetworkConfig { enabled: true, offer: vec!["qwen".into()], offers: vec!["ipfs".into()], ..base };
        assert_eq!(from_config(&named), NetworkChoice { use_network: true, serve: true });
        let kept = effective(&named, NetworkChoice { use_network: true, serve: true });
        assert_eq!((kept.offer, kept.offers), (vec!["qwen".to_string()], vec!["ipfs".to_string()]));
        let using = effective(&named, NetworkChoice { use_network: true, serve: false });
        assert!(using.offer.is_empty() && using.offers.is_empty());
    }

    #[tokio::test]
    async fn the_page_turns_the_network_on_and_off_and_the_choice_outlasts_a_restart() {
        let data = std::env::temp_dir().join(format!("ai-service-network-switch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        std::fs::create_dir_all(&data).unwrap();
        let engines = Engines::new(ai_engines::SupervisorOptions::default()).unwrap();
        let store = Arc::new(ai_store::Store::open_in_memory().unwrap());
        let state = ApiState::new(engines.clone(), store, "t".into(), ai_api::Mode::Local).unwrap();
        let catalog = Catalog { models: Vec::new() };
        let base = NetworkConfig { name: "6529-ai-switch-test".into(), ..NetworkConfig::default() };
        let start = || Switch::start(&base, data.clone(), engines.clone(), &catalog, &[], false, state.clone());

        let s = start().await.unwrap();
        assert!(state.network().is_none(), "off, as the config says");
        assert!(!s.choice().from_page && !s.choice().use_network);
        assert!(state.network_switch().is_some());
        s.set(NetworkChoice { use_network: true, serve: false }).await.unwrap();
        assert!(state.network().is_some(), "on, from the page");
        let v = s.choice();
        assert!(v.use_network && !v.serve && v.from_page);
        assert_eq!(v.name, "6529-ai-switch-test");
        s.stop().await;
        assert!(state.network().is_none() && state.network_switch().is_none());

        // The choice outlasts a restart, over the config.
        let again = start().await.unwrap();
        assert!(state.network().is_some(), "network.json wins over the config");
        again.set(NetworkChoice::default()).await.unwrap();
        assert!(state.network().is_none());
        again.stop().await;
        let _ = std::fs::remove_dir_all(&data);
    }

    #[tokio::test]
    async fn a_change_listens_again_on_the_addresses_the_old_host_held() {
        let data = std::env::temp_dir().join(format!("ai-service-network-relisten-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        std::fs::create_dir_all(&data).unwrap();
        let engines = Engines::new(ai_engines::SupervisorOptions::default()).unwrap();
        let store = Arc::new(ai_store::Store::open_in_memory().unwrap());
        let state = ApiState::new(engines.clone(), store, "t".into(), ai_api::Mode::Local).unwrap();
        // A port of its own, so tests that run at once don't collide.
        let port = 46000 + (std::process::id() % 2000) as u16;
        // A peer on QUIC, connected when the host stops.
        let peer = ai_net::Net::start(ai_net::NetConfig {
            network: ai_net::NetworkId::new("6529-ai-relisten-test").unwrap(),
            listen: vec!["/ip4/127.0.0.1/udp/0/quic-v1".parse().unwrap()],
            announce: vec![],
            providers: vec![],
            peer_key: ai_net::Keypair::generate_ed25519(),
            policy: ai_net::Policy::default(),
            prove_account: true,
            timing: ai_net::Timing::default(),
            software: "6529-ai/test".into(),
            data_dir: None,
            dialing: ai_net::Dialing::DIRECT,
            onion_service: false,
            dial_private_addrs: true,
        })
        .await
        .unwrap();
        let mut at = String::new();
        for _ in 0..50 {
            if let Some(a) = peer.status().listening.into_iter().find(|a| a.contains("/quic-v1")) {
                at = a;
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(!at.is_empty(), "the peer listens");
        let base = NetworkConfig {
            name: "6529-ai-relisten-test".into(),
            listen: Some(vec![format!("/ip4/127.0.0.1/tcp/{port}"), format!("/ip4/127.0.0.1/udp/{port}/quic-v1")]),
            providers: vec![crate::network::ProviderSpec { contact: vec![at.clone()], account: None }],
            transport: Some(ai_net::Transport::Direct),
            ..NetworkConfig::default()
        };
        let s = Switch::start(&base, data.clone(), engines, &Catalog { models: Vec::new() }, &[], false, state.clone())
            .await
            .unwrap();
        s.set(NetworkChoice { use_network: true, serve: false }).await.unwrap();
        for _ in 0..100 {
            if !state.network().unwrap().status().peers.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(!state.network().unwrap().status().peers.is_empty(), "connected to the peer");
        // Each change stops the host and starts one on the same addresses.
        s.set(NetworkChoice { use_network: true, serve: true }).await.unwrap();
        s.set(NetworkChoice { use_network: true, serve: false }).await.unwrap();
        let v = s.choice();
        assert!(v.use_network && !v.serve && v.failed.is_none(), "{v:?}");
        let listening = state.network().unwrap().status().listening;
        assert!(listening.iter().any(|a| a.contains(&format!("/udp/{port}/"))), "{listening:?}");
        s.stop().await;
        peer.stop().await;
        let _ = std::fs::remove_dir_all(&data);
    }
}
