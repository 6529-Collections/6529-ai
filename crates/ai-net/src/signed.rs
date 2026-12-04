//! Signed objects: a JSON body, the serving key that signed it, and the
//! key's Ed25519 signature.
//!
//! The key signs a 32-byte digest:
//!
//! `H(tag, NETWORK_ID, keccak256(JCS(body)))`
//!
//! where `H` is the tagged hash of the specification's section 3.1
//! (`keccak256(abi.encode(keccak256(tag), ...))`), the tag names the kind
//! of object, such as `6529.AI.ProviderDoc.v1`, and JCS is the body's
//! RFC 8785 canonical JSON. A signature made on one network, or for one
//! kind of object, never checks for another. Signatures are checked under
//! ZIP-215, as `ai-keys` checks join codes.
//!
//! Bodies hold strings, booleans, arrays, objects and integers up to
//! 2^53 - 1, so their canonical form is the same in every JSON library
//! that follows RFC 8785. [`canonical`] refuses anything else.

use ai_keys::abi::Abi;
use ai_keys::hex::{decode_fixed, encode0x};
use ai_keys::serving::{self, ServingKey};
use ai_keys::{keccak256, B32};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::network::NetworkId;

/// The largest integer a signed body holds: 2^53 - 1, the largest that
/// every JSON reader keeps exact.
pub const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

/// A kind of signed object, by its tag.
pub trait SignedKind {
    /// The digest's tag, such as `6529.AI.ProviderDoc.v1`.
    const TAG: &'static str;
}

/// A body with its signer and signature.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Signed<T> {
    pub body: T,
    /// The serving key's 32-byte Ed25519 public key, `0x` hex.
    pub key: String,
    /// The key's signature over the digest, `0x` hex.
    pub sig: String,
}

/// RFC 8785 canonical JSON of `value`: object members sorted by their
/// names' UTF-16 code units, no white space, strings as JSON escapes them.
///
/// # Errors
///
/// A number that is not an integer within 2^53 - 1.
pub fn canonical(value: &Value) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    write_canonical(value, &mut out)?;
    Ok(out)
}

fn write_canonical(value: &Value, out: &mut Vec<u8>) -> Result<(), String> {
    match value {
        Value::Null => out.extend_from_slice(b"null"),
        Value::Bool(b) => out.extend_from_slice(if *b { b"true" } else { b"false" }),
        Value::Number(n) => {
            let ok = n.as_u64().is_some_and(|v| v <= MAX_SAFE_INTEGER)
                || n.as_i64().is_some_and(|v| v.unsigned_abs() <= MAX_SAFE_INTEGER);
            if !ok {
                return Err(format!("{n} is not an integer within 2^53 - 1"));
            }
            out.extend_from_slice(n.to_string().as_bytes());
        }
        Value::String(s) => out.extend_from_slice(&serde_json::to_vec(s).map_err(|e| e.to_string())?),
        Value::Array(items) => {
            out.push(b'[');
            for (i, v) in items.iter().enumerate() {
                if i > 0 {
                    out.push(b',');
                }
                write_canonical(v, out)?;
            }
            out.push(b']');
        }
        Value::Object(map) => {
            let mut members: Vec<(&String, &Value)> = map.iter().collect();
            members.sort_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16()));
            out.push(b'{');
            for (i, (k, v)) in members.into_iter().enumerate() {
                if i > 0 {
                    out.push(b',');
                }
                out.extend_from_slice(&serde_json::to_vec(k).map_err(|e| e.to_string())?);
                out.push(b':');
                write_canonical(v, out)?;
            }
            out.push(b'}');
        }
    }
    Ok(())
}

/// `keccak256` of the canonical JSON of `body`.
///
/// # Errors
///
/// The body doesn't serialize, or holds a number [`canonical`] refuses.
pub fn body_hash<T: Serialize>(body: &T) -> Result<B32, String> {
    let value = serde_json::to_value(body).map_err(|e| e.to_string())?;
    Ok(keccak256(&canonical(&value)?))
}

/// The digest a serving key signs for `body` under `tag` on `net`.
///
/// # Errors
///
/// As [`body_hash`].
pub fn digest<T: Serialize>(tag: &str, net: &NetworkId, body: &T) -> Result<B32, String> {
    Ok(Abi::tagged(tag).bytes32(net.id()).bytes32(&body_hash(body)?).hash())
}

impl<T: Serialize + DeserializeOwned + SignedKind> Signed<T> {
    /// `body`, signed by `key` for `net`.
    ///
    /// # Errors
    ///
    /// As [`body_hash`].
    pub fn sign(body: T, key: &ServingKey, net: &NetworkId) -> Result<Signed<T>, String> {
        let d = digest(T::TAG, net, &body)?;
        Ok(Signed { body, key: encode0x(&key.public()), sig: encode0x(&key.sign(&d)) })
    }

    /// The signer's public key, once the signature checks for `net`.
    ///
    /// # Errors
    ///
    /// A malformed key or signature, or one that doesn't check.
    pub fn verify(&self, net: &NetworkId) -> Result<[u8; 32], String> {
        let key = decode_fixed::<32>(&self.key).map_err(|e| format!("the signing key: {e}"))?;
        let sig = decode_fixed::<64>(&self.sig).map_err(|e| format!("the signature: {e}"))?;
        let d = digest(T::TAG, net, &self.body)?;
        if !serving::verify(&key, &d, &sig) {
            return Err(format!("the signature by {} does not check", short_key(&key)));
        }
        Ok(key)
    }
}

/// The last 8 hex digits of a public key: its key code, as the page shows
/// it.
pub fn short_key(key: &[u8; 32]) -> String {
    ai_keys::grant::key_code(key)
}

/// A 32-byte value as `0x` hex.
pub fn hex32(b: &B32) -> String {
    encode0x(b)
}

/// `0x` and 64 hex digits as 32 bytes.
///
/// # Errors
///
/// Anything else.
pub fn parse32(s: &str) -> Result<B32, String> {
    decode_fixed::<32>(s)
}

/// 32 random bytes from the operating system.
///
/// # Errors
///
/// The operating system has no randomness to give.
pub fn random32() -> Result<B32, String> {
    let mut b = [0u8; 32];
    getrandom::fill(&mut b).map_err(|e| format!("randomness: {e}"))?;
    Ok(b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    struct Note {
        text: String,
        n: u64,
    }
    impl SignedKind for Note {
        const TAG: &'static str = "6529.AI.Note.v1";
    }

    #[test]
    fn canonical_json_sorts_members_and_drops_space() {
        let v = json!({"b": [1, true, null], "a": {"z": "x\u{1f}\"", "\u{e9}": 2, "y": -3}});
        let c = String::from_utf8(canonical(&v).unwrap()).unwrap();
        assert_eq!(c, "{\"a\":{\"y\":-3,\"z\":\"x\\u001f\\\"\",\"\u{e9}\":2},\"b\":[1,true,null]}");
        assert!(canonical(&json!({"f": 1.5})).is_err());
        assert!(canonical(&json!({"big": 1u64 << 53})).is_err());
        assert!(canonical(&json!({"ok": MAX_SAFE_INTEGER})).is_ok());
    }

    #[test]
    fn a_signature_holds_for_its_network_and_body_only() {
        let net = NetworkId::new("a").unwrap();
        let key = ServingKey::from_secret([7; 32]);
        let s = Signed::sign(Note { text: "hi".into(), n: 1 }, &key, &net).unwrap();
        assert_eq!(s.verify(&net).unwrap(), key.public());
        assert!(s.verify(&NetworkId::new("b").unwrap()).is_err(), "another network");
        let mut changed = s.clone();
        changed.body.n = 2;
        assert!(changed.verify(&net).is_err(), "a changed body");
        let mut other = s.clone();
        other.key = encode0x(&ServingKey::from_secret([8; 32]).public());
        assert!(other.verify(&net).is_err(), "another key");
        // Through JSON and back, the signature still checks.
        let text = serde_json::to_string(&s).unwrap();
        let back: Signed<Note> = serde_json::from_str(&text).unwrap();
        assert_eq!(back.verify(&net).unwrap(), key.public());
    }
}
