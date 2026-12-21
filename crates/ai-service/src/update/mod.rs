//! The release check and automatic updates, the service's side
//! (`docs/updates.md`, sections 4 to 7).
//!
//! The service fetches 6529's signed list through its own Tor client for
//! updates, or direct, keeps the newest list that verifies, tells the page
//! what it says, downloads a newer release's file for this computer after
//! a random wait, and answers the updater's question about the safe gap.
//! It installs nothing: the updater, a separate program the system runs,
//! does (`ai-cli`'s `updater`).

pub mod download;
pub mod http;
pub mod install;
pub mod store;
pub mod view;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

use ai_api::update::{DeskFuture, UpdateDesk, UpdateView};
use ai_releases::records::{self, Gap, GapKind, ModelState, Ready, Settings, UpdaterResult, UpdaterStatus};
use ai_releases::{assess, words, Build, Held, PqCheck};
use serde::Deserialize;
use tokio::sync::Notify;

use download::{Dl, Purpose, Target};
use install::Here;
use store::{AutoRecord, SeenRecord};

/// `[update]` in the config.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateConfig {
    /// Fetch the list.
    #[serde(default = "yes")]
    pub check: bool,
    /// Download and install newer releases by themselves.
    #[serde(default = "yes")]
    pub auto: bool,
    /// Where the list is.
    #[serde(default = "default_url")]
    pub url: String,
    /// The channel this computer follows, in place of the build's.
    #[serde(default)]
    pub channel: Option<String>,
}

fn yes() -> bool {
    true
}

fn default_url() -> String {
    ai_releases::DEFAULT_URL.to_string()
}

impl Default for UpdateConfig {
    fn default() -> Self {
        UpdateConfig { check: true, auto: true, url: default_url(), channel: None }
    }
}

impl UpdateConfig {
    /// The config's rules.
    ///
    /// # Errors
    ///
    /// The first one broken, in a line for the log.
    pub fn check(&self) -> Result<(), String> {
        if !ai_releases::feed_url_ok(&self.url) {
            return Err(format!("[update] url {:?} must be an https:// address", self.url));
        }
        if let Some(c) = &self.channel {
            if c.is_empty() || c.len() > 16 || !c.bytes().all(|b| b.is_ascii_lowercase()) {
                return Err(format!("[update] channel {c:?} must be a short lowercase word, such as test or stable"));
            }
        }
        Ok(())
    }
}

/// Unix seconds now.
pub fn now_unix() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// After an hour without a report, let the updater check the block again.
pub(crate) fn blocked_reason(status: &UpdaterStatus, now: u64) -> Option<&str> {
    now.checked_sub(status.at_unix).filter(|age| *age < 3600)?;
    status.blocked.as_deref()
}

/// A random number from the operating system.
pub fn random_u64() -> u64 {
    let mut b = [0u8; 8];
    let _ = getrandom::fill(&mut b);
    u64::from_le_bytes(b)
}

/// The next check after a good one: a random second of the next hour.
pub fn next_hour_slot(now: u64, pick: u64) -> u64 {
    now - now % 3600 + 3600 + pick % 3600
}

/// The next check after `failures` failed ones in a row: 5 to 15 minutes
/// for the first three, then the next hour's slot.
pub fn next_after_failure(now: u64, failures: u32, pick: u64) -> u64 {
    if failures <= 3 {
        now + 300 + pick % 601
    } else {
        next_hour_slot(now, pick)
    }
}

/// Says in the log, when a new list is held, which key co-signed it
/// (`ai_releases::pq`). A list is held only once its co-signature verifies
/// with `keys` (`docs/updates.md`, section 3.5).
fn pq_said(held: &Held, keys: &[ai_releases::PqKey<'_>]) {
    log::info!("update: release list {}: {}", held.feed.sequence, ai_releases::pq::check(&held.json, keys).words());
}

/// How many notes files a round fetches at most.
const NOTES_PER_ROUND: usize = 8;

/// The running release's own file comes within this time of the first
/// list naming it the newest, as the validator's Setup.exe does. A
/// test-feed build takes 5 minutes, so the end to end test needn't wait.
pub(crate) const WAY_BACK_SPREAD_SECS: u64 = if cfg!(feature = "test-feed") { 300 } else { 6 * 3600 };

/// The service's state of the release check.
pub(crate) struct State {
    pub held: Option<Held>,
    pub checked: Option<u64>,
    pub error: Option<String>,
    pub failures: u32,
    pub next_check: u64,
    pub settings: Settings,
    pub auto: Option<AutoRecord>,
    pub dl: Dl,
    pub way_back: Dl,
    pub seen: SeenRecord,
    pub notes: BTreeMap<String, String>,
    /// Update now applies only to the file the person chose.
    pub now_asked: Option<Target>,
    pub stop_gen: u64,
}

/// The release check and automatic updates, shared by the service's tasks
/// and the API.
pub struct Updates {
    pub(crate) data: PathBuf,
    pub(crate) version: String,
    pub(crate) cfg: UpdateConfig,
    pub(crate) here: Here,
    pub(crate) client: http::Client,
    pub(crate) engines: ai_engines::Engines,
    offers: Arc<ai_api::Offers>,
    /// The keys a list is checked with: [`ai_releases::TRUSTED`].
    pub(crate) keys: ai_releases::Trust<'static>,
    started: u64,
    started_mono: Instant,
    st: Mutex<State>,
    wake: Notify,
}

impl Updates {
    /// The release check for the service whose data folder is `data`.
    /// `route` says how it fetches: through the Tor client for updates, or
    /// direct.
    ///
    /// # Errors
    ///
    /// The system's certificate check can't start.
    pub fn new(
        data: PathBuf,
        cfg: UpdateConfig,
        here: Here,
        route: http::Route,
        engines: ai_engines::Engines,
        offers: Arc<ai_api::Offers>,
    ) -> Result<Arc<Updates>, String> {
        let now = now_unix();
        let settings: Settings = store::read_json(&store::settings_path(&data)).unwrap_or_default();
        let auto: Option<AutoRecord> = store::read_json(&store::auto_path(&data));
        let mut seen: SeenRecord = store::read_json(&store::seen_path(&data)).unwrap_or_default();
        let version = env!("CARGO_PKG_VERSION").to_string();
        // What's new shows once, after the running release changed.
        if seen.ran.as_deref() != Some(version.as_str()) {
            if seen.ran.is_some() {
                seen.whats_new = Some(version.clone());
            }
            seen.ran = Some(version.clone());
            if let Err(e) = store::write_json(&store::seen_path(&data), &seen) {
                log::warn!("update: couldn't keep update/seen.json: {e}");
            }
        }
        let u = Updates {
            client: http::Client::new(route)?,
            data,
            version,
            cfg,
            here,
            engines,
            offers,
            keys: ai_releases::TRUSTED,
            started: now,
            started_mono: Instant::now(),
            st: Mutex::new(State {
                held: None,
                checked: None,
                error: None,
                failures: 0,
                next_check: now + 15 + random_u64() % 61,
                settings,
                auto,
                dl: Dl::Idle,
                way_back: Dl::Idle,
                seen,
                notes: BTreeMap::new(),
                now_asked: None,
                stop_gen: 0,
            }),
            wake: Notify::new(),
        };
        u.load_held();
        u.load_notes();
        u.tidy_after_update();
        Ok(Arc::new(u))
    }

    pub(crate) fn lock(&self) -> MutexGuard<'_, State> {
        self.st.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Check and auto, in force.
    pub(crate) fn switches(&self) -> (bool, bool) {
        records::in_force(self.cfg.check, self.cfg.auto, self.lock().settings)
    }

    /// Seconds the service has run.
    pub(crate) fn uptime(&self) -> u64 {
        self.started_mono.elapsed().as_secs()
    }

    fn load_held(&self) {
        let path = store::envelope_path(&self.data);
        let Ok(bytes) = std::fs::read(&path) else { return };
        match Held::from_envelope(&bytes, self.keys) {
            Ok(h) if records::list_in_future(h.feed.published_unix(), now_unix()) => {
                log::warn!("update: {}", words::LIST_IN_FUTURE);
            }
            Ok(h) => {
                log::info!(
                    "update: holds the release list of sequence {}, published {}",
                    h.feed.sequence,
                    h.feed.published
                );
                self.lock().held = Some(h);
            }
            // A list kept before co-signing began, with the ECDSA signature
            // alone, or one co-signed by a key this release doesn't know: it
            // holds no list until a check brings a co-signed one, as when
            // the list is unreachable (docs/updates.md, section 3.5).
            Err(e @ ai_releases::Error::Cosignature(PqCheck::Absent | PqCheck::Unknown)) => {
                log::info!(
                    "update: the release list kept in {} isn't held: {e}; the next check fetches a co-signed one",
                    path.display()
                );
            }
            // A co-signature that fails, or can't be read, under a valid
            // ECDSA signature: 6529's list producer checks the co-signature
            // before it signs, so the file changed after it was kept, or the
            // list key signed what it shouldn't have.
            Err(e @ ai_releases::Error::Cosignature(_)) => {
                log::warn!(
                    "update: the release list kept in {} isn't held: {e}; the next check fetches a co-signed one",
                    path.display()
                );
            }
            Err(e) => {
                log::warn!("update: the release list kept in {} doesn't verify: {e}", path.display());
                self.lock().error = Some(format!("the release list kept on this computer doesn't verify: {e}"));
            }
        }
    }

    fn load_notes(&self) {
        let held = self.lock().held.clone();
        let Some(held) = held else { return };
        let mut notes = BTreeMap::new();
        for r in &held.feed.releases {
            if let Some(f) = ai_releases::notes::notes_file(r) {
                let p = store::notes_dir(&self.data).join(format!("{}.md", r.version));
                if let Ok(bytes) = std::fs::read(&p) {
                    if bytes.len() as u64 == f.size && ai_releases::sha256_hex(&bytes) == f.sha256 {
                        if let Ok(t) = ai_releases::notes::check(&bytes) {
                            notes.insert(r.version.clone(), t.to_string());
                        }
                    }
                }
            }
        }
        self.lock().notes = notes;
    }

    /// Once the release the updater installed runs, its download goes.
    fn tidy_after_update(&self) {
        let ready: Option<Ready> = store::read_json(&store::ready_path(&self.data));
        if let Some(r) = ready {
            let installed = ai_releases::Version::parse(&r.version)
                .ok()
                .zip(ai_releases::Version::parse(&self.version).ok())
                .is_some_and(|(r, me)| r <= me);
            if installed {
                let _ = std::fs::remove_file(store::ready_path(&self.data));
                let _ = std::fs::remove_dir_all(store::download_dir(&self.data));
                let _ = std::fs::remove_file(store::now_mark(&self.data));
                log::info!("update: {} runs; its download is removed", self.version);
            }
        }
    }

    /// The updater's status and last result, from its folder.
    pub(crate) fn updater_files(&self) -> (Option<UpdaterStatus>, Option<UpdaterResult>) {
        let Some(dir) = &self.here.updater_dir else { return (None, None) };
        let shown = dir.join("shown");
        (store::read_json(&shown.join("status.json")), store::read_json(&shown.join("result.json")))
    }

    /// Starts the check's task. It runs until the service stops.
    pub fn spawn(self: &Arc<Self>) {
        let me = self.clone();
        tokio::spawn(async move { me.run().await });
    }

    async fn run(self: Arc<Self>) {
        loop {
            let now = now_unix();
            let due = self.lock().next_check;
            let (check, _) = self.switches();
            if check && now >= due {
                self.check_round().await;
            }
            self.auto_tick();
            let wait = self.lock().next_check.saturating_sub(now_unix()).clamp(1, 20);
            tokio::select! {
                _ = tokio::time::sleep(std::time::Duration::from_secs(wait)) => {}
                _ = self.wake.notified() => {}
            }
        }
    }

    /// One check, then the notes of the releases offered.
    async fn check_round(self: &Arc<Self>) {
        let result = self.check_once().await;
        let now = now_unix();
        {
            let mut st = self.lock();
            match &result {
                Ok(()) => {
                    st.failures = 0;
                    st.error = None;
                    st.checked = Some(now);
                    st.next_check = next_hour_slot(now, random_u64());
                }
                Err(e) => {
                    st.failures += 1;
                    st.error = Some(e.clone());
                    st.next_check = next_after_failure(now, st.failures, random_u64());
                }
            }
        }
        match result {
            Ok(()) => {
                log::info!("update: checked the release list");
                self.notes_round().await;
            }
            // A quiet line: the service works on without it.
            Err(e) => log::info!("update: couldn't check for updates: {e}"),
        }
    }

    /// Fetches the list and its signature, and keeps the list when it
    /// verifies and its sequence is no lower than the one held.
    async fn check_once(&self) -> Result<(), String> {
        let url = self.cfg.url.clone();
        let mut pair = None;
        for attempt in 0..3 {
            let fresh = attempt > 0;
            let tag = if fresh { format!("?r={}", random_u64() % 1_000_000_000) } else { String::new() };
            let (json, a) = self.client.get_small(&format!("{url}{tag}"), ai_releases::MAX_FEED_BYTES, fresh).await?;
            let (sig, b) = self.client.get_small(&format!("{url}.sig{tag}"), ai_releases::MAX_SIG_BYTES, fresh).await?;
            if a == b {
                pair = Some((json, sig));
                break;
            }
            log::info!("update: the release list and its signature came from two publishes; fetching both again");
        }
        let (json, sig) = pair.ok_or("the release list is being published; the next check takes it")?;
        let held = Held::verify(&json, &sig, self.keys).map_err(|e| format!("the release list at {url}: {e}"))?;
        self.take(held)
    }

    /// Keeps `held` when it is at least as new as the list held.
    pub(crate) fn take(&self, held: Held) -> Result<(), String> {
        if records::list_in_future(held.feed.published_unix(), now_unix()) {
            return Err(words::LIST_IN_FUTURE.into());
        }
        let mut st = self.lock();
        if let Some(h) = &st.held {
            if held.feed.sequence < h.feed.sequence {
                return Err(format!(
                    "the release list at {} is older than the one 6529 AI holds (sequence {} below {})",
                    self.cfg.url, held.feed.sequence, h.feed.sequence
                ));
            }
            if held.feed.sequence == h.feed.sequence {
                if held.feed != h.feed {
                    return Err("two different release lists have the same sequence".into());
                }
                return Ok(());
            }
        }
        if let Err(e) = store::write_atomic(&store::envelope_path(&self.data), &held.envelope()) {
            log::warn!("update: couldn't keep the release list: {e}");
            pq_said(&held, self.keys.pq);
            st.held = Some(held);
            return Err(format!(
                "the newest release list couldn't be saved in {} ({e}); after a restart 6529 AI holds the one saved \
                 before",
                store::dir(&self.data).display()
            ));
        }
        log::info!(
            "update: holds the release list of sequence {}, published {}",
            held.feed.sequence,
            held.feed.published
        );
        pq_said(&held, self.keys.pq);
        st.held = Some(held);
        Ok(())
    }

    /// Fetches the missing notes of the releases offered, newest first.
    async fn notes_round(&self) {
        let (held, have) = {
            let st = self.lock();
            (st.held.clone(), st.notes.keys().cloned().collect::<Vec<_>>())
        };
        let Some(held) = held else { return };
        let channel = ai_releases::assess::channel_of(Some(&held.feed), &self.build());
        let want: Vec<_> = ai_releases::assess::offered(&held.feed, &channel)
            .into_iter()
            .filter(|r| !have.contains(&r.version))
            .filter_map(|r| ai_releases::notes::notes_file(r).map(|f| (r.version.clone(), f.clone())))
            .take(NOTES_PER_ROUND)
            .collect();
        for (version, f) in want {
            if !self.switches().0 {
                return;
            }
            let url = ai_releases::file_url(&self.cfg.url, &version, &f.name);
            let fetched = self.client.get_small(&url, f.size as usize, false).await;
            match fetched {
                Ok((bytes, _)) if bytes.len() as u64 == f.size && ai_releases::sha256_hex(&bytes) == f.sha256 => {
                    match ai_releases::notes::check(&bytes) {
                        Ok(text) => {
                            let text = text.to_string();
                            let p = store::notes_dir(&self.data).join(format!("{version}.md"));
                            if let Err(e) = store::write_atomic(&p, &bytes) {
                                log::info!("update: couldn't keep the notes of {version}: {e}");
                            }
                            self.lock().notes.insert(version, text);
                        }
                        Err(e) => log::info!("update: the notes of {version} are refused: {e}"),
                    }
                }
                Ok(_) => log::info!("update: the notes of {version} don't match the list"),
                Err(e) => log::info!("update: couldn't fetch the notes of {version}: {e}"),
            }
        }
    }

    pub(crate) fn build(&self) -> Build<'_> {
        Build { version: &self.version, channel: self.cfg.channel.as_deref() }
    }

    /// The release this install would update to by itself now, if any.
    pub(crate) fn target(&self) -> Option<(Target, bool)> {
        self.target_for(&self.lock())
    }

    fn target_for(&self, st: &State) -> Option<(Target, bool)> {
        let held = st.held.as_ref()?;
        let a = assess(&held.feed, &self.build());
        let latest = a.latest.as_ref().filter(|_| a.newer)?;
        if !ai_releases::may_install(&held.feed, &latest.version) {
            return None;
        }
        let name = self.here.file_name(&latest.version)?;
        let f = latest.file(&name)?;
        Some((
            Target { version: latest.version.clone(), name: f.name.clone(), size: f.size, sha256: f.sha256.clone() },
            a.is_urgent(),
        ))
    }

    /// The running release's own file, for going back, while the list held
    /// names this release the newest: 6529.io serves the newest release's
    /// files alone.
    fn way_back_target(&self) -> Option<Target> {
        if !self.here.keeps_way_back() {
            return None;
        }
        let st = self.lock();
        let feed = &st.held.as_ref()?.feed;
        let a = assess(feed, &self.build());
        if a.newer || a.latest.as_ref().is_none_or(|l| l.version != self.version) {
            return None;
        }
        let r = feed.release(&self.version)?;
        let name = self.here.file_name(&self.version)?;
        let f = r.file(&name)?;
        Some(Target { version: r.version.clone(), name: f.name.clone(), size: f.size, sha256: f.sha256.clone() })
    }

    /// Whether the updater refuses this file of this release.
    fn refused_by_updater(&self, t: &Target) -> bool {
        let (status, _) = self.updater_files();
        status.and_then(|s| s.refused).is_some_and(|r| {
            r.version == t.version
                && r.sha256.as_deref().is_none_or(|s| s == t.sha256)
                && matches!(r.outcome, records::Outcome::Failed | records::Outcome::RolledBack)
        })
    }

    /// Starts, keeps or stops the automatic download.
    fn auto_tick(self: &Arc<Self>) {
        let now = now_unix();
        let (check, auto) = self.switches();
        let by_itself = check && auto && self.here.install.is_some() && self.here.blocked.is_none();
        if !by_itself {
            self.stop_downloads("automatic updates are off");
            return;
        }
        let (target, now_asked) = {
            let mut st = self.lock();
            let target = self.target_for(&st);
            if st.now_asked.as_ref() != target.as_ref().map(|(t, _)| t) {
                st.now_asked = None;
            }
            (target, st.now_asked.is_some())
        };
        match target {
            Some((t, urgent)) if now_asked || !self.refused_by_updater(&t) => {
                let rec = {
                    let mut st = self.lock();
                    let keep = st.auto.as_ref().is_some_and(|r| r.version == t.version);
                    if !keep {
                        let at = records::download_at(now, urgent, random_u64());
                        st.auto = Some(AutoRecord {
                            version: t.version.clone(),
                            sha256: t.sha256.clone(),
                            first_seen: now,
                            download_at: at,
                            ..Default::default()
                        });
                    } else if let Some(r) = st.auto.as_mut() {
                        // A list naming another file for the release: the
                        // failures were of the file before, and count again.
                        if r.sha256 != t.sha256 {
                            r.sha256 = t.sha256.clone();
                            r.failures = 0;
                            r.retry_at = 0;
                            r.failed = None;
                        }
                        // An urgent release listed later shortens the wait.
                        if urgent {
                            let cap = records::after_vote_window(now + random_u64() % 1801);
                            if r.download_at > cap {
                                r.download_at = cap;
                            }
                        }
                    }
                    st.auto.clone()
                };
                if let Some(rec) = &rec {
                    if let Err(e) = store::write_json(&store::auto_path(&self.data), rec) {
                        log::info!("update: couldn't keep update/auto.json: {e}");
                    }
                }
                let Some(rec) = rec else { return };
                if rec.failed.is_some() && !now_asked {
                    return;
                }
                let due = now_asked || (now >= rec.download_at && now >= rec.retry_at && !records::in_vote_window(now));
                if records::in_vote_window(now) && !now_asked {
                    self.stop_downloads("the validator's vote window");
                }
                if due {
                    self.start_download(t, Purpose::Update);
                }
            }
            _ => {
                let held = {
                    let mut st = self.lock();
                    st.auto = None;
                    st.held.is_some()
                };
                let _ = std::fs::remove_file(store::auto_path(&self.data));
                // Nothing installs by itself: a download kept for a release
                // the list no longer offers, or the updater refused, goes.
                if held && store::ready_path(&self.data).exists() {
                    let _ = std::fs::remove_file(store::ready_path(&self.data));
                    let _ = std::fs::remove_dir_all(store::download_dir(&self.data));
                    let _ = std::fs::remove_file(store::now_mark(&self.data));
                    let mut st = self.lock();
                    if matches!(st.dl, Dl::Ready { .. }) {
                        st.dl = Dl::Idle;
                    }
                    log::info!("update: the download kept for a release that won't install by itself is removed");
                }
                self.way_back_tick(now);
            }
        }
    }

    /// The running release's own file, for going back: downloaded once,
    /// at a random time within [`WAY_BACK_SPREAD_SECS`] of the first list
    /// that names it the newest, and never in the vote window. A newer
    /// release listed before then leaves this release with no way back.
    pub(crate) fn way_back_tick(self: &Arc<Self>, now: u64) {
        let Some(t) = self.way_back_target() else { return };
        let have: Option<records::WayBack> = store::read_json(&store::way_back_dir(&self.data).join("way-back.json"));
        if have.is_some_and(|w| w.version == t.version && w.sha256 == t.sha256) {
            return;
        }
        let path = store::way_back_plan_path(&self.data);
        let plan = match store::read_json::<store::WayBackPlan>(&path) {
            Some(p) if p.version == t.version && p.sha256 == t.sha256 => p,
            _ => {
                let p = store::WayBackPlan {
                    version: t.version.clone(),
                    sha256: t.sha256.clone(),
                    at: records::after_vote_window(now + random_u64() % (WAY_BACK_SPREAD_SECS + 1)),
                };
                if let Err(e) = store::write_json(&path, &p) {
                    log::info!("update: couldn't keep {}: {e}", path.display());
                }
                p
            }
        };
        if now >= plan.at && !records::in_vote_window(now) {
            self.start_download(t, Purpose::WayBack);
        }
    }

    fn stop_downloads(&self, why: &str) {
        let mut st = self.lock();
        let running = matches!(st.dl, Dl::Downloading { .. }) || matches!(st.way_back, Dl::Downloading { .. });
        if running {
            st.stop_gen += 1;
            log::info!("update: a download stops for now: {why}; its part is kept");
        }
    }

    /// The safe gap (`docs/updates.md`, section 7.2).
    pub fn gap_now(&self) -> Gap {
        let now = now_unix();
        let activity = self.engines.activity();
        let handles = self.engines.handles();
        let models: Vec<ModelState> = handles
            .iter()
            .map(|h| ModelState { model: h.model_id.clone(), state: h.state().as_str().to_string() })
            .collect();
        let starting = handles.iter().any(|h| {
            matches!(
                h.state(),
                ai_engines::EngineState::Preparing
                    | ai_engines::EngineState::Starting
                    | ai_engines::EngineState::Restarting
            )
        });
        let in_flight = activity.in_flight();
        let last = activity.last_start();
        let (gap, why) = if in_flight > 0 {
            (GapKind::Busy, Some(format!("{in_flight} request(s) in flight")))
        } else if self.offers.host().is_some_and(|host| host.has_active_sessions()) {
            (GapKind::Busy, Some("a VM or hosting session is starting or running".into()))
        } else if starting {
            (GapKind::Busy, Some(records::MODEL_STARTING.into()))
        } else if last > 0 && now.saturating_sub(last) < records::QUIET_SECS {
            (GapKind::Idle, Some("a request started within the last 5 minutes".to_string()))
        } else {
            (GapKind::Safe, None)
        };
        Gap {
            version: self.version.clone(),
            pid: std::process::id(),
            gap,
            why,
            models,
            now_unix: now,
            started_unix: self.started,
        }
    }
}

impl UpdateDesk for Updates {
    fn view(&self) -> UpdateView {
        view::compose(self)
    }

    fn check_now(&self) -> DeskFuture<'_, UpdateView> {
        Box::pin(async move {
            let result = self.check_once().await;
            let now = now_unix();
            {
                let mut st = self.lock();
                match result {
                    Ok(()) => {
                        st.error = None;
                        st.failures = 0;
                        st.checked = Some(now);
                    }
                    Err(e) => st.error = Some(e),
                }
            }
            self.notes_round().await;
            self.wake.notify_one();
            view::compose(self)
        })
    }

    fn set(&self, check: Option<bool>, auto: Option<bool>) -> Result<UpdateView, String> {
        {
            let mut st = self.lock();
            let mut s = st.settings;
            if let Some(c) = check {
                s.check = Some(c);
            }
            if let Some(a) = auto {
                s.auto = Some(a);
            }
            let enabled = |settings| records::in_force(self.cfg.check, self.cfg.auto, settings) == (true, true);
            if enabled(s) && !enabled(st.settings) {
                self.cancel_now()?;
            }
            store::write_json(&store::settings_path(&self.data), &s)
                .map_err(|e| format!("couldn't keep the setting in update.json: {e}"))?;
            st.settings = s;
            if !enabled(s) {
                st.now_asked = None;
                if let Err(e) = self.cancel_now() {
                    log::warn!("update: {e}");
                }
            }
        }
        log::info!("update: settings: check {:?}, auto {:?}", check, auto);
        let (c, a) = self.switches();
        if !(c && a) {
            self.stop_downloads("automatic updates were turned off");
        }
        if c {
            // Turning the check on checks soon.
            let mut st = self.lock();
            if st.checked.is_none() {
                st.next_check = st.next_check.min(now_unix() + 5);
            }
        }
        self.wake.notify_one();
        Ok(view::compose(self))
    }

    fn update_now(&self) -> Result<UpdateView, String> {
        if self.here.install.is_none() {
            return Err(ai_releases::words::BY_HAND_INSTALL.into());
        }
        if let Some(b) = &self.here.blocked {
            return Err(ai_releases::words::cant_install(b));
        }
        let now = now_unix();
        if let Some(why) = self.updater_files().0.as_ref().and_then(|s| blocked_reason(s, now)) {
            return Err(words::cant_install(why));
        }
        let Some((t, _)) = self.target() else {
            return Err("No newer release to install here.".into());
        };
        if self.refused_by_updater(&t) {
            return Err(ai_releases::words::refused(records::Outcome::Failed, &t.version));
        }
        {
            let mut st = self.lock();
            let (check, auto) = records::in_force(self.cfg.check, self.cfg.auto, st.settings);
            if !check {
                return Err(words::CHECK_OFF.into());
            }
            if !auto {
                return Err(words::AUTO_OFF.into());
            }
            if let Some(why) = st.held.as_ref().and_then(|h| records::list_time_error(h.feed.published_unix(), now)) {
                return Err(why.into());
            }
            if self.target_for(&st).as_ref().map(|(target, _)| target) != Some(&t) {
                return Err("The update changed. Check again before installing it.".into());
            }
            // Recheck a cached file in the download worker. A damaged
            // file can still have the size and name in ready.json.
            st.now_asked = Some(t.clone());
        }
        log::info!("update: Update now for {}", t.version);
        self.wake.notify_one();
        Ok(view::compose(self))
    }

    fn seen(&self, at_unix: u64) -> UpdateView {
        {
            let mut st = self.lock();
            st.seen.result_at = st.seen.result_at.max(at_unix);
            st.seen.whats_new = None;
            if let Err(e) = store::write_json(&store::seen_path(&self.data), &st.seen) {
                log::info!("update: couldn't keep update/seen.json: {e}");
            }
        }
        view::compose(self)
    }

    fn gap(&self) -> Gap {
        self.gap_now()
    }
}

#[cfg(test)]
mod tests;
