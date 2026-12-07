//! Paying a provider as the reply comes, the bar tab of 6529 AI's network:
//! the payer opens a channel on the chain with a deposit, then signs
//! vouchers inside each stream, and the provider claims the highest.
//!
//! | Module | What |
//! | --- | --- |
//! | [`messages`] | Part A's `AiVoucher` and `AiChannelClose`, their EIP-712 digests, and the two kinds of pay key that sign them |
//! | [`tab`] | The sums inside a stream: the payer's credit window and vouchers, the provider's meter, and the checks of a receipt's charge |
//!
//! Nothing here reads the chain. [`tab::ChannelView`] is what the provider
//! reads from a Channel record; until the chain carries channels, the
//! caller fills it in.
//!
//! The chain reads a voucher's and a close's bytes as [`messages`] makes
//! them, and checks the one signature each carries. Receipts carry an
//! ML-DSA-65 signature beside their Ed25519 one (`ai_receipts::pq`);
//! vouchers and closes don't. The chain pays on the classical signature
//! alone, so an ML-DSA signature sent beside it, off the chain, would stop
//! no forger. A post-quantum voucher needs a pay key type for it in the
//! chain's own format first.

pub mod messages;
pub mod tab;
