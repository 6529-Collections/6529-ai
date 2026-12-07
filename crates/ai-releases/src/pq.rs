//! The release list's post-quantum co-signature (`docs/updates.md`,
//! section 3.5).
//!
//! 6529 signs each list twice. The ECDSA signature of [`crate::sig`] covers
//! the whole file. An ML-DSA-87 signature, made with a second key in AWS
//! KMS, travels inside the list as its last member:
//!
//! ```text
//! ...,"pq_signatures":[{"algorithm":"ml-dsa-87","key":"0x<key id>","signature":"<base64>"}]}
//! ```
//!
//! The ML-DSA signature covers `DOMAIN || 0x00 ||` the list without that
//! member ([`split`], [`signed_message`]). The ECDSA signature covers the
//! list with it. A release that doesn't know the member reads the list as
//! before, and keeps and hands on its bytes unchanged.
//!
//! From 0.1.0-rc.12 on, a release requires the co-signature:
//! [`crate::verify`] takes a list only when [`check`] finds it
//! [`PqCheck::Verified`] with a key the release trusts
//! ([`crate::Trust::pq`]). A list without one, with one that doesn't
//! verify, by a key the release doesn't know, or with a member that can't be
//! read is refused as a whole ([`crate::Error::Cosignature`]). Releases
//! 0.1.0-rc.3 to 0.1.0-rc.10 ignore the member, and 0.1.0-rc.11 checks it
//! and logs what it found.

use serde::Deserialize;

/// The member's name.
pub const FIELD: &str = "pq_signatures";

/// The algorithm's name in an entry: ML-DSA-87 (FIPS 204), pure, with an
/// empty context string.
pub const ML_DSA_87: &str = "ml-dsa-87";

/// The length of an ML-DSA-87 public key, in bytes.
pub const ML_DSA_87_PUBLIC_KEY_BYTES: usize = 2592;

/// The length of an ML-DSA-87 signature, in bytes.
pub const ML_DSA_87_SIGNATURE_BYTES: usize = 4627;

/// The most entries the member may hold.
pub const MAX_ENTRIES: usize = 8;

/// How the member starts. Its last occurrence in the list is where the
/// member starts.
const START: &[u8] = b",\"pq_signatures\":[";

/// The member's name in quotes: a list that holds it anywhere but at the
/// end has a member this check can't read.
const QUOTED: &[u8] = b"\"pq_signatures\"";

/// A key a co-signature may be made with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PqKey<'a> {
    /// The algorithm: [`ML_DSA_87`].
    pub algorithm: &'a str,
    /// The key's id, as an entry names it: `0x` and the first 20 bytes of
    /// keccak-256 of the public key, in hex.
    pub id: &'a str,
    /// The public key, raw.
    pub public_key: &'a [u8],
}

/// 6529's key for 6529 AI's co-signature: AWS KMS, alias
/// `alias/6529-ai-releases-pq`, key spec `ML_DSA_87`, made 2026-12-06 in
/// 6529's release-signing account. The private key never leaves KMS. One
/// AWS role may sign with it; the account's administrators can't. The bytes
/// are in `keys/releases-pq.ml-dsa-87.hex`, and
/// `deploy/release/release-key-pq.pub` holds the same key.
pub const RELEASES_PQ_KEY: [u8; ML_DSA_87_PUBLIC_KEY_BYTES] =
    hex_key(include_str!("../keys/releases-pq.ml-dsa-87.hex"));

/// [`RELEASES_PQ_KEY`]'s id, as each list's entry names it.
pub const RELEASES_PQ_KEY_ID: &str = "0x2b508766bdbe8baaf07b42aeb8e7cbad855ff5cc";

/// 6529's key, as an entry of [`PQ_KEYS`].
pub const RELEASES_PQ: PqKey<'static> =
    PqKey { algorithm: ML_DSA_87, id: RELEASES_PQ_KEY_ID, public_key: &RELEASES_PQ_KEY };

/// The keys a co-signature may be made with, in this release: 6529's one
/// key. A later release may add a successor before this one is retired.
/// A release build trusts these alone ([`crate::TRUSTED_PQ_KEYS`]).
pub const PQ_KEYS: &[PqKey<'static>] = &[RELEASES_PQ];

/// The end to end tests' key: ML-DSA-87 from the public key-generation
/// seed `[0x65; 32]`, the key of the vectors (`vectors/pq-cosign.json`) and
/// of release.py's test lists (`--pq-secret-file`). Anyone can sign with
/// it, so it is never 6529's. A test-feed build trusts it beside 6529's key
/// ([`crate::TRUSTED_PQ_KEYS`]); a release build holds neither these bytes
/// nor the key among those it trusts. The bytes are in
/// `keys/test-pq.ml-dsa-87.hex`.
#[cfg(any(test, feature = "test-feed"))]
pub const TEST_PQ_KEY: [u8; ML_DSA_87_PUBLIC_KEY_BYTES] = hex_key(include_str!("../keys/test-pq.ml-dsa-87.hex"));

/// [`TEST_PQ_KEY`]'s id.
#[cfg(any(test, feature = "test-feed"))]
pub const TEST_PQ_KEY_ID: &str = "0x1424d792f069405597873acf4f2970d2e8812501";

/// The end to end tests' key, as an entry of [`crate::TRUSTED_PQ_KEYS`] in a
/// test-feed build.
#[cfg(any(test, feature = "test-feed"))]
pub const TEST_PQ: PqKey<'static> = PqKey { algorithm: ML_DSA_87, id: TEST_PQ_KEY_ID, public_key: &TEST_PQ_KEY };

/// What [`check`] found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PqCheck {
    /// The list has no co-signature.
    Absent,
    /// Every entry by a known key verifies. The keys' ids.
    Verified(Vec<String>),
    /// An entry by a known key doesn't verify: the list changed after it was
    /// co-signed, or the entry is broken. The keys' ids.
    Failed(Vec<String>),
    /// No entry is by a key and algorithm this release knows.
    Unknown,
    /// The member can't be read. Why.
    Malformed(String),
}

impl PqCheck {
    /// What the check found, as a clause for the log: "release list N: ...".
    pub fn words(&self) -> String {
        match self {
            PqCheck::Absent => "no post-quantum co-signature".into(),
            PqCheck::Verified(ids) => format!("post-quantum co-signature verified (key {})", ids.join(", ")),
            PqCheck::Failed(ids) => format!("post-quantum co-signature does not verify (key {})", ids.join(", ")),
            PqCheck::Unknown => "post-quantum co-signature by a key this release doesn't know".into(),
            PqCheck::Malformed(why) => format!("post-quantum co-signature can't be read ({why})"),
        }
    }

    /// Whether a list with this co-signature is taken: it verifies with a key
    /// this release trusts. Anything else refuses the list
    /// ([`crate::verify`]).
    pub fn taken(&self) -> bool {
        matches!(self, PqCheck::Verified(_))
    }
}

/// One entry of the member. Fields a later release adds are ignored.
#[derive(Deserialize)]
struct Entry {
    algorithm: String,
    key: String,
    signature: String,
}

/// Checks the co-signature of `json` (the bytes of `releases.json`) with
/// `keys`. Entries by other keys or algorithms are skipped.
///
/// The ECDSA signature is checked elsewhere. [`crate::verify`] checks both,
/// and takes a list only when this check finds it [`PqCheck::Verified`].
pub fn check(json: &[u8], keys: &[PqKey<'_>]) -> PqCheck {
    let (body, array) = match split(json) {
        Ok(Some(parts)) => parts,
        Ok(None) => return PqCheck::Absent,
        Err(why) => return PqCheck::Malformed(why),
    };
    let entries: Vec<Entry> = match serde_json::from_slice(array) {
        Ok(e) => e,
        Err(e) => return PqCheck::Malformed(capped(&format!("{FIELD}: {e}"))),
    };
    if entries.is_empty() || entries.len() > MAX_ENTRIES {
        return PqCheck::Malformed(format!("{FIELD} holds {} entries, not 1 to {MAX_ENTRIES}", entries.len()));
    }
    let message = signed_message(&body);
    let (mut good, mut bad) = (Vec::new(), Vec::new());
    for e in &entries {
        let Some(key) = keys.iter().find(|k| k.algorithm == e.algorithm && k.id.eq_ignore_ascii_case(&e.key)) else {
            continue;
        };
        if verifies(key, &message, &e.signature) {
            good.push(key.id.to_string());
        } else {
            bad.push(key.id.to_string());
        }
    }
    if !bad.is_empty() {
        PqCheck::Failed(bad)
    } else if !good.is_empty() {
        PqCheck::Verified(good)
    } else {
        PqCheck::Unknown
    }
}

/// A list cut at its member ([`split`]): the bytes the co-signature covers
/// (the list without the member) and the member's array, from `[` to `]`.
pub type Cut<'a> = (Vec<u8>, &'a [u8]);

/// The list cut at its member: the bytes the co-signature covers (the list
/// without the member) and the member's array, from `[` to `]`. `Ok(None)`
/// when the list has no member.
///
/// The member is the list's last: the list ends `]}`, and a line break may
/// follow. What the co-signature covers is the list with the member's bytes,
/// from its comma to its `]`, taken out.
///
/// # Errors
///
/// The member is there but isn't an array at the end of the list.
pub fn split(json: &[u8]) -> Result<Option<Cut<'_>>, String> {
    let Some(at) = json.windows(START.len()).rposition(|w| w == START) else {
        if json.windows(QUOTED.len()).any(|w| w == QUOTED) {
            return Err(format!("{FIELD} is not an array at the end of the list"));
        }
        return Ok(None);
    };
    let end = json.strip_suffix(b"\n").unwrap_or(json);
    if !end.ends_with(b"]}") {
        return Err(format!("{FIELD} is not the list's last member"));
    }
    // The list's final `}`, and the member's `[`.
    let close = end.len() - 1;
    let open = at + START.len() - 1;
    let (Some(array), Some(before), Some(after)) = (json.get(open..close), json.get(..at), json.get(close..)) else {
        return Err(format!("{FIELD} is not the list's last member"));
    };
    let mut body = Vec::with_capacity(before.len() + after.len());
    body.extend_from_slice(before);
    body.extend_from_slice(after);
    Ok(Some((body, array)))
}

/// The most characters of a reason the log says.
const MAX_REASON_CHARS: usize = 160;

/// `why`, cut to [`MAX_REASON_CHARS`] characters.
fn capped(why: &str) -> String {
    match why.char_indices().nth(MAX_REASON_CHARS) {
        Some((at, _)) => format!("{}...", &why[..at]),
        None => why.to_string(),
    }
}

/// What the co-signature is made over: `DOMAIN || 0x00 || body`, where
/// `body` is the list without its member ([`split`]). The same domain as
/// the ECDSA signature's ([`crate::DOMAIN`]).
pub fn signed_message(body: &[u8]) -> Vec<u8> {
    let mut m = Vec::with_capacity(crate::DOMAIN.len() + 1 + body.len());
    m.extend_from_slice(crate::DOMAIN);
    m.push(0);
    m.extend_from_slice(body);
    m
}

/// Whether `signature` (base64, padded) is `key`'s signature of `message`.
fn verifies(key: &PqKey<'_>, message: &[u8], signature: &str) -> bool {
    use base64::Engine as _;
    let Ok(sig) = base64::engine::general_purpose::STANDARD.decode(signature) else {
        return false;
    };
    match key.algorithm {
        ML_DSA_87 => {
            sig.len() == ML_DSA_87_SIGNATURE_BYTES
                && key.public_key.len() == ML_DSA_87_PUBLIC_KEY_BYTES
                && aws_lc_rs::signature::UnparsedPublicKey::new(&aws_lc_rs::signature::ML_DSA_87, key.public_key)
                    .verify(message, &sig)
                    .is_ok()
        }
        _ => false,
    }
}

/// The key file's bytes, at build time: one line of lowercase hex, with or
/// without a line break after it.
const fn hex_key(text: &str) -> [u8; ML_DSA_87_PUBLIC_KEY_BYTES] {
    let b = text.as_bytes();
    let mut len = b.len();
    while len > 0 && (b[len - 1] == b'\n' || b[len - 1] == b'\r') {
        len -= 1;
    }
    assert!(len == 2 * ML_DSA_87_PUBLIC_KEY_BYTES, "the key file holds one ML-DSA-87 public key in hex");
    let mut out = [0u8; ML_DSA_87_PUBLIC_KEY_BYTES];
    let mut i = 0;
    while i < ML_DSA_87_PUBLIC_KEY_BYTES {
        out[i] = (nibble(b[2 * i]) << 4) | nibble(b[2 * i + 1]);
        i += 1;
    }
    out
}

/// One lowercase hex digit's value, at build time.
const fn nibble(c: u8) -> u8 {
    match c {
        b'0'..=b'9' => c - b'0',
        b'a'..=b'f' => c - b'a' + 10,
        _ => panic!("the key file holds lowercase hex"),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::feed::tests::sample;
    use crate::sig::tests::{sign_with, test_key, TEST_SECRET};
    use crate::{envelope, Error, Feed, Held, Trust};
    use aws_lc_rs::signature::{KeyPair as _, PqdsaKeyPair, ML_DSA_87_SIGNING};
    use base64::Engine as _;

    /// The seed of [`TEST_PQ_KEY`], the vectors' and release.py's test key.
    pub const TEST_PQ_SEED: [u8; 32] = [0x65; 32];

    /// The test post-quantum key alone.
    const TEST_PQ_KEYS: &[PqKey<'static>] = &[TEST_PQ];

    /// What a test list is checked with: the test ECDSA key and the test
    /// post-quantum key.
    pub fn test_trust() -> Trust<'static> {
        static ECDSA: std::sync::OnceLock<[[u8; 65]; 1]> = std::sync::OnceLock::new();
        Trust { ecdsa: ECDSA.get_or_init(|| [test_key()]), pq: TEST_PQ_KEYS }
    }

    /// The ML-DSA-87 key pair from `seed`.
    fn pair(seed: &[u8; 32]) -> PqdsaKeyPair {
        PqdsaKeyPair::from_seed(&ML_DSA_87_SIGNING, seed).unwrap()
    }

    /// A key's id: `0x` and the first 20 bytes of keccak-256 of the key.
    fn id_of(public_key: &[u8]) -> String {
        format!("0x{}", crate::hex(&ai_keys::keccak256(public_key)[..20]))
    }

    /// The entry of the ML-DSA-87 signature of `body` (a list without the
    /// member) by the key from `seed`.
    pub fn entry_by(seed: &[u8; 32], body: &[u8]) -> String {
        let key = pair(seed);
        let mut sig = [0u8; ML_DSA_87_SIGNATURE_BYTES];
        key.sign(&signed_message(body), &mut sig).unwrap();
        format!(
            "{{\"algorithm\":\"{ML_DSA_87}\",\"key\":\"{}\",\"signature\":\"{}\"}}",
            id_of(key.public_key().as_ref()),
            base64::engine::general_purpose::STANDARD.encode(sig)
        )
    }

    /// `body` with the member holding `entries` (JSON objects, comma
    /// separated) put last, as the producer writes it.
    pub fn with_member(body: &[u8], entries: &str) -> Vec<u8> {
        let end = body.strip_suffix(b"\n").unwrap_or(body);
        let mut out = end[..end.len() - 1].to_vec();
        out.extend_from_slice(START);
        out.extend_from_slice(entries.as_bytes());
        out.extend_from_slice(b"]}");
        out.extend_from_slice(&body[end.len()..]);
        out
    }

    /// `body`, a list without the member, co-signed with the test key, the
    /// member last, as release.py writes it.
    pub fn cosign(body: &[u8]) -> Vec<u8> {
        with_member(body, &entry_by(&TEST_PQ_SEED, body))
    }

    #[derive(Deserialize)]
    struct Vectors {
        domain: String,
        algorithm: String,
        public_key: String,
        key_id: String,
        cases: Vec<Case>,
    }

    #[derive(Deserialize)]
    struct Case {
        name: String,
        expect: String,
        list: String,
    }

    fn vectors() -> Vectors {
        serde_json::from_str(include_str!("../vectors/pq-cosign.json")).unwrap()
    }

    fn unhex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }

    fn kind(c: &PqCheck) -> &'static str {
        match c {
            PqCheck::Absent => "absent",
            PqCheck::Verified(_) => "verified",
            PqCheck::Failed(_) => "failed",
            PqCheck::Unknown => "unknown",
            PqCheck::Malformed(_) => "malformed",
        }
    }

    /// Each vector gives its verdict with the vectors' test key, and only
    /// a verified one is taken. The vectors were made with OpenSSL
    /// (`vectors/make_pq_vectors.py`), so this also checks this code against
    /// another ML-DSA implementation.
    #[test]
    fn every_vector_gives_its_verdict() {
        let v = vectors();
        assert_eq!(v.domain.as_bytes(), crate::DOMAIN);
        assert_eq!(v.algorithm, ML_DSA_87);
        let pk = unhex(&v.public_key);
        assert_eq!(pk.len(), ML_DSA_87_PUBLIC_KEY_BYTES);
        let keys = [PqKey { algorithm: ML_DSA_87, id: &v.key_id, public_key: &pk }];
        assert_eq!(v.cases.len(), 23);
        for c in &v.cases {
            let got = check(c.list.as_bytes(), &keys);
            assert_eq!(kind(&got), c.expect, "{}: {got:?}", c.name);
            assert_eq!(got.taken(), c.expect == "verified", "{}", c.name);
        }
        let taken: Vec<&str> = v.cases.iter().filter(|c| c.expect == "verified").map(|c| c.name.as_str()).collect();
        assert_eq!(
            taken,
            [
                "co-signed",
                "co-signed, no line break at the end",
                "the key id in capitals",
                "an unknown algorithm, then a good signature",
                "a real list, co-signed"
            ]
        );
    }

    /// The same verdicts through [`crate::verify`], each vector's list signed
    /// with the test ECDSA key: every verdict but verified refuses the list
    /// for its co-signature, and the real list that verifies is taken.
    #[test]
    fn verify_takes_a_vector_only_when_it_is_verified() {
        let v = vectors();
        let pk = unhex(&v.public_key);
        let ecdsa = [test_key()];
        let keys = [PqKey { algorithm: ML_DSA_87, id: &v.key_id, public_key: &pk }];
        let trust = Trust { ecdsa: &ecdsa, pq: &keys };
        for c in &v.cases {
            let json = c.list.as_bytes();
            let got = crate::verify(json, &sign_with(&TEST_SECRET, json), trust);
            match &got {
                Err(Error::Cosignature(found)) => assert_eq!(kind(found), c.expect, "{}", c.name),
                // A made-up list that verifies is no feed: refused for its
                // fields, never for its co-signature.
                _ => assert_eq!(c.expect, "verified", "{}: {got:?}", c.name),
            }
        }
        let real = v.cases.iter().find(|c| c.name == "a real list, co-signed").unwrap().list.as_bytes();
        let feed = crate::verify(real, &sign_with(&TEST_SECRET, real), trust).unwrap();
        assert_eq!(feed.sequence, 1_796_556_443);
    }

    /// The test key, which test-feed builds trust and the tests sign with,
    /// comes from the public seed `[0x65; 32]`, and is the vectors' key.
    #[test]
    fn the_test_key_comes_from_its_seed() {
        let v = vectors();
        let key = pair(&TEST_PQ_SEED);
        let public: &[u8] = key.public_key().as_ref();
        assert_eq!(public, TEST_PQ_KEY.as_slice());
        assert_eq!(unhex(&v.public_key), TEST_PQ_KEY);
        assert_eq!(id_of(&TEST_PQ_KEY), TEST_PQ_KEY_ID);
        assert_eq!(TEST_PQ_KEY_ID, "0x1424d792f069405597873acf4f2970d2e8812501");
        assert_eq!(v.key_id, TEST_PQ_KEY_ID);
        assert_eq!(
            (TEST_PQ.algorithm, TEST_PQ.id, TEST_PQ.public_key),
            (ML_DSA_87, TEST_PQ_KEY_ID, TEST_PQ_KEY.as_slice())
        );
    }

    /// The test key's id is what the vectors say: keccak-256 of the key.
    #[test]
    fn a_key_id_is_keccak_of_the_key() {
        let v = vectors();
        let pk = unhex(&v.public_key);
        assert_eq!(id_of(&pk), v.key_id);
    }

    /// The built-in key is 6529's KMS key, and its id matches it.
    #[test]
    fn the_built_in_key_is_6529s_kms_key() {
        assert_eq!(id_of(&RELEASES_PQ_KEY), RELEASES_PQ_KEY_ID);
        assert_eq!(
            crate::sha256_hex(&RELEASES_PQ_KEY),
            "55db4cb451a69c7221bee5c1ca83cb4399c2afc89ac68b69e122fc8ae2a2c9b2"
        );
        assert_eq!(PQ_KEYS, [RELEASES_PQ]);
        assert_eq!(PQ_KEYS[0].public_key, &RELEASES_PQ_KEY[..]);
        assert_eq!(PQ_KEYS[0].algorithm, ML_DSA_87);
        assert_eq!(PQ_KEYS[0].id, RELEASES_PQ_KEY_ID);
    }

    /// deploy/release/release-key-pq.pub, which release.py co-signs
    /// against, holds the same key and key id.
    #[test]
    fn the_built_in_key_is_the_one_in_release_key_pq_pub() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../deploy/release/release-key-pq.pub");
        let text = std::fs::read_to_string(path).unwrap();
        assert!(
            text.lines().any(|l| l == format!("ml-dsa-87 {}", crate::hex(&RELEASES_PQ_KEY))),
            "release-key-pq.pub holds another key"
        );
        assert!(
            text.lines().any(|l| l == format!("key-id {RELEASES_PQ_KEY_ID}")),
            "release-key-pq.pub names another key id"
        );
    }

    /// A list co-signed by the vectors' test key isn't co-signed by 6529:
    /// the built-in keys don't know it, and a release build refuses it.
    #[test]
    fn the_test_key_is_not_6529s() {
        let v = vectors();
        let signed = v.cases.iter().find(|c| c.expect == "verified").unwrap();
        assert_eq!(check(signed.list.as_bytes(), PQ_KEYS), PqCheck::Unknown);
        assert!(PQ_KEYS.iter().all(|k| k.public_key != TEST_PQ_KEY.as_slice() && k.id != TEST_PQ_KEY_ID));
        let json = cosign(&sample().canonical());
        let sig = sign_with(&TEST_SECRET, &json);
        let only_6529s = Trust { pq: PQ_KEYS, ..test_trust() };
        assert_eq!(crate::verify(&json, &sig, only_6529s), Err(Error::Cosignature(PqCheck::Unknown)));
    }

    /// A co-signed list is taken, and the member changes nothing else a
    /// release reads: the same list, the same envelope. Shipped releases read
    /// it the same way, because a list's unknown fields are ignored.
    #[test]
    fn a_co_signed_list_is_taken_and_the_member_changes_nothing_else() {
        let body = sample().canonical();
        let json = cosign(&body);
        assert_eq!(check(&json, TEST_PQ_KEYS), PqCheck::Verified(vec![TEST_PQ_KEY_ID.to_string()]));
        assert_eq!(Feed::parse(&json).unwrap(), Feed::parse(&body).unwrap());
        let sig = sign_with(&TEST_SECRET, &json);
        assert_eq!(crate::verify(&json, &sig, test_trust()).unwrap(), sample());
        let held = Held::verify(&json, &sig, test_trust()).unwrap();
        assert_eq!(held.feed, sample());
        assert_eq!(held.json, json);
        let env = held.envelope();
        assert!(env.len() <= envelope::MAX_ENVELOPE_BYTES);
        assert_eq!(envelope::decode(&env).unwrap(), (json.as_slice(), sig.as_slice()));
        assert_eq!(Held::from_envelope(&env, test_trust()).unwrap(), held);
        // What the co-signature covers is the list as it was before the
        // member went in.
        let (cut, array) = split(&json).unwrap().unwrap();
        assert_eq!(cut, body);
        assert_eq!(array.first(), Some(&b'['));
        assert_eq!(array.last(), Some(&b']'));
    }

    /// The ECDSA signature alone, as lists were signed before co-signing
    /// began: refused, by each entry point.
    #[test]
    fn a_list_without_a_co_signature_is_refused() {
        let json = sample().canonical();
        let sig = sign_with(&TEST_SECRET, &json);
        let refused = Err(Error::Cosignature(PqCheck::Absent));
        assert_eq!(crate::verify(&json, &sig, test_trust()), refused);
        assert_eq!(Held::verify(&json, &sig, test_trust()).map(|h| h.feed), refused);
        assert_eq!(Held::from_envelope(&envelope::encode(&json, &sig), test_trust()).map(|h| h.feed), refused);
        assert_eq!(
            Error::Cosignature(PqCheck::Absent).to_string(),
            "it carries no post-quantum co-signature, which this release requires"
        );
    }

    /// A co-signature that doesn't verify refuses the list, even when the
    /// ECDSA signature over the list with it does.
    #[test]
    fn a_co_signature_that_fails_is_refused() {
        let body = sample().canonical();
        let failed = Err(Error::Cosignature(PqCheck::Failed(vec![TEST_PQ_KEY_ID.to_string()])));
        // The list changed after it was co-signed.
        let json = cosign(&body);
        let changed = String::from_utf8(json.clone()).unwrap().replacen("\"sequence\":1", "\"sequence\":9", 1);
        assert_ne!(changed.as_bytes(), json);
        let sig = sign_with(&TEST_SECRET, changed.as_bytes());
        assert_eq!(crate::verify(changed.as_bytes(), &sig, test_trust()), failed);
        // One character of the signature changed.
        let at = json.len() - 10;
        let mut broken = json.clone();
        broken[at] = if json[at] == b'A' { b'B' } else { b'A' };
        let sig = sign_with(&TEST_SECRET, &broken);
        assert_eq!(crate::verify(&broken, &sig, test_trust()), failed);
        // 6529's key id on a signature of the right size that isn't 6529's.
        let zeros = format!(
            "{{\"algorithm\":\"{ML_DSA_87}\",\"key\":\"{RELEASES_PQ_KEY_ID}\",\"signature\":\"{}AA==\"}}",
            "A".repeat(6168)
        );
        let json = with_member(&body, &zeros);
        assert_eq!(check(&json, PQ_KEYS), PqCheck::Failed(vec![RELEASES_PQ_KEY_ID.to_string()]));
        let sig = sign_with(&TEST_SECRET, &json);
        let with_6529s = Trust { pq: PQ_KEYS, ..test_trust() };
        let e = crate::verify(&json, &sig, with_6529s).unwrap_err();
        assert_eq!(e, Error::Cosignature(PqCheck::Failed(vec![RELEASES_PQ_KEY_ID.to_string()])));
        assert!(e.to_string().contains("does not verify"), "{e}");
    }

    /// A co-signature by a key this release doesn't know refuses the list.
    #[test]
    fn a_co_signature_by_another_key_is_refused() {
        let body = sample().canonical();
        let json = with_member(&body, &entry_by(&[0x77; 32], &body));
        assert_eq!(check(&json, TEST_PQ_KEYS), PqCheck::Unknown);
        let sig = sign_with(&TEST_SECRET, &json);
        let e = crate::verify(&json, &sig, test_trust()).unwrap_err();
        assert_eq!(e, Error::Cosignature(PqCheck::Unknown));
        assert!(e.to_string().contains("a key this release does not know"), "{e}");
    }

    /// A member that can't be read refuses the list.
    #[test]
    fn a_co_signature_that_cannot_be_read_is_refused() {
        let body = sample().canonical();
        let not_last = String::from_utf8(cosign(&body)).unwrap().replacen("]}\n", "],\"x\":1}\n", 1);
        let first = String::from_utf8(body.clone()).unwrap().replacen('{', "{\"pq_signatures\":{},", 1);
        let lists = [
            not_last.into_bytes(),
            first.into_bytes(),
            with_member(&body, ""),
            with_member(&body, &["{\"algorithm\":\"x\",\"key\":\"y\",\"signature\":\"z\"}"; 9].join(",")),
            with_member(&body, "{\"algorithm\":\"ml-dsa-87\"}"),
        ];
        for json in &lists {
            let sig = sign_with(&TEST_SECRET, json);
            let e = crate::verify(json, &sig, test_trust()).unwrap_err();
            assert!(matches!(&e, Error::Cosignature(PqCheck::Malformed(_))), "{e:?}");
            assert!(e.to_string().contains("cannot be read"), "{e}");
        }
    }

    #[test]
    fn a_list_without_a_member_is_absent_and_a_misplaced_one_is_malformed() {
        let body = sample().canonical();
        assert_eq!(split(&body).unwrap(), None);
        assert_eq!(check(&body, PQ_KEYS), PqCheck::Absent);
        let first = String::from_utf8(body.clone()).unwrap().replacen('{', "{\"pq_signatures\":{},", 1);
        assert!(matches!(check(first.as_bytes(), PQ_KEYS), PqCheck::Malformed(_)));
        let too_many = with_member(&body, &["{\"algorithm\":\"x\",\"key\":\"y\",\"signature\":\"z\"}"; 9].join(","));
        assert!(matches!(check(&too_many, PQ_KEYS), PqCheck::Malformed(_)));
    }

    #[test]
    fn a_long_reason_is_cut() {
        assert_eq!(capped("short"), "short");
        assert_eq!(capped(&"x".repeat(500)).chars().count(), MAX_REASON_CHARS + 3);
        assert_eq!(capped(&"é".repeat(200)).chars().count(), MAX_REASON_CHARS + 3);
    }

    #[test]
    fn only_a_verified_co_signature_is_taken() {
        assert!(PqCheck::Verified(vec!["0x1".into()]).taken());
        assert!(!PqCheck::Absent.taken());
        assert!(!PqCheck::Unknown.taken());
        assert!(!PqCheck::Failed(vec!["0x1".into()]).taken());
        assert!(!PqCheck::Malformed("x".into()).taken());
        assert!(PqCheck::Verified(vec![RELEASES_PQ_KEY_ID.into()]).words().contains(RELEASES_PQ_KEY_ID));
    }
}
