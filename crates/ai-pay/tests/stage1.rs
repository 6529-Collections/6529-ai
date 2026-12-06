//! The chain's stage 1 draft takes `AiVoucher` and `AiChannelClose` as
//! this crate signs them. Each accepted CHANNEL_CLAIM of its vectors
//! carries a voucher whose signature verifies under the channel's key over
//! this crate's digest, and each accepted CHANNEL_CLOSE_COOP's signatures
//! verify over this crate's close. The vectors are ai-chain's
//! `tests/stage1-channels.json`.

use ai_keys::B32;
use ai_pay::messages::{domain_separator, AiChannelClose, AiVoucher, PayKey};
use serde_json::Value;

fn fixture() -> Value {
    serde_json::from_str(include_str!("../../ai-chain/tests/stage1-channels.json")).unwrap()
}

fn b32(v: &Value) -> B32 {
    ai_keys::hex::decode_fixed::<32>(v.as_str().unwrap()).unwrap()
}

fn bytes(v: &Value) -> Vec<u8> {
    ai_keys::hex::decode(v.as_str().unwrap()).unwrap()
}

fn num(v: &Value) -> u128 {
    v.as_u64()
        .map(u128::from)
        .unwrap_or_else(|| v.as_str().map_or_else(|| v.to_string(), String::from).parse().unwrap())
}

/// The channel record the vectors hold for `id`: its provider and key.
fn channel(f: &Value, id: &B32) -> (B32, PayKey) {
    let r = f["records"].as_array().unwrap().iter().find(|r| b32(&r["key"]["channelId"]) == *id).unwrap();
    let v = &r["value"];
    (b32(&v["provider"]), PayKey::new(num(&v["keyType"]) as u8, b32(&v["key"])).unwrap())
}

fn accepted<'a>(f: &'a Value, op: &str) -> Vec<&'a Value> {
    f["vectors"].as_array().unwrap().iter().filter(|v| v["opType"] == op && v["code"] == "0x0000").collect()
}

#[test]
fn the_drafts_off_chain_domain_is_this_crates() {
    let f = fixture();
    assert_eq!(domain_separator(), b32(&f["offChainDomain"]["separator"]));
}

#[test]
fn every_claimed_voucher_verifies_over_this_crates_digest() {
    let f = fixture();
    let net = b32(&f["networkId"]);
    let claims = accepted(&f, "0x1012");
    assert!(claims.len() >= 4, "{} claims", claims.len());
    let mut kinds = std::collections::BTreeSet::new();
    for v in claims {
        let b = &v["body"];
        let id = b32(&b["channelId"]);
        let (provider, key) = channel(&f, &id);
        let voucher = AiVoucher {
            channel_id: id,
            provider,
            cumulative: num(&b["cumulative"]),
            increase: num(&b["increase"]),
            seq: num(&b["seq"]) as u64,
            last_receipt: b32(&b["lastReceipt"]),
            issued_at: num(&b["issuedAt"]) as u64,
        };
        let sig = bytes(&b["signature"]);
        assert!(key.verifies(&voucher.digest(&net), &sig), "{}", v["name"]);
        assert!(!key.verifies(&voucher.digest(&[9; 32]), &sig), "{}: another network", v["name"]);
        kinds.insert(key.key_type());
    }
    assert_eq!(kinds.into_iter().collect::<Vec<_>>(), [1, 2], "both kinds of voucher key");
}

#[test]
fn every_closes_signatures_verify_over_this_crates_close() {
    let f = fixture();
    let net = b32(&f["networkId"]);
    let closes = accepted(&f, "0x1013");
    assert!(closes.len() >= 2, "{} closes", closes.len());
    for v in closes {
        let b = &v["body"];
        let id = b32(&b["channelId"]);
        let (provider, key) = channel(&f, &id);
        let close = AiChannelClose {
            channel_id: id,
            provider,
            final_paid: num(&b["finalPaid"]),
            valid_until: num(&b["validUntil"]) as u64,
        };
        let digest = close.digest(&net);
        let payer = bytes(&b["payerSig"]);
        if !payer.is_empty() {
            assert!(key.verifies(&digest, &payer), "{}: the payer's side", v["name"]);
        }
        let ours = bytes(&b["providerSig"]);
        if !ours.is_empty() {
            let sig = <[u8; 65]>::try_from(ours.as_slice()).unwrap();
            let by = ai_keys::eip712::recover(&digest, &sig).unwrap();
            assert_eq!(by.0, provider[12..], "{}: the provider's wallet", v["name"]);
        }
    }
}
