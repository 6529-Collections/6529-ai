//! Receipts for the 6529 AI network, in the form the chain's part B checks.
//!
//! A provider's serving key signs an `AiReceipt` for each request it
//! serves, at its place in the key's tree for the hour. Once the hour ends
//! it signs an `AiHourLeaf` over the tree's root. A requester keeps the
//! receipts it accepts and, after the hour, asks for each one's path to the
//! leaf and checks it. The chain, once part B opens on it, takes the same
//! objects: a provider anchors its leaves, and a requester challenges a
//! receipt the provider left out.
//!
//! | Module | What |
//! | --- | --- |
//! | [`typed`] | The two types' fields, CE, EIP-712 digests and signatures, and the commitments a receipt holds |
//! | [`pq`] | The serving key's ML-DSA-65 key, its binding to the serving key, and its signature on a receipt |
//! | [`tree`] | The chain's list tree: roots, paths and their check |
//! | [`hours`] | A provider's hour book: indexes on disk before signing, a leaf per hour, paths |
//! | [`held`] | A requester's held receipts and what checking each one found |
//!
//! Without the chain nothing anchors a leaf, and nothing reads the
//! ServingKey record that gives a key its index: the network stands the
//! key's place in its account's authorization in for it.

pub mod held;
pub mod hours;
pub mod pq;
pub mod tree;
pub mod typed;
