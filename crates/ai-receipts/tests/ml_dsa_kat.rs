//! ML-DSA-65's known answers from NIST's ACVP server, which
//! `ml-dsa-65-acvp.json` copies with the commit it names: key generation
//! from a seed, and the check of the signatures that a pure ML-DSA verifier
//! with an empty context string can read.

use ai_keys::hex::decode;
use ai_receipts::pq::{verify, PqKey, PUBLIC_KEY_BYTES, SIGNATURE_BYTES};
use aws_lc_rs::encoding::AsRawBytes;
use aws_lc_rs::signature::{PqdsaKeyPair, ML_DSA_65_SIGNING};
use serde_json::Value;

fn fixture() -> Value {
    serde_json::from_str(include_str!("ml-dsa-65-acvp.json")).unwrap()
}

fn bytes(v: &Value) -> Vec<u8> {
    decode(v.as_str().unwrap()).unwrap()
}

/// FIPS 204's key generation from a 32-byte seed: the public key and the
/// expanded private key.
#[test]
fn keys_from_a_seed_are_fips_204s() {
    let f = fixture();
    let cases = f["keyGen"].as_array().unwrap();
    assert_eq!(cases.len(), 5);
    for c in cases {
        let seed: [u8; 32] = bytes(&c["seed"]).try_into().unwrap();
        let pk = bytes(&c["pk"]);
        assert_eq!(pk.len(), PUBLIC_KEY_BYTES);
        assert_eq!(PqKey::from_seed(&seed).unwrap().public(), pk.as_slice(), "case {}", c["tcId"]);
        let pair = PqdsaKeyPair::from_seed(&ML_DSA_65_SIGNING, &seed).unwrap();
        let sk = pair.private_key().as_raw_bytes().unwrap();
        assert_eq!(sk.as_ref(), bytes(&c["sk"]).as_slice(), "case {}", c["tcId"]);
    }
}

/// The expected signatures of ACVP's signing cases verify, and its
/// verification case with a changed hint doesn't.
#[test]
fn acvps_signatures_check_as_they_should() {
    let f = fixture();
    let cases = f["verify"].as_array().unwrap();
    assert_eq!(cases.len(), 3);
    let (mut valid, mut invalid) = (0, 0);
    for c in cases {
        let (pk, msg, sig) = (bytes(&c["pk"]), bytes(&c["message"]), bytes(&c["signature"]));
        assert_eq!(sig.len(), SIGNATURE_BYTES);
        let want = c["valid"].as_bool().unwrap();
        assert_eq!(verify(&pk, &msg, &sig), want, "{} case {}", c["file"], c["tcId"]);
        if want {
            valid += 1;
            // One changed byte anywhere makes it fail.
            let mut bad = sig.clone();
            bad[SIGNATURE_BYTES / 2] ^= 0x40;
            assert!(!verify(&pk, &msg, &bad));
            let mut other = msg.clone();
            other.push(0);
            assert!(!verify(&pk, &other, &sig));
        } else {
            invalid += 1;
        }
    }
    assert_eq!((valid, invalid), (2, 1));
}

/// A key made here signs what a key from the same seed verifies: AWS-LC
/// signs with fresh randomness, so two signatures differ, and both check.
#[test]
fn a_signature_made_here_checks_and_each_one_differs() {
    let k = PqKey::from_seed(&[7; 32]).unwrap();
    let a = k.sign(b"6529").unwrap();
    let b = k.sign(b"6529").unwrap();
    assert_ne!(a, b, "hedged: fresh randomness in each");
    assert!(verify(k.public(), b"6529", &a) && verify(k.public(), b"6529", &b));
}
