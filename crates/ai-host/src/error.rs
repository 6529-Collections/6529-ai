use std::fmt;
use std::io;

use crate::session::SessionState;

#[derive(Debug)]
pub enum HostError {
    /// The backend can't run on this operating system or machine.
    NotSupported(String),
    /// A spec or request that can't be run as given.
    Invalid(String),
    /// The session isn't in a state where the operation makes sense.
    WrongState {
        op: &'static str,
        state: SessionState,
    },
    UnknownSession(String),
    /// A host command failed: the command line and what it printed.
    Command {
        command: String,
        code: Option<i32>,
        stderr: String,
    },
    Timeout(String),
    Io(io::Error),
    /// The Firecracker API or the guest agent answered something unexpected.
    Protocol(String),
}

impl fmt::Display for HostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HostError::NotSupported(why) => write!(f, "not supported: {why}"),
            HostError::Invalid(why) => write!(f, "invalid: {why}"),
            HostError::WrongState { op, state } => write!(f, "can't {op} a session that is {state:?}"),
            HostError::UnknownSession(id) => write!(f, "no session {id}"),
            HostError::Command { command, code, stderr } => {
                write!(f, "`{command}` failed with {code:?}: {}", stderr.trim())
            }
            HostError::Timeout(what) => write!(f, "timed out: {what}"),
            HostError::Io(e) => write!(f, "{e}"),
            HostError::Protocol(why) => write!(f, "protocol error: {why}"),
        }
    }
}

impl std::error::Error for HostError {}

impl From<io::Error> for HostError {
    fn from(e: io::Error) -> Self {
        HostError::Io(e)
    }
}
