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

/// RFC 8785 canonical JSON of any JSON value, fractional and large numbers
/// included: each number is the IEEE 754 double that JSON reading gives,
/// written as ECMAScript's `Number.prototype.toString` writes it. Typed
/// receipts commit to requests in this form; signed bodies keep
/// [`canonical`], which refuses such numbers.
pub fn canonical_any(value: &Value) -> Vec<u8> {
    let mut out = Vec::new();
    write_any(value, &mut out);
    out
}

fn write_any(value: &Value, out: &mut Vec<u8>) {
    match value {
        Value::Number(n) => out.extend_from_slice(es_number(n.as_f64().unwrap_or(0.0)).as_bytes()),
        Value::Array(items) => {
            out.push(b'[');
            for (i, v) in items.iter().enumerate() {
                if i > 0 {
                    out.push(b',');
                }
                write_any(v, out);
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
                out.extend_from_slice(&serde_json::to_vec(k).unwrap_or_default());
                out.push(b':');
                write_any(v, out);
            }
            out.push(b'}');
        }
        // Null, booleans and strings are written as `canonical` writes
        // them, which never fails for them.
        other => {
            let _ = write_canonical(other, out);
        }
    }
}

/// A finite double as ECMAScript's `Number.prototype.toString` writes it,
/// which RFC 8785 uses: the shortest digits that read back to it, plain up
/// to 21 integer digits and down to 6 leading zeros, in exponent form
/// otherwise. JSON holds no infinity or NaN; they write as `null`.
pub fn es_number(x: f64) -> String {
    if !x.is_finite() {
        return "null".into();
    }
    if x == 0.0 {
        return "0".into();
    }
    // Rust's `{:e}` gives the shortest digits that read back to `x`.
    let sci = format!("{:e}", x.abs());
    let (mantissa, exp) = sci.split_once('e').unwrap_or((&sci, "0"));
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let k = digits.len() as i32;
    let n = exp.parse::<i32>().unwrap_or(0) + 1;
    let body = if k <= n && n <= 21 {
        format!("{digits}{}", "0".repeat((n - k) as usize))
    } else if 0 < n && n <= 21 {
        format!("{}.{}", &digits[..n as usize], &digits[n as usize..])
    } else if -6 < n && n <= 0 {
        format!("0.{}{digits}", "0".repeat((-n) as usize))
    } else {
        let e = n - 1;
        let sign = if e >= 0 { '+' } else { '-' };
        match digits.len() {
            1 => format!("{digits}e{sign}{}", e.abs()),
            _ => format!("{}.{}e{sign}{}", &digits[..1], &digits[1..], e.abs()),
        }
    };
    if x < 0.0 {
        format!("-{body}")
    } else {
        body
    }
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

    /// RFC 8785's number examples, from its rules for numbers and appendix B,
    /// and ECMAScript's switches between plain and exponent form.
    #[test]
    // RFC 8785's own example has more digits than a double holds: reading
    // it rounds, which is what it tests.
    #[allow(clippy::excessive_precision)]
    fn numbers_are_written_as_rfc_8785_writes_them() {
        for (x, want) in [
            (0.0, "0"),
            (-0.0, "0"),
            (1.0, "1"),
            (-1.5, "-1.5"),
            (333333333.33333329, "333333333.3333333"),
            (1e30, "1e+30"),
            (4.50, "4.5"),
            (2e-3, "0.002"),
            (0.000000000000000000000000001, "1e-27"),
            (1e21, "1e+21"),
            (1e20, "100000000000000000000"),
            (0.000001, "0.000001"),
            (1e-7, "1e-7"),
            (123.456, "123.456"),
            (5e-324, "5e-324"),
            (1.7976931348623157e308, "1.7976931348623157e+308"),
            (9007199254740993.0, "9007199254740992"),
            (0.7, "0.7"),
            (295147905179352830000.0, "295147905179352830000"),
        ] {
            assert_eq!(es_number(x), want, "{x:e}");
        }
        let v = json!({"b": 0.9, "a": [1, 2.5e-7, true, null, "x"], "\u{10000}": 1, "\u{e000}": 2});
        let text = String::from_utf8(canonical_any(&v)).unwrap();
        assert_eq!(text, "{\"a\":[1,2.5e-7,true,null,\"x\"],\"b\":0.9,\"\u{10000}\":1,\"\u{e000}\":2}");
        let ints = json!({"k": [1, -2, 9007199254740991u64], "s": "\n"});
        assert_eq!(canonical_any(&ints), canonical(&ints).unwrap(), "the same as canonical where it takes the value");
    }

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
