//! Where a client's connections leave from when not from this machine: an
//! [`Exit`], another provider's proxy that the network's egress tunnel
//! reaches. And the far end of such a tunnel: [`Egress::open_connection`],
//! one connection for a client, checked and recorded as a `CONNECT` is.
//!
//! With an exit, this proxy still identifies the client, checks the
//! provider's host and port rules and the client's policy, and records each
//! request, the bodies of plain HTTP included. Where it would resolve the
//! host and connect, it asks the exit for a connection instead. The exit's
//! provider resolves the name, checks each address against its own rules,
//! and connects from its own address, so this machine's rules on addresses
//! don't apply: the far network is the one the connection reaches.

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use tokio::io::{AsyncRead, AsyncWrite};

use crate::clients::{Client, ClientId};
use crate::exchange::Exchange;
use crate::policy::normalize_host;
use crate::proxy::{check, dial, tunnel, DialError, Egress, Target};
use crate::{now_ms, read};

/// A byte stream both ways: a TCP connection, or a stream through the
/// egress tunnel.
pub trait ExitIo: AsyncRead + AsyncWrite + Unpin + Send {}

impl<T: AsyncRead + AsyncWrite + Unpin + Send> ExitIo for T {}

/// A future an [`Exit`] returns.
pub type ExitFuture<'a> = Pin<Box<dyn Future<Output = Result<Box<dyn ExitIo>, ConnectError>> + Send + 'a>>;

/// Why a connection couldn't be made: the HTTP status the client gets, and
/// why, in words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectError {
    pub status: u16,
    pub message: String,
}

impl fmt::Display for ConnectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({})", self.message, self.status)
    }
}

impl std::error::Error for ConnectError {}

/// Another provider's proxy that a client's connections leave through.
pub trait Exit: Send + Sync {
    /// The provider, as records name it: its peer ID.
    fn name(&self) -> &str;

    /// One connection to `host:port`, from the exit's address.
    fn connect<'a>(&'a self, host: &'a str, port: u16) -> ExitFuture<'a>;
}

/// A client's exit, as its registration carries it. Two are equal when they
/// are the same exit.
#[derive(Clone)]
pub struct ClientExit(pub Arc<dyn Exit>);

impl fmt::Debug for ClientExit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ClientExit({})", self.0.name())
    }
}

impl PartialEq for ClientExit {
    fn eq(&self, other: &ClientExit) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for ClientExit {}

/// One connection the proxy made for a client at the far end of a tunnel,
/// recorded once [`Connection::run`] ends.
pub struct Connection {
    client: Arc<Client>,
    ex: Arc<Exchange>,
    upstream: Box<dyn ExitIo>,
}

impl fmt::Debug for Connection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Connection({})", self.client.id)
    }
}

impl Connection {
    /// Copies bytes both ways between `io` and the site, under the client's
    /// bytes a day, until both sides close. The record then gets the bytes
    /// each way and the duration.
    pub async fn run<IO: AsyncRead + AsyncWrite + Unpin>(self, io: IO) {
        let (up, down, cut) = tunnel(io, self.upstream, &self.client).await;
        self.ex.tunnel_done(up, down, cut);
    }
}

/// A status for a client the proxy doesn't know: its access ended, or the
/// offer started again since it was given.
pub const STATUS_UNKNOWN_CLIENT: u16 = 410;

impl Egress {
    /// Makes one connection to `host:port` for the client `id`, as a
    /// `CONNECT` from it would: the provider's rules, the client's policy,
    /// each resolved address checked, and a record in the client's file
    /// with method `CONNECT`. The caller then runs it on its stream.
    ///
    /// # Errors
    ///
    /// The status and reason the client gets: [`STATUS_UNKNOWN_CLIENT`] for
    /// a client not registered, a refusal's 403 or 429, or 502 and 504 for a
    /// site that can't be reached. Each but the first is recorded.
    pub async fn open_connection(&self, id: &ClientId, host: &str, port: u16) -> Result<Connection, ConnectError> {
        let shared = self.shared();
        let client = read(shared.registry()).get(id).ok_or_else(|| ConnectError {
            status: STATUS_UNKNOWN_CLIENT,
            message: format!("{id} may not use this proxy now"),
        })?;
        if client.log.is_failed() {
            let r = crate::policy::Refusal::RecordsUnavailable;
            return Err(ConnectError { status: r.status(), message: r.reason().into() });
        }
        if client.log.full(shared.config.provider.max_session_records_bytes) {
            let r = crate::policy::Refusal::RecordsFull;
            return Err(ConnectError { status: r.status(), message: r.reason().into() });
        }
        let t = Target { host: normalize_host(host), port, path: None };
        let ex = Exchange::new(client.clone(), now_ms(), "CONNECT", &t.host, t.port, None);
        if let Err(r) = check(shared, &client, &t) {
            ex.refuse(r);
            return Err(ConnectError { status: r.status(), message: r.reason().into() });
        }
        let upstream = match dial(shared, &client, &t).await {
            Ok(s) => s,
            Err(e) => {
                let err = match &e {
                    DialError::Refused(r) => ConnectError { status: r.status(), message: r.reason().into() },
                    DialError::Failed => ConnectError { status: 502, message: "can't connect to the host".into() },
                    DialError::TimedOut => {
                        ConnectError { status: 504, message: "connecting to the host timed out".into() }
                    }
                    DialError::Exit(c) => c.clone(),
                };
                crate::proxy::dial_failed(&ex, e);
                return Err(err);
            }
        };
        ex.set_status(200);
        Ok(Connection { client, ex, upstream })
    }
}
