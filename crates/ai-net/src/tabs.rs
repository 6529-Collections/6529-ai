//! Vouchers on the network without the chain: `ai-pay`'s tabs, each in
//! place of a channel the chain doesn't carry yet.
//!
//! On `/6529/ai/2/infer` a requester signs an opening voucher in `open`, a
//! voucher whenever [`PayerTab::on_tokens`] says one is due while the reply
//! streams, and an `ack` that names the typed receipt it took. The provider
//! checks each one as the chain's claim would ([`ProviderMeter::take`]),
//! and checks that the `ack` names the receipt it signed.
//!
//! What a tab is, until the chain carries channels:
//! - its ID is 32 random bytes the requester draws, which name no channel
//!   on any chain, so no voucher signed on it can be redeemed;
//! - offers carry no price, so every voucher authorizes 0 and every
//!   receipt charges 0. No money moves;
//! - the provider takes the first pay key that signs on a tab as that tab's
//!   key, and refuses a voucher another key signs on it;
//! - it lives in memory on both sides. A requester puts a tab back for its
//!   next request only once the typed receipt that ended its last one
//!   checked, and draws a new tab otherwise, so a tab whose receipts no
//!   longer chain, after a stream broke or a provider restarted, is never
//!   used again.
//!
//! A tab carries one stream at a time, as [`PayerTab`] does, so a requester
//! keeps up to [`MAX_TABS_EACH`] tabs open with each serving key. Past
//! that, a request goes without a voucher. The requester signs with its pay
//! key, `keys/pay.key` in the data folder, an Ed25519 key (keyType 2) made
//! on this computer.
//!
//! With the chain's channels, [`Channels`] gives a tab a real channel:
//! - a requester with an open channel to a provider's account pays on it,
//!   at the offer's prices, one stream at a time, and resumes from the
//!   totals it reached before. It dates each voucher at a time the chain
//!   has reached ([`Channels::issued_at_ms`]). Without a channel, a priced
//!   offer gets no voucher;
//! - a provider reads the channel's record, takes vouchers up to its
//!   deposit under its voucher key, dated at most
//!   [`ServedChannel::issued_ahead_ms`] past its view of the chain's time,
//!   and keeps its best voucher to claim. It refuses a stream of a priced
//!   model with no channel of its own;
//! - after each receipt the provider signs a close at what it charged, or
//!   what it claimed if more, which the requester keeps and can send.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use ai_keys::B32;
use ai_pay::messages::{AiChannelClose, AiVoucher, PayKey, PaySigner};
use ai_pay::tab::{
    ChannelView, KeySlot, PayerTab, Prices, Progress, ProviderMeter, ReceiptMoney, SignedVoucher, Terms,
};

use crate::services::BoxFuture;

use crate::frames::VoucherWire;
use crate::host::lock;
use crate::signed::{hex32, parse32, random32};

/// The tabs a requester keeps open with one serving key at most: streams it
/// runs to that key at once with a voucher.
pub const MAX_TABS_EACH: usize = 16;
/// The tabs a provider keeps at most. Past it, the one used longest ago is
/// forgotten: its next voucher starts it again, and the requester then finds
/// that its receipts no longer chain and draws a new tab.
pub const MAX_PROVIDER_TABS: usize = 4096;

/// The prices on the network without the chain: offers carry none.
pub const PRICES: Prices = Prices { in_per_m: 0, out_per_m: 0 };

/// The terms of every tab: [`PRICES`], with `ai-pay`'s default credit
/// window and voucher interval.
pub fn terms() -> Terms {
    Terms::new(PRICES)
}

/// A channel on the chain, as its record gives it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChainChannel {
    /// The chain's NETWORK_ID, which its vouchers and closes are signed for.
    pub network_id: B32,
    pub channel_id: B32,
    /// The buyer's and the provider's address words.
    pub payer: B32,
    pub provider: B32,
    pub deposited: u128,
    /// What the provider has claimed so far.
    pub paid: u128,
    /// The one voucher key.
    pub key: PayKey,
    /// The end date: the provider serves until then. Unix ms.
    pub expires_at: u64,
    /// Claims and closes count until then.
    pub settle_at: u64,
}

impl ChainChannel {
    fn view(&self) -> ChannelView {
        ChannelView {
            channel_id: self.channel_id,
            provider: self.provider,
            deposited: self.deposited,
            paid: self.paid,
            keys: vec![KeySlot { key: self.key, remove_at: 0 }],
            open: true,
            expires_at: self.expires_at,
            revoked: vec![],
        }
    }
}

/// A provider's channel as [`Channels::provider_channel`] gives it: the
/// record, how far this provider got on it, the best voucher it holds, and
/// how far past the chain's time now a voucher on it may be dated.
#[derive(Clone, Debug)]
pub struct ServedChannel {
    pub channel: ChainChannel,
    pub progress: Progress,
    pub best: Option<SignedVoucher>,
    /// [`ai_pay::tab::ISSUED_AHEAD_MS`], or that much real time at the pace
    /// of a chain clock that runs fast, in the chain's milliseconds.
    pub issued_ahead_ms: u64,
}

/// One provider update, run with the channels file held for writing.
/// Take the tab lock inside the update, never across a call to the book.
pub type ProviderUpdate<'a> = dyn FnMut() -> Result<(Progress, Option<SignedVoucher>), String> + 'a;

/// What changes the provider's record.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Record {
    /// Take an opening voucher, a later voucher or an acknowledgement.
    Voucher,
    /// Save work already covered, even if an earlier write failed.
    Finish,
}

/// What to tell a peer while a channel record is unavailable.
pub const TRY_LATER: &str = "the provider cannot take a voucher right now. Try again later";

/// The chain's channels as this computer holds them, both sides: what the
/// service's wallet opened, and what pays this computer.
pub trait Channels: Send + Sync {
    /// The open channel this computer's wallet holds with the provider
    /// whose account's address word is `provider`, open at `now_ms`, and how
    /// far its vouchers and receipts got. With `payer`, an address word,
    /// only a channel that payer opened; without, a channel of any payer
    /// the source doesn't keep apart.
    fn payer_channel(&self, provider: &B32, payer: Option<&B32>, now_ms: u64) -> Option<(ChainChannel, Progress)>;
    /// Keeps how far the requester got on a channel.
    fn payer_progress(&self, channel_id: &B32, progress: &Progress);
    /// Keeps a close the provider's wallet signed, which the requester's
    /// wallet can send.
    fn payer_close(&self, close: &AiChannelClose, provider_sig: &[u8]);
    /// Channel `id` of this provider, from the chain, with how far this
    /// provider got on it: None when there is none, or it is another
    /// provider's.
    fn provider_channel<'a>(&'a self, id: &'a B32) -> BoxFuture<'a, Option<ServedChannel>>;
    /// Keeps how far the provider got on a channel, and its best voucher.
    fn provider_progress(&self, channel_id: &B32, progress: &Progress, best: Option<&SignedVoucher>);
    /// Check the record, take one step and keep the result together.
    /// File-backed providers serialize this with their writes and retries.
    ///
    /// # Errors
    ///
    /// The book cannot take a voucher now, or the step failed its checks.
    fn provider_update(&self, id: &B32, _kind: Record, step: &mut ProviderUpdate<'_>) -> Result<(), String> {
        let (progress, best) = step()?;
        self.provider_progress(id, &progress, best.as_ref());
        Ok(())
    }
    /// Whether a new paid request must wait for the channels file.
    fn provider_paused(&self) -> bool {
        false
    }
    /// The provider's wallet's signature over a close, while it can sign.
    fn provider_close(&self, close: &AiChannelClose) -> Option<Vec<u8>>;
    /// "Now" for a chain channel's end date, Unix ms: this computer's
    /// clock, unless the chain's runs apart from it.
    fn chain_now_ms(&self) -> u64 {
        crate::now_ms()
    }
    /// The date a voucher on a chain channel carries, `issuedAt`, Unix ms:
    /// a time the chain has reached, so that the provider can claim it from
    /// the next block on. The chain refuses a claim of a voucher dated
    /// after the claim's block.
    fn issued_at_ms(&self) -> u64 {
        self.chain_now_ms()
    }
}

/// The close a provider signs after a receipt: at the newest voucher's
/// total, `authorized`, or at what it claimed when that is more, until the
/// channel settles. The provider claims the newest voucher, a credit
/// window past what the receipts charged, so a close at the charged total
/// would fall below what it claimed, and the chain refuses a close below
/// `paid`.
pub fn close_after(channel: &ChainChannel, authorized: u128) -> AiChannelClose {
    AiChannelClose {
        channel_id: channel.channel_id,
        provider: channel.provider,
        final_paid: authorized.max(channel.paid).min(channel.deposited),
        valid_until: channel.settle_at,
    }
}

/// A voucher as the stream carries it.
pub fn to_wire(v: &SignedVoucher, key: &PayKey) -> VoucherWire {
    let x = &v.voucher;
    let word = match key {
        PayKey::Secp256k1(w) => *w,
        PayKey::Ed25519(k) => *k,
    };
    VoucherWire {
        channel_id: hex32(&x.channel_id),
        cumulative: x.cumulative.to_string(),
        increase: x.increase.to_string(),
        seq: x.seq,
        last_receipt: hex32(&x.last_receipt),
        issued_at: x.issued_at,
        key_type: key.key_type(),
        key: hex32(&word),
        sig: ai_keys::hex::encode0x(&v.sig),
    }
}

fn amount(what: &str, s: &str) -> Result<u128, String> {
    if s.is_empty() || s.len() > 39 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("the voucher's {what} is a decimal string of at most 39 digits"));
    }
    s.parse::<u128>().map_err(|e| format!("the voucher's {what}: {e}"))
}

/// The voucher a stream carried, for the provider whose account's address
/// word is `provider`, and the key it names. Its signature is checked by
/// [`ProviderMeter::take`].
///
/// # Errors
///
/// A field that doesn't parse.
pub fn from_wire(w: &VoucherWire, provider: B32) -> Result<(SignedVoucher, PayKey), String> {
    let channel_id = parse32(&w.channel_id).map_err(|e| format!("the voucher's channel: {e}"))?;
    let last_receipt = parse32(&w.last_receipt).map_err(|e| format!("the voucher's lastReceipt: {e}"))?;
    let key = PayKey::new(w.key_type, parse32(&w.key).map_err(|e| format!("the voucher's key: {e}"))?)?;
    if w.sig.len() > 2 + 2 * 65 {
        return Err("the voucher's signature is at most 65 bytes".into());
    }
    let sig = ai_keys::hex::decode(&w.sig).map_err(|e| format!("the voucher's signature: {e}"))?;
    let voucher = AiVoucher {
        channel_id,
        provider,
        cumulative: amount("cumulative", &w.cumulative)?,
        increase: amount("increase", &w.increase)?,
        seq: w.seq,
        last_receipt,
        issued_at: w.issued_at,
    };
    Ok((SignedVoucher { voucher, sig }, key))
}

/// This computer's pay key: `keys/pay.key` in `data_dir`, made the first
/// time, or a key that lasts as long as the host without one.
///
/// # Errors
///
/// The file can't be written, or is damaged.
pub fn pay_signer(data_dir: Option<&Path>) -> Result<PaySigner, String> {
    match data_dir {
        Some(d) => ai_keys::serving::ServingKey::load_or_create_at(&ai_keys::serving::pay_key_path(d), "pay key")
            .map(PaySigner::from_key)
            .map_err(|e| format!("the pay key: {e}")),
        None => Ok(PaySigner::from_secret(random32()?)),
    }
}

/// A tab a request has taken, which it gives back with
/// [`PayerTabs::give_back`] once its typed receipt checked.
pub struct TakenTab {
    pub tab: PayerTab,
    key: [u8; 32],
    /// A provider can lose its in-memory free tabs between connections.
    session: Option<Arc<()>>,
    /// A tab on a chain channel keeps its progress there after each voucher.
    chain: Option<Arc<dyn Channels>>,
}

impl TakenTab {
    /// The date of a voucher signed at `now_ms` on this computer's clock:
    /// that, or on a chain channel [`Channels::issued_at_ms`], a time the
    /// chain has reached.
    fn dated(&self, now_ms: u64) -> u64 {
        self.chain.as_ref().map_or(now_ms, |c| c.issued_at_ms())
    }

    /// The opening voucher of a request whose input is at most `n_in`
    /// tokens, as the stream carries it.
    ///
    /// # Errors
    ///
    /// When the tab can't authorize it: never at price 0.
    pub fn open(&mut self, n_in: u64, now_ms: u64) -> Result<VoucherWire, String> {
        let v = self.tab.open(n_in, self.dated(now_ms))?;
        self.keep();
        Ok(to_wire(&v, &self.tab.pay_key()))
    }

    /// The voucher due once `n_out` tokens have come, if one is.
    pub fn on_tokens(&mut self, n_out: u64, now_ms: u64) -> Option<VoucherWire> {
        let key = self.tab.pay_key();
        let at = self.dated(now_ms);
        let v = self.tab.on_tokens(n_out, at).map(|v| to_wire(&v, &key));
        if v.is_some() {
            self.keep();
        }
        v
    }

    /// Whether the tab pays on a channel of the chain.
    pub fn on_chain(&self) -> bool {
        self.chain.is_some()
    }

    /// Keeps a chain channel's progress, so a total once signed is never
    /// signed lower.
    fn keep(&self) {
        if let Some(c) = &self.chain {
            c.payer_progress(&self.tab.channel_id, &self.tab.progress());
        }
    }

    /// Keeps the close the provider signed after the receipt.
    pub fn take_close(&self, close: &AiChannelClose, sig: &[u8]) {
        if let Some(c) = &self.chain {
            c.payer_close(close, sig);
        }
    }

    /// Checks the typed receipt's money fields against the tab, and returns
    /// the `ack` that names it.
    ///
    /// # Errors
    ///
    /// What doesn't add up. The request then gives the tab up.
    pub fn on_receipt(&mut self, money: &ReceiptMoney, n_out: u64, now_ms: u64) -> Result<VoucherWire, String> {
        let v = self.tab.on_receipt(money, n_out, self.dated(now_ms))?;
        self.keep();
        Ok(to_wire(&v, &self.tab.pay_key()))
    }

    pub fn channel_id(&self) -> B32 {
        self.tab.channel_id
    }
}

/// A requester's tabs with each serving key it sends to.
pub struct PayerTabs {
    signer: PaySigner,
    network_id: B32,
    st: Mutex<HashMap<[u8; 32], KeyTabs>>,
    channels: std::sync::RwLock<Option<Arc<dyn Channels>>>,
    /// The chain channels a stream pays on now: one at a time each.
    busy: Mutex<std::collections::HashSet<B32>>,
}

#[derive(Default)]
struct KeyTabs {
    idle: Vec<TakenTab>,
    /// Tabs taken by requests that run now.
    out: usize,
}

impl PayerTabs {
    pub fn new(signer: PaySigner, network_id: B32) -> PayerTabs {
        PayerTabs { signer, network_id, st: Mutex::default(), channels: Default::default(), busy: Mutex::default() }
    }

    /// Sets where the chain's channels come from.
    pub fn set_channels(&self, channels: Option<Arc<dyn Channels>>) {
        *self.channels.write().unwrap_or_else(|p| p.into_inner()) = channels;
    }

    pub(crate) fn channels(&self) -> Option<Arc<dyn Channels>> {
        self.channels.read().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// The pay key that signs this computer's vouchers.
    pub fn pay_key(&self) -> PayKey {
        self.signer.pay_key()
    }

    /// A tab for a request to the serving key `key` of the provider whose
    /// account's address word is `provider`: an idle one, or a new one while
    /// fewer than [`MAX_TABS_EACH`] are open. None past that.
    pub fn take(&self, key: [u8; 32], provider: B32) -> Option<TakenTab> {
        self.take_priced(key, provider, PRICES, None)
    }

    /// A tab for a request at `prices`. With an open chain channel to the
    /// provider's account, of `payer` when it names one, the tab pays on
    /// it, while no other stream does; a priced offer gets no tab without
    /// one.
    pub fn take_priced(&self, key: [u8; 32], provider: B32, prices: Prices, payer: Option<&B32>) -> Option<TakenTab> {
        self.take_in(key, provider, prices, payer, None)
    }

    fn take_in(
        &self,
        key: [u8; 32],
        provider: B32,
        prices: Prices,
        payer: Option<&B32>,
        session: Option<Arc<()>>,
    ) -> Option<TakenTab> {
        if let Some(ch) = self.channels() {
            if let Some((c, at)) = ch.payer_channel(&provider, payer, crate::now_ms()) {
                if !lock(&self.busy).insert(c.channel_id) {
                    return None;
                }
                let tab = PayerTab::resume(
                    c.channel_id,
                    provider,
                    c.deposited,
                    Terms::new(prices),
                    c.network_id,
                    self.signer.clone(),
                    &at,
                );
                return Some(TakenTab { tab, key, session: None, chain: Some(ch) });
            }
        }
        if !prices.is_free() {
            return None;
        }
        let mut st = lock(&self.st);
        let k = st.entry(key).or_default();
        // Check on take, so even a receipt that arrives after a
        // reconnect cannot put an old tab back into use. Outstanding
        // requests still count against the same serving key's limit.
        k.idle.retain(|t| {
            t.tab.provider == provider
                && match (&session, &t.session) {
                    (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                    (None, None) => true,
                    _ => false,
                }
        });
        if let Some(taken) = k.idle.pop() {
            k.out += 1;
            return Some(taken);
        }
        if k.out >= MAX_TABS_EACH {
            return None;
        }
        let channel_id = random32().ok()?;
        k.out += 1;
        let tab = PayerTab::new(channel_id, provider, u128::MAX, terms(), self.network_id, self.signer.clone());
        Some(TakenTab { tab, key, session, chain: None })
    }

    /// Ends a request's use of its tab. `chained` is true when the typed
    /// receipt that ended it checked: the tab is kept for the next request.
    /// Otherwise it is dropped.
    pub fn give_back(&self, taken: TakenTab, chained: bool) {
        // A chain channel keeps what it reached whether or not the receipt
        // checked: its totals never go back.
        if taken.chain.is_some() {
            taken.keep();
            lock(&self.busy).remove(&taken.tab.channel_id);
            return;
        }
        let mut st = lock(&self.st);
        let k = st.entry(taken.key).or_default();
        k.out = k.out.saturating_sub(1);
        if chained && k.idle.len() < MAX_TABS_EACH {
            k.idle.push(taken);
        }
    }
}

/// A request's use of a tab, which gives the tab back when it ends: kept
/// for the next request when `chained` was set, dropped otherwise.
pub struct TabUse<'a> {
    tabs: &'a PayerTabs,
    taken: Option<TakenTab>,
    /// Set once the typed receipt that ended the request checked.
    pub chained: bool,
}

impl TabUse<'_> {
    pub fn tab(&mut self) -> Option<&mut TakenTab> {
        self.taken.as_mut()
    }
}

impl Drop for TabUse<'_> {
    fn drop(&mut self) {
        if let Some(t) = self.taken.take() {
            self.tabs.give_back(t, self.chained);
        }
    }
}

impl PayerTabs {
    /// A tab for a request, as [`PayerTabs::take`], given back when the
    /// use ends.
    pub fn use_tab(&self, key: [u8; 32], provider: B32) -> Option<TabUse<'_>> {
        self.take(key, provider).map(|t| TabUse { tabs: self, taken: Some(t), chained: false })
    }

    pub(crate) fn use_connected(
        &self,
        key: [u8; 32],
        provider: B32,
        prices: Prices,
        payer: Option<&B32>,
        session: Arc<()>,
    ) -> Option<TabUse<'_>> {
        self.take_in(key, provider, prices, payer, Some(session)).map(|t| TabUse {
            tabs: self,
            taken: Some(t),
            chained: false,
        })
    }

    /// A tab at `prices`, as [`PayerTabs::take_priced`], given back when the
    /// use ends.
    pub fn use_priced(&self, key: [u8; 32], provider: B32, prices: Prices, payer: Option<&B32>) -> Option<TabUse<'_>> {
        self.take_priced(key, provider, prices, payer).map(|t| TabUse { tabs: self, taken: Some(t), chained: false })
    }
}

/// One tab as the provider keeps it.
pub struct ProviderTab {
    pub meter: ProviderMeter,
    pub key: PayKey,
    /// The chain's record, for a tab that is a channel there.
    pub chain: Option<ChainChannel>,
    /// The receipt signed last, until the requester's `ack` or its next
    /// opening voucher names it: only then does the meter move on to it,
    /// so a receipt that never arrived doesn't put the two out of step.
    pub pending: Option<(ReceiptMoney, B32)>,
}

impl ProviderTab {
    /// Moves the meter on to the pending receipt when `named`, the newest
    /// receipt the requester accepted, is it; drops it otherwise.
    fn settle_pending(&mut self, named: &B32) {
        if let Some((money, digest)) = self.pending.take() {
            if digest == *named {
                self.meter.signed(&money, digest);
            }
        }
    }
}

/// A tab, and when a stream last opened on it.
struct Kept {
    tab: Arc<Mutex<ProviderTab>>,
    used: u64,
}

/// A provider's tabs, by channel ID. Each tab has its own lock, held while
/// the provider signs the receipt that moves it on, so a tab's receipts
/// chain in the order they are signed.
pub struct ProviderTabs {
    network_id: B32,
    st: Mutex<HashMap<B32, Kept>>,
}

impl ProviderTabs {
    pub fn new(network_id: B32) -> ProviderTabs {
        ProviderTabs { network_id, st: Mutex::default() }
    }

    /// Takes the opening voucher of a stream on the provider whose account's
    /// address word is `provider`, and returns its tab: a new one when the
    /// channel is new here, bound to the key that signed.
    ///
    /// # Errors
    ///
    /// The voucher doesn't parse or check, or another key signed on the tab.
    pub fn open(&self, w: &VoucherWire, provider: B32, now_ms: u64) -> Result<Arc<Mutex<ProviderTab>>, String> {
        self.open_on(w, provider, now_ms, None, PRICES)
    }

    /// Takes the opening voucher as [`ProviderTabs::open`] does, on the
    /// chain channel `served` when the voucher names one of this provider's,
    /// at `prices`. A priced model takes no voucher off the chain.
    ///
    /// # Errors
    ///
    /// As [`ProviderTabs::open`], a voucher another key than the channel's
    /// signed, or a priced model with no channel.
    pub fn open_on(
        &self,
        w: &VoucherWire,
        provider: B32,
        now_ms: u64,
        served: Option<ServedChannel>,
        prices: Prices,
    ) -> Result<Arc<Mutex<ProviderTab>>, String> {
        let (v, key) = from_wire(w, provider)?;
        if served.is_none() && !prices.is_free() {
            return Err("this model is priced: open a channel to this provider on the 6529 chain first".into());
        }
        if let Some(s) = &served {
            if s.channel.key != key || s.channel.provider != provider {
                return Err("the voucher isn't signed by the channel's voucher key, or the channel is another's".into());
            }
        }
        // A chain channel's vouchers are signed for the chain's network.
        let net = served.as_ref().map_or(self.network_id, |s| s.channel.network_id);
        // Checked before the table changes: a voucher its key didn't sign
        // neither adds a tab nor pushes another out.
        if !key.verifies(&v.voucher.digest(&net), &v.sig) {
            return Err("the voucher's signature doesn't check against its key".into());
        }
        let held = {
            let mut st = lock(&self.st);
            // When a tab was used counts on this computer's clock, whatever
            // clock the meter checks a channel's end date on.
            st.get_mut(&v.voucher.channel_id).map(|k| {
                k.used = crate::now_ms();
                k.tab.clone()
            })
        };
        if let Some(tab) = held {
            let mut t = lock(&tab);
            if t.chain.is_some() != served.is_some() {
                return Err("the voucher and the saved tab disagree on whether this is a chain channel".into());
            }
            if t.key != key {
                return Err("another pay key signs on this tab".into());
            }
            // A new stream runs at the prices in force now, and on the
            // channel's record as read now: a claim may have raised `paid`.
            t.meter.terms = Terms::new(prices);
            if let Some(s) = served {
                t.meter.channel.paid = s.channel.paid;
                t.meter.channel.deposited = s.channel.deposited;
                t.meter.issued_ahead_ms = s.issued_ahead_ms;
                t.chain = Some(s.channel);
            }
            t.settle_pending(&v.voucher.last_receipt);
            t.meter.take(&v, now_ms)?;
            drop(t);
            return Ok(tab);
        }
        // A new tab joins the table only once its first voucher is taken.
        let (mut meter, chain) = match served {
            Some(s) => {
                let mut m = ProviderMeter::resume(s.channel.view(), Terms::new(prices), net, &s.progress, s.best);
                m.issued_ahead_ms = s.issued_ahead_ms;
                (m, Some(s.channel))
            }
            None => {
                let view = ChannelView {
                    channel_id: v.voucher.channel_id,
                    provider,
                    deposited: u128::MAX,
                    paid: 0,
                    keys: vec![KeySlot { key, remove_at: 0 }],
                    open: true,
                    expires_at: u64::MAX,
                    revoked: vec![],
                };
                (ProviderMeter::new(view, terms(), self.network_id, 0, [0; 32]), None)
            }
        };
        meter.take(&v, now_ms)?;
        let tab = Arc::new(Mutex::new(ProviderTab { meter, key, chain, pending: None }));
        let mut st = lock(&self.st);
        if !st.contains_key(&v.voucher.channel_id) && st.len() >= MAX_PROVIDER_TABS {
            // The tab used longest ago that no stream holds now: one a
            // stream holds would start again from nothing on its next open.
            let oldest = st
                .iter()
                .filter(|(_, k)| Arc::strong_count(&k.tab) == 1)
                .min_by_key(|(_, k)| k.used)
                .map(|(id, _)| *id);
            match oldest {
                Some(id) => {
                    st.remove(&id);
                }
                None => return Err(format!("all {MAX_PROVIDER_TABS} tabs kept here have a stream open")),
            }
        }
        // Another stream may have opened the same tab meanwhile: the first
        // one in stays.
        let kept = st.entry(v.voucher.channel_id).or_insert(Kept { tab: tab.clone(), used: crate::now_ms() });
        if !Arc::ptr_eq(&kept.tab, &tab) {
            return Err("another stream opened this tab at the same time".into());
        }
        Ok(tab)
    }

    /// The number of tabs kept now.
    pub fn len(&self) -> usize {
        lock(&self.st).len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Takes a voucher on `tab`, from a stream already open on it.
///
/// # Errors
///
/// The voucher doesn't parse or check, or names another tab or key.
pub fn take(tab: &Mutex<ProviderTab>, w: &VoucherWire, now_ms: u64) -> Result<(), String> {
    let mut t = lock(tab);
    let (v, key) = from_wire(w, t.meter.channel.provider)?;
    if v.voucher.channel_id != t.meter.channel.channel_id || key != t.key {
        return Err("the voucher is for another tab or key".into());
    }
    t.meter.take(&v, now_ms)
}

/// Takes the `ack` of the receipt whose digest is `digest`.
///
/// # Errors
///
/// As [`take`], or the voucher names another receipt.
pub fn ack(tab: &Mutex<ProviderTab>, w: &VoucherWire, digest: &B32, now_ms: u64) -> Result<(), String> {
    let named = parse32(&w.last_receipt).map_err(|e| format!("the ack's lastReceipt: {e}"))?;
    if named != *digest {
        return Err("the ack names another receipt".into());
    }
    take(tab, w, now_ms)?;
    lock(tab).settle_pending(&named);
    Ok(())
}

fn snapshot(tab: &ProviderTab) -> (Progress, Option<SignedVoucher>) {
    (tab.meter.progress(), tab.meter.best().cloned())
}

impl ProviderTabs {
    /// Takes and saves an opening voucher before another can follow.
    ///
    /// # Errors
    ///
    /// As for [`Self::open_on`], or the provider cannot save vouchers.
    pub fn open_recorded(
        &self,
        channels: Option<&dyn Channels>,
        w: &VoucherWire,
        provider: B32,
        now_ms: u64,
        served: Option<ServedChannel>,
        prices: Prices,
    ) -> Result<Arc<Mutex<ProviderTab>>, String> {
        let Some(id) = served.as_ref().map(|s| s.channel.channel_id) else {
            if (!prices.is_free() || amount("cumulative", &w.cumulative) != Ok(0))
                && channels.is_some_and(Channels::provider_paused)
            {
                return Err(TRY_LATER.into());
            }
            return self.open_on(w, provider, now_ms, None, prices);
        };
        let mut opened = None;
        channels.ok_or(TRY_LATER)?.provider_update(&id, Record::Voucher, &mut || {
            let tab = self.open_on(w, provider, now_ms, served.clone(), prices)?;
            let result = snapshot(&lock(&tab));
            opened = Some(tab);
            Ok(result)
        })?;
        opened.ok_or_else(|| TRY_LATER.into())
    }
}

/// Takes and saves a voucher or the acknowledgement of `receipt`.
///
/// # Errors
///
/// As for [`take`] or [`ack`], or the provider cannot save vouchers.
pub fn take_recorded(
    channels: Option<&dyn Channels>,
    tab: &Mutex<ProviderTab>,
    w: &VoucherWire,
    receipt: Option<&B32>,
    now_ms: u64,
) -> Result<(), String> {
    let apply = || match receipt {
        Some(digest) => ack(tab, w, digest, now_ms),
        None => take(tab, w, now_ms),
    };
    let id = lock(tab).chain.as_ref().map(|c| c.channel_id);
    let Some(id) = id else {
        if amount("cumulative", &w.cumulative) != Ok(0) && channels.is_some_and(Channels::provider_paused) {
            return Err(TRY_LATER.into());
        }
        return apply();
    };
    channels.ok_or(TRY_LATER)?.provider_update(&id, Record::Voucher, &mut || {
        apply()?;
        Ok(snapshot(&lock(tab)))
    })
}

/// Keeps work already covered on a chain channel and returns its close.
pub(crate) fn finish_served(channels: &dyn Channels, tab: &Mutex<ProviderTab>) -> Option<AiChannelClose> {
    let id = lock(tab).chain.as_ref()?.channel_id;
    let mut close = None;
    channels
        .provider_update(&id, Record::Finish, &mut || {
            let t = lock(tab);
            close = t.chain.as_ref().map(|c| close_after(c, t.meter.authorized()));
            Ok(snapshot(&t))
        })
        .ok()?;
    close
}

/// Keeps a chain channel's progress and best voucher with `channels`.
pub fn keep_served(channels: Option<&Arc<dyn Channels>>, tab: &Mutex<ProviderTab>) {
    if let Some(c) = channels {
        finish_served(c.as_ref(), tab);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NET: B32 = [7; 32];
    const PROVIDER: B32 = {
        let mut w = [0u8; 32];
        w[31] = 9;
        w
    };

    #[test]
    fn a_voucher_round_trips_and_its_fields_are_held_to_their_forms() {
        let tabs = PayerTabs::new(PaySigner::from_secret([3; 32]), NET);
        let mut t = tabs.take([1; 32], PROVIDER).unwrap();
        let w = t.open(100, 1_000).unwrap();
        assert_eq!((w.cumulative.as_str(), w.seq, w.key_type), ("0", 1, 2), "price 0 authorizes 0");
        let (v, key) = from_wire(&w, PROVIDER).unwrap();
        assert_eq!(key, tabs.pay_key());
        assert!(key.verifies(&v.voucher.digest(&NET), &v.sig));
        assert!(!key.verifies(&v.voucher.digest(&[8; 32]), &v.sig), "another network");
        for bad in [
            VoucherWire { cumulative: "-1".into(), ..w.clone() },
            VoucherWire { cumulative: "1".repeat(40), ..w.clone() },
            VoucherWire { increase: String::new(), ..w.clone() },
            VoucherWire { key_type: 3, ..w.clone() },
            VoucherWire { sig: format!("0x{}", "00".repeat(66)), ..w.clone() },
            VoucherWire { channel_id: "0x12".into(), ..w.clone() },
        ] {
            assert!(from_wire(&bad, PROVIDER).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_provider_binds_a_tab_to_its_first_key_and_chains_its_vouchers() {
        let payer = PayerTabs::new(PaySigner::from_secret([3; 32]), NET);
        let provider = ProviderTabs::new(NET);
        let mut t = payer.take([1; 32], PROVIDER).unwrap();
        let open = t.open(100, 1_000).unwrap();
        let tab = provider.open(&open, PROVIDER, 1_000).unwrap();
        assert!(provider.open(&open, PROVIDER, 1_000).is_err(), "the same voucher twice: its seq isn't past");
        // Another key signs on the same tab.
        let thief = PayerTabs::new(PaySigner::from_secret([4; 32]), NET);
        let mut other = thief.take([1; 32], PROVIDER).unwrap();
        other.tab = PayerTab::new(t.channel_id(), PROVIDER, u128::MAX, terms(), NET, PaySigner::from_secret([4; 32]));
        let stolen = other.open(100, 1_000).unwrap();
        assert!(provider.open(&stolen, PROVIDER, 1_000).err().unwrap().contains("another pay key"));
        // The receipt and its ack.
        let money = lock(&tab).meter.finish(40, 7);
        let digest = [5; 32];
        lock(&tab).meter.signed(&money, digest);
        let ack_w = t.on_receipt(&ReceiptMoney { digest, ..money.clone() }, 7, 1_001).unwrap();
        assert!(super::ack(&tab, &ack_w, &[6; 32], 1_001).is_err(), "an ack of another receipt");
        super::ack(&tab, &ack_w, &digest, 1_001).unwrap();
        payer.give_back(t, true);
        // The next request takes the same tab, and its receipt chains on.
        let mut again = payer.take([1; 32], PROVIDER).unwrap();
        assert_eq!(again.channel_id(), lock(&tab).meter.channel.channel_id);
        let open2 = again.open(10, 1_002).unwrap();
        let tab2 = provider.open(&open2, PROVIDER, 1_002).unwrap();
        let money2 = lock(&tab2).meter.finish(10, 3);
        assert_eq!(money2.prev_receipt, digest);
        let dropped = again.channel_id();
        payer.give_back(again, false);
        assert_ne!(payer.take([1; 32], PROVIDER).unwrap().channel_id(), dropped, "a tab given back unchained goes");
    }

    /// A receipt the provider signed moves its meter on only once the
    /// requester names it: in its ack, or as the last receipt of its next
    /// opening voucher. One the requester never took is dropped, so the two
    /// stay in step.
    #[test]
    fn a_receipt_counts_once_the_requester_names_it() {
        let payer = PayerTabs::new(PaySigner::from_secret([3; 32]), NET);
        let provider = ProviderTabs::new(NET);
        let mut t = payer.take([1; 32], PROVIDER).unwrap();
        let tab = provider.open(&t.open(100, 1_000).unwrap(), PROVIDER, 1_000).unwrap();
        // Signed, and lost on the way: the requester never names it.
        let money = lock(&tab).meter.finish(40, 7);
        lock(&tab).pending = Some((ReceiptMoney { digest: [5; 32], ..money.clone() }, [5; 32]));
        let open2 = t.open(10, 1_001).unwrap();
        assert_eq!(open2.last_receipt, hex32(&[0; 32]));
        provider.open(&open2, PROVIDER, 1_001).unwrap();
        assert_eq!(lock(&tab).meter.progress().last_receipt, [0; 32], "dropped");
        assert!(lock(&tab).pending.is_none());
        // Signed and taken: the requester's next opening names it.
        let money = lock(&tab).meter.finish(10, 3);
        lock(&tab).pending = Some((ReceiptMoney { digest: [6; 32], ..money.clone() }, [6; 32]));
        t.on_receipt(&ReceiptMoney { digest: [6; 32], ..money }, 3, 1_002).unwrap();
        provider.open(&t.open(10, 1_003).unwrap(), PROVIDER, 1_003).unwrap();
        assert_eq!(lock(&tab).meter.progress().last_receipt, [6; 32], "counted");
    }

    #[test]
    fn free_tabs_chain_only_until_the_last_link_closes() {
        let payer = PayerTabs::new(PaySigner::from_secret([3; 32]), NET);
        let provider = ProviderTabs::new(NET);
        let peer = crate::host::PeerState::default();
        let other_link = peer.free_tabs.clone();
        let take = |link| payer.use_connected([1; 32], PROVIDER, PRICES, None, link).unwrap();
        let mut first = take(peer.free_tabs.clone());
        let t = first.tab().unwrap();
        let id = t.channel_id();
        let signed = provider.open(&t.open(100, 1_000).unwrap(), PROVIDER, 1_000).unwrap();
        let money = lock(&signed).meter.finish(40, 7);
        let digest = [5; 32];
        lock(&signed).meter.signed(&money, digest);
        let ack = t.on_receipt(&ReceiptMoney { digest, ..money }, 7, 1_001).unwrap();
        super::ack(&signed, &ack, &digest, 1_001).unwrap();
        first.chained = true;
        drop(first);
        let mut still_connected = take(other_link);
        let t = still_connected.tab().unwrap();
        assert_eq!(id, t.channel_id());
        let open = t.open(10, 1_002).unwrap();
        assert_eq!(open.last_receipt, hex32(&digest));
        let restarted = ProviderTabs::new(NET);
        let stale = restarted.open(&open, PROVIDER, 1_002).unwrap();
        let unchained = lock(&stale).meter.finish(10, 3);
        assert!(t.on_receipt(&ReceiptMoney { digest: [6; 32], ..unchained }, 3, 1_003).is_err());
        drop(still_connected);

        // A dropped link alone also changes the session. The same
        // provider can still have the old meter in memory.
        let mut idle = take(peer.free_tabs.clone());
        let old = idle.tab().unwrap().channel_id();
        idle.chained = true;
        drop(idle);
        drop(peer);
        let next = crate::host::PeerState::default();
        let mut free = take(next.free_tabs);
        let t = free.tab().unwrap();
        assert_ne!(old, t.channel_id());
        let open = t.open(10, 1_004).unwrap();
        assert_eq!(open.last_receipt, hex32(&[0; 32]));
        for server in [&provider, &restarted] {
            let fresh = server.open(&open, PROVIDER, 1_004).unwrap();
            assert_eq!(lock(&fresh).meter.finish(10, 3).prev_receipt, [0; 32]);
        }
    }

    #[test]
    fn a_reconnect_counts_active_tabs_but_never_reuses_their_late_returns() {
        let payer = PayerTabs::new(PaySigner::from_secret([3; 32]), NET);
        let take = |link| payer.use_connected([1; 32], PROVIDER, PRICES, None, link);
        let old = Arc::new(());
        let next = Arc::new(());
        let mut running: Vec<_> = (0..MAX_TABS_EACH).map(|_| take(old.clone()).unwrap()).collect();
        assert!(take(next.clone()).is_none());
        drop(running.pop().unwrap());
        let mut current = take(next.clone()).unwrap();
        let fresh = current.tab().unwrap().channel_id();
        current.chained = true;
        drop(current);
        for mut late in running {
            late.chained = true;
            drop(late);
        }
        assert_eq!(take(next).unwrap().tab().unwrap().channel_id(), fresh);
    }

    #[test]
    fn a_requester_runs_at_most_its_tabs_with_one_key() {
        let payer = PayerTabs::new(PaySigner::from_secret([3; 32]), NET);
        let taken: Vec<TakenTab> = (0..MAX_TABS_EACH).map(|_| payer.take([1; 32], PROVIDER).unwrap()).collect();
        assert!(payer.take([1; 32], PROVIDER).is_none(), "past the limit, a request goes without a voucher");
        assert!(payer.take([2; 32], PROVIDER).is_some(), "another key has its own");
        for t in taken {
            payer.give_back(t, false);
        }
        assert!(payer.take([1; 32], PROVIDER).is_some());
    }

    #[test]
    fn a_provider_forgets_its_oldest_tab_past_its_limit() {
        let provider = ProviderTabs::new(NET);
        let signer = PaySigner::from_secret([3; 32]);
        let mut first = None;
        for i in 0..=MAX_PROVIDER_TABS as u64 {
            let mut tab = PayerTab::new(random32().unwrap(), PROVIDER, u128::MAX, terms(), NET, signer.clone());
            let w = to_wire(&tab.open(1, i).unwrap(), &signer.pay_key());
            provider.open(&w, PROVIDER, i).unwrap();
            first.get_or_insert(tab.channel_id);
        }
        assert_eq!(provider.len(), MAX_PROVIDER_TABS);
        assert!(!lock(&provider.st).contains_key(&first.unwrap()), "the one used longest ago went");
        // With every tab held by a stream, a new one is refused and none goes.
        let held: Vec<Arc<Mutex<ProviderTab>>> = lock(&provider.st).values().map(|k| k.tab.clone()).collect();
        let mut tab = PayerTab::new(random32().unwrap(), PROVIDER, u128::MAX, terms(), NET, signer.clone());
        let w = to_wire(&tab.open(1, 99_999).unwrap(), &signer.pay_key());
        assert!(provider.open(&w, PROVIDER, 99_999).err().unwrap().contains("stream open"));
        assert_eq!(provider.len(), MAX_PROVIDER_TABS);
        drop(held);
    }

    /// A chain channel, the newest block time the requester read, and the
    /// provider's view of the chain's time.
    struct Stub {
        channel: ChainChannel,
        head: u64,
        view: u64,
    }

    impl Channels for Stub {
        fn payer_channel(&self, provider: &B32, _: Option<&B32>, _: u64) -> Option<(ChainChannel, Progress)> {
            (*provider == self.channel.provider).then(|| (self.channel.clone(), Progress::default()))
        }
        fn payer_progress(&self, _: &B32, _: &Progress) {}
        fn payer_close(&self, _: &AiChannelClose, _: &[u8]) {}
        fn provider_channel<'a>(&'a self, _: &'a B32) -> BoxFuture<'a, Option<ServedChannel>> {
            Box::pin(async { None })
        }
        fn provider_progress(&self, _: &B32, _: &Progress, _: Option<&SignedVoucher>) {}
        fn provider_close(&self, _: &AiChannelClose) -> Option<Vec<u8>> {
            None
        }
        fn chain_now_ms(&self) -> u64 {
            self.view
        }
        fn issued_at_ms(&self) -> u64 {
            self.head
        }
    }

    /// A requester dates its vouchers on a chain channel at the newest
    /// block time it read, not at this computer's clock, and the provider
    /// takes them, for a test chain's clock 34 hours behind this
    /// computer's, a live chain's few seconds of lag, a fast chain clock
    /// ahead, and a provider whose node is a block behind.
    #[test]
    fn a_chain_voucher_carries_the_chain_s_time_and_the_provider_takes_it() {
        use ai_pay::tab::{claimable_at, DATED_AHEAD, ISSUED_AHEAD_MS};
        let signer = PaySigner::from_secret([3; 32]);
        let channel = ChainChannel {
            network_id: NET,
            channel_id: [6; 32],
            payer: [0; 32],
            provider: PROVIDER,
            deposited: 1_000_000_000,
            paid: 0,
            key: signer.pay_key(),
            expires_at: u64::MAX,
            settle_at: u64::MAX,
        };
        let prices = Prices { in_per_m: 1_000_000_000, out_per_m: 1_000_000_000 };
        let (real, h) = (1_796_774_400_000u64, 3_600_000);
        // 60 real seconds on a test chain whose clock runs at 150 times
        // real time.
        let fast = 150 * ISSUED_AHEAD_MS;
        for (case, head, view, ahead) in [
            ("a chain clock 34 hours behind this computer's", real - 34 * h, real - 34 * h + 300_000, fast),
            ("a live chain, its newest block 3 s old", real - 3_000, real, ISSUED_AHEAD_MS),
            ("a fast chain clock 10 days ahead", real + 240 * h, real + 240 * h + 300_000, fast),
            ("a provider whose node is a block behind", real - 3_000, real - 5_000, ISSUED_AHEAD_MS),
        ] {
            let payer = PayerTabs::new(signer.clone(), NET);
            payer.set_channels(Some(Arc::new(Stub { channel: channel.clone(), head, view })));
            let mut t = payer.take_priced([1; 32], PROVIDER, prices, None).unwrap();
            assert!(t.on_chain());
            let open = t.open(100, real).unwrap();
            assert_eq!(open.issued_at, head, "{case}");
            assert!(claimable_at(open.issued_at, head), "{case}: claimable from the next block");
            let served = ServedChannel {
                channel: channel.clone(),
                progress: Progress::default(),
                best: None,
                issued_ahead_ms: ahead,
            };
            let provider = ProviderTabs::new(NET);
            let tab =
                provider.open_on(&open, PROVIDER, view, Some(served), prices).unwrap_or_else(|e| panic!("{case}: {e}"));
            assert_eq!(lock(&tab).meter.issued_ahead_ms, ahead);
            let more = t.on_tokens(200, real + 1_000).unwrap();
            assert_eq!(more.issued_at, head, "{case}");
            super::take(&tab, &more, view).unwrap();
        }
        // Dated at this computer's clock, 34 hours past the chain's, as
        // buyers dated vouchers before, the voucher is refused, as the
        // chain would refuse its claim.
        let mut old =
            PayerTab::new(channel.channel_id, PROVIDER, channel.deposited, Terms::new(prices), NET, signer.clone());
        let dated_now = to_wire(&old.open(100, real).unwrap(), &signer.pay_key());
        let served = ServedChannel {
            channel: channel.clone(),
            progress: Progress::default(),
            best: None,
            issued_ahead_ms: fast,
        };
        let e =
            ProviderTabs::new(NET).open_on(&dated_now, PROVIDER, real - 34 * h, Some(served), prices).err().unwrap();
        assert!(e.starts_with(DATED_AHEAD), "{e}");
    }

    #[test]
    fn a_voucher_that_doesnt_check_leaves_a_full_table_as_it_was() {
        let provider = ProviderTabs::new(NET);
        let signer = PaySigner::from_secret([3; 32]);
        for i in 0..MAX_PROVIDER_TABS as u64 {
            let mut tab = PayerTab::new(random32().unwrap(), PROVIDER, u128::MAX, terms(), NET, signer.clone());
            provider.open(&to_wire(&tab.open(1, i).unwrap(), &signer.pay_key()), PROVIDER, i).unwrap();
        }
        let before: std::collections::BTreeSet<B32> = lock(&provider.st).keys().copied().collect();
        // A forged signature on a fresh tab, and a signature by another key
        // than the one named.
        let mut tab = PayerTab::new(random32().unwrap(), PROVIDER, u128::MAX, terms(), NET, signer.clone());
        let mut forged = to_wire(&tab.open(1, 9_999).unwrap(), &signer.pay_key());
        forged.sig = format!("0x{}", "11".repeat(64));
        assert!(provider.open(&forged, PROVIDER, 9_999).err().unwrap().contains("signature"));
        let other = PaySigner::from_secret([4; 32]);
        let mut tab = PayerTab::new(random32().unwrap(), PROVIDER, u128::MAX, terms(), NET, other);
        let mut named = to_wire(&tab.open(1, 9_999).unwrap(), &signer.pay_key());
        named.key_type = 2;
        assert!(provider.open(&named, PROVIDER, 9_999).is_err());
        let after: std::collections::BTreeSet<B32> = lock(&provider.st).keys().copied().collect();
        assert_eq!(before, after, "no tab added and none pushed out");
    }
}
