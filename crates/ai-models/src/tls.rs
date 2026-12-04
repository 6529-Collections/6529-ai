//! HTTPS to the internet, with the operating system's own check of each
//! server's certificate.
//!
//! Every client of the service that leaves this computer starts from
//! [`internet_client`]: model downloads, the registry's gateways,
//! pass-through to closed model providers, and their health checks.
//! `rustls-platform-verifier` hands each server's certificate chain to the
//! system:
//!
//! - Windows checks it with CryptoAPI, which downloads a root it lacks
//!   through Windows' automatic root update. A fresh Windows installs most
//!   roots that way, ISRG Root X1 among them, on first use. A list of roots
//!   read from the store once, as `rustls-native-certs` reads it, misses
//!   every root Windows hasn't fetched yet.
//! - macOS checks it with the Security framework and the keychains.
//! - Linux checks it with webpki against the roots `rustls-native-certs`
//!   reads from the system's certificate files.
//!
//! The limit: the check trusts what the system trusts. A root someone
//! added to the system's store, such as a company's inspection proxy's,
//! passes. reqwest is built without a root list of its own
//! (`rustls-tls-manual-roots`), so a client built without this module
//! trusts no server at all, and fails loudly in place of quietly reading
//! another list.

use std::sync::Arc;

use rustls_platform_verifier::BuilderVerifierExt;

/// A TLS client config whose certificate check is the operating system's,
/// with ring, the provider reqwest builds rustls with here.
///
/// # Errors
///
/// The system's verifier can't start: on Linux, when no root certificate
/// could be read from the system's certificate files.
pub fn client_config() -> Result<rustls::ClientConfig, String> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("cannot set up TLS: {e}"))?
        .with_platform_verifier()
        .map_err(|e| format!("cannot use this computer's certificate check: {e}"))?
        .with_no_client_auth();
    // What reqwest offers with its own config when built without HTTP/2.
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(config)
}

/// A reqwest client builder for HTTPS to the internet: [`client_config`]'s
/// TLS. Callers add their own redirects, timeouts and user agent.
///
/// # Errors
///
/// As [`client_config`].
pub fn internet_client() -> Result<reqwest::ClientBuilder, String> {
    Ok(reqwest::Client::builder().use_preconfigured_tls(client_config()?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::SocketAddr;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    /// An HTTPS server on 127.0.0.1 whose certificate a throwaway authority
    /// signed, one that no system trusts. It answers each connection once.
    async fn untrusted_server() -> SocketAddr {
        let ca_key = rcgen::KeyPair::generate().unwrap();
        let mut ca = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
        ca.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        ca.distinguished_name.push(rcgen::DnType::CommonName, "6529 AI test authority, trusted nowhere");
        let ca = ca.self_signed(&ca_key).unwrap();
        let key = rcgen::KeyPair::generate().unwrap();
        let leaf = rcgen::CertificateParams::new(vec!["localhost".to_string()])
            .unwrap()
            .signed_by(&key, &ca, &ca_key)
            .unwrap();
        let config = rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![leaf.der().clone(), ca.der().clone()],
                rustls::pki_types::PrivateKeyDer::Pkcs8(key.serialize_der().into()),
            )
            .unwrap();
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                let acceptor = acceptor.clone();
                tokio::spawn(async move {
                    if let Ok(mut tls) = acceptor.accept(tcp).await {
                        let mut buf = [0u8; 1024];
                        let _ = tls.read(&mut buf).await;
                        let _ =
                            tls.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok").await;
                        let _ = tls.shutdown().await;
                    }
                });
            }
        });
        addr
    }

    #[test]
    fn the_config_starts_on_this_system() {
        let config = client_config().unwrap();
        assert_eq!(config.alpn_protocols, vec![b"http/1.1".to_vec()]);
        internet_client().unwrap().build().unwrap();
    }

    #[tokio::test]
    async fn a_server_no_system_trusts_is_refused() {
        let addr = untrusted_server().await;
        let client = internet_client().unwrap().resolve("localhost", addr).build().unwrap();
        let err = client.get(format!("https://localhost:{}/", addr.port())).send().await.unwrap_err();
        let chain = format!("{err:?}");
        assert!(
            chain.contains("UnknownIssuer") || chain.contains("certificate") || chain.contains("Certificate"),
            "refused for another reason: {chain}"
        );
    }

    #[tokio::test]
    async fn a_client_built_without_this_module_trusts_no_server() {
        // reqwest has no root list of its own here, so a client that skips
        // internet_client() fails at once instead of reading another list.
        let addr = untrusted_server().await;
        let client = reqwest::Client::builder().resolve("localhost", addr).build().unwrap();
        assert!(client.get(format!("https://localhost:{}/", addr.port())).send().await.is_err());
    }

    /// The fault this module fixes showed on a fresh Windows, whose store
    /// has no ISRG Root X1 until Windows fetches it. Let's Encrypt's test
    /// site chains to that root alone.
    #[tokio::test]
    #[ignore = "needs the internet"]
    async fn a_site_under_isrg_root_x1_passes() {
        let client = internet_client().unwrap().build().unwrap();
        let r = client.get("https://valid-isrgrootx1.letsencrypt.org/").send().await.unwrap();
        assert!(r.status().is_success() || r.status().is_redirection(), "{}", r.status());
    }
}
