//! Back-off when this computer also runs a validator (spec 1.7).
//!
//! - [`priority::lower`] puts the service below normal CPU priority before
//!   it starts any thread, so every thread and every program it starts
//!   (engines, Kubo, sandboxes) inherits it.
//! - [`pressure`] polls the validator's pressure signal. While it lasts, and
//!   for two minutes after, the service halves its engines' CPU threads and
//!   pauses model downloads.
//!
//! Both are off unless the service's config turns them on.

pub mod pressure;
pub mod priority;

pub use pressure::{GuardStatus, PressureSettings, Reading, Rules};
