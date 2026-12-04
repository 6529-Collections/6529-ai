//! A list that `deploy/release/release.py` wrote and signed with the test
//! secret (`[0x65; 32]`): every field of the format, an urgent release, a
//! deadline, an unsafe version, and notes with non-ASCII text, quotes and a
//! backslash. The service reads it, and its own canonical bytes are the
//! file's, so the producer and the reader agree byte for byte.

const LIST: &[u8] = include_bytes!("data/test-releases.json");
const SIG: &[u8] = include_bytes!("data/test-releases.json.sig");

fn test_key() -> [u8; 65] {
    ai_keys::ecdsa::public_key_of_secret(&[0x65; 32]).unwrap()
}

#[test]
fn release_py_and_the_service_agree() {
    let feed = ai_releases::verify(LIST, SIG, &[test_key()]).unwrap();
    assert_eq!(feed.canonical(), LIST, "the service's canonical bytes are release.py's");
    let r = &feed.releases[0];
    assert!(r.is_urgent());
    assert_eq!(r.notes, "Automatic updates.\nThe caf\u{e9}'s \"Settings\" screen \\ a test.");
    assert!(r.file(ai_releases::notes::NOTES_FILE).is_some());
    assert_eq!(feed.unsafe_reason("0.1.0-rc.1"), Some("It is old."));
    // One byte changed: refused.
    let mut bad = LIST.to_vec();
    let i = bad.iter().position(|b| *b == b'.').unwrap();
    bad[i] = b',';
    assert!(ai_releases::verify(&bad, SIG, &[test_key()]).is_err());
    // A release build doesn't trust the test key.
    assert!(ai_releases::verify(LIST, SIG, ai_releases::TRUSTED_KEYS).is_err());
}
