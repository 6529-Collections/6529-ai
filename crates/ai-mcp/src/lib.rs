//! The Model Context Protocol (MCP), for 6529 AI as a server of its tools
//! and as a client of the person's own servers.
//!
//! - [`rpc`]: JSON-RPC 2.0 messages, one at a time.
//! - [`server`]: what a server over streamable HTTP checks in a POST, and
//!   the results it answers with. The service's `/mcp` route uses it.
//! - [`client`]: a client of one server, over streamable HTTP or as a
//!   command on standard input and output.
//! - [`bridge`]: `6529-ai-cli mcp`, which carries a stdio client's lines
//!   to the service's `/mcp`.
//!
//! Both sides speak MCP 2026-07-28, which keeps no sessions, and the 2025
//! versions that open with `initialize`: 2025-11-25, 2025-06-18 and
//! 2025-03-26. Neither side follows instructions in what the other sends.

pub mod bridge;
pub mod client;
pub mod rpc;
pub mod server;
pub mod sse;

/// The newest version, the one a connection tries first.
pub const MODERN_VERSION: &str = "2026-07-28";

/// The 2025 versions, which open with `initialize`, newest first.
pub const LEGACY_VERSIONS: [&str; 3] = ["2025-11-25", "2025-06-18", "2025-03-26"];

/// Which way a connection works: 2026-07-28, where each request carries
/// its version and the client's capabilities, or a 2025 version, agreed at
/// `initialize`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Era {
    Modern,
    Legacy,
}
