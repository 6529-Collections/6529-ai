//! Onion addresses in multiaddrs: `/onion3/<56 base32 chars>:<port>`.
//!
//! A v3 onion address is 35 bytes (public key, checksum, version 3), written
//! as 56 lowercase RFC 4648 base32 characters plus `.onion`. The multiaddr
//! holds the 35 bytes; Arti wants the text form.

use libp2p::multiaddr::{Onion3Addr, Protocol};
use libp2p::Multiaddr;

const ALPHABET: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";

/// Base32 (RFC 4648, lowercase, no padding) of a 35-byte onion address.
pub fn base32_encode(bytes: &[u8; 35]) -> String {
    let mut out = String::with_capacity(56);
    let mut acc: u32 = 0;
    let mut bits = 0;
    for &b in bytes {
        acc = (acc << 8) | u32::from(b);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(ALPHABET[((acc >> bits) & 31) as usize] as char);
        }
    }
    // 35 bytes are 280 bits, an exact multiple of 5.
    debug_assert_eq!(bits, 0);
    out
}

/// Decode 56 base32 characters (either case) into 35 bytes.
pub fn base32_decode(s: &str) -> Option<[u8; 35]> {
    if s.len() != 56 {
        return None;
    }
    let mut out = [0u8; 35];
    let mut acc: u32 = 0;
    let mut bits = 0;
    let mut i = 0;
    for c in s.bytes() {
        let v = ALPHABET.iter().position(|&a| a == c.to_ascii_lowercase())? as u32;
        acc = (acc << 5) | v;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out[i] = (acc >> bits) as u8;
            i += 1;
        }
    }
    Some(out)
}

/// `<56 chars>.onion` for an onion multiaddr component.
pub fn onion3_host(addr: &Onion3Addr<'_>) -> String {
    format!("{}.onion", base32_encode(addr.hash()))
}

/// `/onion3/<addr>:<port>` from Arti's text form `<56 chars>.onion`. Only
/// version-3 addresses are accepted; Arti checks the checksum when it
/// connects.
pub fn onion3_multiaddr(host: &str, port: u16) -> Option<Multiaddr> {
    let lower = host.to_ascii_lowercase();
    let b32 = lower.strip_suffix(".onion")?;
    let bytes = base32_decode(b32)?;
    if bytes[34] != 3 || port == 0 {
        return None;
    }
    Some(Multiaddr::empty().with(Protocol::Onion3(Onion3Addr::from((bytes, port)))))
}

/// Whether `addr` starts with an onion component.
pub fn is_onion(addr: &Multiaddr) -> bool {
    matches!(addr.iter().next(), Some(Protocol::Onion3(_)) | Some(Protocol::Onion(..)))
}

#[cfg(test)]
mod tests {
    use super::*;

    // The Tor Project's own onion service (published on torproject.org).
    const TPO: &str = "2gzyxa5ihm7nsggfxnu52rck2vv4rvmdlkiu3zzui5du4xyclen53wid.onion";

    #[test]
    fn round_trip() {
        let ma = onion3_multiaddr(TPO, 443).unwrap();
        let Some(Protocol::Onion3(o)) = ma.iter().next() else { panic!("not onion3") };
        assert_eq!(o.port(), 443);
        assert_eq!(onion3_host(&o), TPO);
        assert_eq!(o.hash()[34], 3);
        // The multiaddr text form libp2p prints uses the same base32.
        assert_eq!(ma.to_string(), format!("/onion3/{}:443", TPO.trim_end_matches(".onion")));
        assert!(is_onion(&ma));
        assert!(!is_onion(&"/ip4/127.0.0.1/tcp/1".parse().unwrap()));
    }

    #[test]
    fn upper_case_accepted() {
        assert_eq!(onion3_multiaddr(&TPO.to_ascii_uppercase(), 1), onion3_multiaddr(TPO, 1));
    }

    #[test]
    fn rejects_malformed() {
        assert!(onion3_multiaddr("example.com", 80).is_none());
        assert!(onion3_multiaddr("2gzyxa5ihm7nsggfxnu52rck2vv4rvmdlkiu3zzui5du4xyclen53wi.onion", 80).is_none());
        assert!(onion3_multiaddr("1gzyxa5ihm7nsggfxnu52rck2vv4rvmdlkiu3zzui5du4xyclen53wid.onion", 80).is_none());
        assert!(onion3_multiaddr(TPO, 0).is_none());
        // Version byte other than 3.
        let mut b = base32_decode(TPO.trim_end_matches(".onion")).unwrap();
        b[34] = 2;
        assert!(onion3_multiaddr(&format!("{}.onion", base32_encode(&b)), 80).is_none());
    }

    #[test]
    fn base32_known_answer() {
        // RFC 4648 section 10 vectors, extended to whole 35-byte blocks:
        // 35 bytes of 0x00 and 0xff.
        assert_eq!(base32_encode(&[0u8; 35]), "a".repeat(56));
        assert_eq!(base32_encode(&[0xffu8; 35]), "7".repeat(56));
        let mut b = [0u8; 35];
        b[..5].copy_from_slice(b"fooba");
        assert!(base32_encode(&b).starts_with("mzxw6ytb"));
        assert_eq!(base32_decode(&base32_encode(&b)), Some(b));
    }
}
