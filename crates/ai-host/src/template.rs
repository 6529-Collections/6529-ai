//! Templates: snapshots of a booted, idle Firecracker guest that new
//! sessions start from instead of booting.
//!
//! A template boots the session's kernel and image with
//! `ai6529.template=1` and no session in it: no workspace mounted, no
//! address, no session cgroup, and no secret of anyone's. Once its agent
//! answers, it drops its caches and the backend writes the VM's memory and
//! state to `<sessions_dir>/.templates/<key>/`. A new session's
//! Firecracker loads those files, with the session's own tap device and
//! vsock socket in place of the template's, and the agent adopts the guest
//! ([`crate::agent::AgentOp::Adopt`]): the host's clock and randomness, a
//! reseed, a new machine ID, the session's host name, address, workspace
//! and process limit.
//!
//! A snapshot holds the VM's vCPUs and memory, and names its disks, so a
//! template serves one [`TemplateKey`]: one Firecracker, kernel and image,
//! one shape of VM, and one host's proxy address and agent port. A key
//! that changes, as when the guest pin or Firecracker's version does,
//! names another folder, and the backend builds that one the first time a
//! session needs it; the old one is deleted then. Templates are this
//! computer's cache: nothing ships or commits them.
//!
//! Only the shapes the offer's config gives ([`Shape`]) get templates, one
//! build runs at a time ([`MAX_BUILDS`]), and the folder keeps at most
//! [`MAX_TEMPLATES`]: what a requester asks for can't make the backend
//! build template after template.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::firecracker::{ApiCall, FirecrackerConfig, GUEST_CID, ROOTFS, VSOCK, WORKSPACE_IMAGE};
use crate::spec::SessionSpec;
use crate::workspace::hex;

/// Where templates are kept, inside the sessions folder.
pub const TEMPLATES_DIR: &str = ".templates";
/// Where the warm pool's VMs work, without the jailer.
pub const POOL_DIR: &str = ".pool";
/// A template's files, in its folder.
pub const STATE: &str = "template.vmstate";
pub const MEMORY: &str = "template.memory";
pub const KEY_FILE: &str = "key.json";
/// Every template's guest has this MAC address, and so does each session
/// restored from one: each sits alone on its own tap device.
pub const TEMPLATE_MAC: &str = "06:65:29:ff:ff:fe";
/// Templates built at once, in this process.
pub const MAX_BUILDS: usize = 1;
/// Templates kept in the templates folder. A new one takes the place of
/// the one used least recently that this process isn't using.
pub const MAX_TEMPLATES: usize = 8;

/// A shape of VM that templates are built for: what of a session's limits
/// its snapshot holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shape {
    pub vcpus: u32,
    pub memory_mib: u64,
    pub disk_bytes: u64,
}

impl Shape {
    pub fn of(limits: &crate::spec::Limits) -> Shape {
        Shape { vcpus: limits.vcpus(), memory_mib: limits.memory_mib(), disk_bytes: limits.disk_bytes }
    }
}

/// Everything a template's snapshot depends on. Two sessions whose keys
/// match can start from the same template.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemplateKey {
    /// The key's version. 2: the VM names its files relative to its
    /// folder, and the key leaves out the image's digest, which a
    /// requester names.
    pub layout: u32,
    /// SHA-256 of Firecracker's program and of the kernel.
    pub firecracker: String,
    pub kernel: String,
    /// The image: where it is, and its size and time, so an image replaced
    /// in place makes a new key.
    pub image_path: String,
    pub image_bytes: u64,
    pub image_modified_ms: u64,
    pub vcpus: u32,
    pub memory_mib: u64,
    /// The workspace's size, which the guest's kernel learns at boot.
    pub disk_bytes: u64,
    pub vsock_egress: bool,
    pub proxy: String,
    pub agent_port: u32,
    pub init: String,
}

impl TemplateKey {
    /// The key's folder name: 16 hex digits of its SHA-256.
    pub fn id(&self) -> String {
        let json = serde_json::to_vec(self).unwrap_or_default();
        hex(&Sha256::digest(&json))[..16].to_string()
    }

    /// Whether `other` is this key's template for an older Firecracker,
    /// kernel or image at the same path, which this one replaces.
    pub fn replaces(&self, other: &TemplateKey) -> bool {
        self.image_path == other.image_path
            && (self.firecracker != other.firecracker
                || self.kernel != other.kernel
                || self.image_bytes != other.image_bytes
                || self.image_modified_ms != other.image_modified_ms
                || self.layout != other.layout)
    }
}

/// A template's boot arguments: those of a session, without its address,
/// workspace and process limit, and with `ai6529.template=1`.
pub fn boot_args(config: &FirecrackerConfig, proxy: &str) -> String {
    let network =
        if config.vsock_egress { format!(" ai6529.egress_port={}", crate::net::PROXY_PORT) } else { String::new() };
    format!(
        "console=ttyS0 reboot=k panic=1 pci=off init_on_free=1 ro root=/dev/vda rootfstype=ext4 init={init} \
         ai6529.template=1{network} ai6529.proxy=http://{proxy} ai6529.agent_port={port}",
        init = config.init,
        port = config.agent_port,
    )
}

fn put(path: &str, body: Value) -> ApiCall {
    ApiCall { method: "PUT".into(), path: path.into(), body }
}

/// The calls that configure and boot a template's VM. `kernel` is the
/// kernel's path as Firecracker sees it, and `tap` the spare tap device
/// it boots with when sessions have one.
pub fn api_calls(config: &FirecrackerConfig, key: &TemplateKey, kernel: &str, tap: Option<&str>) -> Vec<ApiCall> {
    let mut calls = vec![
        put("/machine-config", json!({ "vcpu_count": key.vcpus, "mem_size_mib": key.memory_mib, "smt": false })),
        put("/boot-source", json!({ "kernel_image_path": kernel, "boot_args": boot_args(config, &key.proxy) })),
        put(
            "/drives/rootfs",
            json!({ "drive_id": "rootfs", "path_on_host": ROOTFS, "is_root_device": true, "is_read_only": true }),
        ),
        put(
            "/drives/workspace",
            json!({
                "drive_id": "workspace", "path_on_host": WORKSPACE_IMAGE, "is_root_device": false, "is_read_only": false
            }),
        ),
    ];
    if let Some(tap) = tap {
        calls.push(put(
            "/network-interfaces/eth0",
            json!({ "iface_id": "eth0", "guest_mac": TEMPLATE_MAC, "host_dev_name": tap }),
        ));
    }
    calls.push(put("/vsock", json!({ "guest_cid": GUEST_CID, "uds_path": VSOCK })));
    calls.push(put("/actions", json!({ "action_type": "InstanceStart" })));
    calls
}

/// The spare tap device a template with key `id` boots with.
pub fn template_tap(id: &str) -> String {
    format!("fc6529b{}", &id[..8.min(id.len())])
}

/// A template on disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TemplateFiles {
    pub key: TemplateKey,
    pub dir: String,
}

impl TemplateFiles {
    pub fn state(&self) -> String {
        format!("{}/{STATE}", self.dir)
    }

    pub fn memory(&self) -> String {
        format!("{}/{MEMORY}", self.dir)
    }
}

/// Where a template stands in this process.
#[derive(Clone, Debug)]
pub enum TemplateState {
    Building,
    Ready(Arc<TemplateFiles>),
    /// It couldn't be built; sessions of its key boot until the backend
    /// starts again.
    Failed(String),
}

/// The templates this backend knows of, by key.
#[derive(Default)]
pub struct Templates {
    states: Mutex<HashMap<String, TemplateState>>,
    /// SHA-256 of files by path, size and time.
    hashes: Mutex<HashMap<(String, u64, u64), String>>,
}

impl Templates {
    pub fn state(&self, id: &str) -> Option<TemplateState> {
        self.states.lock().unwrap_or_else(|e| e.into_inner()).get(id).cloned()
    }

    pub fn set(&self, id: &str, state: TemplateState) {
        self.states.lock().unwrap_or_else(|e| e.into_inner()).insert(id.to_string(), state);
    }

    /// Marks the key as building unless something already stands for it
    /// or [`MAX_BUILDS`] builds run, and says whether the caller is the one
    /// to build it.
    pub fn claim_build(&self, id: &str) -> bool {
        let mut states = self.states.lock().unwrap_or_else(|e| e.into_inner());
        let building = states.values().filter(|s| matches!(s, TemplateState::Building)).count();
        if states.contains_key(id) || building >= MAX_BUILDS {
            return false;
        }
        states.insert(id.to_string(), TemplateState::Building);
        true
    }

    /// The SHA-256 of a file, worked out once for each size and time.
    pub fn file_sha256(&self, path: &str) -> std::io::Result<String> {
        let meta = std::fs::metadata(path)?;
        let key = (path.to_string(), meta.len(), modified_ms(&meta));
        if let Some(h) = self.hashes.lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
            return Ok(h.clone());
        }
        let (digest, _) = crate::workspace::sha256_of(std::fs::File::open(path)?)?;
        self.hashes.lock().unwrap_or_else(|e| e.into_inner()).insert(key, digest.clone());
        Ok(digest)
    }

    /// The template key of a session.
    pub fn key(&self, config: &FirecrackerConfig, spec: &SessionSpec, proxy: &str) -> std::io::Result<TemplateKey> {
        let image = std::fs::metadata(&spec.image.path)?;
        Ok(TemplateKey {
            layout: 2,
            firecracker: self.file_sha256(&config.firecracker)?,
            kernel: self.file_sha256(&config.kernel)?,
            image_path: spec.image.path.clone(),
            image_bytes: image.len(),
            image_modified_ms: modified_ms(&image),
            vcpus: spec.limits.vcpus(),
            memory_mib: spec.limits.memory_mib(),
            disk_bytes: spec.limits.disk_bytes,
            vsock_egress: config.vsock_egress,
            proxy: proxy.to_string(),
            agent_port: config.agent_port,
            init: config.init.clone(),
        })
    }
}

fn modified_ms(meta: &std::fs::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// The end of the name of a folder where this process builds a template:
/// `.<key>.<PID>.building`.
pub fn building_suffix() -> String {
    format!(".{}.building", std::process::id())
}

/// Reads a template's files once, so they are in the host's page cache
/// before the first session maps them: without it, that session's guest
/// waited for the disk at each page it touched first, and started in about
/// 250 ms against 50 to 70 for the ones after it. The memory file's holes
/// read as zeros without the disk.
pub fn warm(files: &TemplateFiles) {
    for path in [files.state(), files.memory()] {
        if let Err(e) = std::fs::File::open(&path).and_then(|mut f| std::io::copy(&mut f, &mut std::io::sink())) {
            log::warn!("{path} isn't in the page cache: {e}");
        }
    }
}

/// A template already on disk from an earlier run, if its key file
/// matches.
pub fn on_disk(templates_dir: &str, key: &TemplateKey) -> Option<TemplateFiles> {
    let dir = format!("{templates_dir}/{}", key.id());
    let found: TemplateKey = serde_json::from_slice(&std::fs::read(format!("{dir}/{KEY_FILE}")).ok()?).ok()?;
    let files = TemplateFiles { key: found, dir };
    let whole = std::path::Path::new(&files.state()).is_file() && std::path::Path::new(&files.memory()).is_file();
    (files.key == *key && whole).then_some(files)
}

/// Deletes the templates used least recently until a new one leaves at
/// most [`MAX_TEMPLATES`], sparing the folders `in_use` names. Says why
/// not when those in use fill it.
pub fn make_room(templates_dir: &str, in_use: &dyn Fn(&str) -> bool) -> Result<(), String> {
    let Ok(entries) = std::fs::read_dir(templates_dir) else { return Ok(()) };
    let mut found: Vec<(std::time::SystemTime, String)> = entries
        .flatten()
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.') && e.path().is_dir())
        .map(|e| {
            let used = std::fs::metadata(e.path().join(KEY_FILE)).and_then(|m| m.modified());
            // Named as the backend names a template's folder.
            (used.unwrap_or(std::time::UNIX_EPOCH), format!("{templates_dir}/{}", e.file_name().to_string_lossy()))
        })
        .collect();
    found.sort();
    let mut over = (found.len() + 1).saturating_sub(MAX_TEMPLATES);
    for (_, path) in found {
        if over == 0 {
            break;
        }
        if in_use(&path) {
            continue;
        }
        match std::fs::remove_dir_all(&path) {
            Ok(()) => log::info!("deleted the template {path}, used least recently, to keep {MAX_TEMPLATES}"),
            Err(e) => return Err(format!("cannot delete the template {path}: {e}")),
        }
        over -= 1;
    }
    match over {
        0 => Ok(()),
        _ => Err(format!("the templates in use fill the templates folder's {MAX_TEMPLATES}")),
    }
}

/// Marks a template as used now, so [`make_room`] deletes others first.
pub fn touch(files: &TemplateFiles) {
    let key = format!("{}/{KEY_FILE}", files.dir);
    if let Ok(f) = std::fs::File::options().append(true).open(&key) {
        let _ = f.set_modified(std::time::SystemTime::now());
    }
}

/// Deletes the templates `key` replaces, and folders that a build which
/// never finished left.
pub fn sweep(templates_dir: &str, key: &TemplateKey) {
    let Ok(entries) = std::fs::read_dir(templates_dir) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        let stale = if name.ends_with(".building") {
            // Builds in this process carry its PID; another's are a run
            // before's, which ended part way.
            !name.ends_with(&building_suffix())
        } else {
            std::fs::read(path.join(KEY_FILE))
                .ok()
                .and_then(|b| serde_json::from_slice::<TemplateKey>(&b).ok())
                .is_some_and(|old| key.replaces(&old))
        };
        if stale {
            match std::fs::remove_dir_all(&path) {
                Ok(()) => {
                    log::info!("deleted the template {}, which the guest or Firecracker replaced", path.display())
                }
                Err(e) => log::warn!("cannot delete the old template {}: {e}", path.display()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key() -> TemplateKey {
        TemplateKey {
            layout: 2,
            firecracker: "aa".repeat(32),
            kernel: "bb".repeat(32),
            image_path: "/srv/images/debian.ext4".into(),
            image_bytes: 430_964_736,
            image_modified_ms: 1_795_000_000_000,
            vcpus: 1,
            memory_mib: 512,
            disk_bytes: 256 << 20,
            vsock_egress: false,
            proxy: "10.65.255.254:3128".into(),
            agent_port: 6529,
            init: "/sbin/ai6529-init".into(),
        }
    }

    #[test]
    fn a_template_s_folder_is_the_known_answer() {
        // The first 16 hex digits of SHA-256 of the key's JSON, from hashlib.
        assert_eq!(key().id(), "3b5942d73ea00a86");
    }

    #[test]
    fn any_change_to_what_the_snapshot_holds_is_another_key() {
        let k = key();
        assert_eq!(k.id().len(), 16);
        assert_eq!(k.id(), key().id());
        let changes: [&dyn Fn(&mut TemplateKey); 7] = [
            &|k| k.firecracker = "dd".repeat(32),
            &|k| k.kernel = "dd".repeat(32),
            &|k| k.image_modified_ms += 1,
            &|k| k.memory_mib = 1024,
            &|k| k.vcpus = 2,
            &|k| k.disk_bytes += 1,
            &|k| k.vsock_egress = true,
        ];
        for change in changes {
            let mut other = key();
            change(&mut other);
            assert_ne!(other.id(), k.id(), "{other:?}");
        }
    }

    #[test]
    fn a_new_firecracker_or_guest_replaces_the_old_template_of_its_image() {
        let k = key();
        let mut older = key();
        older.firecracker = "00".repeat(32);
        assert!(k.replaces(&older));
        let mut guest = key();
        guest.image_bytes += 4096;
        assert!(k.replaces(&guest));
        let mut layout_1 = key();
        layout_1.layout = 1;
        assert!(k.replaces(&layout_1), "a key with the image's digest in it");
        // Another shape of the same image is a template of its own.
        let mut bigger = key();
        bigger.memory_mib = 2048;
        assert!(!k.replaces(&bigger));
        let mut elsewhere = older.clone();
        elsewhere.image_path = "/srv/images/other.ext4".into();
        assert!(!k.replaces(&elsewhere));
    }

    #[test]
    fn a_templates_boot_names_no_session() {
        let config = FirecrackerConfig::default();
        let args = boot_args(&config, "10.65.255.254:3128");
        assert!(args.contains(" ai6529.template=1 "), "{args}");
        for absent in ["ip=", "ai6529.workspace", "ai6529.pids", "egress_port"] {
            assert!(!args.contains(absent), "{args}");
        }
        let calls = api_calls(&config, &key(), "vmlinux", Some("fc6529b0123abcd"));
        let got = serde_json::to_value(&calls).unwrap();
        crate::fixtures::check("template.firecracker.json", &(serde_json::to_string_pretty(&got).unwrap() + "\n"));
        let vsock = FirecrackerConfig { vsock_egress: true, ..FirecrackerConfig::default() };
        assert!(boot_args(&vsock, "10.65.255.254:3128").contains(" ai6529.egress_port=3128 "));
        assert!(!api_calls(&vsock, &key(), "vmlinux", None).iter().any(|c| c.path.starts_with("/network")));
        assert_eq!(template_tap("0123456789abcdef"), "fc6529b01234567");
        assert!(template_tap("0123456789abcdef").len() <= 15, "an interface name fits in 15 bytes");
    }

    #[test]
    fn a_template_on_disk_counts_only_whole_and_with_its_own_key() {
        let root = std::env::temp_dir().join(format!("ai-host-templates-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.to_string_lossy().into_owned();
        let k = key();
        assert!(on_disk(&dir, &k).is_none());
        let folder = root.join(k.id());
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join(KEY_FILE), serde_json::to_vec(&k).unwrap()).unwrap();
        std::fs::write(folder.join(STATE), b"state").unwrap();
        assert!(on_disk(&dir, &k).is_none(), "no memory file yet");
        std::fs::write(folder.join(MEMORY), b"memory").unwrap();
        assert_eq!(on_disk(&dir, &k).unwrap().dir, format!("{dir}/{}", k.id()));

        // An older Firecracker's template of the same image goes, and so
        // does a build a run before left; another image's stays.
        let mut older = key();
        older.firecracker = "00".repeat(32);
        let mut other = key();
        other.image_path = "/srv/images/other.ext4".into();
        for k2 in [&older, &other] {
            let f = root.join(k2.id());
            std::fs::create_dir_all(&f).unwrap();
            std::fs::write(f.join(KEY_FILE), serde_json::to_vec(k2).unwrap()).unwrap();
        }
        std::fs::create_dir_all(root.join(".0123456789abcdef.1.building")).unwrap();
        let ours = root.join(format!(".fedcba9876543210{}", building_suffix()));
        std::fs::create_dir_all(&ours).unwrap();
        sweep(&dir, &k);
        assert!(!root.join(older.id()).exists());
        assert!(!root.join(".0123456789abcdef.1.building").exists());
        assert!(ours.exists(), "a build of this process's stays");
        assert!(root.join(other.id()).exists());
        assert!(folder.exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn one_build_runs_at_a_time() {
        let t = Templates::default();
        assert!(t.claim_build("/t/a"));
        assert!(!t.claim_build("/t/a"), "already building");
        assert!(!t.claim_build("/t/b"), "another key waits for the first build");
        t.set("/t/a", TemplateState::Failed("no".into()));
        assert!(t.claim_build("/t/b"));
    }

    #[test]
    fn the_templates_folder_keeps_at_most_its_most() {
        let root = std::env::temp_dir().join(format!("ai-host-template-room-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.to_string_lossy().into_owned();
        let start = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        for i in 0..MAX_TEMPLATES {
            let f = root.join(format!("{i:016x}"));
            std::fs::create_dir_all(&f).unwrap();
            let key = std::fs::File::create(f.join(KEY_FILE)).unwrap();
            key.set_modified(start + std::time::Duration::from_secs(i as u64)).unwrap();
        }
        std::fs::create_dir_all(root.join(format!(".0123456789abcdef{}", building_suffix()))).unwrap();
        // The oldest is in use, so the next oldest goes.
        let oldest = format!("{dir}/{:016x}", 0);
        make_room(&dir, &|p| p == oldest).unwrap();
        assert!(root.join(format!("{:016x}", 0)).exists());
        assert!(!root.join(format!("{:016x}", 1)).exists());
        assert!(root.join(format!("{:016x}", 2)).exists());
        // The new template lands, and the next build makes room again. A
        // template touched now is the last to go.
        let new = root.join("fedcba9876543210");
        std::fs::create_dir_all(&new).unwrap();
        std::fs::write(new.join(KEY_FILE), b"{}").unwrap();
        let files = TemplateFiles { key: key(), dir: format!("{dir}/{:016x}", 2) };
        touch(&files);
        make_room(&dir, &|p| p == oldest).unwrap();
        assert!(root.join(format!("{:016x}", 2)).exists());
        assert!(!root.join(format!("{:016x}", 3)).exists());
        // Another lands; when every template is in use, nothing goes.
        std::fs::create_dir_all(root.join("fedcba9876543211")).unwrap();
        let err = make_room(&dir, &|_| true).unwrap_err();
        assert!(err.contains("fill the templates folder"), "{err}");
        let _ = std::fs::remove_dir_all(&root);
    }
}
