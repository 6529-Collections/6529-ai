//! The Tor client in ai-net: Arti, embedded, with its own state folder.
//!
//! [`Tor`] owns an Arti client. [`TorTransport`] is a libp2p transport over
//! it: it dials `/onion3` addresses as Tor streams and listens on an onion
//! service hosted by the same client. Over Tor the libp2p stack is TCP's,
//! Noise and yamux over the Tor stream; QUIC is direct only.
//!
//! [`OnionService`] is a hosted onion service as a handle: its state, and a
//! rebuild in place on the same keys.
//!
//! The pattern is `libp2p-community-tor` 0.4.1, which targets libp2p 0.53
//! and Arti 0.24 and is too old to use; none of its code is used here.

mod service;
mod transport;

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use arti_client::config::TorClientConfigBuilder;
pub use arti_client::DataStream;
use arti_client::{BootstrapBehavior, TorClient};

pub use service::{OnionService, OnionState, OnionStatus};
pub use transport::{TorTransport, INBOUND_UPGRADE_TIMEOUT, ONION_CONNECT_WAIT, TOR_UPGRADE_TIMEOUT};

/// The async runtime Arti runs on: tokio with rustls.
pub type TorRuntime = tor_rtcompat::tokio::TokioRustlsRuntime;

/// Errors of the Tor client and transport.
#[derive(Debug)]
pub enum TorError {
    /// Arti failed (bootstrap, circuit, stream).
    Arti(arti_client::Error),
    /// The settings could not be turned into an Arti configuration.
    Config(String),
    /// An onion service could not be launched or a stream not accepted.
    OnionService(String),
    /// The multiaddr cannot be reached through Tor.
    Address(String),
    /// I/O outside Arti (no tokio runtime, for instance).
    Io(std::io::Error),
}

impl fmt::Display for TorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TorError::Arti(e) => write!(f, "tor: {e}"),
            TorError::Config(e) => write!(f, "tor configuration: {e}"),
            TorError::OnionService(e) => write!(f, "onion service: {e}"),
            TorError::Address(e) => write!(f, "address not reachable over tor: {e}"),
            TorError::Io(e) => write!(f, "tor i/o: {e}"),
        }
    }
}

impl std::error::Error for TorError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            TorError::Arti(e) => Some(e),
            TorError::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<arti_client::Error> for TorError {
    fn from(e: arti_client::Error) -> Self {
        TorError::Arti(e)
    }
}

/// Where Arti keeps its state, and how it builds onion-service circuits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TorSettings {
    /// Persistent state: guards, and the onion service's key. Kept between
    /// runs, so the onion address stays the same.
    pub state_dir: PathBuf,
    /// Directory cache.
    pub cache_dir: PathBuf,
    /// Skip Arti's file-permission checks on the folders. Only for tests on
    /// shared temporary folders.
    pub trust_all_file_permissions: bool,
    /// Full vanguards (Arti's `vanguards.mode = "full"`): onion-service
    /// circuits pinned through two layers of chosen relays, against an
    /// attacker who looks for the service's guard. Arti's default is lite.
    pub full_vanguards: bool,
    /// The folder Arti's permission check starts at, the data folder: it
    /// and everything below it must be this user's own and closed to other
    /// users; the folders above it are not checked. None: every folder up
    /// to the root is, Arti's default.
    pub checked_from: Option<PathBuf>,
}

impl TorSettings {
    /// Settings with state and cache under `dir`.
    pub fn in_dir(dir: impl Into<PathBuf>) -> Self {
        let dir = dir.into();
        Self {
            state_dir: dir.join("state"),
            cache_dir: dir.join("cache"),
            trust_all_file_permissions: false,
            full_vanguards: false,
            checked_from: None,
        }
    }

    /// The same settings, with Arti's permission check starting at
    /// `data_dir` ([`TorSettings::checked_from`]).
    #[must_use]
    pub fn checked_from(mut self, data_dir: impl Into<PathBuf>) -> Self {
        self.checked_from = Some(data_dir.into());
        self
    }

    /// Arti's configuration.
    ///
    /// # Errors
    ///
    /// What Arti refuses.
    pub fn arti_config(&self) -> Result<arti_client::TorClientConfig, TorError> {
        let mut b = TorClientConfigBuilder::from_directories(&self.state_dir, &self.cache_dir);
        if self.full_vanguards {
            b.vanguards().mode(tor_config::ExplicitOrAuto::Explicit(tor_guardmgr::VanguardMode::Full));
        }
        if self.trust_all_file_permissions {
            b.storage().permissions().dangerously_trust_everyone();
        } else if let Some(above) = self.checked_from.as_deref().and_then(unchecked_above) {
            b.storage().permissions().ignore_prefix(above);
        }
        b.build().map_err(|e| TorError::Config(e.to_string()))
    }
}

/// The folder above the data folder: Arti's permission check leaves it and
/// every folder above it unchecked. None when there is none, or it doesn't
/// exist, since the check needs to resolve it.
fn unchecked_above(checked_from: &Path) -> Option<PathBuf> {
    let parent = checked_from.parent()?;
    (!parent.as_os_str().is_empty() && parent.is_dir()).then(|| parent.to_path_buf())
}

type Client = Arc<TorClient<TorRuntime>>;

/// The embedded Tor client. Cheap to clone; clones share the Arti client,
/// its directory and its guards.
#[derive(Clone)]
pub struct Tor {
    client: Client,
    settings: Arc<TorSettings>,
}

impl fmt::Debug for Tor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Tor").field("state_dir", &self.settings.state_dir).finish_non_exhaustive()
    }
}

impl Tor {
    /// Creates the client without connecting. It bootstraps on first use,
    /// or when [`Tor::bootstrap`] is called. Must run inside a tokio
    /// runtime.
    ///
    /// Arti's TLS needs a process-level rustls crypto provider. If the
    /// program has not installed one, this installs aws-lc-rs, Arti's
    /// recommendation.
    ///
    /// # Errors
    ///
    /// The settings are not a valid Arti configuration; Arti refused a
    /// folder; no tokio runtime.
    pub fn new(settings: &TorSettings) -> Result<Self, TorError> {
        install_crypto_provider();
        let config = settings.arti_config()?;
        let runtime = TorRuntime::current().map_err(TorError::Io)?;
        let client = TorClient::with_runtime(runtime)
            .config(config)
            .bootstrap_behavior(BootstrapBehavior::OnDemand)
            .create_unbootstrapped()?;
        Ok(Self { client, settings: Arc::new(settings.clone()) })
    }

    /// Connects to the Tor network: downloads the directory and builds
    /// circuits. A first start took 9 to 28 s in the live test's runs.
    ///
    /// # Errors
    ///
    /// Arti's.
    pub async fn bootstrap(&self) -> Result<(), TorError> {
        Ok(self.client.bootstrap().await?)
    }

    /// Whether the client has enough directory information to build
    /// circuits.
    pub fn is_ready(&self) -> bool {
        self.client.bootstrap_status().ready_for_traffic()
    }

    /// Bootstrap progress in words: a percentage, what Arti is doing, and
    /// what blocks it if anything.
    pub fn progress(&self) -> String {
        self.client.bootstrap_status().to_string()
    }

    /// Arti's bootstrap as a whole percentage, 0 to 100.
    pub fn percent(&self) -> u8 {
        let f = self.client.bootstrap_status().as_frac();
        if f.is_finite() {
            (f.clamp(0.0, 1.0) * 100.0).round() as u8
        } else {
            0
        }
    }

    /// What Arti thinks holds it up, in its words, if it thinks something
    /// does: no relay reachable, connections filtered, or a clock that
    /// looks wrong to the relays.
    pub fn blocked(&self) -> Option<String> {
        self.client.bootstrap_status().blocked().map(|b| b.to_string())
    }

    /// The Arti client.
    pub fn client(&self) -> Client {
        self.client.clone()
    }

    /// A stream to `host:port` through Tor, the exit relay resolving the
    /// name: what the release check fetches over (`docs/updates.md`,
    /// section 4.1). With `fresh`, the stream takes a circuit of its own,
    /// apart from earlier streams, as a retry after a stall should.
    ///
    /// # Errors
    ///
    /// Arti's: not bootstrapped in time, no circuit, the exit refused.
    pub async fn connect(&self, host: &str, port: u16, fresh: bool) -> Result<DataStream, TorError> {
        let mut prefs = arti_client::StreamPrefs::new();
        if fresh {
            prefs.new_isolation_group();
        }
        Ok(self.client.connect_with_prefs((host, port), &prefs).await?)
    }

    /// The settings it runs with.
    pub fn settings(&self) -> &TorSettings {
        &self.settings
    }
}

/// Installs aws-lc-rs as rustls' process-level crypto provider unless one is
/// installed already. rustls picks a provider by itself only when exactly
/// one of its provider features is on; libp2p's QUIC turns on `ring` beside
/// Arti's aws-lc-rs, which leaves the choice to the program.
fn install_crypto_provider() {
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        // Losing a race to another installer is fine: one is installed.
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    }
}

/// An onion service to listen on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OnionListen {
    /// Arti's nickname for the service; its key is kept under this name in
    /// the state folder, so the onion address survives restarts.
    pub nickname: String,
    /// The virtual port peers dial.
    pub port: u16,
}

impl OnionListen {
    /// A service anyone who knows its address can reach.
    pub fn open(nickname: impl Into<String>, port: u16) -> Self {
        Self { nickname: nickname.into(), port }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Arti takes the settings a computer on Tor runs with: full vanguards,
    /// and the permission check from the data folder down.
    #[test]
    fn arti_takes_the_settings() {
        let dir = std::env::temp_dir().join(format!("ai-net-tor-settings-{}", std::process::id()));
        let s = TorSettings { full_vanguards: true, ..TorSettings::in_dir(dir.join("tor")) }.checked_from(&dir);
        s.arti_config().unwrap();
        assert_eq!(s.state_dir, dir.join("tor").join("state"));
        assert_eq!(s.cache_dir, dir.join("tor").join("cache"));
        let trusting = TorSettings { trust_all_file_permissions: true, ..s };
        trusting.arti_config().unwrap();
        assert_eq!(unchecked_above(Path::new("")), None);
    }
}
