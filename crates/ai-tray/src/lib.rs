//! The menu bar icon of 6529 AI on a Mac, and its tray icon on Windows.
//!
//! The icon shows whether the 6529 AI service runs, and its menu has
//! Open page, Stop 6529 AI or Start 6529 AI, the update news the service
//! reports, and Quit menu. Everything the menu does, it does by running
//! the command line beside it, `6529-ai-cli`:
//!
//! - `6529-ai-cli service --json` every 10 seconds, or every 2 seconds
//!   while the service starts, for the state and the words under it;
//! - `6529-ai-cli open` for Open page and the update news;
//! - `6529-ai-cli stop` and `6529-ai-cli start`.
//!
//! So the icon holds no token, reads nothing the command line doesn't,
//! and has no rights the command line hasn't. Quit menu ends only the
//! icon's own program.
//!
//! [`menu`] turns the state into the menu's words, [`icon`] reads the
//! pictures `deploy/release/icons/make_icons.py` draws, and `ui`, built on
//! a Mac and on Windows only, shows them with Tauri's tray-icon and tao.

pub mod hidden;
pub mod icon;
pub mod menu;
pub mod single;
#[cfg(any(windows, target_os = "macos"))]
pub mod ui;
