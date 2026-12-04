//! The certificate authority TLS recording makes for one client, and the
//! certificates it signs for each host the client reaches through it.
//!
//! The authority's key is made in the proxy's memory when the client
//! registers. Nothing writes it anywhere: not to the data folder, a log or
//! an answer of the API. Only its certificate leaves the proxy. The key
//! goes when the client's access ends and no TLS handshake that started
//! before then still holds it.

use std::collections::HashMap;
use std::fmt;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use rcgen::{
    BasicConstraints, CertificateParams, CidrSubnet, DistinguishedName, DnType, ExtendedKeyUsagePurpose,
    GeneralSubtree, IsCa, KeyPair, KeyUsagePurpose, NameConstraints, SerialNumber, PKCS_ECDSA_P256_SHA256,
};
use time::OffsetDateTime;
use tokio_rustls::rustls::crypto::CryptoProvider;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use tokio_rustls::rustls::{self, ServerConfig};

use crate::clients::ClientId;
use crate::lock;
use crate::policy::{HostPattern, Scope};

/// How long an authority and the certificates it signs are valid: 30
/// days from when the client registers. A session or issued client that
/// lasts longer gets certificates its tools refuse as expired, and needs
/// registering again for a new authority.
pub(crate) const LIFETIME_DAYS: i64 = 30;

/// Certificates start an hour before they are made, for clients whose
/// clock runs behind.
const SKEW_SECONDS: i64 = 3600;

/// Hosts with a certificate made and kept, per client. Past this many the
/// proxy forgets them all and makes each again on its next use.
const MAX_HOSTS: usize = 4096;

pub(crate) struct SessionCa {
    cert: rcgen::Certificate,
    key: KeyPair,
    /// One key for every host's certificate. It is as secret as the
    /// authority's own and lives as long, in memory only.
    leaf_key: KeyPair,
    /// The names the authority's constraints permit, from the client's
    /// allowlist when it registered; `None` when they permit every name.
    scope: Option<Vec<Scope>>,
    not_before: OffsetDateTime,
    not_after: OffsetDateTime,
    configs: Mutex<HashMap<String, Arc<ServerConfig>>>,
    provider: Arc<CryptoProvider>,
}

impl fmt::Debug for SessionCa {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SessionCa").field("scope", &self.scope).field("not_after", &self.not_after).finish()
    }
}

impl SessionCa {
    /// Makes an ECDSA P-256 authority for `id`. With an allowlist that
    /// names hosts, and not `*`, its name constraints permit those hosts
    /// only, so its key can't sign a certificate other clients accept for
    /// anything else.
    pub(crate) fn new(id: &ClientId, allow: Option<&[HostPattern]>) -> Result<SessionCa, String> {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let fail = |e: rcgen::Error| format!("cannot make the certificate authority for TLS recording: {e}");
        let now = unix_now();
        let not_before = at(now - SKEW_SECONDS)?;
        let not_after = at(now + LIFETIME_DAYS * 86_400)?;
        let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).map_err(fail)?;
        let leaf_key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).map_err(fail)?;
        let mut params = CertificateParams::default();
        let mut name = DistinguishedName::new();
        name.push(DnType::OrganizationName, "6529 AI egress proxy");
        name.push(DnType::CommonName, format!("TLS recording for {id}"));
        params.distinguished_name = name;
        params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
        params.key_usages = vec![KeyUsagePurpose::KeyCertSign];
        params.serial_number = Some(serial(&provider)?);
        params.not_before = not_before;
        params.not_after = not_after;
        let scope = allow.and_then(scopes);
        params.name_constraints = scope.as_deref().map(constraints);
        let cert = params.self_signed(&key).map_err(fail)?;
        Ok(SessionCa {
            cert,
            key,
            leaf_key,
            scope,
            not_before,
            not_after,
            configs: Mutex::new(HashMap::new()),
            provider,
        })
    }

    pub(crate) fn der(&self) -> &CertificateDer<'static> {
        self.cert.der()
    }

    /// The authority's certificate, PEM. Never its key.
    pub(crate) fn pem(&self) -> String {
        pem("CERTIFICATE", self.der())
    }

    /// Whether the authority's name constraints permit `host`, normalized.
    pub(crate) fn covers(&self, host: &str) -> bool {
        let Some(scope) = &self.scope else { return true };
        match host.parse::<IpAddr>() {
            Ok(ip) => scope.contains(&Scope::Ip(ip)),
            Err(_) => scope.iter().any(|s| match s {
                Scope::Dns(d) => host == d || host.strip_suffix(d.as_str()).is_some_and(|rest| rest.ends_with('.')),
                _ => false,
            }),
        }
    }

    /// The TLS server side for `host`, normalized: a certificate for it
    /// signed by this authority, and HTTP/1.1 as the only protocol offered.
    /// Made once per host and kept for the client's life.
    pub(crate) fn server_config(&self, host: &str) -> Result<Arc<ServerConfig>, String> {
        if let Some(c) = lock(&self.configs).get(host) {
            return Ok(c.clone());
        }
        let config = Arc::new(self.mint(host)?);
        let mut configs = lock(&self.configs);
        if configs.len() >= MAX_HOSTS {
            configs.clear();
        }
        configs.insert(host.to_string(), config.clone());
        Ok(config)
    }

    fn mint(&self, host: &str) -> Result<ServerConfig, String> {
        let leaf = self.leaf(host)?;
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(self.leaf_key.serialize_der()));
        let mut config = ServerConfig::builder_with_provider(self.provider.clone())
            .with_safe_default_protocol_versions()
            .map_err(|e| format!("cannot set up TLS for {host}: {e}"))?
            .with_no_client_auth()
            .with_single_cert(vec![leaf], key)
            .map_err(|e| format!("cannot set up TLS for {host}: {e}"))?;
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        Ok(config)
    }

    /// A certificate for `host`, signed by this authority. The proxy asks
    /// for one only for a host the client's policy let through.
    fn leaf(&self, host: &str) -> Result<CertificateDer<'static>, String> {
        let fail = |e: rcgen::Error| format!("cannot make a certificate for {host}: {e}");
        let mut params = CertificateParams::new(vec![host.to_string()]).map_err(fail)?;
        let mut name = DistinguishedName::new();
        name.push(DnType::CommonName, host);
        params.distinguished_name = name;
        params.is_ca = IsCa::ExplicitNoCa;
        params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        params.use_authority_key_identifier_extension = true;
        // Every host's certificate has the same key, so the serial can't
        // come from the key's hash, as rcgen's default does.
        params.serial_number = Some(serial(&self.provider)?);
        params.not_before = self.not_before;
        params.not_after = self.not_after;
        let leaf = params.signed_by(&self.leaf_key, &self.cert, &self.key).map_err(fail)?;
        Ok(leaf.der().clone())
    }
}

fn unix_now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn at(unix: i64) -> Result<OffsetDateTime, String> {
    OffsetDateTime::from_unix_timestamp(unix).map_err(|e| format!("the clock reads an impossible time: {e}"))
}

/// 16 random bytes, positive, as RFC 5280 asks of a serial number.
fn serial(provider: &CryptoProvider) -> Result<SerialNumber, String> {
    let mut bytes = [0u8; 16];
    provider.secure_random.fill(&mut bytes).map_err(|_| "the system's random source failed".to_string())?;
    bytes[0] &= 0x7f;
    bytes[0] |= 0x01;
    Ok(SerialNumber::from_slice(&bytes))
}

/// The names an allowlist covers, or `None` when it has `*`.
fn scopes(allow: &[HostPattern]) -> Option<Vec<Scope>> {
    let scopes: Vec<Scope> = allow.iter().map(HostPattern::scope).collect();
    (!scopes.contains(&Scope::Everything)).then_some(scopes)
}

/// Name constraints that permit the allowlist's names and nothing else.
/// A constraint left out for one kind of name would permit every name of
/// that kind. So with no DNS name in the list the constraints permit
/// `invalid`, a name no site can have, and with no address they exclude
/// every address.
fn constraints(scope: &[Scope]) -> NameConstraints {
    let mut permitted = Vec::new();
    let mut excluded = Vec::new();
    let mut dns = false;
    let mut ips = false;
    for s in scope {
        match s {
            Scope::Dns(name) => {
                dns = true;
                permitted.push(GeneralSubtree::DnsName(name.clone()));
            }
            Scope::Ip(ip) => {
                ips = true;
                let prefix = if ip.is_ipv4() { 32 } else { 128 };
                permitted.push(GeneralSubtree::IpAddress(CidrSubnet::from_addr_prefix(*ip, prefix)));
            }
            Scope::Everything => {}
        }
    }
    if !dns {
        permitted.push(GeneralSubtree::DnsName("invalid".into()));
    }
    if !ips {
        excluded.push(GeneralSubtree::IpAddress(CidrSubnet::from_v4_prefix([0; 4], 0)));
        excluded.push(GeneralSubtree::IpAddress(CidrSubnet::from_v6_prefix([0; 16], 0)));
    }
    NameConstraints { permitted_subtrees: permitted, excluded_subtrees: excluded }
}

/// DER as PEM: base64 in lines of 64 characters between the label's lines.
pub(crate) fn pem(label: &str, der: &[u8]) -> String {
    let body = base64::engine::general_purpose::STANDARD.encode(der);
    let mut out = format!("-----BEGIN {label}-----\n");
    for line in body.as_bytes().chunks(64) {
        out.push_str(std::str::from_utf8(line).unwrap_or_default());
        out.push('\n');
    }
    out.push_str(&format!("-----END {label}-----\n"));
    out
}

#[cfg(test)]
mod tests {
    use rustls::client::danger::ServerCertVerifier;
    use rustls::client::WebPkiServerVerifier;
    use rustls::pki_types::{ServerName, UnixTime};
    use rustls::RootCertStore;

    use super::*;

    fn pats(list: &[&str]) -> Vec<HostPattern> {
        list.iter().map(|p| HostPattern::parse(p).unwrap()).collect()
    }

    /// The certificate `ca` makes for `host`, checked as a client that
    /// trusts only `ca` checks it for `name`.
    fn check(ca: &SessionCa, host: &str, name: &str) -> Result<(), rustls::Error> {
        let mut roots = RootCertStore::empty();
        roots.add(ca.der().clone()).unwrap();
        let verifier =
            WebPkiServerVerifier::builder_with_provider(Arc::new(roots), ca.provider.clone()).build().unwrap();
        let leaf = ca.leaf(host).unwrap();
        let name = ServerName::try_from(name.to_string()).unwrap();
        verifier.verify_server_cert(&leaf, &[], &name, &[], UnixTime::now()).map(|_| ())
    }

    #[test]
    fn a_host_certificate_checks_against_the_authority() {
        let ca = SessionCa::new(&ClientId::new("s-1").unwrap(), None).unwrap();
        check(&ca, "api.example.com", "api.example.com").unwrap();
        check(&ca, "192.0.2.7", "192.0.2.7").unwrap();
        assert!(check(&ca, "api.example.com", "other.example.com").is_err(), "a certificate names its host only");
        assert!(ca.covers("anything.example"));
        assert!(ca.pem().starts_with("-----BEGIN CERTIFICATE-----\n"));
        assert!(!ca.pem().contains("PRIVATE"));
        assert!(!format!("{ca:?}").contains("key"), "Debug shows no key");
    }

    #[test]
    fn name_constraints_follow_an_allowlist_of_hosts() {
        let allow = pats(&["api.example.com", "*.example.org", "192.0.2.7"]);
        let ca = SessionCa::new(&ClientId::new("s-2").unwrap(), Some(&allow)).unwrap();
        for host in ["api.example.com", "a.example.org", "example.org", "192.0.2.7"] {
            assert!(ca.covers(host), "{host}");
            check(&ca, host, host).unwrap_or_else(|e| panic!("{host}: {e}"));
        }
        // A certificate the key signs for another name fails at any client
        // that checks name constraints, as rustls does.
        for host in ["evil.example", "badexample.org", "www.api.example.com.evil.example", "192.0.2.8"] {
            assert!(!ca.covers(host), "{host}");
            assert!(check(&ca, host, host).is_err(), "{host} passed");
        }
    }

    #[test]
    fn an_allowlist_without_addresses_excludes_every_address() {
        let ca = SessionCa::new(&ClientId::new("s-3").unwrap(), Some(&pats(&["example.com"]))).unwrap();
        assert!(check(&ca, "203.0.113.9", "203.0.113.9").is_err());
        let ips_only = SessionCa::new(&ClientId::new("s-4").unwrap(), Some(&pats(&["203.0.113.9"]))).unwrap();
        check(&ips_only, "203.0.113.9", "203.0.113.9").unwrap();
        assert!(check(&ips_only, "example.com", "example.com").is_err());
        let anything = SessionCa::new(&ClientId::new("s-5").unwrap(), Some(&pats(&["example.com", "*"]))).unwrap();
        check(&anything, "203.0.113.9", "203.0.113.9").unwrap();
    }

    #[test]
    fn each_host_gets_a_config_made_once() {
        let ca = SessionCa::new(&ClientId::new("s-6").unwrap(), None).unwrap();
        let a = ca.server_config("a.example").unwrap();
        assert!(Arc::ptr_eq(&a, &ca.server_config("a.example").unwrap()), "made once per host");
        assert!(!Arc::ptr_eq(&a, &ca.server_config("b.example").unwrap()));
        assert_eq!(a.alpn_protocols, [b"http/1.1".to_vec()]);
        // One key signs every host's certificate, so the serials differ
        // only because each is drawn at random.
        assert_ne!(ca.leaf("a.example").unwrap(), ca.leaf("a.example").unwrap());
    }

    #[test]
    fn pem_wraps_base64_at_64_characters() {
        let text = pem("CERTIFICATE", &[0u8; 60]);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "-----BEGIN CERTIFICATE-----");
        assert_eq!(lines[1].len(), 64);
        assert_eq!(lines[2].len(), 16);
        assert_eq!(lines[3], "-----END CERTIFICATE-----");
    }
}
