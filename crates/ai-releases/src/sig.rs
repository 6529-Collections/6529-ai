//! `releases.json.sig` and the check of the list's signature
//! (`docs/updates.md`, section 3).
//!
//! The file is one JSON object, the 6529 validator's:
//!
//! ```json
//! {"format":1,"algorithm":"ecdsa-secp256k1-sha256",
//!  "key":"0x<the key's address, 40 hex digits>",
//!  "signature":"0x<r || s, 128 hex digits>"}
//! ```
//!
//! `key` is the signing key's Ethereum-style address, so a later release can
//! trust a successor key beside the current one; `signature` is ECDSA over
//! secp256k1 of [`crate::digest`] (AWS KMS `Sign`, `ECDSA_SHA_256`, message
//! type `DIGEST`), `s` in its low form as the producer writes it. A high
//! `s` is read too.

use crate::feed::Feed;
use crate::{digest, Error, Trust, MAX_SIG_BYTES};
use serde::{Deserialize, Serialize};

/// The algorithm's name in the file.
pub const ALGORITHM: &str = "ecdsa-secp256k1-sha256";

/// `releases.json.sig`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SigFile {
    /// 1.
    pub format: u32,
    /// [`ALGORITHM`].
    pub algorithm: String,
    /// The signing key's address, `0x` and 40 hex digits (any case).
    pub key: String,
    /// `0x` and 128 hex digits: `r || s`.
    pub signature: String,
}

impl SigFile {
    /// The file for a signature by the key whose address is `key`.
    pub fn new(key: &str, signature: &[u8; 64]) -> Self {
        SigFile {
            format: 1,
            algorithm: ALGORITHM.into(),
            key: key.into(),
            signature: format!("0x{}", crate::hex(signature)),
        }
    }

    /// The file's bytes: compact JSON and a line break.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = serde_json::to_vec(self).unwrap_or_default();
        out.push(b'\n');
        out
    }

    /// Parses the file.
    ///
    /// # Errors
    ///
    /// Too large, not JSON of this shape, another format or algorithm.
    pub fn parse(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() > MAX_SIG_BYTES {
            return Err(Error::TooLarge("releases.json.sig"));
        }
        let s: SigFile =
            serde_json::from_slice(bytes).map_err(|e| Error::Malformed(format!("releases.json.sig: {e}")))?;
        if s.format != 1 {
            return Err(Error::Format(s.format));
        }
        if s.algorithm != ALGORITHM {
            return Err(Error::Malformed(format!("releases.json.sig: algorithm {:?}", s.algorithm)));
        }
        Ok(s)
    }

    /// `r || s`.
    fn signature(&self) -> Result<[u8; 64], Error> {
        let h = self.signature.strip_prefix("0x").unwrap_or("");
        let mut out = [0u8; 64];
        if h.len() != 128 {
            return Err(Error::Malformed("releases.json.sig: a signature is 0x and 128 hex digits".into()));
        }
        for (i, b) in out.iter_mut().enumerate() {
            *b = h
                .get(2 * i..2 * i + 2)
                .and_then(|x| u8::from_str_radix(x, 16).ok())
                .ok_or_else(|| Error::Malformed("releases.json.sig: a signature is hex".into()))?;
        }
        Ok(out)
    }
}

/// Checks `sig` (the bytes of `releases.json.sig`) over `json` (the bytes
/// of `releases.json`) with the trusted ECDSA key its `key` names, then the
/// list's post-quantum co-signature with `trust.pq` ([`crate::pq::check`]),
/// then parses the list and checks its rules. This is the one check every
/// list goes through: the service's fetch and the list it kept, the
/// updater's lists, and `update check --feed`.
///
/// The signature is checked before the list is read, over the bytes as
/// received: nothing of an unsigned list is parsed past its size. A list is
/// taken only when its co-signature is [`crate::PqCheck::Verified`]
/// (`docs/updates.md`, section 3.5).
///
/// # Errors
///
/// Why the pair was refused: the key isn't trusted, the signature doesn't
/// verify, the co-signature is missing or doesn't verify with a trusted
/// key, or the list breaks a rule.
pub fn verify(json: &[u8], sig: &[u8], trust: Trust<'_>) -> Result<Feed, Error> {
    if json.len() > crate::MAX_FEED_BYTES {
        return Err(Error::TooLarge("releases.json"));
    }
    let file = SigFile::parse(sig)?;
    let signature = file.signature()?;
    let key = trust
        .ecdsa
        .iter()
        .find(|k| {
            ai_keys::ecdsa::address_of_sec1(&k[..]).is_ok_and(|a| a.to_string().eq_ignore_ascii_case(file.key.trim()))
        })
        .ok_or_else(|| Error::UnknownKey(file.key.clone()))?;
    ai_keys::ecdsa::verify_prehash(&key[..], &digest(json), &signature).map_err(|_| Error::BadSignature)?;
    let pq = crate::pq::check(json, trust.pq);
    if !pq.taken() {
        return Err(Error::Cosignature(pq));
    }
    Feed::parse(json)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::feed::tests::sample;
    use crate::pq::tests::{cosign, test_trust};

    /// A test signing key, never 6529's: the 6529 validator's and 6529
    /// Desktop's test secret.
    pub const TEST_SECRET: [u8; 32] = [0x65; 32];

    pub fn test_key() -> [u8; 65] {
        ai_keys::ecdsa::public_key_of_secret(&TEST_SECRET).unwrap()
    }

    /// `json` signed with `secret`, as the producer signs it.
    pub fn sign_with(secret: &[u8; 32], json: &[u8]) -> Vec<u8> {
        let sig = ai_keys::ecdsa::sign_prehash(secret, &crate::digest(json)).unwrap();
        let address = ai_keys::ecdsa::address_of_secret(secret).unwrap().to_string();
        SigFile::new(&address, &sig).to_bytes()
    }

    #[test]
    fn a_signed_list_verifies_with_its_key() {
        let json = cosign(&sample().canonical());
        let sig = sign_with(&TEST_SECRET, &json);
        assert_eq!(verify(&json, &sig, test_trust()).unwrap(), sample());
        // With another key beside it, the file's key picks the right one.
        let other = ai_keys::ecdsa::public_key_of_secret(&[0x77; 32]).unwrap();
        assert!(verify(&json, &sig, Trust { ecdsa: &[other, test_key()], ..test_trust() }).is_ok());
    }

    /// A vector a second implementation can check: the sample list's
    /// canonical bytes, signed with the test secret by RFC 6979.
    #[test]
    fn the_test_vector_is_stable() {
        let json = sample().canonical();
        assert_eq!(
            crate::hex(&crate::digest(&json)),
            crate::hex(&{
                use sha2::Digest;
                let mut h = sha2::Sha256::new();
                h.update(b"6529 AI releases v1\x00");
                h.update(&json);
                <[u8; 32]>::from(h.finalize())
            })
        );
        let sig = sign_with(&TEST_SECRET, &json);
        let again = sign_with(&TEST_SECRET, &json);
        assert_eq!(sig, again, "RFC 6979 nonces make the same signature");
        let text = String::from_utf8(sig).unwrap();
        assert!(text.starts_with("{\"format\":1,\"algorithm\":\"ecdsa-secp256k1-sha256\",\"key\":\"0x"), "{text}");
    }

    #[test]
    fn a_tampered_list_or_signature_is_refused() {
        let json = cosign(&sample().canonical());
        let sig = sign_with(&TEST_SECRET, &json);
        // One byte of the list changed: still valid JSON, still a valid list.
        let tampered = String::from_utf8(json.clone()).unwrap().replace("\"sequence\":1", "\"sequence\":9");
        assert_eq!(verify(tampered.as_bytes(), &sig, test_trust()), Err(Error::BadSignature));
        // A space added: the bytes are what is signed, not the meaning.
        let mut spaced = json.clone();
        spaced.insert(1, b' ');
        assert_eq!(verify(&spaced, &sig, test_trust()), Err(Error::BadSignature));
        // The signature changed.
        let mut s = SigFile::parse(&sig).unwrap();
        let last = if s.signature.ends_with('0') { "1" } else { "0" };
        s.signature.replace_range(s.signature.len() - 1.., last);
        assert_eq!(verify(&json, &s.to_bytes(), test_trust()), Err(Error::BadSignature));
        // Garbage, the wrong algorithm, a short signature, a large file.
        assert!(matches!(verify(&json, b"{}", test_trust()), Err(Error::Malformed(_))));
        let mut alg = SigFile::parse(&sig).unwrap();
        alg.algorithm = "ed25519-sha256".into();
        assert!(matches!(verify(&json, &alg.to_bytes(), test_trust()), Err(Error::Malformed(_))));
        let mut short = SigFile::parse(&sig).unwrap();
        short.signature.truncate(20);
        assert!(matches!(verify(&json, &short.to_bytes(), test_trust()), Err(Error::Malformed(_))));
        assert!(matches!(verify(&json, &vec![b' '; MAX_SIG_BYTES + 1], test_trust()), Err(Error::TooLarge(_))));
    }

    #[test]
    fn a_list_signed_by_another_key_is_refused() {
        let json = cosign(&sample().canonical());
        // Signed by a key this build doesn't trust, naming itself.
        let other = sign_with(&[0x77; 32], &json);
        assert!(matches!(verify(&json, &other, test_trust()), Err(Error::UnknownKey(_))));
        // Signed by another key but naming the trusted one.
        let mut lie = SigFile::parse(&other).unwrap();
        lie.key = ai_keys::ecdsa::address_of_secret(&TEST_SECRET).unwrap().to_string();
        assert_eq!(verify(&json, &lie.to_bytes(), test_trust()), Err(Error::BadSignature));
        // The test secret's list is refused by a release build: only 6529's
        // key is built in.
        let ours = sign_with(&TEST_SECRET, &json);
        assert!(matches!(verify(&json, &ours, crate::TRUSTED), Err(Error::UnknownKey(_))));
    }

    #[test]
    fn the_keys_address_is_matched_in_any_case() {
        let json = cosign(&sample().canonical());
        let mut s = SigFile::parse(&sign_with(&TEST_SECRET, &json)).unwrap();
        s.key = s.key.to_ascii_uppercase().replace("0X", "0x");
        assert!(verify(&json, &s.to_bytes(), test_trust()).is_ok());
    }
}
