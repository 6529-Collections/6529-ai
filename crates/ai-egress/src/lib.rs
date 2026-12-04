//! The internet access offer: an outbound proxy for agents' sessions and
//! services.
//!
//! A session's only route out of its sandbox is this proxy. Plain HTTP
//! requests are forwarded; HTTPS goes through `CONNECT` tunnels. Each
//! client, a session or a service, has its own policy: hosts allowed and
//! denied, requests a minute and bytes a day. The provider's policy applies
//! on top and always wins.
//!
//! Every request leaves a line in the session's append-only records file,
//! chained by SHA-256 (see [`records`]). For plain HTTP the bodies are
//! hashed, and kept by hash when the policy asks. Inside a tunnel the proxy
//! sees only metadata, unless the client's policy turns TLS recording on:
//! then the proxy ends the client's TLS with a certificate from an
//! authority made for that client, opens its own TLS to the site, and
//! records each HTTPS request as it records plain HTTP. `TLS-RECORDING.md`
//! beside this crate's manifest describes that mode.
//!
//! A credential route ([`routes`]) lets a session call an outside API
//! without holding its credential: the session sends plain HTTP to
//! `http://<proxy>/<route>/<path>`, and the proxy sends the request on over
//! HTTPS with the provider's secret added. Under TLS recording the route
//! also serves an HTTPS request to its base URL. The record names the route
//! and keeps the SHA-256 of what carried the secret, never the secret.
//!
//! A client whose policy names `egress_provider` gets an [`Exit`]: its
//! connections leave through another provider's proxy, over the network's
//! egress tunnel, and this proxy still checks and records each request
//! first. [`Egress::open_connection`] is that tunnel's far end ([`exit`]).

use std::sync::{Mutex, MutexGuard, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::time::{SystemTime, UNIX_EPOCH};

mod ca;
mod clients;
mod exchange;
pub mod exit;
mod meter;
pub mod policy;
mod proxy;
pub mod records;
pub mod routes;
mod tls;

pub use clients::{basic_auth, BadClientId, ClientId, ClientRegistration};
pub use exit::{ClientExit, ConnectError, Connection, Exit, ExitFuture, ExitIo, STATUS_UNKNOWN_CLIENT};
pub use policy::{
    ClientPolicy, HostPattern, ProviderPolicy, Refusal, TlsFallback, DEFAULT_MAX_SESSION_KEPT,
    DEFAULT_MAX_SESSION_RECORDS,
};
pub use proxy::{
    ConnectionActivity, Egress, EgressConfig, ProxyBody, RegisterError, TlsTrust, MAX_CONNECTIONS_PER_ADDR,
};
pub use records::{verify_log, BodyStore, Record, RecordsHead, TlsHandling, VerifyError};
pub use routes::{Inject, NewRoute, Route, RouteError, RouteName, Secret};

pub type BoxError = Box<dyn std::error::Error + Send + Sync>;

pub(crate) fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

// A panic while a lock is held leaves plain data that is still usable;
// carrying on beats taking the whole proxy down with it.
pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn read<T>(l: &RwLock<T>) -> RwLockReadGuard<'_, T> {
    l.read().unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn write<T>(l: &RwLock<T>) -> RwLockWriteGuard<'_, T> {
    l.write().unwrap_or_else(|e| e.into_inner())
}
