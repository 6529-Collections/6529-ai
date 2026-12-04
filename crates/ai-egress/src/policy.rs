//! What a client may reach, and what the provider never lets anyone reach.
//!
//! The provider's policy is checked first and always wins: a client's
//! allowlist can narrow what it reaches, never widen it past the provider.

use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use serde::{Deserialize, Serialize};

/// A host pattern in an allowlist or a denylist.
///
/// - `example.com` matches that host only.
/// - `*.example.com` matches any name under it, not `example.com` itself,
///   so a list says outright when it means both.
/// - `*` matches every host.
///
/// IP literals are written bare, `10.0.0.1` or `::1`, and match exactly.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(type = "string"))]
#[serde(try_from = "String", into = "String")]
pub struct HostPattern {
    kind: PatternKind,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum PatternKind {
    Any,
    Exact(String),
    /// Holds the parent with a leading dot, ".example.com", so matching is
    /// one `ends_with` and "badexample.com" can't match.
    Under(String),
}

impl HostPattern {
    pub fn parse(pattern: &str) -> Result<HostPattern, PolicyError> {
        if pattern.trim() == "*" {
            return Ok(HostPattern { kind: PatternKind::Any });
        }
        let p = normalize_host(pattern);
        if let Some(parent) = p.strip_prefix("*.") {
            if parent.is_empty() || parent.contains('*') {
                return Err(PolicyError::BadPattern(pattern.to_string()));
            }
            return Ok(HostPattern { kind: PatternKind::Under(format!(".{parent}")) });
        }
        if p.is_empty() || p.contains('*') || p.contains('/') {
            return Err(PolicyError::BadPattern(pattern.to_string()));
        }
        Ok(HostPattern { kind: PatternKind::Exact(p) })
    }

    /// `host` must already be normalized with [`normalize_host`].
    pub fn matches(&self, host: &str) -> bool {
        match &self.kind {
            PatternKind::Any => true,
            PatternKind::Exact(h) => h == host,
            PatternKind::Under(suffix) => host.len() > suffix.len() && host.ends_with(suffix.as_str()),
        }
    }

    /// What a certificate authority's name constraints need to permit the
    /// hosts this pattern matches.
    pub(crate) fn scope(&self) -> Scope {
        match &self.kind {
            PatternKind::Any => Scope::Everything,
            PatternKind::Exact(h) => match h.parse::<IpAddr>() {
                Ok(ip) => Scope::Ip(ip),
                Err(_) => Scope::Dns(h.clone()),
            },
            PatternKind::Under(suffix) => Scope::Dns(suffix.trim_start_matches('.').to_string()),
        }
    }
}

/// The names a pattern covers, as name constraints say them. A DNS
/// constraint covers the name and every name under it, so `*.example.com`
/// becomes `example.com`, which also covers `example.com` itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Scope {
    Everything,
    Dns(String),
    Ip(IpAddr),
}

impl fmt::Display for HostPattern {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.kind {
            PatternKind::Any => f.write_str("*"),
            PatternKind::Exact(h) => f.write_str(h),
            PatternKind::Under(s) => write!(f, "*{s}"),
        }
    }
}

impl TryFrom<String> for HostPattern {
    type Error = PolicyError;
    fn try_from(s: String) -> Result<Self, Self::Error> {
        HostPattern::parse(&s)
    }
}

impl From<HostPattern> for String {
    fn from(p: HostPattern) -> String {
        p.to_string()
    }
}

/// Lowercase, without a trailing dot or IPv6 brackets, so `Example.COM.`,
/// `example.com` and `[::1]`/`::1` each compare as one host.
pub fn normalize_host(host: &str) -> String {
    let h = host.trim();
    let h = h.strip_prefix('[').and_then(|x| x.strip_suffix(']')).unwrap_or(h);
    let h = h.strip_suffix('.').unwrap_or(h);
    h.to_ascii_lowercase()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PolicyError {
    BadPattern(String),
}

impl fmt::Display for PolicyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PolicyError::BadPattern(p) => write!(f, "bad host pattern {p:?}"),
        }
    }
}

impl std::error::Error for PolicyError {}

/// The requester's policy for one session or service.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ClientPolicy {
    /// `None` lets through any host the denylist and the provider allow.
    /// `Some(list)` lets through only hosts on the list.
    #[serde(default)]
    pub allow: Option<Vec<HostPattern>>,
    #[serde(default)]
    pub deny: Vec<HostPattern>,
    #[serde(default)]
    pub requests_per_minute: Option<u32>,
    /// Bytes both ways, summed over a UTC day.
    #[serde(default)]
    pub bytes_per_day: Option<u64>,
    /// Keep the bodies of the requests the proxy reads, plain HTTP and
    /// HTTPS under `record_tls`, in the content-addressed folder as well as
    /// their hashes, so an audit can replay them.
    #[serde(default)]
    pub record_bodies: bool,
    /// End the client's TLS at the proxy, so each HTTPS request is checked,
    /// sent through a credential route and recorded as a plain HTTP one
    /// is. The proxy makes a certificate authority for the client, which
    /// the client has to trust. Read when the client registers; the
    /// provider's policy can forbid it.
    #[serde(default)]
    pub record_tls: bool,
    /// With `record_tls`, hosts whose HTTPS goes through a plain tunnel,
    /// recorded as metadata only: sites that pin their certificate or ask
    /// for a client certificate.
    #[serde(default)]
    pub tls_passthrough: Vec<HostPattern>,
    /// With `record_tls`, what the proxy does with a `CONNECT` it can't
    /// read: to a site that asks for a client certificate, or from a
    /// client that offers no HTTP/1.1 in its TLS. With `tunnel` it also
    /// tunnels a host whose certificate from the proxy the client refused
    /// before, as a client that pins the site's does; with `refuse` it goes
    /// on reading that host, and records each refusal.
    #[serde(default)]
    pub tls_unrecordable: TlsFallback,
    /// The peer ID of another provider whose internet access proxy the
    /// session's connections leave through, over the network's egress
    /// tunnel, so its address is the one sites see. This proxy still checks
    /// and records each request first. None leaves from this machine. Only
    /// a VM host's own sessions use it; the proxy that receives the tunnel
    /// ignores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub egress_provider: Option<String>,
}

/// What the proxy does with HTTPS it can't read under `record_tls`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "lowercase")]
pub enum TlsFallback {
    /// Refuse it, so nothing leaves unread.
    #[default]
    Refuse,
    /// Tunnel it as when `record_tls` is off: host, port, time and bytes
    /// only.
    Tunnel,
}

impl ClientPolicy {
    pub fn check_host(&self, host: &str) -> Result<(), Refusal> {
        if self.deny.iter().any(|p| p.matches(host)) {
            return Err(Refusal::ClientDenied);
        }
        match &self.allow {
            Some(list) if !list.iter().any(|p| p.matches(host)) => Err(Refusal::NotAllowed),
            _ => Ok(()),
        }
    }
}

/// The provider's own rules. They apply to every client, on top of the
/// client's policy.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderPolicy {
    #[serde(default)]
    pub deny_hosts: Vec<HostPattern>,
    /// SMTP's port 25 by default: an open relay for agents would be a spam
    /// cannon with the provider's address on it.
    #[serde(default = "default_deny_ports")]
    pub deny_ports: Vec<u16>,
    /// `None` allows any port not denied.
    #[serde(default)]
    pub allow_ports: Option<Vec<u16>>,
    /// Refuse loopback, private, link-local, shared and other non-public
    /// addresses after DNS resolution. Without this a session could reach
    /// the provider's own services or the cloud's metadata endpoint at
    /// 169.254.169.254 through the proxy.
    #[serde(default = "yes")]
    pub refuse_non_public: bool,
    /// Bodies longer than this are hashed but not kept.
    #[serde(default = "default_max_kept_body")]
    pub max_kept_body_bytes: u64,
    /// The most bytes one session's records file holds. Once it does, the
    /// proxy refuses the session's requests, with HTTP 507, and records no
    /// more of them.
    #[serde(default = "default_max_session_records")]
    pub max_session_records_bytes: u64,
    /// The most bytes of one session's bodies the proxy keeps. A body that
    /// would pass it stops being kept, its hash still recorded, and from
    /// then on the proxy refuses the session's requests whose bodies it
    /// would keep, with HTTP 507. Bodies kept before stay.
    #[serde(default = "default_max_session_kept")]
    pub max_session_kept_bytes: u64,
    /// Let a client's policy turn `record_tls` on. With `false` the proxy
    /// refuses to register such a client, so it never holds a certificate
    /// authority or reads anyone's HTTPS.
    #[serde(default = "yes")]
    pub allow_tls_recording: bool,
}

fn default_deny_ports() -> Vec<u16> {
    vec![25]
}

fn yes() -> bool {
    true
}

fn default_max_kept_body() -> u64 {
    64 * 1024 * 1024
}

/// 256 MiB: at the half kilobyte a plain request's record takes, about half
/// a million requests.
pub const DEFAULT_MAX_SESSION_RECORDS: u64 = 256 * 1024 * 1024;

/// 1 GiB: sixteen bodies of the 64 MiB the proxy keeps of one at most.
pub const DEFAULT_MAX_SESSION_KEPT: u64 = 1024 * 1024 * 1024;

fn default_max_session_records() -> u64 {
    DEFAULT_MAX_SESSION_RECORDS
}

fn default_max_session_kept() -> u64 {
    DEFAULT_MAX_SESSION_KEPT
}

impl Default for ProviderPolicy {
    fn default() -> Self {
        ProviderPolicy {
            deny_hosts: Vec::new(),
            deny_ports: default_deny_ports(),
            allow_ports: None,
            refuse_non_public: true,
            max_kept_body_bytes: default_max_kept_body(),
            max_session_records_bytes: DEFAULT_MAX_SESSION_RECORDS,
            max_session_kept_bytes: DEFAULT_MAX_SESSION_KEPT,
            allow_tls_recording: true,
        }
    }
}

impl ProviderPolicy {
    pub fn check_target(&self, host: &str, port: u16) -> Result<(), Refusal> {
        if self.deny_ports.contains(&port) {
            return Err(Refusal::ProviderPort);
        }
        if let Some(allowed) = &self.allow_ports {
            if !allowed.contains(&port) {
                return Err(Refusal::ProviderPort);
            }
        }
        if self.deny_hosts.iter().any(|p| p.matches(host)) {
            return Err(Refusal::ProviderHost);
        }
        Ok(())
    }

    /// Checked on every resolved address, not the name, so a name that
    /// resolves to 127.0.0.1 is refused like the literal. An address that
    /// `deny_hosts` names is refused here too: a name that resolves to it,
    /// or another way of writing it such as `3405803781`, matches no
    /// pattern by its text.
    pub fn check_addr(&self, ip: IpAddr) -> Result<(), Refusal> {
        if self.refuse_non_public && !is_public(ip) {
            return Err(Refusal::ProviderAddress);
        }
        let ip = crate::clients::canonical(ip);
        if self.deny_hosts.iter().any(|p| p.scope() == Scope::Ip(ip)) {
            return Err(Refusal::ProviderHost);
        }
        Ok(())
    }
}

/// Why the proxy refused or cut a request. The text goes into the record
/// and to the client.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    ProviderHost,
    ProviderPort,
    ProviderAddress,
    ClientDenied,
    NotAllowed,
    RateLimited,
    ByteCap,
    BadRequest,
    RecordsUnavailable,
    /// A credential route the session wasn't given, or that doesn't exist.
    /// One answer for both, so a session can't probe for route names.
    RouteNotGiven,
    /// A path through a credential route that would leave its base URL.
    RoutePath,
    /// HTTPS the proxy can't read under `record_tls`, when the client's
    /// policy says to refuse it. The record's `tls_reason` says why.
    TlsUnrecordable,
    /// A request inside a TLS-recording tunnel whose `Host` names another
    /// host or port than the tunnel's, which would get past the policy
    /// checked for the tunnel.
    OtherHost,
    /// The session's records file has reached the provider's
    /// `max_session_records_bytes`. Not recorded, since that is the limit.
    RecordsFull,
    /// The session's kept bodies have reached the provider's
    /// `max_session_kept_bytes`, and its policy keeps bodies.
    KeptFull,
    /// The session's access to the proxy ended while it still held a
    /// connection or a request was under way.
    AccessEnded,
}

impl Refusal {
    pub fn status(self) -> u16 {
        match self {
            Refusal::ProviderHost
            | Refusal::ProviderPort
            | Refusal::ProviderAddress
            | Refusal::ClientDenied
            | Refusal::NotAllowed
            | Refusal::RouteNotGiven
            | Refusal::TlsUnrecordable
            | Refusal::AccessEnded => 403,
            Refusal::RateLimited | Refusal::ByteCap => 429,
            Refusal::BadRequest | Refusal::RoutePath => 400,
            Refusal::OtherHost => 421,
            Refusal::RecordsUnavailable => 503,
            Refusal::RecordsFull | Refusal::KeptFull => 507,
        }
    }

    pub fn reason(self) -> &'static str {
        match self {
            Refusal::ProviderHost => "host refused by the provider",
            Refusal::ProviderPort => "port refused by the provider",
            Refusal::ProviderAddress => "address refused by the provider: not a public address",
            Refusal::ClientDenied => "host on the session's denylist",
            Refusal::NotAllowed => "host not on the session's allowlist",
            Refusal::RateLimited => "requests per minute exceeded",
            Refusal::ByteCap => "bytes per day exceeded",
            Refusal::BadRequest => "bad proxy request",
            Refusal::RecordsUnavailable => "records can't be written, so the proxy won't forward",
            Refusal::RouteNotGiven => "no credential route by that name for this session",
            Refusal::RoutePath => "path leaves the credential route's base URL",
            Refusal::TlsUnrecordable => "HTTPS the proxy can't record, and the session's policy refuses it",
            Refusal::OtherHost => "the request names another host than its HTTPS tunnel",
            Refusal::RecordsFull => {
                "the session's records reached the provider's limit (max_session_records_bytes), so the proxy \
                 won't forward"
            }
            Refusal::KeptFull => {
                "the session's kept bodies reached the provider's limit (max_session_kept_bytes), so the proxy \
                 won't forward a request whose bodies it would keep"
            }
            Refusal::AccessEnded => "the session's access to the proxy ended",
        }
    }
}

/// True for addresses on the public internet.
pub fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_public_v4(v4),
        IpAddr::V6(v6) => is_public_v6(v6),
    }
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    !(ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_multicast()
        || ip.is_documentation()
        // 0.0.0.0/8, "this network".
        || o[0] == 0
        // 100.64.0.0/10, carrier-grade NAT: often a cloud's internal network.
        || (o[0] == 100 && (o[1] & 0xc0) == 64)
        // 192.0.0.0/24, IETF protocol assignments.
        || (o[0] == 192 && o[1] == 0 && o[2] == 0)
        // 198.18.0.0/15, benchmarking.
        || (o[0] == 198 && (o[1] & 0xfe) == 18)
        // 240.0.0.0/4, reserved.
        || o[0] >= 240)
}

fn is_public_v6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_public_v4(v4);
    }
    let s = ip.segments();
    let v4 = |hi: u16, lo: u16| {
        let ([a, b], [c, d]) = (hi.to_be_bytes(), lo.to_be_bytes());
        Ipv4Addr::new(a, b, c, d)
    };
    // 64:ff9b::/96, NAT64: the last 32 bits are an IPv4 address the
    // gateway will reach, so judge that address.
    if s[0] == 0x64 && s[1] == 0xff9b && s[2..6] == [0, 0, 0, 0] {
        return is_public_v4(v4(s[6], s[7]));
    }
    // 2002::/16, 6to4: bits 16 to 47 are the IPv4 address a relay sends to.
    if s[0] == 0x2002 {
        return is_public_v4(v4(s[1], s[2]));
    }
    !(ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_multicast()
        || ip.is_unique_local()
        || ip.is_unicast_link_local()
        // fec0::/10, the deprecated site-local range, still routed on some
        // networks.
        || (s[0] & 0xffc0) == 0xfec0
        // 64:ff9b:1::/48, NAT64 for a network's own use, which can lead to
        // any IPv4 address the operator maps.
        || (s[0] == 0x64 && s[1] == 0xff9b && s[2] == 1)
        // 2001:db8::/32, documentation.
        || (s[0] == 0x2001 && s[1] == 0x0db8)
        // ::/96, the deprecated IPv4-compatible form.
        || s[..6] == [0, 0, 0, 0, 0, 0])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pats(list: &[&str]) -> Vec<HostPattern> {
        list.iter().map(|p| HostPattern::parse(p).unwrap()).collect()
    }

    #[test]
    fn patterns_match_as_documented() {
        let exact = HostPattern::parse("Example.COM.").unwrap();
        assert!(exact.matches("example.com"));
        assert!(!exact.matches("api.example.com"));

        let under = HostPattern::parse("*.example.com").unwrap();
        assert!(under.matches("api.example.com"));
        assert!(under.matches("a.b.example.com"));
        assert!(!under.matches("example.com"));
        assert!(!under.matches("badexample.com"));

        assert!(HostPattern::parse("*").unwrap().matches("anything.test"));
        assert!(HostPattern::parse("[::1]").unwrap().matches("::1"));
    }

    #[test]
    fn bad_patterns_are_refused() {
        for p in ["", "*.", "a.*.com", "ex*ample.com", "example.com/path"] {
            assert!(HostPattern::parse(p).is_err(), "{p:?} should be refused");
        }
    }

    #[test]
    fn patterns_round_trip_through_json() {
        let list = pats(&["*", "example.com", "*.example.org"]);
        let json = serde_json::to_string(&list).unwrap();
        assert_eq!(json, r#"["*","example.com","*.example.org"]"#);
        let back: Vec<HostPattern> = serde_json::from_str(&json).unwrap();
        assert_eq!(back, list);
        assert!(serde_json::from_str::<HostPattern>(r#""a*b""#).is_err());
    }

    #[test]
    fn denylist_wins_over_allowlist() {
        let policy = ClientPolicy {
            allow: Some(pats(&["*.example.com"])),
            deny: pats(&["secret.example.com"]),
            ..ClientPolicy::default()
        };
        assert_eq!(policy.check_host("api.example.com"), Ok(()));
        assert_eq!(policy.check_host("secret.example.com"), Err(Refusal::ClientDenied));
        assert_eq!(policy.check_host("example.org"), Err(Refusal::NotAllowed));
        assert_eq!(ClientPolicy::default().check_host("example.org"), Ok(()));
    }

    #[test]
    fn provider_refuses_smtp_by_default() {
        let provider = ProviderPolicy::default();
        assert_eq!(provider.check_target("mail.example.com", 25), Err(Refusal::ProviderPort));
        assert_eq!(provider.check_target("example.com", 443), Ok(()));
        let only_web = ProviderPolicy { allow_ports: Some(vec![80, 443]), ..ProviderPolicy::default() };
        assert_eq!(only_web.check_target("example.com", 8080), Err(Refusal::ProviderPort));
    }

    #[test]
    fn non_public_addresses_are_refused() {
        let provider = ProviderPolicy::default();
        for ip in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "255.255.255.255",
            "::1",
            "::",
            "fd00::1",
            "fe80::1",
            "::ffff:127.0.0.1",
            "64:ff9b::a00:1",
            "2001:db8::1",
            // 6to4 to 10.0.0.1 and to 127.0.0.1.
            "2002:a00:1::1",
            "2002:7f00:1::",
            "fec0::1",
            "64:ff9b:1::a00:1",
        ] {
            let ip: IpAddr = ip.parse().unwrap();
            assert_eq!(provider.check_addr(ip), Err(Refusal::ProviderAddress), "{ip} should be refused");
        }
        for ip in ["8.8.8.8", "2606:4700:4700::1111", "::ffff:1.1.1.1", "64:ff9b::101:101", "2002:808:808::1"] {
            let ip: IpAddr = ip.parse().unwrap();
            assert_eq!(provider.check_addr(ip), Ok(()), "{ip} should be allowed");
        }
        let open = ProviderPolicy { refuse_non_public: false, ..ProviderPolicy::default() };
        assert_eq!(open.check_addr("127.0.0.1".parse().unwrap()), Ok(()));
    }

    #[test]
    fn an_address_deny_hosts_names_is_refused_however_it_was_reached() {
        let p = ProviderPolicy {
            deny_hosts: pats(&["203.0.113.5", "[2001:db8::7]", "*.example.com"]),
            refuse_non_public: false,
            ..ProviderPolicy::default()
        };
        // Reached by a name, or written as an IPv4-mapped address.
        for ip in ["203.0.113.5", "::ffff:203.0.113.5", "2001:db8::7"] {
            assert_eq!(p.check_addr(ip.parse().unwrap()), Err(Refusal::ProviderHost), "{ip}");
        }
        assert_eq!(p.check_addr("203.0.113.6".parse().unwrap()), Ok(()));
    }

    #[test]
    fn provider_policy_defaults_from_empty_json() {
        let p: ProviderPolicy = serde_json::from_str("{}").unwrap();
        assert_eq!(p, ProviderPolicy::default());
    }
}
