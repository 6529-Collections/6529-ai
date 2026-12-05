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

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use ai_keys::B32;
use ai_pay::messages::{AiVoucher, PayKey, PaySigner};
use ai_pay::tab::{ChannelView, KeySlot, PayerTab, Prices, ProviderMeter, ReceiptMoney, SignedVoucher, Terms};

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

/// The voucher a stream carried, for the provider whose account's address
/// word is `provider`, and the key it names. Its signature is checked by
/// [`ProviderMeter::take`].
///
/// # Errors
///
/// A field that doesn't parse.
pub fn from_wire(w: &VoucherWire, provider: B32) -> Result<(SignedVoucher, PayKey), String> {
    let amount = |what: &str, s: &str| -> Result<u128, String> {
        if s.is_empty() || s.len() > 39 || !s.bytes().all(|b| b.is_ascii_digit()) {
            return Err(format!("the voucher's {what} is a decimal string of at most 39 digits"));
        }
        s.parse::<u128>().map_err(|e| format!("the voucher's {what}: {e}"))
    };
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
}

impl TakenTab {
    /// The opening voucher of a request whose input is at most `n_in`
    /// tokens, as the stream carries it.
    ///
    /// # Errors
    ///
    /// When the tab can't authorize it: never at price 0.
    pub fn open(&mut self, n_in: u64, now_ms: u64) -> Result<VoucherWire, String> {
        let v = self.tab.open(n_in, now_ms)?;
        Ok(to_wire(&v, &self.tab.pay_key()))
    }

    /// The voucher due once `n_out` tokens have come, if one is.
    pub fn on_tokens(&mut self, n_out: u64, now_ms: u64) -> Option<VoucherWire> {
        let key = self.tab.pay_key();
        self.tab.on_tokens(n_out, now_ms).map(|v| to_wire(&v, &key))
    }

    /// Checks the typed receipt's money fields against the tab, and returns
    /// the `ack` that names it.
    ///
    /// # Errors
    ///
    /// What doesn't add up. The request then gives the tab up.
    pub fn on_receipt(&mut self, money: &ReceiptMoney, n_out: u64, now_ms: u64) -> Result<VoucherWire, String> {
        let v = self.tab.on_receipt(money, n_out, now_ms)?;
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
}

#[derive(Default)]
struct KeyTabs {
    idle: Vec<PayerTab>,
    /// Tabs taken by requests that run now.
    out: usize,
}

impl PayerTabs {
    pub fn new(signer: PaySigner, network_id: B32) -> PayerTabs {
        PayerTabs { signer, network_id, st: Mutex::default() }
    }

    /// The pay key that signs this computer's vouchers.
    pub fn pay_key(&self) -> PayKey {
        self.signer.pay_key()
    }

    /// A tab for a request to the serving key `key` of the provider whose
    /// account's address word is `provider`: an idle one, or a new one while
    /// fewer than [`MAX_TABS_EACH`] are open. None past that.
    pub fn take(&self, key: [u8; 32], provider: B32) -> Option<TakenTab> {
        let mut st = lock(&self.st);
        let k = st.entry(key).or_default();
        // A tab of another account's key never carries over.
        k.idle.retain(|t| t.provider == provider);
        if let Some(tab) = k.idle.pop() {
            k.out += 1;
            return Some(TakenTab { tab, key });
        }
        if k.out >= MAX_TABS_EACH {
            return None;
        }
        let channel_id = random32().ok()?;
        k.out += 1;
        let tab = PayerTab::new(channel_id, provider, u128::MAX, terms(), self.network_id, self.signer.clone());
        Some(TakenTab { tab, key })
    }

    /// Ends a request's use of its tab. `chained` is true when the typed
    /// receipt that ended it checked: the tab is kept for the next request.
    /// Otherwise it is dropped.
    pub fn give_back(&self, taken: TakenTab, chained: bool) {
        let mut st = lock(&self.st);
        let k = st.entry(taken.key).or_default();
        k.out = k.out.saturating_sub(1);
        if chained && k.idle.len() < MAX_TABS_EACH {
            k.idle.push(taken.tab);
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
}

/// One tab as the provider keeps it.
pub struct ProviderTab {
    pub meter: ProviderMeter,
    pub key: PayKey,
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
        let (v, key) = from_wire(w, provider)?;
        // Checked before the table changes: a voucher its key didn't sign
        // neither adds a tab nor pushes another out.
        if !key.verifies(&v.voucher.digest(&self.network_id), &v.sig) {
            return Err("the voucher's signature doesn't check against its key".into());
        }
        let held = {
            let mut st = lock(&self.st);
            st.get_mut(&v.voucher.channel_id).map(|k| {
                k.used = now_ms;
                k.tab.clone()
            })
        };
        if let Some(tab) = held {
            let mut t = lock(&tab);
            if t.key != key {
                return Err("another pay key signs on this tab".into());
            }
            t.meter.take(&v, now_ms)?;
            drop(t);
            return Ok(tab);
        }
        // A new tab joins the table only once its first voucher is taken.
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
        let mut meter = ProviderMeter::new(view, terms(), self.network_id, 0, [0; 32]);
        meter.take(&v, now_ms)?;
        let tab = Arc::new(Mutex::new(ProviderTab { meter, key }));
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
        let kept = st.entry(v.voucher.channel_id).or_insert(Kept { tab: tab.clone(), used: now_ms });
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
    take(tab, w, now_ms)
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
