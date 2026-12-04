//! ECDSA on secp256k1 over a 32-byte digest, with the key given as its
//! public point: the signature of 6529 AI's release list
//! (`docs/updates.md`, section 3).
//!
//! The list's signature names its key by an Ethereum-style address, as the
//! 6529 validator's does, so a build that trusts two keys picks the one the
//! file names. A signature is `r || s`, 64 bytes. The producer writes `s`
//! in its low form; [`verify_prehash`] also takes the high form, which
//! signs the same digest, because AWS KMS returns either.

use k256::ecdsa::signature::hazmat::PrehashVerifier;
use k256::ecdsa::{Signature, SigningKey, VerifyingKey};

use crate::{keccak256, Address, B32};

/// Why a key or a signature was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EcdsaError {
    /// Not a point on secp256k1 in SEC1 form.
    BadKey,
    /// `r` or `s` is zero or not below the group order.
    BadSignature,
    /// The signature doesn't verify with the key.
    Mismatch,
}

impl std::fmt::Display for EcdsaError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            EcdsaError::BadKey => "not a secp256k1 public key",
            EcdsaError::BadSignature => "r or s out of range",
            EcdsaError::Mismatch => "the signature doesn't verify",
        })
    }
}

impl std::error::Error for EcdsaError {}

/// The Ethereum-style address of a public key in SEC1 form, compressed
/// (33 bytes) or not (65 bytes): the last 20 bytes of keccak-256 of the
/// point's 64 bytes.
///
/// # Errors
///
/// [`EcdsaError::BadKey`] for anything that isn't a point on the curve.
pub fn address_of_sec1(key: &[u8]) -> Result<Address, EcdsaError> {
    let vk = VerifyingKey::from_sec1_bytes(key).map_err(|_| EcdsaError::BadKey)?;
    Ok(address_of(&vk))
}

fn address_of(vk: &VerifyingKey) -> Address {
    let point = vk.to_sec1_point(false);
    let h = keccak256(&point.as_bytes()[1..]);
    let mut a = [0u8; 20];
    a.copy_from_slice(&h[12..]);
    Address(a)
}

/// Checks `sig`, `r || s`, over `digest` with `key` in SEC1 form. A high
/// `s` is taken in its low form first: k256 refuses a high `s`, and both
/// forms sign the same digest.
///
/// # Errors
///
/// A key that isn't a point, an `r` or `s` out of range, or a signature
/// that doesn't verify.
pub fn verify_prehash(key: &[u8], digest: &B32, sig: &[u8; 64]) -> Result<(), EcdsaError> {
    let vk = VerifyingKey::from_sec1_bytes(key).map_err(|_| EcdsaError::BadKey)?;
    let s = Signature::from_slice(sig).map_err(|_| EcdsaError::BadSignature)?;
    vk.verify_prehash(digest, &s.normalize_s()).map_err(|_| EcdsaError::Mismatch)
}

/// The uncompressed SEC1 public key, `04 || x || y`, of a secret. For tests
/// and tooling: no 6529 AI program holds a release key's secret.
///
/// # Errors
///
/// A secret that is zero or not below the group order.
pub fn public_key_of_secret(secret: &B32) -> Result<[u8; 65], EcdsaError> {
    let sk = SigningKey::from_slice(secret).map_err(|_| EcdsaError::BadKey)?;
    let point = sk.verifying_key().to_sec1_point(false);
    let mut out = [0u8; 65];
    out.copy_from_slice(point.as_bytes());
    Ok(out)
}

/// The address of a secret's public key (tests and tooling).
///
/// # Errors
///
/// As [`public_key_of_secret`].
pub fn address_of_secret(secret: &B32) -> Result<Address, EcdsaError> {
    let sk = SigningKey::from_slice(secret).map_err(|_| EcdsaError::BadKey)?;
    Ok(address_of(sk.verifying_key()))
}

/// Signs `digest` with a secret: RFC 6979 nonces, low `s`. For tests and
/// the test lists of the end to end tests; release lists are signed in AWS
/// KMS.
///
/// # Errors
///
/// As [`public_key_of_secret`].
pub fn sign_prehash(secret: &B32, digest: &B32) -> Result<[u8; 64], EcdsaError> {
    let sk = SigningKey::from_slice(secret).map_err(|_| EcdsaError::BadKey)?;
    let sig: Signature = k256::ecdsa::signature::hazmat::PrehashSigner::sign_prehash(&sk, digest)
        .map_err(|_| EcdsaError::BadSignature)?;
    let mut out = [0u8; 64];
    out.copy_from_slice(&sig.normalize_s().to_bytes());
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: B32 = [0x65; 32];

    #[test]
    fn a_signature_verifies_in_either_form_of_s() {
        let digest = keccak256(b"6529 AI");
        let sig = sign_prehash(&SECRET, &digest).unwrap();
        let key = public_key_of_secret(&SECRET).unwrap();
        verify_prehash(&key, &digest, &sig).unwrap();
        // n - s: the high form of the same signature.
        let n: [u8; 32] = [
            0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xfe, 0xba, 0xae,
            0xdc, 0xe6, 0xaf, 0x48, 0xa0, 0x3b, 0xbf, 0xd2, 0x5e, 0x8c, 0xd0, 0x36, 0x41, 0x41,
        ];
        let mut high = sig;
        let mut borrow = 0i16;
        for i in (0..32).rev() {
            let d = i16::from(n[i]) - i16::from(sig[32 + i]) - borrow;
            borrow = i16::from(d < 0);
            high[32 + i] = (d + 256 * borrow) as u8;
        }
        assert_ne!(high, sig);
        verify_prehash(&key, &digest, &high).unwrap();
        // Compressed keys verify too.
        let compressed = VerifyingKey::from_sec1_bytes(&key).unwrap().to_sec1_point(true);
        verify_prehash(compressed.as_bytes(), &digest, &sig).unwrap();
    }

    #[test]
    fn anything_else_is_refused() {
        let digest = keccak256(b"6529 AI");
        let sig = sign_prehash(&SECRET, &digest).unwrap();
        let key = public_key_of_secret(&SECRET).unwrap();
        assert_eq!(verify_prehash(&key, &keccak256(b"6529"), &sig), Err(EcdsaError::Mismatch));
        let other = public_key_of_secret(&[0x77; 32]).unwrap();
        assert_eq!(verify_prehash(&other, &digest, &sig), Err(EcdsaError::Mismatch));
        assert_eq!(verify_prehash(&[4; 65], &digest, &sig), Err(EcdsaError::BadKey));
        assert_eq!(verify_prehash(&key, &digest, &[0; 64]), Err(EcdsaError::BadSignature));
        assert_eq!(public_key_of_secret(&[0; 32]), Err(EcdsaError::BadKey));
    }

    /// The validator's test secret's address, as its own tests and 6529
    /// Desktop's feed tool give it, so the three agree on one test key.
    #[test]
    fn the_address_of_a_key_is_ethereums() {
        let key = public_key_of_secret(&SECRET).unwrap();
        let a = address_of_sec1(&key).unwrap();
        assert_eq!(a, address_of_secret(&SECRET).unwrap());
        // keccak-256 of the generator's 64 bytes gives the address of secret 1.
        let mut one = [0u8; 32];
        one[31] = 1;
        assert_eq!(address_of_secret(&one).unwrap().to_string(), "0x7e5f4552091a69125d5dfcb7b8c2659029395bdf");
    }
}
