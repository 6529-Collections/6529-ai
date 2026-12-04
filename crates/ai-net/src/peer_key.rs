//! A provider's stable peer key, kept in `keys/peer.key` in the data
//! folder, as the serving key is kept beside it.
//!
//! The peer key only names the computer on the network: its documents name it,
//! and Noise checks it on every connection. It signs nothing that grants or
//! moves anything. A requester that offers nothing uses a fresh key at each
//! start instead, so its peer ID says nothing about who it is.

use std::path::{Path, PathBuf};

use ai_keys::hex::{decode_fixed, encode0x};
use libp2p::identity::Keypair;
use serde::{Deserialize, Serialize};

/// `keys/peer.key` in the data folder.
pub fn key_path(data_dir: &Path) -> PathBuf {
    data_dir.join("keys").join("peer.key")
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct KeyFile {
    format: u32,
    #[serde(rename = "type")]
    kind: String,
    peer: String,
    secret: String,
}

/// The peer key in `data_dir`, made and kept the first time.
///
/// # Errors
///
/// The folder can't be written, or the file there is damaged.
pub fn load_or_create(data_dir: &Path) -> std::io::Result<Keypair> {
    let path = key_path(data_dir);
    if let Some(k) = load(&path)? {
        return Ok(k);
    }
    let mut secret = [0u8; 32];
    getrandom::fill(&mut secret).map_err(|e| std::io::Error::other(format!("randomness: {e}")))?;
    let key = Keypair::ed25519_from_bytes(secret).map_err(std::io::Error::other)?;
    let file = KeyFile {
        format: 1,
        kind: "libp2p-ed25519".into(),
        peer: key.public().to_peer_id().to_string(),
        secret: encode0x(&secret),
    };
    let text = serde_json::to_vec_pretty(&file).map_err(std::io::Error::other)?;
    if ai_keys::files::write_private_new(&path, &text)? {
        log::info!("made this computer's peer key {} in {}", file.peer, path.display());
        return Ok(key);
    }
    load(&path)?.ok_or_else(|| std::io::Error::other(format!("{} vanished", path.display())))
}

fn load(path: &Path) -> std::io::Result<Option<Keypair>> {
    let text = match std::fs::read(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let damaged = |why: String| {
        std::io::Error::other(format!(
            "{} is damaged: {why}. Move it aside to make a new peer key; peers then see a new peer ID",
            path.display()
        ))
    };
    let f: KeyFile = serde_json::from_slice(&text).map_err(|e| damaged(e.to_string()))?;
    if f.format != 1 || f.kind != "libp2p-ed25519" {
        return Err(damaged(format!("format {} of type {:?} is not this program's", f.format, f.kind)));
    }
    let secret = decode_fixed::<32>(&f.secret).map_err(damaged)?;
    let key = Keypair::ed25519_from_bytes(secret).map_err(|e| damaged(e.to_string()))?;
    if key.public().to_peer_id().to_string() != f.peer {
        return Err(damaged("its peer ID is not its secret's".into()));
    }
    Ok(Some(key))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn made_once_and_kept() {
        let dir = std::env::temp_dir().join(format!("ai-net-peer-key-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let a = load_or_create(&dir).unwrap();
        let b = load_or_create(&dir).unwrap();
        assert_eq!(a.public().to_peer_id(), b.public().to_peer_id());
        std::fs::write(key_path(&dir), b"{}").unwrap();
        assert!(load_or_create(&dir).is_err(), "a damaged file is refused and left alone");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
