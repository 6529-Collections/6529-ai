//! The secrets of this computer's sessions on other providers, kept in
//! `keys/sessions.json` in the data folder.
//!
//! Each session a requester starts has its own secret: 32 random bytes,
//! drawn here, which never leave this computer. The secret is the session
//! key's Ed25519 secret, and every call on the session carries the key's
//! signature ([`crate::session`]). Because the secrets are in the data
//! folder, the requester reaches its sessions after the service starts
//! again under a new peer ID.
//!
//! The same file keeps the key of each checkpoint of those sessions that
//! this computer has heard of, by the checkpoint's SHA-256, up to
//! [`MAX_CHECKPOINT_KEYS`]. A checkpoint added to IPFS is encrypted with
//! its key, and a restore from IPFS on any provider needs it
//! ([`crate::session::checkpoint_file_key`]). The keys outlast their
//! sessions' secrets, so a checkpoint of a session that has ended can still
//! be restored.
//!
//! The file is written as the serving key is: through a temporary file,
//! 0600 on Unix in a 0700 folder, and with the data folder's permissions on
//! Windows. Whoever reads it reaches every session it lists, and can read
//! every checkpoint whose key it holds once they fetch it from IPFS.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use ai_keys::hex::{decode_fixed, encode, encode0x};
use ai_keys::serving::ServingKey;
use libp2p::PeerId;
use serde::{Deserialize, Serialize};

use crate::host::lock;

/// `keys/sessions.json` in the data folder.
pub fn path(data_dir: &Path) -> PathBuf {
    data_dir.join("keys").join("sessions.json")
}

const FORMAT: u32 = 1;

/// The most checkpoint keys the file keeps. Past it, the oldest key goes,
/// and its checkpoint can no longer be restored from IPFS.
pub const MAX_CHECKPOINT_KEYS: usize = 4096;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SecretsFile {
    format: u32,
    sessions: Vec<Entry>,
    /// Left out of a file written before checkpoints had keys.
    #[serde(default)]
    checkpoints: Vec<CheckpointEntry>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Entry {
    /// The provider's peer ID.
    provider: String,
    id: String,
    /// `0x` and 64 hex digits.
    secret: String,
    /// Unix milliseconds when the start was sent.
    started_ms: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CheckpointEntry {
    /// The checkpoint's SHA-256, 64 hex digits.
    sha256: String,
    /// `0x` and 64 hex digits.
    key: String,
}

/// One session's secret.
struct Held {
    provider: PeerId,
    id: String,
    secret: [u8; 32],
    started_ms: u64,
}

/// Everything the file holds.
#[derive(Default)]
struct Contents {
    sessions: Vec<Held>,
    /// Each checkpoint's SHA-256 and key, oldest first.
    checkpoints: Vec<([u8; 32], [u8; 32])>,
}

/// The secrets this computer holds, in memory and, with a data folder, in
/// its file. Every change writes the whole file.
pub(crate) struct Secrets {
    file: Option<PathBuf>,
    held: Mutex<Contents>,
}

impl Secrets {
    /// The secrets in `data_dir`'s file, or none held when there is no file
    /// yet. Without a data folder they stay in memory and end with the host.
    ///
    /// # Errors
    ///
    /// The file can't be read, or is damaged.
    pub fn open(data_dir: Option<&Path>) -> Result<Secrets, String> {
        let Some(dir) = data_dir else { return Ok(Secrets { file: None, held: Mutex::default() }) };
        let file = path(dir);
        let held = match std::fs::read(&file) {
            Ok(text) => parse(&text).map_err(|why| {
                format!(
                    "{} is damaged: {why}. It holds the secrets of this computer's sessions on other providers; move \
                     it aside to start without them",
                    file.display()
                )
            })?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Contents::default(),
            Err(e) => return Err(format!("{} can't be read: {e}", file.display())),
        };
        Ok(Secrets { file: Some(file), held: Mutex::new(held) })
    }

    /// Keeps the secret of the session `id` on `provider`, and writes the
    /// file before it returns.
    ///
    /// # Errors
    ///
    /// The file can't be written; the secret is then not kept.
    pub fn add(&self, provider: PeerId, id: &str, secret: [u8; 32], started_ms: u64) -> Result<(), String> {
        let mut held = lock(&self.held);
        let old =
            held.sessions.iter().position(|h| h.provider == provider && h.id == id).map(|i| held.sessions.remove(i));
        held.sessions.push(Held { provider, id: id.to_string(), secret, started_ms });
        if let Err(e) = self.write(&held) {
            held.sessions.pop();
            held.sessions.extend(old);
            return Err(e);
        }
        Ok(())
    }

    /// Drops the secrets of the sessions on `provider` that `gone` says are
    /// gone. Their checkpoints' keys stay. A failed write is logged: the
    /// secret then stays in the file.
    pub fn remove(&self, provider: &PeerId, gone: impl Fn(&str, u64) -> bool) {
        let mut held = lock(&self.held);
        let before = held.sessions.len();
        held.sessions.retain(|h| !(h.provider == *provider && gone(&h.id, h.started_ms)));
        if held.sessions.len() != before {
            if let Err(e) = self.write(&held) {
                log::warn!("network: {e}");
            }
        }
    }

    /// The secret of the session `id` on `provider`, when this computer
    /// holds it.
    pub fn secret(&self, provider: &PeerId, id: &str) -> Option<[u8; 32]> {
        lock(&self.held).sessions.iter().find(|h| h.provider == *provider && h.id == id).map(|h| h.secret)
    }

    /// The key of the session `id` on `provider`, when this computer holds
    /// its secret.
    pub fn key(&self, provider: &PeerId, id: &str) -> Option<ServingKey> {
        self.secret(provider, id).map(ServingKey::from_secret)
    }

    /// The sessions on `provider` whose secrets this computer holds, oldest
    /// first.
    pub fn ids(&self, provider: &PeerId) -> Vec<String> {
        lock(&self.held).sessions.iter().filter(|h| h.provider == *provider).map(|h| h.id.clone()).collect()
    }

    /// The providers this computer holds a session's secret for.
    pub fn providers(&self) -> Vec<PeerId> {
        let mut out: Vec<PeerId> = lock(&self.held).sessions.iter().map(|h| h.provider).collect();
        out.sort();
        out.dedup();
        out
    }

    /// Keeps each checkpoint's key, by its SHA-256, and writes the file
    /// when one is new. A key for a SHA-256 already held replaces it, so the
    /// latest checkpoint with those bytes is the one a restore opens. Past
    /// [`MAX_CHECKPOINT_KEYS`] the oldest keys go. A failed write is logged:
    /// the keys stay in memory until the service stops.
    pub fn add_checkpoint_keys(&self, keys: &[([u8; 32], [u8; 32])]) {
        if keys.is_empty() {
            return;
        }
        let mut held = lock(&self.held);
        let mut changed = false;
        for (sha, key) in keys {
            match held.checkpoints.iter().position(|(s, _)| s == sha) {
                Some(i) if held.checkpoints[i].1 == *key => continue,
                Some(i) => {
                    held.checkpoints.remove(i);
                }
                None => {}
            }
            held.checkpoints.push((*sha, *key));
            changed = true;
        }
        let over = held.checkpoints.len().saturating_sub(MAX_CHECKPOINT_KEYS);
        if over > 0 {
            held.checkpoints.drain(..over);
            log::warn!(
                "network: kept the keys of the latest {MAX_CHECKPOINT_KEYS} checkpoints; the {over} oldest can no \
                 longer be restored from IPFS"
            );
        }
        if changed {
            if let Err(e) = self.write(&held) {
                log::warn!("network: a checkpoint's key stays in memory only: {e}");
            }
        }
    }

    /// The key of the checkpoint whose SHA-256 is `sha256`, when this
    /// computer holds it.
    pub fn checkpoint_key(&self, sha256: &[u8; 32]) -> Option<[u8; 32]> {
        lock(&self.held).checkpoints.iter().rev().find(|(s, _)| s == sha256).map(|(_, k)| *k)
    }

    fn write(&self, held: &Contents) -> Result<(), String> {
        let Some(file) = &self.file else { return Ok(()) };
        let body = SecretsFile {
            format: FORMAT,
            sessions: held
                .sessions
                .iter()
                .map(|h| Entry {
                    provider: h.provider.to_string(),
                    id: h.id.clone(),
                    secret: encode0x(&h.secret),
                    started_ms: h.started_ms,
                })
                .collect(),
            checkpoints: held
                .checkpoints
                .iter()
                .map(|(sha, key)| CheckpointEntry { sha256: encode(sha), key: encode0x(key) })
                .collect(),
        };
        let text = serde_json::to_vec_pretty(&body).map_err(|e| e.to_string())?;
        ai_keys::files::write_private(file, &text).map_err(|e| format!("can't write {}: {e}", file.display()))
    }
}

fn parse(text: &[u8]) -> Result<Contents, String> {
    let f: SecretsFile = serde_json::from_slice(text).map_err(|e| e.to_string())?;
    if f.format != FORMAT {
        return Err(format!("format {} is not this program's", f.format));
    }
    let sessions = f
        .sessions
        .into_iter()
        .map(|e| {
            let provider = e.provider.parse().map_err(|_| format!("{:?} is not a peer ID", e.provider))?;
            let secret = decode_fixed::<32>(&e.secret).map_err(|why| format!("session {}'s secret: {why}", e.id))?;
            Ok(Held { provider, id: e.id, secret, started_ms: e.started_ms })
        })
        .collect::<Result<Vec<Held>, String>>()?;
    let checkpoints = f
        .checkpoints
        .into_iter()
        .map(|c| {
            let sha = decode_fixed::<32>(&c.sha256).map_err(|why| format!("checkpoint {}: {why}", c.sha256))?;
            let key = decode_fixed::<32>(&c.key).map_err(|why| format!("checkpoint {}'s key: {why}", c.sha256))?;
            Ok((sha, key))
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok(Contents { sessions, checkpoints })
}

#[cfg(test)]
mod tests {
    use super::*;
    use libp2p::identity::Keypair;

    #[test]
    fn secrets_are_kept_in_the_data_folder_and_read_back() {
        let dir = std::env::temp_dir().join(format!("ai-net-session-secrets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let p = Keypair::generate_ed25519().public().to_peer_id();
        let s = Secrets::open(Some(&dir)).unwrap();
        assert!(s.providers().is_empty(), "no file yet");
        s.add(p, "n-a", [1; 32], 10).unwrap();
        s.add(p, "n-b", [2; 32], 20).unwrap();
        s.add_checkpoint_keys(&[([7; 32], [8; 32])]);

        let again = Secrets::open(Some(&dir)).unwrap();
        assert_eq!(again.ids(&p), ["n-a", "n-b"]);
        assert_eq!(again.providers(), [p]);
        assert_eq!(again.key(&p, "n-b").unwrap().public(), ServingKey::from_secret([2; 32]).public());
        assert_eq!(again.secret(&p, "n-a"), Some([1; 32]));
        again.remove(&p, |id, _| id == "n-a");
        let third = Secrets::open(Some(&dir)).unwrap();
        assert_eq!(third.ids(&p), ["n-b"]);
        assert_eq!(third.checkpoint_key(&[7; 32]), Some([8; 32]), "a checkpoint's key outlasts its session");
        assert_eq!(third.checkpoint_key(&[9; 32]), None);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(path(&dir)).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "only the owner reads it");
        }

        // A file from before checkpoints had keys still reads.
        std::fs::write(path(&dir), b"{\"format\": 1, \"sessions\": []}").unwrap();
        assert!(Secrets::open(Some(&dir)).unwrap().providers().is_empty());
        std::fs::write(path(&dir), b"{\"format\": 1}").unwrap();
        let e = Secrets::open(Some(&dir)).err().unwrap();
        assert!(e.contains("is damaged") && e.contains("move it aside"), "{e}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn without_a_data_folder_secrets_stay_in_memory() {
        let p = Keypair::generate_ed25519().public().to_peer_id();
        let s = Secrets::open(None).unwrap();
        s.add(p, "n-a", [1; 32], 0).unwrap();
        assert!(s.key(&p, "n-a").is_some());
        assert!(s.key(&p, "n-b").is_none());
    }

    #[test]
    fn the_latest_key_for_a_checkpoint_wins_and_the_oldest_go_first() {
        let s = Secrets::open(None).unwrap();
        s.add_checkpoint_keys(&[([1; 32], [10; 32]), ([2; 32], [20; 32])]);
        s.add_checkpoint_keys(&[([1; 32], [11; 32])]);
        assert_eq!(s.checkpoint_key(&[1; 32]), Some([11; 32]));
        let many: Vec<([u8; 32], [u8; 32])> = (0..MAX_CHECKPOINT_KEYS as u32)
            .map(|i| {
                let mut sha = [0xee; 32];
                sha[..4].copy_from_slice(&i.to_be_bytes());
                (sha, [3; 32])
            })
            .collect();
        s.add_checkpoint_keys(&many);
        assert_eq!(s.checkpoint_key(&[2; 32]), None, "the oldest went");
        assert_eq!(s.checkpoint_key(&many[MAX_CHECKPOINT_KEYS - 1].0), Some([3; 32]));
    }
}
