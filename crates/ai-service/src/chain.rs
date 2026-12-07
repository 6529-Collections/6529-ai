//! `[chain]` in the config: the 6529 chain, while it runs on $fake6529,
//! read through a validator's chain API. Off unless `enabled`.
//!
//! With it on, the service reads the chain every `refresh_seconds`: the
//! node's network and rule version, the provider records and the model
//! registry's entries (`ai_api::chain`). The page and the CLI draft this
//! computer's provider record, serving key grant and model entries there,
//! for the account's wallet to sign.

use std::sync::Arc;
use std::time::Duration;

use ai_api::chain::{ChainClock, ChainDesk, ChainSettings};
use ai_api::ApiState;
use serde::Deserialize;

/// `[chain]`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChainConfig {
    #[serde(default)]
    pub enabled: bool,
    /// The chain API's base URL, a validator's API mode: HTTPS, or plain
    /// HTTP to this computer's loopback.
    #[serde(default)]
    pub api: Option<String>,
    /// The chain's NETWORK_ID, `0x` and 64 hex digits. Left out, the
    /// service takes the network the API's first answer names, and refuses
    /// every later answer that names another.
    #[serde(default)]
    pub network_id: Option<String>,
    /// How often the chain is read, 30 to 3,600 seconds.
    #[serde(default = "default_refresh")]
    pub refresh_seconds: u64,
    /// The oldest finalized block, behind this computer's clock, whose
    /// records count, 5 to 1,440 minutes.
    #[serde(default = "default_lag")]
    pub max_lag_minutes: u64,
    /// The most fee one drafted transaction may name, in the chain's
    /// currency, such as "0.1".
    #[serde(default = "default_max_fee")]
    pub max_fee: String,
    /// Which clock gives "now" for the chain's times: `computer`, this
    /// computer's, unless set; or `chain`, the newest block's time, for a
    /// test chain whose clock runs faster than real time. Never `chain` on
    /// a live chain: the service then takes the API's word for the time.
    #[serde(default)]
    pub clock: Clock,
}

/// `[chain] clock`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Clock {
    #[default]
    Computer,
    Chain,
}

fn default_refresh() -> u64 {
    300
}

fn default_lag() -> u64 {
    60
}

fn default_max_fee() -> String {
    "0.1".into()
}

impl Default for ChainConfig {
    fn default() -> ChainConfig {
        ChainConfig {
            enabled: false,
            api: None,
            network_id: None,
            refresh_seconds: default_refresh(),
            max_lag_minutes: default_lag(),
            max_fee: default_max_fee(),
            clock: Clock::Computer,
        }
    }
}

/// `max_fee` in base units.
fn base_units(text: &str) -> Result<u128, String> {
    ai_chain::wallet::parse_amount(text).map_err(|e| format!("[chain] max_fee {e}"))
}

impl ChainConfig {
    /// The settings the desk runs with, or `None` while off.
    ///
    /// # Errors
    ///
    /// A field out of its range, or an API URL that is neither HTTPS nor
    /// plain HTTP to loopback.
    pub fn settings(&self) -> Result<Option<ChainSettings>, String> {
        if !self.enabled {
            return Ok(None);
        }
        let api = self.api.as_deref().ok_or("[chain] enabled needs api, the chain API's URL")?;
        let base = api.trim_end_matches('/');
        if !ai_models::url_allowed(&format!("{base}/")) {
            return Err(format!("[chain] api {api}: HTTPS, or plain HTTP to this computer's loopback"));
        }
        let rest = base.split_once("://").map_or("", |(_, r)| r);
        if rest.is_empty() || rest.contains(['@', '?', '#']) {
            return Err(format!("[chain] api {api}: a plain base URL, with no user, query or fragment"));
        }
        let network = match &self.network_id {
            None => None,
            Some(n) => Some(ai_keys::hex::decode_fixed::<32>(n).map_err(|e| format!("[chain] network_id: {e}"))?),
        };
        if !(30..=3_600).contains(&self.refresh_seconds) {
            return Err("[chain] refresh_seconds: 30 to 3600".into());
        }
        if !(5..=1_440).contains(&self.max_lag_minutes) {
            return Err("[chain] max_lag_minutes: 5 to 1440".into());
        }
        Ok(Some(ChainSettings {
            api: base.to_string(),
            network,
            refresh: Duration::from_secs(self.refresh_seconds),
            max_lag: Duration::from_secs(self.max_lag_minutes * 60),
            max_fee: base_units(&self.max_fee)?,
            data_dir: None,
            clock: match self.clock {
                Clock::Computer => ChainClock::Computer,
                Clock::Chain => ChainClock::Chain,
            },
        }))
    }
}

/// Starts reading the chain when `[chain]` is on, and gives the API its
/// desk. The task reads until it is aborted.
///
/// # Errors
///
/// A config [`ChainConfig::settings`] refuses, or no HTTPS client.
pub fn start(cfg: &ChainConfig, state: &Arc<ApiState>) -> Result<Option<tokio::task::JoinHandle<()>>, String> {
    let Some(settings) = cfg.settings()? else { return Ok(None) };
    let http = ai_models::tls::internet_client()?
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(20))
        .build()
        .map_err(|e| format!("[chain]: no HTTP client: {e}"))?;
    log::info!("chain: reading the chain API at {} every {} s", settings.api, settings.refresh.as_secs());
    let settings = ChainSettings { data_dir: state.data_dir.clone(), ..settings };
    let desk = ChainDesk::new(settings, http);
    state.set_chain(Some(desk.clone()));
    Ok(Some(desk.spawn_all(state)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> ChainConfig {
        #[derive(Deserialize)]
        struct T {
            chain: ChainConfig,
        }
        toml::from_str::<T>(text).unwrap().chain
    }

    #[test]
    fn off_unless_enabled() {
        assert_eq!(ChainConfig::default().settings().unwrap().map(|s| s.api), None);
        assert!(parse("[chain]\napi = \"https://chain.example\"\n").settings().unwrap().is_none());
    }

    #[test]
    fn the_api_is_https_or_loopback() {
        let s = parse("[chain]\nenabled = true\napi = \"https://chain.example/\"\n").settings().unwrap().unwrap();
        assert_eq!(s.api, "https://chain.example");
        assert_eq!(s.max_fee, 100_000_000_000_000_000);
        assert!(parse("[chain]\nenabled = true\napi = \"http://127.0.0.1:57800\"\n").settings().is_ok());
        for bad in ["http://chain.example", "https://u:p@chain.example", "https://chain.example/?x=1", "ftp://x"] {
            assert!(parse(&format!("[chain]\nenabled = true\napi = \"{bad}\"\n")).settings().is_err(), "{bad}");
        }
        assert!(parse("[chain]\nenabled = true\n").settings().is_err(), "no api");
    }

    #[test]
    fn fields_are_checked() {
        let base = "[chain]\nenabled = true\napi = \"https://chain.example\"\n";
        assert!(parse(&format!("{base}refresh_seconds = 5\n")).settings().is_err());
        assert!(parse(&format!("{base}max_lag_minutes = 0\n")).settings().is_err());
        assert!(parse(&format!("{base}network_id = \"0x12\"\n")).settings().is_err());
        let id = format!("0x{}", "ab".repeat(32));
        let s = parse(&format!("{base}network_id = \"{id}\"\n")).settings().unwrap().unwrap();
        assert_eq!(s.network, Some([0xab; 32]));
    }

    #[test]
    fn the_clock_is_this_computers_unless_set() {
        let base = "[chain]\nenabled = true\napi = \"https://chain.example\"\n";
        assert_eq!(parse(base).settings().unwrap().unwrap().clock, ChainClock::Computer);
        let s = parse(&format!("{base}clock = \"chain\"\n")).settings().unwrap().unwrap();
        assert_eq!(s.clock, ChainClock::Chain);
        let bad = toml::from_str::<toml::Value>(&format!("{base}clock = \"wall\"\n")).unwrap();
        assert!(bad["chain"].clone().try_into::<ChainConfig>().is_err(), "computer or chain only");
    }

    #[test]
    fn amounts_have_18_decimals() {
        assert_eq!(base_units("0.1").unwrap(), 100_000_000_000_000_000);
        assert_eq!(base_units("2").unwrap(), 2_000_000_000_000_000_000);
        assert_eq!(base_units(".5").unwrap(), 500_000_000_000_000_000);
        assert_eq!(base_units("0.000000000000000001").unwrap(), 1);
        for bad in ["", ".", "1.0000000000000000001", "-1", "1e3", "0x10"] {
            assert!(base_units(bad).is_err(), "{bad}");
        }
    }
}
