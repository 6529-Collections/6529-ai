//! The tools' own internet access proxy: an `ai_egress` proxy that only
//! the tools use. Every page a tool reads and every search it sends goes
//! through it, so it refuses what the internet access offer's proxy
//! refuses, loopback and private addresses among them, and keeps the same
//! hash-chained record of each request.
//!
//! It starts at the first read, on a port of 127.0.0.1 the system picks,
//! and takes one client: the tools, by a password made at that start that
//! never leaves the service's memory. TLS recording is on for that client,
//! so the proxy reads each HTTPS request as it reads plain HTTP and its
//! record holds the method, host, path and status, never a header. The
//! tools' HTTPS client trusts only the certificate authority the proxy
//! made for it; the proxy checks each site's certificate against the
//! operating system's roots, as `ai_models::tls` does.
//!
//! The record of each request is in `tools/egress/sessions/chat-tools.jsonl`
//! in the data folder.

use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::time::Duration;

use ai_egress::{
    ClientId, ClientPolicy, ClientRegistration, Egress, EgressConfig, ProviderPolicy, Record, RecordsHead,
};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

/// The one client the tools' proxy takes.
pub const CLIENT: &str = "chat-tools";

/// How the tools' proxy is set up: the provider's rules, and the roots it
/// trusts for the HTTPS it opens. The service uses the defaults; the
/// tests let it reach a stand-in site on loopback.
#[derive(Clone, Debug, Default)]
pub struct ProxySetup {
    pub provider: ProviderPolicy,
    /// DER certificates in place of the operating system's roots.
    pub tls_roots: Option<Vec<Vec<u8>>>,
}

/// The proxy while it runs, and the client that goes through it.
pub struct ToolProxy {
    egress: Egress,
    id: ClientId,
    client: reqwest::Client,
    /// The same, following no redirect.
    no_redirects: reqwest::Client,
    task: JoinHandle<()>,
}

impl Drop for ToolProxy {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// The folder that holds the proxy's records, under the data folder.
pub fn records_dir(data: &Path) -> PathBuf {
    data.join("tools").join("egress")
}

impl ToolProxy {
    /// Starts the proxy on loopback and registers the tools as its client.
    pub async fn start(data: &Path, setup: ProxySetup) -> Result<ToolProxy, String> {
        ToolProxy::start_for(records_dir(data), CLIENT, "the tools' proxy", setup, None).await
    }

    /// Starts a proxy of this kind for one other client, `client`, with its
    /// records in `records`; container image pulls use one
    /// ([`crate::oci_pull`]). `what` names it in errors. With
    /// `read_timeout`, a read that waits that long for a byte fails.
    pub async fn start_for(
        records: PathBuf,
        client: &str,
        what: &str,
        setup: ProxySetup,
        read_timeout: Option<Duration>,
    ) -> Result<ToolProxy, String> {
        let mut config = EgressConfig::new(records.clone());
        config.provider = setup.provider;
        config.tls_roots = setup.tls_roots;
        let egress = Egress::new(config).map_err(|e| format!("cannot start {what}: {e}"))?;
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .map_err(|e| format!("cannot start {what} on 127.0.0.1: {e}"))?;
        let addr: SocketAddr = listener.local_addr().map_err(|e| e.to_string())?;
        let serving = egress.clone();
        let task = tokio::spawn(async move { serving.serve(listener).await });
        let id = ClientId::new(client).map_err(|e| e.to_string())?;
        let password: String = ai_store::random_bytes(24).iter().map(|b| format!("{b:02x}")).collect();
        let policy = ClientPolicy { record_tls: true, ..ClientPolicy::default() };
        egress
            .register(ClientRegistration::with_token(id.clone(), &password, policy))
            .map_err(|e| format!("cannot start {what}: {e}"))?;
        let ca = egress.tls_trust(&id).ok_or_else(|| format!("{what} made no certificate authority"))?.ca_pem;
        let proxy = reqwest::Proxy::all(format!("http://{addr}"))
            .map_err(|e| e.to_string())?
            .basic_auth(id.as_str(), &password);
        let build = |redirect: reqwest::redirect::Policy| -> Result<reqwest::Client, String> {
            let mut builder = reqwest::Client::builder()
                .use_rustls_tls()
                .tls_built_in_root_certs(false)
                .add_root_certificate(reqwest::Certificate::from_pem(ca.as_bytes()).map_err(|e| e.to_string())?)
                .proxy(proxy.clone())
                .redirect(redirect)
                .connect_timeout(Duration::from_secs(10))
                .user_agent(concat!("6529-ai/", env!("CARGO_PKG_VERSION")));
            if let Some(t) = read_timeout {
                builder = builder.read_timeout(t);
            }
            builder.build().map_err(|e| format!("cannot start the HTTP client of {what}: {e}"))
        };
        let client = build(reqwest::redirect::Policy::limited(5))?;
        let no_redirects = build(reqwest::redirect::Policy::none())?;
        log::info!("{}: proxy on {addr}, recording to {}", id.as_str(), records.display());
        Ok(ToolProxy { egress, id, client, no_redirects, task })
    }

    /// The client whose every request goes through the proxy.
    pub fn client(&self) -> &reqwest::Client {
        &self.client
    }

    /// The same client, following no redirect.
    pub fn client_without_redirects(&self) -> &reqwest::Client {
        &self.no_redirects
    }

    /// The head of the records.
    pub fn head(&self) -> RecordsHead {
        self.egress.records_head(&self.id).unwrap_or_else(RecordsHead::empty)
    }

    /// The last `n` records, oldest first.
    pub fn last(&self, n: usize) -> Vec<Record> {
        last_records(&self.egress.records_path(&self.id), n)
    }
}

/// The last `n` records in a records file, oldest first.
pub fn last_records(path: &Path, n: usize) -> Vec<Record> {
    let Ok(text) = std::fs::read_to_string(path) else { return Vec::new() };
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    let from = lines.len().saturating_sub(n);
    lines[from..].iter().filter_map(|l| serde_json::from_str(l).ok()).collect()
}
