//! This machine's serving key, and the authorization in which a holder's
//! 6529 account names the serving keys that may serve for it.
//!
//! The authorization is the 6529 validator's grant, with the validator's
//! own code: the account's wallet signs EIP-712 typed data that lists the
//! keys, and anyone can recover the wallet's address from the signature.
//! What differs is listed in [`eip712`]. Most files here are copies of the
//! validator's, changed where 6529 AI differs; `copied.tsv` records each
//! one's source, commit and SHA-256, and a test fails when a file differs
//! from its row.
//!
//! | Module | From the validator's |
//! | --- | --- |
//! | [`keccak`] | `crates/tdh-core/src/keccak.rs` |
//! | [`address`] | `crates/tdh-core/src/types.rs`: the address and hex only |
//! | [`abi`] | `crates/commit/src/abi.rs` |
//! | [`network`] | `crates/commit/src/network.rs`: `NETWORK_ID`, `registryDomain` |
//! | [`hex`] | `crates/keys/src/hex.rs` |
//! | [`provisional`] | `crates/keys/src/provisional.rs`: the grant's fixed values |
//! | [`eip712`] | `crates/keys/src/eip712.rs` |
//! | [`digests`] | `crates/keys/src/digests.rs`: the possession proof's digest |
//! | [`grants`] | `crates/protocol/src/grants.rs`: a grant's validity |
//! | [`grant`] | `crates/validator/src/grant.rs`: drafts and imports |
//! | [`files`] | `crates/node-ui/src/lib.rs`: `write_private` |
//! | [`serving`] | This crate's own: the Ed25519 serving key |
//! | [`ecdsa`] | This crate's own: secp256k1 signatures over a digest, for the release list |
//!
//! Only [`serving`], [`files`] and [`grant`] touch the file system, and only
//! [`serving::ServingKey::load_or_create`] reads the operating system's
//! randomness. The rest is pure and deterministic.

pub mod abi;
pub mod address;
pub mod digests;
pub mod ecdsa;
pub mod eip712;
pub mod files;
pub mod grant;
pub mod grants;
pub mod hex;
pub mod keccak;
pub mod network;
pub mod provisional;
pub mod serving;

pub use address::Address;
pub use keccak::keccak256;

/// A 32-byte hash or word.
pub type B32 = [u8; 32];

/// Lowercase `0x` hex of a 32-byte value.
pub fn hex32(b: &B32) -> String {
    format!("0x{}", address::hex(b))
}

/// Parse `0x` and 64 hex digits.
pub fn parse32(s: &str) -> Result<B32, String> {
    address::parse_word(s)
}

#[cfg(test)]
mod tests;
