//! The IPFS offer: a provider pins content by CID, serves it, and answers
//! challenges to prove it still holds it.
//!
//! - [`kubo`] runs Kubo, the standard IPFS node, as a child process with its
//!   repository in the data folder's `ipfs/`.
//! - [`rpc`] talks to Kubo's RPC API on loopback.
//! - [`pins`] keeps the pin list: each CID, its size, who asked for it and
//!   since when, and refuses pins past the storage limit.
//! - [`proof`] is the proof of holding, both the host's answer and the
//!   verifier's check. The service answers a challenge when one arrives
//!   through its API. Nothing sends challenges on a schedule, and the
//!   service never runs the verifier's check.
//! - [`unixfs`] builds a UnixFS directory over files already added, for
//!   a folder kept as one root.
//! - [`Kubo::serving`] gives the gateway's loopback address, which the
//!   operator publishes through a proxy or tunnel if they choose.
//!
//! Payment for pins is not built: nothing here charges for a pin or acts
//! on a failed proof.

pub mod dagpb;
pub mod kubo;
pub mod pins;
pub mod proof;
pub mod rpc;
mod text;
pub mod unixfs;

#[cfg(test)]
mod fake_kubo;

pub use kubo::{Kubo, KuboError, KuboSettings, KuboStatus, Reachability, Serving};
pub use pins::{PinDrift, PinError, PinList, PinRecord, Pinner};
pub use proof::{
    answer, answer_with_index, choose_indexes, verify, verify_with_index, Answer, AnswerError, BlockSource, Challenge,
    DagIndex, Fault, MemoryBlocks, ProvenBlock, SourceError, Verdict, WalkError, WalkLimits,
};
pub use rpc::{AddMode, Added, Cat, KuboBlocks, KuboClient, RpcError, Traffic};
