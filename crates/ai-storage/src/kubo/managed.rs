//! The service only maintains the Kubo repository it set up itself.

use std::fs::{self, File};
use std::io;
use std::path::Path;

use serde_json::Value;

use super::{authorize, find_ipfs, run, Kubo, KuboError, KuboSettings};
use crate::pins::PinList;
use crate::rpc::INITIAL_DIR;

#[derive(Debug)]
pub(super) struct Managed {
    lock: File,
    child: Activity,
    data: std::path::PathBuf,
}

// A cancelled wait or an error is not confirmation of exit. A later
// child must not clear that uncertainty when it exits.
#[derive(Debug)]
enum Activity {
    Idle,
    Waiting,
    Unconfirmed,
}

impl Managed {
    pub(super) fn started(&mut self) {
        self.child = if matches!(self.child, Activity::Idle) { Activity::Waiting } else { Activity::Unconfirmed };
    }

    pub(super) fn reaped(&mut self) {
        if matches!(self.child, Activity::Waiting) {
            self.child = Activity::Idle;
        }
    }
}

impl Drop for Managed {
    fn drop(&mut self) {
        // A copy of the file description can outlive the service between
        // fork and exec. Only unlock explicitly after all children exited.
        // On an uncertain exit or unlock error, rely on close as before.
        if matches!(self.child, Activity::Idle) {
            let _ = self.lock.unlock();
        }
    }
}

fn invalid(reason: &str) -> KuboError {
    KuboError::Config(reason.to_owned())
}

// Check the entry itself. Following a link first would let another store
// supply its configuration and receive this service's writes.
fn plain(path: &Path, directory: bool) -> Result<bool, KuboError> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if meta.file_attributes() & 0x400 != 0 {
                    return Err(invalid("the IPFS data folder contains a reparse point"));
                }
            }
            if (directory && !meta.is_dir()) || (!directory && !meta.is_file()) {
                return Err(invalid("the IPFS data folder contains a link or an unexpected file type"));
            }
            Ok(true)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(KuboError::Io(e.to_string())),
    }
}

impl Managed {
    fn paths(&self) -> Result<(), KuboError> {
        plain(&self.data, true)?;
        for dir in ["ipfs", "db", "keys", "ipfs/blocks", "ipfs/datastore"] {
            plain(&self.data.join(dir), true)?;
        }
        for file in [
            "ipfs/config",
            "ipfs/api",
            "ipfs/gateway",
            "ipfs/config.6529-ai.tmp",
            "keys/kubo-api.6529-ai.tmp",
            "ipfs/datastore_spec",
            "db/pins.json",
            "db/pins.tmp",
            "keys/kubo-api.secret",
        ] {
            plain(&self.data.join(file), false)?;
        }
        Ok(())
    }

    // Earlier releases wrote a single authorization with this service's
    // local credential. Compare it before prepare can create or replace it.
    fn owner(&self, expected: Option<&str>) -> Result<(), KuboError> {
        let unknown = || invalid("use a dedicated IPFS repository created by this service");
        let secret = fs::read_to_string(self.data.join("keys/kubo-api.secret")).map_err(|_| unknown())?;
        let secret = secret.trim();
        if !super::valid_secret(secret) {
            return Err(unknown());
        }
        let bytes = fs::read(self.data.join("ipfs/config")).map_err(|_| unknown())?;
        let config: Value = serde_json::from_slice(&bytes).map_err(|_| unknown())?;
        let peer = config.pointer("/Identity/PeerID").and_then(Value::as_str).ok_or_else(unknown)?;
        let mut check = Value::Null;
        authorize(&mut check, secret);
        if peer.is_empty()
            || expected.is_some_and(|id| id != peer)
            || config.pointer("/API/Authorizations") != check.pointer("/API/Authorizations")
        {
            return Err(unknown());
        }
        let spec = config.pointer("/Datastore/Spec").ok_or_else(unknown)?;
        let mounts = spec["mounts"].as_array().ok_or_else(unknown)?;
        if spec["type"] != "mount"
            || mounts.len() != 2
            || ![("/blocks", "blocks", "flatfs"), ("/", "datastore", "levelds")].iter().all(|&(mount, path, kind)| {
                mounts.iter().any(|m| {
                    let store = if m["type"] == "measure" { &m["child"] } else { m };
                    m["mountpoint"] == mount && store["type"] == kind && store["path"] == path
                })
            })
        {
            return Err(unknown());
        }
        Ok(())
    }

    pub(super) fn recheck(&self, peer: &str) -> Result<(), KuboError> {
        self.paths()?;
        self.owner(Some(peer))?;
        PinList::read_existing(&self.data.join("db/pins.json")).map_err(list_error)?;
        Ok(())
    }
}

fn list_error(_: io::Error) -> KuboError {
    invalid("cannot read the IPFS pin list. Restore db/pins.json before starting IPFS")
}

impl Kubo {
    // Ask Kubo offline without starting a daemon or rewriting the config.
    // Even with --offline, a CLI command can consult a running node's API.
    async fn verify_empty(settings: &KuboSettings, guard: &mut Managed) -> Result<(), KuboError> {
        let repo = &settings.repo;
        if plain(&repo.join("api"), false)? {
            return Err(invalid("cannot check pins while the IPFS repository has a running node"));
        }
        let binary = find_ipfs(settings.binary.as_deref())?;
        let restore = || invalid("the IPFS pin list is missing. Restore db/pins.json before starting IPFS");
        let roots = run(Some(guard), &binary, repo, &["--offline", "pin", "ls", "--type=recursive", "--quiet"])
            .await
            .map_err(|_| restore())?;
        let roots = roots.trim();
        if !roots.is_empty() && roots != INITIAL_DIR {
            return Err(restore());
        }
        let direct = run(Some(guard), &binary, repo, &["--offline", "pin", "ls", "--type=direct", "--quiet"])
            .await
            .map_err(|_| restore())?;
        if !direct.trim().is_empty() {
            return Err(restore());
        }
        let stats = run(Some(guard), &binary, repo, &["--offline", "repo", "stat", "--enc=json"])
            .await
            .map_err(|_| restore())?;
        let stats: Value = serde_json::from_str(&stats).map_err(|_| restore())?;
        match stats["NumObjects"].as_u64() {
            Some(0) if roots.is_empty() => Ok(()),
            Some(1) if roots == INITIAL_DIR => {
                let block = run(Some(guard), &binary, repo, &["--offline", "block", "get", INITIAL_DIR])
                    .await
                    .map_err(|_| restore())?;
                if block.as_bytes() != [0x0a, 0x02, 0x08, 0x01] {
                    return Err(restore());
                }
                Ok(())
            }
            _ => Err(restore()),
        }
    }

    /// Checks the service's data before changing the node or starting cleanup.
    pub async fn prepare_managed(settings: KuboSettings, data: &Path) -> Result<Kubo, KuboError> {
        if settings.repo != data.join("ipfs") || settings.secret_file != data.join("keys/kubo-api.secret") {
            return Err(invalid("the IPFS paths must belong to this data folder"));
        }
        plain(data, true)?;
        fs::create_dir_all(data).map_err(super::io_err("creating the data folder"))?;
        let path = data.join("ipfs-service.lock");
        plain(&path, false)?;
        let file = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)
            .map_err(super::io_err("opening the IPFS service lock"))?;
        file.try_lock().map_err(|_| invalid("another service holds the IPFS data folder"))?;
        let mut guard = Managed { lock: file, child: Activity::Idle, data: data.to_owned() };
        guard.paths()?;
        let existing = plain(&settings.repo.join("config"), false)?;
        if existing {
            guard.owner(None)?;
        } else if settings.repo.try_exists().map_err(super::io_err("checking the IPFS folder"))?
            && fs::read_dir(&settings.repo).map_err(super::io_err("reading the IPFS folder"))?.next().is_some()
        {
            return Err(invalid("an existing IPFS folder has no configuration"));
        }
        let list = data.join("db/pins.json");
        let missing = !plain(&list, false)?;
        if !missing {
            PinList::read_existing(&list).map_err(list_error)?;
        } else if existing {
            Self::verify_empty(&settings, &mut guard).await?;
        }
        if missing {
            fs::create_dir_all(data.join("db")).map_err(list_error)?;
            PinList::default().save(&list).map_err(list_error)?;
        }
        let mut node = Self::prepare_in(settings, Some(&mut guard)).await?;
        guard.recheck(&node.peer_id)?;
        node.managed = Some(guard);
        Ok(node)
    }
}

/// A process can briefly hold a copy of the file description before exec.
/// Model the lifetime of that copy without relying on process timing.
#[cfg(test)]
mod tests {
    use std::fs::File;

    fn handle(dir: &crate::fake_kubo::TempDir) -> File {
        File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.path().join("ipfs-service.lock"))
            .unwrap()
    }

    fn busy(file: &File) {
        assert!(matches!(file.try_lock(), Err(std::fs::TryLockError::WouldBlock)));
    }

    #[cfg(unix)]
    #[test]
    fn a_copy_keeps_the_lock_after_a_plain_close() {
        let dir = crate::fake_kubo::TempDir::new("plain-close");
        let owner = handle(&dir);
        owner.try_lock().unwrap();
        let copy = owner.try_clone().unwrap();
        let next = handle(&dir);
        busy(&next);
        drop(owner);
        busy(&next);
        drop(copy);
        next.try_lock().unwrap();
    }

    #[test]
    fn dropping_the_guard_releases_only_the_current_owners_lock() {
        let dir = crate::fake_kubo::TempDir::new("unlock");
        let lock = handle(&dir);
        lock.try_lock().unwrap();
        let mut owner = super::Managed { lock, data: dir.path().to_owned(), child: super::Activity::Idle };
        let copy = owner.lock.try_clone().unwrap();
        let next = handle(&dir);
        owner.started();
        busy(&next);
        owner.reaped();
        busy(&next);
        drop(owner);
        next.try_lock().unwrap();
        drop(copy);
        let third = handle(&dir);
        busy(&third);
        next.unlock().unwrap();
        third.try_lock().unwrap();
    }

    #[tokio::test]
    async fn the_guard_stays_exclusive_through_stop_and_restart() {
        let dir = crate::fake_kubo::TempDir::new("guard-restart");
        let settings = super::super::tests::fake_settings(&dir);
        let mut node = super::Kubo::prepare_managed(settings, dir.path()).await.unwrap();
        let copy = node.managed.as_ref().unwrap().lock.try_clone().unwrap();
        let other = handle(&dir);
        for _ in 0..2 {
            node.start().await.unwrap();
            assert!(node.is_running());
            busy(&other);
            node.stop().await.unwrap();
            assert!(!node.is_running());
            busy(&other);
        }
        drop(node);
        other.try_lock().unwrap();
        drop(copy);
        busy(&handle(&dir));
    }

    #[cfg(unix)]
    #[test]
    fn a_later_exit_cannot_clear_an_unconfirmed_wait() {
        let dir = crate::fake_kubo::TempDir::new("uncertain");
        let lock = handle(&dir);
        lock.try_lock().unwrap();
        let mut owner = super::Managed { lock, data: dir.path().to_owned(), child: super::Activity::Idle };
        let copy = owner.lock.try_clone().unwrap();
        let next = handle(&dir);
        owner.started();
        owner.started();
        owner.reaped();
        drop(owner);
        busy(&next);
        drop(copy);
        next.try_lock().unwrap();
    }
}
