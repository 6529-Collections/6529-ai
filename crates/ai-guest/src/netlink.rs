//! The route netlink messages the init and the agent send: one that brings
//! a device up, one that gives it an address, and one that adds the
//! default route. In a VM without a network device the init brings the
//! loopback device up and gives it the proxy's address; a VM of Apple's
//! Virtualization framework has no device for the kernel's `ip=` setting
//! to name. A Firecracker guest restored from a template booted with no
//! `ip=` setting, so the agent gives `eth0` its session's address and
//! route when it adopts the guest. The messages are built here as bytes,
//! and `linux` sends them, so the bytes are tested on any OS.

use std::net::Ipv4Addr;

const RTM_NEWLINK: u16 = 16;
const RTM_NEWADDR: u16 = 20;
const RTM_NEWROUTE: u16 = 24;
pub const NLMSG_ERROR: u16 = 2;
const NLM_F_REQUEST: u16 = 0x1;
const NLM_F_ACK: u16 = 0x4;
const NLM_F_REPLACE: u16 = 0x100;
const NLM_F_CREATE: u16 = 0x400;
const AF_INET: u8 = 2;
const IFF_UP: u32 = 0x1;
const IFA_ADDRESS: u16 = 1;
const IFA_LOCAL: u16 = 2;
const RT_SCOPE_HOST: u8 = 254;
const RT_SCOPE_UNIVERSE: u8 = 0;
const RT_TABLE_MAIN: u8 = 254;
const RTPROT_BOOT: u8 = 3;
const RTN_UNICAST: u8 = 1;
const RTA_GATEWAY: u16 = 5;

fn header(len: usize, kind: u16, flags: u16, seq: u32) -> Vec<u8> {
    let mut m = Vec::with_capacity(len);
    m.extend_from_slice(&(len as u32).to_ne_bytes());
    m.extend_from_slice(&kind.to_ne_bytes());
    m.extend_from_slice(&flags.to_ne_bytes());
    m.extend_from_slice(&seq.to_ne_bytes());
    m.extend_from_slice(&0u32.to_ne_bytes());
    m
}

/// `ip link set dev <index> up`.
pub fn link_up(index: u32, seq: u32) -> Vec<u8> {
    let mut m = header(32, RTM_NEWLINK, NLM_F_REQUEST | NLM_F_ACK, seq);
    // struct ifinfomsg: family, padding, type, index, flags, change.
    m.extend_from_slice(&[0, 0, 0, 0]);
    m.extend_from_slice(&(index as i32).to_ne_bytes());
    m.extend_from_slice(&IFF_UP.to_ne_bytes());
    m.extend_from_slice(&IFF_UP.to_ne_bytes());
    m
}

/// `ip addr replace <addr>/32 dev <index> scope host`.
pub fn add_address(index: u32, addr: Ipv4Addr, seq: u32) -> Vec<u8> {
    address(index, addr, 32, RT_SCOPE_HOST, seq)
}

/// `ip addr replace <addr>/<prefix> dev <index>`, as the kernel's `ip=`
/// setting gives a Firecracker guest's `eth0`.
pub fn add_link_address(index: u32, addr: Ipv4Addr, prefix: u8, seq: u32) -> Vec<u8> {
    address(index, addr, prefix.min(32), RT_SCOPE_UNIVERSE, seq)
}

fn address(index: u32, addr: Ipv4Addr, prefix: u8, scope: u8, seq: u32) -> Vec<u8> {
    let mut m = header(40, RTM_NEWADDR, NLM_F_REQUEST | NLM_F_ACK | NLM_F_CREATE | NLM_F_REPLACE, seq);
    // struct ifaddrmsg: family, prefix length, flags, scope, index.
    m.extend_from_slice(&[AF_INET, prefix, 0, scope]);
    m.extend_from_slice(&index.to_ne_bytes());
    for kind in [IFA_LOCAL, IFA_ADDRESS] {
        // struct rtattr: length, type, then the address.
        m.extend_from_slice(&8u16.to_ne_bytes());
        m.extend_from_slice(&kind.to_ne_bytes());
        m.extend_from_slice(&addr.octets());
    }
    m
}

/// `ip route replace default via <gateway>`.
pub fn add_default_route(gateway: Ipv4Addr, seq: u32) -> Vec<u8> {
    let mut m = header(36, RTM_NEWROUTE, NLM_F_REQUEST | NLM_F_ACK | NLM_F_CREATE | NLM_F_REPLACE, seq);
    // struct rtmsg: family, destination and source lengths, TOS, table,
    // protocol, scope, type, then 32 bits of flags.
    m.extend_from_slice(&[AF_INET, 0, 0, 0, RT_TABLE_MAIN, RTPROT_BOOT, RT_SCOPE_UNIVERSE, RTN_UNICAST]);
    m.extend_from_slice(&0u32.to_ne_bytes());
    m.extend_from_slice(&8u16.to_ne_bytes());
    m.extend_from_slice(&RTA_GATEWAY.to_ne_bytes());
    m.extend_from_slice(&gateway.octets());
    m
}

/// The kernel's answer to one request with `NLM_F_ACK`: `Ok` for an
/// acknowledgment, the error number it sent otherwise.
pub fn ack(reply: &[u8], seq: u32) -> Result<(), String> {
    let field = |at: usize, n: usize| reply.get(at..at + n).ok_or_else(|| format!("a {}-byte answer", reply.len()));
    let kind = u16::from_ne_bytes(field(4, 2)?.try_into().unwrap_or_default());
    let got_seq = u32::from_ne_bytes(field(8, 4)?.try_into().unwrap_or_default());
    if kind != NLMSG_ERROR {
        return Err(format!("an answer of type {kind}, not an acknowledgment"));
    }
    if got_seq != seq {
        return Err(format!("the answer to request {got_seq}, not {seq}"));
    }
    match i32::from_ne_bytes(field(16, 4)?.try_into().unwrap_or_default()) {
        0 => Ok(()),
        e => Err(format!("error {}", -e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u32_at(m: &[u8], at: usize) -> u32 {
        u32::from_ne_bytes(m[at..at + 4].try_into().unwrap())
    }

    #[test]
    fn link_up_is_an_ifinfomsg_that_sets_iff_up() {
        let m = link_up(1, 7);
        assert_eq!(m.len(), 32);
        assert_eq!(u32_at(&m, 0), 32, "nlmsg_len");
        assert_eq!(u16::from_ne_bytes([m[4], m[5]]), RTM_NEWLINK);
        assert_eq!(u16::from_ne_bytes([m[6], m[7]]), NLM_F_REQUEST | NLM_F_ACK);
        assert_eq!(u32_at(&m, 8), 7, "sequence");
        assert_eq!(u32_at(&m, 20), 1, "the device's index");
        assert_eq!((u32_at(&m, 24), u32_at(&m, 28)), (IFF_UP, IFF_UP), "flags and the mask of those changed");
    }

    #[test]
    fn add_address_carries_the_address_twice() {
        let m = add_address(1, Ipv4Addr::new(10, 65, 255, 254), 8);
        assert_eq!(m.len(), 40);
        assert_eq!(u32_at(&m, 0), 40);
        assert_eq!(u16::from_ne_bytes([m[4], m[5]]), RTM_NEWADDR);
        assert_eq!(&m[16..20], &[AF_INET, 32, 0, RT_SCOPE_HOST]);
        assert_eq!(u32_at(&m, 20), 1);
        assert_eq!(u16::from_ne_bytes([m[26], m[27]]), IFA_LOCAL);
        assert_eq!(&m[28..32], &[10, 65, 255, 254]);
        assert_eq!(u16::from_ne_bytes([m[34], m[35]]), IFA_ADDRESS);
        assert_eq!(&m[36..40], &[10, 65, 255, 254]);
    }

    #[test]
    fn a_links_address_has_its_prefix_and_universe_scope() {
        let m = add_link_address(2, Ipv4Addr::new(10, 65, 0, 14), 30, 9);
        assert_eq!(m.len(), 40);
        assert_eq!(&m[16..20], &[AF_INET, 30, 0, RT_SCOPE_UNIVERSE]);
        assert_eq!(u32_at(&m, 20), 2);
        assert_eq!(&m[28..32], &[10, 65, 0, 14]);
        assert_eq!(&m[36..40], &[10, 65, 0, 14]);
        assert_eq!(add_link_address(2, Ipv4Addr::LOCALHOST, 40, 1)[17], 32, "a prefix past 32 is cut to 32");
    }

    #[test]
    fn the_default_route_names_its_gateway() {
        let m = add_default_route(Ipv4Addr::new(10, 65, 0, 13), 10);
        assert_eq!(m.len(), 36);
        assert_eq!(u32_at(&m, 0), 36);
        assert_eq!(u16::from_ne_bytes([m[4], m[5]]), RTM_NEWROUTE);
        assert_eq!(u32_at(&m, 8), 10);
        assert_eq!(&m[16..24], &[AF_INET, 0, 0, 0, RT_TABLE_MAIN, RTPROT_BOOT, RT_SCOPE_UNIVERSE, RTN_UNICAST]);
        assert_eq!(u32_at(&m, 24), 0, "flags");
        assert_eq!(u16::from_ne_bytes([m[28], m[29]]), 8);
        assert_eq!(u16::from_ne_bytes([m[30], m[31]]), RTA_GATEWAY);
        assert_eq!(&m[32..36], &[10, 65, 0, 13]);
    }

    #[test]
    fn acknowledgments_and_errors() {
        let reply = |seq: u32, error: i32| {
            let mut r = header(36, NLMSG_ERROR, 0, seq);
            r.extend_from_slice(&error.to_ne_bytes());
            r.extend_from_slice(&[0; 16]);
            r
        };
        assert_eq!(ack(&reply(3, 0), 3), Ok(()));
        assert_eq!(ack(&reply(3, -17), 3), Err("error 17".into()));
        assert!(ack(&reply(4, 0), 3).unwrap_err().contains("request 4"));
        assert!(ack(&[0; 8], 3).is_err());
        let mut other = reply(3, 0);
        other[4..6].copy_from_slice(&RTM_NEWLINK.to_ne_bytes());
        assert!(ack(&other, 3).unwrap_err().contains("type 16"));
    }
}
