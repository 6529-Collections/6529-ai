//! A payer and a provider paying for streams over one channel: the credit
//! window, vouchers as tokens arrive, receipts and their acknowledgment,
//! and what each side refuses.

use ai_pay::messages::{AiVoucher, PayKey, PaySigner};
use ai_pay::tab::{ChannelView, KeySlot, PayerTab, Prices, ProviderMeter, SignedVoucher, Terms};

const NET: [u8; 32] = [7; 32];
const CHANNEL: [u8; 32] = [1; 32];
const PROVIDER: [u8; 32] = {
    let mut w = [0u8; 32];
    w[31] = 9;
    w
};

fn terms() -> Terms {
    // 2 units per million input tokens and 6 per million output, scaled so
    // a token costs whole units: 2,000,000 and 6,000,000 per million.
    Terms::new(Prices { in_per_m: 2_000_000, out_per_m: 6_000_000 })
}

fn setup(deposit: u128) -> (PayerTab, ProviderMeter) {
    let signer = PaySigner::from_secret([3; 32]);
    let key = signer.pay_key();
    let tab = PayerTab::new(CHANNEL, PROVIDER, deposit, terms(), NET, signer);
    let view = ChannelView {
        channel_id: CHANNEL,
        provider: PROVIDER,
        deposited: deposit,
        paid: 0,
        keys: vec![KeySlot { key, remove_at: 0 }],
        open: true,
        expires_at: u64::MAX,
        revoked: vec![],
    };
    (tab, ProviderMeter::new(view, terms(), NET, 0, [0; 32]))
}

/// Streams `n_out` tokens of a request of `n_in`, as the provider would:
/// one token at a time while the meter allows, the payer sending vouchers
/// as they fall due. Returns the tokens sent.
fn stream(tab: &mut PayerTab, meter: &mut ProviderMeter, n_in: u64, n_out: u64, pay: bool) -> u64 {
    let open = tab.open(n_in, 1_000).unwrap();
    meter.take(&open, 1_000).unwrap();
    let mut sent = 0;
    while sent < n_out {
        if !meter.may_send(n_in, sent + 1) {
            break;
        }
        sent += 1;
        if pay {
            if let Some(v) = tab.on_tokens(sent, 1_000) {
                meter.take(&v, 1_000).unwrap();
            }
        }
    }
    sent
}

#[test]
fn a_stream_is_paid_as_it_goes_and_the_receipt_is_acknowledged() {
    let (mut tab, mut meter) = setup(1_000_000);
    // The opening voucher: 100 input tokens at 2 and 256 output at 6.
    let sent = stream(&mut tab, &mut meter, 100, 1_000, true);
    assert_eq!(sent, 1_000, "vouchers kept the stream going");
    assert!(meter.may_send(100, 1_000));
    let money = meter.finish(100, sent);
    assert_eq!(money.charge, 100 * 2 + 1_000 * 6);
    meter.signed(&money, [42; 32]);
    let mut m = money.clone();
    m.digest = [42; 32];
    let ack = tab.on_receipt(&m, sent, 2_000).unwrap();
    assert_eq!(ack.voucher.last_receipt, [42; 32], "the acknowledgment names the receipt");
    assert_eq!(ack.voucher.increase, 0);
    meter.take(&ack, 2_000).unwrap();
    // Authorized stays ahead of charged by at most the credit window.
    let ahead = tab.authorized() - tab.charged();
    assert!(ahead <= 256 * 6 + 100 * 2, "{ahead}");
    assert_eq!(meter.best().unwrap().voucher.cumulative, tab.authorized());
    // A second request carries over what the first left unused.
    let before = tab.authorized();
    let sent = stream(&mut tab, &mut meter, 10, 50, true);
    assert_eq!(sent, 50);
    assert!(tab.authorized() >= before);
}

#[test]
fn tokens_that_arrive_in_a_batch_get_one_voucher_that_catches_up() {
    let (mut tab, mut meter) = setup(1_000_000);
    let open = tab.open(100, 1_000).unwrap();
    meter.take(&open, 1_000).unwrap();
    assert!(tab.on_tokens(100, 1_000).is_none(), "not due before 128 tokens");
    // 500 tokens at once, past three multiples of 128: one voucher, for
    // the whole count and the credit window ahead of it.
    let v = tab.on_tokens(500, 1_000).unwrap();
    assert_eq!(v.voucher.cumulative, 100 * 2 + 500 * 6 + 256 * 6);
    meter.take(&v, 1_000).unwrap();
    assert!(meter.may_send(100, 500 + 256));
    // A count that goes back, or repeats, is not a new one.
    assert!(tab.on_tokens(400, 1_000).is_none());
    assert!(tab.on_tokens(500, 1_000).is_none());
    assert!(tab.on_tokens(628, 1_000).is_some(), "due again 128 tokens on");
}

#[test]
fn a_receipt_that_charges_more_input_than_the_request_can_hold_is_refused() {
    let (mut tab, mut meter) = setup(1_000_000);
    let sent = stream(&mut tab, &mut meter, 100, 10, true);
    let mut padded = meter.finish(101, sent);
    padded.charge = terms().prices.charge(101, sent);
    padded.cumulative = padded.charge;
    assert!(tab.on_receipt(&padded, sent, 0).unwrap_err().contains("can come to"));
    assert!(tab.on_receipt(&meter.finish(60, sent), sent, 0).is_ok(), "fewer than the bound is the provider's count");
}

#[test]
fn a_payer_that_stops_paying_gets_the_credit_window_and_no_more() {
    let (mut tab, mut meter) = setup(1_000_000);
    let sent = stream(&mut tab, &mut meter, 100, 10_000, false);
    assert_eq!(sent, 256, "the opening voucher paid for 256 tokens past the input");
}

#[test]
fn the_deposit_bounds_every_voucher() {
    let (mut tab, mut meter) = setup(3_000);
    // 100 x 2 + 256 x 6 = 1,736 fits; the stream stops where 3,000 ends.
    let sent = stream(&mut tab, &mut meter, 100, 10_000, true);
    assert_eq!(sent, (3_000 - 200) / 6);
    assert_eq!(tab.authorized(), 3_000);
    let (mut small, _) = setup(1_000);
    assert!(small.open(100, 0).unwrap_err().contains("top it up"));
}

#[test]
fn the_payer_refuses_a_receipt_that_doesnt_add_up() {
    let (mut tab, mut meter) = setup(1_000_000);
    let sent = stream(&mut tab, &mut meter, 100, 300, true);
    let good = meter.finish(100, sent);
    let mut over = good.clone();
    over.charge += 1;
    over.cumulative += 1;
    assert!(tab.on_receipt(&over, sent, 0).unwrap_err().contains("come to"));
    let mut wrong_total = good.clone();
    wrong_total.cumulative += 5;
    assert!(tab.on_receipt(&wrong_total, sent, 0).unwrap_err().contains("total"));
    let mut more_out = good.clone();
    more_out.n_out += 1;
    more_out.charge = terms().prices.charge(100, sent + 1);
    more_out.cumulative = more_out.charge;
    assert!(tab.on_receipt(&more_out, sent, 0).unwrap_err().contains("carried"));
    let mut dearer = good.clone();
    dearer.prices.out_per_m += 1;
    assert!(tab.on_receipt(&dearer, sent, 0).unwrap_err().contains("prices"));
    let mut unchained = good.clone();
    unchained.prev_receipt = [5; 32];
    assert!(tab.on_receipt(&unchained, sent, 0).unwrap_err().contains("follow"));
    assert!(tab.on_receipt(&good, sent, 0).is_ok());
}

#[test]
fn the_provider_refuses_vouchers_the_chain_wouldnt_pay() {
    let (mut tab, mut meter) = setup(1_000_000);
    let open = tab.open(100, 1_000).unwrap();
    meter.take(&open, 1_000).unwrap();
    // The same voucher again: its seq isn't new.
    assert!(meter.take(&open, 1_000).unwrap_err().contains("seq"));
    // Signed by a key the channel doesn't name.
    let stranger = PaySigner::from_secret([4; 32]);
    let mut v = AiVoucher { cumulative: open.voucher.cumulative + 10, increase: 10, seq: 9, ..open.voucher.clone() };
    let sig = stranger.sign(&v.digest(&NET));
    assert!(meter.take(&SignedVoucher { voucher: v.clone(), sig }, 1_000).unwrap_err().contains("no key"));
    // For another network.
    let mine = PaySigner::from_secret([3; 32]);
    let sig = mine.sign(&v.digest(&[8; 32]));
    assert!(meter.take(&SignedVoucher { voucher: v.clone(), sig }, 1_000).is_err());
    // An increase that doesn't match.
    v.increase = 11;
    let sig = mine.sign(&v.digest(&NET));
    assert!(meter.take(&SignedVoucher { voucher: v.clone(), sig }, 1_000).unwrap_err().contains("adds"));
    // Over the deposit.
    v.cumulative = 2_000_000;
    v.increase = 2_000_000 - open.voucher.cumulative;
    let sig = mine.sign(&v.digest(&NET));
    assert!(meter.take(&SignedVoucher { voucher: v.clone(), sig }, 1_000).unwrap_err().contains("deposited"));
    // Dated a day ahead.
    v.cumulative = open.voucher.cumulative;
    v.increase = 0;
    v.issued_at = 1_000 + 86_400_000;
    let sig = mine.sign(&v.digest(&NET));
    assert!(meter.take(&SignedVoucher { voucher: v, sig }, 1_000).unwrap_err().contains("later"));
}

#[test]
fn a_removed_or_revoked_key_stops_paying_at_its_time() {
    let (mut tab, mut meter) = setup(1_000_000);
    let key = tab.pay_key();
    meter.channel.keys[0].remove_at = 5_000;
    let v = tab.open(100, 1_000).unwrap();
    meter.take(&v, 4_999).unwrap();
    let next = tab.on_tokens(200, 6_000);
    let next = next.unwrap_or_else(|| tab.on_tokens(400, 6_000).unwrap());
    assert!(meter.take(&next, 5_000).unwrap_err().contains("no key"), "removed at 5,000");
    let (mut tab, mut meter) = setup(1_000_000);
    meter.channel.revoked.push((key, 3_000));
    let v = tab.open(100, 1_000).unwrap();
    assert!(meter.take(&v, 3_000).is_err(), "revoked everywhere from 3,000");
    assert!(matches!(key, PayKey::Ed25519(_)));
}
