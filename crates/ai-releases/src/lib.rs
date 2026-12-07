//! 6529 AI's signed release list (`docs/updates.md`).
//!
//! 6529 publishes one file, `releases.json`, that lists every release of
//! 6529 AI, newest first, with its files' sizes and SHA-256s, and a
//! detached signature, `releases.json.sig`. The format, the signature file
//! and the rules are the 6529 validator's (its `docs/releases-feed.md`,
//! sections 2 and 3), in 6529 AI's own domain ([`DOMAIN`]) and with 6529
//! AI's own key ([`TRUSTED_KEYS`]). The code is the validator's `releases`
//! crate, copied and changed for 6529 AI: a build finds itself by its
//! compiled version, and the chain's fields and floors are left out.
//!
//! What a list is worth rests on its two signatures alone, never on the
//! host that serves it or its TLS certificate. [`verify`] checks the
//! signature over `SHA-256(`[`DOMAIN`]` || 0x00 || releases.json)` with a key
//! built into the release, then the post-quantum co-signature the list
//! carries, made with a second key in AWS KMS (ML-DSA-87, [`pq::check`]).
//! A list is taken only when both verify with the keys of a [`Trust`]
//! ([`TRUSTED`] in a build). The list's [`Feed::sequence`] only grows, so
//! a service that holds a list refuses an older one ([`Held`]).
//!
//! | Module | Contents |
//! | --- | --- |
//! | [`feed`] | [`Feed`], [`Release`], [`ReleaseFile`], [`UnsafeVersion`]: the list's JSON and its rules |
//! | [`sig`] | `releases.json.sig` and [`verify`] |
//! | [`version`] | [`Version`]: release names and their order |
//! | [`envelope`] | The list and its signature in one file |
//! | [`assess`](mod@assess) | What a list says to a running build, and whether it may install a release or go back to one |
//! | [`notes`] | A release's full notes, the file `NOTES.md` among its files |
//! | [`records`] | The files the service and the updater pass each other |
//! | [`words`] | The words of each update state and result |
//! | [`time`] | The UTC times and dates the list writes |
//! | [`pq`] | The post-quantum co-signature inside the list: [`pq::check`], what it found ([`PqCheck`]), and 6529's key ([`PQ_KEYS`]) |
//!
//! The keys travel together, as a [`Trust`]: the service, the updater and
//! the command line pass [`TRUSTED`], and the tests their own.

#![warn(missing_docs)]

pub mod assess;
pub mod envelope;
pub mod feed;
pub mod notes;
pub mod pq;
pub mod records;
pub mod sig;
pub mod time;
pub mod version;
pub mod words;

pub use assess::{assess, may_go_back, may_install, Assessment, Build, Urgent, Verdict};
pub use feed::{Feed, Release, ReleaseFile, UnsafeVersion};
pub use pq::{PqCheck, PqKey, PQ_KEYS};
pub use sig::{verify, SigFile};
pub use version::Version;

use sha2::Digest;

/// The domain the signature is made in: `SHA-256(DOMAIN || 0x00 ||
/// releases.json)` is what KMS signs. No other 6529 signature uses it, so
/// no other signed message, the validator's release list among them,
/// passes for a 6529 AI release list.
pub const DOMAIN: &[u8] = b"6529 AI releases v1";

/// The list's format this crate reads. A list of another format is refused
/// as a whole.
pub const FEED_FORMAT: u32 = 1;

/// Where the service looks for the list by default (`[update] url`).
pub const DEFAULT_URL: &str = "https://6529.io/ai/releases.json";

/// The page people download releases from, when the list names none.
pub const DOWNLOAD_PAGE: &str = "https://6529.io/ai";

/// The largest `releases.json` read: the validator's limit, so one site
/// reader and one tool fit every product's list.
pub const MAX_FEED_BYTES: usize = 56 * 1024;

/// The largest `releases.json.sig` read.
pub const MAX_SIG_BYTES: usize = 1024;

/// 6529's release-list keys for 6529 AI, uncompressed SEC1 (`04 || x ||
/// y`): AWS KMS, `ECC_SECG_P256K1`, made on 21 November 2026. The same key, with its address, is in
/// deploy/release/release-key.pub.
pub const RELEASE_KEYS: &[[u8; 65]] = &[[
    0x04, 0x8b, 0x71, 0xbe, 0xd9, 0xcd, 0x14, 0x09, 0xfa, 0xf9, 0x0a, 0xd0, 0x26, 0x0e, 0xbd, 0x63, 0x3c, 0xc7, 0x56,
    0x30, 0x98, 0x13, 0x77, 0x86, 0xf2, 0xfc, 0x52, 0xdb, 0xc1, 0x45, 0x89, 0x43, 0xa2, 0x1e, 0x40, 0x89, 0xdc, 0xa6,
    0xbc, 0xb3, 0x1f, 0x55, 0xf2, 0x38, 0x9e, 0x13, 0x93, 0xf8, 0x28, 0xf6, 0xbb, 0x2a, 0xd0, 0xd2, 0x4e, 0x70, 0x96,
    0xb2, 0x83, 0x23, 0x97, 0xaf, 0x54, 0xce, 0x27,
]];

/// The address of `RELEASE_KEYS[0]`, as each list's signature names it.
pub const RELEASE_KEY_ADDRESS: &str = "0xe8FA289405f8Bd4227aec6256cCD412aE9d0a37B";

/// The keys a list may be signed with, in this build: 6529's. A later
/// release adds a successor beside the current key before the old one is
/// retired.
#[cfg(not(feature = "test-feed"))]
pub const TRUSTED_KEYS: &[[u8; 65]] = RELEASE_KEYS;

/// The key a test-feed build trusts: the end to end tests' alone. Its
/// post-quantum keys are 6529's and the end to end tests' (`TRUSTED_PQ_KEYS`).
#[cfg(feature = "test-feed")]
pub const TRUSTED_KEYS: &[[u8; 65]] = &[TEST_FEED_KEY];

/// True in a build made with the Cargo feature `test-feed`.
pub const TEST_FEED: bool = cfg!(feature = "test-feed");

/// The end to end tests' list key, trusted by a test-feed build alone. Its
/// secret is kept outside the repository. `release.py info` finds a
/// test-feed build by [`TEST_FEED_MARK`], and `release.py manifest` refuses
/// its packages.
#[cfg(feature = "test-feed")]
pub const TEST_FEED_KEY: [u8; 65] = [
    0x04, 0xe1, 0x66, 0x36, 0x36, 0xcf, 0x98, 0x7d, 0xdf, 0xce, 0xd3, 0xf5, 0x0b, 0xb6, 0x7c, 0xb6, 0x49, 0x22, 0xae,
    0xe5, 0x35, 0xc7, 0x34, 0xba, 0x94, 0x9a, 0x02, 0xeb, 0xd0, 0x9c, 0x1a, 0x86, 0x56, 0x75, 0x30, 0x6c, 0xa5, 0xfa,
    0xb2, 0x54, 0x8e, 0x8a, 0x12, 0x33, 0x52, 0xd9, 0xad, 0x5a, 0x82, 0xc0, 0xe1, 0x3d, 0xc8, 0x9d, 0x4c, 0x59, 0x8f,
    0x20, 0x95, 0x55, 0x48, 0x24, 0xf9, 0x20, 0xf1,
];

/// [`TEST_FEED_KEY`] as an Ethereum-style address.
#[cfg(feature = "test-feed")]
pub const TEST_FEED_KEY_ADDRESS: &str = "0xbaF457835a4786d5bafa94cA52C1676e3c0Ef86b"; // scrub-check: allow(eth-address): the end to end tests' key, no one's wallet

/// The line a test-feed build prints under `6529-ai --version` and logs at
/// start. A build without the feature holds no such text, so `release.py
/// info` finds it in a test-feed build's programs alone, and `release.py
/// manifest` refuses that package.
#[cfg(feature = "test-feed")]
pub const TEST_FEED_MARK: &str = "6529 AI TEST-FEED build: trusts a test release key; never ship";

/// The keys a list's post-quantum co-signature may be made with, in this
/// build: 6529's ([`PQ_KEYS`]).
#[cfg(not(feature = "test-feed"))]
pub const TRUSTED_PQ_KEYS: &[PqKey<'static>] = PQ_KEYS;

/// The post-quantum keys a test-feed build trusts: 6529's, then the end to
/// end tests' ([`pq::TEST_PQ_KEY`], from the public seed `[0x65; 32]`).
#[cfg(feature = "test-feed")]
pub const TRUSTED_PQ_KEYS: &[PqKey<'static>] = &[pq::RELEASES_PQ, pq::TEST_PQ];

/// The keys a list is checked with: the ECDSA keys of its signature,
/// `releases.json.sig` (`docs/updates.md`, section 3), and the
/// post-quantum keys of the co-signature inside it (section 3.5). A list is
/// taken only when both verify ([`verify`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Trust<'a> {
    /// secp256k1 keys, uncompressed SEC1 (`04 || x || y`).
    pub ecdsa: &'a [[u8; 65]],
    /// ML-DSA keys.
    pub pq: &'a [PqKey<'a>],
}

/// What this build checks a list with: [`TRUSTED_KEYS`] and
/// [`TRUSTED_PQ_KEYS`].
pub const TRUSTED: Trust<'static> = Trust { ecdsa: TRUSTED_KEYS, pq: TRUSTED_PQ_KEYS };

/// Whether `url` may be the list's address (`[update] url`): `https://`
/// and a host, with no user name.
pub fn feed_url_ok(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else { return false };
    let host_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..host_end];
    !authority.is_empty()
        && !authority.contains('@')
        && url.len() <= 512
        && !url.chars().any(|c| c.is_control() || c.is_whitespace())
}

/// The address of a release's file beside the list at `feed_url`: the
/// list's folder, then `download/VERSION/NAME`.
pub fn file_url(feed_url: &str, version: &str, name: &str) -> String {
    let base = feed_url.split(['?', '#']).next().unwrap_or(feed_url);
    let folder = match base.rfind('/') {
        Some(i) if i >= "https://".len() => &base[..=i],
        _ => base,
    };
    format!("{folder}download/{version}/{name}")
}

/// What is signed: `SHA-256(DOMAIN || 0x00 || releases.json)`. The zero
/// byte ends the domain; JSON never holds one.
pub fn digest(feed: &[u8]) -> [u8; 32] {
    let mut h = sha2::Sha256::new();
    h.update(DOMAIN);
    h.update([0u8]);
    h.update(feed);
    h.finalize().into()
}

/// The site's `X-Release-List-Pair` for a list and its signature: the
/// first 32 hex digits of SHA-256 of the list's length in decimal, a line
/// break, the list and the signature.
pub fn pair_id(json: &[u8], sig: &[u8]) -> String {
    let mut h = sha2::Sha256::new();
    h.update(json.len().to_string().as_bytes());
    h.update(b"\n");
    h.update(json);
    h.update(sig);
    let out: [u8; 32] = h.finalize().into();
    hex(&out[..16])
}

/// Lowercase hex of `bytes`, no prefix.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The SHA-256 of `bytes`, in lowercase hex.
pub fn sha256_hex(bytes: &[u8]) -> String {
    hex(&sha2::Sha256::digest(bytes))
}

/// Why a list or its signature was refused, in words a person can read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// Larger than [`MAX_FEED_BYTES`] or [`MAX_SIG_BYTES`].
    TooLarge(&'static str),
    /// Not JSON of the expected shape.
    Malformed(String),
    /// Another format than [`FEED_FORMAT`].
    Format(u32),
    /// The signature names a key this release does not know.
    UnknownKey(String),
    /// The signature does not verify with the key it names.
    BadSignature,
    /// The list's post-quantum co-signature is missing, doesn't verify, is
    /// by a key this release doesn't know, or can't be read: what
    /// [`pq::check`] found, never [`PqCheck::Verified`].
    Cosignature(PqCheck),
    /// The list breaks a rule of `docs/updates.md`.
    Invalid(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::TooLarge(what) => write!(f, "{what} is larger than this release reads"),
            Error::Malformed(m) => write!(f, "not a release list: {m}"),
            Error::Format(n) => write!(f, "a release list of format {n}, which this release cannot read"),
            Error::UnknownKey(k) => write!(f, "signed by {k}, a key this release does not know"),
            Error::BadSignature => f.write_str("its signature is not 6529's"),
            Error::Cosignature(PqCheck::Absent) => {
                f.write_str("it carries no post-quantum co-signature, which this release requires")
            }
            Error::Cosignature(PqCheck::Failed(ids)) => {
                write!(f, "its post-quantum co-signature by key {} does not verify", ids.join(", "))
            }
            Error::Cosignature(PqCheck::Unknown) => {
                f.write_str("its post-quantum co-signature is by a key this release does not know")
            }
            Error::Cosignature(PqCheck::Malformed(why)) => {
                write!(f, "its post-quantum co-signature cannot be read ({why})")
            }
            Error::Cosignature(PqCheck::Verified(_)) => f.write_str("its post-quantum co-signature verifies"),
            Error::Invalid(m) => write!(f, "the release list breaks its rules: {m}"),
        }
    }
}

impl std::error::Error for Error {}

/// A list that verified, with the bytes it came from: what the service
/// and the updater keep, and the sequence they won't go below.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Held {
    /// The parsed list.
    pub feed: Feed,
    /// `releases.json`, byte for byte as signed.
    pub json: Vec<u8>,
    /// `releases.json.sig`, byte for byte.
    pub sig: Vec<u8>,
}

impl Held {
    /// Verifies `json` and `sig` with `trust`, its signature and its
    /// post-quantum co-signature ([`verify`]), and parses the list.
    ///
    /// # Errors
    ///
    /// Why the pair was refused.
    pub fn verify(json: &[u8], sig: &[u8], trust: Trust<'_>) -> Result<Self, Error> {
        let feed = verify(json, sig, trust)?;
        Ok(Held { feed, json: json.to_vec(), sig: sig.to_vec() })
    }

    /// Verifies an envelope ([`envelope`]) with `trust`.
    ///
    /// # Errors
    ///
    /// Not an envelope, or a pair [`Held::verify`] refuses.
    pub fn from_envelope(bytes: &[u8], trust: Trust<'_>) -> Result<Self, Error> {
        let (json, sig) = envelope::decode(bytes)?;
        Held::verify(json, sig, trust)
    }

    /// The list and its signature in one file.
    pub fn envelope(&self) -> Vec<u8> {
        envelope::encode(&self.json, &self.sig)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a list's signature covers, the site's pair header and a file's
    /// SHA-256, each from Python's hashlib.
    #[test]
    fn digests_are_the_known_answers() {
        assert_eq!(hex(&digest(b"{}")), "c2398d23d22bff48599942e40460546bbf227ac190b768f81b239a2ef6ac5c14");
        assert_eq!(pair_id(br#"{"version":1}"#, b"signature"), "6db4b79053743b401c83625d67e813aa");
        assert_eq!(sha256_hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(
            sha256_hex(&vec![b'a'; 1_000_000]),
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
        );
    }

    /// The build every release ships trusts 6529's keys alone.
    #[cfg(not(feature = "test-feed"))]
    #[test]
    fn a_default_build_trusts_no_test_key() {
        const { assert!(!TEST_FEED) };
        assert_eq!(TRUSTED_KEYS, RELEASE_KEYS);
        let test = ai_keys::ecdsa::public_key_of_secret(&[0x65; 32]).unwrap();
        assert!(!TRUSTED_KEYS.contains(&test));
        assert_eq!(TRUSTED_PQ_KEYS, PQ_KEYS);
        assert_eq!(TRUSTED, Trust { ecdsa: RELEASE_KEYS, pq: PQ_KEYS });
        assert!(TRUSTED.pq.iter().all(|k| k.public_key != pq::TEST_PQ_KEY.as_slice() && k.id != pq::TEST_PQ_KEY_ID));
    }

    /// The key built in is 6529's: its address is the one the docs give, and
    /// deploy/release/release-key.pub, which release.py signs against,
    /// holds the same key and address.
    #[test]
    fn the_release_key_is_the_one_in_release_key_pub() {
        assert_eq!(RELEASE_KEYS.len(), 1);
        let address = ai_keys::ecdsa::address_of_sec1(&RELEASE_KEYS[0]).unwrap();
        assert_eq!(address.to_string(), RELEASE_KEY_ADDRESS.to_ascii_lowercase());
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../deploy/release/release-key.pub");
        let text = std::fs::read_to_string(path).unwrap();
        let hex: String = RELEASE_KEYS[0].iter().map(|b| format!("{b:02x}")).collect();
        assert!(text.lines().any(|l| l == format!("secp256k1 {hex}")), "release-key.pub holds another key");
        assert!(
            text.lines().any(|l| l == format!("address {RELEASE_KEY_ADDRESS}")),
            "release-key.pub names another address"
        );
    }

    #[cfg(feature = "test-feed")]
    #[test]
    fn a_test_feed_build_trusts_the_test_key_and_says_so() {
        const { assert!(TEST_FEED) };
        assert_eq!(TRUSTED_KEYS.last(), Some(&TEST_FEED_KEY));
        let address = ai_keys::ecdsa::address_of_sec1(&TEST_FEED_KEY).unwrap();
        assert_eq!(address.to_string(), TEST_FEED_KEY_ADDRESS.to_ascii_lowercase());
        assert_eq!(TRUSTED_PQ_KEYS, [pq::RELEASES_PQ, pq::TEST_PQ]);
        assert_eq!(TRUSTED, Trust { ecdsa: TRUSTED_KEYS, pq: TRUSTED_PQ_KEYS });
    }

    /// A test-feed build's post-quantum keys take a list co-signed with the
    /// test key, and refuse one without a co-signature, with one that
    /// doesn't verify, or by another key.
    #[cfg(feature = "test-feed")]
    #[test]
    fn a_test_feed_build_requires_the_co_signature_too() {
        use crate::pq::tests::{cosign, entry_by, with_member};
        use crate::sig::tests::{sign_with, test_key, TEST_SECRET};
        let ecdsa = [test_key()];
        let trust = Trust { ecdsa: &ecdsa, pq: TRUSTED.pq };
        let signed = |json: &[u8]| verify(json, &sign_with(&TEST_SECRET, json), trust);
        let body = feed::tests::sample().canonical();
        assert_eq!(signed(&cosign(&body)), Ok(feed::tests::sample()));
        assert_eq!(signed(&body), Err(Error::Cosignature(PqCheck::Absent)));
        let other = with_member(&body, &entry_by(&[0x77; 32], &body));
        assert_eq!(signed(&other), Err(Error::Cosignature(PqCheck::Unknown)));
        let mut changed = cosign(&body);
        let at = changed.len() - 10;
        changed[at] = if changed[at] == b'A' { b'B' } else { b'A' };
        assert_eq!(signed(&changed), Err(Error::Cosignature(PqCheck::Failed(vec![pq::TEST_PQ_KEY_ID.into()]))));
        assert!(matches!(signed(&with_member(&body, "")), Err(Error::Cosignature(PqCheck::Malformed(_)))));
    }

    #[cfg(feature = "test-feed")]
    #[test]
    fn the_mark_is_one_line_a_byte_search_finds() {
        assert!(TEST_FEED_MARK.is_ascii() && !TEST_FEED_MARK.contains('\n'));
        assert!(TEST_FEED_MARK.contains("TEST-FEED") && TEST_FEED_MARK.contains("never ship"));
    }

    #[test]
    fn the_list_is_fetched_over_https_only() {
        assert!(feed_url_ok(DEFAULT_URL));
        assert!(feed_url_ok("https://example.org/feed/releases.json?x=1"));
        for url in [
            "http://6529.io/ai/releases.json",
            "https://",
            "https:///x",
            "ftp://h/x",
            // scrub-check: allow(email): a user name in a URL, which the rule refuses
            concat!("https://user", "@6529.io/ai/releases.json"),
            "https://6529.io/ai/releases json",
        ] {
            assert!(!feed_url_ok(url), "{url}");
        }
    }

    #[test]
    fn files_are_beside_the_list() {
        assert_eq!(
            file_url(DEFAULT_URL, "0.1.0-rc.3", "6529-ai_0.1.0-rc.3_amd64.deb"),
            "https://6529.io/ai/download/0.1.0-rc.3/6529-ai_0.1.0-rc.3_amd64.deb"
        );
        assert_eq!(
            file_url("https://example.org/a/b/releases.json?v=2", "1.0.0", "x.dmg"),
            "https://example.org/a/b/download/1.0.0/x.dmg"
        );
    }

    #[test]
    fn the_digest_is_domain_separated() {
        let d = digest(b"{}");
        assert_ne!(d, <[u8; 32]>::from(sha2::Sha256::digest(b"{}")));
        // sha256(b"6529 AI releases v1\x00{}"), as Python's hashlib computes it.
        let mut h = sha2::Sha256::new();
        h.update(b"6529 AI releases v1\x00{}");
        assert_eq!(d, <[u8; 32]>::from(h.finalize()));
        assert_ne!(digest(b"{} "), d);
    }

    /// The site's pair header, as 6529 Desktop's feed tool computes it.
    #[test]
    fn the_pair_id_covers_both_files() {
        let id = pair_id(b"{}\n", b"sig");
        assert_eq!(id.len(), 32);
        assert_ne!(id, pair_id(b"{}\n", b"sig2"));
        assert_ne!(id, pair_id(b"{} \n", b"sig"));
        let mut h = sha2::Sha256::new();
        h.update(b"3\n{}\nsig");
        assert_eq!(id, hex(&h.finalize()[..16]));
    }
}
