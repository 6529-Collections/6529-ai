//! The 6529 validator's own published list, as 6529.io served it on
//! 17 November 2026 (`tests/data/validator-releases.json` and `.sig`,
//! fetched with curl). It verifies in the validator's domain with the
//! validator's key, and 6529 AI refuses it twice over: another domain, and
//! a key 6529 AI doesn't trust.

use sha2::Digest;

const LIST: &[u8] = include_bytes!("data/validator-releases.json");
const SIG: &[u8] = include_bytes!("data/validator-releases.json.sig");

/// The validator's release-list key, uncompressed SEC1, as its
/// `docs/releases-feed.md` section 3.1 publishes it.
const VALIDATOR_KEY: &str = "0439827393cf57ca2b10d94ebea48fcb70fd9c3064c36993a75e69e7169b79722f36e05b7354a8c68833a7faa6e4bafebbadc18a13c1ae5ac7b862953eefd1b65f";

fn validator_key() -> [u8; 65] {
    let mut k = [0u8; 65];
    for (i, b) in k.iter_mut().enumerate() {
        *b = u8::from_str_radix(&VALIDATOR_KEY[2 * i..2 * i + 2], 16).unwrap();
    }
    k
}

fn signature() -> [u8; 64] {
    let s = ai_releases::SigFile::parse(SIG).unwrap();
    let h = s.signature.strip_prefix("0x").unwrap();
    let mut out = [0u8; 64];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&h[2 * i..2 * i + 2], 16).unwrap();
    }
    out
}

#[test]
fn the_validators_list_is_genuine_in_its_own_domain() {
    let mut h = sha2::Sha256::new();
    h.update(b"6529 Validator releases v1\x00");
    h.update(LIST);
    let digest: [u8; 32] = h.finalize().into();
    ai_keys::ecdsa::verify_prehash(&validator_key(), &digest, &signature()).unwrap();
    // The two products share the format: 6529 AI reads the list's rules.
    let feed = ai_releases::Feed::parse(LIST).unwrap();
    assert!(!feed.releases.is_empty());
}

#[test]
fn six_five_two_nine_ai_refuses_it() {
    // With the validator's key trusted, the domain differs.
    let validator = ai_releases::Trust { ecdsa: &[validator_key()], pq: ai_releases::PQ_KEYS };
    assert_eq!(ai_releases::verify(LIST, SIG, validator), Err(ai_releases::Error::BadSignature));
    // With 6529 AI's keys, the key is unknown.
    assert!(matches!(ai_releases::verify(LIST, SIG, ai_releases::TRUSTED), Err(ai_releases::Error::UnknownKey(_))));
}
