//! The 6529 chain, while it runs on $fake6529, read and written through a
//! validator's chain API: the providers and the model registry from chain
//! state, and the transactions that put this computer's provider record,
//! its serving key and its models there. Off unless the config's `[chain]` turns it
//! on; then [`ChainDesk`] reads the chain every few minutes.
//!
//! | Route | Does |
//! | --- | --- |
//! | `GET /ai/v1/chain` | The chain as read last: its network, rule version and finalized block, which of 6529 AI's operations it runs, and why a read failed |
//! | `GET /ai/v1/chain/providers` | The provider records, newest number first, with their keys, and whether a requester here uses each |
//! | `GET /ai/v1/chain/models` | The model registry's entries, newest number first |
//! | `POST /ai/v1/chain/draft` | `{action, account, model}`: drafts this computer's PROVIDER_REGISTER or PROVIDER_UPDATE (`provider`), the SERVING_GRANT that seats its serving key (`grant`), or a registry model's MODEL_REGISTER (`model`), as typed data for the account's wallet |
//! | `POST /ai/v1/chain/export` | `{action, account, model}` with `action` `provider`, `grant` or `model`: the file another wallet's page, such as 6529.io's, posts the same transaction from (`ai_chain::register::export`) |
//! | `POST /ai/v1/chain/submit` | `{txId, signature}`: the wallet's signature for a draft; sent to the chain when it recovers to the account |
//! | `GET /ai/v1/chain/tx/{txId}` | Where a transaction stands: pending, in a block or final, with its result code |
//!
//! A draft's `action` may also be `claim`, a PENDING_CLAIM of the credits
//! the chain holds for the account, or `transfer` with `{to, amount}`, a
//! BALANCE_TRANSFER of $fake6529. With the stage 1 draft's channels:
//! `open` with `{to, amount, days}` or `{to, amount, hours}`, a CHANNEL_OPEN to a provider's account
//! under this computer's pay key; `collect` with `{channel}`, a
//! CHANNEL_CLAIM of the best voucher held; and `close` with `{channel}`, a
//! CHANNEL_CLOSE_COOP with the close the provider signed. The wallet this
//! computer keeps signs and sends drafts itself ([`crate::chain_wallet`]),
//! and `GET /ai/v1/chain/channels` lists the channels
//! ([`crate::chain_channels`]).
//!
//! Every draft comes from the node's `/v1/draft` and is checked against
//! this computer's own encoding (`ai_chain::register::prepare`), so a wallet
//! signs only bytes this computer built. The desk drafts nothing while the
//! chain's currency is anything but $fake6529.
//!
//! The reads take the chain API's word for every record: the desk doesn't
//! check the records' proofs.

// Handlers return a response either way; see routes.rs.
#![allow(clippy::result_large_err)]

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ai_chain::api::{ChainApi, TxState};
use ai_chain::read::{self, ChainModel, ChainProvider, Listing};
use ai_chain::records;
use ai_chain::register::{self, Prepared, ThisProvider};
use ai_chain::tx::{Body, ModelRegister};
use ai_keys::{hex, provisional, Address, B32};
use ai_net::{Multiaddr, ProviderEntry};
use hyper::body::Incoming;
use hyper::{Request, StatusCode};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::watch;

use crate::reply::{bad_request, error, json, Reply};
use crate::routes::{read_body, Ctx};

/// The chain's line for every amount of its currency on screen.
pub const FAKE6529_LINE: &str = "Test money for fees on the 6529 chain. It is worth nothing and never becomes $6529. \
     When $6529 starts, all $fake6529 is deleted.";

/// The operations of module 0x10 a rule version may run, by what they let
/// this computer do.
const FIRST_CUT: [u16; 3] = [0x1004, 0x1005, 0x1009];
const MODEL_LIST: [u16; 2] = [0x1001, 0x1002];
const CHANNELS: u16 = 0x1010;

/// The most drafts kept for their signatures, and for how long.
const MAX_DRAFTS: usize = 16;
const DRAFT_KEEP_MS: u64 = 3_600_000;

/// `[chain]` as the service checked it.
#[derive(Clone, Debug)]
pub struct ChainSettings {
    /// The chain API's base URL: HTTPS, or plain HTTP to this computer's
    /// loopback.
    pub api: String,
    /// The NETWORK_ID every answer must name, when the config gives one.
    pub network: Option<B32>,
    /// How often the desk reads the chain.
    pub refresh: Duration,
    /// The oldest finalized block, behind this computer's clock, whose
    /// records the desk takes.
    pub max_lag: Duration,
    /// The most fee, in base units, one drafted transaction may name.
    pub max_fee: u128,
    /// The data folder, where the wallet's file is kept.
    pub data_dir: Option<std::path::PathBuf>,
    /// Which clock gives "now" for the chain's times.
    pub clock: ChainClock,
}

/// Which clock gives "now" for the chain's times: a read's freshness, a
/// transaction's validity window, a channel's end date, whether a close has
/// lapsed and when a channel nears its settling.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ChainClock {
    /// This computer's clock, the only one for a live chain, whose block
    /// times follow real time.
    #[default]
    Computer,
    /// The newest block time the node gave, carried forward at the pace
    /// the chain's clock has kept across reads, for a test chain whose
    /// clock runs faster than real time. The service then takes the API's
    /// word for the time; a read's freshness counts in real time.
    Chain,
}

/// With [`ChainClock::Chain`], how far a drafted transaction's validity
/// window may sit from the newest block time: a fast clock moves on
/// between that read and the node's draft. The most of 6 hours and 2 real
/// minutes at the chain's pace.
const CHAIN_CLOCK_SKEW_MS: u64 = 6 * 3_600_000;
const CHAIN_CLOCK_SKEW_REAL_MS: u64 = 120_000;
/// The least real time across which the chain's pace is measured, and
/// how long its measure runs before it starts again from the last read.
const PACE_SPAN_MS: u64 = 30_000;
const PACE_RENEW_MS: u64 = 10 * 60_000;

/// What the desk read last.
#[derive(Default)]
struct Snapshot {
    node: Option<String>,
    rule_version: Option<u32>,
    ops: Vec<u16>,
    currency: Option<B32>,
    network: Option<B32>,
    finalized: Option<ai_chain::api::Read>,
    providers: Option<Listing<ChainProvider>>,
    models: Option<Listing<ChainModel>>,
    /// Unix ms of the last read that succeeded, and the last problem.
    read_ms: u64,
    /// The block time the last status gave, Unix ms by the chain's clock,
    /// and when this computer saw it, by its own.
    newest_ms: u64,
    newest_seen_ms: u64,
    /// The block time the chain's pace is measured from and when it was
    /// seen: the first of this run of reads, moved on to the last read
    /// every 10 minutes. A block time below it, as when a test chain starts
    /// again, starts a new run; a smaller step back, such as a node a block
    /// behind, doesn't.
    pace_from: Option<(u64, u64)>,
    problem: Option<String>,
    /// Why the model registry wasn't read last time, while the providers
    /// were; the last model listing is kept then.
    models_problem: Option<String>,
}

/// Takes a read's model listing into `s`: a new listing, or on a failure
/// the last one kept and the failure noted. `None` when the rule version
/// has no model registry.
fn take_models(s: &mut Snapshot, models: Option<Result<Listing<ChainModel>, String>>) {
    match models {
        None => {
            s.models = None;
            s.models_problem = None;
        }
        Some(Ok(l)) => {
            s.models = Some(l);
            s.models_problem = None;
        }
        Some(Err(e)) => {
            log::warn!("chain: {e}");
            s.models_problem = Some(e);
        }
    }
}

/// A draft that waits for the wallet's signature.
struct Pending {
    prepared: Prepared,
    account: Address,
    op: &'static str,
    made_ms: u64,
}

/// The chain as this computer reads it, and the drafts its wallet signs.
pub struct ChainDesk {
    settings: ChainSettings,
    api: Mutex<ChainApi>,
    snap: Mutex<Snapshot>,
    changed: watch::Sender<u64>,
    /// The providers list as [`ChainDesk::changed`] last announced it.
    announced: Mutex<Result<Vec<ProviderEntry>, String>>,
    drafts: Mutex<Vec<Pending>>,
    /// The wallet this computer keeps, and what it is doing.
    pub(crate) wallet: crate::chain_wallet::WalletDesk,
    /// The payment channels this computer opened and those that pay it.
    pub(crate) channels: crate::chain_channels::ChannelBook,
    /// Payers whose channels pay only their own requests: the champions'.
    kept_apart: Mutex<BTreeSet<Address>>,
}

pub(crate) fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

pub(crate) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

impl ChainDesk {
    /// A desk that reads the API `settings` name through `http`.
    pub fn new(settings: ChainSettings, http: reqwest::Client) -> Arc<ChainDesk> {
        let api = ChainApi::new(&settings.api, http, settings.network);
        let wallet = crate::chain_wallet::WalletDesk::new(settings.data_dir.as_deref());
        let channels = crate::chain_channels::ChannelBook::open(settings.data_dir.as_deref());
        Arc::new(ChainDesk {
            wallet,
            channels,
            settings,
            api: Mutex::new(api),
            snap: Mutex::new(Snapshot::default()),
            changed: watch::channel(0).0,
            announced: Mutex::new(Ok(Vec::new())),
            drafts: Mutex::new(Vec::new()),
            kept_apart: Mutex::new(BTreeSet::new()),
        })
    }

    pub(crate) fn api(&self) -> ChainApi {
        lock(&self.api).clone()
    }

    pub(crate) fn settings(&self) -> &ChainSettings {
        &self.settings
    }

    /// Sets the payers whose channels pay only requests made for them.
    pub(crate) fn keep_apart(&self, payers: impl IntoIterator<Item = Address>) {
        *lock(&self.kept_apart) = payers.into_iter().collect();
    }

    pub(crate) fn kept_apart(&self, a: &Address) -> bool {
        lock(&self.kept_apart).contains(a)
    }

    /// The operations the chain ran at the last read, by opType.
    pub(crate) fn ops(&self) -> Vec<u16> {
        lock(&self.snap).ops.clone()
    }

    /// Reads the chain, and follows and claims the payment channels, until
    /// the task is aborted.
    pub fn spawn_all(self: &Arc<Self>, state: &Arc<crate::ApiState>) -> tokio::task::JoinHandle<()> {
        let reads = self.spawn_reads();
        let claims = tokio::spawn(crate::chain_channels::claims(Arc::downgrade(state), self.clone()));
        tokio::spawn(async move {
            // Ends both when this task is aborted.
            struct Both(tokio::task::JoinHandle<()>, tokio::task::JoinHandle<()>);
            impl Drop for Both {
                fn drop(&mut self) {
                    self.0.abort();
                    self.1.abort();
                }
            }
            let both = Both(reads, claims);
            std::future::pending::<()>().await;
            drop(both);
        })
    }

    /// Reads the chain once: the node's status, the operations it runs,
    /// and the providers and models where the rule version has them. It
    /// then tells whoever follows the providers list when the list differs
    /// from the one it last announced: after a read, a failed one, or a
    /// last good read that grew too old.
    pub async fn read_once(&self) {
        match self.read().await {
            Ok(()) => lock(&self.snap).problem = None,
            Err(e) => {
                log::warn!("chain: {e}");
                lock(&self.snap).problem = Some(e);
            }
        }
        self.announce(now_ms());
    }

    fn announce(&self, now: u64) {
        let entries = self.provider_entries_at(now);
        let mut last = lock(&self.announced);
        if *last != entries {
            *last = entries;
            self.changed.send_modify(|n| *n = n.wrapping_add(1));
        }
    }

    async fn read(&self) -> Result<(), String> {
        let api = self.api();
        let status = api.status().await.map_err(|e| e.to_string())?;
        let finalized = status.finalized.clone().ok_or("the node has no finalized block yet")?;
        self.saw(&status);
        if api.network().is_none() {
            // The first answer names the network; every later one must too.
            *lock(&self.api) = api.clone().with_network(finalized.network);
            log::info!("chain: the API at {} serves network {}", api.base(), ai_keys::hex32(&finalized.network));
        }
        let api = self.api();
        let (rule_version, ops, currency) = api.ops().await.map_err(|e| e.to_string())?;
        finalized.check_fresh(self.fresh_against(&finalized), self.max_lag_ms())?;
        let providers = if FIRST_CUT.iter().all(|o| ops.contains(o)) {
            Some(read::providers(&api).await.map_err(|e| e.to_string())?)
        } else {
            None
        };
        // A model listing that fails doesn't hold back the providers'.
        let models = if MODEL_LIST.iter().all(|o| ops.contains(o)) {
            Some(read::models(&api).await.map_err(|e| format!("the model registry: {e}")))
        } else {
            None
        };
        {
            let mut s = lock(&self.snap);
            s.node = Some(status.node);
            s.rule_version = Some(rule_version);
            s.ops = ops;
            s.currency = Some(currency);
            s.network = Some(finalized.network);
            s.finalized = Some(finalized);
            s.providers = providers;
            take_models(&mut s, models);
            s.read_ms = now_ms();
        }
        Ok(())
    }

    fn max_lag_ms(&self) -> u64 {
        u64::try_from(self.settings.max_lag.as_millis()).unwrap_or(u64::MAX)
    }

    /// Keeps the block time a status gave, at this computer's time now.
    fn saw(&self, status: &ai_chain::api::Status) {
        if let Some(t) = status.newest_ms() {
            self.saw_at(t, now_ms());
        }
    }

    pub(crate) fn saw_at(&self, t: u64, real: u64) {
        let mut s = lock(&self.snap);
        match s.pace_from {
            Some((t0, _)) if t < t0 => s.pace_from = Some((t, real)),
            None => s.pace_from = Some((t, real)),
            // Only to a read old enough to measure from at once, so the pace
            // never drops back to 1 while a new span builds up.
            Some((t0, r0))
                if real.saturating_sub(r0) >= PACE_RENEW_MS
                    && real.saturating_sub(s.newest_seen_ms) >= PACE_SPAN_MS
                    && s.newest_ms > t0 =>
            {
                s.pace_from = Some((s.newest_ms, s.newest_seen_ms));
            }
            Some(_) => {}
        }
        s.newest_ms = t;
        s.newest_seen_ms = real;
    }

    /// Chain milliseconds per real millisecond: 1 on this computer's clock,
    /// or with [`ChainClock::Chain`] the pace the chain's clock kept across
    /// at least 30 real seconds of reads, 1 to 100,000; 1 until then.
    pub(crate) fn chain_pace(&self) -> f64 {
        if self.settings.clock == ChainClock::Computer {
            return 1.0;
        }
        let s = lock(&self.snap);
        match s.pace_from {
            Some((t0, r0)) if s.newest_seen_ms.saturating_sub(r0) >= PACE_SPAN_MS && s.newest_ms > t0 => {
                ((s.newest_ms - t0) as f64 / (s.newest_seen_ms - r0) as f64).clamp(1.0, 100_000.0)
            }
            _ => 1.0,
        }
    }

    /// `real_ms` of real time in the chain's milliseconds, at its pace.
    pub(crate) fn chain_span(&self, real_ms: u64) -> u64 {
        (real_ms as f64 * self.chain_pace()) as u64
    }

    /// The time a read's block is checked against for freshness: this
    /// computer's clock, or with [`ChainClock::Chain`] the block's own time.
    /// A read is checked just after it is made, so on the chain's clock it
    /// is fresh; the providers list then ages in real time instead.
    fn fresh_against(&self, read: &ai_chain::api::Read) -> u64 {
        match self.settings.clock {
            ChainClock::Computer => now_ms(),
            ChainClock::Chain => read.time_ms,
        }
    }

    /// "Now" for the chain's times: this computer's clock, or with
    /// [`ChainClock::Chain`] the last status's block time carried forward
    /// at the chain's pace. Before the first status, this computer's clock.
    pub(crate) fn chain_now(&self) -> u64 {
        self.chain_now_at(now_ms())
    }

    fn chain_now_at(&self, real: u64) -> u64 {
        if self.settings.clock == ChainClock::Computer {
            return real;
        }
        let (t, seen) = {
            let s = lock(&self.snap);
            (s.newest_ms, s.newest_seen_ms)
        };
        if t == 0 {
            return real;
        }
        t.saturating_add(self.chain_span(real.saturating_sub(seen)))
    }

    /// The newest block time the last status gave, by the chain's clock:
    /// a time the chain has reached. None before the first status.
    pub(crate) fn newest_block_ms(&self) -> Option<u64> {
        Some(lock(&self.snap).newest_ms).filter(|t| *t > 0)
    }

    /// The date of a voucher this computer signs, `issuedAt`: the newest
    /// block time the last status gave, or "now" on the configured clock
    /// when that is earlier. A claim of the voucher can then land in the
    /// next block, where a voucher dated by this computer's clock, which
    /// runs a few seconds ahead of a live chain's newest block and can run
    /// hours ahead of a test chain's, could not. Before the first status,
    /// "now" on the configured clock.
    pub(crate) fn voucher_date(&self) -> u64 {
        self.voucher_date_at(now_ms())
    }

    fn voucher_date_at(&self, real: u64) -> u64 {
        let now = self.chain_now_at(real);
        self.newest_block_ms().map_or(now, |t| t.min(now))
    }

    /// How far past its view of the chain's time this computer takes a
    /// voucher's date, in the chain's milliseconds:
    /// [`ai_pay::tab::ISSUED_AHEAD_MS`], or that much real time at a fast
    /// chain clock's pace.
    pub(crate) fn issued_ahead(&self) -> u64 {
        let real = ai_pay::tab::ISSUED_AHEAD_MS;
        real.max(self.chain_span(real))
    }

    /// The margin a channel's end date gets for its opening to reach a
    /// block: 10 minutes, or a real minute at a fast chain clock's pace.
    pub(crate) fn open_margin(&self) -> u64 {
        OPEN_MARGIN_MS.max(self.chain_span(OPEN_MARGIN_REAL_MS))
    }

    /// The limits a drafted transaction's validity window is checked
    /// against, at `now` on the chain's clock as the config gives it.
    pub(crate) fn draft_limits(&self, now: u64) -> register::Limits {
        let mut limits =
            register::Limits { max_fee: self.settings.max_fee, now_ms: now, ..register::Limits::default() };
        if self.settings.clock == ChainClock::Chain {
            limits.max_skew_ms = CHAIN_CLOCK_SKEW_MS.max(self.chain_span(CHAIN_CLOCK_SKEW_REAL_MS));
        }
        limits
    }

    /// As [`ChainDesk::chain_now`], with the chain's clock read from the
    /// node now, for a time that goes into a transaction.
    ///
    /// # Errors
    ///
    /// With [`ChainClock::Chain`], the node's status can't be read or gives
    /// no block.
    pub(crate) async fn chain_now_fresh(&self) -> Result<u64, String> {
        if self.settings.clock == ChainClock::Computer {
            return Ok(now_ms());
        }
        self.newest_block_fresh().await
    }

    /// The newest block time the node gives now, on either clock: a
    /// transaction sent now lands in a later block.
    ///
    /// # Errors
    ///
    /// The node's status can't be read or gives no block.
    pub(crate) async fn newest_block_fresh(&self) -> Result<u64, String> {
        let status = self.api().status().await.map_err(|e| e.to_string())?;
        self.saw(&status);
        status.newest_ms().ok_or_else(|| "the node's status gives no block yet".into())
    }

    /// Reads the chain now and then every `refresh`, until the task is
    /// aborted. Between reads it wakes when the last good read turns too
    /// old, or a block ahead of this computer's clock turns current, and
    /// announces the list then.
    pub fn spawn_reads(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        let me = self.clone();
        tokio::spawn(async move {
            loop {
                me.read_once().await;
                let next_read = tokio::time::Instant::now() + me.settings.refresh;
                while let Some(at) = me.freshness_turns_at(now_ms()) {
                    let wake = tokio::time::Instant::now() + Duration::from_millis(at.saturating_sub(now_ms()));
                    if wake >= next_read {
                        break;
                    }
                    tokio::time::sleep_until(wake).await;
                    me.announce(now_ms());
                }
                tokio::time::sleep_until(next_read).await;
            }
        })
    }

    /// When, after `now`, the last good read's block next turns from
    /// current to too old, or from ahead of the clock to current; `None`
    /// when no read is held or it is too old already.
    fn freshness_turns_at(&self, now: u64) -> Option<u64> {
        if self.settings.clock == ChainClock::Chain {
            // The last good read ages in real time.
            let s = lock(&self.snap);
            s.providers.as_ref()?;
            let stale = s.read_ms.saturating_add(self.max_lag_ms()).saturating_add(1);
            return (now < stale).then_some(stale);
        }
        let s = lock(&self.snap);
        let t = s.providers.as_ref()?.read.time_ms;
        let lag = self.max_lag_ms();
        if t.saturating_sub(now) > lag {
            Some(t - lag)
        } else if now.saturating_sub(t) <= lag {
            Some(t.saturating_add(lag).saturating_add(1))
        } else {
            None
        }
    }

    /// Changes whenever [`ChainDesk::provider_entries`] would answer
    /// differently after a read.
    pub fn changed(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    /// The providers a requester here uses: each ACTIVE record with a key
    /// active now, its contact, its account and those keys, from the last
    /// read. A record that names an address an older record named is left
    /// out, so one address is dialed once. Empty while the last read is
    /// older than `max_lag`, since an old read can show a retired key as
    /// active.
    ///
    /// # Errors
    ///
    /// Why the chain wasn't read, while the last good read is still fresh;
    /// a providers list keeps the last entries then.
    pub fn provider_entries(&self) -> Result<Vec<ProviderEntry>, String> {
        self.provider_entries_at(now_ms())
    }

    fn provider_entries_at(&self, now: u64) -> Result<Vec<ProviderEntry>, String> {
        let s = lock(&self.snap);
        let Some(list) = &s.providers else {
            return match &s.problem {
                Some(p) => Err(p.clone()),
                None => Ok(Vec::new()),
            };
        };
        let stale = match self.settings.clock {
            ChainClock::Computer => list.read.check_fresh(now, self.max_lag_ms()).is_err(),
            // The block's time says nothing next to this computer's clock;
            // the read's own age does.
            ChainClock::Chain => now.saturating_sub(s.read_ms) > self.max_lag_ms(),
        };
        if stale {
            return Ok(Vec::new());
        }
        // "Now" for a key's times is the finalized block's, as the records
        // were read at it.
        let now = list.read.time_ms;
        let mut out = Vec::new();
        let mut taken = BTreeSet::new();
        // Oldest number first, so an older record keeps its addresses.
        let mut items: Vec<&ChainProvider> = list.items.iter().collect();
        items.sort_by_key(|p| p.number);
        for p in items {
            if p.skip_reason(now).is_some() {
                continue;
            }
            let Ok(entry) = entry_of(p, now) else { continue };
            let addrs: Vec<String> = entry.contact.iter().map(|a| a.to_string()).collect();
            if addrs.iter().any(|a| taken.contains(a)) {
                continue;
            }
            taken.extend(addrs);
            out.push(entry);
        }
        match &s.problem {
            Some(p) => Err(p.clone()),
            None => Ok(out),
        }
    }
}

/// The chain's provider records as a source of the network's providers
/// list, beside the config's and the page's. [`ChainDesk::provider_entries`]
/// reads only what the last read left, never the network.
impl ai_net::ProviderSource for ChainDesk {
    fn source(&self) -> ai_net::Source {
        ai_net::Source::Chain
    }

    fn entries(&self) -> Result<Vec<ProviderEntry>, String> {
        self.provider_entries()
    }

    fn changed(&self) -> watch::Receiver<u64> {
        ChainDesk::changed(self)
    }
}

/// A provider record as a providers list takes it.
///
/// # Errors
///
/// A contact that isn't a multiaddr, or that the list refuses.
pub fn entry_of(p: &ChainProvider, now: u64) -> Result<ProviderEntry, String> {
    let contact = p
        .record
        .contact
        .iter()
        .map(|c| Multiaddr::try_from(c.clone()).map_err(|e| format!("a contact that isn't a multiaddr: {e}")))
        .collect::<Result<Vec<_>, _>>()?;
    let e = ProviderEntry { contact, account: Some(p.address), keys: p.active_keys(now) };
    e.check()?;
    Ok(e)
}

pub(crate) fn desk(ctx: &Ctx) -> Result<Arc<ChainDesk>, hyper::Response<crate::reply::Body>> {
    ctx.state.chain().ok_or_else(|| {
        error(
            StatusCode::SERVICE_UNAVAILABLE,
            "chain_off",
            "the 6529 chain is off on this computer; [chain] enabled = true in the config turns it on",
        )
    })
}

pub(crate) fn hx(b: &[u8]) -> String {
    hex::encode0x(b)
}

fn ops_view(ops: &[u16]) -> Value {
    json!({
        "providers": FIRST_CUT.iter().all(|o| ops.contains(o)),
        "models": MODEL_LIST.iter().all(|o| ops.contains(o)),
        "channels": ops.contains(&CHANNELS),
    })
}

/// `GET /ai/v1/chain`.
pub(crate) fn status(ctx: &Ctx) -> Reply {
    let d = desk(ctx)?;
    let s = lock(&d.snap);
    let fake = s.currency == Some(register::fake6529());
    Ok(json(
        StatusCode::OK,
        &json!({
            "api": d.settings.api,
            "node": s.node,
            "network": s.network.map(|n| hx(&n)),
            "ruleVersion": s.rule_version,
            "runs": ops_view(&s.ops),
            "currency": s.currency.map(|c| hx(&c)),
            "currencyIsFake6529": fake,
            "currencyLine": if fake { Some(FAKE6529_LINE) } else { None },
            "finalized": s.finalized.as_ref().map(|r| json!({ "height": r.height, "timeMs": r.time_ms })),
            "readAtMs": s.read_ms,
            "problem": s.problem,
            "modelsProblem": s.models_problem,
            "providers": s.providers.as_ref().map(|l| l.count),
            "models": s.models.as_ref().map(|l| l.count),
            // What this computer charges for its models on the network.
            "prices": ctx.state.network().map(|n| n.prices()).map(|p| json!({
                "inPerM": p.in_per_m.to_string(), "outPerM": p.out_per_m.to_string(),
                "inPerMText": ai_chain::wallet::amount_text(p.in_per_m),
                "outPerMText": ai_chain::wallet::amount_text(p.out_per_m),
            })),
        }),
    ))
}

pub(crate) fn provider_view(p: &ChainProvider, now: u64) -> Value {
    let r = &p.record;
    json!({
        "number": p.number,
        "account": p.address.to_string(),
        "status": if r.status == records::ACTIVE { "active" } else { "paused" },
        "offers": r.offers,
        "classes": r.classes,
        "contact": r.contact.iter().map(|c| Multiaddr::try_from(c.clone()).map(|m| m.to_string()).unwrap_or_else(|_| hx(c))).collect::<Vec<_>>(),
        "grantVersion": r.grant_version,
        "registeredAt": r.registered_at,
        "keys": p.keys.iter().map(|(i, k)| json!({
            "index": i, "publicKey": hx(&k.public_key), "activeFrom": k.active_from, "retiredAt": k.retired_at,
            "activeNow": k.counts_at(now),
        })).collect::<Vec<_>>(),
        "skipped": p.skip_reason(now),
    })
}

/// `GET /ai/v1/chain/providers`.
pub(crate) fn providers(ctx: &Ctx) -> Reply {
    let d = desk(ctx)?;
    let s = lock(&d.snap);
    let Some(l) = &s.providers else {
        return Ok(json(
            StatusCode::OK,
            &json!({ "runs": false, "providers": [], "problem": s.problem, "ruleVersion": s.rule_version }),
        ));
    };
    let now = l.read.time_ms;
    Ok(json(
        StatusCode::OK,
        &json!({
            "runs": true,
            "height": l.read.height,
            "count": l.count,
            "providers": l.items.iter().map(|p| provider_view(p, now)).collect::<Vec<_>>(),
            "unread": l.problems.iter().map(|(n, e)| json!({ "number": n, "problem": e })).collect::<Vec<_>>(),
        }),
    ))
}

fn names(mask: u32, table: &[&str]) -> Vec<String> {
    table.iter().enumerate().filter(|(i, _)| mask & (1 << i) != 0).map(|(_, n)| n.to_string()).collect()
}

/// Whether a chain entry is the registry model `e` names. It compares the
/// fields the index gives, and with the manifest at hand every field this
/// computer would register: `filesRoot` from the manifest's files, each
/// SHA-256 parsed strictly, and `licenseId`. The manifest's sizes must
/// total the index's `totalBytes` for it to be at hand at all
/// (`Registry::cached_manifest`). `baseModelId`, `relation` and `auditRef`
/// are the registrant's own claims, which the index doesn't carry, and
/// aren't compared.
///
/// # Errors
///
/// The first field that differs, or a manifest whose files don't make a
/// body.
pub fn chain_entry_agrees(
    chain: &ModelRegister,
    e: &ai_models::registry::IndexEntry,
    manifest: Option<&ai_models::registry::Manifest>,
) -> Result<(), String> {
    use ai_models::registry::{mask, ENGINES, INPUTS, KINDS, LICENSE_CLASSES, OUTPUTS};
    let differ = |what: &str| Err(format!("the chain's entry and the registry differ on {what}"));
    let cid = |s: &str| ai_models::registry::check_cid(s).map(|c| c.to_bytes()).ok();
    let pos = |table: &[&str], v: &str| table.iter().position(|t| *t == v).map(|i| i + 1);
    let index_fields: [(&str, bool); 11] = [
        ("kind", pos(KINDS, &e.kind) == Some(usize::from(chain.kind))),
        ("inputs", mask(&e.inputs, INPUTS) == u32::from(chain.inputs)),
        ("outputs", mask(&e.outputs, OUTPUTS) == u32::from(chain.outputs)),
        ("filesCid", cid(&e.files_cid).as_deref() == Some(chain.files_cid.as_slice())),
        ("cidProfile", e.cid_profile == chain.cid_profile),
        ("totalBytes", e.total_bytes == chain.total_bytes),
        ("licenseClass", pos(LICENSE_CLASSES, &e.license_class) == Some(usize::from(chain.license_class))),
        ("conditions", e.conditions == chain.conditions),
        ("engines", mask(&e.engines, ENGINES) == u32::from(chain.engines)),
        ("manifestCid", cid(&e.manifest_cid).as_deref() == Some(chain.manifest_cid.as_slice())),
        ("manifestSha256", hex_of(&chain.manifest_sha256) == e.manifest_sha256),
    ];
    if let Some((what, _)) = index_fields.iter().find(|(_, same)| !same) {
        return differ(what);
    }
    if let Some(m) = manifest {
        let ours = model_body(e, m)?;
        if ours.files_root != chain.files_root {
            return differ("filesRoot");
        }
        if ours.license_id != chain.license_id {
            return differ("licenseId");
        }
    }
    Ok(())
}

/// `GET /ai/v1/chain/models`. An entry is named by the registry index this
/// computer reads when the index lists the same manifest and the entry
/// agrees with it ([`chain_entry_agrees`]); otherwise it says what
/// differs.
pub(crate) async fn models(ctx: &Ctx) -> Reply {
    let d = desk(ctx)?;
    let registry = ctx.state.offers.registry();
    let index = match &registry {
        Some(r) => r.index(None).await.ok(),
        None => None,
    };
    let s = lock(&d.snap);
    let Some(l) = &s.models else {
        return Ok(json(
            StatusCode::OK,
            &json!({ "runs": false, "models": [], "problem": s.models_problem.as_ref().or(s.problem.as_ref()),
                     "ruleVersion": s.rule_version }),
        ));
    };
    use ai_models::registry::{ENGINES, INPUTS, KINDS, LICENSE_CLASSES, OUTPUTS};
    let view = |m: &ChainModel| {
        let b = &m.entry.body;
        let sha = hex_of(&b.manifest_sha256);
        let listed = index.as_ref().and_then(|i| i.models.iter().find(|e| e.manifest_sha256 == sha));
        let check = listed.map(|e| {
            let manifest = registry.as_ref().and_then(|r| r.cached_manifest(e));
            chain_entry_agrees(b, e, manifest.as_deref()).map(|()| (e.name.clone(), manifest.is_some()))
        });
        let (name, files_checked, differs) = match check {
            Some(Ok((n, with_files))) => (Some(n), with_files, None),
            Some(Err(why)) => (None, false, Some(why)),
            None => (None, false, None),
        };
        json!({
            "number": m.number,
            "modelId": hx(&m.model_id),
            "name": name,
            "filesChecked": files_checked,
            "differs": differs,
            "status": if m.entry.status == records::REGISTERED { "listed" } else { "withdrawn" },
            "registrant": hx(&m.entry.registrant[12..]),
            "kind": KINDS.get(usize::from(b.kind).wrapping_sub(1)),
            "inputs": names(b.inputs.into(), INPUTS),
            "outputs": names(b.outputs.into(), OUTPUTS),
            "engines": names(b.engines.into(), ENGINES),
            "licenseClass": LICENSE_CLASSES.get(usize::from(b.license_class).wrapping_sub(1)),
            "licenseId": b.license_id,
            "conditions": b.conditions,
            "totalBytes": b.total_bytes,
            "manifestSha256": sha,
            "registeredAt": m.entry.registered_at,
        })
    };
    Ok(json(
        StatusCode::OK,
        &json!({
            "runs": true,
            "height": l.read.height,
            "count": l.count,
            "models": l.items.iter().map(view).collect::<Vec<_>>(),
            "unread": l.problems.iter().map(|(n, e)| json!({ "number": n, "problem": e })).collect::<Vec<_>>(),
            // Set when this listing is kept from an earlier read.
            "problem": s.models_problem,
        }),
    ))
}

/// Lowercase hex without `0x`, as the registry index writes SHA-256.
fn hex_of(b: &[u8]) -> String {
    hex::encode(b)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct DraftBody {
    /// The wallet's address.
    account: String,
    /// `provider`, `grant`, `model`, `claim` or `transfer`.
    action: String,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    to: Option<String>,
    #[serde(default)]
    amount: Option<String>,
    #[serde(default)]
    channel: Option<String>,
    #[serde(default)]
    days: Option<u64>,
    #[serde(default)]
    hours: Option<u64>,
}

/// What a draft is for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Action {
    /// `provider`, `grant`, `model`, `claim` or `transfer`.
    pub action: String,
    /// For `model`: the registry model's name.
    pub model: Option<String>,
    /// For `transfer`: the address that gets the amount.
    pub to: Option<String>,
    /// For `transfer` and `open`: the amount of $fake6529, such as "1.5".
    pub amount: Option<String>,
    /// For `collect` and `close`: the channel's ID.
    pub channel: Option<String>,
    /// For `open`: the days until the channel's end date, 7 unless given.
    pub days: Option<u64>,
    /// For `open`, in place of `days`: the hours until the end date.
    pub hours: Option<u64>,
}

impl Action {
    /// An action that names nothing more.
    pub(crate) fn bare(action: &str) -> Action {
        Action { action: action.to_string(), ..Action::default() }
    }
}

pub(crate) fn address(s: &str) -> Result<Address, hyper::Response<crate::reply::Body>> {
    Address::parse(s).map_err(|e| bad_request(format!("account: {e}")))
}

pub(crate) fn refuse(e: impl Into<String>) -> hyper::Response<crate::reply::Body> {
    error(StatusCode::CONFLICT, "chain_refused", e)
}

/// A draft refused because the chain holds what it would set already: a
/// caller's sign that there is nothing to send.
pub(crate) fn holds_it(e: impl Into<String>) -> hyper::Response<crate::reply::Body> {
    error(StatusCode::CONFLICT, "chain_holds_it", e)
}

pub(crate) fn unreachable(e: impl std::fmt::Display) -> hyper::Response<crate::reply::Body> {
    error(StatusCode::BAD_GATEWAY, "chain_unreachable", e.to_string())
}

/// The offers bits the running network's document names: inference, then
/// `vm`, `hosting`, `ipfs` and `internet-access`.
fn offers_bits(models: bool, offers: &[String]) -> u8 {
    let mut bits = u8::from(models);
    for (i, name) in ["vm", "hosting", "ipfs", "internet-access"].iter().enumerate() {
        if offers.iter().any(|o| o == name) {
            bits |= 2 << i;
        }
    }
    bits
}

/// This computer's provider record, from the running network: its onion
/// address, then the addresses its document gives, of the five forms a
/// record takes, at most 3.
pub(crate) fn this_provider(state: &crate::ApiState) -> Result<ThisProvider, hyper::Response<crate::reply::Body>> {
    let net = state
        .network()
        .ok_or_else(|| refuse("the network is off here, so this computer has no address to register"))?;
    let st = net.status();
    let models = !st.serving.models.is_empty();
    let offers = offers_bits(models, &st.serving.offers);
    if offers == 0 {
        return Err(refuse("this computer offers nothing on the network yet"));
    }
    let mut contact: Vec<Vec<u8>> = Vec::new();
    for a in st.transport.onion.iter().chain(st.announce.iter()) {
        let bare = a.split("/p2p/").next().unwrap_or(a);
        let Ok(m) = bare.parse::<Multiaddr>() else { continue };
        let b = m.to_vec();
        if register::contact_ok(&b) && !contact.contains(&b) && contact.len() < records::MAX_CONTACTS {
            contact.push(b);
        }
    }
    let me = ThisProvider { offers, classes: u8::from(models), contact, doc_cid: Vec::new(), doc_hash: [0; 32] };
    me.check().map_err(refuse)?;
    Ok(me)
}

/// A registry model's MODEL_REGISTER body, from its index entry and
/// manifest.
///
/// # Errors
///
/// A field the chain would refuse, or a CID that doesn't parse.
pub fn model_body(
    e: &ai_models::registry::IndexEntry,
    m: &ai_models::registry::Manifest,
) -> Result<ModelRegister, String> {
    use ai_models::registry::{mask, ENGINES, INPUTS, KINDS, LICENSE_CLASSES, OUTPUTS};
    let cid = |s: &str| ai_models::registry::check_cid(s).map(|c| c.to_bytes());
    let pos = |table: &[&str], v: &str| table.iter().position(|t| *t == v).map(|i| i + 1);
    let mut shas = Vec::with_capacity(m.files.len());
    for f in &m.files {
        shas.push(hex::decode_fixed::<32>(&format!("0x{}", f.sha256)).map_err(|e| format!("{}: {e}", f.path))?);
    }
    let license_id = match m.license.spdx.as_deref() {
        Some("Apache-2.0") => 1,
        Some("MIT") => 2,
        Some("BSD-3-Clause") => 3,
        Some("CC-BY-4.0") => 4,
        Some("CC-BY-NC-4.0") => 5,
        _ => 0,
    };
    let body = ModelRegister {
        kind: pos(KINDS, &e.kind).ok_or("kind")? as u8,
        inputs: mask(&e.inputs, INPUTS) as u8,
        outputs: mask(&e.outputs, OUTPUTS) as u16,
        files_cid: cid(&e.files_cid)?,
        cid_profile: e.cid_profile,
        files_root: register::files_root(&shas),
        total_bytes: e.total_bytes,
        license_id,
        license_class: pos(LICENSE_CLASSES, &e.license_class).ok_or("licenseClass")? as u8,
        conditions: e.conditions,
        engines: mask(&e.engines, ENGINES) as u16,
        manifest_cid: cid(&e.manifest_cid)?,
        manifest_sha256: hex::decode_fixed::<32>(&format!("0x{}", e.manifest_sha256))?,
        base_model_id: [0; 32],
        relation: 0,
        audit_ref: Vec::new(),
    };
    register::check_model(&body)?;
    Ok(body)
}

/// `POST /ai/v1/chain/draft`.
pub(crate) async fn draft(req: Request<Incoming>, ctx: &Ctx) -> Reply {
    let d = desk(ctx)?;
    let raw = read_body(req, 16 << 10).await?;
    let b: DraftBody = serde_json::from_slice(&raw).map_err(|e| bad_request(format!("bad draft request: {e}")))?;
    let account = address(&b.account)?;
    let action = Action {
        action: b.action,
        model: b.model,
        to: b.to,
        amount: b.amount,
        channel: b.channel,
        days: b.days,
        hours: b.hours,
    };
    let (prepared, op) = prepare_action(&ctx.state, &d, &action, &account).await?;
    let reply = json!({
        "op": op,
        "txId": hx(&prepared.tx_id),
        "typedData": prepared.typed_data,
        "maxFee": prepared.tx.header.max_fee.to_string(),
        "nonce": prepared.tx.header.nonce,
        "expiresAt": prepared.tx.header.expires_at,
        "currencyLine": FAKE6529_LINE,
    });
    log::info!("chain: drafted {op} for {account}, txId {}", hx(&prepared.tx_id));
    let mut drafts = lock(&d.drafts);
    let now = now_ms();
    drafts.retain(|p| now.saturating_sub(p.made_ms) < DRAFT_KEEP_MS);
    if drafts.len() >= MAX_DRAFTS {
        drafts.remove(0);
    }
    drafts.push(Pending { prepared, account, op, made_ms: now });
    Ok(json(StatusCode::OK, &reply))
}

/// The actions `POST /ai/v1/chain/export` writes a file for: this
/// computer's own records, whose fields only it holds.
const EXPORTS: [&str; 3] = ["provider", "grant", "model"];

/// `POST /ai/v1/chain/export`: the body a draft would carry, as a file for
/// a wallet that signs elsewhere. The node drafts nothing here, and this
/// computer keeps nothing of it.
pub(crate) async fn export(req: Request<Incoming>, ctx: &Ctx) -> Reply {
    let raw = read_body(req, 16 << 10).await?;
    let b: DraftBody = serde_json::from_slice(&raw).map_err(|e| bad_request(format!("bad export request: {e}")))?;
    if !EXPORTS.contains(&b.action.as_str()) {
        return Err(bad_request(format!("action {:?}: provider, grant or model", b.action)));
    }
    let extra = b.to.is_some() || b.amount.is_some() || b.channel.is_some() || b.days.is_some() || b.hours.is_some();
    if extra || (b.action == "model") != b.model.is_some() {
        return Err(bad_request("an export takes `action` and `account`, and `model` for a model's entry alone"));
    }
    let account = address(&b.account)?;
    let d = desk(ctx)?;
    let action = Action { action: b.action, model: b.model, ..Action::default() };
    let made = action_body(&ctx.state, &d, &action, &account).await?;
    log::info!("chain: exported {} for {account}", made.op);
    Ok(json(StatusCode::OK, &register::export(&made.network, &account, &made.body)))
}

/// The network a wallet signs for: the one the operator named, never one
/// the API chose, once the chain has been read on it.
pub(crate) fn signing_network(d: &ChainDesk) -> Result<B32, hyper::Response<crate::reply::Body>> {
    let Some(network) = d.settings.network else {
        return Err(refuse(
            "[chain] network_id isn't set: name the chain's NETWORK_ID in the config before drafting for a wallet",
        ));
    };
    if lock(&d.snap).network != Some(network) {
        return Err(refuse("the chain hasn't been read yet; try again in a minute"));
    }
    Ok(network)
}

/// Drafts `a` for `account`'s wallet through the node, checked against
/// this computer's own encoding: the transaction and its name.
pub(crate) async fn prepare_action(
    state: &crate::ApiState,
    d: &ChainDesk,
    a: &Action,
    account: &Address,
) -> Result<(Prepared, &'static str), hyper::Response<crate::reply::Body>> {
    let made = action_body(state, d, a, account).await?;
    let prepared = register::prepare(&d.api(), &made.network, account, made.body, d.draft_limits(made.now))
        .await
        .map_err(refuse)?;
    Ok((prepared, made.op))
}

/// A transaction body [`action_body`] made, before any node drafts it.
pub(crate) struct Made {
    pub body: Body,
    pub op: &'static str,
    /// The network a wallet signs it for.
    pub network: B32,
    /// The chain's time as this computer took it, Unix ms.
    pub now: u64,
}

/// The body of `a` for `account`'s wallet, as the chain stands now.
pub(crate) async fn action_body(
    state: &crate::ApiState,
    d: &ChainDesk,
    a: &Action,
    account: &Address,
) -> Result<Made, hyper::Response<crate::reply::Body>> {
    let network = signing_network(d)?;
    let account = *account;
    let api = d.api();
    // The operations and currency as the chain has them now, not as the
    // last read found them.
    let (_, ops, currency) = api.ops().await.map_err(unreachable)?;
    let now = d.chain_now_fresh().await.map_err(unreachable)?;
    if currency != register::fake6529() {
        return Err(refuse(
            "the chain's currency isn't $fake6529, so this computer drafts nothing that would spend it",
        ));
    }
    let (body, op): (Body, &'static str) = match a.action.as_str() {
        "provider" => {
            if !FIRST_CUT.iter().all(|o| ops.contains(o)) {
                return Err(refuse("the chain's rule version doesn't run provider records yet"));
            }
            let me = this_provider(state)?;
            let (_, current) = read::provider_of(&api, &account).await.map_err(unreachable)?;
            match register::provider_body(current.as_ref().map(|p| &p.record), &me) {
                Some(body) => {
                    let op = if current.is_some() { "PROVIDER_UPDATE" } else { "PROVIDER_REGISTER" };
                    (body, op)
                }
                None => return Err(holds_it("the provider record already holds this computer's offers and contact")),
            }
        }
        "grant" => {
            if !FIRST_CUT.iter().all(|o| ops.contains(o)) {
                return Err(refuse("the chain's rule version doesn't run provider records yet"));
            }
            let (read, current) = read::provider_of(&api, &account).await.map_err(unreachable)?;
            let current =
                current.ok_or_else(|| refuse("the account has no provider record yet: draft `provider` first"))?;
            let key = state
                .account
                .as_ref()
                .ok_or_else(|| refuse("this service has no data folder for its serving key"))?
                .serving_key()?;
            let public = key.public();
            let owner = read::key_owner(&api, &public, read.height).await.map_err(unreachable)?;
            let proof = key.pop(&provisional::registry_domain(), &network, &account);
            // The grant lapses a day after the later of this computer's
            // clock and the chain's, so a clock behind the chain's doesn't
            // draft one that lapsed already.
            let now = now.max(read.time_ms);
            match register::grant_body(&account, &current, &public, owner, &proof, now).map_err(refuse)? {
                Some(body) => (body, "SERVING_GRANT"),
                None => return Err(holds_it("the provider record lists this computer's serving key already")),
            }
        }
        "model" => {
            if !MODEL_LIST.iter().all(|o| ops.contains(o)) {
                return Err(refuse("the chain's rule version doesn't run the model registry yet"));
            }
            let name = a.model.as_deref().ok_or_else(|| bad_request("a model draft names its registry model"))?;
            let registry = state.offers.registry().ok_or_else(|| refuse("this computer reads no model registry"))?;
            let (entry, manifest) =
                registry.manifest(name, None).await.map_err(|e| refuse(format!("the registry model {name}: {e:?}")))?;
            let body = model_body(&entry, &manifest).map_err(|e| refuse(format!("the registry model {name}: {e}")))?;
            let id = records::model_id(&body);
            let (_, have) = api.state(&records::model_entry_key(&id)).await.map_err(unreachable)?;
            if let Some(v) = have {
                if records::ModelEntry::decode(&v).is_ok_and(|e| e.status == records::REGISTERED) {
                    return Err(holds_it(format!("the registry lists {name} already, as {}", hx(&id))));
                }
            }
            (Body::ModelRegister(body), "MODEL_REGISTER")
        }
        "claim" => {
            let held = api.held(&account).await.map_err(unreachable)?;
            if held.waiting.is_empty() {
                return Err(holds_it("the chain holds no credits for the account"));
            }
            (Body::PendingClaim { pending_ids: claim_ids(&held) }, "PENDING_CLAIM")
        }
        "transfer" => {
            let to = address(a.to.as_deref().ok_or_else(|| bad_request("a transfer names `to`, an address"))?)?;
            let text = a.amount.as_deref().ok_or_else(|| bad_request("a transfer names `amount`, such as \"1.5\""))?;
            let amount = ai_chain::wallet::parse_amount(text).map_err(|e| bad_request(format!("amount {e}")))?;
            if amount == 0 {
                return Err(bad_request("a transfer moves more than 0"));
            }
            if to == account {
                return Err(bad_request("a transfer goes to another address than the account's own"));
            }
            let body = Body::BalanceTransfer {
                asset_id: register::fake6529(),
                amount,
                recipient_kind: records::HOLDER_ADDRESS,
                recipient: ai_chain::tx::address_word(&to),
                memo: None,
            };
            (body, "BALANCE_TRANSFER")
        }
        "open" => {
            if !ops.contains(&CHANNELS) {
                return Err(refuse("the chain's rule version doesn't run payment channels yet"));
            }
            let to =
                address(a.to.as_deref().ok_or_else(|| bad_request("a channel names `to`, the provider's account"))?)?;
            let text = a.amount.as_deref().ok_or_else(|| bad_request("a channel names `amount`, such as \"1\""))?;
            let amount = ai_chain::wallet::parse_amount(text).map_err(|e| bad_request(format!("amount {e}")))?;
            let margin = d.open_margin();
            let lifetime = channel_lifetime(a.days, a.hours, margin).map_err(bad_request)?;
            // On a chain clock that runs fast, this computer stops paying on
            // a channel a margin before its end, so a short one would never pay.
            let least = 2 * d.end_margin();
            if lifetime.saturating_sub(margin) < least {
                return Err(bad_request(format!(
                    "on this chain's clock a channel lasts at least {} hours, so this computer pays on it before its end",
                    least.div_ceil(3_600_000)
                )));
            }
            let (_, provider) = read::provider_of(&api, &to).await.map_err(unreachable)?;
            match &provider {
                Some(p)
                    if p.record.status == records::ACTIVE && p.record.offers & 1 == 1 && !p.record.keys.is_empty() => {}
                Some(_) => {
                    return Err(refuse(format!("{to}'s provider record is paused, offers no inference, or has no key")))
                }
                None => return Err(refuse(format!("{to} has no provider record on the chain"))),
            }
            let key = d.pay_key().ok_or_else(|| refuse("this computer has no pay key: it needs a data folder"))?;
            let ai_pay::messages::PayKey::Ed25519(key) = key else { unreachable!("the pay key is Ed25519") };
            let body = Body::ChannelOpen {
                provider: ai_chain::tx::address_word(&to),
                amount,
                expires_at: now.saturating_add(lifetime),
                key_type: 2,
                key,
            };
            (body, "CHANNEL_OPEN")
        }
        "collect" => {
            let id = channel_of(a)?;
            let (v, paid) = d.claimable(&id).ok_or_else(|| refuse("this computer holds no voucher on that channel"))?;
            if v.voucher.cumulative <= paid {
                return Err(holds_it("the channel has paid out its best voucher already"));
            }
            // The chain refuses a claim of a voucher dated after the claim's
            // block (0x3027 VOUCHER_EARLY), so none is drafted before the
            // chain's newest block reaches the voucher's date.
            let newest = d.newest_block_fresh().await.map_err(unreachable)?;
            if !ai_pay::tab::claimable_at(v.voucher.issued_at, newest) {
                return Err(refuse(format!(
                    "the best voucher on that channel is dated {} ms after the chain's newest block: it can be claimed \
                     once the chain's time reaches its date",
                    v.voucher.issued_at - newest
                )));
            }
            let x = v.voucher;
            let body = Body::ChannelClaim {
                channel_id: id,
                cumulative: x.cumulative,
                increase: x.increase,
                seq: x.seq,
                last_receipt: x.last_receipt,
                issued_at: x.issued_at,
                signature: v.sig,
            };
            (body, "CHANNEL_CLAIM")
        }
        "close" => {
            let id = channel_of(a)?;
            let (final_paid, valid_until, sig) = d.held_close(&id).ok_or_else(|| {
                refuse("the provider hasn't signed a close for this channel yet: it signs one after each paid request")
            })?;
            if valid_until <= now {
                return Err(refuse("the provider's close has lapsed: the channel settles by itself now"));
            }
            // The chain refuses a close below what the provider has claimed.
            let paid = match d.read_channel(&id).await.map_err(unreachable)? {
                Some(c) => c.paid,
                None => return Err(holds_it("the chain no longer holds the channel: it was closed or settled")),
            };
            if final_paid < paid {
                return Err(refuse(
                    "the provider has claimed more than its newest close pays: the next paid request brings a new close, \
                     or the channel settles by itself at its end",
                ));
            }
            let body = Body::ChannelCloseCoop {
                channel_id: id,
                final_paid,
                payer_sig: Vec::new(),
                provider_sig: sig,
                valid_until,
            };
            (body, "CHANNEL_CLOSE_COOP")
        }
        other => {
            return Err(bad_request(format!(
                "action {other:?}: provider, grant, model, claim, transfer, open, collect or close"
            )))
        }
    };
    Ok(Made { body, op, network, now })
}

/// The most and least a channel lasts, as the stage 1 draft's defaults
/// bound them, and the margin added for the opening's way to a block: the
/// chain counts the lifetime from the block's time.
const MIN_LIFETIME_MS: u64 = 3_600_000;
const MAX_LIFETIME_MS: u64 = 90 * 86_400_000;
const OPEN_MARGIN_MS: u64 = 10 * 60_000;

/// On a chain clock that runs fast, the opening's margin is at least this
/// much real time at the chain's pace.
const OPEN_MARGIN_REAL_MS: u64 = 60_000;

/// The milliseconds from now to a channel's end date: `hours`, else `days`,
/// else 7 days, each 1 hour to 90 days, plus up to `margin` for the
/// opening to reach a block.
///
/// # Errors
///
/// Both given, or a lifetime out of bounds.
fn channel_lifetime(days: Option<u64>, hours: Option<u64>, margin: u64) -> Result<u64, String> {
    let ms = match (days, hours) {
        (Some(_), Some(_)) => return Err("a channel names `days` or `hours`, not both".into()),
        (None, Some(h)) => h.saturating_mul(3_600_000),
        (d, None) => d.unwrap_or(7).saturating_mul(86_400_000),
    };
    if !(MIN_LIFETIME_MS..=MAX_LIFETIME_MS).contains(&ms) {
        return Err("a channel lasts 1 hour to 90 days".into());
    }
    Ok(ms + margin.min(MAX_LIFETIME_MS - ms))
}

/// Refuses a CHANNEL_OPEN whose end date is less than the chain's least
/// lifetime and a minute away: a draft signed late would reach a block too
/// late for the chain to take it.
///
/// # Errors
///
/// The open's draft is too old to send.
pub(crate) fn open_still_fresh(b: &Body, now: u64) -> Result<(), String> {
    match b {
        Body::ChannelOpen { expires_at, .. } if *expires_at < now.saturating_add(MIN_LIFETIME_MS + 60_000) => {
            Err("the channel's end date is now less than an hour away: draft the channel again".into())
        }
        _ => Ok(()),
    }
}

/// The channel an action names.
fn channel_of(a: &Action) -> Result<B32, hyper::Response<crate::reply::Body>> {
    let c = a.channel.as_deref().ok_or_else(|| bad_request("the action names `channel`, a channel's ID"))?;
    hex::decode_fixed::<32>(c).map_err(|e| bad_request(format!("channel: {e}")))
}

/// The credits one claim takes: the chain's set, ascending and each once,
/// at most as many as a claim holds.
pub(crate) fn claim_ids(held: &ai_chain::api::Held) -> Vec<B32> {
    let mut ids: Vec<B32> = held.waiting.iter().map(|c| c.pending_id).collect();
    ids.sort_unstable();
    ids.dedup();
    ids.truncate(held.claim_max);
    ids
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct SubmitBody {
    tx_id: String,
    signature: String,
}

/// `POST /ai/v1/chain/submit`.
pub(crate) async fn submit(req: Request<Incoming>, ctx: &Ctx) -> Reply {
    let d = desk(ctx)?;
    let raw = read_body(req, 16 << 10).await?;
    let b: SubmitBody = serde_json::from_slice(&raw).map_err(|e| bad_request(format!("bad submit request: {e}")))?;
    let id = hex::decode_fixed::<32>(&b.tx_id).map_err(|e| bad_request(format!("txId: {e}")))?;
    let sig = ai_keys::grant::parse_signature(&b.signature).map_err(|e| bad_request(e.msg().to_string()))?;
    let (signed, op, account) = {
        let drafts = lock(&d.drafts);
        let p = drafts
            .iter()
            .find(|p| p.prepared.tx_id == id)
            .ok_or_else(|| error(StatusCode::NOT_FOUND, "no_draft", "no draft here has that txId; draft it again"))?;
        (p.prepared.signed(&p.account, &sig).map_err(bad_request)?, p.op, p.account)
    };
    // An opening an outside wallet signed is followed as the wallet's own:
    // noted before it goes out.
    let body = lock(&d.drafts).iter().find(|p| p.prepared.tx_id == id).map(|p| p.prepared.tx.body.clone());
    if let Some(b) = &body {
        if matches!(b, Body::ChannelOpen { .. }) {
            open_still_fresh(b, d.chain_now_fresh().await.map_err(unreachable)?).map_err(refuse)?;
        }
        d.note_body(op, b, &account, &id, false);
    }
    let sent = match d.api().submit(&signed).await {
        Ok(s) => s,
        Err(e) => {
            if let ai_chain::api::ApiError::Refused { .. } = e {
                d.note_refused(&id, &e.to_string());
            }
            return Err(refuse(e.to_string()));
        }
    };
    if sent != id {
        return Err(refuse("the node took the transaction under another txId"));
    }
    if let Some(b) = &body {
        d.note_body(op, b, &account, &id, true);
    }
    lock(&d.drafts).retain(|p| p.prepared.tx_id != id);
    log::info!("chain: sent {op} for {account}, txId {}", hx(&id));
    Ok(json(StatusCode::OK, &json!({ "op": op, "txId": hx(&id) })))
}

/// `GET /ai/v1/chain/tx/{txId}`.
pub(crate) async fn tx(ctx: &Ctx, id: &str) -> Reply {
    let d = desk(ctx)?;
    let id = hex::decode_fixed::<32>(id).map_err(|e| bad_request(format!("txId: {e}")))?;
    let state = d.api().tx(&id).await.map_err(unreachable)?;
    let row = |status: &str, height: u64, code: u16, name: &str, detail: u64, fee: u128| {
        json!({ "txId": hx(&id), "status": status, "height": height, "code": format!("0x{code:04x}"),
                "name": name, "detail": detail, "feePaid": fee.to_string(), "ok": code == 0 })
    };
    let v = match state {
        TxState::Pending => json!({ "txId": hx(&id), "status": "pending" }),
        TxState::InBlock { height, code, name, detail, fee_paid } => {
            row("in_block", height, code, &name, detail, fee_paid)
        }
        TxState::Final { height, code, name, detail, fee_paid } => row("final", height, code, &name, detail, fee_paid),
        TxState::Failed { height, code, name, detail, fee_paid } => {
            row("failed", height, code, &name, detail, fee_paid)
        }
    };
    Ok(json(StatusCode::OK, &v))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ai_chain::api::Read;
    use ai_chain::records::{Provider, ServingKey};

    const HOUR: u64 = 3_600_000;

    fn record(status: u8, contact: Vec<u8>, keys: Vec<u16>) -> Provider {
        Provider {
            version: 1,
            status,
            offers: 1,
            classes: 1,
            doc_cid: Vec::new(),
            doc_hash: [0; 32],
            contact: vec![contact],
            grant_version: 1,
            registered_at: 0,
            next_key_index: 1,
            keys,
        }
    }

    fn tcp(last: u8) -> Vec<u8> {
        vec![0x04, 192, 0, 2, last, 0x06, 0x11, 0xb1]
    }

    fn provider(number: u64, status: u8, contact: Vec<u8>, active_from: u64) -> ChainProvider {
        let key = ServingKey { public_key: [number as u8; 32], active_from, retired_at: 0 };
        ChainProvider {
            number,
            address: Address([number as u8; 20]),
            record: record(status, contact, vec![0]),
            keys: vec![(0, key)],
        }
    }

    fn desk_with(items: Vec<ChainProvider>, block_ms: u64) -> Arc<ChainDesk> {
        desk_on(items, block_ms, ChainClock::Computer)
    }

    fn desk_on(items: Vec<ChainProvider>, block_ms: u64, clock: ChainClock) -> Arc<ChainDesk> {
        let settings = ChainSettings {
            api: "http://127.0.0.1:9".into(),
            network: None,
            refresh: Duration::from_secs(60),
            max_lag: Duration::from_secs(3_600),
            max_fee: 1,
            data_dir: None,
            clock,
        };
        let d = ChainDesk::new(settings, reqwest::Client::builder().build().unwrap());
        let read = Read {
            at: "finalized".into(),
            height: 1,
            root: [0; 32],
            slot: 1,
            time_ms: block_ms,
            finalized_height: 1,
            head_height: 1,
            network: [1; 32],
        };
        lock(&d.snap).providers = Some(Listing { read, count: items.len() as u64, items, problems: Vec::new() });
        d
    }

    #[test]
    fn the_list_takes_active_records_with_an_active_key_and_each_address_once() {
        let t = 100 * HOUR;
        let d = desk_with(
            vec![
                provider(4, records::ACTIVE, tcp(9), t),
                provider(1, records::ACTIVE, tcp(1), t - HOUR),
                provider(2, records::PAUSED, tcp(2), t - HOUR),
                provider(3, records::ACTIVE, tcp(3), t + HOUR),
                // The same address as number 1: the older record keeps it.
                provider(5, records::ACTIVE, tcp(1), t - HOUR),
            ],
            t,
        );
        let got = d.provider_entries_at(t + 60_000).unwrap();
        let accounts: Vec<_> = got.iter().map(|e| e.account.unwrap().0[0]).collect();
        assert_eq!(accounts, [1, 4], "paused 2, not yet active 3 and the repeat 5 are left out");
        assert_eq!(got[0].keys, vec![[1; 32]]);
        assert_eq!(got[0].contact[0].to_string(), "/ip4/192.0.2.1/tcp/4529");
        // A read more than max_lag behind the clock lists nobody.
        assert!(d.provider_entries_at(t + 2 * HOUR).unwrap().is_empty());
        // A failed read keeps the last list, and says why.
        lock(&d.snap).problem = Some("the chain API didn't answer".into());
        assert_eq!(d.provider_entries_at(t).unwrap_err(), "the chain API didn't answer");
        // So does one after a read that listed nobody.
        let empty = desk_with(Vec::new(), t);
        lock(&empty.snap).problem = Some("the chain API didn't answer".into());
        assert_eq!(empty.provider_entries_at(t).unwrap_err(), "the chain API didn't answer");
    }

    /// On the chain's clock, the providers list ages in real time from its
    /// read, whatever the block's time says next to this computer's clock.
    #[test]
    fn on_the_chain_s_clock_the_list_ages_in_real_time() {
        let t = 100 * HOUR;
        let real = 5_000 * HOUR;
        let d = desk_on(vec![provider(1, records::ACTIVE, tcp(1), t - HOUR)], t, ChainClock::Chain);
        lock(&d.snap).read_ms = real;
        assert_eq!(d.provider_entries_at(real + 60_000).unwrap().len(), 1, "a block time far behind the clock");
        assert!(d.provider_entries_at(real + 2 * HOUR).unwrap().is_empty(), "a read older than max_lag");
        assert_eq!(d.freshness_turns_at(real), Some(real + HOUR + 1));
        assert_eq!(d.freshness_turns_at(real + 2 * HOUR), None, "too old already");
    }

    /// On the chain's clock, "now" is the last block time carried forward
    /// at the pace the chain kept; a block time that moves back starts
    /// again from it. On this computer's clock, nothing of it counts.
    #[test]
    fn the_chain_s_clock_runs_at_its_measured_pace() {
        let d = desk_on(Vec::new(), 0, ChainClock::Chain);
        let real = 5_000 * HOUR;
        assert_eq!(d.chain_now_at(real), real, "before a status read, this computer's clock");
        // 600 chain ms to the real ms, seen across 60 real seconds.
        let t0 = 1_000 * HOUR;
        d.saw_at(t0, real - 60_000);
        assert_eq!(d.chain_pace(), 1.0, "one block time measures no pace");
        d.saw_at(t0 + 600 * 60_000, real);
        assert!((d.chain_pace() - 600.0).abs() < 1e-9);
        assert_eq!(d.chain_now_at(real - 1), t0 + 600 * 60_000);
        assert_eq!(d.chain_now_at(real + 1), t0 + 600 * 60_001);
        assert_eq!(d.draft_limits(0).max_skew_ms, 600 * 120_000, "2 real minutes at the chain's pace, past 6 hours");
        // A node a block behind steps back a little: the pace holds.
        d.saw_at(t0 + 600 * 59_000, real);
        assert!((d.chain_pace() - 590.0).abs() < 1e-9);
        // A test chain that starts again, below the measure's start,
        // measures its pace anew.
        d.saw_at(5 * HOUR, real);
        assert_eq!(d.chain_pace(), 1.0);
        assert_eq!(d.chain_now_at(real + 1), 5 * HOUR + 1);
        // Past 10 minutes the measure starts again from the last read, so
        // a chain that changes its pace is followed.
        let e = desk_on(Vec::new(), 0, ChainClock::Chain);
        let r0 = real - 20 * 60_000;
        e.saw_at(t0, r0);
        e.saw_at(t0 + 100 * 11 * 60_000, r0 + 11 * 60_000);
        assert!((e.chain_pace() - 100.0).abs() < 1e-9);
        e.saw_at(t0 + 100 * 11 * 60_000 + 300 * 60_000, r0 + 12 * 60_000);
        assert!((e.chain_pace() - 300.0).abs() < 1e-9, "{}", e.chain_pace());
        // A read just after another, as a draft makes, doesn't renew the
        // measure from it: the pace holds.
        let f = desk_on(Vec::new(), 0, ChainClock::Chain);
        f.saw_at(t0, r0);
        f.saw_at(t0 + 100 * 11 * 60_000, r0 + 11 * 60_000);
        f.saw_at(t0 + 100 * (11 * 60_000 + 5_000), r0 + 11 * 60_000 + 5_000);
        assert!((f.chain_pace() - 100.0).abs() < 1e-9, "{}", f.chain_pace());
        let computer = desk_with(Vec::new(), 0);
        computer.saw_at(1_000_000 * HOUR, real);
        assert_eq!(computer.chain_now_at(real), real, "this computer's clock unless the config says otherwise");
        assert_eq!(computer.draft_limits(0).max_skew_ms, register::Limits::default().max_skew_ms);
    }

    /// A voucher is dated at the newest block time the last status gave,
    /// or at "now" on the configured clock when that is earlier, so it never
    /// carries a time the chain hasn't reached. The provider's allowance is
    /// 60 seconds, or 60 real seconds at a fast chain clock's pace.
    #[test]
    fn a_voucher_is_dated_at_a_time_the_chain_has_reached() {
        use ai_pay::tab::ISSUED_AHEAD_MS;
        let real = 5_000 * HOUR;
        // A live chain on this computer's clock, its newest block 3 s old.
        let live = desk_with(Vec::new(), 0);
        assert_eq!(live.voucher_date_at(real), real, "before a status, this computer's clock");
        assert_eq!(live.newest_block_ms(), None);
        live.saw_at(real - 3_000, real);
        assert_eq!(live.voucher_date_at(real), real - 3_000, "the newest block, not this computer's clock");
        assert_eq!(live.issued_ahead(), ISSUED_AHEAD_MS);
        // A node whose block time is ahead of this computer's clock.
        let block = real + HOUR;
        live.saw_at(block, real);
        assert_eq!(live.voucher_date_at(block - 1), block - 1);
        assert_eq!(live.voucher_date_at(block), block);
        assert_eq!(live.voucher_date_at(block + 1), block);
        // A test chain on `clock = "chain"`, its clock at 150 times real
        // time and 34 hours behind this computer's.
        let lagging = desk_on(Vec::new(), 0, ChainClock::Chain);
        let behind = real - 34 * HOUR;
        lagging.saw_at(behind - 150 * 60_000, real - 60_000);
        lagging.saw_at(behind, real);
        assert!((lagging.chain_pace() - 150.0).abs() < 1e-9);
        assert_eq!(lagging.chain_now_at(real + 1), behind + 150);
        assert_eq!(lagging.voucher_date_at(real + 1), behind);
        assert_eq!(lagging.issued_ahead(), 150 * ISSUED_AHEAD_MS, "60 real seconds at the chain's pace");
        // A fast chain clock 10 days ahead of this computer's.
        let fast = desk_on(Vec::new(), 0, ChainClock::Chain);
        let ahead = real + 240 * HOUR;
        fast.saw_at(ahead - 150 * 60_000, real - 60_000);
        fast.saw_at(ahead, real);
        assert_eq!(fast.voucher_date_at(real + 1), ahead);
        // Before the pace is measured, the allowance is 60 seconds.
        let fresh = desk_on(Vec::new(), 0, ChainClock::Chain);
        fresh.saw_at(behind, real);
        assert_eq!(fresh.issued_ahead(), ISSUED_AHEAD_MS);
        assert_eq!(fresh.voucher_date_at(real + 1), behind);
    }

    /// A model listing that fails keeps the last one and notes why; the
    /// next good one replaces it and clears the note.
    #[test]
    fn a_failed_model_read_keeps_the_last_listing() {
        let read = Read {
            at: "finalized".into(),
            height: 7,
            root: [0; 32],
            slot: 1,
            time_ms: 1,
            finalized_height: 7,
            head_height: 7,
            network: [1; 32],
        };
        let listing = Listing { read, count: 0, items: Vec::new(), problems: Vec::new() };
        let mut s = Snapshot::default();
        take_models(&mut s, Some(Ok(listing.clone())));
        take_models(&mut s, Some(Err("the model registry: timed out".into())));
        assert_eq!(s.models.as_ref().map(|l| l.read.height), Some(7));
        assert_eq!(s.models_problem.as_deref(), Some("the model registry: timed out"));
        assert!(s.problem.is_none(), "the providers' read isn't failed by it");
        take_models(&mut s, Some(Ok(listing)));
        assert!(s.models_problem.is_none());
        take_models(&mut s, None);
        assert!(s.models.is_none());
    }

    /// The reads wake when the last read's block turns too old, or turns
    /// current from ahead of the clock.
    #[test]
    fn the_reads_know_when_the_list_turns_old() {
        let t = 100 * HOUR;
        let d = desk_with(Vec::new(), t);
        assert_eq!(d.freshness_turns_at(t + 60_000), Some(t + HOUR + 1));
        assert_eq!(d.freshness_turns_at(t - 2 * HOUR), Some(t - HOUR));
        assert_eq!(d.freshness_turns_at(t + 2 * HOUR), None, "too old already");
        lock(&d.snap).providers = None;
        assert_eq!(d.freshness_turns_at(t), None, "nothing read");
    }

    /// The list is announced when it changes, and again once the last good
    /// read grows too old, with no new read in between.
    #[test]
    fn a_read_that_grows_old_is_announced() {
        let t = 100 * HOUR;
        let d = desk_with(vec![provider(1, records::ACTIVE, tcp(1), t - HOUR)], t);
        let mut rx = d.changed();
        d.announce(t);
        assert!(rx.has_changed().unwrap());
        rx.mark_unchanged();
        d.announce(t + 60_000);
        assert!(!rx.has_changed().unwrap(), "the same list");
        lock(&d.snap).problem = Some("the chain API didn't answer".into());
        d.announce(t + 120_000);
        assert!(rx.has_changed().unwrap(), "now an error");
        rx.mark_unchanged();
        d.announce(t + 2 * HOUR);
        assert!(rx.has_changed().unwrap(), "too old: empty");
        assert_eq!(*lock(&d.announced), Ok(Vec::new()));
    }

    /// A registry model's body agrees with its index entry and manifest; a
    /// chain entry that differs in one field, or in its files, doesn't.
    #[test]
    fn a_chain_entry_is_named_only_when_it_agrees_with_the_registry() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../pins/registry");
        let index = ai_models::registry::Index::parse(&std::fs::read(root.join("index.json")).unwrap(), None).unwrap();
        let e = index.get("all-minilm-l6-v2-q8_0").unwrap();
        let bytes = std::fs::read(root.join("manifests/all-minilm-l6-v2-q8_0.json")).unwrap();
        let m = ai_models::registry::Manifest::parse(&bytes, e).unwrap();
        let body = model_body(e, &m).unwrap();
        assert_eq!(body.kind, 1);
        let shas: Vec<B32> =
            m.files.iter().map(|f| hex::decode_fixed::<32>(&format!("0x{}", f.sha256)).unwrap()).collect();
        assert_eq!(body.files_root, register::files_root(&shas));
        assert_eq!(m.files.iter().map(|f| f.bytes).sum::<u64>(), body.total_bytes);
        chain_entry_agrees(&body, e, Some(&m)).unwrap();
        chain_entry_agrees(&body, e, None).unwrap();
        let other = ModelRegister { engines: body.engines | 4, ..body.clone() };
        assert!(chain_entry_agrees(&other, e, None).unwrap_err().ends_with("engines"));
        let files = ModelRegister { files_root: [9; 32], ..body.clone() };
        assert!(chain_entry_agrees(&files, e, None).is_ok(), "the index alone gives no file hashes");
        assert!(chain_entry_agrees(&files, e, Some(&m)).unwrap_err().ends_with("filesRoot"));
    }

    #[test]
    fn an_old_draft_of_an_open_is_refused() {
        let h = 3_600_000;
        let open =
            |expires_at| Body::ChannelOpen { provider: [1; 32], amount: 1, expires_at, key_type: 2, key: [2; 32] };
        assert!(open_still_fresh(&open(10 * h), 8 * h).is_ok());
        assert!(open_still_fresh(&open(10 * h), 9 * h - 60_000).is_ok());
        assert!(open_still_fresh(&open(10 * h), 9 * h).is_err(), "less than an hour and a minute left");
        assert!(open_still_fresh(&Body::ModelWithdraw { model_id: [0; 32] }, u64::MAX).is_ok());
    }

    #[test]
    fn a_channel_lasts_its_hours_or_days_with_a_margin() {
        let h = 3_600_000;
        let m = OPEN_MARGIN_MS;
        assert_eq!(channel_lifetime(None, None, m), Ok(7 * 24 * h + 600_000));
        assert_eq!(channel_lifetime(None, Some(1), m), Ok(h + 600_000));
        assert_eq!(channel_lifetime(Some(2), None, m), Ok(48 * h + 600_000));
        assert_eq!(channel_lifetime(None, Some(1), 3 * h), Ok(4 * h), "a wider margin on a fast chain clock");
        assert_eq!(channel_lifetime(Some(90), None, m), Ok(MAX_LIFETIME_MS), "no margin past the most");
        assert!(channel_lifetime(None, Some(0), m).is_err());
        assert!(channel_lifetime(Some(91), None, m).is_err());
        assert!(channel_lifetime(Some(1), Some(1), m).is_err());
    }

    #[test]
    fn the_offers_bits_follow_the_documents_names() {
        assert_eq!(offers_bits(true, &[]), 1);
        assert_eq!(offers_bits(false, &["vm".into()]), 2);
        assert_eq!(offers_bits(true, &["ipfs".into(), "internet-access".into()]), 1 | 8 | 16);
        assert_eq!(offers_bits(false, &["hosting".into()]), 4);
    }
}
