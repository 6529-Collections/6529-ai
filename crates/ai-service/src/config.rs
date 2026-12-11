//! The service's TOML config: the mode, where to listen, the data folder,
//! the catalog and the registry, the engine programs, each model to serve
//! with its GPUs and context, the offers beside inference, and the guard.
//! See the configs in deploy/aws/.

use std::collections::HashSet;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use ai_api::registry::{check_gateway, check_peer, IndexRef, RegistrySettings};
use ai_engines::speed::{Choice, Switches, CACHE_REUSE_TOKENS, CACHE_TYPES};
use ai_engines::EngineBins;
use ai_models::territory::check_country;
use ai_models::{is_loopback_http, Catalog};
use ai_types::{Engine, Os};
use serde::Deserialize;

use crate::network::NetworkConfig;
use crate::offer_config::{this_os, Guard, Offers};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Local,
    Gateway,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bins {
    pub llama_server: Option<PathBuf>,
    pub whisper_server: Option<PathBuf>,
    pub sd_server: Option<PathBuf>,
    /// The `vllm` program of the Python environment `vllm-install.sh`
    /// makes, for chat models in safetensors on NVIDIA GPUs.
    pub vllm: Option<PathBuf>,
    /// The MLX engine's folder, for chat models in MLX's safetensors on a
    /// Mac: the app's own `engines/mlx` beside the service's program when
    /// left out.
    pub mlx: Option<PathBuf>,
    /// The image, by its name in the VM offer's images folder, that a
    /// pytorch model's session boots: "pytorch" when left out.
    pub pytorch_image: Option<String>,
    /// How long one request to a pytorch model may run: 600 seconds when
    /// left out.
    pub pytorch_timeout_secs: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Serve {
    /// A model id from the catalog, or else a model's name in the registry.
    pub model: String,
    /// CUDA_VISIBLE_DEVICES for its engine, such as "0,1": nvidia-smi's
    /// indices, since every engine counts GPUs in PCI bus order, or UUIDs.
    pub gpus: Option<String>,
    pub context: Option<u32>,
    pub parallel: Option<u32>,
    #[serde(default)]
    pub args: Vec<String>,
    /// An engine started some other way, on this machine's loopback, to use
    /// instead of starting one. The service takes it as ready, and does not
    /// watch or restart it. Only for a catalog model.
    pub url: Option<String>,
    /// Starts it even when it doesn't fit the memory this computer gives
    /// models beside the models started before it. An entry that names
    /// `gpus` is never checked: the config placed it.
    #[serde(default)]
    pub start_anyway: bool,
    /// A llama.cpp chat model's draft model, a catalog ID or a registry
    /// name; false for none, over the default the benchmark kept.
    pub draft: Option<Toggle>,
    /// A llama.cpp chat model's KV cache type, such as "q8_0"; "f16" for
    /// llama.cpp's own, over the default the benchmark kept.
    pub kv_cache: Option<String>,
    /// llama-server's prompt reuse: true or false, or the shortest run of
    /// tokens it moves within its cache.
    pub cache_reuse: Option<Toggle<u32>>,
}

/// A switch that is on or off, or names a value of its own.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum Toggle<T = String> {
    On(bool),
    Value(T),
}

impl Serve {
    /// A registry model served from the page, with the engine's defaults.
    pub fn named(model: &str) -> Serve {
        Serve {
            model: model.to_string(),
            gpus: None,
            context: None,
            parallel: None,
            args: Vec::new(),
            url: None,
            start_anyway: false,
            draft: None,
            kv_cache: None,
            cache_reuse: None,
        }
    }

    /// The config's choices for this model's llama-server: its own entry's
    /// over `[speed]`'s. An entry that sets `parallel` gets its own slots.
    pub fn switches(&self, speed: &SpeedConfig) -> Switches {
        fn default_or_off<T>(on: bool) -> Choice<T> {
            if on {
                Choice::Default
            } else {
                Choice::Off
            }
        }
        Switches {
            draft: match &self.draft {
                Some(Toggle::Value(name)) => Choice::Set(name.clone()),
                Some(Toggle::On(false)) => Choice::Off,
                Some(Toggle::On(true)) | None => default_or_off(speed.draft),
            },
            kv_cache: match self.kv_cache.as_deref() {
                Some("f16") => Choice::Off,
                Some(t) => Choice::Set(t.to_string()),
                None => default_or_off(speed.kv_cache),
            },
            cache_reuse: match self.cache_reuse {
                Some(Toggle::Value(n)) => Choice::Set(n),
                Some(Toggle::On(true)) => Choice::Set(CACHE_REUSE_TOKENS),
                Some(Toggle::On(false)) => Choice::Off,
                None => default_or_off(speed.cache_reuse),
            },
            size_slots: if self.parallel.is_some() { Choice::Off } else { default_or_off(speed.slots) },
        }
    }
}

/// `[speed]`: llama.cpp's settings that answer sooner, each on where the
/// benchmark kept it for a model and a kind of computer
/// (docs/benchmarks.md). False turns one off for every model; a
/// `[[serve]]` entry can still set it for its own model.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpeedConfig {
    /// Draft models.
    #[serde(default = "yes")]
    pub draft: bool,
    /// The KV cache types the benchmark kept, such as an 8-bit one.
    #[serde(default = "yes")]
    pub kv_cache: bool,
    /// llama-server's prompt reuse (`--cache-reuse`).
    #[serde(default = "yes")]
    pub cache_reuse: bool,
    /// Slots sized from the room the fit check finds.
    #[serde(default = "yes")]
    pub slots: bool,
}

impl Default for SpeedConfig {
    fn default() -> SpeedConfig {
        SpeedConfig { draft: true, kv_cache: true, cache_reuse: true, slots: true }
    }
}

fn yes() -> bool {
    true
}

/// Every registry index an earlier release's default config named: each
/// CID that pins/registry/index.json has had on `main`. Each package keeps
/// its config across an update, so without this list an install would
/// read the index of the release it was first installed from, and never
/// see the models added after it.
/// `a_new_registry_index_is_listed_as_shipped` fails until a new
/// index.json's CID is added here.
pub const SHIPPED_INDEXES: [&str; 6] = [
    // On main from 14 November 2026.
    "bafkreidj344xboja6w2dkcolnxq3e73x4oijelfg4rsfunv5kbb7k6iqnq",
    "bafkreig6qcrimlc6go2gkqdlbjlldcckr4j7f3uuzd3z7w2zwhrcywbaoi",
    // From 15 November: the release candidates of that day and 0.1.0-rc.1.
    "bafkreidpoffntpwoqwwiy4ekckbon5aziqmn6avhjotuch4oqdfsqtuzpa",
    // From 16 November: 0.1.0-rc.2 to 0.1.0-rc.7.
    "bafkreihfslqulryjjhbk6krjfmfglsumssnyao3gw6bz5n6m6pkdpfumwy",
    // From 29 November, with the vLLM entries: 0.1.0-rc.8 to 0.1.0-rc.12.
    "bafkreig2yufqgy3wepjto76f4ayoicncma5suncuen55fsezrc6ejkkohi",
    // From 11 December, with condition bit 0's new sentence.
    "bafkreid73rkfjtrh7bwhxhc6zg4ls3gvglqkjqexvgm2clv4r4kkh6r6wa",
];

/// The `[network]` sections, with the comment above them, that
/// `release.py config` wrote into the configs that hid the network from the
/// page. Every release from 0.1.0-rc.1 to 0.1.0-rc.9.1 wrote this one form,
/// into `alone.toml` and `validator.toml` alike. An update keeps the config,
/// so a config whose section is one of these, line for line once each line
/// is trimmed, shows the network, as this release's own configs do; the
/// network stays off. A section the owner changed hides it, as a
/// `show_in_page = false` the owner wrote does.
pub const SHIPPED_HIDDEN_NETWORK: [&str; 1] = ["# The 6529 AI network: off, and left out of the page, so everything
# runs on this computer. show_in_page = true puts it in the page, where
# you can turn it on. This computer then uses models that the providers
# listed here offer, and with no transport named it connects to them
# through Tor.
[network]
enabled = false
show_in_page = false"];

/// `[network]` in `text` with the comment right above it, each line
/// trimmed, blank lines dropped, up to the next table. The comment above
/// the next table, at the section's end, is left out.
fn network_section(text: &str) -> Option<Vec<&str>> {
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    let at = lines.iter().position(|l| *l == "[network]")?;
    let start = lines[..at].iter().rposition(|l| !l.starts_with('#')).map_or(0, |i| i + 1);
    let end = lines[at + 1..].iter().position(|l| l.starts_with('[')).map_or(lines.len(), |i| at + 1 + i);
    let mut section: Vec<&str> = lines[start..end].iter().copied().filter(|l| !l.is_empty()).collect();
    while section.last().is_some_and(|l| l.starts_with('#')) {
        section.pop();
    }
    Some(section)
}

/// Whether `text`'s `[network]` section is one an earlier release wrote,
/// as [`SHIPPED_HIDDEN_NETWORK`] lists them.
pub fn shipped_hidden_network(text: &str) -> bool {
    network_section(text).is_some_and(|section| {
        SHIPPED_HIDDEN_NETWORK.iter().any(|shipped| shipped.lines().map(str::trim).eq(section.iter().copied()))
    })
}

/// The CID of the index this release's default config names, as
/// `release.py config` writes it: pins/registry/index.json as one raw block.
/// `raw_cid` always gives a raw block's CID, so what replaces a config's
/// index passes the same codec check the config's own CID did.
pub fn release_index() -> String {
    ai_models::registry::raw_cid(include_bytes!("../../../pins/registry/index.json"))
}

/// The index to read for a config whose `[registry] index` is `cid`: this
/// release's when `cid` is one an earlier release shipped, else `cid`, an
/// index someone chose.
pub fn index_for(cid: &str) -> String {
    if SHIPPED_INDEXES.contains(&cid) {
        release_index()
    } else {
        cid.to_string()
    }
}

/// `[registry]`: the interim registry on IPFS, whose models need no
/// catalog entry.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Registry {
    /// The index's CID: one raw block.
    pub index: Option<String>,
    /// A file that holds the index, in place of its CID.
    pub index_file: Option<PathBuf>,
    /// IPFS gateways' base URLs, tried in order.
    #[serde(default)]
    pub gateways: Vec<String>,
    /// Multiaddrs Kubo dials before it fetches.
    #[serde(default)]
    pub peers: Vec<String>,
}

impl Registry {
    /// The checked settings.
    pub fn settings(&self) -> Result<RegistrySettings, String> {
        let index = match (&self.index, &self.index_file) {
            (Some(cid), None) => {
                let parsed = ai_models::registry::check_cid(cid).map_err(|e| format!("[registry] index: {e}"))?;
                if parsed.codec() != 0x55 {
                    return Err(format!("[registry] index {cid} must name one raw block, a CID that starts bafkrei"));
                }
                let index = index_for(cid);
                if index != *cid {
                    log::info!(
                        "[registry] index names {cid}, the index an earlier release's config named; reading this \
                         release's, {index}"
                    );
                }
                IndexRef::Cid(index)
            }
            (None, Some(path)) => IndexRef::File(path.clone()),
            _ => return Err("[registry] needs exactly one of index, the index's CID, or index_file".into()),
        };
        let gateways = self.gateways.iter().map(|g| check_gateway(g)).collect::<Result<Vec<_>, _>>()?;
        for p in &self.peers {
            check_peer(p)?;
        }
        // The config's top-level `territory`; `Config::registry_settings`
        // fills it in.
        Ok(RegistrySettings { index, gateways, peers: self.peers.clone(), territory: Vec::new() })
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub mode: Mode,
    pub data_dir: Option<PathBuf>,
    /// Left out, every served model comes from the registry.
    pub catalog: Option<PathBuf>,
    pub registry: Option<Registry>,
    /// The local port on 127.0.0.1 and `[::1]`. Left out, one is drawn once
    /// and kept in ui/port.json. In gateway mode it carries the management
    /// API, for the CLI.
    pub port: Option<u16>,
    /// Gateway mode: the public address for `/v1`.
    pub listen: Option<SocketAddr>,
    /// Free space to keep on the models' disk, in GB.
    #[serde(default = "default_reserve_gb")]
    pub disk_reserve_gb: f64,
    /// Models checked or downloaded at once.
    #[serde(default = "default_parallel_downloads")]
    pub parallel_downloads: usize,
    /// Range requests at once for each model file of 1 GiB or more; 1
    /// downloads every file in one stream.
    #[serde(default = "default_download_connections")]
    pub download_connections: usize,
    /// The countries this computer pins and serves from, as ISO 3166-1
    /// alpha-2 codes, such as ["DE"]. A registry model whose license
    /// excludes one of them from pinning stays out of Kubo, and one whose
    /// license excludes one from serving isn't offered on the network.
    /// Left out, both go ahead, with a warning for such models. The
    /// service takes the provider's word for it.
    #[serde(default)]
    pub territory: Vec<String>,
    #[serde(default)]
    pub engines: Bins,
    #[serde(default)]
    pub serve: Vec<Serve>,
    /// What this machine offers beside inference; each is off unless its
    /// table turns it on.
    #[serde(default)]
    pub offers: Offers,
    #[serde(default)]
    pub guard: Guard,
    /// The 6529 AI network: off unless `enabled`.
    #[serde(default)]
    pub network: NetworkConfig,
    /// The release check and automatic updates (docs/updates.md): on
    /// unless turned off.
    #[serde(default)]
    pub update: crate::update::UpdateConfig,
    /// `GET /metrics` on the local port: off unless `enabled`.
    #[serde(default)]
    pub metrics: MetricsConfig,
    /// llama.cpp's settings that answer sooner: each on where the
    /// benchmark kept it, unless turned off here.
    #[serde(default)]
    pub speed: SpeedConfig,
    /// The 6529 chain, while it runs on $fake6529: off unless `enabled`.
    #[serde(default)]
    pub chain: crate::chain::ChainConfig,
}

/// `[metrics]`: the service's counters for Prometheus, at `GET /metrics`
/// on the local port.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MetricsConfig {
    #[serde(default)]
    pub enabled: bool,
    /// Answers a request without a key too. Any program that reaches
    /// 127.0.0.1 or `[::1]` then reads the metrics, every user's on this
    /// computer included.
    #[serde(default)]
    pub without_key: bool,
}

impl MetricsConfig {
    fn check(&self) -> Result<(), String> {
        if self.without_key && !self.enabled {
            return Err("[metrics] without_key needs enabled = true".into());
        }
        Ok(())
    }

    pub fn settings(&self) -> ai_api::metrics::MetricsSettings {
        ai_api::metrics::MetricsSettings { enabled: self.enabled, without_key: self.without_key }
    }
}

fn default_reserve_gb() -> f64 {
    // The validator's floor plus 10 GiB (spec 1.7), when the two share a disk.
    20.0
}

fn default_parallel_downloads() -> usize {
    2
}

fn default_download_connections() -> usize {
    ai_models::DEFAULT_CONNECTIONS
}

/// More range requests at once than this stops helping and starts to look
/// like abuse to the model host.
const MAX_DOWNLOAD_CONNECTIONS: usize = 64;

impl Config {
    /// Reads the config; relative paths in it are taken from its folder.
    pub fn load(path: &Path) -> Result<Config, String> {
        Config::load_for(path, this_os())
    }

    /// Reads the config as it would run on `os`.
    pub fn load_for(path: &Path, os: Os) -> Result<Config, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let mut cfg = Config::parse_for(&text, os).map_err(|e| format!("{}: {e}", path.display()))?;
        let dir = path.parent().unwrap_or(Path::new("."));
        let resolve = |p: &mut PathBuf| {
            if p.is_relative() {
                *p = dir.join(&*p);
            }
        };
        if let Some(c) = &mut cfg.catalog {
            resolve(c);
        }
        if let Some(d) = &mut cfg.data_dir {
            resolve(d);
        }
        if let Some(f) = cfg.registry.as_mut().and_then(|r| r.index_file.as_mut()) {
            resolve(f);
        }
        let engines = &mut cfg.engines;
        for bin in [
            &mut engines.llama_server,
            &mut engines.whisper_server,
            &mut engines.sd_server,
            &mut engines.vllm,
            &mut engines.mlx,
        ]
        .into_iter()
        .flatten()
        {
            resolve(bin);
        }
        for p in cfg.offers.paths_mut() {
            resolve(p);
        }
        Ok(cfg)
    }

    #[cfg(test)]
    pub fn parse(text: &str) -> Result<Config, String> {
        Config::parse_for(text, this_os())
    }

    /// Parses and checks the config as it would run on `os`, so tests can
    /// check what another system refuses.
    pub fn parse_for(text: &str, os: Os) -> Result<Config, String> {
        let mut cfg: Config = toml::from_str(text).map_err(|e| e.to_string())?;
        if !cfg.network.show_in_page && shipped_hidden_network(text) {
            cfg.network.show_in_page = true;
        }
        // A gateway sees its users' prompts anyway, so Tor would hide
        // nothing for them and cost latency (spec 4.2).
        if cfg.mode == Mode::Gateway && cfg.network.transport.is_none() {
            cfg.network.transport = Some(ai_net::Transport::Direct);
        }
        match (cfg.mode, cfg.listen) {
            (Mode::Gateway, None) => return Err("gateway mode needs listen, the public address".into()),
            (Mode::Local, Some(_)) => {
                return Err("listen is for gateway mode; local mode listens on 127.0.0.1 and [::1] at port".into())
            }
            _ => {}
        }
        if cfg.port == Some(0) {
            return Err("port 0 is not a port; leave port out to draw one".into());
        }
        if !(cfg.disk_reserve_gb.is_finite() && cfg.disk_reserve_gb >= 0.0) {
            return Err("disk_reserve_gb must be zero or more".into());
        }
        if cfg.parallel_downloads == 0 {
            return Err("parallel_downloads must be at least 1".into());
        }
        if !(1..=MAX_DOWNLOAD_CONNECTIONS).contains(&cfg.download_connections) {
            return Err(format!("download_connections must be from 1 to {MAX_DOWNLOAD_CONNECTIONS}"));
        }
        for code in &cfg.territory {
            check_country(code).map_err(|e| format!("territory: {e}"))?;
        }
        let mut seen = HashSet::new();
        for s in &cfg.serve {
            if !seen.insert(s.model.as_str()) {
                return Err(format!("{} is served twice", s.model));
            }
            if let Some(g) = &s.gpus {
                if g.is_empty() || !g.bytes().all(|b| b.is_ascii_alphanumeric() || b == b',' || b == b'-') {
                    return Err(format!("{}: gpus is a list such as \"0,1\"", s.model));
                }
                // A GPU placed for a model and given to sessions would hold
                // both, with nothing between them on the device.
                for (name, offer) in [("vm", &cfg.offers.vm), ("hosting", &cfg.offers.hosting)] {
                    let mut given = offer.gpu.devices.iter().flatten().map(|d| d.trim());
                    if let Some(both) = given.find(|d| g.split(',').any(|p| p.trim() == *d)) {
                        return Err(format!(
                            "GPU {both} is placed for {} in [[serve]] and given to sessions in \
                             offers.{name}.gpu.devices; a GPU is either a model's or sessions'",
                            s.model
                        ));
                    }
                }
            }
            if s.context == Some(0) || s.parallel == Some(0) {
                return Err(format!("{}: context and parallel must be above zero", s.model));
            }
            if let Some(t) = &s.kv_cache {
                if !CACHE_TYPES.contains(&t.as_str()) {
                    return Err(format!("{}: kv_cache is one of {}, not {t:?}", s.model, CACHE_TYPES.join(", ")));
                }
            }
            match &s.draft {
                Some(Toggle::Value(d)) if d.is_empty() || *d == s.model => {
                    return Err(format!("{}: draft names another model, or is false", s.model));
                }
                _ => {}
            }
            if s.cache_reuse == Some(Toggle::Value(0)) {
                return Err(format!("{}: cache_reuse is true, false, or a number of tokens above zero", s.model));
            }
            if let Some(u) = &s.url {
                if !is_loopback_http(u) {
                    return Err(format!("{}: url must be http:// on this machine's loopback", s.model));
                }
            }
        }
        if let Some(r) = &cfg.registry {
            r.settings()?;
        }
        cfg.offers.check(os, cfg.serve.len())?;
        cfg.guard.check()?;
        cfg.network.check(&cfg.serve, cfg.registry.is_some())?;
        // Sessions an offer runs for others need Firecracker's jailer
        // unless the config says otherwise.
        for (name, host) in [("vm", &mut cfg.offers.vm), ("hosting", &mut cfg.offers.hosting)] {
            host.on_network = cfg.network.enabled && cfg.network.offers.iter().any(|o| o == name);
        }
        cfg.update.check()?;
        cfg.metrics.check()?;
        Ok(cfg)
    }

    /// Whether the config turns the inference offer on: by default when
    /// `[[serve]]` lists models.
    #[cfg(test)]
    pub fn inference_on(&self) -> bool {
        self.offers.enabled(ai_types::Offer::Inference, self.serve.len())
    }

    /// Checks the served models against the catalog and the engine programs.
    /// A model the catalog lacks comes from the registry, whose index the
    /// service reads once it runs; its engine program is checked then.
    pub fn check(&self, catalog: &Catalog) -> Result<(), String> {
        let mlx = self.bins().mlx;
        for s in &self.serve {
            let Some(entry) = catalog.get(&s.model) else {
                if self.registry.is_none() {
                    return Err(format!("{} is not in the catalog, and the config has no [registry]", s.model));
                }
                if s.url.is_some() {
                    return Err(format!(
                        "{}: url is for a catalog model; a registry model's engine starts here",
                        s.model
                    ));
                }
                continue;
            };
            if s.url.is_some() {
                if entry.model.engine == Engine::Upstream {
                    return Err(format!("{}: an upstream model takes no url; the catalog has its base_url", s.model));
                }
                continue;
            }
            let (bin, name) = match entry.model.engine {
                Engine::LlamaCpp => (&self.engines.llama_server, "llama_server"),
                Engine::WhisperCpp => (&self.engines.whisper_server, "whisper_server"),
                Engine::StableDiffusionCpp => (&self.engines.sd_server, "sd_server"),
                Engine::Vllm => (&self.engines.vllm, "vllm"),
                Engine::Mlx => {
                    if let Some(why) = ai_engines::launch::mlx_missing() {
                        return Err(format!("{}: {why}; take it out of [[serve]]", s.model));
                    }
                    (&mlx, "mlx")
                }
                Engine::Upstream | Engine::PyTorch => continue,
            };
            if bin.is_none() {
                return Err(format!("{} needs [engines] {name}", s.model));
            }
        }
        Ok(())
    }

    pub fn data_dir(&self) -> PathBuf {
        self.data_dir.clone().unwrap_or_else(ai_api::default_data_dir)
    }

    /// The registry's settings, with the config's `territory` in capitals,
    /// or None without `[registry]`.
    pub fn registry_settings(&self) -> Option<Result<RegistrySettings, String>> {
        let mut territory: Vec<String> = self.territory.iter().filter_map(|c| check_country(c).ok()).collect();
        territory.sort();
        territory.dedup();
        self.registry.as_ref().map(|r| r.settings().map(|s| RegistrySettings { territory, ..s }))
    }

    pub fn reserve_bytes(&self) -> u64 {
        (self.disk_reserve_gb * 1e9) as u64
    }

    /// How pytorch models are served, from `[engines]`.
    pub fn pytorch(&self) -> crate::inference::PyTorchSettings {
        let mut s = crate::inference::PyTorchSettings::default();
        if let Some(image) = &self.engines.pytorch_image {
            s.image = image.clone();
        }
        if let Some(secs) = self.engines.pytorch_timeout_secs {
            s.request_timeout = std::time::Duration::from_secs(secs);
        }
        s.session_bytes = self.offers.vm.session.limits().memory_bytes;
        s
    }

    pub fn bins(&self) -> EngineBins {
        EngineBins {
            llama_server: self.engines.llama_server.clone(),
            whisper_server: self.engines.whisper_server.clone(),
            sd_server: self.engines.sd_server.clone(),
            vllm: self.engines.vllm.clone(),
            mlx: self.engines.mlx.clone().or_else(app_mlx),
        }
    }
}

/// The MLX engine the Mac app carries: `engines/mlx` beside the folder of
/// the service's program, `Contents/Resources/6529-ai/bin`, when it holds
/// the engine's Python and serve.py. None elsewhere.
fn app_mlx() -> Option<PathBuf> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let bin = std::env::current_exe().ok()?.parent()?.to_path_buf();
    let dir = bin.parent()?.join("engines").join("mlx");
    (dir.join("serve.py").is_file() && dir.join("bin").join("python3").exists()).then_some(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOCAL: &str = r#"
mode = "local"
catalog = "catalog.toml"
port = 8000

[engines]
llama_server = "bin/llama-server"

[[serve]]
model = "qwen"
gpus = "7"
context = 65536
parallel = 4
"#;

    fn catalog() -> Catalog {
        Catalog::parse(&format!(
            "[[model]]\nid = \"qwen\"\nengine = \"llama-cpp\"\nmodality = \"chat\"\nlicense = \"MIT\"\n\
             [[model.file]]\nname = \"q.gguf\"\nrole = \"model\"\nurl = \"https://x/q.gguf\"\nsha256 = \"{}\"\nbytes = 1\n\
             [[model]]\nid = \"w\"\nengine = \"whisper-cpp\"\nmodality = \"speech-to-text\"\nlicense = \"MIT\"\n\
             [[model.file]]\nname = \"w.bin\"\nrole = \"model\"\nurl = \"https://x/w.bin\"\nsha256 = \"{}\"\nbytes = 1\n",
            "a".repeat(64),
            "b".repeat(64)
        ))
        .unwrap()
    }

    #[test]
    fn a_local_config_parses_with_defaults() {
        let c = Config::parse(LOCAL).unwrap();
        assert_eq!(c.mode, Mode::Local);
        assert_eq!(c.port, Some(8000));
        assert_eq!(c.disk_reserve_gb, 20.0);
        assert_eq!(c.parallel_downloads, 2);
        assert_eq!(c.download_connections, 8);
        assert_eq!(c.serve[0].gpus.as_deref(), Some("7"));
        c.check(&catalog()).unwrap();
        let one = Config::parse(&LOCAL.replace("port = 8000", "port = 8000\ndownload_connections = 1")).unwrap();
        assert_eq!(one.download_connections, 1);
        assert_eq!(c.metrics, MetricsConfig::default(), "metrics are off unless the config turns them on");
    }

    #[test]
    fn speed_settings_are_on_by_default_and_each_turns_off_for_all_or_for_one_model() {
        let c = Config::parse(LOCAL).unwrap();
        assert_eq!(c.speed, SpeedConfig::default());
        assert!(c.speed.draft && c.speed.kv_cache && c.speed.cache_reuse && c.speed.slots);
        // The entry sets parallel, so its slots are its own.
        let s = c.serve[0].switches(&c.speed);
        assert_eq!((s.draft, s.kv_cache, s.cache_reuse), (Choice::Default, Choice::Default, Choice::Default));
        assert_eq!(s.size_slots, Choice::Off);

        let off = Config::parse(&format!(
            "{LOCAL}\n[speed]\ndraft = false\nkv_cache = false\ncache_reuse = false\nslots = false\n"
        ))
        .unwrap();
        let s = Serve::named("x").switches(&off.speed);
        assert_eq!(
            (s.draft, s.kv_cache, s.cache_reuse, s.size_slots),
            (Choice::Off, Choice::Off, Choice::Off, Choice::Off)
        );
        assert!(Config::parse(&format!("{LOCAL}\n[speed]\nfast = true\n")).is_err());

        // An entry's own choice wins over [speed].
        let own = Config::parse(
            &LOCAL.replace("parallel = 4", "draft = \"qwen3-0.6b\"\nkv_cache = \"q8_0\"\ncache_reuse = 128\n"),
        )
        .unwrap();
        let s = own.serve[0].switches(&off.speed);
        assert_eq!(s.draft, Choice::Set("qwen3-0.6b".into()));
        assert_eq!(s.kv_cache, Choice::Set("q8_0".into()));
        assert_eq!(s.cache_reuse, Choice::Set(128));
        assert_eq!(s.size_slots, Choice::Off, "[speed] slots = false still holds");
        let none =
            Config::parse(&LOCAL.replace("parallel = 4", "draft = false\nkv_cache = \"f16\"\ncache_reuse = true\n"))
                .unwrap();
        let s = none.serve[0].switches(&SpeedConfig::default());
        assert_eq!((s.draft, s.kv_cache), (Choice::Off, Choice::Off), "f16 is llama.cpp's own cache");
        assert_eq!(s.cache_reuse, Choice::Set(CACHE_REUSE_TOKENS));
        assert_eq!(s.size_slots, Choice::Default);
    }

    #[test]
    fn speed_mistakes_in_an_entry_are_refused() {
        let bad = |line: &str| Config::parse(&LOCAL.replace("parallel = 4", line)).unwrap_err();
        assert!(bad("kv_cache = \"q9\"").contains("kv_cache is one of"), "{}", bad("kv_cache = \"q9\""));
        assert!(bad("draft = \"qwen\"").contains("draft names another model"));
        assert!(bad("draft = \"\"").contains("draft names another model"));
        assert!(bad("cache_reuse = 0").contains("cache_reuse is true, false"));
        assert!(Config::parse(&LOCAL.replace("parallel = 4", "draft = 3")).is_err());
    }

    #[test]
    fn metrics_turn_on_with_a_key_and_without_one_only_when_asked() {
        let on = Config::parse(&format!("{LOCAL}\n[metrics]\nenabled = true\n")).unwrap();
        assert_eq!(on.metrics.settings(), ai_api::metrics::MetricsSettings { enabled: true, without_key: false });
        let open = Config::parse(&format!("{LOCAL}\n[metrics]\nenabled = true\nwithout_key = true\n")).unwrap();
        assert!(open.metrics.settings().without_key);
        let err = Config::parse(&format!("{LOCAL}\n[metrics]\nwithout_key = true\n")).unwrap_err();
        assert_eq!(err, "[metrics] without_key needs enabled = true");
        assert!(Config::parse(&format!("{LOCAL}\n[metrics]\nenabled = true\nport = 9100\n")).is_err());
    }

    #[test]
    fn relative_paths_are_taken_from_the_config_folder() {
        let dir = std::env::temp_dir().join(format!("ai-service-config-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("6529-ai.toml");
        std::fs::write(&path, LOCAL).unwrap();
        let c = Config::load(&path).unwrap();
        assert_eq!(c.catalog, Some(dir.join("catalog.toml")));
        assert_eq!(c.engines.llama_server, Some(dir.join("bin/llama-server")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mistakes_are_refused() {
        let bad = [
            LOCAL.replace("mode = \"local\"", "mode = \"gateway\""),
            LOCAL.replace("port = 8000", "port = 8000\nlisten = \"0.0.0.0:443\""),
            LOCAL.replace("port = 8000", "port = 0"),
            LOCAL.replace("gpus = \"7\"", "gpus = \"7; rm -rf /\""),
            LOCAL.replace("context = 65536", "context = 0"),
            LOCAL.replace("parallel = 4", "parallel = 4\nurl = \"http://example.com:8001\""),
            LOCAL.replace("port = 8000", "port = 8000\nsurprise = 1"),
            LOCAL.replace("port = 8000", "port = 8000\ndownload_connections = 0"),
            LOCAL.replace("port = 8000", "port = 8000\ndownload_connections = 65"),
            format!("{LOCAL}\n[[serve]]\nmodel = \"qwen\"\n"),
        ];
        for text in bad {
            assert!(Config::parse(&text).is_err(), "accepted:\n{text}");
        }
        let gw = LOCAL.replace("mode = \"local\"", "mode = \"gateway\"\nlisten = \"0.0.0.0:8443\"");
        assert_eq!(Config::parse(&gw).unwrap().listen, Some("0.0.0.0:8443".parse().unwrap()));
        // A GPU is a placed model's or sessions', never both.
        let sessions = |devices: &str| {
            format!(
                "{LOCAL}\n[offers.hosting]\nbackend = \"gvisor\"\n[offers.hosting.gpu]\nlocal = true\ndevices = [{devices}]\n"
            )
        };
        let e = Config::parse_for(&sessions("\"6\", \"7\""), Os::Linux).unwrap_err();
        assert!(e.contains("GPU 7 is placed for") && e.contains("offers.hosting.gpu.devices"), "{e}");
        Config::parse_for(&sessions("\"6\""), Os::Linux).unwrap();
    }

    #[test]
    fn served_models_need_a_catalog_entry_and_their_engine() {
        let unknown = Config::parse(&LOCAL.replace("model = \"qwen\"", "model = \"nope\"")).unwrap();
        let e = unknown.check(&catalog()).unwrap_err();
        assert!(e.contains("no [registry]"), "{e}");
        let whisper = Config::parse(&format!("{LOCAL}\n[[serve]]\nmodel = \"w\"\n")).unwrap();
        let e = whisper.check(&catalog()).unwrap_err();
        assert!(e.contains("whisper_server"), "{e}");
        let attached =
            Config::parse(&format!("{LOCAL}\n[[serve]]\nmodel = \"w\"\nurl = \"http://127.0.0.1:8006\"\n")).unwrap();
        attached.check(&catalog()).unwrap();
    }

    /// A catalog model on MLX stops the service at its start off a Mac
    /// with Apple silicon, with why; on such a Mac it needs the engine's
    /// folder, from `[engines] mlx` or beside the service's program.
    #[test]
    fn a_served_mlx_model_needs_a_mac_and_the_engine() {
        let file = |name: &str, role: &str| {
            format!(
                "[[model.file]]\nname = \"{name}\"\nrole = \"{role}\"\nurl = \"https://x/{name}\"\nsha256 = \"{}\"\nbytes = 1\n",
                "a".repeat(64)
            )
        };
        let mlx = Catalog::parse(&format!(
            "[[model]]\nid = \"x\"\nengine = \"mlx\"\nmodality = \"chat\"\nlicense = \"MIT\"\n{}{}",
            file("model.safetensors", "model"),
            file("config.json", "config")
        ))
        .unwrap();
        let serve = "mode = \"local\"\n[[serve]]\nmodel = \"x\"\n";
        let named = "mode = \"local\"\n[engines]\nmlx = \"/app/engines/mlx\"\n[[serve]]\nmodel = \"x\"\n";
        match ai_engines::launch::mlx_missing() {
            Some(why) => {
                for text in [serve, named] {
                    let e = Config::parse(text).unwrap().check(&mlx).unwrap_err();
                    assert_eq!(e, format!("x: {why}; take it out of [[serve]]"));
                }
            }
            None => {
                Config::parse(named).unwrap().check(&mlx).unwrap();
                // A test program has no app's engines/mlx beside it.
                let e = Config::parse(serve).unwrap().check(&mlx).unwrap_err();
                assert_eq!(e, "x needs [engines] mlx");
            }
        }
    }

    /// An index no release shipped: one someone chose, which the config keeps.
    const INDEX: &str = "bafkreigfxm46igrarmatst5k2wlulnse4hwje35b4gpzboxab7rtnizvn4";

    #[test]
    fn an_index_an_earlier_release_shipped_reads_as_this_release_s() {
        let current = release_index();
        assert!(current.starts_with("bafkrei") && current.len() == 59, "{current}");
        assert!(!SHIPPED_INDEXES.contains(&INDEX), "the sample index must be one no release shipped");
        let config = |index: &str| format!("mode = \"local\"\n[registry]\nindex = \"{index}\"\n");
        for shipped in SHIPPED_INDEXES {
            let s = Config::parse(&config(shipped)).unwrap().registry_settings().unwrap().unwrap();
            assert_eq!(s.index, IndexRef::Cid(current.clone()), "{shipped}");
        }
        // An index someone chose stays, and so does a file.
        let s = Config::parse(&config(INDEX)).unwrap().registry_settings().unwrap().unwrap();
        assert_eq!(s.index, IndexRef::Cid(INDEX.into()));
        let file = Config::parse("mode = \"local\"\n[registry]\nindex_file = \"/srv/index.json\"\n").unwrap();
        assert_eq!(file.registry_settings().unwrap().unwrap().index, IndexRef::File("/srv/index.json".into()));
    }

    /// release.py config writes the CID of pins/registry/index.json into
    /// each release's config, so the CID of every index on main must be in
    /// SHIPPED_INDEXES, or an install of this release would keep this index
    /// after the next update.
    #[test]
    fn a_new_registry_index_is_listed_as_shipped() {
        let current = release_index();
        assert!(SHIPPED_INDEXES.contains(&current.as_str()), "add {current} to SHIPPED_INDEXES");
        let text = std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../pins/registry/index.json")).unwrap();
        assert_eq!(ai_models::registry::raw_cid(&text), current);
    }

    #[test]
    fn a_registry_model_needs_no_catalog_entry() {
        let text = format!(
            "mode = \"local\"\n[engines]\nllama_server = \"llama-server\"\n[[serve]]\nmodel = \"qwen3-4b-gguf\"\n\
             [registry]\nindex = \"{INDEX}\"\ngateways = [\"https://ipfs.io/\", \"http://127.0.0.1:8080\"]\n\
             peers = [\"/ip4/203.0.113.7/tcp/4001/p2p/12D3KooWFake\"]\n"
        );
        let c = Config::parse(&text).unwrap();
        assert_eq!(c.catalog, None);
        c.check(&Catalog { models: Vec::new() }).unwrap();
        let s = c.registry.as_ref().unwrap().settings().unwrap();
        assert_eq!(s.index, IndexRef::Cid(INDEX.into()));
        assert_eq!(s.gateways, ["https://ipfs.io", "http://127.0.0.1:8080"]);
        // A registry model's engine starts here.
        let attached =
            Config::parse(&text.replace("model = \"qwen3-4b-gguf\"", "model = \"q\"\nurl = \"http://127.0.0.1:9\""));
        assert!(attached.unwrap().check(&Catalog { models: Vec::new() }).unwrap_err().contains("catalog model"));
        let bad = [
            text.replace(&format!("index = \"{INDEX}\""), "index = \"bafkqaaa\""),
            text.replace(
                &format!("index = \"{INDEX}\""),
                "index = \"bafybeigiyp3ywgu7r4d7hhh6wz6a3y2vhi33djfbvmlvw2cgdu2rordkte\"",
            ),
            text.replace("[registry]", "[registry]\nindex_file = \"index.json\""),
            text.replace(&format!("index = \"{INDEX}\"\n"), ""),
            text.replace("https://ipfs.io/", "http://ipfs.io"),
            text.replace("/p2p/12D3KooWFake", ""),
            text.replace("[registry]", "[registry]\nsurprise = 1"),
        ];
        for t in bad {
            assert!(Config::parse(&t).is_err(), "accepted:\n{t}");
        }
    }

    #[test]
    fn a_relative_index_file_is_taken_from_the_config_folder() {
        let dir = std::env::temp_dir().join(format!("ai-service-config-registry-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("6529-ai.toml");
        std::fs::write(&path, "mode = \"local\"\n[registry]\nindex_file = \"index.json\"\n").unwrap();
        let c = Config::load(&path).unwrap();
        let s = c.registry.unwrap().settings().unwrap();
        assert_eq!(s.index, IndexRef::File(dir.join("index.json")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn every_aws_config_dials_the_private_addresses_of_its_peers() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../deploy/aws");
        let mut seen = 0;
        for entry in std::fs::read_dir(&root).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_some_and(|e| e == "toml") && !path.ends_with("cpu-catalog.toml") {
                let Ok(c) = Config::load_for(&path, Os::Linux) else { continue };
                if c.network.enabled {
                    assert!(c.network.dial_private_addrs, "{} needs dial_private_addrs", path.display());
                    seen += 1;
                }
            }
        }
        assert!(seen >= 10, "{seen} configs");
    }

    #[test]
    fn the_page_shows_the_network_unless_the_config_says_not() {
        assert!(Config::parse(LOCAL).unwrap().network.show_in_page);
        let hidden = Config::parse(&format!("{LOCAL}\n[network]\nshow_in_page = false\n")).unwrap();
        assert!(!hidden.network.show_in_page);
        // An earlier release's config, kept by an update, shows it, and the
        // network stays off; a section its owner changed stays hidden.
        for (i, shipped) in SHIPPED_HIDDEN_NETWORK.iter().enumerate() {
            let kept = format!(
                "{LOCAL}\n# Sessions.\n[guard]\n\n  {}\n\n# The next table's comment.\n",
                shipped.replace('\n', "\n  ")
            );
            let c = Config::parse(&kept).unwrap();
            assert!(
                c.network.show_in_page && !c.network.enabled,
                "shipped form {i}, indented and with blank lines around it"
            );
            for (changed, why) in [
                (shipped.replace("through Tor.", "through Tor, or not."), "a comment changed"),
                (shipped.replace("# through Tor.\n", ""), "a comment line removed"),
                (format!("{shipped}\nname = \"my-net\""), "a value added"),
                (
                    format!("{shipped}\n\nproviders = [\"/ip4/198.51.100.7/tcp/4529\"]"),
                    "a value added after a blank line",
                ),
                (shipped.replace("[network]", "# Mine.\n[network]"), "a comment added"),
            ] {
                let c = Config::parse(&format!("{LOCAL}\n{changed}\n")).unwrap();
                assert!(!c.network.show_in_page, "shipped form {i}, {why}: the owner's false hides it");
            }
        }
        assert!(!hidden.network.enabled);
        // The AWS test configs, which run the network, show it.
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../deploy/aws");
        let mut seen = 0;
        for entry in std::fs::read_dir(&root).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_some_and(|e| e == "toml") && !path.ends_with("cpu-catalog.toml") {
                let Ok(c) = Config::load_for(&path, Os::Linux) else { continue };
                assert!(c.network.show_in_page, "{} hides the network from the page", path.display());
                seen += 1;
            }
        }
        assert!(seen >= 10, "{seen} configs");
    }

    /// Runs `release.py config` for each release target with Python, as
    /// build.sh does, and parses the two configs it writes on the target's
    /// system: the ones the installers and the macOS app copy.
    #[test]
    fn the_release_configs_parse_with_the_network_off_and_in_the_page() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let script = root.join("deploy/release/release.py");
        let python = ["python3", "python"]
            .into_iter()
            .find(|p| std::process::Command::new(p).arg("--version").output().is_ok_and(|o| o.status.success()))
            .expect("Python 3, as python3 or python, runs release.py");
        let out = std::env::temp_dir().join(format!("ai-service-release-configs-{}", std::process::id()));
        let targets = [
            ("macos-arm64", Os::Macos),
            ("linux-x86_64-cpu", Os::Linux),
            ("linux-x86_64-cuda", Os::Linux),
            ("linux-arm64-cpu", Os::Linux),
            ("linux-arm64-cuda", Os::Linux),
            ("windows-x64-cpu", Os::Windows),
            ("windows-x64-vulkan", Os::Windows),
        ];
        for (target, os) in targets {
            let dir = out.join(target);
            let run = std::process::Command::new(python)
                .arg("-I")
                .arg(&script)
                .args(["config", "--target", target, "--out"])
                .arg(&dir)
                .env("REGISTRY_GATEWAYS", "https://gateway.example")
                .env(
                    "REGISTRY_PEERS",
                    "/ip4/198.51.100.7/tcp/4001/p2p/12D3KooWAJjbRkp8FPF5MKgMU53aUTxWkqvDrs4zc1VMbwRwfsbE",
                )
                .env_remove("REGISTRY_INDEX")
                .env_remove("NETWORK_NAME")
                .env_remove("NETWORK_PROVIDERS")
                .output()
                .unwrap();
            assert!(run.status.success(), "{target}: {}", String::from_utf8_lossy(&run.stderr));
            for name in ["alone", "validator"] {
                let c = Config::load_for(&dir.join(format!("{name}.toml")), os)
                    .unwrap_or_else(|e| panic!("{target} {name}.toml: {e}"));
                assert_eq!(c.mode, Mode::Local, "{target} {name}");
                assert!(!c.network.enabled, "{target} {name}: the network is off");
                assert!(c.network.show_in_page, "{target} {name}: the page shows the network");
                assert_eq!(c.guard.low_priority, name == "validator", "{target} {name}");
                assert_eq!(c.registry.as_ref().unwrap().settings().unwrap().gateways, ["https://gateway.example"]);
                assert!(c.serve.is_empty() && !c.offers.ipfs.enabled && !c.offers.host_enabled(), "{target} {name}");
                // On Linux, sessions run in gVisor through the sandbox
                // helper, both offers off until the page turns one on.
                for host in [&c.offers.vm, &c.offers.hosting] {
                    if os == Os::Linux {
                        assert_eq!(host.backend, Some(crate::offer_config::Isolation::Gvisor), "{target} {name}");
                        // On Windows an absolute path gains the drive the test runs from.
                        assert!(host.runsc().ends_with("opt/6529-ai/sandbox/runsc"), "{target} {name}");
                        host.check_on("vm", Os::Linux).unwrap();
                    } else {
                        assert!(host.backend.is_none(), "{target} {name}");
                    }
                    // A Mac runs its own backend with nothing in the config.
                    if os == Os::Macos {
                        host.check_on("vm", Os::Macos).unwrap();
                    }
                    // The unit names the helper: a config that did would stop
                    // a release from before the key after an update goes back.
                    assert!(host.helper.is_none(), "{target} {name}");
                }
            }
            // The tables setup.sh adds to an earlier release's config.
            let fragment = dir.join("sandbox.toml");
            assert_eq!(fragment.exists(), os == Os::Linux, "{target}");
            if os == Os::Linux {
                let text = format!("mode = \"local\"\n{}", std::fs::read_to_string(&fragment).unwrap());
                let c = Config::parse_for(&text, Os::Linux).unwrap();
                assert_eq!(c.offers.hosting.backend, Some(crate::offer_config::Isolation::Gvisor));
            }
        }
        let unit = std::fs::read_to_string(root.join("deploy/release/linux/6529-ai.service")).unwrap();
        let wanted = format!("Environment={}={}", crate::offer_config::HELPER_ENV, ai_host::helper::DEFAULT_SOCKET);
        assert!(unit.lines().any(|l| l == wanted), "the service's unit names the helper: {wanted}");
        let _ = std::fs::remove_dir_all(&out);
    }

    #[test]
    fn the_example_config_and_catalog_agree() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../deploy/aws");
        let c = Config::load(&root.join("6529-ai.toml")).unwrap();
        let catalog = Catalog::load(c.catalog.as_ref().unwrap()).unwrap();
        c.check(&catalog).unwrap();
        assert_eq!(c.serve.len(), 6);
        assert!(!c.offers.ipfs.enabled && !c.offers.host_enabled(), "the GPU demo makes only inference");
    }

    #[test]
    fn the_a100_test_serves_the_demo_without_deepseek() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../deploy/aws");
        let c = Config::load(&root.join("a100-test.toml")).unwrap();
        let catalog = Catalog::load(c.catalog.as_ref().unwrap()).unwrap();
        c.check(&catalog).unwrap();
        let demo = Config::load(&root.join("6529-ai.toml")).unwrap();
        let mut want: Vec<&str> =
            demo.serve.iter().map(|s| s.model.as_str()).filter(|m| !m.starts_with("deepseek")).collect();
        let mut got: Vec<&str> = c.serve.iter().map(|s| s.model.as_str()).collect();
        want.sort_unstable();
        got.sort_unstable();
        assert_eq!(got, want);
        let gpus: HashSet<&str> =
            c.serve.iter().flat_map(|s| s.gpus.as_deref().unwrap_or_default().split(',')).collect();
        assert_eq!(gpus.len(), 8, "every one of the 8 GPUs is used");
    }

    #[test]
    fn the_h100_test_keeps_the_coders_experts_in_ram() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../deploy/aws");
        let c = Config::load(&root.join("h100-test.toml")).unwrap();
        c.check(&Catalog::load(c.catalog.as_ref().unwrap()).unwrap()).unwrap();
        assert!(c.serve.iter().all(|s| s.gpus.as_deref() == Some("0")));
        let coder = c.serve.iter().find(|s| s.model == "qwen3-coder-next").unwrap();
        assert_eq!(coder.args, ["--n-cpu-moe", "999"]);
    }

    #[test]
    fn the_h100x8_test_gives_deepseek_seven_gpus() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../deploy/aws");
        let c = Config::load(&root.join("h100x8-test.toml")).unwrap();
        c.check(&Catalog::load(c.catalog.as_ref().unwrap()).unwrap()).unwrap();
        let deepseek = c.serve.iter().find(|s| s.model == "deepseek-v4.1-flash").unwrap();
        assert_eq!(deepseek.gpus.as_deref(), Some("0,1,2,3,4,5,6"));
        assert!(c.serve.iter().filter(|s| s.model != "deepseek-v4.1-flash").all(|s| s.gpus.as_deref() == Some("7")));
    }

    #[test]
    fn the_cpu_test_turns_on_all_five_offers_on_linux() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../deploy/aws");
        let c = Config::load_for(&root.join("cpu-test.toml"), Os::Linux).unwrap();
        let catalog = Catalog::load(c.catalog.as_ref().unwrap()).unwrap();
        c.check(&catalog).unwrap();
        let o = &c.offers;
        assert!(c.inference_on() && o.ipfs.enabled && o.vm.enabled && o.hosting.enabled);
        assert!(o.internet_access.enabled);
        assert_eq!(o.vm.backend, Some(crate::offer_config::Isolation::Gvisor));
        assert_eq!(o.session_proxy(), ai_host::net::DEFAULT_PROXY, "sessions reach the proxy");
        assert!(!o.ipfs.announce, "the instance's address stays unpublished");
        // bootstrap.sh installs Kubo and runsc where the config looks. (On
        // Windows the absolute paths gain the drive the test runs from.)
        assert!(o.ipfs.kubo.as_ref().unwrap().ends_with("opt/6529-ai/bin/kubo/ipfs"));
        assert!(o.vm.runsc().ends_with("opt/6529-ai/bin/gvisor/runsc"));
        let pins = std::fs::read_to_string(root.join("../../pins/binaries.tsv")).unwrap();
        let programs: Vec<&str> = pins.lines().skip(1).filter_map(|l| l.split('\t').nth(9)).collect();
        assert_eq!(programs[..2], ["kubo/ipfs", "runsc"]);
        // A Mac and Windows take it, and the offer says why when it starts:
        // its backend runs on Linux only.
        Config::load_for(&root.join("cpu-test.toml"), Os::Macos).unwrap();
        let win = Config::load_for(&root.join("cpu-test.toml"), Os::Windows).unwrap();
        let e = win.offers.vm.check_on("vm", Os::Windows).unwrap_err();
        assert!(e.contains("runs on Linux only; on Windows leave backend out"), "{e}");
    }

    /// A config's catalog, or an empty one for a config that serves only
    /// registry models.
    fn catalog_of(c: &Config) -> Catalog {
        c.catalog.as_ref().map(|p| Catalog::load(p).unwrap()).unwrap_or(Catalog { models: Vec::new() })
    }

    const AWS_CONFIGS: [&str; 14] = [
        "6529-ai",
        "a100-test",
        "h100-test",
        "h100x8-test",
        "cpu-test",
        "firecracker-test",
        "mac-test",
        "registry-cpu",
        "registry-one-gpu",
        "registry-h100x8",
        "registry-a100x8",
        "registry-deepseek-h100x8",
        "registry-vllm-one-gpu",
        "registry-vllm-4gpu",
    ];

    /// The DeepSeek test serves the registry's entry with the Q6_K engram
    /// shard, which the committed index lists, and takes its files from the
    /// gateway alone, with the IPFS offer off.
    #[test]
    fn the_deepseek_registry_test_serves_the_q6k_engram_entry() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../deploy/aws");
        let bytes = std::fs::read(root.join("../../pins/registry/index.json")).unwrap();
        let index = ai_models::registry::Index::parse(&bytes, None).unwrap();
        let c = Config::load_for(&root.join("registry-deepseek-h100x8.toml"), Os::Linux).unwrap();
        let served: Vec<&str> = c.serve.iter().map(|s| s.model.as_str()).collect();
        assert_eq!(served, ["deepseek-v4.1-flash-q6k-engram"]);
        assert_eq!(index.get(served[0]).unwrap().total_bytes, 459_234_342_673);
        assert!(!c.offers.ipfs.enabled);
    }

    #[test]
    fn every_aws_config_offers_all_it_serves_on_the_network() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../deploy/aws");
        for name in AWS_CONFIGS {
            let os = if name == "mac-test" { Os::Macos } else { Os::Linux };
            let c = Config::load_for(&root.join(format!("{name}.toml")), os).unwrap();
            c.check(&catalog_of(&c)).unwrap();
            assert!(c.network.enabled, "{name}");
            assert_eq!(c.network.offer, ["*"], "{name}");
            // launch.sh opens this port, and run-config.py adds the rest.
            assert!(c.network.listen.is_none() && c.network.providers.is_empty(), "{name}");
            // A server in a data center connects directly (spec 4.2).
            assert_eq!(c.network.transport(), ai_net::Transport::Direct, "{name}");
        }
    }

    /// A home install is on Tor unless its config says otherwise, and a
    /// gateway connects directly.
    #[test]
    fn the_network_transport_defaults_by_mode() {
        let local = Config::parse("mode = \"local\"\n[network]\nenabled = true\n").unwrap();
        assert_eq!(local.network.transport(), ai_net::Transport::Tor);
        let gateway =
            Config::parse("mode = \"gateway\"\nlisten = \"127.0.0.1:8080\"\n[network]\nenabled = true\n").unwrap();
        assert_eq!(gateway.network.transport(), ai_net::Transport::Direct);
        let both = Config::parse("mode = \"gateway\"\nlisten = \"127.0.0.1:8080\"\n[network]\ntransport = \"both\"\n")
            .unwrap();
        assert_eq!(both.network.transport(), ai_net::Transport::Both);
    }

    /// The AWS configs with `[registry]` and the IPFS offer on.
    const AWS_REGISTRY_IPFS: [&str; 5] =
        ["registry-cpu", "firecracker-test", "registry-one-gpu", "registry-h100x8", "registry-a100x8"];

    #[test]
    fn the_aws_registry_configs_with_ipfs_add_gateway_files_by_reference() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../deploy/aws");
        for name in AWS_REGISTRY_IPFS {
            let c = Config::load_for(&root.join(format!("{name}.toml")), Os::Linux).unwrap();
            assert!(c.offers.ipfs.enabled && c.offers.ipfs.filestore, "{name}");
            assert_eq!(
                c.network.offers.iter().filter(|o| *o == "ipfs").count(),
                1,
                "{name} offers IPFS on the network"
            );
        }
        // Left out, a registry file goes into Kubo by reference; set false,
        // as a copy.
        let c = Config::parse_for("mode = \"local\"\n[offers.ipfs]\nenabled = true\n", Os::Linux).unwrap();
        assert!(c.offers.ipfs.filestore);
        let off = "mode = \"local\"\n[offers.ipfs]\nenabled = true\nfilestore = false\n";
        assert!(!Config::parse_for(off, Os::Linux).unwrap().offers.ipfs.filestore);
    }

    #[test]
    fn the_gpu_registry_configs_fetch_through_kubo_and_pass_their_models_on() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../deploy/aws");
        let bytes = std::fs::read(root.join("../../pins/registry/index.json")).unwrap();
        let index = ai_models::registry::Index::parse(&bytes, None).unwrap();
        for name in ["registry-one-gpu", "registry-h100x8", "registry-a100x8"] {
            let text = std::fs::read_to_string(root.join(format!("{name}.toml"))).unwrap().replace("\r\n", "\n");
            let c = Config::load_for(&root.join(format!("{name}.toml")), Os::Linux).unwrap();
            let ipfs = &c.offers.ipfs;
            assert!(ipfs.enabled && !ipfs.announce, "{name}");
            // bootstrap.sh installs the pinned Kubo where the config looks.
            assert!(ipfs.kubo.as_ref().unwrap().ends_with("opt/6529-ai/bin/kubo/ipfs"), "{name}");
            // Its models fit under storage_gb with room to spare: a model
            // fetched through Kubo is pinned once all its files are in, and
            // Kubo's garbage collection starts at 90% of the limit.
            let models: u64 = c.serve.iter().map(|s| index.get(&s.model).unwrap().total_bytes).sum();
            let limit = (ipfs.storage_gb * 1e9) as u64;
            assert!(models < limit / 10 * 9, "{name}: {models} bytes of models, storage_gb {}", ipfs.storage_gb);
            // launch.sh finds the offer on as its awk reads the file: an
            // `enabled = true` line in `[offers.ipfs]`, and no swarm_port, so
            // it lets port 4001 in.
            let mut table = "";
            let mut seen = false;
            for line in text.lines() {
                if line.starts_with('[') {
                    table = line;
                }
                if table == "[offers.ipfs]" {
                    seen |= line.starts_with("enabled")
                        && line.split('=').map(str::trim).collect::<Vec<_>>() == ["enabled", "true"];
                    assert!(!line.starts_with("swarm_port"), "{name}");
                }
            }
            assert!(seen, "{name}: launch.sh would not open Kubo's port");
        }
    }

    #[test]
    fn the_territory_takes_country_codes() {
        let text = format!("mode = \"local\"\nterritory = [\"de\", \"US\", \"DE\"]\n[registry]\nindex = \"{INDEX}\"\n");
        let c = Config::parse(&text).unwrap();
        let s = c.registry_settings().unwrap().unwrap();
        assert_eq!(s.territory, ["DE", "US"], "in capitals, each once");
        let none = Config::parse(&format!("mode = \"local\"\n[registry]\nindex = \"{INDEX}\"\n")).unwrap();
        assert!(none.registry_settings().unwrap().unwrap().territory.is_empty());
        assert!(Config::parse("mode = \"local\"\n").unwrap().registry_settings().is_none());
        for (bad, want) in [("UK", "GB"), ("EU", "member state"), ("XX", "ISO 3166-1"), ("", "ISO 3166-1")] {
            let e = Config::parse(&format!("mode = \"local\"\nterritory = [\"{bad}\"]\n")).unwrap_err();
            assert!(e.starts_with("territory: ") && e.contains(want), "{bad}: {e}");
        }
    }

    #[test]
    fn every_registry_model_an_aws_config_serves_is_in_the_published_index() {
        // The configs name the index under pins/registry/ by its CID, and
        // serve only entries whose engine the service runs.
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../deploy/aws");
        let bytes = std::fs::read(root.join("../../pins/registry/index.json")).unwrap();
        let cid = ai_models::registry::raw_cid(&bytes);
        let index = ai_models::registry::Index::parse(&bytes, Some(&cid)).unwrap();
        let engines = ["llama.cpp", "whisper.cpp", "stable-diffusion.cpp", "vllm"];
        let mut registry_configs = 0;
        for name in AWS_CONFIGS {
            let os = if name == "mac-test" { Os::Macos } else { Os::Linux };
            let c = Config::load_for(&root.join(format!("{name}.toml")), os).unwrap();
            let Some(r) = &c.registry else { continue };
            registry_configs += 1;
            assert_eq!(r.settings().unwrap().index, IndexRef::Cid(cid.clone()), "{name}");
            let catalog = catalog_of(&c);
            for s in c.serve.iter().filter(|s| catalog.get(&s.model).is_none()) {
                let entry = index.get(&s.model).unwrap_or_else(|| panic!("{name}: {} is not in the index", s.model));
                assert!(
                    entry.engines.iter().any(|e| engines.contains(&e.as_str())),
                    "{name}: {} runs on {:?}",
                    s.model,
                    entry.engines
                );
            }
        }
        assert_eq!(registry_configs, 9);
    }

    #[test]
    fn the_mac_test_with_its_launch_values_parses() {
        // What deploy/aws/run-config.py writes for an instance: the
        // providers and addresses from the launch in [network], and a
        // registry with a model to serve.
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../deploy/aws");
        let peer = "/ip4/198.51.100.7/tcp/4529";
        let added = format!(
            "[network]\nproviders = [\"{peer}\"]\n\
             announce = [\"/ip4/203.0.113.9/tcp/4529\", \"/ip4/203.0.113.9/udp/4529/quic-v1\"]\n"
        );
        let text = std::fs::read_to_string(root.join("mac-test.toml"))
            .unwrap()
            .replace("\r\n", "\n")
            .replacen("[network]\n", &added, 1)
            .replacen("[registry]\n", "[registry]\ngateways = [\"https://gateway.example\"]\n", 1)
            + "\n[[serve]]\nmodel = \"whisper-large-v3-turbo\"\n";
        let c = Config::parse_for(&text, Os::Macos).unwrap();
        assert_eq!(c.catalog, None);
        c.check(&Catalog { models: Vec::new() }).unwrap();
        assert_eq!(c.network.provider_entries().unwrap()[0].contact, [peer.parse().unwrap()]);
        assert_eq!(c.network.announce.len(), 2);
        assert_eq!(c.registry.as_ref().unwrap().settings().unwrap().gateways, ["https://gateway.example"]);
        let served: Vec<&str> = c.serve.iter().map(|s| s.model.as_str()).collect();
        assert_eq!(served, ["qwen3-4b-gguf", "whisper-large-v3-turbo"], "a registry model after the other tables");
        assert!(!c.offers.vm.enabled, "no sessions on a Mac");
        // bootstrap-mac.sh installs the pinned macOS Kubo where the config looks.
        assert!(c.offers.ipfs.enabled);
        assert!(c.offers.ipfs.kubo.as_ref().unwrap().ends_with("opt/6529-ai/bin/kubo/ipfs"));
        let pins = std::fs::read_to_string(root.join("../../pins/binaries.tsv")).unwrap();
        let row = pins.lines().find(|l| l.starts_with("kubo-darwin-arm64\t")).expect("a macOS Kubo row");
        assert_eq!(row.split('\t').nth(9), Some("kubo/ipfs"), "{row}");
    }

    #[test]
    fn the_firecracker_test_runs_both_host_offers_in_firecracker() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../deploy/aws");
        let c = Config::load_for(&root.join("firecracker-test.toml"), Os::Linux).unwrap();
        c.check(&catalog_of(&c)).unwrap();
        let o = &c.offers;
        assert!(o.vm.enabled && o.hosting.enabled && o.internet_access.enabled && o.ipfs.enabled);
        // A requester elsewhere starts its sessions here, through the network.
        assert_eq!(c.network.offers, ["vm", "hosting", "ipfs", "internet-access"]);
        for host in [&o.vm, &o.hosting] {
            assert_eq!(host.backend, Some(crate::offer_config::Isolation::Firecracker));
            // bootstrap.sh links the pinned release here and installs the
            // kernel deploy/guest/build.sh makes beside the images.
            assert!(host.firecracker().ends_with("opt/6529-ai/bin/firecracker/firecracker"));
            assert!(host.kernel.as_ref().unwrap().ends_with("opt/6529-ai/host/kernels/vmlinux"));
        }
        let pins = std::fs::read_to_string(root.join("../../pins/binaries.tsv")).unwrap();
        let row = pins.lines().find(|l| l.starts_with("firecracker\t")).expect("a Firecracker row");
        assert!(row.split('\t').nth(9).unwrap().ends_with("/firecracker-v1.18.0-x86_64"), "{row}");
    }
}
