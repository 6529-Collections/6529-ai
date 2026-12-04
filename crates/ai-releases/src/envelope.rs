//! The list and its signature in one file, the 6529 validator's envelope
//! (`docs/updates.md`, section 4.3):
//!
//! ```text
//! "6529RLS1" (8 bytes) || len(releases.json) (u32, big-endian)
//!   || releases.json || releases.json.sig
//! ```
//!
//! Both files are kept byte for byte, so the service and the updater keep
//! exactly the two files 6529.io serves, and check the same signature. One
//! file, replaced in one step, keeps the pair together.

use crate::{Error, MAX_FEED_BYTES, MAX_SIG_BYTES};

/// The first eight bytes.
pub const MAGIC: &[u8; 8] = b"6529RLS1";

/// The largest envelope: the magic, the length, the largest list and
/// signature.
pub const MAX_ENVELOPE_BYTES: usize = MAGIC.len() + 4 + MAX_FEED_BYTES + MAX_SIG_BYTES;

/// The envelope of `json` and `sig`.
pub fn encode(json: &[u8], sig: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(MAGIC.len() + 4 + json.len() + sig.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&u32::try_from(json.len()).unwrap_or(u32::MAX).to_be_bytes());
    out.extend_from_slice(json);
    out.extend_from_slice(sig);
    out
}

/// `(releases.json, releases.json.sig)` of an envelope, unchecked.
///
/// # Errors
///
/// Too large, or not an envelope.
pub fn decode(envelope: &[u8]) -> Result<(&[u8], &[u8]), Error> {
    if envelope.len() > MAX_ENVELOPE_BYTES {
        return Err(Error::TooLarge("the envelope"));
    }
    let rest = envelope.strip_prefix(MAGIC.as_slice()).ok_or_else(|| Error::Malformed("not a release list".into()))?;
    let (len, rest) = rest.split_at_checked(4).ok_or_else(|| Error::Malformed("cut short".into()))?;
    let len = u32::from_be_bytes([len[0], len[1], len[2], len[3]]) as usize;
    if len > MAX_FEED_BYTES {
        return Err(Error::TooLarge("releases.json"));
    }
    let (json, sig) = rest.split_at_checked(len).ok_or_else(|| Error::Malformed("cut short".into()))?;
    if sig.is_empty() || sig.len() > MAX_SIG_BYTES {
        return Err(Error::Malformed("no signature".into()));
    }
    Ok((json, sig))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_envelope_carries_both_files_byte_for_byte() {
        let env = encode(b"{\"format\":1}\n", b"{\"sig\":1}\n");
        assert_eq!(&env[..8], b"6529RLS1");
        assert_eq!(decode(&env).unwrap(), (b"{\"format\":1}\n".as_slice(), b"{\"sig\":1}\n".as_slice()));
    }

    #[test]
    fn anything_else_is_refused() {
        let env = encode(b"{}", b"s");
        assert!(decode(&env[..10]).is_err(), "cut in the length");
        assert!(decode(&env[..13]).is_err(), "cut in the list");
        assert!(decode(&encode(b"{}", b"")).is_err(), "no signature");
        assert!(decode(b"6529RLS2\0\0\0\x02{}s").is_err(), "another magic");
        let mut huge = MAGIC.to_vec();
        huge.extend_from_slice(&u32::MAX.to_be_bytes());
        assert!(matches!(decode(&huge), Err(Error::TooLarge(_))));
        assert!(matches!(decode(&vec![0; MAX_ENVELOPE_BYTES + 1]), Err(Error::TooLarge(_))));
    }
}
