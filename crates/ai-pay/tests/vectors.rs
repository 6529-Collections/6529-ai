//! Part A's vouchers and channel close, rebuilt from their fields: the
//! digests, the Ed25519 voucher key's signature byte for byte, and the
//! secp256k1 signatures recovering to their addresses.
//! `part-a-offchain.json` holds them, copied from the vectors file its
//! `source` names.

use ai_keys::{keccak256, B32};
use ai_pay::messages::{domain_separator, AiChannelClose, AiVoucher, PayKey, PaySigner, CLOSE_TYPE, VOUCHER_TYPE};
use serde_json::Value;

fn fixture() -> Value {
    serde_json::from_str(include_str!("part-a-offchain.json")).unwrap()
}

fn b32(v: &Value) -> B32 {
    ai_keys::hex::decode_fixed::<32>(v.as_str().unwrap()).unwrap()
}

fn bytes(v: &Value) -> Vec<u8> {
    ai_keys::hex::decode(v.as_str().unwrap()).unwrap()
}

fn u128_of(v: &Value) -> u128 {
    u128::from(v.as_u64().unwrap())
}

fn address_word(hex: &str) -> B32 {
    let a = ai_keys::hex::decode_fixed::<20>(hex).unwrap();
    let mut w = [0u8; 32];
    w[12..].copy_from_slice(&a);
    w
}

#[test]
fn the_domain_and_types_are_part_as() {
    let f = fixture();
    assert_eq!(domain_separator(), b32(&f["domain"]["separator"]));
    assert_eq!(f["types"]["AiVoucher"], VOUCHER_TYPE);
    assert_eq!(f["types"]["AiChannelClose"], CLOSE_TYPE);
    assert_eq!(keccak256(VOUCHER_TYPE.as_bytes()), b32(&f["typeHashes"]["AiVoucher"]));
    assert_eq!(keccak256(CLOSE_TYPE.as_bytes()), b32(&f["typeHashes"]["AiChannelClose"]));
}

#[test]
fn vouchers_and_the_close_match_part_as_bytes() {
    let f = fixture();
    let net = b32(&f["networkId"]);
    let ed = PaySigner::from_secret(keccak256(f["voucherKey1"]["label"].as_str().unwrap().as_bytes()));
    assert_eq!(ed.pay_key(), PayKey::Ed25519(b32(&f["voucherKey1"]["publicKey"])));
    let secp = PayKey::new(1, b32(&f["secpVoucherKey"]["word"])).unwrap();
    let mut seen = 0;
    for m in f["messages"].as_array().unwrap() {
        let name = m["name"].as_str().unwrap();
        let x = &m["value"];
        assert_eq!(b32(&x["networkId"]), net, "{name}");
        let sig = bytes(&m["signature"]);
        match m["type"].as_str().unwrap() {
            "AiVoucher" => {
                let v = AiVoucher {
                    channel_id: b32(&x["channelId"]),
                    provider: b32(&x["provider"]),
                    cumulative: u128_of(&x["cumulative"]),
                    increase: u128_of(&x["increase"]),
                    seq: x["seq"].as_u64().unwrap(),
                    last_receipt: b32(&x["lastReceipt"]),
                    issued_at: x["issuedAt"].as_u64().unwrap(),
                };
                assert_eq!(x["issuedAtSeconds"].as_u64().unwrap(), v.issued_at / 1000);
                let d = v.digest(&net);
                assert_eq!(d, b32(&m["digest"]), "{name}: digest");
                if sig.len() == 64 {
                    assert_eq!(ed.sign(&d), sig, "{name}: the Ed25519 key's signature");
                    assert!(ed.pay_key().verifies(&d, &sig));
                } else {
                    assert!(secp.verifies(&d, &sig), "{name}: recovers to the secp256k1 key's address");
                    assert!(!secp.verifies(&v.digest(&[0; 32]), &sig), "{name}: not for another network");
                }
            }
            "AiChannelClose" => {
                let c = AiChannelClose {
                    channel_id: b32(&x["channelId"]),
                    provider: b32(&x["provider"]),
                    final_paid: u128_of(&x["finalPaid"]),
                    valid_until: x["validUntil"].as_u64().unwrap(),
                };
                assert_eq!(x["validUntilSeconds"].as_u64().unwrap(), c.valid_until / 1000);
                let d = c.digest(&net);
                assert_eq!(d, b32(&m["digest"]), "{name}: digest");
                assert_eq!(ed.sign(&d), sig, "{name}: the voucher key's side");
                let wallet = PayKey::new(1, address_word(m["provider"].as_str().unwrap())).unwrap();
                assert!(wallet.verifies(&d, &bytes(&m["providerSignature"])), "{name}: the provider's wallet");
            }
            t => panic!("{t}"),
        }
        seen += 1;
    }
    assert_eq!(seen, 3);
}
