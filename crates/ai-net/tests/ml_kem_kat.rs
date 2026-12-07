//! ML-KEM-768's known answers from NIST's ACVP server, which
//! `ml-kem-768-acvp.json` copies with the commit it names, run through
//! aws-lc-rs as the hybrid handshake (`ai_net::pq_noise`) uses it: the
//! encapsulation key held in a decapsulation key, decapsulation of valid
//! and changed ciphertexts, and the check of an encapsulation key.

use ai_keys::hex::decode;
use ai_net::pq_noise::{encapsulation_key_in_range, CIPHERTEXT_BYTES, ENCAPSULATION_KEY_BYTES};
use aws_lc_rs::kem::{Ciphertext, DecapsulationKey, EncapsulationKey, ML_KEM_768};
use serde_json::Value;

fn fixture() -> Value {
    serde_json::from_str(include_str!("ml-kem-768-acvp.json")).unwrap()
}

fn bytes(v: &Value) -> Vec<u8> {
    decode(v.as_str().unwrap()).unwrap()
}

fn cases<'a>(f: &'a Value, name: &str, n: usize) -> &'a Vec<Value> {
    let c = f[name].as_array().unwrap();
    assert_eq!(c.len(), n, "{name}");
    c
}

/// The key generation cases' pairs work together: a secret encapsulated
/// to the encapsulation key decapsulates with the decapsulation key, which
/// holds the encapsulation key where FIPS 203 lays it out.
#[test]
fn each_known_key_pair_agrees_on_a_secret() {
    let f = fixture();
    for c in cases(&f, "keyGen", 5) {
        let (ek, dk) = (bytes(&c["ek"]), bytes(&c["dk"]));
        assert_eq!(ek.len(), ENCAPSULATION_KEY_BYTES);
        assert_eq!(&dk[1152..1152 + ENCAPSULATION_KEY_BYTES], ek.as_slice(), "case {}", c["tcId"]);
        assert!(encapsulation_key_in_range(&ek));
        let (ct, k) = EncapsulationKey::new(&ML_KEM_768, &ek).unwrap().encapsulate().unwrap();
        let dk = DecapsulationKey::new(&ML_KEM_768, &dk).unwrap();
        assert_eq!(dk.decapsulate(Ciphertext::from(ct.as_ref())).unwrap().as_ref(), k.as_ref(), "case {}", c["tcId"]);
    }
}

/// The encapsulation cases' ciphertexts decapsulate to their shared
/// secrets, and so do the decapsulation cases', where a changed
/// ciphertext gives the implicit rejection's secret.
#[test]
fn ciphertexts_decapsulate_to_their_known_secrets() {
    let f = fixture();
    let mut rejected = 0;
    for name in ["encapsulation", "decapsulation"] {
        let n = if name == "encapsulation" { 5 } else { 10 };
        for c in cases(&f, name, n) {
            let dk = DecapsulationKey::new(&ML_KEM_768, &bytes(&c["dk"])).unwrap();
            let ct = bytes(&c["c"]);
            assert_eq!(ct.len(), CIPHERTEXT_BYTES);
            let k = dk.decapsulate(Ciphertext::from(ct.as_slice())).unwrap();
            assert_eq!(k.as_ref(), bytes(&c["k"]).as_slice(), "{name} case {}", c["tcId"]);
            if c["reason"].as_str().is_some_and(|r| r.contains("modified")) {
                rejected += 1;
            }
        }
    }
    assert_eq!(rejected, 5, "the decapsulation cases hold five changed ciphertexts");
}

/// An encapsulation key whose coefficients are out of range fails FIPS
/// 203's input check, which the handshake's responder runs before it
/// encapsulates.
#[test]
fn an_encapsulation_key_out_of_range_is_refused() {
    let f = fixture();
    let (mut ok, mut refused) = (0, 0);
    for c in cases(&f, "encapsulationKeyCheck", 10) {
        let valid = c["valid"].as_bool().unwrap();
        let ek = bytes(&c["ek"]);
        assert_eq!(encapsulation_key_in_range(&ek), valid, "case {}: {}", c["tcId"], c["reason"]);
        if valid {
            let k = EncapsulationKey::new(&ML_KEM_768, &ek).unwrap();
            assert!(k.encapsulate().is_ok());
        }
        if valid {
            ok += 1;
        } else {
            refused += 1;
        }
    }
    assert_eq!((ok, refused), (5, 5));
}

/// A fresh pair agrees on a secret, and another key's ciphertext doesn't.
#[test]
fn a_fresh_pair_agrees_and_another_key_doesnt() {
    let dk = DecapsulationKey::generate(&ML_KEM_768).unwrap();
    let ek = dk.encapsulation_key().unwrap();
    let (ct, k) = ek.encapsulate().unwrap();
    assert_eq!(k.as_ref(), dk.decapsulate(Ciphertext::from(ct.as_ref())).unwrap().as_ref());
    let other = DecapsulationKey::generate(&ML_KEM_768).unwrap();
    assert_ne!(k.as_ref(), other.decapsulate(Ciphertext::from(ct.as_ref())).unwrap().as_ref());
}
