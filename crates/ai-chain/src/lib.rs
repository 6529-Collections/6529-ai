//! 6529 AI on the 6529 chain: the transactions of module 0x10 that a
//! provider's wallet signs, the records 6529 AI reads, and the wallet it
//! keeps.
//!
//! | Module | What |
//! | --- | --- |
//! | [`ce`] | The chain's canonical encoding (CE) |
//! | [`champion`] | Founder-run champions: their three operations, the wallet's consent, and their records |
//! | [`tx`] | Headers, bodies, the txId a wallet signs, and the signed transaction's bytes |
//! | [`records`] | State keys and values of the Provider, ServingKey, ServingKeyOwner, ModelEntry, Balance and number records |
//! | [`api`] | A client of a validator's chain API |
//! | [`read`] | The providers and the model registry, listed from chain state |
//! | [`register`] | This computer's provider record, its serving key's grant and its models' entries, drafted and checked |
//! | [`wallet`] | The secp256k1 key that signs for the account, sealed under a passphrase in the data folder |
//!
//! The encodings follow 6529 AI's proposals for module 0x10, checked byte
//! for byte against their test vectors (`tests/vectors.rs`).

pub mod api;
pub mod ce;
pub mod champion;
pub mod read;
pub mod records;
pub mod register;
pub mod tx;
pub mod wallet;
