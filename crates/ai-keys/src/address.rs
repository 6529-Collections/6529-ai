//! Ethereum addresses, and lowercase hex.
//!
//! Copied from the 6529 validator (Apache-2.0) and changed for 6529 AI.
//! `crates/ai-keys/copied.tsv` names the source file and commit, and what
//! changed.

use std::fmt;

/// A 20-byte Ethereum address. Ordering is byte order, which equals
/// lowercase-hex order.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Address(pub [u8; 20]);

impl Address {
    /// Parse `0x` and 40 hex digits (either case; compared as bytes).
    pub fn parse(s: &str) -> Result<Self, String> {
        let b = parse_hex(s)?;
        if b.len() != 20 {
            return Err(format!("address {:?} is not 20 bytes", s));
        }
        let mut a = [0u8; 20];
        a.copy_from_slice(&b);
        Ok(Address(a))
    }
}

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "0x{}", hex(&self.0))
    }
}

impl fmt::Debug for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

/// Lowercase hex without prefix.
pub fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push(DIGITS[(b >> 4) as usize] as char);
        s.push(DIGITS[(b & 15) as usize] as char);
    }
    s
}

/// Parse `0x`-prefixed hex bytes of even length.
pub fn parse_hex(s: &str) -> Result<Vec<u8>, String> {
    let body = s.strip_prefix("0x").ok_or_else(|| format!("{:?} lacks the 0x prefix", s))?;
    if !body.len().is_multiple_of(2) {
        return Err(format!("{:?} has an odd number of hex digits", s));
    }
    // `from_str_radix` would take a sign such as "+f" as a digit pair
    if !body.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(format!("{:?} is not hex", s));
    }
    (0..body.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&body[i..i + 2], 16).map_err(|_| format!("{:?} is not hex", s)))
        .collect()
}

/// Parse a 32-byte word.
pub fn parse_word(s: &str) -> Result<[u8; 32], String> {
    let b = parse_hex(s)?;
    if b.len() != 32 {
        return Err(format!("{:?} is not 32 bytes", s));
    }
    let mut w = [0u8; 32];
    w.copy_from_slice(&b);
    Ok(w)
}
