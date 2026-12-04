//! Firecracker's jailer, which [`crate::firecracker`] starts each VM's
//! Firecracker through when the config asks for it. The jailer runs as
//! root, then:
//!
//! - makes a chroot, `<sessions_dir>/.jail/firecracker/<jail ID>/root`,
//!   copies Firecracker's program into it and makes `/dev/kvm` and
//!   `/dev/net/tun` there, and nothing else;
//! - makes the cgroup `ai6529/<jail ID>` with the session's CPU, memory
//!   and process limits, and moves itself into it;
//! - enters a new mount namespace and pivots into the chroot, then a new
//!   PID namespace, in which Firecracker is PID 1;
//! - drops to a user and group of the VM's own, and becomes Firecracker,
//!   which applies its default seccomp filters to each of its threads.
//!
//! The backend puts hard links into the chroot first: the image, the
//! workspace, the kernel and the snapshot files a VM needs, at the paths
//! the VM's configuration names relative to the chroot's root. A hard
//! link needs the chroot on the same file system as those files, which is
//! why the chroot is inside the sessions folder. An image or a kernel on
//! another file system is copied in once, into `.jail/files`, and linked
//! from there.
//!
//! The jailer needs root, and cgroup v2 for the limits. [`check`] says why
//! it can't run, and the config says whether sessions then run without it
//! or not at all.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::privileged::CGROUP_ROOT;
use crate::runner::HostCommand;
use crate::spec::{Limits, SessionId};

/// Where every VM's chroot goes, inside the sessions folder.
pub const JAIL_DIR: &str = ".jail";

/// Firecracker's program as the jailer gets it: a link in
/// `<JAIL_DIR>/files`. Its name names the folder the chroots are in.
pub const EXEC_NAME: &str = "firecracker";

/// The first user and group ID a jailed VM runs as. Session `n` of the
/// session range runs as this plus `n`; the templates and the warm pool,
/// which belong to no session, use IDs past the range's last slot.
pub const DEFAULT_UID_BASE: u32 = 6_529_000;

/// IDs past the session range's slots, for VMs that belong to no session.
pub const SPARE_IDS: u32 = 16_384;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JailerConfig {
    /// The jailer's program, from the same release as Firecracker's.
    pub jailer: String,
    /// The first of the user and group IDs jailed VMs run as.
    #[serde(default = "default_uid_base")]
    pub uid_base: u32,
    /// Refuse sessions when the jailer can't run here, in place of
    /// running them without it.
    #[serde(default)]
    pub required: bool,
    /// Run sessions from the network without the jailer too, when it can't
    /// run here. Without this, only this computer's own sessions run
    /// without it.
    #[serde(default)]
    pub network_without: bool,
}

fn default_uid_base() -> u32 {
    DEFAULT_UID_BASE
}

impl Default for JailerConfig {
    fn default() -> Self {
        JailerConfig {
            jailer: "/usr/local/bin/jailer".into(),
            uid_base: DEFAULT_UID_BASE,
            required: false,
            network_without: false,
        }
    }
}

/// Whether the backend runs Firecracker through the jailer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JailState {
    /// The config asks for no jailer.
    Off,
    /// Every VM runs under the jailer.
    On(Jailer),
    /// The config asks for the jailer, it can't run here, and the config
    /// lets sessions run without it.
    Without(String),
    /// The config asks for the jailer, it can't run here, and the config
    /// refuses sessions without it.
    Refused(String),
}

/// A jailer that can run here, and what its chroots are named after.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Jailer {
    pub config: JailerConfig,
    /// Firecracker's program, its links followed.
    pub program: String,
    /// The link to it that the jailer gets, and copies into each chroot.
    pub exec_file: String,
    /// That program's file name, which names the chroot's folder.
    pub exec_name: String,
    /// `<sessions_dir>/.jail`.
    pub base: String,
}

/// One VM's chroot, user and cgroup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Jail {
    /// The jailer's `--id`: letters, digits and '-'.
    pub id: String,
    /// `<base>/<exec name>/<id>`, which goes when the VM ends.
    pub dir: String,
    /// `<dir>/root`, the VM's `/`.
    pub root: String,
    pub uid: u32,
    pub gid: u32,
}

/// The hex characters of SHA-256 in a session's jail ID: 80 bits, too
/// many to search for a second session ID with the same jail ID.
const SESSION_ID_HEX: usize = 20;

/// The longest jail ID the backend uses: a session's or a template's, a
/// letter and 20 hex characters. A warm pool VM's is at most 16.
pub const LONGEST_ID: usize = 1 + SESSION_ID_HEX;

/// A short jail ID for a session, the same at every start: the Unix
/// sockets in its chroot must fit the kernel's 108 bytes, so the ID can't
/// be the session's, which may be 64 characters long.
pub fn session_jail_id(id: &SessionId) -> String {
    format!("s{}", &crate::workspace::hex(&Sha256::digest(id.as_str().as_bytes()))[..SESSION_ID_HEX])
}

impl Jailer {
    pub fn jail(&self, id: &str, uid: u32) -> Jail {
        let dir = format!("{}/{}/{id}", self.base, self.exec_name);
        Jail { id: id.to_string(), root: format!("{dir}/root"), dir, uid, gid: uid }
    }

    /// The jail of session slot `index`.
    pub fn uid_for_slot(&self, index: u16) -> u32 {
        self.config.uid_base.saturating_add(u32::from(index))
    }

    /// The `n`th ID of the VMs that belong to no session.
    pub fn spare_uid(&self, n: u32) -> u32 {
        self.config.uid_base.saturating_add(SPARE_IDS).saturating_add(n % 65_536)
    }

    /// The jailer's command line for one VM: its chroot, its user, a cgroup
    /// at the session's limits, a new PID namespace, and Firecracker's API
    /// socket at the chroot's root.
    pub fn command(&self, jail: &Jail, limits: &Limits) -> HostCommand {
        let (quota, period) = cpu_max(limits);
        let parent = CGROUP_ROOT.trim_start_matches("/sys/fs/cgroup/");
        let mut args = vec![
            "--id".to_string(),
            jail.id.clone(),
            "--exec-file".into(),
            self.exec_file.clone(),
            "--uid".into(),
            jail.uid.to_string(),
            "--gid".into(),
            jail.gid.to_string(),
            "--chroot-base-dir".into(),
            self.base.clone(),
            "--cgroup-version".into(),
            "2".into(),
            "--parent-cgroup".into(),
            parent.to_string(),
        ];
        for value in [
            format!("cpu.max={quota} {period}"),
            format!("memory.max={}", vm_memory_max(limits)),
            "memory.swap.max=0".to_string(),
            format!("pids.max={}", vm_threads(limits)),
        ] {
            args.push("--cgroup".into());
            args.push(value);
        }
        args.extend(["--new-pid-ns".to_string(), "--".into(), "--api-sock".into(), format!("/{API_SOCKET}")]);
        HostCommand::privileged(&self.config.jailer, args)
    }

    /// Puts the link to Firecracker's program where the jailer looks for
    /// it, replacing one there with `fresh`, else only when it's gone, as
    /// after the sandbox helper clears the sessions folder at its start.
    pub fn link_program(&self, fresh: bool) -> std::io::Result<()> {
        if !fresh && std::path::Path::new(&self.exec_file).is_file() {
            return Ok(());
        }
        std::fs::create_dir_all(format!("{}/files", self.base))?;
        let _ = std::fs::remove_file(&self.exec_file);
        std::fs::hard_link(&self.program, &self.exec_file)
            .or_else(|_| std::fs::copy(&self.program, &self.exec_file).map(|_| ()))
    }

    /// The file where the jailer writes Firecracker's PID, outside its
    /// PID namespace.
    pub fn pid_file(&self, jail: &Jail) -> String {
        format!("{}/{}.pid", jail.root, self.exec_name)
    }
}

/// Firecracker's API socket, at a VM folder's root.
pub const API_SOCKET: &str = "firecracker.sock";

/// The CPU quota and period, in microseconds, for a session's limit.
pub fn cpu_max(limits: &Limits) -> (u64, u64) {
    let period = 100_000u64;
    (u64::from(limits.cpu_millis) * period / 1000, period)
}

/// The VM's memory plus what Firecracker itself takes beside it.
pub fn vm_memory_max(limits: &Limits) -> u64 {
    limits.memory_bytes + 64 * 1024 * 1024
}

/// One thread per vCPU, plus Firecracker's API and I/O threads.
pub fn vm_threads(limits: &Limits) -> u32 {
    limits.vcpus() + 16
}

/// Whether the jailer can run here, and if not, why, in words for the
/// Provider page and the log. `sessions_dir` is where the chroots go.
pub fn check(config: &JailerConfig, firecracker: &str, sessions_dir: &str) -> Result<Jailer, String> {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt;
        // /proc/self belongs to the process's effective user.
        match std::fs::metadata("/proc/self") {
            Ok(m) if m.uid() == 0 => {}
            Ok(m) => {
                return Err(format!(
                    "this process runs as user {}, and Firecracker's jailer needs root; the sandbox helper runs as \
                     root",
                    m.uid()
                ))
            }
            Err(e) => return Err(format!("cannot tell which user this process runs as: {e}")),
        }
        let controllers = std::fs::read_to_string("/sys/fs/cgroup/cgroup.controllers").map_err(|_| {
            "this computer has no cgroup v2 at /sys/fs/cgroup, which the jailer's limits need".to_string()
        })?;
        for c in ["cpu", "memory", "pids"] {
            if !controllers.split_whitespace().any(|w| w == c) {
                return Err(format!("cgroup v2 here has no {c} controller, which the jailer's limits need"));
            }
        }
        if !std::path::Path::new(&config.jailer).is_file() {
            return Err(format!("the jailer's program, {}, isn't there", config.jailer));
        }
        let exec =
            std::fs::canonicalize(firecracker).map_err(|e| format!("Firecracker's program {firecracker}: {e}"))?;
        // The jailer names each chroot's folder after the program it copies,
        // and takes only one with "firecracker" in its name. A link of that
        // name keeps the chroots' socket paths short, whatever the
        // release's file is called.
        let base = format!("{}/{JAIL_DIR}", sessions_dir.trim_end_matches('/'));
        let exec_file = format!("{base}/files/{EXEC_NAME}");
        let jailer = Jailer {
            config: config.clone(),
            program: exec.to_string_lossy().into_owned(),
            exec_file,
            exec_name: EXEC_NAME.into(),
            base,
        };
        jailer.link_program(true).map_err(|e| format!("cannot put Firecracker's program in {}: {e}", jailer.base))?;
        // The longest socket path in a chroot, against the kernel's limit.
        let root = jailer.jail(&"0".repeat(LONGEST_ID), 0).root;
        let longest = [API_SOCKET, "v.sock_3128"]
            .iter()
            .map(|name| format!("{root}/{name}"))
            .max_by_key(String::len)
            .unwrap_or_default();
        if longest.len() >= 108 {
            return Err(format!(
                "a VM's sockets in its chroot would be {} bytes long, past the kernel's 107: {longest}; a sessions \
                 folder with a shorter path fixes it",
                longest.len()
            ));
        }
        Ok(jailer)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (config, firecracker, sessions_dir);
        Err("Firecracker's jailer runs on Linux only".into())
    }
}

/// What the backend runs Firecracker under, from its config.
pub fn decide(config: Option<&JailerConfig>, firecracker: &str, sessions_dir: &str) -> JailState {
    let Some(config) = config else { return JailState::Off };
    match check(config, firecracker, sessions_dir) {
        Ok(j) => JailState::On(j),
        Err(why) if config.required => JailState::Refused(format!(
            "Firecracker's jailer can't run here ({why}), and the config refuses sessions without it"
        )),
        Err(why) => JailState::Without(format!(
            "sessions run without Firecracker's jailer, since it can't run here: {why}; Firecracker then runs as \
             this process's user, outside a chroot"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jailer() -> Jailer {
        Jailer {
            config: JailerConfig { jailer: "/opt/fc/jailer".into(), required: true, ..Default::default() },
            program: "/opt/fc/firecracker-v1.18.0-x86_64".into(),
            exec_file: "/srv/s/.jail/files/firecracker".into(),
            exec_name: "firecracker".into(),
            base: "/srv/s/.jail".into(),
        }
    }

    #[test]
    fn a_session_jail_id_is_the_known_answer() {
        // "s" and the first 20 hex digits of SHA-256 of "session-1", from hashlib.
        assert_eq!(session_jail_id(&SessionId::new("session-1").unwrap()), "s84097828fc31a8c8d292");
    }

    #[test]
    fn a_session_jail_has_a_short_id_and_its_slots_user() {
        let j = jailer();
        let id = session_jail_id(&SessionId::new(&"w".repeat(64)).unwrap());
        assert_eq!(id.len(), LONGEST_ID, "80 bits of SHA-256 after the s");
        assert!(id.bytes().all(|b| b.is_ascii_alphanumeric()));
        assert_eq!(id, session_jail_id(&SessionId::new(&"w".repeat(64)).unwrap()), "the same at every start");
        let jail = j.jail(&id, j.uid_for_slot(3));
        assert_eq!(jail.root, format!("/srv/s/.jail/firecracker/{id}/root"));
        assert_eq!((jail.uid, jail.gid), (6_529_003, 6_529_003));
        assert_eq!(j.spare_uid(0), 6_529_000 + SPARE_IDS);
        let last_slot = crate::net::SessionNet::SLOTS - 1;
        assert!(j.spare_uid(0) > j.uid_for_slot(last_slot), "past every session's slot");
    }

    #[test]
    fn the_jailers_command_line_carries_the_limits() {
        let j = jailer();
        let jail = j.jail("s0123456789a", 6_529_007);
        let limits = Limits { cpu_millis: 1500, memory_bytes: 1 << 30, disk_bytes: 1 << 30, pids: 256 };
        let cmd = j.command(&jail, &limits);
        assert!(cmd.privileged);
        assert_eq!(
            cmd.shell_line(),
            "/opt/fc/jailer --id s0123456789a --exec-file /srv/s/.jail/files/firecracker --uid 6529007 \
             --gid 6529007 --chroot-base-dir /srv/s/.jail --cgroup-version 2 --parent-cgroup ai6529 \
             --cgroup 'cpu.max=150000 100000' --cgroup memory.max=1140850688 --cgroup memory.swap.max=0 \
             --cgroup pids.max=18 --new-pid-ns -- --api-sock /firecracker.sock"
        );
        assert_eq!(j.pid_file(&jail), format!("{}/firecracker.pid", jail.root));
    }

    #[test]
    fn a_jailer_that_cant_run_refuses_or_runs_without_as_configured() {
        assert_eq!(decide(None, "/x/firecracker", "/srv/s"), JailState::Off);
        let missing =
            JailerConfig { jailer: "/no/such/jailer".into(), uid_base: 1, required: true, network_without: false };
        match decide(Some(&missing), "/x/firecracker", "/srv/s") {
            JailState::Refused(why) => assert!(why.contains("refuses sessions without it"), "{why}"),
            other => panic!("{other:?}"),
        }
        let lenient = JailerConfig { required: false, ..missing };
        match decide(Some(&lenient), "/x/firecracker", "/srv/s") {
            JailState::Without(why) => assert!(why.contains("run without Firecracker's jailer"), "{why}"),
            other => panic!("{other:?}"),
        }
    }
}
