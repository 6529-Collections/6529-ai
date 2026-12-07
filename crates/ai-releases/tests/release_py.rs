//! A list that `deploy/release/release.py` wrote, co-signed with the test
//! ML-DSA-87 key (`--pq-secret-file`, the key from the seed `[0x65; 32]`)
//! and signed with the test secret (`[0x65; 32]`): every field of the
//! format, an urgent release, a deadline, an unsafe version, and notes with
//! non-ASCII text, quotes and a backslash. The service reads it, its
//! co-signature verifies, and its own canonical bytes are the list without
//! the co-signature, byte for byte, so the producer and the reader agree.
//! release.py co-signs over `mu`, as AWS KMS does for 6529's key, so this
//! is also the check of that path against aws-lc-rs.

use aws_lc_rs::signature::KeyPair as _;

const LIST: &[u8] = include_bytes!("data/test-releases.json");
const SIG: &[u8] = include_bytes!("data/test-releases.json.sig");

fn test_key() -> [u8; 65] {
    ai_keys::ecdsa::public_key_of_secret(&[0x65; 32]).unwrap()
}

/// The test ML-DSA-87 key's public half and id.
fn test_pq_key() -> (Vec<u8>, String) {
    let pair =
        aws_lc_rs::signature::PqdsaKeyPair::from_seed(&aws_lc_rs::signature::ML_DSA_87_SIGNING, &[0x65; 32]).unwrap();
    let public: &[u8] = pair.public_key().as_ref();
    let public = public.to_vec();
    let id = format!("0x{}", ai_releases::hex(&ai_keys::keccak256(&public)[..20]));
    (public, id)
}

#[test]
fn release_py_and_the_service_agree() {
    let (public, id) = test_pq_key();
    assert_eq!(id, "0x1424d792f069405597873acf4f2970d2e8812501");
    let ecdsa = [test_key()];
    let pq = [ai_releases::PqKey { algorithm: ai_releases::pq::ML_DSA_87, id: &id, public_key: &public }];
    let trust = ai_releases::Trust { ecdsa: &ecdsa, pq: &pq };
    assert_eq!(ai_releases::pq::check(LIST, &pq), ai_releases::PqCheck::Verified(vec![id.clone()]));
    let feed = ai_releases::verify(LIST, SIG, trust).unwrap();
    let (body, _) = ai_releases::pq::split(LIST).unwrap().unwrap();
    assert_eq!(feed.canonical(), body, "the service's canonical bytes are release.py's list without the member");
    let r = &feed.releases[0];
    assert!(r.is_urgent());
    assert_eq!(r.notes, "Automatic updates.\nThe caf\u{e9}'s \"Settings\" screen \\ a test.");
    assert!(r.file(ai_releases::notes::NOTES_FILE).is_some());
    assert_eq!(feed.unsafe_reason("0.1.0-rc.1"), Some("It is old."));
    // One byte changed: refused.
    let mut bad = LIST.to_vec();
    let i = bad.iter().position(|b| *b == b'.').unwrap();
    bad[i] = b',';
    assert!(ai_releases::verify(&bad, SIG, trust).is_err());
    // The same list without its co-signature, signed again: refused.
    let sig = ai_keys::ecdsa::sign_prehash(&[0x65; 32], &ai_releases::digest(&body)).unwrap();
    let address = ai_keys::ecdsa::address_of_secret(&[0x65; 32]).unwrap().to_string();
    let sig = ai_releases::SigFile::new(&address, &sig).to_bytes();
    assert_eq!(
        ai_releases::verify(&body, &sig, trust),
        Err(ai_releases::Error::Cosignature(ai_releases::PqCheck::Absent))
    );
    // A release build trusts neither test key.
    assert!(ai_releases::verify(LIST, SIG, ai_releases::TRUSTED).is_err());
    assert_eq!(ai_releases::pq::check(LIST, ai_releases::PQ_KEYS), ai_releases::PqCheck::Unknown);
}
