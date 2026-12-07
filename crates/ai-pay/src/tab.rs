//! The sums both sides keep while a channel pays for a stream, as
//! specification.md's 4.3 and 6.4 set them out.
//!
//! - **Cumulative.** Each voucher authorizes a total, never an increment.
//!   The provider keeps only the highest, so a voucher lost or sent twice
//!   pays nothing twice.
//! - **The credit window.** The opening voucher authorizes what the channel
//!   was charged so far, the request's input, and `creditTokens` output
//!   tokens. The payer sends a voucher every `voucherEveryTokens` tokens to
//!   stay `creditTokens` ahead. The provider sends a token only while the
//!   charge stays within the newest voucher, so it risks nothing, and the
//!   payer risks at most the input and `creditTokens` of output.
//! - **Receipts.** At the end the provider's receipt states the charge and
//!   the channel's new total. The payer checks both against the prices and
//!   its own count, and acknowledges with a voucher that names the receipt.
//!   Unused authorization carries over to the channel's next request.
//!
//! One stream at a time per channel: the payer sends the next request once
//! the last one's receipt is in.

use ai_keys::B32;

use crate::messages::{AiVoucher, PayKey, PaySigner};

/// A million: prices are per million tokens.
pub const MILLION: u128 = 1_000_000;
/// How far past the provider's view of the chain's time a voucher may be
/// dated (`issuedAt`) and still be taken: 60 seconds. Computers' clocks and
/// nodes' newest blocks differ by a few seconds. The chain refuses a claim
/// of a voucher dated after the claim's block (0x3027 VOUCHER_EARLY), so
/// the provider claims a voucher only once the chain's time has reached
/// its date. On a test chain whose clock runs fast, the allowance is 60
/// real seconds at the chain's pace ([`ProviderMeter::issued_ahead_ms`]).
pub const ISSUED_AHEAD_MS: u64 = 60_000;
/// Why a provider refuses a voucher dated past [`ISSUED_AHEAD_MS`]. A
/// requester that reads it sends its request again once, later.
pub const DATED_AHEAD: &str = "the voucher can't be claimed until later";

/// An offer's prices, in base units of the payment asset per million
/// tokens.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Prices {
    pub in_per_m: u128,
    pub out_per_m: u128,
}

impl Prices {
    /// No price: every request is free.
    pub fn is_free(&self) -> bool {
        self.in_per_m == 0 && self.out_per_m == 0
    }

    /// A request's charge: `floor((nIn x priceIn + nOut x priceOut) /
    /// 1,000,000)`, as part B's vectors compute it.
    pub fn charge(&self, n_in: u64, n_out: u64) -> u128 {
        let a = u128::from(n_in).saturating_mul(self.in_per_m);
        let b = u128::from(n_out).saturating_mul(self.out_per_m);
        a.saturating_add(b) / MILLION
    }
}

/// An offer's terms for paying inside a stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Terms {
    pub prices: Prices,
    /// Output tokens paid for ahead of delivery: 256 unless the offer says.
    pub credit_tokens: u64,
    /// How often the payer sends a voucher during a stream: every 128
    /// tokens unless the offer says.
    pub voucher_every: u64,
}

impl Terms {
    pub fn new(prices: Prices) -> Terms {
        Terms { prices, credit_tokens: 256, voucher_every: 128 }
    }

    fn credit(&self) -> u128 {
        self.prices.charge(0, self.credit_tokens)
    }
}

/// A voucher and its signature.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignedVoucher {
    pub voucher: AiVoucher,
    pub sig: Vec<u8>,
}

/// The money fields of a receipt, which the payer checks.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReceiptMoney {
    pub digest: B32,
    pub channel_id: B32,
    pub prev_receipt: B32,
    pub prices: Prices,
    pub n_in: u64,
    pub n_out: u64,
    pub charge: u128,
    pub cumulative: u128,
}

/// How far one side got on a channel, which it keeps across restarts so
/// that its vouchers' totals only rise and its receipts go on chaining.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    /// The newest voucher's `cumulative`.
    pub authorized: u128,
    /// The newest receipt's `cumulative`.
    pub charged: u128,
    /// The newest voucher's `seq`.
    pub seq: u64,
    /// The newest receipt's digest.
    pub last_receipt: B32,
}

/// The payer's side of one channel.
pub struct PayerTab {
    pub channel_id: B32,
    /// The channel's provider, as an address word.
    pub provider: B32,
    pub terms: Terms,
    pub network_id: B32,
    signer: PaySigner,
    /// The most any voucher can authorize: the channel's deposit.
    deposited: u128,
    /// The newest voucher's `cumulative`.
    authorized: u128,
    /// The newest accepted receipt's `cumulative`.
    charged: u128,
    seq: u64,
    last_receipt: B32,
    /// The open stream: its input tokens as the payer counts them, and the
    /// output count at its last voucher.
    stream_in: u64,
    voucher_at: u64,
}

impl PayerTab {
    pub fn new(
        channel_id: B32,
        provider: B32,
        deposited: u128,
        terms: Terms,
        network_id: B32,
        signer: PaySigner,
    ) -> PayerTab {
        PayerTab {
            channel_id,
            provider,
            terms,
            network_id,
            signer,
            deposited,
            authorized: 0,
            charged: 0,
            seq: 0,
            last_receipt: [0; 32],
            stream_in: 0,
            voucher_at: 0,
        }
    }

    /// A tab on a channel this payer used before, from where it got.
    pub fn resume(
        channel_id: B32,
        provider: B32,
        deposited: u128,
        terms: Terms,
        network_id: B32,
        signer: PaySigner,
        at: &Progress,
    ) -> PayerTab {
        PayerTab {
            authorized: at.authorized,
            charged: at.charged,
            seq: at.seq,
            last_receipt: at.last_receipt,
            ..PayerTab::new(channel_id, provider, deposited, terms, network_id, signer)
        }
    }

    /// How far the tab got.
    pub fn progress(&self) -> Progress {
        Progress { authorized: self.authorized, charged: self.charged, seq: self.seq, last_receipt: self.last_receipt }
    }

    pub fn authorized(&self) -> u128 {
        self.authorized
    }

    pub fn charged(&self) -> u128 {
        self.charged
    }

    /// The pay key that signs this tab's vouchers.
    pub fn pay_key(&self) -> PayKey {
        self.signer.pay_key()
    }

    fn voucher(&mut self, cumulative: u128, now_ms: u64) -> SignedVoucher {
        let cumulative = cumulative.max(self.authorized);
        self.seq += 1;
        let voucher = AiVoucher {
            channel_id: self.channel_id,
            provider: self.provider,
            cumulative,
            increase: cumulative - self.authorized,
            seq: self.seq,
            last_receipt: self.last_receipt,
            issued_at: now_ms,
        };
        self.authorized = cumulative;
        let sig = self.signer.sign(&voucher.digest(&self.network_id));
        SignedVoucher { voucher, sig }
    }

    /// The opening voucher of a request whose input is at most `n_in`
    /// tokens. The payer can't count the input without the model's
    /// tokenizer, so it passes a bound it can count: the request's size in
    /// bytes plus the chat template's allowance, since no token is shorter
    /// than a byte. The voucher authorizes that much input, and
    /// [`PayerTab::on_receipt`] refuses a receipt that charges more.
    ///
    /// # Errors
    ///
    /// When the deposit can't cover the input and the credit window.
    pub fn open(&mut self, n_in: u64, now_ms: u64) -> Result<SignedVoucher, String> {
        let want = self.charged.saturating_add(self.terms.prices.charge(n_in, 0)).saturating_add(self.terms.credit());
        if want > self.deposited {
            return Err(format!(
                "the channel holds {} and this request needs {want} authorized: top it up or open another",
                self.deposited
            ));
        }
        self.stream_in = n_in;
        self.voucher_at = 0;
        Ok(self.voucher(want, now_ms))
    }

    /// The voucher to send once `n_out` output tokens have arrived, when one
    /// is due: every `voucher_every` tokens, to keep `credit_tokens` ahead.
    /// At the deposit's end it authorizes the whole deposit and no more.
    pub fn on_tokens(&mut self, n_out: u64, now_ms: u64) -> Option<SignedVoucher> {
        if n_out < self.voucher_at.saturating_add(self.terms.voucher_every) {
            return None;
        }
        self.voucher_at = n_out;
        let spent = self.charged.saturating_add(self.terms.prices.charge(self.stream_in, n_out));
        let want = spent.saturating_add(self.terms.credit()).min(self.deposited);
        (want > self.authorized).then(|| self.voucher(want, now_ms))
    }

    /// Checks the receipt that ends a request, whose reply held `n_out`
    /// tokens as the payer counted them, and returns the acknowledging
    /// voucher, which names it.
    ///
    /// # Errors
    ///
    /// What doesn't add up. Then the payer sends no acknowledgment and
    /// pauses the channel, and keeps the receipt as evidence.
    pub fn on_receipt(&mut self, r: &ReceiptMoney, n_out: u64, now_ms: u64) -> Result<SignedVoucher, String> {
        if r.channel_id != self.channel_id {
            return Err("the receipt is for another channel".into());
        }
        if r.prices != self.terms.prices {
            return Err("the receipt's prices aren't the offer's".into());
        }
        // The output count is the sum of the provider's own `tokens` frames.
        // The input count is the provider's word, up to the bound the
        // request was opened with.
        if r.n_out != n_out {
            return Err(format!("the receipt counts {} tokens out, and the stream carried {n_out}", r.n_out));
        }
        if r.n_in > self.stream_in {
            return Err(format!(
                "the receipt counts {} tokens in, over the {} the request can come to",
                r.n_in, self.stream_in
            ));
        }
        let charge = self.terms.prices.charge(r.n_in, r.n_out);
        if r.charge != charge {
            return Err(format!("the receipt charges {}, and its counts at its prices come to {charge}", r.charge));
        }
        if r.cumulative != self.charged.saturating_add(charge) {
            return Err(format!(
                "the receipt's total is {}, and the channel's was {} before this charge of {charge}",
                r.cumulative, self.charged
            ));
        }
        if r.prev_receipt != self.last_receipt {
            return Err("the receipt doesn't follow the last receipt this computer accepted".into());
        }
        if r.cumulative > self.authorized {
            return Err(format!("the receipt's total {} is over the {} authorized", r.cumulative, self.authorized));
        }
        self.charged = r.cumulative;
        self.last_receipt = r.digest;
        self.stream_in = 0;
        Ok(self.voucher(self.authorized, now_ms))
    }
}

/// Whether a claim of a voucher dated `issued_at` can be sent once the
/// chain's newest block is dated `head_ms`. The claim lands in a later
/// block, dated after `head_ms`, and the chain takes it when `issuedAt` is
/// at most its block's time.
pub fn claimable_at(issued_at: u64, head_ms: u64) -> bool {
    issued_at <= head_ms
}

/// A key slot of a channel: the key, and when it stops paying, or 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeySlot {
    pub key: PayKey,
    pub remove_at: u64,
}

/// What the provider knows of a channel: from the chain's Channel record,
/// or a stand-in until the chain carries channels.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChannelView {
    pub channel_id: B32,
    pub provider: B32,
    pub deposited: u128,
    /// Paid out to the provider by claims so far.
    pub paid: u128,
    pub keys: Vec<KeySlot>,
    pub open: bool,
    /// The channel stops serving at this time, Unix milliseconds.
    pub expires_at: u64,
    /// Keys the payer revoked everywhere, with when they stop paying.
    pub revoked: Vec<(PayKey, u64)>,
}

impl ChannelView {
    /// The slot of a key that pays at `now_ms` and signed `sig` over `digest`.
    fn signer(&self, digest: &B32, sig: &[u8], now_ms: u64) -> Option<usize> {
        self.keys.iter().position(|s| {
            let live = s.remove_at == 0 || now_ms < s.remove_at;
            let revoked = self.revoked.iter().any(|(k, at)| *k == s.key && now_ms >= *at);
            live && !revoked && s.key.verifies(digest, sig)
        })
    }
}

/// The provider's side of one channel.
pub struct ProviderMeter {
    pub channel: ChannelView,
    pub terms: Terms,
    pub network_id: B32,
    /// How far past `now_ms` a voucher's `issuedAt` may be, in the
    /// milliseconds of the clock [`ProviderMeter::take`] is given:
    /// [`ISSUED_AHEAD_MS`], or that much real time at a fast chain clock's
    /// pace.
    pub issued_ahead_ms: u64,
    /// The highest voucher taken, which the provider claims.
    best: Option<SignedVoucher>,
    authorized: u128,
    seq: u64,
    charged: u128,
    last_receipt: B32,
}

impl ProviderMeter {
    /// A meter that starts from the channel's claims so far, and from the
    /// last receipt the provider signed for it and that receipt's total.
    pub fn new(channel: ChannelView, terms: Terms, network_id: B32, charged: u128, last_receipt: B32) -> ProviderMeter {
        let charged = charged.max(channel.paid);
        ProviderMeter {
            channel,
            terms,
            network_id,
            issued_ahead_ms: ISSUED_AHEAD_MS,
            best: None,
            authorized: charged,
            seq: 0,
            charged,
            last_receipt,
        }
    }

    pub fn authorized(&self) -> u128 {
        self.authorized
    }

    pub fn charged(&self) -> u128 {
        self.charged
    }

    /// How far the meter got: the newest voucher taken and receipt signed.
    pub fn progress(&self) -> Progress {
        Progress { authorized: self.authorized, charged: self.charged, seq: self.seq, last_receipt: self.last_receipt }
    }

    /// The meter of a channel this provider served before, from where it
    /// got, with the best voucher it held.
    pub fn resume(
        channel: ChannelView,
        terms: Terms,
        network_id: B32,
        at: &Progress,
        best: Option<SignedVoucher>,
    ) -> ProviderMeter {
        let mut m = ProviderMeter::new(channel, terms, network_id, at.charged, at.last_receipt);
        // The receipts' total is the provider's own, as the payer's tab
        // holds it. A claim pays out a voucher's total, a credit window
        // ahead of it, which counts as authorized and not as charged.
        m.authorized = m.authorized.max(at.authorized);
        m.charged = at.charged;
        m.seq = at.seq;
        m.best = best;
        m
    }

    /// The voucher to claim: the highest taken.
    pub fn best(&self) -> Option<&SignedVoucher> {
        self.best.as_ref()
    }

    /// Takes a voucher, as the chain's claim would check it, and more.
    ///
    /// # Errors
    ///
    /// Why it isn't taken. The voucher is ignored then; the stream goes on
    /// within what the earlier vouchers authorized.
    pub fn take(&mut self, v: &SignedVoucher, now_ms: u64) -> Result<(), String> {
        let ch = &self.channel;
        let x = &v.voucher;
        if !ch.open || now_ms >= ch.expires_at {
            return Err("the channel is closed or expired".into());
        }
        if x.channel_id != ch.channel_id || x.provider != ch.provider {
            return Err("the voucher is for another channel or provider".into());
        }
        if ch.signer(&x.digest(&self.network_id), &v.sig, now_ms).is_none() {
            return Err("no key of the channel that pays now signed the voucher".into());
        }
        if x.seq <= self.seq {
            return Err(format!("the voucher's seq {} isn't past {}", x.seq, self.seq));
        }
        if x.cumulative > ch.deposited {
            return Err(format!("the voucher authorizes {}, over the {} deposited", x.cumulative, ch.deposited));
        }
        if x.cumulative < self.authorized {
            return Err(format!(
                "the voucher authorizes {}, below the {} already taken",
                x.cumulative, self.authorized
            ));
        }
        // `increase` is what the voucher adds to the payer's own last one,
        // which may be a voucher that never reached the provider. The chain
        // checks only that it is no more than the total; so does the meter,
        // and against what it adds here.
        if x.increase > x.cumulative - self.authorized {
            return Err(format!(
                "the voucher says it adds {}, and it adds {}",
                x.increase,
                x.cumulative - self.authorized
            ));
        }
        // A voucher dated a little past the provider's view of the chain's
        // time is taken; its claim waits until the chain reaches its date.
        let latest = now_ms.saturating_add(self.issued_ahead_ms);
        if x.issued_at > latest {
            return Err(format!(
                "{DATED_AHEAD}: its issuedAt is {} ms past the latest this provider takes now",
                x.issued_at - latest
            ));
        }
        self.authorized = x.cumulative;
        self.seq = x.seq;
        // The chain pays by `cumulative` alone, and `seq` only rises, so
        // among equal totals the newest is kept: it names the newest receipt.
        if self.best.as_ref().is_none_or(|b| x.cumulative >= b.voucher.cumulative) {
            self.best = Some(v.clone());
        }
        Ok(())
    }

    /// Whether the provider may send output up to `n_out` tokens of a
    /// request of `n_in` input tokens: the charge stays within the newest
    /// voucher.
    pub fn may_send(&self, n_in: u64, n_out: u64) -> bool {
        self.charged.saturating_add(self.terms.prices.charge(n_in, n_out)) <= self.authorized
    }

    /// The money fields of the request's receipt, and the channel's new
    /// total. The provider signs the receipt, then calls
    /// [`ProviderMeter::signed`] with its digest.
    pub fn finish(&mut self, n_in: u64, n_out: u64) -> ReceiptMoney {
        let charge = self.terms.prices.charge(n_in, n_out);
        let cumulative = self.charged.saturating_add(charge);
        ReceiptMoney {
            digest: [0; 32],
            channel_id: self.channel.channel_id,
            prev_receipt: self.last_receipt,
            prices: self.terms.prices,
            n_in,
            n_out,
            charge,
            cumulative,
        }
    }

    /// Records the receipt signed with `money`, whose digest is `digest`.
    pub fn signed(&mut self, money: &ReceiptMoney, digest: B32) {
        self.charged = money.cumulative;
        self.last_receipt = digest;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An opening voucher that follows one the provider never got adds
    /// more than its own `increase` says; the meter takes it, as the chain
    /// would, and still refuses an `increase` over what it adds.
    #[test]
    fn a_voucher_may_follow_one_the_provider_never_got() {
        let key = PaySigner::from_secret([3; 32]);
        let channel = ChannelView {
            channel_id: [1; 32],
            provider: [2; 32],
            deposited: 1_000,
            paid: 0,
            keys: vec![KeySlot { key: key.pay_key(), remove_at: 0 }],
            open: true,
            expires_at: u64::MAX,
            revoked: vec![],
        };
        let mut payer = PayerTab::new([1; 32], [2; 32], 1_000, Terms::new(Prices::default()), [9; 32], key.clone());
        let lost = payer.voucher(256, 1);
        let next = payer.voucher(300, 2);
        assert_eq!((lost.voucher.seq, next.voucher.seq, next.voucher.increase), (1, 2, 44));
        let mut m = ProviderMeter::new(channel, Terms::new(Prices::default()), [9; 32], 0, [0; 32]);
        m.take(&next, 3).unwrap();
        assert_eq!(m.authorized(), 300);
        let mut over = payer.voucher(310, 4);
        over.voucher.increase = 11;
        over.sig = key.sign(&over.voucher.digest(&[9; 32]));
        assert!(m.take(&over, 5).is_err(), "an increase over what it adds");
    }

    fn pair() -> (PayerTab, ProviderMeter) {
        let key = PaySigner::from_secret([3; 32]);
        let channel = ChannelView {
            channel_id: [1; 32],
            provider: [2; 32],
            deposited: 1_000_000,
            paid: 0,
            keys: vec![KeySlot { key: key.pay_key(), remove_at: 0 }],
            open: true,
            expires_at: u64::MAX,
            revoked: vec![],
        };
        let terms = Terms::new(Prices { in_per_m: 1_000, out_per_m: 1_000 });
        let payer = PayerTab::new([1; 32], [2; 32], 1_000_000, terms, [9; 32], key);
        (payer, ProviderMeter::new(channel, terms, [9; 32], 0, [0; 32]))
    }

    /// The chain's claim check: `issuedAt` at most the time of the claim's
    /// block.
    fn chain_takes(issued_at: u64, block_ms: u64) -> bool {
        issued_at <= block_ms
    }

    /// A voucher dated at the head block's time, and one dated the whole
    /// allowance past it, are both taken. Each is claimed only once the
    /// chain's newest block has reached its date, so the claim's block,
    /// one slot later, never refuses it; one past the allowance is refused.
    #[test]
    fn a_voucher_within_the_allowance_is_taken_and_claimed_once_the_chain_reaches_it() {
        const SLOT: u64 = 2_000;
        let head = 1_800_000_000_000;
        let (mut payer, mut m) = pair();
        let at_head = payer.voucher(100, head);
        m.take(&at_head, head).unwrap();
        let ahead = payer.voucher(200, head + ISSUED_AHEAD_MS);
        m.take(&ahead, head).unwrap();
        assert_eq!(m.best().unwrap().voucher.issued_at, head + ISSUED_AHEAD_MS);
        let over = payer.voucher(300, head + ISSUED_AHEAD_MS + 1);
        let e = m.take(&over, head).unwrap_err();
        assert!(e.starts_with(DATED_AHEAD), "{e}");
        assert!(e.contains("1 ms past"), "{e}");
        for v in [&at_head, &ahead] {
            let issued = v.voucher.issued_at;
            for newest in (head - SLOT..=head + ISSUED_AHEAD_MS + SLOT).step_by(500) {
                let sent = claimable_at(issued, newest);
                assert_eq!(sent, newest >= issued, "{issued} at {newest}");
                if sent {
                    assert!(chain_takes(issued, newest + SLOT), "a claim sent at {newest} lands");
                }
            }
        }
        assert!(claimable_at(head, head), "a voucher at the head's time is claimed at once");
        assert!(!claimable_at(head + ISSUED_AHEAD_MS, head + ISSUED_AHEAD_MS - 1));
    }

    /// On a fast chain clock the allowance is real time at the chain's
    /// pace: 60 real seconds at 150 times real time is 2.5 hours of it.
    #[test]
    fn the_allowance_counts_on_the_meter_s_clock() {
        let now = 1_800_000_000_000;
        let (mut payer, mut m) = pair();
        m.issued_ahead_ms = 150 * ISSUED_AHEAD_MS;
        m.take(&payer.voucher(100, now + 2 * 3_600_000), now).unwrap();
        assert!(m.take(&payer.voucher(200, now + 3 * 3_600_000), now).unwrap_err().starts_with(DATED_AHEAD));
    }

    #[test]
    fn a_resumed_meter_charges_from_its_own_receipts_after_a_claim() {
        let key = PaySigner::from_secret([3; 32]);
        let channel = ChannelView {
            channel_id: [1; 32],
            provider: [2; 32],
            deposited: 1_000_000,
            // A claim paid out the newest voucher: 900, a credit window
            // over the 500 the receipts charged.
            paid: 900,
            keys: vec![KeySlot { key: key.pay_key(), remove_at: 0 }],
            open: true,
            expires_at: u64::MAX,
            revoked: vec![],
        };
        let at = Progress { authorized: 900, charged: 500, seq: 4, last_receipt: [7; 32] };
        let m = ProviderMeter::resume(
            channel,
            Terms::new(Prices { in_per_m: 0, out_per_m: 1_000_000 }),
            [9; 32],
            &at,
            None,
        );
        assert_eq!((m.charged(), m.authorized()), (500, 900));
        assert_eq!(m.progress(), at);
    }
}
