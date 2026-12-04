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

pub mod messages;
pub mod tab;
