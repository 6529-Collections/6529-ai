//! Runs Kubo, the standard IPFS node, as a child process.
//!
//! Kubo stays a separate program: 6529 AI finds an installed `ipfs`
//! binary, keeps the node's repository in the data folder's `ipfs/`,
//! writes the settings below into the repository's config before each
//! start, and talks to the node only through its RPC API on loopback. It
//! never downloads Kubo.
//!
//! The RPC API takes one credential: a secret the service makes the first
//! time it sets Kubo up, keeps in the data folder's `keys/kubo-api.secret`,
//! writes into Kubo's `API.Authorizations`, and sends on every call. After
//! each start the service checks that Kubo refuses a call without it.

use std::ffi::OsStr;
use std::fmt;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use cid::Cid;
use serde::Serialize;
use serde_json::{json, Value};
use tokio::process::{Child, Command};
use tokio::sync::watch;

use crate::rpc::KuboClient;

mod managed;

/// Whether the node tells the IPFS network what it holds.
///
/// Either way the node joins the public IPFS network: it bootstraps from
/// the peers Kubo's own config names, asks the Amino DHT as a client, and
/// hands any block it holds to a peer that is connected and asks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reachability {
    /// The node fetches content and answers peers it is connected to, but
    /// announces nothing: an announcement (a provider record in the DHT)
    /// publishes this machine's address next to the content it holds, for
    /// anyone to read.
    BehindRouter,
    /// The node announces what it pins, so other IPFS peers find this
    /// machine as a holder of each pinned CID.
    Public {
        /// Multiaddrs to announce instead of the ones Kubo detects, for
        /// example "/ip4/203.0.113.7/tcp/4001", on a server that knows its
        /// addresses. Empty lets Kubo detect them, as on a computer behind
        /// a home router: Kubo then also keeps a reservation on a public
        /// relay and tries hole punching, so a peer can reach it without a
        /// port forwarded on the router.
        announce: Vec<String>,
    },
}

/// How to run the node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KuboSettings {
    /// The `ipfs` binary. `None` looks for it on the PATH.
    pub binary: Option<PathBuf>,
    /// The node's repository: the data folder's `ipfs/`.
    pub repo: PathBuf,
    /// The RPC API's port, on 127.0.0.1 only.
    pub api_port: u16,
    /// The gateway's port, on 127.0.0.1 only.
    pub gateway_port: u16,
    /// The port peers connect to, over TCP and QUIC.
    pub swarm_port: u16,
    /// The most the node may store. Kubo treats this only as the point
    /// where garbage collection starts; [`crate::pins::Pinner`] is what
    /// refuses pins past it.
    pub storage_max_bytes: u64,
    pub reachability: Reachability,
    /// Kubo's filestore: blocks kept as references into files in the data
    /// folder, for files added with `nocopy`. With it on, a caller of the
    /// RPC API can make Kubo read any file there that Kubo's user can read.
    /// The API takes only the secret, and whoever can read the secret can
    /// read those files directly.
    pub filestore: bool,
    /// Where the RPC API's secret is kept: the data folder's
    /// `keys/kubo-api.secret`.
    pub secret_file: PathBuf,
    /// Kubo's output, appended. `None` discards it.
    pub log_file: Option<PathBuf>,
    /// How long a start may take before it counts as failed. Kubo opens a
    /// large repository slowly.
    pub start_timeout: Duration,
}

impl KuboSettings {
    /// Settings for a node behind a router, with its repository and log in
    /// the data folder. The API and gateway ports are away from Kubo's
    /// defaults (5001, 8080), which a person's own IPFS Desktop or a
    /// development server often holds.
    pub fn new(data_dir: &Path, storage_max_bytes: u64) -> Self {
        KuboSettings {
            binary: None,
            repo: data_dir.join("ipfs"),
            api_port: 45001,
            gateway_port: 45080,
            swarm_port: 4001,
            storage_max_bytes,
            reachability: Reachability::BehindRouter,
            filestore: true,
            secret_file: data_dir.join("keys").join("kubo-api.secret"),
            log_file: Some(data_dir.join("logs").join("kubo.log")),
            start_timeout: Duration::from_secs(120),
        }
    }

    pub fn api_addr(&self) -> SocketAddr {
        SocketAddr::from((Ipv4Addr::LOCALHOST, self.api_port))
    }

    pub fn gateway_addr(&self) -> SocketAddr {
        SocketAddr::from((Ipv4Addr::LOCALHOST, self.gateway_port))
    }
}

/// A Kubo release number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct KuboVersion {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
}

impl KuboVersion {
    pub const fn new(major: u32, minor: u32, patch: u32) -> Self {
        KuboVersion { major, minor, patch }
    }

    /// Reads "0.38.1", "v0.38.1" or "0.39.0-rc1".
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim().trim_start_matches('v');
        let core = text.split(['-', '+']).next()?;
        let mut parts = core.split('.').map(|p| p.parse::<u32>().ok());
        let major = parts.next()??;
        let minor = parts.next()??;
        let patch = parts.next().unwrap_or(Some(0))?;
        Some(KuboVersion { major, minor, patch })
    }
}

impl fmt::Display for KuboVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

/// Kubo 0.38 merged the `Provider` and `Reprovider` sections into
/// `Provide`.
const PROVIDE_SECTION: KuboVersion = KuboVersion::new(0, 38, 0);
/// Kubo 0.35 replaced `Experimental.StrategicProviding` with
/// `Provider.Enabled`.
const PROVIDER_ENABLED: KuboVersion = KuboVersion::new(0, 35, 0);

/// Addresses that are private, shared or reserved: the list Kubo's `server`
/// profile neither announces nor dials, because a data center's network
/// reads dials to them as a port scan.
const NON_PUBLIC_RANGES: &[&str] = &[
    "/ip4/10.0.0.0/ipcidr/8",
    "/ip4/100.64.0.0/ipcidr/10",
    "/ip4/127.0.0.0/ipcidr/8",
    "/ip4/169.254.0.0/ipcidr/16",
    "/ip4/172.16.0.0/ipcidr/12",
    "/ip4/192.0.0.0/ipcidr/24",
    "/ip4/192.0.2.0/ipcidr/24",
    "/ip4/192.168.0.0/ipcidr/16",
    "/ip4/198.18.0.0/ipcidr/15",
    "/ip4/198.51.100.0/ipcidr/24",
    "/ip4/203.0.113.0/ipcidr/24",
    "/ip4/240.0.0.0/ipcidr/4",
    "/ip6/::1/ipcidr/128",
    "/ip6/100::/ipcidr/64",
    "/ip6/2001:2::/ipcidr/48",
    "/ip6/2001:db8::/ipcidr/32",
    "/ip6/fc00::/ipcidr/7",
    "/ip6/fe80::/ipcidr/10",
];

/// Writes `settings` into a Kubo config, leaving everything else (the
/// identity above all) as it is. Kubo ignores keys it does not know, so a
/// key for a newer release is harmless on an older one; keys whose meaning
/// moved between releases are chosen by `version`.
pub fn apply_settings(config: &mut Value, settings: &KuboSettings, version: KuboVersion) {
    // The RPC API can do anything to the node and the gateway would serve
    // anything to anyone, so both stay on loopback. Publishing the gateway
    // is the operator's choice, through a proxy or tunnel.
    set(config, "Addresses.API", json!(format!("/ip4/127.0.0.1/tcp/{}", settings.api_port)));
    set(config, "Addresses.Gateway", json!(format!("/ip4/127.0.0.1/tcp/{}", settings.gateway_port)));
    // A published gateway serves what this node holds, not the whole IPFS
    // network at the operator's expense, and not whatever site a DNS
    // record points at it.
    set(config, "Gateway.NoFetch", json!(true));
    set(config, "Gateway.NoDNSLink", json!(true));

    // Kubo's own listen list knows which transports this release has; only
    // its port changes.
    let swarm = match get(config, "Addresses.Swarm") {
        Some(Value::Array(addrs)) if !addrs.is_empty() => {
            addrs.iter().filter_map(Value::as_str).map(|a| json!(with_port(a, settings.swarm_port))).collect::<Vec<_>>()
        }
        _ => ["/ip4/0.0.0.0/tcp/{}", "/ip6/::/tcp/{}", "/ip4/0.0.0.0/udp/{}/quic-v1", "/ip6/::/udp/{}/quic-v1"]
            .iter()
            .map(|t| json!(t.replace("{}", &settings.swarm_port.to_string())))
            .collect(),
    };
    set(config, "Addresses.Swarm", Value::Array(swarm));

    set(config, "Datastore.StorageMax", json!(format!("{}B", settings.storage_max_bytes)));
    set(config, "Datastore.StorageGCWatermark", json!(90));

    // The unixfs-v1-2025 profile (IPIP-0499), so a file added here has the
    // CID the specification and other software compute for it.
    set(config, "Import.CidVersion", json!(1));
    set(config, "Import.UnixFSRawLeaves", json!(true));
    set(config, "Import.UnixFSChunker", json!("size-1048576"));
    set(config, "Import.HashFunction", json!("sha2-256"));
    set(config, "Import.UnixFSFileMaxLinks", json!(1024));
    // The filestore keeps a registry file that came from a gateway once on
    // disk: Kubo holds references into the model's folder in place of a
    // second copy of its bytes. It only takes files inside the folder that
    // holds the repository, the data folder. Set either way, so turning it
    // off in the config turns it off in Kubo.
    set(config, "Experimental.FilestoreEnabled", json!(settings.filestore));

    // Opening a port on the router through UPnP would make a home machine
    // reachable without its owner deciding so; a server needs no mapping.
    set(config, "Swarm.DisableNatPortMap", json!(true));
    // Relaying strangers' traffic costs bandwidth nobody pays for.
    set(config, "Swarm.RelayService.Enabled", json!(false));
    // Local discovery broadcasts the node to the LAN, and data centers
    // flag it.
    set(config, "Discovery.MDNS.Enabled", json!(false));
    // A DHT client asks the DHT and can announce to it, but serves no
    // other peer's lookups, and sends no lookup to the HTTP routers that
    // Routing.Type "auto" adds. The AutoNAT service dials other peers
    // back on their request; the node's own AutoNAT client still runs.
    set(config, "Routing.Type", json!("dhtclient"));
    set(config, "AutoNAT.ServiceMode", json!("disabled"));
    // AutoTLS would put this machine's address in a public DNS name, and
    // its certificate in the public certificate transparency logs.
    set(config, "AutoTLS.Enabled", json!(false));
    // Kubo's own limits trim connections from 96 down to 32, and let
    // libp2p use half the machine's memory. These trim from 40 down to 20,
    // and give libp2p a fixed gigabyte, which Kubo 0.43.1 turns into a
    // limit of 953 inbound connections.
    set(config, "Swarm.ConnMgr.Type", json!("basic"));
    set(config, "Swarm.ConnMgr.LowWater", json!(CONN_LOW));
    set(config, "Swarm.ConnMgr.HighWater", json!(CONN_HIGH));
    set(config, "Swarm.ConnMgr.GracePeriod", json!("1m"));
    set(config, "Swarm.ResourceMgr.MaxMemory", json!(LIBP2P_MEMORY));

    match &settings.reachability {
        Reachability::BehindRouter => {
            set(config, "Addresses.Announce", json!([]));
            set(config, "Addresses.NoAnnounce", json!([]));
            set(config, "Swarm.AddrFilters", json!([]));
            // Without announcements nobody looks for this node, so it needs
            // no relay to be reached through.
            set(config, "Swarm.RelayClient.Enabled", json!(false));
            set(config, "Swarm.EnableHolePunching", json!(false));
            providing(config, version, false);
        }
        Reachability::Public { announce } => {
            set(config, "Addresses.Announce", json!(announce));
            set(config, "Addresses.NoAnnounce", json!(NON_PUBLIC_RANGES));
            set(config, "Swarm.AddrFilters", json!(NON_PUBLIC_RANGES));
            // Behind a router a peer that found this node can't dial it.
            // With a relay reservation the peer reaches it through the relay,
            // and both then try to open a direct connection through the
            // router (DCUtR); the relay carries no more than the setup. A
            // server that names its addresses needs neither.
            let traverse = announce.is_empty();
            set(config, "Swarm.RelayClient.Enabled", json!(traverse));
            set(config, "Swarm.EnableHolePunching", json!(traverse));
            providing(config, version, true);
        }
    }
}

/// The connection manager trims connections down to `CONN_LOW` once there
/// are more than `CONN_HIGH`.
pub const CONN_LOW: u32 = 20;
pub const CONN_HIGH: u32 = 40;
/// The most memory libp2p's resource manager lets Kubo's connections use.
pub const LIBP2P_MEMORY: &str = "1GB";

/// The service's entry in Kubo's `API.Authorizations`.
const AUTH_NAME: &str = "6529-ai";

/// Has the RPC API take only `Authorization: Bearer <secret>`: one entry in
/// `API.Authorizations`, for every path under `/api/v0`, which replaces any
/// entry added by hand. Kubo then answers a call without it with HTTP 403.
/// The gateway takes no credential; it serves only what the node holds.
pub fn authorize(config: &mut Value, secret: &str) {
    set(
        config,
        "API.Authorizations",
        json!({ AUTH_NAME: { "AuthSecret": format!("bearer:{secret}"), "AllowedPaths": ["/api/v0"] } }),
    );
}

/// Turns announcing on or off. Only the roots of pins are announced:
/// blocks the node merely cached are not on offer, and a peer that found
/// this node by a file's root asks it for the file's other blocks in the
/// same Bitswap session. With Kubo's "pinned", which announces every
/// block, Kubo 0.43.1 holding a 640 MB model kept 400 to 650 connections
/// open in the minutes after a start.
fn providing(config: &mut Value, version: KuboVersion, announce: bool) {
    if version >= PROVIDE_SECTION {
        set(config, "Provide.Enabled", json!(announce));
        set(config, "Provide.Strategy", json!("roots"));
        return;
    }
    set(config, "Reprovider.Strategy", json!("roots"));
    set(config, "Reprovider.Interval", json!(if announce { "22h" } else { "0" }));
    if version >= PROVIDER_ENABLED {
        set(config, "Provider.Enabled", json!(announce));
        remove(config, "Experimental.StrategicProviding");
    } else {
        set(config, "Experimental.StrategicProviding", json!(!announce));
    }
}

fn get<'a>(config: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('.').try_fold(config, |v, key| v.get(key))
}

fn set(config: &mut Value, path: &str, value: Value) {
    let mut node = config;
    let mut keys = path.split('.').peekable();
    while let Some(key) = keys.next() {
        if !node.is_object() {
            *node = json!({});
        }
        let map = node.as_object_mut().expect("made an object above");
        if keys.peek().is_none() {
            map.insert(key.to_string(), value);
            return;
        }
        node = map.entry(key).or_insert_with(|| json!({}));
    }
}

fn remove(config: &mut Value, path: &str) {
    let (parent, key) = match path.rsplit_once('.') {
        Some((p, k)) => (p, k),
        None => ("", path),
    };
    let node = if parent.is_empty() { Some(config) } else { parent.split('.').try_fold(config, |v, k| v.get_mut(k)) };
    if let Some(Value::Object(map)) = node {
        map.remove(key);
    }
}

/// Replaces the port in a multiaddr's `/tcp/<port>` or `/udp/<port>` part.
fn with_port(addr: &str, port: u16) -> String {
    let mut parts: Vec<String> = addr.split('/').map(str::to_string).collect();
    for i in 1..parts.len() {
        if parts[i - 1] == "tcp" || parts[i - 1] == "udp" {
            parts[i] = port.to_string();
        }
    }
    parts.join("/")
}

/// What went wrong running Kubo.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KuboError {
    /// No `ipfs` binary where it was looked for.
    NotFound(String),
    Io(String),
    /// `ipfs version` or `ipfs init` failed.
    Command {
        what: String,
        detail: String,
    },
    Config(String),
    /// The daemon exited before its API answered.
    Exited(String),
    /// The API did not answer within the start timeout.
    NotReady,
    /// A node with another identity answers on the API port: some other
    /// Kubo holds it.
    WrongNode {
        expected: String,
        got: String,
    },
    Unhealthy(String),
    /// The node answered a call that carried no credential: this Kubo
    /// release ignores `API.Authorizations`. The version.
    Unguarded(String),
}

impl fmt::Display for KuboError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            KuboError::NotFound(e) => write!(f, "Kubo not found: {e}"),
            KuboError::Io(e) => write!(f, "Kubo: {e}"),
            KuboError::Command { what, detail } => write!(f, "`ipfs {what}` failed: {detail}"),
            KuboError::Config(e) => write!(f, "Kubo config: {e}"),
            KuboError::Exited(e) => write!(f, "Kubo exited: {e}"),
            KuboError::NotReady => write!(f, "Kubo's API did not answer in time"),
            KuboError::WrongNode { expected, got } => {
                write!(f, "another IPFS node ({got}) holds the API port, not this one ({expected})")
            }
            KuboError::Unhealthy(e) => write!(f, "Kubo does not answer: {e}"),
            KuboError::Unguarded(v) => write!(
                f,
                "Kubo {v} answers its RPC API without the secret the service set in API.Authorizations, so any \
                 program on this computer could control it; the service stopped it. Install a Kubo release that \
                 reads API.Authorizations, such as 0.43.1"
            ),
        }
    }
}

impl std::error::Error for KuboError {}

fn io_err(context: &str) -> impl Fn(std::io::Error) -> KuboError + '_ {
    move |e| KuboError::Io(format!("{context}: {e}"))
}

const BINARY_NAME: &str = if cfg!(windows) { "ipfs.exe" } else { "ipfs" };

/// The `ipfs` binary: the configured path, or the first on the PATH.
pub fn find_ipfs(configured: Option<&Path>) -> Result<PathBuf, KuboError> {
    if let Some(path) = configured {
        return if is_executable(path) {
            Ok(path.to_path_buf())
        } else {
            Err(KuboError::NotFound(format!("{} is not an executable file", path.display())))
        };
    }
    find_in_path(std::env::var_os("PATH").as_deref(), BINARY_NAME)
        .ok_or_else(|| KuboError::NotFound(format!("no {BINARY_NAME} on the PATH; install Kubo or set its path")))
}

/// The first directory in a PATH-style list holding an executable `name`.
pub fn find_in_path(path: Option<&OsStr>, name: &str) -> Option<PathBuf> {
    std::env::split_paths(path?).map(|dir| dir.join(name)).find(|p| is_executable(p))
}

fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata().map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0).unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

/// Where the node serves content, for the operator to publish.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Serving {
    /// The gateway's address, on loopback. To serve the public, the
    /// operator points a reverse proxy or tunnel at it.
    pub gateway: SocketAddr,
    /// The gateway serves only content this node holds.
    pub local_content_only: bool,
}

impl Serving {
    /// The gateway URL for one CID, as the gateway itself answers it.
    pub fn url_for(&self, cid: &Cid) -> String {
        format!("http://{}/ipfs/{cid}", self.gateway)
    }
}

/// What the supervisor is doing, for status pages.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "kebab-case")]
pub enum KuboStatus {
    #[default]
    Stopped,
    Starting,
    Running {
        #[serde(rename = "peerId")]
        peer_id: String,
    },
    Restarting {
        attempt: u32,
        #[serde(rename = "afterMs")]
        after_ms: u64,
        reason: String,
    },
}

/// Doubling delays between restarts, so a node that keeps crashing does
/// not spin, and a node that ran a while restarts at once.
#[derive(Clone, Debug)]
pub struct Backoff {
    first: Duration,
    max: Duration,
    attempts: u32,
}

impl Default for Backoff {
    fn default() -> Self {
        Backoff::new(Duration::from_secs(1), Duration::from_secs(60))
    }
}

impl Backoff {
    pub fn new(first: Duration, max: Duration) -> Self {
        Backoff { first, max, attempts: 0 }
    }

    pub fn next_delay(&mut self) -> Duration {
        let delay = self.first.saturating_mul(1 << self.attempts.min(20)).min(self.max);
        self.attempts += 1;
        delay
    }

    pub fn reset(&mut self) {
        self.attempts = 0;
    }

    pub fn attempts(&self) -> u32 {
        self.attempts
    }
}

/// A run this long resets the backoff.
const STABLE_AFTER: Duration = Duration::from_secs(300);
const HEALTH_EVERY: Duration = Duration::from_secs(30);
/// Missed health checks in a row before a running node counts as hung.
const HEALTH_FAILURES: u32 = 3;
const STOP_GRACE: Duration = Duration::from_secs(20);

/// One Kubo node: its repository, its binary and, while it runs, its
/// process.
#[derive(Debug)]
pub struct Kubo {
    settings: KuboSettings,
    binary: PathBuf,
    version: KuboVersion,
    peer_id: String,
    client: KuboClient,
    health: KuboClient,
    child: Option<Child>,
    managed: Option<managed::Managed>,
}

impl Kubo {
    /// Finds the binary, creates the repository on first run, and writes
    /// the settings and the RPC API's secret into its config, making the
    /// secret first if the data folder has none. Nothing runs yet.
    pub async fn prepare(settings: KuboSettings) -> Result<Kubo, KuboError> {
        Self::prepare_in(settings, None).await
    }

    async fn prepare_in(settings: KuboSettings, mut guard: Option<&mut managed::Managed>) -> Result<Kubo, KuboError> {
        let binary = find_ipfs(settings.binary.as_deref())?;
        let out = run(guard.as_deref_mut(), &binary, &settings.repo, &["version", "--number"]).await?;
        let version = KuboVersion::parse(&out)
            .ok_or_else(|| KuboError::Command { what: "version".into(), detail: format!("unreadable: {out:?}") })?;

        let config_path = settings.repo.join("config");
        if !config_path.exists() {
            std::fs::create_dir_all(&settings.repo).map_err(io_err("creating the repository folder"))?;
            // No help files: the repository holds only what is pinned.
            run(guard, &binary, &settings.repo, &["init", "--empty-repo"]).await?;
        }
        let secret = api_secret(&settings.secret_file)?;
        let peer_id = write_config(&config_path, &settings, version, &secret)?;

        let client = KuboClient::new(settings.api_addr()).with_timeout(Duration::from_secs(60)).with_secret(&secret);
        let health = KuboClient::new(settings.api_addr()).with_timeout(Duration::from_secs(5)).with_secret(&secret);
        Ok(Kubo { settings, binary, version, peer_id, client, health, child: None, managed: None })
    }

    pub fn version(&self) -> KuboVersion {
        self.version
    }

    pub fn peer_id(&self) -> &str {
        &self.peer_id
    }

    pub fn client(&self) -> &KuboClient {
        &self.client
    }

    pub fn settings(&self) -> &KuboSettings {
        &self.settings
    }

    pub fn serving(&self) -> Serving {
        Serving { gateway: self.settings.gateway_addr(), local_content_only: true }
    }

    pub fn is_running(&mut self) -> bool {
        matches!(self.child.as_mut().map(Child::try_wait), Some(Ok(None)))
    }

    /// Starts the daemon and waits until its API answers as this node.
    pub async fn start(&mut self) -> Result<(), KuboError> {
        if self.is_running() {
            return Ok(());
        }
        if let Some(guard) = &self.managed {
            guard.recheck(&self.peer_id)?;
        }
        let mut cmd = command(&self.binary, &self.settings.repo);
        // Garbage collection keeps the cache under the storage limit;
        // pinned content is never collected. No `--migrate`: upgrading the
        // repository's format is the operator's call, so a Kubo that needs
        // it exits and says so in its log.
        cmd.args(["daemon", "--enable-gc"]);
        match &self.settings.log_file {
            Some(path) => {
                if let Some(dir) = path.parent() {
                    std::fs::create_dir_all(dir).map_err(io_err("creating the log folder"))?;
                }
                let log = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(path)
                    .map_err(io_err("opening the log"))?;
                let log2 = log.try_clone().map_err(io_err("opening the log"))?;
                cmd.stdout(Stdio::from(log)).stderr(Stdio::from(log2));
            }
            None => {
                cmd.stdout(Stdio::null()).stderr(Stdio::null());
            }
        }
        self.child = Some(cmd.spawn().map_err(io_err("starting the daemon"))?);
        if let Some(g) = &mut self.managed {
            g.started();
        }

        let deadline = Instant::now() + self.settings.start_timeout;
        loop {
            if let Some(child) = self.child.as_mut() {
                if let Ok(Some(status)) = child.try_wait() {
                    if let Some(g) = &mut self.managed {
                        g.reaped();
                    }
                    self.child = None;
                    return Err(KuboError::Exited(format!("{status}; see the Kubo log")));
                }
            }
            match self.check_health().await {
                Ok(()) => {
                    return match self.check_credential_required().await {
                        Ok(()) => Ok(()),
                        Err(e) => {
                            self.kill().await;
                            Err(e)
                        }
                    };
                }
                Err(e @ KuboError::WrongNode { .. }) => {
                    self.kill().await;
                    return Err(e);
                }
                Err(_) if Instant::now() < deadline => tokio::time::sleep(Duration::from_millis(250)).await,
                Err(_) => {
                    self.kill().await;
                    return Err(KuboError::NotReady);
                }
            }
        }
    }

    /// Asks the API who it is. Checking the peer ID, not just that
    /// something answers, catches another Kubo on the same port.
    pub async fn check_health(&self) -> Result<(), KuboError> {
        let got = self.health.peer_id().await.map_err(|e| KuboError::Unhealthy(e.to_string()))?;
        if got != self.peer_id {
            return Err(KuboError::WrongNode { expected: self.peer_id.clone(), got });
        }
        Ok(())
    }

    /// Sends one call with no credential, which Kubo must refuse with HTTP
    /// 403. A release that doesn't read `API.Authorizations` answers it,
    /// and would answer any program on this computer.
    async fn check_credential_required(&self) -> Result<(), KuboError> {
        let stranger = KuboClient::new(self.settings.api_addr()).with_timeout(Duration::from_secs(5));
        match stranger.peer_id().await {
            Ok(_) => Err(KuboError::Unguarded(self.version.to_string())),
            Err(e) if e.is_unauthorized() => Ok(()),
            Err(e) => Err(KuboError::Unhealthy(format!("a call without the secret got {e}, not HTTP 403"))),
        }
    }

    /// Stops the daemon: through the API, so it closes its repository
    /// cleanly on every operating system, and by killing it if it does not
    /// exit in time.
    pub async fn stop(&mut self) -> Result<(), KuboError> {
        if self.child.is_none() {
            return Ok(());
        }
        // Only this node is asked to shut down, never another one that
        // holds the port.
        if self.check_health().await.is_ok() {
            let _ = self.health.shutdown().await;
            if let Some(child) = self.child.as_mut() {
                if let Ok(result) = tokio::time::timeout(STOP_GRACE, child.wait()).await {
                    if result.is_ok() {
                        if let Some(g) = &mut self.managed {
                            g.reaped();
                        }
                    }
                    self.child = None;
                    return Ok(());
                }
            }
        }
        self.kill().await;
        Ok(())
    }

    async fn kill(&mut self) {
        if let Some(mut child) = self.child.take() {
            if child.kill().await.is_ok() {
                if let Some(g) = &mut self.managed {
                    g.reaped();
                }
            }
        }
    }

    /// Runs the node until `stop` turns true or its sender is dropped,
    /// restarting it with [`Backoff`] when it exits or stops answering, and
    /// reporting each change on `status`.
    pub async fn supervise(
        self,
        stop: watch::Receiver<bool>,
        status: watch::Sender<KuboStatus>,
    ) -> Result<(), KuboError> {
        self.supervise_checked(stop, status, || Ok(())).await
    }

    /// Check the service's saved state before each start, including restarts.
    pub async fn supervise_checked(
        mut self,
        mut stop: watch::Receiver<bool>,
        status: watch::Sender<KuboStatus>,
        check: impl Fn() -> Result<(), KuboError>,
    ) -> Result<(), KuboError> {
        let mut backoff = Backoff::default();
        while !*stop.borrow() {
            status.send_replace(KuboStatus::Starting);
            let ready = async {
                check()?;
                self.start().await?;
                if let Err(e) = check() {
                    self.stop().await?;
                    return Err(e);
                }
                Ok(())
            };
            let reason = match ready.await {
                Ok(()) => {
                    status.send_replace(KuboStatus::Running { peer_id: self.peer_id.clone() });
                    let started = Instant::now();
                    let Some(reason) = self.watch(&mut stop).await else { break };
                    if started.elapsed() >= STABLE_AFTER {
                        backoff.reset();
                    }
                    reason
                }
                Err(e) => e.to_string(),
            };
            let delay = backoff.next_delay();
            status.send_replace(KuboStatus::Restarting {
                attempt: backoff.attempts(),
                after_ms: u64::try_from(delay.as_millis()).unwrap_or(u64::MAX),
                reason,
            });
            tokio::select! {
                _ = stop_requested(&mut stop) => break,
                _ = tokio::time::sleep(delay) => {}
            }
        }
        let result = self.stop().await;
        status.send_replace(KuboStatus::Stopped);
        result
    }

    /// Waits while the node runs. Returns why it needs a restart, or `None`
    /// when a stop was asked.
    async fn watch(&mut self, stop: &mut watch::Receiver<bool>) -> Option<String> {
        enum Event {
            Stop,
            Exited(String),
            Tick,
        }
        let mut failures = 0;
        loop {
            let Some(child) = self.child.as_mut() else {
                return Some("the daemon is not running".into());
            };
            let event = tokio::select! {
                _ = stop_requested(stop) => Event::Stop,
                exit = child.wait() => Event::Exited(match exit {
                    Ok(status) => {
                        if let Some(g) = &mut self.managed { g.reaped(); }
                        status.to_string()
                    },
                    Err(e) => e.to_string(),
                }),
                _ = tokio::time::sleep(HEALTH_EVERY) => Event::Tick,
            };
            match event {
                Event::Stop => return None,
                Event::Exited(status) => {
                    self.child = None;
                    return Some(format!("the daemon exited: {status}"));
                }
                Event::Tick => match self.check_health().await {
                    Ok(()) => failures = 0,
                    Err(e) => {
                        failures += 1;
                        if failures >= HEALTH_FAILURES {
                            self.kill().await;
                            return Some(format!("the daemon stopped answering: {e}"));
                        }
                    }
                },
            }
        }
    }
}

/// Resolves when a stop is asked. A dropped sender counts as a stop, so the
/// node never outlives whatever owns it.
async fn stop_requested(stop: &mut watch::Receiver<bool>) {
    while !*stop.borrow_and_update() {
        if stop.changed().await.is_err() {
            return;
        }
    }
}

fn command(binary: &Path, repo: &Path) -> Command {
    let mut cmd = Command::new(binary);
    cmd.env("IPFS_PATH", repo).stdin(Stdio::null()).kill_on_drop(true);
    #[cfg(windows)]
    {
        // CREATE_NO_WINDOW: the service has no console, and a console
        // window flashing up for Kubo would confuse the person at the desk.
        cmd.creation_flags(0x0800_0000);
    }
    cmd
}

/// Runs a short `ipfs` command and returns its standard output.
async fn run(
    mut guard: Option<&mut managed::Managed>,
    binary: &Path,
    repo: &Path,
    args: &[&str],
) -> Result<String, KuboError> {
    let what = args.join(" ");
    let mut cmd = command(binary, repo);
    cmd.args(args).stdout(Stdio::piped()).stderr(Stdio::piped());
    if let Some(g) = guard.as_deref_mut() {
        g.started();
    }
    let out = tokio::time::timeout(Duration::from_secs(60), cmd.output())
        .await
        .map_err(|_| KuboError::Command { what: what.clone(), detail: "timed out".into() })?
        .map_err(|e| KuboError::Command { what: what.clone(), detail: e.to_string() })?;
    if let Some(g) = guard {
        g.reaped();
    }
    if !out.status.success() {
        let detail = format!("{}: {}", out.status, String::from_utf8_lossy(&out.stderr).trim());
        return Err(KuboError::Command { what, detail });
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Applies the settings and the RPC API's secret to the repository's config
/// file and returns the node's peer ID from it. The file is replaced in one
/// rename, so a crash mid-write cannot leave Kubo a half-written config. It
/// holds the node's private key and the secret, so on Unix it is 0600.
pub fn write_config(
    path: &Path,
    settings: &KuboSettings,
    version: KuboVersion,
    secret: &str,
) -> Result<String, KuboError> {
    let text = std::fs::read_to_string(path).map_err(io_err("reading the config"))?;
    let mut config: Value = serde_json::from_str(&text).map_err(|e| KuboError::Config(e.to_string()))?;
    let peer_id = get(&config, "Identity.PeerID")
        .and_then(Value::as_str)
        .ok_or_else(|| KuboError::Config("no Identity.PeerID".into()))?
        .to_string();
    apply_settings(&mut config, settings, version);
    authorize(&mut config, secret);
    let pretty = serde_json::to_string_pretty(&config).map_err(|e| KuboError::Config(e.to_string()))?;
    write_private(path, pretty.as_bytes()).map_err(io_err("writing the config"))?;
    Ok(peer_id)
}

fn valid_secret(secret: &str) -> bool {
    secret.len() == 64 && secret.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

/// The RPC API's secret, from `path`: 32 random bytes from the operating
/// system, as 64 hex digits. The first call makes it, and a file that
/// holds anything else is replaced with a new one. On Unix the file is
/// 0600, and a folder made for it 0700. Every caller of the API reads it
/// from there.
pub fn api_secret(path: &Path) -> Result<String, KuboError> {
    if let Ok(text) = std::fs::read_to_string(path) {
        let secret = text.trim();
        if valid_secret(secret) {
            keep_private(path);
            return Ok(secret.to_string());
        }
    }
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| KuboError::Io(format!("making the RPC API's secret: randomness: {e}")))?;
    let secret = data_encoding::HEXLOWER.encode(&bytes);
    if let Some(dir) = path.parent() {
        create_private_dir(dir).map_err(io_err("making the folder for the RPC API's secret"))?;
    }
    write_private(path, format!("{secret}\n").as_bytes()).map_err(io_err("writing the RPC API's secret"))?;
    Ok(secret)
}

/// Writes `bytes` to `path` through a file beside it, renamed over it. On
/// Unix the new file is 0600 from the moment it exists; on Windows it
/// takes its folder's permissions.
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let tmp = path.with_extension("6529-ai.tmp");
    let _ = std::fs::remove_file(&tmp);
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let written = opts.open(&tmp).and_then(|mut f| f.write_all(bytes).and_then(|()| f.sync_all()));
    if let Err(e) = written.and_then(|()| std::fs::rename(&tmp, path)) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

/// Makes `dir`, 0700 on Unix. A folder already there keeps its mode.
fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    if dir.is_dir() {
        return Ok(());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(dir)
    }
}

/// A secret file someone loosened by hand goes back to its owner only.
fn keep_private(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = std::fs::metadata(path) {
            if meta.permissions().mode() & 0o077 != 0 {
                let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
            }
        }
    }
    #[cfg(not(unix))]
    let _ = path;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake_kubo::TempDir;

    fn init_config() -> Value {
        json!({
            "Identity": { "PeerID": "12D3KooWTest", "PrivKey": "secret" },
            "Addresses": {
                "API": "/ip4/127.0.0.1/tcp/5001",
                "Gateway": "/ip4/127.0.0.1/tcp/8080",
                "Swarm": [
                    "/ip4/0.0.0.0/tcp/4001",
                    "/ip6/::/tcp/4001",
                    "/ip4/0.0.0.0/udp/4001/quic-v1",
                    "/ip4/0.0.0.0/udp/4001/quic-v1/webtransport",
                    "/ip6/::/udp/4001/webrtc-direct"
                ],
                "Announce": [], "AppendAnnounce": [], "NoAnnounce": []
            },
            "Datastore": { "StorageMax": "10GB", "StorageGCWatermark": 90 },
            "Experimental": { "StrategicProviding": true },
            "Routing": { "Type": "auto" }
        })
    }

    fn settings(reachability: Reachability) -> KuboSettings {
        KuboSettings {
            api_port: 45011,
            gateway_port: 45081,
            swarm_port: 4111,
            reachability,
            ..KuboSettings::new(Path::new("data"), 50_000_000_000)
        }
    }

    fn at<'a>(c: &'a Value, path: &str) -> &'a Value {
        get(c, path).unwrap_or_else(|| panic!("{path} missing"))
    }

    #[test]
    fn versions_parse() {
        assert_eq!(KuboVersion::parse("0.38.1\n"), Some(KuboVersion::new(0, 38, 1)));
        assert_eq!(KuboVersion::parse("v0.39.0-rc1"), Some(KuboVersion::new(0, 39, 0)));
        assert_eq!(KuboVersion::parse("0.40"), Some(KuboVersion::new(0, 40, 0)));
        assert_eq!(KuboVersion::parse("kubo"), None);
        assert!(KuboVersion::new(0, 38, 0) > KuboVersion::new(0, 37, 9));
    }

    #[test]
    fn behind_a_router_nothing_is_announced_and_the_api_stays_on_loopback() {
        let mut c = init_config();
        apply_settings(&mut c, &settings(Reachability::BehindRouter), KuboVersion::new(0, 38, 1));
        assert_eq!(at(&c, "Addresses.API"), "/ip4/127.0.0.1/tcp/45011");
        assert_eq!(at(&c, "Addresses.Gateway"), "/ip4/127.0.0.1/tcp/45081");
        assert_eq!(
            at(&c, "Addresses.Swarm"),
            &json!([
                "/ip4/0.0.0.0/tcp/4111",
                "/ip6/::/tcp/4111",
                "/ip4/0.0.0.0/udp/4111/quic-v1",
                "/ip4/0.0.0.0/udp/4111/quic-v1/webtransport",
                "/ip6/::/udp/4111/webrtc-direct"
            ])
        );
        assert_eq!(at(&c, "Datastore.StorageMax"), "50000000000B");
        assert_eq!(at(&c, "Provide.Enabled"), false);
        assert_eq!(at(&c, "Routing.Type"), "dhtclient");
        assert_eq!(at(&c, "Swarm.DisableNatPortMap"), true);
        assert_eq!(at(&c, "Swarm.RelayClient.Enabled"), false);
        assert_eq!(at(&c, "AutoNAT.ServiceMode"), "disabled");
        assert_eq!(at(&c, "AutoTLS.Enabled"), false);
        assert_eq!(at(&c, "Gateway.NoFetch"), true);
        assert_eq!(at(&c, "Import.UnixFSChunker"), "size-1048576");
        assert_eq!(at(&c, "Experimental.FilestoreEnabled"), true, "on unless the config turns it off");
        assert_eq!(at(&c, "Identity.PrivKey"), "secret");
        assert_eq!(at(&c, "Swarm.EnableHolePunching"), false);
        assert_eq!(at(&c, "Swarm.RelayService.Enabled"), false);
        assert_eq!(at(&c, "Discovery.MDNS.Enabled"), false);
        // The limits hold whether the node announces or not.
        assert_eq!(at(&c, "Swarm.ConnMgr.LowWater"), 20);
        assert_eq!(at(&c, "Swarm.ConnMgr.HighWater"), 40);
        assert_eq!(at(&c, "Swarm.ConnMgr.GracePeriod"), "1m");
        assert_eq!(at(&c, "Swarm.ResourceMgr.MaxMemory"), "1GB");
        let off = KuboSettings { filestore: false, ..settings(Reachability::BehindRouter) };
        apply_settings(&mut c, &off, KuboVersion::new(0, 38, 1));
        assert_eq!(at(&c, "Experimental.FilestoreEnabled"), false);
    }

    #[test]
    fn the_rpc_api_takes_the_services_secret_and_no_other() {
        let mut c = init_config();
        set(
            &mut c,
            "API.Authorizations",
            json!({ "by-hand": { "AuthSecret": "bearer:old", "AllowedPaths": ["/api/v0"] } }),
        );
        set(&mut c, "API.HTTPHeaders", json!({ "X-Kept": ["yes"] }));
        authorize(&mut c, "ab12");
        assert_eq!(
            at(&c, "API.Authorizations"),
            &json!({ "6529-ai": { "AuthSecret": "bearer:ab12", "AllowedPaths": ["/api/v0"] } }),
            "the hand-added entry is gone"
        );
        assert_eq!(at(&c, "API.HTTPHeaders.X-Kept"), &json!(["yes"]), "the rest of API stays");
    }

    #[test]
    fn the_secret_is_made_once_kept_private_and_replaced_when_garbled() {
        let dir = TempDir::new("secret");
        let path = dir.path().join("keys").join("kubo-api.secret");
        let first = api_secret(&path).unwrap();
        assert_eq!(first.len(), 64);
        assert!(first.bytes().all(|b| b.is_ascii_hexdigit()), "{first}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), format!("{first}\n"));
        assert_eq!(api_secret(&path).unwrap(), first, "kept across starts");
        let other = api_secret(&dir.path().join("other.secret")).unwrap();
        assert_ne!(other, first, "each one is drawn anew");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&path), 0o600, "only its owner reads it");
            assert_eq!(mode(path.parent().unwrap()), 0o700);
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
            assert_eq!(api_secret(&path).unwrap(), first);
            assert_eq!(mode(&path), 0o600, "a loosened file is tightened again");
        }
        std::fs::write(&path, "not a secret\n").unwrap();
        let fresh = api_secret(&path).unwrap();
        assert!(fresh != first && fresh.len() == 64, "{fresh}");
        assert!(!path.with_extension("6529-ai.tmp").exists());
    }

    #[test]
    fn with_a_public_address_pins_are_announced() {
        let mut c = init_config();
        let public = Reachability::Public { announce: vec!["/ip4/198.51.100.9/tcp/4111".into()] };
        apply_settings(&mut c, &settings(public), KuboVersion::new(0, 38, 1));
        assert_eq!(at(&c, "Provide.Enabled"), true);
        assert_eq!(at(&c, "Provide.Strategy"), "roots");
        // Announcing needs no DHT server, and no lookups to HTTP routers.
        assert_eq!(at(&c, "Routing.Type"), "dhtclient");
        assert_eq!(at(&c, "AutoTLS.Enabled"), false, "no public DNS name or certificate for this machine");
        assert_eq!(at(&c, "AutoNAT.ServiceMode"), "disabled");
        assert_eq!(at(&c, "Addresses.Announce"), &json!(["/ip4/198.51.100.9/tcp/4111"]));
        let no_announce = at(&c, "Addresses.NoAnnounce").as_array().unwrap();
        assert!(no_announce.contains(&json!("/ip4/192.168.0.0/ipcidr/16")));
        assert_eq!(at(&c, "Swarm.AddrFilters"), at(&c, "Addresses.NoAnnounce"));
        // A server that names its addresses needs no relay.
        assert_eq!(at(&c, "Swarm.RelayClient.Enabled"), false);
        assert_eq!(at(&c, "Swarm.EnableHolePunching"), false);
        assert_eq!(at(&c, "Swarm.RelayService.Enabled"), false, "it relays for nobody");

        // Moving the machine home again clears what the server set.
        apply_settings(&mut c, &settings(Reachability::BehindRouter), KuboVersion::new(0, 38, 1));
        assert_eq!(at(&c, "Addresses.Announce"), &json!([]));
        assert_eq!(at(&c, "Addresses.NoAnnounce"), &json!([]));
        assert_eq!(at(&c, "Provide.Enabled"), false);
    }

    #[test]
    fn announcing_without_named_addresses_reaches_out_through_a_relay() {
        let mut c = init_config();
        apply_settings(&mut c, &settings(Reachability::Public { announce: vec![] }), KuboVersion::new(0, 43, 1));
        assert_eq!(at(&c, "Provide.Enabled"), true);
        assert_eq!(at(&c, "Addresses.Announce"), &json!([]), "Kubo detects its addresses");
        assert_eq!(at(&c, "Swarm.RelayClient.Enabled"), true);
        assert_eq!(at(&c, "Swarm.EnableHolePunching"), true);
        // Still no port opened on the router, and no relaying for others.
        assert_eq!(at(&c, "Swarm.DisableNatPortMap"), true);
        assert_eq!(at(&c, "Swarm.RelayService.Enabled"), false);
        assert_eq!(at(&c, "AutoTLS.Enabled"), false);
        // Its private and loopback addresses stay out of what it announces:
        // Kubo 0.43.1 listed [::1] beside the public address without it.
        let no = at(&c, "Addresses.NoAnnounce").as_array().unwrap();
        assert!(no.contains(&json!("/ip4/10.0.0.0/ipcidr/8")) && no.contains(&json!("/ip6/::1/ipcidr/128")));

        // Announcing off again turns the relay off too.
        apply_settings(&mut c, &settings(Reachability::BehindRouter), KuboVersion::new(0, 43, 1));
        assert_eq!(at(&c, "Swarm.RelayClient.Enabled"), false);
        assert_eq!(at(&c, "Provide.Enabled"), false);
    }

    #[test]
    fn older_releases_get_their_own_providing_keys() {
        let mut c = init_config();
        apply_settings(&mut c, &settings(Reachability::BehindRouter), KuboVersion::new(0, 36, 0));
        assert_eq!(at(&c, "Provider.Enabled"), false);
        assert_eq!(at(&c, "Reprovider.Interval"), "0");
        assert!(get(&c, "Experimental.StrategicProviding").is_none());
        assert!(get(&c, "Provide").is_none());

        let mut c = init_config();
        apply_settings(&mut c, &settings(Reachability::BehindRouter), KuboVersion::new(0, 30, 0));
        assert_eq!(at(&c, "Experimental.StrategicProviding"), true);
        assert!(get(&c, "Provider").is_none());

        let mut c = init_config();
        let public = Reachability::Public { announce: vec![] };
        apply_settings(&mut c, &settings(public), KuboVersion::new(0, 30, 0));
        assert_eq!(at(&c, "Experimental.StrategicProviding"), false);
        assert_eq!(at(&c, "Reprovider.Strategy"), "roots");
    }

    #[test]
    fn the_config_file_is_rewritten_in_place() {
        let dir = TempDir::new("config");
        let path = dir.path().join("config");
        std::fs::write(&path, init_config().to_string()).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        let s = settings(Reachability::BehindRouter);
        let peer = write_config(&path, &s, KuboVersion::new(0, 38, 1), "cafe").unwrap();
        assert_eq!(peer, "12D3KooWTest");
        let back: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(at(&back, "Addresses.API"), "/ip4/127.0.0.1/tcp/45011");
        assert_eq!(at(&back, "API.Authorizations.6529-ai.AuthSecret"), "bearer:cafe");
        assert!(!path.with_extension("6529-ai.tmp").exists());
        #[cfg(unix)]
        {
            // It holds the node's private key and the RPC API's secret.
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }

        std::fs::write(&path, "{}").unwrap();
        assert!(matches!(write_config(&path, &s, KuboVersion::new(0, 38, 1), "cafe"), Err(KuboError::Config(_))));
    }

    #[test]
    fn the_binary_is_found_on_the_path_or_where_configured() {
        let dir = TempDir::new("path");
        let empty = TempDir::new("path-empty");
        let exe = dir.path().join(BINARY_NAME);
        std::fs::write(&exe, b"").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let path = std::env::join_paths([empty.path(), dir.path()]).unwrap();
        assert_eq!(find_in_path(Some(&path), BINARY_NAME), Some(exe.clone()));
        assert_eq!(find_in_path(Some(empty.path().as_os_str()), BINARY_NAME), None);
        assert_eq!(find_ipfs(Some(&exe)), Ok(exe.clone()));
        assert!(matches!(find_ipfs(Some(&empty.path().join(BINARY_NAME))), Err(KuboError::NotFound(_))));
    }

    #[test]
    fn backoff_doubles_up_to_its_cap_and_resets() {
        let mut b = Backoff::new(Duration::from_secs(1), Duration::from_secs(10));
        let delays: Vec<u64> = (0..6).map(|_| b.next_delay().as_secs()).collect();
        assert_eq!(delays, [1, 2, 4, 8, 10, 10]);
        b.reset();
        assert_eq!(b.next_delay(), Duration::from_secs(1));
    }

    #[test]
    fn serving_reports_the_loopback_gateway() {
        let s = settings(Reachability::BehindRouter);
        let serving = Serving { gateway: s.gateway_addr(), local_content_only: true };
        let cid = crate::proof::cid_for(crate::proof::RAW, b"x");
        assert_eq!(serving.url_for(&cid), format!("http://127.0.0.1:45081/ipfs/{cid}"));
        assert_eq!(s.api_addr().to_string(), "127.0.0.1:45011");
    }

    #[tokio::test]
    async fn a_missing_binary_stops_prepare() {
        let dir = TempDir::new("missing");
        let s = KuboSettings { binary: Some(dir.path().join("no-ipfs")), ..KuboSettings::new(dir.path(), 1 << 30) };
        assert!(matches!(Kubo::prepare(s).await, Err(KuboError::NotFound(_))));
    }

    fn free_port() -> u16 {
        std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
    }

    /// The stand-in `ipfs` from `examples/fake_ipfs.rs`, which `cargo test`
    /// builds next to the test binary's folder.
    fn fake_ipfs() -> PathBuf {
        let exe = std::env::current_exe().unwrap();
        let target = exe.parent().and_then(Path::parent).unwrap();
        let path = target.join("examples").join(if cfg!(windows) { "fake_ipfs.exe" } else { "fake_ipfs" });
        assert!(path.is_file(), "{} is missing; `cargo test` builds it", path.display());
        path
    }

    pub(super) fn fake_settings(dir: &TempDir) -> KuboSettings {
        KuboSettings {
            binary: Some(fake_ipfs()),
            api_port: free_port(),
            gateway_port: free_port(),
            swarm_port: free_port(),
            log_file: None,
            start_timeout: Duration::from_secs(20),
            ..KuboSettings::new(dir.path(), 1 << 30)
        }
    }

    fn starts(repo: &Path) -> usize {
        std::fs::read_to_string(repo.join("starts")).map(|s| s.lines().count()).unwrap_or(0)
    }

    #[tokio::test]
    async fn managed_start_requires_a_dedicated_store_on_every_restart() {
        let dir = TempDir::new("managed");
        let s = fake_settings(&dir);
        let data = dir.path();
        let mut node = Kubo::prepare_managed(s.clone(), data).await.unwrap();
        let list = data.join("db/pins.json");
        assert!(list.is_file());
        assert!(Kubo::prepare_managed(s.clone(), data).await.is_err());
        let config = s.repo.join("config");
        let original = std::fs::read(&config).unwrap();
        let mut changed: Value = serde_json::from_slice(&original).unwrap();
        changed["Identity"]["PeerID"] = json!("other");
        std::fs::write(&config, changed.to_string()).unwrap();
        assert!(matches!(node.start().await, Err(KuboError::Config(_))));
        assert_eq!(starts(&s.repo), 0);
        drop(node);
        for field in ["API.Authorizations.other", "Datastore.Spec", "API.Authorizations"] {
            let mut changed: Value = serde_json::from_slice(&original).unwrap();
            set(&mut changed, field, json!({}));
            let bytes = serde_json::to_vec(&changed).unwrap();
            std::fs::write(&config, &bytes).unwrap();
            assert!(Kubo::prepare_managed(s.clone(), data).await.is_err());
            assert!(std::fs::read(&config).unwrap() == bytes);
        }
        std::fs::write(&config, &original).unwrap();
        std::fs::remove_file(&s.secret_file).unwrap();
        assert!(Kubo::prepare_managed(s.clone(), data).await.is_err());
        assert!(!s.secret_file.exists());
        let mut outside = s;
        outside.repo = data.join("other");
        assert!(Kubo::prepare_managed(outside, data).await.is_err());
    }

    const INVENTORIES: [&str; 7] =
        ["has-pins", "direct", "api", "other-block", "bad-directory", "inventory-error", "unknown"];
    const MISSING: &str = "the IPFS pin list is missing. Restore db/pins.json before starting IPFS";
    const CORRUPT: &str = "cannot read the IPFS pin list. Restore db/pins.json before starting IPFS";
    const BUSY: &str = "another service holds the IPFS data folder";

    fn refused_inventory(flag: &str) -> &'static str {
        if flag == "api" {
            "cannot check pins while the IPFS repository has a running node"
        } else {
            MISSING
        }
    }

    async fn expect_refusal(s: &KuboSettings, data: &Path, expected: &str) {
        match Kubo::prepare_managed(s.clone(), data).await {
            Err(KuboError::Config(reason)) => assert_eq!(reason, expected),
            Err(other) => panic!("expected {expected}, got {other}"),
            Ok(_) => panic!("expected {expected}"),
        }
    }

    #[tokio::test]
    async fn missing_lists_refuse_each_nonempty_or_unknown_inventory() {
        for flag in INVENTORIES {
            let dir = TempDir::new(flag);
            let s = fake_settings(&dir);
            drop(Kubo::prepare(s.clone()).await.unwrap());
            std::fs::write(s.repo.join(flag), "").unwrap();
            let reason = refused_inventory(flag);
            expect_refusal(&s, dir.path(), reason).await;
            assert!(!dir.path().join("db/pins.json").exists(), "{flag}");
            assert_eq!(starts(&s.repo), 0);
        }
    }

    #[tokio::test]
    async fn only_an_empty_inventory_recovers_a_missing_list() {
        let dir = TempDir::new("old-pins");
        let s = fake_settings(&dir);
        let data = dir.path();
        let list = data.join("db/pins.json");
        drop(Kubo::prepare(s.clone()).await.unwrap());
        let mut node = Kubo::prepare_managed(s.clone(), data).await.unwrap();
        assert!(crate::pins::PinList::read_existing(&list).unwrap().records().is_empty());
        std::fs::write(&list, "{").unwrap();
        assert!(matches!(node.start().await, Err(KuboError::Config(reason)) if reason == CORRUPT));
        assert_eq!(starts(&s.repo), 0);
        drop(node);
        expect_refusal(&s, data, CORRUPT).await;
        assert_eq!(std::fs::read_to_string(&list).unwrap(), "{");
        std::fs::remove_file(&list).unwrap();
        std::fs::create_dir(&list).unwrap();
        expect_refusal(&s, data, "the IPFS data folder contains a link or an unexpected file type").await;
    }

    /// Reopen the very same store after each refusal. Every attempt must
    /// reach the inventory check, including the one just before recovery.
    #[tokio::test]
    async fn the_service_lock_releases_after_each_failed_inventory_and_each_owner() {
        let dir = TempDir::new("reopen");
        let s = fake_settings(&dir);
        let data = dir.path();
        drop(Kubo::prepare(s.clone()).await.unwrap());
        for flag in INVENTORIES {
            let path = s.repo.join(flag);
            std::fs::write(&path, "").unwrap();
            let reason = refused_inventory(flag);
            expect_refusal(&s, data, reason).await;
            assert!(!data.join("db/pins.json").exists());
            std::fs::remove_file(path).unwrap();
        }
        for _ in 0..3 {
            let node = Kubo::prepare_managed(s.clone(), data).await.unwrap();
            expect_refusal(&s, data, BUSY).await;
            drop(node);
        }
        assert_eq!(starts(&s.repo), 0);
    }

    /// The helper stays alive after exec. It must not keep the lock
    /// when the owner's handle closes.
    #[tokio::test]
    async fn a_running_helper_does_not_hold_the_service_lock() {
        let dir = TempDir::new("helper-lock");
        let s = fake_settings(&dir);
        let data = dir.path();
        let node = Kubo::prepare_managed(s.clone(), data).await.unwrap();
        let mut child = command(&node.binary, &s.repo).arg("wait-for-eof").stdin(Stdio::piped()).spawn().unwrap();
        let stdin = child.stdin.take();
        // Reap the helper before reporting any failure. Dropping the pipe
        // also ends the helper if this test unwinds.
        let probe = async {
            let deadline = Instant::now() + Duration::from_secs(10);
            while !s.repo.join("waiting").exists() {
                if child.try_wait()?.is_some() || Instant::now() >= deadline {
                    return Err(std::io::Error::other("the lock helper did not start"));
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            let file = std::fs::File::options().read(true).write(true).open(data.join("ipfs-service.lock"))?;
            if !matches!(file.try_lock(), Err(std::fs::TryLockError::WouldBlock)) {
                return Err(std::io::Error::other("expected the live owner to hold the lock"));
            }
            drop(node);
            file.try_lock().map_err(std::io::Error::from)?;
            if child.try_wait()?.is_some() {
                return Err(std::io::Error::other("the helper exited before the check"));
            }
            Ok(())
        }
        .await;
        drop(stdin);
        let status = match tokio::time::timeout(Duration::from_secs(10), child.wait()).await {
            Ok(Ok(status)) => status,
            _ => {
                let _ = child.start_kill();
                child.wait().await.unwrap();
                panic!("the lock helper did not exit on EOF");
            }
        };
        probe.unwrap();
        assert!(status.success());
        assert_eq!(starts(&s.repo), 0);
    }

    #[tokio::test]
    async fn prepare_inits_once_then_start_and_stop_a_daemon() {
        let dir = TempDir::new("fake-daemon");
        let s = fake_settings(&dir);
        let api = s.api_port;
        let mut kubo = Kubo::prepare(s.clone()).await.unwrap();
        assert_eq!(kubo.version(), KuboVersion::new(0, 38, 1));
        let config: Value = serde_json::from_str(&std::fs::read_to_string(s.repo.join("config")).unwrap()).unwrap();
        assert_eq!(at(&config, "Addresses.API"), &json!(format!("/ip4/127.0.0.1/tcp/{api}")));
        // The secret in the data folder is the one in Kubo's config.
        assert_eq!(s.secret_file, dir.path().join("keys").join("kubo-api.secret"));
        let secret = std::fs::read_to_string(&s.secret_file).unwrap().trim().to_string();
        assert_eq!(at(&config, "API.Authorizations.6529-ai.AuthSecret"), &json!(format!("bearer:{secret}")));

        kubo.start().await.unwrap();
        assert!(kubo.is_running());
        kubo.check_health().await.unwrap();
        assert_eq!(kubo.client().version().await.unwrap(), "0.38.1");
        // The stand-in daemon checks the credential as Kubo does.
        let stranger = KuboClient::new(s.api_addr());
        assert!(stranger.peer_id().await.unwrap_err().is_unauthorized());
        assert!(stranger.clone().with_secret("guess").shutdown().await.unwrap_err().is_unauthorized());
        assert!(kubo.is_running(), "a shutdown without the secret does nothing");
        kubo.stop().await.unwrap();
        assert!(!kubo.is_running());
        assert!(kubo.check_health().await.is_err());

        // A second prepare keeps the repository, its identity and the secret.
        let again = Kubo::prepare(s.clone()).await.unwrap();
        assert_eq!(again.peer_id(), kubo.peer_id());
        assert_eq!(std::fs::read_to_string(&s.secret_file).unwrap().trim(), secret);
    }

    #[tokio::test]
    async fn a_kubo_that_answers_without_the_secret_is_stopped() {
        // The stand-in ignores API.Authorizations when its repository holds
        // `ignore-auth`, as a Kubo release that doesn't read it would.
        let dir = TempDir::new("fake-unguarded");
        let s = fake_settings(&dir);
        let mut kubo = Kubo::prepare(s.clone()).await.unwrap();
        std::fs::write(s.repo.join("ignore-auth"), b"").unwrap();
        let e = kubo.start().await.unwrap_err();
        assert_eq!(e, KuboError::Unguarded("0.38.1".into()));
        assert!(e.to_string().contains("API.Authorizations"), "{e}");
        assert!(!kubo.is_running(), "it was stopped");
        assert!(KuboClient::new(s.api_addr()).peer_id().await.is_err(), "nothing answers on the API's port");
    }

    #[tokio::test]
    async fn the_supervisor_restarts_a_crashed_daemon_and_stops_it() {
        let dir = TempDir::new("fake-supervised");
        let s = fake_settings(&dir);
        let repo = s.repo.clone();
        let kubo = Kubo::prepare(s).await.unwrap();
        std::fs::write(repo.join("crash-once"), b"").unwrap();

        let (stop_tx, stop_rx) = watch::channel(false);
        let (status_tx, mut status_rx) = watch::channel(KuboStatus::Stopped);
        let task = tokio::spawn(kubo.supervise(stop_rx, status_tx));
        let mut seen = Vec::new();
        tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                let now = status_rx.borrow_and_update().clone();
                let restarted = matches!(now, KuboStatus::Running { .. }) && starts(&repo) == 2;
                seen.push(now);
                if restarted {
                    break;
                }
                status_rx.changed().await.unwrap();
            }
        })
        .await
        .unwrap_or_else(|_| panic!("no restart; saw {seen:?}"));
        assert!(seen.iter().any(|s| matches!(s, KuboStatus::Restarting { attempt: 1, .. })), "{seen:?}");

        stop_tx.send(true).unwrap();
        task.await.unwrap().unwrap();
        assert_eq!(*status_rx.borrow(), KuboStatus::Stopped);
    }

    #[tokio::test]
    async fn supervised_start_waits_for_the_saved_list() {
        let dir = TempDir::new("supervised-list");
        let settings = fake_settings(&dir);
        let kubo = Kubo::prepare_managed(settings.clone(), dir.path()).await.unwrap();
        let list = dir.path().join("db/pins.json");
        let pinner = crate::Pinner::open(kubo.client().clone(), 10_000, Some(list.clone())).unwrap();
        std::fs::remove_file(&list).unwrap();
        let (stop_tx, stop_rx) = watch::channel(false);
        let (status_tx, mut status_rx) = watch::channel(KuboStatus::Stopped);
        let task = tokio::spawn(kubo.supervise_checked(stop_rx, status_tx, move || {
            pinner.check_saved_list().map_err(|e| KuboError::Config(e.to_string()))
        }));
        tokio::time::timeout(Duration::from_secs(30), async {
            status_rx.wait_for(|s| matches!(s, KuboStatus::Restarting { .. })).await.unwrap();
            assert_eq!(starts(&settings.repo), 0);
            crate::pins::PinList::default().save(&list).unwrap();
            status_rx.wait_for(|s| matches!(s, KuboStatus::Running { .. })).await.unwrap();
        })
        .await
        .unwrap();
        stop_tx.send(true).unwrap();
        task.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn another_node_on_the_api_port_is_noticed() {
        let other = crate::fake_kubo::FakeKubo::start().await;
        let dir = TempDir::new("fake-wrong-node");
        let mut s = fake_settings(&dir);
        s.api_port = other.addr().port();
        let mut kubo = Kubo::prepare(s).await.unwrap();
        assert!(matches!(kubo.check_health().await, Err(KuboError::WrongNode { .. })));
        // Nothing of ours runs, so stopping must not touch the other node.
        kubo.stop().await.unwrap();
        assert!(other.requests().iter().all(|r| r.path != "/api/v0/shutdown"));
    }

    /// Needs a real Kubo: an `ipfs` binary on the PATH. Run with
    /// `cargo test -p ai-storage -- --ignored`.
    #[tokio::test]
    #[ignore = "needs Kubo (`ipfs`) on the PATH"]
    async fn a_real_kubo_starts_pins_proves_and_stops() {
        let dir = TempDir::new("real-kubo");
        let mut s = KuboSettings::new(dir.path(), 1 << 30);
        s.api_port = free_port();
        s.gateway_port = free_port();
        s.swarm_port = free_port();
        drop(Kubo::prepare(s.clone()).await.unwrap());
        let list = dir.path().join("db/pins.json");
        let mut kubo = Kubo::prepare_managed(s.clone(), dir.path()).await.unwrap();
        assert!(list.is_file());
        kubo.start().await.unwrap();
        kubo.check_health().await.unwrap();

        let client = kubo.client().clone();
        let initial = crate::rpc::INITIAL_DIR.parse().unwrap();
        assert!(client.is_pinned(&initial).await.unwrap());
        assert_eq!(client.block_get(&initial, true).await.unwrap(), [0x0a, 0x02, 0x08, 0x01]);
        let pinner = crate::Pinner::open(client.clone(), 10_000, Some(list.clone())).unwrap();
        assert!(pinner.drift().await.unwrap().unlisted.is_empty());
        pinner.unpin_unlisted(&initial).await.unwrap();
        assert!(client.is_pinned(&initial).await.unwrap());
        let data: Vec<u8> = (0..3_000_000u32).map(|i| (i % 251) as u8).collect();
        let added = client.add("test.bin", &data, true).await.unwrap();
        assert!(client.is_pinned(&added.cid).await.unwrap());
        assert!(client.storage_used().await.unwrap() > 0);

        let host = crate::rpc::KuboBlocks::offline(client.clone());
        let challenge = crate::proof::Challenge::new(added.cid, [7; 32]);
        let answer = crate::proof::answer(&challenge, &host).await.unwrap();
        let verdict = crate::proof::verify(&challenge, &answer, Duration::from_millis(1), &host).await.unwrap();
        assert_eq!(verdict, crate::proof::Verdict::Held);

        kubo.stop().await.unwrap();
        assert!(!kubo.is_running());
        drop(kubo);

        // The pin went straight to Kubo, so the service has no record of it.
        std::fs::remove_file(&list).unwrap();
        assert!(Kubo::prepare_managed(s.clone(), dir.path()).await.is_err());
        assert!(!list.exists());
        let mut prior = Kubo::prepare(s).await.unwrap();
        prior.start().await.unwrap();
        assert!(prior.client().is_pinned(&added.cid).await.unwrap());
        prior.stop().await.unwrap();
    }

    /// Needs a real Kubo, like the test above. A file in the data folder,
    /// beside the repository as a registry file is, goes in by reference:
    /// Kubo gives it the CID that hashing it alone gave, stores far less
    /// than the file, serves it back, and fails a read once the file
    /// changes.
    #[tokio::test]
    #[ignore = "needs Kubo (`ipfs`) on the PATH"]
    async fn a_real_kubo_adds_a_file_by_reference() {
        use crate::rpc::{AddMode, RpcError};
        let dir = TempDir::new("real-kubo-filestore");
        let mut s = KuboSettings::new(dir.path(), 1 << 30);
        s.filestore = true;
        s.api_port = free_port();
        s.gateway_port = free_port();
        s.swarm_port = free_port();
        let mut kubo = Kubo::prepare(s).await.unwrap();
        kubo.start().await.unwrap();
        let client = kubo.client().clone();

        let folder = dir.path().join("registry").join("m");
        std::fs::create_dir_all(&folder).unwrap();
        let path = std::path::absolute(folder.join("m.bin")).unwrap();
        // 20 MiB, each 1 MiB chunk unlike the others.
        let data: Vec<u8> = (0..20u32 << 20).map(|i| (i % 251) as u8).collect();
        std::fs::write(&path, &data).unwrap();
        let len = data.len() as u64;
        let open = || async { tokio::fs::File::open(&path).await.unwrap() };
        let wait = Duration::from_secs(120);
        let before = client.storage_used().await.unwrap();

        let hashed = client.add_from_disk(open().await, len, &path, 174, AddMode::HashOnly, wait).await.unwrap();
        let added = client.add_from_disk(open().await, len, &path, 174, AddMode::Reference, wait).await.unwrap();
        assert_eq!(added.cid, hashed.cid);
        assert_eq!(added.cid.codec(), crate::proof::DAG_PB);
        client.pin_add(&added.cid, wait).await.unwrap();
        let grew = client.storage_used().await.unwrap().saturating_sub(before);
        assert!(grew < 4 << 20, "Kubo stored {grew} bytes for a file of 20 MiB");

        let read = |cid| {
            let client = client.clone();
            async move {
                let mut cat = client.cat(&cid).await?;
                let mut back = Vec::new();
                while let Some(chunk) = cat.chunk().await? {
                    back.extend_from_slice(&chunk);
                }
                Ok::<_, RpcError>(back)
            }
        };
        assert!(read(added.cid).await.unwrap() == data, "the file comes back whole");
        let mut changed = data.clone();
        changed[5] ^= 1;
        std::fs::write(&path, &changed).unwrap();
        assert!(read(added.cid).await.is_err(), "a changed file no longer reads");

        kubo.stop().await.unwrap();
    }

    /// Needs a real Kubo, like the test above.
    #[tokio::test]
    #[ignore = "needs Kubo (`ipfs`) on the PATH"]
    async fn a_real_kubo_is_supervised_and_stopped() {
        let dir = TempDir::new("real-kubo-supervised");
        let mut s = KuboSettings::new(dir.path(), 1 << 30);
        s.api_port = free_port();
        s.gateway_port = free_port();
        s.swarm_port = free_port();
        let kubo = Kubo::prepare(s).await.unwrap();
        let (stop_tx, stop_rx) = watch::channel(false);
        let (status_tx, mut status_rx) = watch::channel(KuboStatus::Stopped);
        let task = tokio::spawn(kubo.supervise(stop_rx, status_tx));
        tokio::time::timeout(Duration::from_secs(120), async {
            while !matches!(*status_rx.borrow_and_update(), KuboStatus::Running { .. }) {
                status_rx.changed().await.unwrap();
            }
        })
        .await
        .unwrap();
        stop_tx.send(true).unwrap();
        task.await.unwrap().unwrap();
        assert_eq!(*status_rx.borrow(), KuboStatus::Stopped);
    }
}
