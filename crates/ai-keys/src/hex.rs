//! Lowercase hex, with and without the `0x` prefix.
//!
//! Copied from the 6529 validator (Apache-2.0) and changed for 6529 AI.
//! `crates/ai-keys/copied.tsv` names the source file and commit, and what
//! changed.

/// Lowercase hex without a prefix.
pub fn encode(bytes: &[u8]) -> String {
    crate::address::hex(bytes)
}

/// `0x` and lowercase hex.
pub fn encode0x(bytes: &[u8]) -> String {
    format!("0x{}", encode(bytes))
}

/// Parse hex of even length, with or without `0x`. Either case is accepted.
pub fn decode(s: &str) -> Result<Vec<u8>, String> {
    let body = s.strip_prefix("0x").unwrap_or(s);
    if !body.len().is_multiple_of(2) {
        return Err("odd number of hex digits".into());
    }
    let digit = |c: u8| -> Result<u8, String> {
        match c {
            b'0'..=b'9' => Ok(c - b'0'),
            b'a'..=b'f' => Ok(c - b'a' + 10),
            b'A'..=b'F' => Ok(c - b'A' + 10),
            _ => Err("not a hex digit".into()),
        }
    };
    body.as_bytes().chunks(2).map(|p| Ok(digit(p[0])? << 4 | digit(p[1])?)).collect()
}

/// Parse hex of exactly `N` bytes.
pub fn decode_fixed<const N: usize>(s: &str) -> Result<[u8; N], String> {
    let v = decode(s)?;
    <[u8; N]>::try_from(v.as_slice()).map_err(|_| format!("expected {} bytes, got {}", N, v.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let b = [0u8, 1, 0xab, 0xff];
        assert_eq!(encode0x(&b), "0x0001abff");
        assert_eq!(decode("0x0001ABff").unwrap(), b);
        assert_eq!(decode("0001abff").unwrap(), b);
        assert!(decode("0x0").is_err());
        assert!(decode("0xzz").is_err());
        assert_eq!(decode_fixed::<4>("0x0001abff").unwrap(), b);
        assert!(decode_fixed::<3>("0x0001abff").is_err());
    }
}
