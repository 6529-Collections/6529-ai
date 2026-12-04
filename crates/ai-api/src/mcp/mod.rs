//! MCP, the Model Context Protocol, both ways.
//!
//! As a server (`serve.rs`), 6529 AI offers other apps the chat page's
//! tools at `/mcp` on the local listener: reading a page, searching the
//! web, a folder the person shares, running code in a session, and asking
//! a model it serves. It is off until the person turns it on, and only an
//! app key made with the `mcp` scope reaches it. Each tool is offered
//! while it is on in Chat's Settings, and a call that writes, deletes or
//! runs code waits for the person's yes in the page ([`approvals`]) unless
//! the person allowed that tool for that key from then on. The choices are
//! kept in `mcp.json` in the data folder.
//!
//! As a client ([`servers`]), the service connects to the MCP servers the
//! person adds in the page, by address or as a command, lists their tools
//! for Chat, and runs a call when the page asks. The page asks the person
//! before each call unless they allowed that tool always, and the result
//! goes to the model quoted as data.

// Handlers return a response either way; the error side is the same type as
// the success side, so boxing it would not make the result any smaller.
#![allow(clippy::result_large_err)]

pub mod approvals;
pub mod routes;
mod serve;
pub mod servers;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use serde::{Deserialize, Serialize};

pub(crate) use routes::route;
pub(crate) use serve::route as serve_route;

pub use approvals::{Answer, ApprovalView, Approvals};
pub use servers::Servers;

/// The settings file in the data folder.
pub const FILE: &str = "mcp.json";

/// The person's choices for the server, as `mcp.json` keeps them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Settings {
    /// Whether `/mcp` answers.
    server: bool,
    /// The picked folders MCP clients may use, by ID.
    folders: Vec<String>,
    /// Whether `ask_model` is offered.
    models: bool,
    /// For each app key's ID, the tools that run without asking.
    always: BTreeMap<i64, Vec<String>>,
}

/// The MCP server's settings, its waiting calls, and the person's servers.
pub struct Mcp {
    dir: Option<PathBuf>,
    settings: Mutex<Settings>,
    /// Held across each change to `mcp.json`.
    writing: Mutex<()>,
    pub approvals: Approvals,
    pub servers: Servers,
    /// How long a call waits for the person, in place of the usual: the
    /// tests set a short one.
    wait: Mutex<Option<Duration>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Mcp {
    /// Reads the settings kept in `dir`, the data folder. Without one the
    /// server stays off.
    pub fn load(dir: Option<PathBuf>) -> Mcp {
        let settings = dir.as_deref().map(load_settings).unwrap_or_default();
        Mcp {
            servers: Servers::load(dir.clone()),
            dir,
            settings: Mutex::new(settings),
            writing: Mutex::new(()),
            approvals: Approvals::default(),
            wait: Mutex::new(None),
        }
    }

    /// Makes a call wait `d` for the person, in place of 50 seconds or, as
    /// a stream, 5 minutes. The tests use it; the service never calls it.
    pub fn set_wait(&self, d: Duration) {
        *lock(&self.wait) = Some(d);
    }

    fn wait(&self, usual: Duration) -> Duration {
        lock(&self.wait).unwrap_or(usual)
    }

    fn settings(&self) -> Settings {
        lock(&self.settings).clone()
    }

    /// Whether `/mcp` answers.
    pub fn server_on(&self) -> bool {
        self.settings().server
    }

    /// The tools key `id` may use without asking.
    pub fn always(&self, id: i64) -> Vec<String> {
        self.settings().always.get(&id).cloned().unwrap_or_default()
    }

    /// Changes the settings with `f` and keeps them; the new settings, or
    /// why they weren't kept.
    fn change(&self, f: impl FnOnce(&mut Settings)) -> Result<(), String> {
        let dir = self.dir.clone().ok_or("the service has no data folder, so MCP stays off")?;
        let _w = lock(&self.writing);
        let mut next = self.settings();
        f(&mut next);
        save_settings(&dir, &next)?;
        *lock(&self.settings) = next;
        Ok(())
    }
}

fn load_settings(dir: &Path) -> Settings {
    let path = dir.join(FILE);
    match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|e| {
            log::error!("{} is not MCP's settings ({e}); the MCP server stays off", path.display());
            Settings::default()
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Settings::default(),
        Err(e) => {
            log::error!("cannot read {}: {e}; the MCP server stays off", path.display());
            Settings::default()
        }
    }
}

fn save_settings(dir: &Path, s: &Settings) -> Result<(), String> {
    let path = dir.join(FILE);
    let mut bytes = serde_json::to_vec_pretty(s).map_err(|e| e.to_string())?;
    bytes.push(b'\n');
    ai_keys::files::write_private(&path, &bytes)
        .map_err(|e| format!("cannot write {}: {e}; nothing changed", path.display()))
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_start_off_and_outlast_a_restart() {
        let dir = std::env::temp_dir().join(format!("ai-api-mcp-settings-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let m = Mcp::load(Some(dir.clone()));
        assert!(!m.server_on());
        assert!(m.always(3).is_empty());
        m.change(|s| {
            s.server = true;
            s.always.insert(3, vec!["write_file".into()]);
        })
        .unwrap();
        let again = Mcp::load(Some(dir.clone()));
        assert!(again.server_on());
        assert_eq!(again.always(3), ["write_file"]);
        std::fs::write(dir.join(FILE), b"not json").unwrap();
        assert!(!Mcp::load(Some(dir.clone())).server_on(), "a broken file leaves the server off");
        assert!(Mcp::load(None).change(|s| s.server = true).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
