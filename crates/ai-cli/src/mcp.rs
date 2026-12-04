//! `6529-ai-cli mcp`: the stdio bridge an MCP client that starts servers
//! as commands runs, such as Claude Desktop. It carries the client's
//! messages to the service's `/mcp` with an app key made with MCP allowed,
//! and the answers back (`ai_mcp::bridge`).
//!
//! The key comes from `AI_6529_MCP_KEY`, or from the file `--key-file`
//! names, and never from the command line, where other programs on the
//! computer can read it. The service's address comes from `run/api.json`
//! in the data folder, after the same identity check every other command
//! makes, so the key never goes to another program on the port; `--url`
//! names one when that file can't be read, with no check.

use std::path::{Path, PathBuf};

use crate::Api;

/// The environment variable that holds the app key.
pub const KEY_VAR: &str = "AI_6529_MCP_KEY";

/// The key, from the file or the environment.
fn key(key_file: Option<&Path>) -> Result<String, String> {
    let key = match key_file {
        Some(f) => std::fs::read_to_string(f).map_err(|e| format!("cannot read {}: {e}", f.display()))?,
        None => std::env::var(KEY_VAR).map_err(|_| {
            format!(
                "set {KEY_VAR} to an app key made with MCP allowed in the page's Keys screen, or pass --key-file FILE"
            )
        })?,
    };
    let key = key.trim().to_string();
    if !key.starts_with(ai_store::KEY_PREFIX) {
        return Err(format!("that is not a 6529 AI app key: an app key starts with {}", ai_store::KEY_PREFIX));
    }
    Ok(key)
}

/// Bridges standard input and output to the service until the client
/// closes standard input.
pub async fn run(data: &Path, url: Option<String>, key_file: Option<PathBuf>) -> Result<(), String> {
    let key = key(key_file.as_deref())?;
    let (base, client) = match url {
        Some(u) => {
            let client = reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .map_err(|e| e.to_string())?;
            (u.trim_end_matches('/').trim_end_matches("/mcp").to_string(), client)
        }
        None => {
            let api = Api::connect(data).await.map_err(|e| {
                format!("{e}; if this account can't read the data folder, pass --url http://127.0.0.1:PORT/mcp")
            })?;
            (api.info.url.clone(), api.client)
        }
    };
    let target = ai_mcp::bridge::Target { url: format!("{base}/mcp"), key, client };
    eprintln!("6529-ai-cli mcp: bridging to {}", target.url);
    let stdin = tokio::io::BufReader::new(tokio::io::stdin());
    ai_mcp::bridge::run(stdin, tokio::io::stdout(), target).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_key_comes_from_a_file_and_must_look_like_a_key() {
        let dir = std::env::temp_dir().join(format!("ai-cli-mcp-key-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("key");
        std::fs::write(&f, "6529ai_abcdefghijklmnopqrstuvwxyz\n").unwrap();
        assert_eq!(key(Some(&f)).unwrap(), "6529ai_abcdefghijklmnopqrstuvwxyz");
        std::fs::write(&f, "sk-not-ours").unwrap();
        assert!(key(Some(&f)).unwrap_err().contains("starts with 6529ai_"));
        assert!(key(Some(&dir.join("missing"))).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
