//! The network as the page starts, stops and changes it: `[network]` in the
//! config gives the name, the providers to use, the addresses and the
//! limits, and the page's file, `network.json`, when there is one, says
//! whether this computer uses the network and whether it serves on it, and
//! may change the transport, the models it offers and whom it serves.
//!
//! Using the network turns `[network]` on with nothing offered: this
//! computer dials out and listens on nothing. Serving offers every model
//! served here, unless the page or `offer` names some, and each offer beside
//! inference while it runs here, unless `offers` names some. A change of
//! those stops the network and starts it again, so connections and requests
//! under way end.
//!
//! The providers list comes from sources ([`ai_net::sources`]): the
//! config's `providers`, the ones the page added, and any other source the
//! service starts with, such as the chain's provider records. The page adds
//! and removes providers with no restart, and the file keeps the providers
//! it added and the keys of those it removed from other sources.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ai_api::setup::{
    self, NetworkChoice, NetworkChoiceView, NetworkFile, NetworkSettings, NetworkSwitch, ProviderBody, SourcedProvider,
    Whom, MAX_PAGE_PROVIDERS,
};
use ai_api::{offers::SwitchFuture, ApiState};
use ai_engines::Engines;
use ai_models::Catalog;
use ai_net::services::SERVICE_OFFERS;
use ai_net::sources::{entry_key, ListSource, ProviderSource, Providers, Source};
use ai_net::{Dialing, ProviderEntry, Transport};
use tokio::sync::Mutex as AsyncMutex;

use crate::config::Serve;
use crate::network::{NetworkConfig, NetworkRuntime, ProviderSpec, EVERY_MODEL};

/// What `NetworkRuntime::start` needs beside the config.
struct Parts {
    data: PathBuf,
    engines: Engines,
    catalog: Catalog,
    serve: Vec<Serve>,
    registry: bool,
    state: Arc<ApiState>,
    providers: Arc<Providers>,
}

pub struct Switch {
    base: NetworkConfig,
    parts: Parts,
    running: AsyncMutex<Option<NetworkRuntime>>,
    /// What the page set, and whether the page set it: else the config
    /// decides, and `file` is what the config makes of it.
    file: Mutex<(NetworkFile, bool)>,
    /// The providers the page added.
    page: Arc<ListSource>,
    /// Why the network last failed to start, until it starts again.
    failed: Mutex<Option<String>>,
}

/// After a stop, the old host's sockets can take a moment to close, so a
/// start that can't listen is tried again this often, this many times.
const RELISTEN_WAIT: Duration = Duration::from_millis(300);
const RELISTEN_TRIES: u32 = 20;

/// The file the config makes when the page has made none.
fn from_config(base: &NetworkConfig) -> NetworkFile {
    let serves = !base.offer.is_empty() || !base.offers.is_empty();
    NetworkFile { use_network: base.enabled, serve: base.enabled && serves, ..NetworkFile::default() }
}

/// Undo only the failed change. A provider edit can finish while the
/// network starts, even when this was the first change on the page.
fn restore(
    data: &Path,
    file: &Mutex<(NetworkFile, bool)>,
    before: &NetworkFile,
    from_page: bool,
) -> Result<(), String> {
    let mut held = file.lock().unwrap_or_else(|e| e.into_inner());
    let restored =
        NetworkFile { providers: held.0.providers.clone(), removed: held.0.removed.clone(), ..before.clone() };
    let keep = from_page || !restored.providers.is_empty() || !restored.removed.is_empty();
    let saved = if keep {
        setup::save_network(data, &restored)
    } else {
        match std::fs::remove_file(data.join(setup::NETWORK_FILE)) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    };
    // A later provider edit must never save the failed choice, even if
    // the earlier settings could not be written back this time.
    *held = (restored, keep);
    saved
}

fn transport_of(name: &str) -> Result<Transport, String> {
    serde_json::from_value(serde_json::Value::String(name.to_string()))
        .map_err(|_| format!("{name:?} is not a transport; the transports are tor, direct and both"))
}

/// `[network]` as the page's file runs it.
fn effective(base: &NetworkConfig, file: &NetworkFile) -> Result<NetworkConfig, String> {
    let choice = file.choice();
    let mut cfg = base.clone();
    cfg.enabled = choice.use_network;
    if let Some(t) = &file.transport {
        cfg.transport = Some(transport_of(t)?);
    }
    if let Some(w) = &file.whom {
        cfg.require_account = w.require_account || !w.allow_accounts.is_empty();
        cfg.allow_accounts = w.allow_accounts.clone();
    }
    if choice.serve {
        match &file.offer {
            Some(names) => cfg.offer = names.clone(),
            None if cfg.offer.is_empty() => cfg.offer = vec![EVERY_MODEL.to_string()],
            None => {}
        }
        if cfg.offers.is_empty() {
            cfg.offers = SERVICE_OFFERS.iter().map(|o| o.to_string()).collect();
        }
    } else {
        cfg.offer.clear();
        cfg.offers.clear();
    }
    Ok(cfg)
}

/// A provider the page adds, as ai-net takes it.
fn page_entry(p: &ProviderBody) -> Result<ProviderEntry, String> {
    ProviderSpec { contact: p.contact.iter().map(|a| a.trim().to_string()).collect(), account: p.account.clone() }
        .entry()
}

/// Why `entry` can't be dialed on `cfg`'s transport, if it can't.
fn unreachable(cfg: &NetworkConfig, entry: &ProviderEntry) -> Option<String> {
    let dialing = Dialing { transport: cfg.transport(), allow_direct: cfg.allow_direct };
    if !dialing.dial_addrs(&entry.contact).is_empty() {
        return None;
    }
    Some(match dialing.transport {
        Transport::Direct => {
            "this computer connects directly, and the contact gives only an onion address: give the provider's direct address, or set the transport to Tor".into()
        }
        _ => "this computer connects through Tor, and the contact gives no onion address: give the provider's onion address, or set the transport to direct".into(),
    })
}

impl Switch {
    /// Starts the network as network.json, else the config, says, and
    /// gives the page the switch. `sources` are the providers' sources
    /// beside the config's and the page's, such as the chain's records.
    #[allow(clippy::too_many_arguments)]
    pub async fn start(
        base: &NetworkConfig,
        data: PathBuf,
        engines: Engines,
        catalog: &Catalog,
        serve: &[Serve],
        registry: bool,
        state: Arc<ApiState>,
        sources: Vec<Arc<dyn ProviderSource>>,
    ) -> Result<Arc<Switch>, String> {
        let loaded = setup::load_network(&data).unwrap_or_else(|e| {
            log::error!("{e}; the config's [network] decides until the page chooses again");
            None
        });
        let from_page = loaded.is_some();
        let file = loaded.unwrap_or_else(|| from_config(base));
        let mut page_entries = Vec::new();
        for p in &file.providers {
            match page_entry(p) {
                Ok(e) => page_entries.push(e),
                Err(e) => log::error!("{}: a provider the page added is left out: {e}", setup::NETWORK_FILE),
            }
        }
        let config = ListSource::new(Source::Config, base.provider_entries()?);
        let page = ListSource::new(Source::Page, page_entries);
        let mut all: Vec<Arc<dyn ProviderSource>> = vec![config, page.clone()];
        all.extend(sources);
        let providers = Providers::new(all, file.removed.iter().cloned().collect());
        let parts =
            Parts { data, engines, catalog: catalog.clone(), serve: serve.to_vec(), registry, state, providers };
        let (running, failed) = match parts.checked(base, &file) {
            Ok(cfg) => match parts.start(&cfg).await {
                Ok(r) => (r, None),
                Err(e) if from_page => (None, Some(e)),
                Err(e) => return Err(e),
            },
            Err(e) if from_page => (None, Some(e)),
            Err(e) => return Err(e),
        };
        // What the page set doesn't start: the network stays off until the
        // page chooses again, so it never runs less private, or serving
        // more requesters, than the owner chose. The page says why.
        let failed = failed.map(|e| {
            log::error!(
                "the network: what the page set in {} doesn't start: {e}; it stays off until the page chooses again",
                setup::NETWORK_FILE
            );
            format!("the network didn't start as the page set it: {e}; it stays off until you choose again")
        });
        if failed.is_none() && from_page {
            log::info!("the network: {}, as the owner chose; kept in {}", words(file.choice()), setup::NETWORK_FILE);
        }
        let switch = Arc::new(Switch {
            base: base.clone(),
            parts,
            running: AsyncMutex::new(running),
            file: Mutex::new((file, from_page)),
            page,
            failed: Mutex::new(failed),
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

    fn current(&self) -> (NetworkFile, bool) {
        self.file.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Keeps the page's change. Nothing changes when the save fails.
    fn update(&self, f: impl FnOnce(&mut NetworkFile)) -> Result<(), String> {
        let mut held = self.file.lock().unwrap_or_else(|e| e.into_inner());
        let mut file = held.0.clone();
        f(&mut file);
        setup::save_network(&self.parts.data, &file)?;
        *held = (file, true);
        Ok(())
    }

    /// Changes the page's providers as `f` does, under the file's lock: `f`
    /// checks the change against the file as it is and makes it, then the
    /// file is kept and the page's list and the removed keys are set from
    /// it, before another change can start. Nothing changes when `f` or the
    /// save fails.
    fn edit_providers(&self, f: impl FnOnce(&mut NetworkFile) -> Result<(), String>) -> Result<(), String> {
        let mut held = self.file.lock().unwrap_or_else(|e| e.into_inner());
        let mut file = held.0.clone();
        f(&mut file)?;
        setup::save_network(&self.parts.data, &file)?;
        self.page.set(file.providers.iter().filter_map(|p| page_entry(p).ok()).collect());
        self.parts.providers.set_removed(file.removed.iter().cloned().collect());
        *held = (file, true);
        drop(held);
        self.apply_now();
        Ok(())
    }

    /// Whether any source's entry on the list has `key`.
    fn listed(&self, key: &str) -> bool {
        self.parts.providers.current().entries.iter().any(|(e, _)| entry_key(e) == key)
    }

    /// Runs `change` on the file, keeps it, and starts the network as it
    /// says. When the network can't start so, the fields `change` touched go
    /// back as they were, and so does the network.
    async fn change(&self, change: impl Fn(&mut NetworkFile)) -> Result<(), String> {
        let mut running = self.running.lock().await;
        let (before, from_page) = self.current();
        let mut next = before.clone();
        change(&mut next);
        let cfg = self.parts.checked(&self.base, &next)?;
        if let Some(why) = self.unreachable_page_providers(&cfg) {
            return Err(why);
        }
        self.update(|f| change(f))?;
        // The new host binds the same ports, so the old one stops first.
        if let Some(n) = running.take() {
            n.stop().await;
        }
        match self.parts.start_again(&cfg).await {
            Ok(n) => {
                *running = n;
                *self.failed.lock().unwrap_or_else(|e| e.into_inner()) = None;
                log::info!(
                    "the network: {}, as the owner chose; kept in {}",
                    words(next.choice()),
                    setup::NETWORK_FILE
                );
                Ok(())
            }
            Err(e) => {
                // Back as it was: the old choice and settings, and its
                // network. A provider added meanwhile stays.
                let restored = restore(&self.parts.data, &self.file, &before, from_page);
                if let Err(r) = &restored {
                    log::warn!("the network: cannot put the earlier choice back in {}: {r}", setup::NETWORK_FILE);
                }
                let back = effective(&self.base, &before)?;
                let mut why = match self.parts.start_again(&back).await {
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
                if restored.is_err() {
                    why.push_str(
                        ". Could not restore network.json. Save your network settings again before restarting.",
                    );
                }
                *self.failed.lock().unwrap_or_else(|e| e.into_inner()) = Some(why.clone());
                Err(why)
            }
        }
    }

    /// Why a provider the page added can't be dialed on `cfg`'s transport.
    fn unreachable_page_providers(&self, cfg: &NetworkConfig) -> Option<String> {
        if !cfg.enabled {
            return None;
        }
        self.page.get().iter().find_map(|e| {
            unreachable(cfg, e).map(|why| {
                format!("the provider {} that the page added can't be reached: {why}; remove it first", entry_key(e))
            })
        })
    }

    /// Puts the sources' list in the running host's place at once, so the
    /// answer to the page's change shows it. The task that follows the
    /// sources does the same a moment later.
    fn apply_now(&self) {
        if let Some(net) = self.parts.state.network() {
            let c = self.parts.providers.current();
            if let Err(e) = net.set_providers(c.entries, c.sources) {
                log::warn!("the network: the providers list didn't change: {e}");
            }
        }
    }

    /// The providers list, and the providers the page removed, from every
    /// source, as the page lists them.
    fn sourced(&self) -> (Vec<SourcedProvider>, Vec<SourcedProvider>) {
        let view = |(e, source): (ProviderEntry, Source)| SourcedProvider {
            key: entry_key(&e),
            source,
            contact: e.contact.iter().map(ToString::to_string).collect(),
            account: e.account.map(|a| a.to_string()),
        };
        let c = self.parts.providers.current();
        (c.entries.into_iter().map(view).collect(), c.removed.into_iter().map(view).collect())
    }
}

impl Parts {
    /// `[network]` as `file` runs it, checked.
    fn checked(&self, base: &NetworkConfig, file: &NetworkFile) -> Result<NetworkConfig, String> {
        let cfg = effective(base, file)?;
        cfg.check(&self.serve, self.registry)?;
        Ok(cfg)
    }

    async fn start(&self, cfg: &NetworkConfig) -> Result<Option<NetworkRuntime>, String> {
        NetworkRuntime::start(
            cfg,
            &self.data,
            self.engines.clone(),
            &self.catalog,
            &self.serve,
            self.state.clone(),
            self.providers.clone(),
        )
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
        let (file, from_page) = self.current();
        let choice = file.choice();
        // The config's values, with what the page set over them.
        let cfg = effective(&self.base, &file.with_choice(NetworkChoice { use_network: true, serve: true }))
            .unwrap_or_else(|_| self.base.clone());
        let mut models: Vec<String> = self.parts.engines.handles().into_iter().map(|h| h.model_id).collect();
        models.sort();
        models.dedup();
        let offer = (!cfg.offer.iter().any(|m| m == EVERY_MODEL)).then(|| cfg.offer.clone());
        let (list, removed) = self.sourced();
        NetworkChoiceView {
            use_network: choice.use_network,
            serve: choice.serve,
            from_page,
            name: self.base.name.clone(),
            providers: self.base.providers.len(),
            added: self.page.get().len(),
            transport: cfg.transport().to_string(),
            transport_from_page: file.transport.is_some(),
            allow_direct: cfg.allow_direct,
            offer,
            offer_from_page: file.offer.is_some(),
            models,
            whom: Whom {
                require_account: cfg.require_account || !cfg.allow_accounts.is_empty(),
                allow_accounts: cfg.allow_accounts.clone(),
            },
            whom_from_page: file.whom.is_some(),
            list,
            removed,
            failed: self.failed.lock().unwrap_or_else(|e| e.into_inner()).clone(),
        }
    }

    fn set(&self, choice: NetworkChoice) -> SwitchFuture<'_> {
        Box::pin(self.change(move |f| {
            let c = choice.normalized();
            f.use_network = c.use_network;
            f.serve = c.serve;
        }))
    }

    fn settings(&self, s: NetworkSettings) -> SwitchFuture<'_> {
        Box::pin(async move {
            if let Some(t) = &s.transport {
                transport_of(t)?;
            }
            if let Some(o) = &s.offer {
                if o.iter().any(|m| m == EVERY_MODEL) && o.len() > 1 {
                    return Err("\"*\" offers every model served here; list no other model with it".into());
                }
            }
            let whom = s.whom.map(|w| {
                let mut accounts: Vec<String> =
                    w.allow_accounts.iter().map(|a| a.trim().to_ascii_lowercase()).collect();
                accounts.sort();
                accounts.dedup();
                Whom { require_account: w.require_account || !accounts.is_empty(), allow_accounts: accounts }
            });
            self.change(|f| {
                if let Some(t) = &s.transport {
                    f.transport = Some(t.clone());
                }
                if let Some(o) = &s.offer {
                    f.offer = Some(o.clone());
                }
                if let Some(w) = &whom {
                    f.whom = Some(w.clone());
                }
            })
            .await
        })
    }

    fn add_provider(&self, p: ProviderBody) -> Result<(), String> {
        let entry = page_entry(&p)?;
        let key = entry_key(&entry);
        let body =
            ProviderBody { contact: entry.contact.iter().map(ToString::to_string).collect(), account: p.account };
        let mut back = false;
        self.edit_providers(|file| {
            if file.removed.contains(&key) {
                // One from the config or the chain, put back.
                file.removed.retain(|k| k != &key);
                back = true;
                return Ok(());
            }
            if self.listed(&key) {
                return Err(format!("{key} is on the providers list already"));
            }
            let cfg = effective(&self.base, &file.with_choice(NetworkChoice { use_network: true, serve: file.serve }))?;
            if let Some(why) = unreachable(&cfg, &entry) {
                return Err(why);
            }
            if file.providers.len() >= MAX_PAGE_PROVIDERS {
                return Err(format!("the page adds at most {MAX_PAGE_PROVIDERS} providers; remove one first"));
            }
            file.providers.push(body);
            Ok(())
        })?;
        if back {
            log::info!("the network: provider {key} is used again, as the owner chose");
        } else {
            log::info!("the network: provider {key} is added, as the owner chose; kept in {}", setup::NETWORK_FILE);
        }
        Ok(())
    }

    fn remove_provider(&self, key: &str) -> Result<(), String> {
        self.edit_providers(|file| {
            let before = file.providers.len();
            // An entry that doesn't parse stays: the list leaves it out.
            file.providers.retain(|p| page_entry(p).map(|e| entry_key(&e) != key).unwrap_or(true));
            let from_page = file.providers.len() < before;
            // Another source that gives it too, such as the config, is left
            // out on this computer, so removing it stops its use.
            let elsewhere = self.parts.providers.given_by(key).into_iter().any(|s| s != Source::Page);
            if !from_page && !elsewhere {
                return Err(format!("no provider on the list has the key {key}"));
            }
            if elsewhere && !file.removed.iter().any(|k| k == key) {
                file.removed.push(key.to_string());
            }
            Ok(())
        })?;
        log::info!("the network: provider {key} is removed, as the owner chose; kept in {}", setup::NETWORK_FILE);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(use_network: bool, serve: bool) -> NetworkFile {
        NetworkFile { use_network, serve, ..NetworkFile::default() }
    }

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
        assert_eq!(from_config(&base), file(false, false));
        let off = effective(&base, &file(false, false)).unwrap();
        assert!(!off.enabled);
        let using = effective(&base, &file(true, false)).unwrap();
        assert!(using.enabled && using.offer.is_empty() && using.offers.is_empty());
        assert_eq!(using.providers, base.providers, "the config's providers stay");
        let serving = effective(&base, &file(false, true)).unwrap();
        assert!(serving.enabled, "serving uses the network");
        assert_eq!(serving.offer, [EVERY_MODEL]);
        assert_eq!(serving.offers, ["vm", "hosting", "ipfs", "internet-access"]);
        serving.check(&[], false).unwrap();
        // What the config names stays, and using alone offers nothing.
        let named = NetworkConfig { enabled: true, offer: vec!["qwen".into()], offers: vec!["ipfs".into()], ..base };
        assert_eq!(from_config(&named), file(true, true));
        let kept = effective(&named, &file(true, true)).unwrap();
        assert_eq!((kept.offer, kept.offers), (vec!["qwen".to_string()], vec!["ipfs".to_string()]));
        let using = effective(&named, &file(true, false)).unwrap();
        assert!(using.offer.is_empty() && using.offers.is_empty());
    }

    /// What the page set wins over the config: the transport, the models
    /// offered while serving, and whom it serves; an allowlist means only
    /// accounts that prove themselves.
    #[test]
    fn the_pages_settings_win_over_the_config() {
        let base = NetworkConfig { offer: vec!["qwen".into()], require_account: true, ..NetworkConfig::default() };
        let set = NetworkFile {
            use_network: true,
            serve: true,
            transport: Some("direct".into()),
            offer: Some(vec!["gemma".into(), "llama".into()]),
            whom: Some(Whom { require_account: false, allow_accounts: vec![] }),
            ..NetworkFile::default()
        };
        let cfg = effective(&base, &set).unwrap();
        assert_eq!(cfg.transport(), Transport::Direct);
        assert_eq!(cfg.offer, ["gemma", "llama"]);
        assert!(!cfg.require_account, "the page serves anyone its lists allow");
        let listed = NetworkFile {
            whom: Some(Whom {
                require_account: false,
                allow_accounts: vec!["0x00000000000000000000000000000000000000aa".into()],
            }),
            ..set.clone()
        };
        let cfg = effective(&base, &listed).unwrap();
        assert!(cfg.require_account && cfg.allow_accounts.len() == 1);
        // Using without serving offers nothing, whatever the page set.
        let using = effective(&base, &NetworkFile { serve: false, ..set.clone() }).unwrap();
        assert!(using.offer.is_empty());
        let e = effective(&base, &NetworkFile { transport: Some("carrier pigeon".into()), ..set }).unwrap_err();
        assert!(e.contains("is not a transport"), "{e}");
    }

    #[test]
    fn a_provider_that_the_transport_cant_reach_is_named() {
        let onion = "/onion3/2gzyxa5ihm7nsggfxnu52rck2vv4rvmdlkiu3zzui5du4xyclen53wid:4529";
        let direct = "/ip4/198.51.100.7/tcp/4529";
        let entry = |a: &str| page_entry(&ProviderBody { contact: vec![a.into()], account: None }).unwrap();
        let tor = NetworkConfig::default();
        assert!(unreachable(&tor, &entry(onion)).is_none());
        assert!(unreachable(&tor, &entry(direct)).unwrap().contains("no onion address"));
        let allowed = NetworkConfig { allow_direct: true, ..NetworkConfig::default() };
        assert!(unreachable(&allowed, &entry(direct)).is_none());
        let d = NetworkConfig { transport: Some(Transport::Direct), ..NetworkConfig::default() };
        assert!(unreachable(&d, &entry(onion)).unwrap().contains("only an onion address"));
        let e = page_entry(&ProviderBody { contact: vec!["not an address".into()], account: None }).unwrap_err();
        assert!(e.contains("is not a multiaddr"), "{e}");
        let e = page_entry(&ProviderBody { contact: vec![direct.into()], account: Some("0x12".into()) }).unwrap_err();
        assert!(e.contains("is not a wallet address"), "{e}");
    }

    #[test]
    fn rollback_keeps_provider_edits_after_reload() {
        let data = temp("rollback-edits");
        for from_page in [false, true] {
            for add in [false, true] {
                let mut before = file(false, false);
                if from_page {
                    before.transport = Some("tor".into());
                    before.offer = Some(vec!["earlier".into()]);
                    setup::save_network(&data, &before).unwrap();
                }
                let previous = setup::load_network(&data).unwrap();
                assert_eq!(previous.is_some(), from_page);
                let mut pending = NetworkFile {
                    transport: Some("direct".into()),
                    offer: Some(vec!["example".into()]),
                    whom: Some(Whom { require_account: true, allow_accounts: vec![] }),
                    ..file(true, true)
                };
                setup::save_network(&data, &pending).unwrap();
                // The page finishes a provider edit while the attempted start is pending.
                if add {
                    pending
                        .providers
                        .push(ProviderBody { contact: vec!["/ip4/198.51.100.7/tcp/4529".into()], account: None });
                } else {
                    pending.removed.push("example".into());
                }
                setup::save_network(&data, &pending).unwrap();
                let expected = NetworkFile {
                    providers: pending.providers.clone(),
                    removed: pending.removed.clone(),
                    ..before.clone()
                };
                let current = Mutex::new((pending, true));
                restore(&data, &current, &before, from_page).unwrap();
                assert_eq!(setup::load_network(&data).unwrap(), Some(expected.clone()));
                assert_eq!(current.into_inner().unwrap(), (expected, true));
                std::fs::remove_file(data.join(setup::NETWORK_FILE)).unwrap();
            }
        }
        std::fs::remove_dir(data).unwrap();
    }

    #[test]
    fn rollback_rejects_the_failed_choice_even_when_disk_writes_fail() {
        let data = temp("rollback-errors");
        let path = data.join(setup::NETWORK_FILE);
        let before = file(false, false);
        let pending = NetworkFile {
            transport: Some("direct".into()),
            whom: Some(Whom { require_account: false, allow_accounts: vec![] }),
            ..file(true, true)
        };
        let current = Mutex::new((pending.clone(), true));
        std::fs::create_dir(&path).unwrap();
        assert!(restore(&data, &current, &before, false).is_err());
        assert_eq!(*current.lock().unwrap(), (before.clone(), false));
        std::fs::remove_dir(&path).unwrap();
        *current.lock().unwrap() = (pending.clone(), true);
        restore(&data, &current, &before, false).unwrap();
        assert_eq!(*current.lock().unwrap(), (before.clone(), false));

        let mut edited = pending;
        edited.removed.push("example".into());
        setup::save_network(&data, &edited).unwrap();
        *current.lock().unwrap() = (edited, true);
        let tmp = path.with_extension("json.tmp");
        std::fs::create_dir(&tmp).unwrap();
        assert!(restore(&data, &current, &before, false).is_err());
        let expected = NetworkFile { removed: vec!["example".into()], ..before };
        assert_eq!(current.into_inner().unwrap(), (expected, true));
        std::fs::remove_dir(tmp).unwrap();
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(data).unwrap();
    }

    #[test]
    fn rollback_without_edits_restores_the_original_file_state() {
        let data = temp("rollback-unchanged");
        for from_page in [false, true] {
            let before = file(false, false);
            if from_page {
                setup::save_network(&data, &before).unwrap();
            }
            let previous = setup::load_network(&data).unwrap();
            let pending = file(true, true);
            setup::save_network(&data, &pending).unwrap();
            let current = Mutex::new((pending, true));
            restore(&data, &current, &before, from_page).unwrap();
            assert_eq!(setup::load_network(&data).unwrap(), previous);
            assert_eq!(current.into_inner().unwrap(), (before, from_page));
        }
        std::fs::remove_file(data.join(setup::NETWORK_FILE)).unwrap();
        std::fs::remove_dir(data).unwrap();
    }

    fn engines_and_state() -> (Engines, Arc<ApiState>) {
        let engines = Engines::new(ai_engines::SupervisorOptions::default()).unwrap();
        let store = Arc::new(ai_store::Store::open_in_memory().unwrap());
        let state = ApiState::new(engines.clone(), store, "t".into(), ai_api::Mode::Local).unwrap();
        (engines, state)
    }

    fn temp(tag: &str) -> PathBuf {
        let data = std::env::temp_dir().join(format!("ai-service-network-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        std::fs::create_dir_all(&data).unwrap();
        data
    }

    #[tokio::test]
    async fn the_page_turns_the_network_on_and_off_and_the_choice_outlasts_a_restart() {
        let data = temp("switch");
        let (engines, state) = engines_and_state();
        let catalog = Catalog { models: Vec::new() };
        let base = NetworkConfig { name: "6529-ai-switch-test".into(), ..NetworkConfig::default() };
        let start = || Switch::start(&base, data.clone(), engines.clone(), &catalog, &[], false, state.clone(), vec![]);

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

    /// The page adds and removes providers with no restart, while the
    /// network runs and while it is off; a provider from the config is
    /// left out and put back; settings change the transport and outlast a
    /// restart; and what the page set that no longer starts falls back to
    /// the config, with the reason.
    #[tokio::test]
    async fn the_page_changes_the_providers_and_settings() {
        let data = temp("providers");
        let (engines, state) = engines_and_state();
        let catalog = Catalog { models: Vec::new() };
        let from_config = "/ip4/198.51.100.7/tcp/4529";
        let base = NetworkConfig {
            name: "6529-ai-providers-test".into(),
            providers: vec![ProviderSpec { contact: vec![from_config.into()], account: None }],
            transport: Some(Transport::Direct),
            ..NetworkConfig::default()
        };
        let start = || Switch::start(&base, data.clone(), engines.clone(), &catalog, &[], false, state.clone(), vec![]);
        let s = start().await.unwrap();
        let added = "/ip4/198.51.100.8/tcp/4529";
        s.add_provider(ProviderBody { contact: vec![added.into()], account: None }).unwrap();
        let e = s.add_provider(ProviderBody { contact: vec![added.into()], account: None }).unwrap_err();
        assert!(e.contains("already"), "{e}");
        let onion = "/onion3/2gzyxa5ihm7nsggfxnu52rck2vv4rvmdlkiu3zzui5du4xyclen53wid:4529";
        let e = s.add_provider(ProviderBody { contact: vec![onion.into()], account: None }).unwrap_err();
        assert!(e.contains("only an onion address"), "{e}");
        assert_eq!(s.choice().added, 1);
        // Listed while the network is off, from both sources.
        let list: Vec<(String, Source)> = s.choice().list.into_iter().map(|p| (p.key, p.source)).collect();
        assert_eq!(list, [(from_config.to_string(), Source::Config), (added.to_string(), Source::Page)]);

        s.set(NetworkChoice { use_network: true, serve: false }).await.unwrap();
        let listed = || state.network().unwrap().status().listed;
        let keys = |l: Vec<ai_net::status::ListedView>| l.into_iter().map(|l| (l.key, l.source)).collect::<Vec<_>>();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while listed().len() < 2 {
            assert!(std::time::Instant::now() < deadline, "{:?}", listed());
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(keys(listed()), [(from_config.to_string(), Source::Config), (added.to_string(), Source::Page)]);

        s.remove_provider(from_config).unwrap();
        s.remove_provider(added).unwrap();
        assert!(s.remove_provider(added).unwrap_err().contains("no provider"));
        assert!(listed().is_empty(), "the running host has the change when the call returns: {:?}", listed());
        let v = s.choice();
        assert_eq!((v.added, v.removed.len()), (0, 1));
        // A provider the page added that the config lists too: removing it
        // leaves the config's out as well, so it isn't used.
        s.add_provider(ProviderBody { contact: vec![from_config.into()], account: None }).unwrap();
        assert!(s.choice().removed.is_empty(), "adding the removed one's contact puts it back");
        s.remove_provider(from_config).unwrap();
        assert_eq!(s.choice().removed.len(), 1);
        assert_eq!((v.removed[0].key.as_str(), v.removed[0].source), (from_config, Source::Config));

        // Settings: the page's transport wins, and it restarts the network.
        s.settings(NetworkSettings { transport: Some("tor".into()), ..NetworkSettings::default() }).await.unwrap_err();
        assert_eq!(s.choice().transport, "direct", "a refused change leaves it as it was");
        s.settings(NetworkSettings {
            whom: Some(Whom { require_account: true, allow_accounts: vec![] }),
            offer: Some(vec![]),
            ..NetworkSettings::default()
        })
        .await
        .unwrap();
        let v = s.choice();
        assert!(v.whom.require_account && v.whom_from_page && v.offer == Some(vec![]));
        s.stop().await;

        // All of it outlasts a restart.
        let again = start().await.unwrap();
        let v = again.choice();
        assert!(v.use_network && v.whom.require_account && v.removed.len() == 1 && v.added == 0, "{v:?}");
        let text = std::fs::read_to_string(data.join(setup::NETWORK_FILE)).unwrap();
        assert!(text.contains(from_config), "{text}");
        again.stop().await;

        // A file whose settings no longer start leaves the network off, even
        // where the config would run it, and says why.
        std::fs::write(data.join(setup::NETWORK_FILE), "{\"use\": true, \"serve\": false, \"transport\": \"pigeon\"}")
            .unwrap();
        let on = NetworkConfig { enabled: true, ..base.clone() };
        let off = Switch::start(&on, data.clone(), engines.clone(), &catalog, &[], false, state.clone(), vec![])
            .await
            .unwrap();
        let v = off.choice();
        assert!(v.failed.as_deref().unwrap_or_default().contains("is not a transport"), "{v:?}");
        assert!(state.network().is_none(), "the network stays off; the config's would run it");
        off.stop().await;
        let _ = std::fs::remove_dir_all(&data);
    }

    /// A provider the page added that the config lists too, after a
    /// restart: removing it leaves the config's copy out as well.
    #[tokio::test]
    async fn removing_a_provider_two_sources_give_leaves_both_out() {
        let data = temp("both");
        let (engines, state) = engines_and_state();
        let catalog = Catalog { models: Vec::new() };
        let x = "/ip4/198.51.100.9/tcp/4529";
        let base = NetworkConfig {
            name: "6529-ai-both-test".into(),
            transport: Some(Transport::Direct),
            ..NetworkConfig::default()
        };
        let s = Switch::start(&base, data.clone(), engines.clone(), &catalog, &[], false, state.clone(), vec![])
            .await
            .unwrap();
        s.add_provider(ProviderBody { contact: vec![x.into()], account: None }).unwrap();
        s.stop().await;
        let listed = NetworkConfig { providers: vec![ProviderSpec { contact: vec![x.into()], account: None }], ..base };
        let s = Switch::start(&listed, data.clone(), engines, &catalog, &[], false, state, vec![]).await.unwrap();
        let v = s.choice();
        assert_eq!((v.added, v.list.len(), v.list[0].source), (1, 1, Source::Config), "listed once, under the config");
        s.remove_provider(x).unwrap();
        let v = s.choice();
        assert!(v.list.is_empty(), "{v:?}");
        assert_eq!((v.added, v.removed.len()), (0, 1));
        s.stop().await;
        let _ = std::fs::remove_dir_all(&data);
    }

    /// Providers added at once from several threads all land in the file
    /// and in the list, and so do removals.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn providers_added_and_removed_at_once_are_all_kept() {
        let data = temp("at-once");
        let (engines, state) = engines_and_state();
        let base = NetworkConfig {
            name: "6529-ai-at-once-test".into(),
            transport: Some(Transport::Direct),
            ..NetworkConfig::default()
        };
        let s = Switch::start(&base, data.clone(), engines, &Catalog { models: Vec::new() }, &[], false, state, vec![])
            .await
            .unwrap();
        let addrs: Vec<String> = (1..=16).map(|i| format!("/ip4/198.51.100.{i}/tcp/4529")).collect();
        std::thread::scope(|t| {
            for chunk in addrs.chunks(4) {
                let s = &s;
                t.spawn(move || {
                    for a in chunk {
                        s.add_provider(ProviderBody { contact: vec![a.clone()], account: None }).unwrap();
                    }
                });
            }
        });
        assert_eq!(s.choice().added, 16);
        assert_eq!(setup::load_network(&data).unwrap().unwrap().providers.len(), 16);
        std::thread::scope(|t| {
            for chunk in addrs.chunks(4) {
                let s = &s;
                t.spawn(move || {
                    for a in chunk {
                        s.remove_provider(a).unwrap();
                    }
                });
            }
        });
        assert_eq!(s.choice().added, 0);
        assert!(setup::load_network(&data).unwrap().unwrap().providers.is_empty());
        s.stop().await;
        let _ = std::fs::remove_dir_all(&data);
    }

    #[tokio::test]
    async fn a_change_listens_again_on_the_addresses_the_old_host_held() {
        let data = temp("relisten");
        let (engines, state) = engines_and_state();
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
            post_quantum: true,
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
        let s = Switch::start(
            &base,
            data.clone(),
            engines,
            &Catalog { models: Vec::new() },
            &[],
            false,
            state.clone(),
            vec![],
        )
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
