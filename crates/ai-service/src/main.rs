//! The 6529 AI service.
//!
//! Reads its config, puts one API in front of the offers, and starts each
//! offer that is on: the inference engines, with the models they serve
//! fetched first from the catalog's URLs or the registry's CIDs, Kubo, the
//! sessions' sandboxes and the recording proxy.
//! The page turns offers on and off while it runs. Ctrl-C or SIGTERM stops
//! it all.

mod chain;
mod choices;
mod config;
mod fit;
mod guard;
mod inference;
mod logger;
#[cfg(windows)]
mod lower;
mod network;
mod network_switch;
mod offer_config;
mod offers;
mod sandbox_helper;
mod served;
mod update;

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use ai_api::registry::Registry;
use ai_api::{ApiInfo, ApiState};
use ai_engines::{Engines, SupervisorOptions};
use ai_models::{Catalog, Fetcher};
use ai_store::Store;
use tokio::sync::Semaphore;

use config::{Config, Mode};
use fit::Fit;
use guard::GuardRuntime;
use inference::{Inference, Setup};
use offers::OfferRuntime;
use served::Served;

const USAGE: &str = "usage: 6529-ai [--config PATH]

Runs the 6529 AI service. The config is a TOML file; see
deploy/aws/6529-ai.toml. Without --config it reads 6529-ai.toml in the
data folder (AI_6529_DATA, or the platform's application data folder).

Logs go to stderr; AI_6529_LOG sets the level (error, warn, info, debug).

On Windows, started with an administrator's full token, it starts itself
again with a normal user's token, at medium integrity, adding --lowered,
and waits for that copy.

6529-ai sandbox-helper runs the root process that runs sessions' sandboxes
for the service; 6529-ai sandbox-helper --help says more.";

fn main() -> ExitCode {
    if std::env::args().nth(1).as_deref() == Some("sandbox-helper") {
        return sandbox_helper_main();
    }
    let mut config_path = None;
    #[cfg(windows)]
    let mut lowered = false;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--config" | "-c" => match args.next() {
                Some(p) => config_path = Some(PathBuf::from(p)),
                None => return usage_error("--config needs a path"),
            },
            "--version" | "-V" => {
                println!("6529-ai {}", env!("CARGO_PKG_VERSION"));
                #[cfg(feature = "test-feed")]
                println!("{}", ai_releases::TEST_FEED_MARK);
                return ExitCode::SUCCESS;
            }
            "--help" | "-h" => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            #[cfg(windows)]
            lower::LOWERED => lowered = true,
            other => return usage_error(&format!("unknown argument {other}")),
        }
    }
    logger::init();
    #[cfg(windows)]
    if let Some(code) = lower_or_run(lowered) {
        return code;
    }
    #[cfg(feature = "test-feed")]
    log::warn!("{}", ai_releases::TEST_FEED_MARK);
    // A release for the end to end tests of going back: it fails to start.
    #[cfg(feature = "test-exit-at-start")]
    {
        log::error!("this is a test build that exits at start (feature test-exit-at-start); never ship it");
        return ExitCode::FAILURE;
    }
    let config_path = config_path.unwrap_or_else(|| ai_api::default_data_dir().join("6529-ai.toml"));
    let cfg = match Config::load(&config_path) {
        Ok(c) => c,
        Err(e) => {
            log::error!("{e}");
            return ExitCode::FAILURE;
        }
    };
    // Before the runtime starts any thread: on Linux each thread takes its
    // priority from the one that creates it.
    if cfg.guard.low_priority {
        match ai_guard::priority::lower() {
            Ok(done) => log::info!("running below normal priority: {done}"),
            Err(e) => log::warn!("cannot lower the priority: {e}"),
        }
    }
    let runtime = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
        Ok(r) => r,
        Err(e) => {
            log::error!("cannot start the async runtime: {e}");
            return ExitCode::FAILURE;
        }
    };
    match runtime.block_on(run(cfg)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            log::error!("{e}");
            ExitCode::FAILURE
        }
    }
}

/// Windows: runs the service in a lowered copy when this process holds an
/// administrator's full token (lower.rs says why), and returns that copy's
/// exit code; `None` to run the service here.
#[cfg(windows)]
fn lower_or_run(lowered: bool) -> Option<ExitCode> {
    let full = match lower::full_admin() {
        Ok(f) => f,
        Err(e) => {
            log::error!("{e}; not running the service, which must not keep an administrator's full token");
            return Some(ExitCode::FAILURE);
        }
    };
    match lower::plan(full, lowered) {
        lower::Plan::Run => None,
        lower::Plan::Refuse => {
            log::error!(
                "this copy still holds an administrator's full token after it was lowered; not running the service"
            );
            Some(ExitCode::FAILURE)
        }
        lower::Plan::Lower => {
            log::info!(
                "started with an administrator's full token: running the service again with a normal user's token, at medium integrity"
            );
            let exe = match std::env::current_exe() {
                Ok(e) => e,
                Err(e) => {
                    log::error!("cannot find this program's path: {e}");
                    return Some(ExitCode::FAILURE);
                }
            };
            let argv = lower::lowered_argv(exe.into_os_string(), std::env::args_os().skip(1));
            Some(match lower::run_lowered(argv) {
                Ok(code) => {
                    log::info!("the lowered copy ended with exit code {code}");
                    ExitCode::from(u8::try_from(code).unwrap_or(1))
                }
                Err(e) => {
                    log::error!("{e}");
                    ExitCode::FAILURE
                }
            })
        }
    }
}

/// `6529-ai sandbox-helper [--config PATH] [--socket PATH]`.
fn sandbox_helper_main() -> ExitCode {
    let mut config_path = PathBuf::from("/etc/6529-ai/6529-ai.toml");
    let mut socket = PathBuf::from(ai_host::helper::DEFAULT_SOCKET);
    let mut args = std::env::args().skip(2);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--config" | "-c" => match args.next() {
                Some(p) => config_path = PathBuf::from(p),
                None => return helper_usage_error("--config needs a path"),
            },
            "--socket" => match args.next() {
                Some(p) => socket = PathBuf::from(p),
                None => return helper_usage_error("--socket needs a path"),
            },
            "--help" | "-h" => {
                println!("{}", sandbox_helper::USAGE);
                return ExitCode::SUCCESS;
            }
            other => return helper_usage_error(&format!("unknown argument {other}")),
        }
    }
    logger::init();
    let runtime = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
        Ok(r) => r,
        Err(e) => {
            log::error!("cannot start the async runtime: {e}");
            return ExitCode::FAILURE;
        }
    };
    match runtime.block_on(sandbox_helper::run(&config_path, &socket)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            log::error!("{e}");
            ExitCode::FAILURE
        }
    }
}

fn helper_usage_error(msg: &str) -> ExitCode {
    eprintln!("6529-ai sandbox-helper: {msg}\n\n{}", sandbox_helper::USAGE);
    ExitCode::from(2)
}

fn usage_error(msg: &str) -> ExitCode {
    eprintln!("6529-ai: {msg}\n\n{USAGE}");
    ExitCode::from(2)
}

async fn run(cfg: Config) -> Result<(), String> {
    let catalog = match &cfg.catalog {
        Some(path) => Catalog::load(path).map_err(|e| e.to_string())?,
        None => Catalog { models: Vec::new() },
    };
    cfg.check(&catalog)?;
    let data = cfg.data_dir();
    log::info!(
        "6529-ai {} starting in {} mode; data in {}",
        env!("CARGO_PKG_VERSION"),
        mode_name(cfg.mode),
        data.display()
    );
    for sub in ["models", "db", "run"] {
        std::fs::create_dir_all(data.join(sub))
            .map_err(|e| format!("cannot create {}: {e}", data.join(sub).display()))?;
    }
    if let Err(e) = ai_api::make_data_folder_private(&data) {
        log::warn!(
            "cannot make {} readable by this user alone: {e}; other users of this computer may read its keys and \
             tokens, so give it an ACL that keeps them out, or move it under %LOCALAPPDATA%",
            data.display()
        );
    }

    let store = Arc::new(Store::open(&data.join("db").join("ai.sqlite")).map_err(|e| e.to_string())?);
    let engines = Engines::new(SupervisorOptions::default())?;
    let offers = ai_api::Offers::new();
    let guard = GuardRuntime::start(&cfg.guard, &offers).await;
    // Sessions sleep, wake and end as their sleep policies say; it does
    // nothing while no VM or hosting offer runs.
    let _sleep_watch = ai_api::offers::watch_sleep(offers.clone());
    let new_fetcher = |dir: PathBuf| -> Result<Fetcher, String> {
        let mut f = Fetcher::new(dir, cfg.reserve_bytes())
            .map_err(|e| e.to_string())?
            .with_connections(cfg.download_connections);
        if let Some(backing_off) = guard.as_ref().and_then(GuardRuntime::backing_off) {
            f = f.with_pause(backing_off);
        }
        Ok(f)
    };
    let downloads = Arc::new(Semaphore::new(cfg.parallel_downloads));
    // The territory the page set, over the config's.
    let page_territory = ai_api::setup::load_territory(&data).unwrap_or_else(|e| {
        log::error!("{e}; the config's territory holds until the page sets one again");
        None
    });
    let registry = match cfg.registry_settings() {
        Some(settings) => {
            let mut settings = settings?;
            if let Some(codes) = page_territory {
                settings.territory = codes;
            }
            let fetcher = new_fetcher(ai_api::registry::files_dir(&data))?
                .with_segment_min_bytes(ai_api::registry::GATEWAY_SEGMENT_MIN_BYTES);
            let fetcher = Arc::new(fetcher);
            let territory = match settings.territory.as_slice() {
                [] => "no territory; models whose licenses exclude territories get a warning".to_string(),
                codes => format!("the territory {}", codes.join(", ")),
            };
            let registry = Registry::new(settings, fetcher, downloads.clone())?;
            log::info!(
                "the model registry's index is {}; its licenses are checked against {territory}",
                registry.index_name()
            );
            Some(Arc::new(registry))
        }
        None => None,
    };
    offers.set_registry(registry.clone());
    if crate::offers::guest_wanted(&cfg.offers) {
        match ai_api::guest::GuestPin::this_build() {
            Ok(pin) => {
                let fetcher = new_fetcher(ai_api::guest::download_dir(&data))?
                    .with_segment_min_bytes(ai_api::registry::GATEWAY_SEGMENT_MIN_BYTES);
                let guest = ai_api::guest::Guest::new(pin, &data, fetcher);
                let p = guest.pin();
                log::info!(
                    "sessions boot the Linux guest {}, SHA-256 {}, CID {}: {}",
                    p.archive.name,
                    p.archive.sha256,
                    p.archive_cid,
                    if guest.ready().is_some() { "on this computer" } else { "not downloaded yet" }
                );
                guest.remove_old();
                offers.set_guest(Some(Arc::new(guest)));
            }
            Err(e) => log::warn!("{e}; sessions can't start here"),
        }
    }
    let machine = ai_probe::probe();
    let engines_refused = ai_probe::engines_cant_run(&machine);
    if let Some(why) = &engines_refused {
        log::warn!(
            "{why}, so the service starts no engine and runs no model here; models from other companies, \
             added in the page's Settings, and IPFS still work"
        );
    }
    offers.set_engines_refused(engines_refused.clone());
    match machine.model_budget() {
        Some(b) => log::info!(
            "the models served at once may take about {} of memory together; one that doesn't fit isn't started",
            ai_models::gb(b.bytes)
        ),
        None => log::warn!("the probe read no memory, so served models start without a check that they fit"),
    }
    let bins = cfg.bins();
    let nvidia_gpus = inference::nvidia_gpus(&machine);
    // vLLM serves only on Linux with an NVIDIA GPU, and MLX on a Mac with
    // Apple silicon and macOS 14 or later.
    let vllm = bins.vllm.as_ref().filter(|_| cfg!(target_os = "linux") && !nvidia_gpus.is_empty());
    let mlx = bins.mlx.as_ref().filter(|_| ai_engines::launch::mlx_missing().is_none());
    offers.set_engines(
        [
            (ai_types::Engine::LlamaCpp, bins.llama_server.as_ref()),
            (ai_types::Engine::WhisperCpp, bins.whisper_server.as_ref()),
            (ai_types::Engine::StableDiffusionCpp, bins.sd_server.as_ref()),
            (ai_types::Engine::Vllm, vllm),
            (ai_types::Engine::Mlx, mlx),
        ]
        .into_iter()
        .filter_map(|(engine, bin)| bin.map(|_| engine))
        .collect(),
    );
    let inference = Inference::new(
        &cfg.serve,
        Setup {
            engines: engines.clone(),
            catalog: catalog.clone(),
            registry,
            offers: offers.clone(),
            served: Served::load(&data),
            fetcher: Arc::new(new_fetcher(data.join("models"))?),
            downloads,
            bins: cfg.bins(),
            run_dir: data.join("run").join("engines"),
            halving: guard.as_ref().and_then(GuardRuntime::halving),
            memory_bytes: machine.memory_bytes,
            gpu_bytes: machine
                .gpus
                .iter()
                .find(|g| g.vendor == ai_types::GpuVendor::Apple)
                .map_or(0, |g| g.memory_bytes),
            nvidia_gpus,
            engines_refused,
            fit: Fit::new(&machine),
            pytorch: cfg.pytorch(),
            speed: cfg.speed,
            device: ai_engines::speed::Device::of(
                machine.os == ai_types::Os::Macos,
                machine.os == ai_types::Os::Windows,
                machine.gpus.iter().filter(|g| g.vendor == ai_types::GpuVendor::Nvidia).count(),
            ),
        },
    );

    // A service that starts while the installer runs checks the same lock
    // before either listener opens, even if the update client cannot start.
    let here = update::install::detect(&std::env::current_exe().unwrap_or_default());
    if let Some(dir) = &here.updater_dir {
        engines.activity().drain_for_update(&dir.join("shown").join(ai_releases::records::ADMISSION_LOCK), true);
    }
    let token = ai_api::new_owner_token();
    let api_mode = match cfg.mode {
        Mode::Local => ai_api::Mode::Local,
        Mode::Gateway => ai_api::Mode::Gateway,
    };
    let state =
        ApiState::with_offers(engines.clone(), store, token.clone(), api_mode, offers.clone(), Some(data.clone()))?;
    // Drafts name this network even while it is off, so the page can link
    // the computer before it joins.
    state.set_configured_network(ai_net::NetworkId::new(&cfg.network.name).map_err(|e| format!("network.name: {e}"))?);
    state.set_network_in_page(cfg.network.show_in_page);
    state.loras.set_disk_reserve(cfg.reserve_bytes());
    state.metrics.set_settings(cfg.metrics.settings());
    state.metrics.set_fit(Some(Arc::new(fit::FitRoom { fit: inference.fit(), engines: engines.clone() })));
    if cfg.metrics.enabled {
        log::info!(
            "metrics at GET /metrics on the local port, {}",
            if cfg.metrics.without_key { "to any program on this computer" } else { "with a key" }
        );
    }
    // The closed models' lists, read by themselves about a minute from now
    // and then about once a day.
    let upstream_reads = state.upstreams.spawn_reads();
    let chain_reads = chain::start(&cfg.chain, &state)?;
    // Founder-run champions wake on their schedules once their founders
    // unlock them in the page.
    let champion_wakes = ai_api::champions::spawn(&state);
    let port = match cfg.port {
        Some(p) => p,
        None => ai_api::local_port(&data).map_err(|e| format!("cannot keep a port in ui/port.json: {e}"))?,
    };
    let local = ai_api::serve_local(state.clone(), port)
        .await
        .map_err(|e| format!("cannot listen on 127.0.0.1:{port}: {e}"))?;
    let gateway = match cfg.listen {
        Some(addr) => Some(
            ai_api::serve_gateway(state.clone(), addr).await.map_err(|e| format!("cannot listen on {addr}: {e}"))?,
        ),
        None => None,
    };
    // Once the API listens, so a service that can't start leaves no Kubo
    // or session network behind.
    let offer_runtime = OfferRuntime::start(&cfg.offers, inference, &data, offers);
    let network = match network_switch::Switch::start(
        &cfg.network,
        data.clone(),
        engines.clone(),
        &catalog,
        &cfg.serve,
        cfg.registry.is_some(),
        state.clone(),
        // The chain's provider records, while [chain] is on.
        state.chain().map(|c| c as Arc<dyn ai_net::ProviderSource>).into_iter().collect(),
    )
    .await
    {
        Ok(n) => n,
        Err(e) => {
            local.stop().await;
            offer_runtime.stop().await;
            engines.shutdown().await;
            return Err(format!("the network: {e}"));
        }
    };
    let updates = start_updates(&cfg, &data, &engines, &state, here).await;
    let url = format!("http://127.0.0.1:{}", local.port);
    let info = ApiInfo { url: url.clone(), token, pid: std::process::id(), api: ai_api::discovery::API_VERSION };
    let info_path = ai_api::write_api_info(&data, &info).map_err(|e| format!("cannot write run/api.json: {e}"))?;
    log::info!("API at {url}/v1; the owner token is in {}", info_path.display());
    // The link itself never goes to the log, which other programs may read.
    match ai_api::write_login_file(&data, &ai_api::new_login_url(&state, local.port)) {
        Ok(p) => log::info!(
            "a one-time link that signs a browser in to the page is in {}; it works once, within 24 hours. 6529-ai-cli open makes a new one",
            p.display()
        ),
        Err(e) => log::warn!("cannot write run/login-url: {e}; 6529-ai-cli open makes a sign-in link"),
    }

    wait_for_signal().await;
    log::info!("stopping");
    upstream_reads.abort();
    champion_wakes.abort();
    if let Some(c) = chain_reads {
        c.abort();
    }
    state.set_chain(None);
    state.set_update_desk(None);
    drop(updates);
    ai_api::remove_api_info(&data);
    if let Some(g) = gateway {
        g.stop().await;
    }
    local.stop().await;
    // The offers first, so a session whose connections leave through
    // another provider closes its tunnel there while the network is up.
    offer_runtime.stop().await;
    network.stop().await;
    engines.shutdown().await;
    if let Some(g) = guard {
        g.stop().await;
    }
    log::info!("stopped");
    Ok(())
}

/// The release check and automatic updates (docs/updates.md). The check
/// goes through a Tor client of its own, with its state in `update/tor/`,
/// unless `[network] transport = "direct"`.
async fn start_updates(
    cfg: &Config,
    data: &std::path::Path,
    engines: &Engines,
    state: &Arc<ApiState>,
    here: update::install::Here,
) -> Option<Arc<update::Updates>> {
    let route = if cfg.network.transport() == ai_net::Transport::Direct {
        update::http::Route::Direct
    } else {
        let settings = ai_net::tor::TorSettings::in_dir(data.join("update").join("tor")).checked_from(data);
        match ai_net::tor::Tor::new(&settings) {
            Ok(t) => update::http::Route::Tor(t),
            Err(e) => {
                log::warn!("update: the Tor client for updates can't start ({e}); 6529 AI doesn't check for updates until it can");
                return None;
            }
        }
    };
    log::info!(
        "update: checks {} through {}{}",
        cfg.update.url,
        route.name(),
        match here.install {
            Some(i) => format!("; this install updates by itself ({})", i.as_str()),
            None => "; this install updates by hand".to_string(),
        }
    );
    match update::Updates::new(
        data.to_path_buf(),
        cfg.update.clone(),
        here,
        route,
        engines.clone(),
        state.offers.clone(),
    ) {
        Ok(u) => {
            state.set_update_desk(Some(u.clone()));
            u.spawn();
            Some(u)
        }
        Err(e) => {
            log::warn!("update: the release check can't start: {e}");
            None
        }
    }
}

fn mode_name(m: Mode) -> &'static str {
    match m {
        Mode::Local => "local",
        Mode::Gateway => "gateway",
    }
}

pub(crate) async fn wait_for_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        match signal(SignalKind::terminate()) {
            Ok(mut term) => {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = term.recv() => {}
                }
            }
            Err(e) => {
                log::warn!("cannot watch for SIGTERM: {e}");
                let _ = tokio::signal::ctrl_c().await;
            }
        }
    }
    #[cfg(windows)]
    {
        use tokio::signal::windows;
        // Closing the console window or shutting Windows down gives a few
        // seconds; stopping the engines fits in them.
        match (windows::ctrl_close(), windows::ctrl_shutdown(), windows::ctrl_break()) {
            (Ok(mut close), Ok(mut shutdown), Ok(mut brk)) => {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = close.recv() => {}
                    _ = shutdown.recv() => {}
                    _ = brk.recv() => {}
                }
            }
            _ => {
                let _ = tokio::signal::ctrl_c().await;
            }
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}
