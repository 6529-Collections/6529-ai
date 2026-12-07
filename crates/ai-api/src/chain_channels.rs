//! The chain's payment channels on this computer, from the stage 1 draft
//! of 6529 AI's chain pages: the channels its wallet opened and pays on,
//! and those that pay it. Both kinds are kept in `chain/channels.json` in
//! the data folder.
//!
//! - A channel this computer opens (`open`) is a CHANNEL_OPEN for one
//!   provider's account, under this computer's pay key, `keys/pay.key`, as
//!   its voucher key. Once it is in a block, requests to that provider pay
//!   on it ([`ai_net::tabs::Channels`]): vouchers at the provider's prices,
//!   one stream at a time. After each paid request the provider's wallet
//!   signs a close at what it charged, and `close` sends the newest one: the
//!   provider gets that, and the rest comes back at once. Without a close,
//!   the chain returns the rest after the channel's end date and grace.
//! - A channel that pays this computer is read from the chain the first
//!   time a voucher names it, at the head block, so a request can pay on a
//!   channel opened a minute before. The best voucher and the totals are
//!   kept, and [`claims`] sends a CHANNEL_CLAIM (`collect`) once a channel's
//!   streams have paused, at most every few minutes, and before it settles.
//!
//! A head block can still be replaced; a channel read there and then gone
//! would have paid for nothing. The amounts are $fake6529, worth nothing.

// Handlers return a response either way; see routes.rs.
#![allow(clippy::result_large_err)]

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use ai_chain::api::TxState;
use ai_chain::records::{self, Channel};
use ai_chain::register;
use ai_keys::{hex, Address, B32};
use ai_net::tabs::{ChainChannel, Channels, ServedChannel};
use ai_pay::messages::{AiChannelClose, AiVoucher, PayKey};
use ai_pay::tab::{Progress, SignedVoucher};
use serde::{Deserialize, Serialize};

use crate::chain::{lock, now_ms, ChainDesk};

/// How often [`claims`] looks at the channels.
const CLAIM_EVERY: Duration = Duration::from_secs(60);
/// A channel's streams count as paused this long after its last voucher.
const PAUSE_MS: u64 = 60_000;
/// The least time between two claims of one channel.
const CLAIM_GAP_MS: u64 = 5 * 60_000;
/// Within this of its settling, a channel is claimed whatever the gap.
const SETTLE_MARGIN_MS: u64 = 2 * 3_600_000;
/// A channel this computer opened pays no request within this of its end.
const END_MARGIN_MS: u64 = 5 * 60_000;
/// On a chain clock that runs fast, the margins are at least this much
/// real time at its pace, so a claims tick or a request still fits in.
const SETTLE_MARGIN_REAL_MS: u64 = 10 * 60_000;
const END_MARGIN_REAL_MS: u64 = 2 * 60_000;
/// How long a channel's record read from the chain serves before the next.
const RECORD_KEEP_MS: u64 = 60_000;

/// `chain/channels.json` in the data folder.
pub fn channels_path(data_dir: &Path) -> PathBuf {
    data_dir.join("chain").join("channels.json")
}

fn h32(b: &B32) -> String {
    hex::encode0x(b)
}

fn p32(s: &str) -> B32 {
    hex::decode_fixed::<32>(s).unwrap_or([0; 32])
}

fn amount(s: &str) -> u128 {
    s.parse().unwrap_or(0)
}

/// How far one side got, as the file keeps it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProgressFile {
    pub authorized: String,
    pub charged: String,
    pub seq: u64,
    pub last_receipt: String,
}

impl ProgressFile {
    fn of(p: &Progress) -> ProgressFile {
        ProgressFile {
            authorized: p.authorized.to_string(),
            charged: p.charged.to_string(),
            seq: p.seq,
            last_receipt: h32(&p.last_receipt),
        }
    }

    fn progress(&self) -> Progress {
        Progress {
            authorized: amount(&self.authorized),
            charged: amount(&self.charged),
            seq: self.seq,
            last_receipt: p32(&self.last_receipt),
        }
    }
}

/// A close the provider's wallet signed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CloseFile {
    pub final_paid: String,
    pub valid_until: u64,
    pub sig: String,
}

/// A channel this computer's wallet opened.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Paying {
    pub channel_id: String,
    pub open_tx: String,
    /// The provider's account.
    pub provider: String,
    /// The wallet's account.
    pub payer: String,
    pub deposited: String,
    /// What the provider claimed, as last read.
    #[serde(default)]
    pub paid: String,
    pub expires_at: u64,
    pub settle_at: u64,
    /// `opening`, `open`, `closing`, `closed` or `failed`.
    pub state: String,
    #[serde(default)]
    pub problem: Option<String>,
    #[serde(default)]
    pub progress: ProgressFile,
    #[serde(default)]
    pub close: Option<CloseFile>,
    #[serde(default)]
    pub close_tx: Option<String>,
}

/// A voucher as the file keeps it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct VoucherFile {
    pub cumulative: String,
    pub increase: String,
    pub seq: u64,
    pub last_receipt: String,
    pub issued_at: u64,
    pub sig: String,
}

/// A channel that pays this computer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Served {
    pub channel_id: String,
    pub payer: String,
    pub provider: String,
    pub deposited: String,
    pub paid: String,
    pub key_type: u8,
    pub key: String,
    pub expires_at: u64,
    pub settle_at: u64,
    #[serde(default)]
    pub progress: ProgressFile,
    #[serde(default)]
    pub best: Option<VoucherFile>,
    #[serde(default)]
    pub last_voucher_ms: u64,
    #[serde(default)]
    pub read_ms: u64,
    #[serde(default)]
    pub claim_tx: Option<String>,
    #[serde(default)]
    pub claimed_ms: u64,
    /// Set once the channel is gone from the chain: closed or settled.
    #[serde(default)]
    pub ended: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Stored {
    #[serde(default)]
    pub paying: Vec<Paying>,
    #[serde(default)]
    pub served: Vec<Served>,
}

/// The channels file, read once and written on each change.
pub(crate) struct ChannelBook {
    path: Option<PathBuf>,
    st: Mutex<Stored>,
    /// Why the file couldn't be read at start: then nothing is written over
    /// it, so a passing read error never loses its channels and vouchers.
    broken: Option<String>,
    /// Set while the newest contents failed to reach the file; each change
    /// and each claims tick tries again.
    dirty: std::sync::atomic::AtomicBool,
}

impl ChannelBook {
    pub(crate) fn open(data_dir: Option<&Path>) -> ChannelBook {
        let path = data_dir.map(channels_path);
        // An empty book only when there is no file; a file that can't be read
        // or parsed is left alone, and the book writes nothing over it.
        let (st, broken) = match path.as_ref().map(std::fs::read) {
            None => (Stored::default(), None),
            Some(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => (Stored::default(), None),
            Some(Err(e)) => (Stored::default(), Some(format!("it can't be read: {e}"))),
            Some(Ok(b)) => match serde_json::from_slice::<Stored>(&b) {
                Ok(s) => (s, None),
                Err(e) => (Stored::default(), Some(format!("it doesn't parse: {e}"))),
            },
        };
        if let (Some(why), Some(p)) = (&broken, &path) {
            log::error!(
                "chain: {} {why}; channels go unsaved until it is fixed or moved aside and the service restarts",
                p.display()
            );
        }
        ChannelBook { path, st: Mutex::new(st), broken, dirty: Default::default() }
    }

    /// Why the file isn't written, if it isn't.
    pub(crate) fn problem(&self) -> Option<String> {
        self.broken.clone().or_else(|| {
            self.dirty
                .load(std::sync::atomic::Ordering::Relaxed)
                .then(|| "the newest channel progress hasn't reached the file yet".to_string())
        })
    }

    /// Writes the contents, while the file is this book's to write.
    fn write(&self, st: &Stored) {
        let (Some(p), None) = (&self.path, &self.broken) else { return };
        let ok = match serde_json::to_vec_pretty(st) {
            Ok(bytes) => ai_keys::files::write_private(p, &bytes).map_err(|e| e.to_string()),
            Err(e) => Err(e.to_string()),
        };
        if let Err(e) = &ok {
            log::error!("chain: writing {}: {e}; tried again at the next change", p.display());
        }
        self.dirty.store(ok.is_err(), std::sync::atomic::Ordering::Relaxed);
    }

    /// Writes the contents again when the last write failed.
    pub(crate) fn retry(&self) {
        if self.dirty.load(std::sync::atomic::Ordering::Relaxed) {
            let st = lock(&self.st);
            self.write(&st);
        }
    }

    /// The file's contents now.
    pub(crate) fn stored(&self) -> Stored {
        lock(&self.st).clone()
    }

    /// Changes the contents and writes the file. A failed write leaves the
    /// change in memory, where the vouchers still count, and is tried again.
    pub(crate) fn change<T>(&self, f: impl FnOnce(&mut Stored) -> T) -> T {
        let mut st = lock(&self.st);
        let out = f(&mut st);
        self.write(&st);
        out
    }
}

fn voucher_file(v: &SignedVoucher) -> VoucherFile {
    let x = &v.voucher;
    VoucherFile {
        cumulative: x.cumulative.to_string(),
        increase: x.increase.to_string(),
        seq: x.seq,
        last_receipt: h32(&x.last_receipt),
        issued_at: x.issued_at,
        sig: hex::encode0x(&v.sig),
    }
}

fn voucher_of(s: &Served, f: &VoucherFile) -> SignedVoucher {
    SignedVoucher {
        voucher: AiVoucher {
            channel_id: p32(&s.channel_id),
            provider: p32(&s.provider),
            cumulative: amount(&f.cumulative),
            increase: amount(&f.increase),
            seq: f.seq,
            last_receipt: p32(&f.last_receipt),
            issued_at: f.issued_at,
        },
        sig: hex::decode(&f.sig).unwrap_or_default(),
    }
}

fn word(a: &Address) -> B32 {
    ai_chain::tx::address_word(a)
}

impl ChainDesk {
    /// How long before a channel's end this computer stops paying on it:
    /// 5 minutes, or 2 real minutes at a fast chain clock's pace.
    pub(crate) fn end_margin(&self) -> u64 {
        END_MARGIN_MS.max(self.chain_span(END_MARGIN_REAL_MS))
    }

    fn chain_network(&self) -> Option<B32> {
        self.settings().network
    }

    /// This computer's pay key, the voucher key of the channels it opens.
    pub(crate) fn pay_key(&self) -> Option<PayKey> {
        let dir = self.settings().data_dir.as_ref()?;
        let k =
            ai_keys::serving::ServingKey::load_or_create_at(&ai_keys::serving::pay_key_path(dir), "pay key").ok()?;
        Some(PayKey::Ed25519(k.public()))
    }

    /// Notes a channel transaction of this computer's wallet: an opening
    /// before it is sent (`sent` false), a claim or close once the node took
    /// it.
    pub(crate) fn note_body(&self, op: &str, body: &ai_chain::tx::Body, payer: &Address, tx_id: &B32, sent: bool) {
        match body {
            ai_chain::tx::Body::ChannelOpen { provider, amount, expires_at, .. } if !sent => {
                let to = Address(provider[12..].try_into().unwrap_or([0; 20]));
                self.note_open(tx_id, payer, &to, *amount, *expires_at);
            }
            ai_chain::tx::Body::ChannelClaim { channel_id, .. }
            | ai_chain::tx::Body::ChannelCloseCoop { channel_id, .. }
                if sent =>
            {
                self.note_sent(op, channel_id, tx_id)
            }
            _ => {}
        }
    }

    /// Marks an opening the node refused as failed.
    pub(crate) fn note_refused(&self, tx_id: &B32, why: &str) {
        let tx = h32(tx_id);
        self.channels.change(|s| {
            if let Some(p) = s.paying.iter_mut().find(|p| p.open_tx == tx && p.state == "opening") {
                p.state = "failed".into();
                p.problem = Some(why.to_string());
            }
        });
    }

    /// Notes a CHANNEL_OPEN this computer's wallet sent.
    pub(crate) fn note_open(&self, tx_id: &B32, payer: &Address, provider: &Address, amount: u128, expires_at: u64) {
        let id = records::channel_id(tx_id);
        self.channels.change(|s| {
            if s.paying.iter().any(|p| p.open_tx == h32(tx_id)) {
                return;
            }
            s.paying.push(Paying {
                channel_id: h32(&id),
                open_tx: h32(tx_id),
                provider: provider.to_string(),
                payer: payer.to_string(),
                deposited: amount.to_string(),
                paid: "0".into(),
                expires_at,
                settle_at: 0,
                state: "opening".into(),
                problem: None,
                progress: ProgressFile::default(),
                close: None,
                close_tx: None,
            })
        });
    }

    /// Notes a CHANNEL_CLOSE_COOP or CHANNEL_CLAIM this computer sent.
    pub(crate) fn note_sent(&self, op: &str, channel: &B32, tx_id: &B32) {
        let id = h32(channel);
        self.channels.change(|s| match op {
            "CHANNEL_CLOSE_COOP" => {
                if let Some(p) = s.paying.iter_mut().find(|p| p.channel_id == id) {
                    p.state = "closing".into();
                    p.close_tx = Some(h32(tx_id));
                }
            }
            "CHANNEL_CLAIM" => {
                if let Some(c) = s.served.iter_mut().find(|c| c.channel_id == id) {
                    c.claim_tx = Some(h32(tx_id));
                    c.claimed_ms = now_ms();
                }
            }
            _ => {}
        });
    }

    /// The best voucher this computer holds on channel `id`, to claim, with
    /// the channel's paid total as last read.
    pub(crate) fn claimable(&self, id: &B32) -> Option<(SignedVoucher, u128)> {
        let st = self.channels.stored();
        let s = st.served.iter().find(|c| c.channel_id == h32(id))?;
        Some((voucher_of(s, s.best.as_ref()?), amount(&s.paid)))
    }

    /// The newest close the provider signed on channel `id`, which this
    /// computer opened.
    pub(crate) fn held_close(&self, id: &B32) -> Option<(u128, u64, Vec<u8>)> {
        let st = self.channels.stored();
        let p = st.paying.iter().find(|c| c.channel_id == h32(id))?;
        let c = p.close.as_ref()?;
        Some((amount(&c.final_paid), c.valid_until, hex::decode(&c.sig).ok()?))
    }

    /// Reads channel `id` from the chain at the head block.
    pub(crate) async fn read_channel(&self, id: &B32) -> Result<Option<Channel>, String> {
        let (_, v) = self.api().state_head(&records::channel_key(id)).await.map_err(|e| e.to_string())?;
        match v {
            None => Ok(None),
            Some(v) => Channel::decode(&v).map(Some).map_err(|e| e.to_string()),
        }
    }

    /// Whether channel `id` is gone at the finalized block: closed or
    /// settled for good, since a head block can still be replaced.
    async fn gone_for_good(&self, id: &B32) -> bool {
        matches!(self.api().state(&records::channel_key(id)).await, Ok((_, None)))
    }

    /// Moves the channels this computer opened on: an opening in a block
    /// is open, and a channel gone at the finalized block is closed. A row
    /// that changed while the chain was read, such as a close sent
    /// meanwhile, keeps its change.
    async fn follow_paying(&self) {
        let api = self.api();
        for p in self.channels.stored().paying {
            let (state, tx) = match p.state.as_str() {
                "opening" => ("opening", p32(&p.open_tx)),
                "closing" => ("closing", p.close_tx.as_deref().map(p32).unwrap_or([0; 32])),
                "open" => ("open", [0; 32]),
                _ => continue,
            };
            let id = p32(&p.channel_id);
            let same = |c: &Paying| c.state == p.state && c.close_tx == p.close_tx;
            if state != "open" {
                let done = match api.tx(&tx).await {
                    Ok(TxState::InBlock { code: 0, .. } | TxState::Final { code: 0, .. }) => Ok(true),
                    Ok(TxState::Pending) => Ok(false),
                    Ok(
                        TxState::InBlock { code, name, .. }
                        | TxState::Final { code, name, .. }
                        | TxState::Failed { code, name, .. },
                    ) => Err(format!("{name} ({code:#06x})")),
                    Err(_) => Ok(false),
                };
                match done {
                    Ok(false) => continue,
                    Ok(true) => {}
                    Err(why) => {
                        self.channels.change(|s| {
                            if let Some(c) = s.paying.iter_mut().find(|c| c.channel_id == p.channel_id && same(c)) {
                                c.state = if state == "opening" { "failed".into() } else { "open".into() };
                                c.problem = Some(why.clone());
                            }
                        });
                        continue;
                    }
                }
            }
            let rec = self.read_channel(&id).await;
            // Gone at the head: closed or settled, and for good only once
            // the finalized block agrees.
            let gone = matches!(rec, Ok(None)) && state != "opening" && self.gone_for_good(&id).await;
            self.channels.change(|s| {
                let Some(c) = s.paying.iter_mut().find(|c| c.channel_id == p.channel_id && same(c)) else { return };
                match rec {
                    Ok(Some(r)) => {
                        if state == "opening" {
                            c.state = "open".into();
                        }
                        c.deposited = r.deposited.to_string();
                        c.paid = r.paid.to_string();
                        c.expires_at = r.expires_at;
                        c.settle_at = r.settle_at;
                    }
                    Ok(None) if gone => c.state = "closed".into(),
                    _ => {}
                }
            });
        }
    }

    /// Brings the paid totals of the channels that pay this computer up to
    /// the chain's, so a voucher already paid out isn't claimed again, and
    /// marks a channel gone at the finalized block as ended.
    async fn follow_served(&self) {
        for c in self.channels.stored().served {
            if c.ended {
                continue;
            }
            let id = p32(&c.channel_id);
            match self.read_channel(&id).await {
                Ok(Some(r)) => self.channels.change(|s| {
                    if let Some(x) = s.served.iter_mut().find(|x| x.channel_id == c.channel_id) {
                        x.paid = r.paid.to_string();
                        x.deposited = r.deposited.to_string();
                        x.read_ms = now_ms();
                    }
                }),
                Ok(None) if self.gone_for_good(&id).await => self.channels.change(|s| {
                    if let Some(x) = s.served.iter_mut().find(|x| x.channel_id == c.channel_id) {
                        x.ended = true;
                    }
                }),
                _ => {}
            }
        }
    }
}

impl Channels for ChainDesk {
    fn chain_now_ms(&self) -> u64 {
        self.chain_now()
    }

    fn payer_channel(&self, provider: &B32, payer: Option<&B32>, now_ms: u64) -> Option<(ChainChannel, Progress)> {
        // The end date is the chain's, so it counts on the chain's clock
        // when the config says so.
        let now_ms = if self.settings().clock == crate::chain::ChainClock::Chain { self.chain_now() } else { now_ms };
        let end_margin = self.end_margin();
        let network_id = self.chain_network()?;
        let key = self.pay_key()?;
        let st = self.channels.stored();
        // A champion's channel pays only for the champion's requests, and
        // the champion's requests only on its own channels.
        let payer_fits = |p: &Paying| match (Address::parse(&p.payer), payer) {
            (Ok(a), Some(w)) => word(&a) == *w,
            (Ok(a), None) => !self.kept_apart(&a),
            (Err(_), _) => false,
        };
        let p = st.paying.iter().find(|p| {
            p.state == "open"
                && payer_fits(p)
                && Address::parse(&p.provider).is_ok_and(|a| word(&a) == *provider)
                && now_ms.saturating_add(end_margin) < p.expires_at
                && p.progress.progress().authorized < amount(&p.deposited)
        })?;
        let channel = ChainChannel {
            network_id,
            channel_id: p32(&p.channel_id),
            payer: Address::parse(&p.payer).map(|a| word(&a)).unwrap_or([0; 32]),
            provider: *provider,
            deposited: amount(&p.deposited),
            paid: amount(&p.paid),
            key,
            expires_at: p.expires_at,
            settle_at: p.settle_at,
        };
        Some((channel, p.progress.progress()))
    }

    fn payer_progress(&self, channel_id: &B32, progress: &Progress) {
        let id = h32(channel_id);
        self.channels.change(|s| {
            if let Some(p) = s.paying.iter_mut().find(|p| p.channel_id == id) {
                // A total once signed is never signed lower.
                if progress.authorized >= p.progress.progress().authorized {
                    p.progress = ProgressFile::of(progress);
                }
            }
        });
    }

    fn payer_close(&self, close: &AiChannelClose, provider_sig: &[u8]) {
        let id = h32(&close.channel_id);
        self.channels.change(|s| {
            if let Some(p) = s.paying.iter_mut().find(|p| p.channel_id == id) {
                p.close = Some(CloseFile {
                    final_paid: close.final_paid.to_string(),
                    valid_until: close.valid_until,
                    sig: hex::encode0x(provider_sig),
                });
            }
        });
    }

    fn provider_channel<'a>(&'a self, id: &'a B32) -> ai_net::services::BoxFuture<'a, Option<ServedChannel>> {
        Box::pin(async move {
            let network_id = self.chain_network()?;
            let key = h32(id);
            let held = self.channels.stored().served.into_iter().find(|c| c.channel_id == key);
            let fresh = held.as_ref().is_some_and(|c| now_ms().saturating_sub(c.read_ms) < RECORD_KEEP_MS);
            if !fresh {
                let r = match self.read_channel(id).await {
                    Ok(Some(r)) => r,
                    Ok(None) => return None,
                    Err(e) => {
                        log::info!("chain: reading channel {key}: {e}");
                        held.as_ref()?;
                        return self.served_of(&key, network_id);
                    }
                };
                if r.asset_id != register::fake6529() {
                    return None;
                }
                self.channels.change(|s| {
                    let at = now_ms();
                    match s.served.iter_mut().find(|c| c.channel_id == key) {
                        Some(c) => {
                            c.deposited = r.deposited.to_string();
                            c.paid = r.paid.to_string();
                            c.expires_at = r.expires_at;
                            c.settle_at = r.settle_at;
                            c.read_ms = at;
                        }
                        None => s.served.push(Served {
                            channel_id: key.clone(),
                            payer: h32(&r.payer),
                            provider: h32(&r.provider),
                            deposited: r.deposited.to_string(),
                            paid: r.paid.to_string(),
                            key_type: r.key_type,
                            key: h32(&r.key),
                            expires_at: r.expires_at,
                            settle_at: r.settle_at,
                            progress: ProgressFile::default(),
                            best: None,
                            last_voucher_ms: 0,
                            read_ms: at,
                            claim_tx: None,
                            claimed_ms: 0,
                            ended: false,
                        }),
                    }
                });
            }
            self.served_of(&key, network_id)
        })
    }

    fn provider_progress(&self, channel_id: &B32, progress: &Progress, best: Option<&SignedVoucher>) {
        let id = h32(channel_id);
        self.channels.change(|s| {
            if let Some(c) = s.served.iter_mut().find(|c| c.channel_id == id) {
                if progress.authorized >= c.progress.progress().authorized {
                    c.progress = ProgressFile::of(progress);
                }
                if let Some(b) = best {
                    let higher = c.best.as_ref().is_none_or(|old| b.voucher.cumulative >= amount(&old.cumulative));
                    if higher {
                        c.best = Some(voucher_file(b));
                    }
                }
                c.last_voucher_ms = now_ms();
            }
        });
    }

    fn provider_close(&self, close: &AiChannelClose) -> Option<Vec<u8>> {
        let network_id = self.chain_network()?;
        let account = self.wallet.unlocked()?;
        if word(&account) != close.provider {
            return None;
        }
        self.wallet.sign(&account, &close.digest(&network_id)).ok().map(|s| s.to_vec())
    }
}

impl ChainDesk {
    fn served_of(&self, key: &str, network_id: B32) -> Option<ServedChannel> {
        let st = self.channels.stored();
        let c = st.served.iter().find(|c| c.channel_id == key)?;
        let channel = ChainChannel {
            network_id,
            channel_id: p32(&c.channel_id),
            payer: p32(&c.payer),
            provider: p32(&c.provider),
            deposited: amount(&c.deposited),
            paid: amount(&c.paid),
            key: PayKey::new(c.key_type, p32(&c.key)).ok()?,
            expires_at: c.expires_at,
            settle_at: c.settle_at,
        };
        Some(ServedChannel {
            channel,
            progress: c.progress.progress(),
            best: c.best.as_ref().map(|b| voucher_of(c, b)),
        })
    }

    /// The channels this computer claims now: a best voucher above what was
    /// paid, streams paused, and either the gap since the last claim passed
    /// or the channel near its settling. The pause and the gap count on
    /// this computer's clock, `now`; the settling on the chain's, `chain_now`.
    fn due_claims(&self, wallet: &Address, now: u64, chain_now: u64) -> Vec<B32> {
        let me = h32(&word(wallet));
        let settle_margin = SETTLE_MARGIN_MS.max(self.chain_span(SETTLE_MARGIN_REAL_MS));
        self.channels
            .stored()
            .served
            .iter()
            .filter(|c| !c.ended && c.provider == me && chain_now < c.settle_at)
            .filter(|c| c.best.as_ref().is_some_and(|b| amount(&b.cumulative) > amount(&c.paid)))
            .filter(|c| now.saturating_sub(c.last_voucher_ms) >= PAUSE_MS)
            .filter(|c| {
                now.saturating_sub(c.claimed_ms) >= CLAIM_GAP_MS
                    || c.settle_at.saturating_sub(chain_now) < settle_margin
            })
            .map(|c| p32(&c.channel_id))
            .collect()
    }
}

/// Follows the channels until the task ends: the ones this computer opened
/// move on as their transactions land, and the ones that pay it are
/// claimed while the wallet is unlocked.
pub async fn claims(state: Weak<crate::ApiState>, desk: Arc<ChainDesk>) {
    let mut tick = tokio::time::interval(CLAIM_EVERY);
    loop {
        tick.tick().await;
        desk.channels.retry();
        desk.follow_paying().await;
        desk.follow_served().await;
        let Some(state) = state.upgrade() else { return };
        let Some(account) = desk.wallet.unlocked() else { continue };
        for id in desk.due_claims(&account, now_ms(), desk.chain_now()) {
            let a = crate::chain::Action { channel: Some(h32(&id)), ..crate::chain::Action::bare("collect") };
            match crate::chain_wallet::send_one(&state, &desk, &account, &a).await {
                Ok(sent) => log::info!("chain: claimed channel {} in {}", h32(&id), h32(&sent.tx_id)),
                Err(r) => {
                    let (code, why) = crate::chain_wallet::refusal(r).await;
                    log::info!("chain: no claim of channel {}: {why} ({code})", h32(&id));
                    // Wait the gap before trying again.
                    desk.channels.change(|s| {
                        if let Some(c) = s.served.iter_mut().find(|c| c.channel_id == h32(&id)) {
                            c.claimed_ms = now_ms();
                        }
                    });
                }
            }
        }
    }
}

fn text(base: u128) -> String {
    ai_chain::wallet::amount_text(base)
}

/// `GET /ai/v1/chain/channels`: the channels this computer opened, and
/// those that pay it, as the file holds them.
pub(crate) fn list(ctx: &crate::routes::Ctx) -> crate::reply::Reply {
    let d = crate::chain::desk(ctx)?;
    let st = d.channels.stored();
    let paying: Vec<serde_json::Value> = st
        .paying
        .iter()
        .rev()
        .map(|p| {
            let at = p.progress.progress();
            serde_json::json!({
                "channelId": p.channel_id, "openTx": p.open_tx, "provider": p.provider, "state": p.state,
                "problem": p.problem, "deposited": p.deposited, "depositedText": text(amount(&p.deposited)),
                "spent": at.charged.to_string(), "spentText": text(at.charged),
                "authorized": at.authorized.to_string(), "authorizedText": text(at.authorized),
                "paid": p.paid, "paidText": text(amount(&p.paid)), "expiresAt": p.expires_at, "settleAt": p.settle_at,
                "closeHeld": p.close.is_some(),
                "closeFinalText": p.close.as_ref().map(|c| text(amount(&c.final_paid))),
                "closeTx": p.close_tx,
            })
        })
        .collect();
    let served: Vec<serde_json::Value> = st
        .served
        .iter()
        .rev()
        .map(|c| {
            let at = c.progress.progress();
            let best = c.best.as_ref().map_or(0, |b| amount(&b.cumulative));
            serde_json::json!({
                "channelId": c.channel_id, "payer": format!("0x{}", &c.payer[26..]), "deposited": c.deposited,
                "depositedText": text(amount(&c.deposited)), "charged": at.charged.to_string(),
                "chargedText": text(at.charged), "best": best.to_string(), "bestText": text(best),
                "paid": c.paid, "paidText": text(amount(&c.paid)),
                "claimableText": text(best.saturating_sub(amount(&c.paid))),
                "expiresAt": c.expires_at, "settleAt": c.settle_at, "claimTx": c.claim_tx, "ended": c.ended,
            })
        })
        .collect();
    Ok(crate::reply::json(
        hyper::StatusCode::OK,
        &serde_json::json!({
            "paying": paying, "served": served, "problem": d.channels.problem(),
            "currencyLine": crate::chain::FAKE6529_LINE,
        }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_round_trips_through_the_file() {
        let p = Progress { authorized: 5, charged: 3, seq: 9, last_receipt: [4; 32] };
        assert_eq!(ProgressFile::of(&p).progress(), p);
        assert_eq!(ProgressFile::default().progress(), Progress::default());
    }

    /// A file that can't be parsed is never written over: its channels and
    /// vouchers stay until someone fixes it.
    #[test]
    fn a_file_that_doesnt_parse_is_left_alone() {
        let dir = std::env::temp_dir().join(format!("ai-api-channels-broken-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = channels_path(&dir);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"{ not json").unwrap();
        let book = ChannelBook::open(Some(&dir));
        assert!(book.problem().unwrap().contains("doesn't parse"));
        book.change(|s| s.served.clear());
        assert_eq!(std::fs::read(&path).unwrap(), b"{ not json");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The pause and the gap count on this computer's clock, the settling
    /// on the chain's.
    #[test]
    fn a_claim_waits_on_this_computer_s_clock_and_stops_at_the_chain_s_settling() {
        let settings = crate::chain::ChainSettings {
            api: "http://127.0.0.1:9".into(),
            network: None,
            refresh: Duration::from_secs(60),
            max_lag: Duration::from_secs(3_600),
            max_fee: 1,
            data_dir: None,
            clock: crate::chain::ChainClock::Chain,
        };
        let d = ChainDesk::new(settings, reqwest::Client::builder().build().unwrap());
        let me = Address([7; 20]);
        let h = 3_600_000;
        // The chain's clock runs far ahead of this computer's.
        let (now, chain) = (10 * h, 1_000 * h);
        d.channels.change(|s| {
            s.served.push(Served {
                channel_id: h32(&[1; 32]),
                payer: Address([4; 20]).to_string(),
                provider: h32(&word(&me)),
                deposited: "100".into(),
                paid: "0".into(),
                key_type: 2,
                key: h32(&[2; 32]),
                expires_at: chain + 10 * h,
                settle_at: chain + 11 * h,
                progress: ProgressFile::default(),
                best: Some(VoucherFile {
                    cumulative: "5".into(),
                    increase: "5".into(),
                    seq: 1,
                    last_receipt: h32(&[0; 32]),
                    issued_at: now,
                    sig: "0x".into(),
                }),
                last_voucher_ms: now,
                read_ms: 0,
                claim_tx: None,
                claimed_ms: 0,
                ended: false,
            })
        });
        assert!(d.due_claims(&me, now, chain).is_empty(), "the stream hasn't paused yet");
        assert_eq!(d.due_claims(&me, now + PAUSE_MS, chain).len(), 1);
        assert!(d.due_claims(&me, now + PAUSE_MS, chain + 11 * h).is_empty(), "settled by the chain's clock");
    }

    #[test]
    fn the_file_keeps_what_changes() {
        let dir = std::env::temp_dir().join(format!("ai-api-channels-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let book = ChannelBook::open(Some(&dir));
        assert_eq!(book.stored(), Stored::default());
        book.change(|s| {
            s.paying.push(Paying {
                channel_id: h32(&[1; 32]),
                open_tx: h32(&[2; 32]),
                provider: Address([3; 20]).to_string(),
                payer: Address([4; 20]).to_string(),
                deposited: "100".into(),
                paid: "0".into(),
                expires_at: 10,
                settle_at: 20,
                state: "open".into(),
                problem: None,
                progress: ProgressFile::default(),
                close: None,
                close_tx: None,
            })
        });
        let again = ChannelBook::open(Some(&dir));
        assert_eq!(again.stored().paying.len(), 1);
        assert_eq!(again.stored().paying[0].deposited, "100");
        let _ = std::fs::remove_dir_all(&dir);
    }
    /// A champion's channel pays only the champion's requests, and the
    /// champion's requests pay only on its channels.
    #[test]
    fn a_champions_channel_is_kept_apart() {
        let dir = std::env::temp_dir().join(format!("ai-api-channels-apart-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let settings = crate::chain::ChainSettings {
            api: "http://127.0.0.1:9".into(),
            network: Some([9; 32]),
            refresh: Duration::from_secs(60),
            max_lag: Duration::from_secs(3_600),
            max_fee: 1,
            data_dir: Some(dir.clone()),
            clock: crate::chain::ChainClock::Computer,
        };
        let d = ChainDesk::new(settings, reqwest::Client::builder().build().unwrap());
        let (provider, founder, champion) = (Address([3; 20]), Address([4; 20]), Address([5; 20]));
        let paying = |id: u8, payer: &Address| Paying {
            channel_id: h32(&[id; 32]),
            open_tx: h32(&[id; 32]),
            provider: provider.to_string(),
            payer: payer.to_string(),
            deposited: "100".into(),
            paid: "0".into(),
            expires_at: u64::MAX,
            settle_at: 0,
            state: "open".into(),
            problem: None,
            progress: ProgressFile::default(),
            close: None,
            close_tx: None,
        };
        // The champion's channel comes first, so a request with no payer
        // would take it if nothing kept it apart.
        d.channels.change(|s| s.paying.extend([paying(1, &champion), paying(2, &founder)]));
        d.keep_apart([champion]);
        let pw = word(&provider);
        let got = |payer: Option<&B32>| d.payer_channel(&pw, payer, 1).map(|(c, _)| c.channel_id[0]);
        assert_eq!(got(None), Some(2), "the founder's requests pay on the founder's channel");
        assert_eq!(got(Some(&word(&champion))), Some(1), "the champion's on its own");
        assert_eq!(got(Some(&word(&Address([6; 20])))), None, "another payer has none");
        d.keep_apart([]);
        assert_eq!(got(None), Some(1), "once nothing is kept apart, the first channel pays");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
