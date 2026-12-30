//! `6529-ai sandbox-helper`: the root process that runs sessions' sandboxes
//! for a service that runs as its own user ([`ai_host::helper`]). The Linux
//! packages install it as `6529-ai-sandbox.service`, off until the person
//! turns it on.
//!
//! It reads the same config as the service, and takes from it the VM and
//! hosting offers that name a `backend`, whether the page has them on or
//! off: the service decides when to ask, and the helper decides what it
//! will run. Its images and workspaces are in its own folder, which only
//! root can change, unless the config names `images_dir` or
//! `workspaces_dir`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ai_host::gvisor::GpuHolds;
use ai_host::helper::{GpuBounds, Helper, HelperConfig, HelperOffer};
use ai_host::{
    privileged, Backend, FirecrackerBackend, FirecrackerConfig, GvisorBackend, GvisorConfig, ProcessRunner, Runner,
};
use ai_types::{Offer, Os};

use crate::config::Config;
use crate::offer_config::{HostOffer, Isolation, NOT_HERE};

/// Where the helper keeps its images, workspaces and work files: systemd's
/// `StateDirectory`, else this.
const STATE: &str = "/var/lib/6529-ai-sandbox";
/// Its socket's folder and runsc's state: systemd's `RuntimeDirectory`,
/// else this.
const RUNTIME: &str = "/run/6529-ai-sandbox";

/// runsc's state for a helper run outside systemd, as by hand. runsc
/// keeps a mount there, `null-netns`, and one left in `RUNTIME` by such a
/// run that was killed stops the unit from starting: systemd sets up the
/// unit's `RuntimeDirectory` by changing the owner of all it holds, and
/// can't change a mounted namespace's.
const RUNSC_BY_HAND: &str = "/run/6529-ai-sandbox-runsc";

pub const USAGE: &str = "usage: 6529-ai sandbox-helper [--config PATH] [--socket PATH]

Runs the sandbox helper, as root: it runs VM and hosting sessions' gVisor
sandboxes for the 6529 AI service, which runs as its own user, and takes
requests on a Unix socket only the service's group reaches. The config is
the service's; --socket is /run/6529-ai-sandbox/sandbox.sock unless set.";

fn dir_from_env(var: &str, fallback: &str) -> PathBuf {
    // systemd may list several folders, separated by colons; the first is
    // the helper's own.
    std::env::var(var)
        .ok()
        .and_then(|v| v.split(':').next().map(PathBuf::from))
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| PathBuf::from(fallback))
}

/// Runs the helper until SIGTERM or Ctrl-C, then ends every session but
/// the sleeping ones and takes their network down.
pub async fn run(config_path: &Path, socket: &Path) -> Result<(), String> {
    if !cfg!(target_os = "linux") {
        return Err(NOT_HERE.to_string());
    }
    #[cfg(unix)]
    if !rustix::process::geteuid().is_root() {
        return Err("the sandbox helper runs as root; the packages start it with: sudo systemctl enable --now \
             6529-ai-sandbox"
            .into());
    }
    let cfg = Config::load_for(config_path, Os::Linux)?;
    let state = dir_from_env("STATE_DIRECTORY", STATE);
    let runsc_state = runsc_state_dir(std::env::var_os("RUNTIME_DIRECTORY").is_some());
    let runner: Arc<ProcessRunner> = Arc::new(ProcessRunner::default());
    // Before any sandbox starts: a run before may have left runsc's mounts.
    clear_mounts(runner.as_ref(), &runsc_state).await;
    let mut offers = BTreeMap::new();
    // One GPU, one session, whichever offer's: both offers' backends hold
    // GPUs in one map.
    let gpu_holds = GpuHolds::default();
    for (offer, c) in [(Offer::Vm, &cfg.offers.vm), (Offer::Hosting, &cfg.offers.hosting)] {
        let name = ai_host::offer_name(offer);
        if c.backend.is_none() {
            continue;
        }
        c.check_on(name, Os::Linux).map_err(|e| format!("{}: {e}", config_path.display()))?;
        let images = c.images_dir.clone().unwrap_or_else(|| state.join("images"));
        let sessions = c.workspaces_dir.clone().unwrap_or_else(|| state.join("sessions"));
        make_dir(&images, 0o755).map_err(|e| format!("offers.{name}.images_dir: {e}"))?;
        make_dir(&sessions, 0o700).map_err(|e| format!("offers.{name}.workspaces_dir: {e}"))?;
        // A driver runsc doesn't support leaves this offer's sessions
        // without a GPU, and the service's start of the offer says why.
        let placed = placed_gpus(&cfg);
        let (nvidia, gpu, gpu_error) = match crate::offers::gpu_host(c, name, runner.as_ref(), &placed).await {
            Ok(Some((host, devices))) => {
                let bounds = GpuBounds { driver: host.driver.clone(), devices };
                (Some(host), Some(bounds), None)
            }
            Ok(None) => (None, None, None),
            Err(e) => {
                log::warn!("{e}");
                (None, None, Some(e))
            }
        };
        let backend = backend(c, &images, &sessions, &runsc_state, nvidia, gpu_holds.clone());
        log::info!(
            "the {name} offer: {} sessions at most, in {}, from the images in {}",
            c.max_sessions,
            backend.name(),
            images.display()
        );
        match backend.readiness() {
            Ok(notes) => notes.iter().for_each(|n| log::info!("the {name} offer: {n}")),
            Err(why) => log::error!("the {name} offer runs no session: {why}"),
        }
        offers.insert(
            offer,
            HelperOffer {
                sessions,
                backend,
                max: c.session.limits(),
                max_sessions: c.max_sessions,
                images,
                gpu,
                gpu_error,
            },
        );
    }
    if offers.is_empty() {
        return Err(format!(
            "{} names no backend for [offers.vm] or [offers.hosting], so the sandbox helper has nothing to run; \
             add backend = \"gvisor\"",
            config_path.display()
        ));
    }
    let work = state.join("work");
    make_dir(&work, 0o700)?;
    clean_up(runner.as_ref(), &cfg, &state).await;
    let helper = Arc::new(Helper::new(
        HelperConfig {
            offers,
            session_network: cfg.offers.session_network(),
            proxy_listen: match cfg.offers.internet_access.listen {
                Some(std::net::SocketAddr::V4(a)) => Some(a),
                _ => None,
            },
            runner: runner.clone(),
            work,
        },
        env!("CARGO_PKG_VERSION"),
    ));
    serve(helper.clone(), socket).await?;
    log::info!("the sandbox helper is stopping: ending every session");
    helper.net_down().await;
    clean_up(runner.as_ref(), &cfg, &state).await;
    clear_mounts(runner.as_ref(), &runsc_state).await;
    let _ = std::fs::remove_file(socket);
    log::info!("the sandbox helper stopped");
    Ok(())
}

#[cfg(unix)]
async fn serve(helper: Arc<Helper>, socket: &Path) -> Result<(), String> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let dir = socket.parent().unwrap_or(Path::new("/"));
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let _ = std::fs::remove_file(socket);
    let listener =
        tokio::net::UnixListener::bind(socket).map_err(|e| format!("cannot listen on {}: {e}", socket.display()))?;
    // The folder's permissions keep everyone but root and its group out; the
    // socket's own let that group connect.
    std::fs::set_permissions(socket, std::fs::Permissions::from_mode(0o660))
        .map_err(|e| format!("{}: {e}", socket.display()))?;
    let group = std::fs::metadata(socket).map_err(|e| format!("{}: {e}", socket.display()))?.gid();
    log::info!(
        "the sandbox helper {} listens on {}, for root and group {group}",
        env!("CARGO_PKG_VERSION"),
        socket.display()
    );
    let serving = tokio::spawn(ai_host::helper::serve(helper, listener, group));
    crate::wait_for_signal().await;
    serving.abort();
    Ok(())
}

#[cfg(not(unix))]
async fn serve(_helper: Arc<Helper>, _socket: &Path) -> Result<(), String> {
    Err(NOT_HERE.to_string())
}

fn make_dir(path: &Path, mode: u32) -> Result<(), String> {
    let under_unit = std::env::var_os("STATE_DIRECTORY").is_some();
    std::fs::create_dir_all(path).map_err(|e| dir_error(path, &e, "cannot make", under_unit))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
            .map_err(|e| dir_error(path, &e, "cannot set the permissions of", under_unit))?;
    }
    #[cfg(not(unix))]
    let _ = mode;
    Ok(())
}

/// Why the helper can't make a folder or set its permissions. Under the
/// packaged unit (`under_unit`), a read-only file system is most likely
/// the unit's `ProtectSystem=strict`, which leaves the helper only its own
/// folders to write in; the message says so, and what to do.
fn dir_error(path: &Path, e: &std::io::Error, what: &str, under_unit: bool) -> String {
    let mut why = format!("{what} {}: {e}", path.display());
    if under_unit && e.kind() == std::io::ErrorKind::ReadOnlyFilesystem {
        why.push_str(&format!(
            ". The packaged unit, 6529-ai-sandbox.service, lets the sandbox helper write only under {STATE} and \
             /run. Put the folder under {STATE}, or let the unit write to it with a drop-in that adds \
             ReadWritePaths={} (sudo systemctl edit 6529-ai-sandbox), then restart it",
            path.display()
        ));
    }
    why
}

/// runsc's `--root`: in the unit's `RuntimeDirectory` while systemd runs
/// the helper, which systemd removes when the unit stops; else a folder of
/// its own beside it ([`RUNSC_BY_HAND`]).
fn runsc_state_dir(under_unit: bool) -> PathBuf {
    if under_unit {
        dir_from_env("RUNTIME_DIRECTORY", RUNTIME).join("runsc")
    } else {
        PathBuf::from(RUNSC_BY_HAND)
    }
}

/// Unmounts what is mounted at or below `dir`, deepest first: runsc's
/// `null-netns`, which a run before may have left when it was killed.
async fn clear_mounts(runner: &dyn Runner, dir: &Path) {
    let Ok(info) = std::fs::read_to_string("/proc/self/mountinfo") else { return };
    for at in mounts_under(&info, dir) {
        let umount =
            ai_host::HostCommand::privileged("umount", ["--lazy".to_string(), at.to_string_lossy().into_owned()]);
        match runner.run(&umount, b"", Some(std::time::Duration::from_secs(30))).await {
            Ok(out) if out.code == Some(0) => log::info!("unmounted {}, which a run before left", at.display()),
            Ok(out) => log::warn!("cannot unmount {}: {}", at.display(), String::from_utf8_lossy(&out.stderr).trim()),
            Err(e) => log::warn!("cannot unmount {}: {e}", at.display()),
        }
    }
}

/// The mount points `mountinfo` (the text of /proc/self/mountinfo) lists
/// at or below `dir`, deepest first. Its fifth field is the mount point,
/// with a space, a tab, a newline and a backslash written in octal.
fn mounts_under(mountinfo: &str, dir: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = mountinfo
        .lines()
        .filter_map(|line| line.split(' ').nth(4))
        .map(|field| PathBuf::from(unescape_octal(field)))
        .filter(|p| p.starts_with(dir))
        .collect();
    found.sort_by_key(|p| std::cmp::Reverse(p.components().count()));
    found.dedup();
    found
}

/// A mountinfo field with its `\NNN` octal escapes read back.
fn unescape_octal(field: &str) -> String {
    let bytes = field.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let octal =
            bytes.get(i + 1..i + 4).filter(|d| bytes[i] == b'\\' && d.iter().all(|b| (b'0'..=b'7').contains(b)));
        match octal {
            Some(d) => {
                out.push((d[0] - b'0') * 64 + (d[1] - b'0') * 8 + (d[2] - b'0'));
                i += 4;
            }
            None => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The GPUs `[[serve]]` places models on, as its entries name them.
fn placed_gpus(cfg: &Config) -> Vec<String> {
    let mut out: Vec<String> = cfg
        .serve
        .iter()
        .filter_map(|s| s.gpus.as_deref())
        .flat_map(|g| g.split(',').map(|d| d.trim().to_string()))
        .filter(|d| !d.is_empty())
        .collect();
    out.sort();
    out.dedup();
    out
}

fn backend(
    c: &HostOffer,
    images: &Path,
    sessions: &Path,
    runsc_state: &Path,
    nvidia: Option<ai_host::NvidiaHost>,
    gpu_holds: GpuHolds,
) -> Arc<dyn Backend> {
    let sessions_dir = sessions.to_string_lossy().into_owned();
    let runner = ProcessRunner::default();
    match c.backend {
        Some(Isolation::Firecracker) => Arc::new(FirecrackerBackend::new(
            FirecrackerConfig {
                firecracker: c.firecracker().to_string_lossy().into_owned(),
                kernel: c.kernel.clone().unwrap_or_default().to_string_lossy().into_owned(),
                sessions_dir,
                jailer: c.jailer_config(),
                snapshots: c.snapshot_config(),
                ..FirecrackerConfig::default()
            },
            runner,
        )),
        _ => {
            let host_image = match ai_host::helper::make_host_image(images) {
                Ok(made) => made.map(|p| p.to_string_lossy().into_owned()),
                Err(e) => {
                    log::warn!("the image of this computer's programs can't be made in {}: {e}", images.display());
                    None
                }
            };
            Arc::new(
                GvisorBackend::new(
                    GvisorConfig {
                        runsc: c.runsc().to_string_lossy().into_owned(),
                        state_dir: runsc_state.to_string_lossy().into_owned(),
                        sessions_dir,
                        platform: c.platform(),
                        host_image,
                        nvidia,
                        ..GvisorConfig::default()
                    },
                    runner,
                )
                .with_gpu_holds(gpu_holds),
            )
        }
    }
}

/// Ends what a helper that stopped, or this one, left: sandboxes and their
/// cgroups, workspaces still mounted, the proxy's interface and the
/// firewall. Sandboxes leave the helper's own cgroup for theirs, so
/// systemd doesn't stop them with the helper; this does. A sleeping
/// session's folder stays: it runs no process, and its files are what a
/// wake needs.
async fn clean_up(runner: &dyn Runner, cfg: &Config, state: &Path) {
    let _ = ai_host::runner::execute(runner, &privileged::host_down()).await;
    kill_cgroups(Path::new(privileged::CGROUP_ROOT));
    // Both offers keep their sessions in one folder unless the config sets
    // one for each, so each folder is gone through once.
    let folders: std::collections::BTreeSet<_> = [&cfg.offers.vm, &cfg.offers.hosting]
        .into_iter()
        .map(|c| c.workspaces_dir.clone().unwrap_or_else(|| state.join("sessions")))
        .collect();
    for sessions in folders {
        clean_sessions(runner, &sessions, || std::fs::read_to_string("/proc/self/mountinfo")).await;
    }
}

fn may_remove(dir: &Path, id: &ai_host::SessionId) -> bool {
    if !ai_host::helper::owns_session_dir(dir, id) {
        return false;
    }
    // An interrupted sleep may have left only the temporary record.
    if !matches!(dir.join("sleep.json.tmp").symlink_metadata(), Err(e) if e.kind() == std::io::ErrorKind::NotFound) {
        return false;
    }
    match dir.join("sleep.json").symlink_metadata() {
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
        Ok(meta) if meta.is_file() => {
            let Some(parent) = dir.parent().and_then(Path::to_str) else { return false };
            let paths = ai_host::SessionPaths::new(parent, id);
            ai_host::sleep::read_record(&paths).is_some_and(|r| r.spec.id == *id && r.woken_ms.is_some())
        }
        _ => false,
    }
}

fn session_mounts(info: &str, dir: &Path) -> Option<Vec<PathBuf>> {
    if info.is_empty() || info.lines().any(|line| line.split(' ').nth(4).is_none_or(str::is_empty)) {
        return None;
    }
    Some(mounts_under(info, dir))
}

async fn clean_sessions(runner: &dyn Runner, sessions: &Path, mounts: impl Fn() -> std::io::Result<String>) {
    let Ok(sessions) = sessions.canonicalize() else { return };
    if sessions.to_str().is_none() {
        return;
    }
    let Ok(entries) = std::fs::read_dir(sessions) else { return };
    for entry in entries.flatten() {
        let dir = entry.path();
        let Some(name) = dir.file_name().and_then(|n| n.to_str()) else { continue };
        let Ok(id) = ai_host::SessionId::new(name) else { continue };
        if !entry.file_type().is_ok_and(|t| t.is_dir()) || !may_remove(&dir, &id) {
            continue;
        }
        let Some(points) = mounts().ok().and_then(|info| session_mounts(&info, &dir)) else { return };
        if !points.is_empty() {
            let mount = dir.join("workspace");
            if points.as_slice() != std::slice::from_ref(&mount) || !mount.symlink_metadata().is_ok_and(|m| m.is_dir())
            {
                continue;
            }
            let Some(path) = mount.to_str() else { continue };
            let umount = ai_host::HostCommand::privileged("umount", [path]);
            if !runner.run(&umount, b"", Some(std::time::Duration::from_secs(30))).await.is_ok_and(|o| o.success()) {
                continue;
            }
            let Some(remaining) = mounts().ok().and_then(|info| session_mounts(&info, &dir)) else { return };
            if !remaining.is_empty() || !may_remove(&dir, &id) {
                continue;
            }
        }
        match std::fs::remove_dir_all(&dir) {
            Ok(()) => log::info!("removed {}, which a run before left", dir.display()),
            Err(e) => log::warn!("cannot remove {}, which a run before left: {e}", dir.display()),
        }
    }
}

/// Kills every process in the cgroups under `root`, then removes them,
/// deepest first.
fn kill_cgroups(root: &Path) {
    let Ok(entries) = std::fs::read_dir(root) else { return };
    for entry in entries.flatten() {
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            kill_cgroups(&entry.path());
        }
    }
    if root == Path::new(privileged::CGROUP_ROOT) {
        let _ = std::fs::remove_dir(root);
        return;
    }
    let _ = std::fs::write(root.join("cgroup.kill"), "1");
    for _ in 0..50 {
        if std::fs::remove_dir(root).is_ok() {
            log::info!("ended the sandbox left in {}", root.display());
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    log::warn!("cannot remove the cgroup {}", root.display());
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    #[derive(Default)]
    struct RefuseUnmount(std::sync::Mutex<Vec<ai_host::HostCommand>>);

    impl ai_host::Runner for RefuseUnmount {
        fn run<'a>(
            &'a self,
            cmd: &'a ai_host::HostCommand,
            _: &'a [u8],
            _: Option<std::time::Duration>,
        ) -> ai_host::BoxFuture<'a, std::io::Result<ai_host::runner::CommandOutput>> {
            self.0.lock().unwrap().push(cmd.clone());
            Box::pin(async { Err(std::io::Error::other("busy")) })
        }
    }

    #[tokio::test]
    async fn cleanup_requires_ownership_and_a_known_sleep_and_mount_state() {
        use ai_host::helper::create_session_dir;
        use ai_host::SessionId;
        use std::fs;
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("ai-cleanup-{}-{stamp}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let runner = RefuseUnmount::default();
        for name in ["photos", "not a session", ".templates"] {
            fs::create_dir_all(root.join(name).join("workspace")).unwrap();
            fs::write(root.join(name).join("workspace.ext4"), b"keep").unwrap();
        }
        assert!(create_session_dir(&root, &SessionId::new("photos").unwrap()).is_err());
        for name in ["old", "broken", "saving", "renamed", "asleep", "busy"] {
            create_session_dir(&root, &SessionId::new(name).unwrap()).unwrap();
        }
        fs::rename(root.join("renamed"), root.join("different")).unwrap();
        fs::write(root.join("broken/sleep.json"), b"{").unwrap();
        fs::write(root.join("saving/sleep.json.tmp"), b"{").unwrap();
        let mut spec: ai_host::SessionSpec =
            serde_json::from_str(include_str!("../../ai-host/tests/fixtures/work-session.spec.json")).unwrap();
        spec.id = SessionId::new("asleep").unwrap();
        let range = ai_host::SessionRange::DEFAULT;
        let record = ai_host::SleepRecord {
            format: 1,
            backend: "gvisor".into(),
            spec,
            net: ai_host::SessionNet::for_index(range, 1, range.proxy()),
            info: ai_host::SleepInfo {
                generation: 1,
                slept_ms: 5,
                disk_bytes: 10,
                memory_bytes: 20,
                memory_kept_bytes: 5,
                took_ms: 1,
            },
            woken_ms: None,
            layout: 0,
        };
        fs::write(root.join("asleep/sleep.json"), serde_json::to_vec(&record).unwrap()).unwrap();
        fs::create_dir(root.join("busy/workspace")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(root.join("old"), root.join("link")).unwrap();
        super::clean_sessions(&runner, &root, || Err(std::io::Error::other("unknown"))).await;
        super::clean_sessions(&runner, &root, || Ok("incomplete".into())).await;
        assert!(root.join("old").exists());
        let mount = root.canonicalize().unwrap().join("busy/workspace");
        let field = mount.to_str().unwrap().replace('\\', "\\134").replace(' ', "\\040");
        super::clean_sessions(&runner, &root, || Ok(format!("1 2 3 / {field} rw - ext4 mock rw"))).await;
        assert!(!root.join("old").exists());
        assert_eq!(
            runner.0.lock().unwrap().as_slice(),
            &[ai_host::HostCommand::privileged("umount", [mount.to_str().unwrap()])]
        );
        for name in ["photos", "not a session", ".templates", "different", "asleep", "broken", "saving", "busy"] {
            assert!(root.join(name).is_dir(), "{name}");
        }
        #[cfg(unix)]
        assert!(root.join("link").is_symlink());
        fs::remove_dir_all(root).unwrap();
    }

    fn unit(name: &str) -> String {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../deploy/release/linux");
        std::fs::read_to_string(root.join(name)).unwrap()
    }

    /// The helper cleans up before it listens, and the service looks for its
    /// socket once as it starts. With the helper counted as started when its
    /// process was forked, a restart of both left the service's VM offer
    /// failed: "/run/6529-ai-sandbox/sandbox.sock is missing".
    #[test]
    fn the_helpers_unit_is_started_only_once_its_socket_listens() {
        let helper = unit("6529-ai-sandbox.service");
        let post: Vec<&str> = helper.lines().filter(|l| l.starts_with("ExecStartPost=")).collect();
        assert_eq!(post.len(), 1, "{post:?}");
        let post = post[0];
        let socket = ai_host::helper::DEFAULT_SOCKET;
        assert!(post.contains(&format!("[ -S {socket} ]")), "it waits for {socket}: {post}");
        let secs: u64 = post
            .strip_prefix("ExecStartPost=/usr/bin/timeout ")
            .and_then(|r| r.split(' ').next())
            .and_then(|s| s.parse().ok())
            .unwrap_or_else(|| panic!("the wait is bounded by timeout: {post}"));
        assert!(secs <= 30, "{post}");
        // A $ would be systemd's to expand, not the shell's.
        assert!(!post.contains('$'), "{post}");
        assert!(helper.lines().any(|l| l == "Before=6529-ai.service"), "{helper}");
        let service = unit("6529-ai.service");
        let mut after = service.lines().filter_map(|l| l.strip_prefix("After=")).flat_map(|l| l.split(' '));
        assert!(after.any(|w| w == "6529-ai-sandbox.service"), "the service starts after the helper: {service}");
    }

    /// runsc keeps a null network namespace mounted at `null-netns` in its
    /// state folder. One that a helper run by hand left in the unit's
    /// runtime folder stopped the unit from starting, with
    /// 233/RUNTIME_DIRECTORY. The helper unmounts what is under runsc's
    /// folder when it starts and when it stops, and a run by hand keeps
    /// runsc's state out of the unit's folder.
    #[test]
    fn runscs_mounts_are_found_and_a_run_by_hand_keeps_them_out_of_the_units_folder() {
        let info = "\
24 1 259:1 / / rw,relatime shared:1 - ext4 /dev/root rw
25 24 0:23 / /run rw,nosuid,nodev shared:5 - tmpfs tmpfs rw,mode=755
612 25 0:4 net:[4026532853] /run/6529-ai-sandbox/runsc/null-netns rw shared:300 - nsfs nsfs rw
613 25 0:4 net:[4026532854] /run/netns/ai6529-3 rw shared:301 - nsfs nsfs rw
614 25 0:50 / /run/6529-ai-sandbox/runsc rw shared:302 - tmpfs tmpfs rw
615 25 0:4 net:[4026532855] /run/6529-ai-sandbox/runsc2/null-netns rw - nsfs nsfs rw
616 25 0:4 net:[4026532856] /run/6529-ai-sandbox/runsc/a\\040b rw - nsfs nsfs rw
";
        let found = super::mounts_under(info, Path::new("/run/6529-ai-sandbox/runsc"));
        let found: Vec<&str> = found.iter().map(|p| p.to_str().unwrap()).collect();
        assert_eq!(
            found,
            ["/run/6529-ai-sandbox/runsc/null-netns", "/run/6529-ai-sandbox/runsc/a b", "/run/6529-ai-sandbox/runsc"]
        );
        assert!(super::mounts_under(info, Path::new("/srv")).is_empty());
        assert!(!super::runsc_state_dir(false).starts_with(super::RUNTIME));
        if std::env::var_os("RUNTIME_DIRECTORY").is_none() {
            assert_eq!(super::runsc_state_dir(true), Path::new(super::RUNTIME).join("runsc"));
        }
    }

    /// Under the packaged unit, ProtectSystem=strict leaves the helper
    /// only its own folders to write in. An `images_dir` elsewhere failed
    /// with "Read-only file system" and no more.
    #[test]
    fn a_read_only_folder_under_the_unit_names_the_cause() {
        let e = std::io::Error::from(std::io::ErrorKind::ReadOnlyFilesystem);
        let why = super::dir_error(Path::new("/srv/images"), &e, "cannot make", true);
        assert!(why.starts_with("cannot make /srv/images: "), "{why}");
        assert!(why.contains("write only under /var/lib/6529-ai-sandbox and /run"), "{why}");
        assert!(why.contains("ReadWritePaths=/srv/images"), "{why}");
        let plain = super::dir_error(Path::new("/srv/images"), &e, "cannot make", false);
        assert!(!plain.contains("ReadWritePaths"), "outside the unit the cause is another: {plain}");
        let other = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        assert!(!super::dir_error(Path::new("/srv/images"), &other, "cannot make", true).contains("unit"));
    }

    /// The wait itself, run by the shell as systemd would run it, on a socket
    /// of the test's own that comes 300 ms later, then on one already there.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_wait_ends_once_the_socket_is_there() {
        let helper = unit("6529-ai-sandbox.service");
        let post = helper.lines().find_map(|l| l.strip_prefix("ExecStartPost=")).unwrap();
        let script = post.split_once(" -c '").unwrap().1.trim_end_matches('\'');
        let dir = std::env::temp_dir().join(format!("6529-ai-unit-wait-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("sandbox.sock");
        let script = script.replace(ai_host::helper::DEFAULT_SOCKET, socket.to_str().unwrap());
        let run = || std::process::Command::new("timeout").args(["5", "/bin/sh", "-c", &script]).status().unwrap();
        let later = {
            let socket = socket.clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(300));
                std::os::unix::net::UnixListener::bind(&socket).unwrap()
            })
        };
        let t0 = std::time::Instant::now();
        assert!(run().success(), "the wait for a socket that comes later");
        assert!(t0.elapsed() >= std::time::Duration::from_millis(250), "{:?}", t0.elapsed());
        let _listener = later.join().unwrap();
        assert!(run().success(), "the wait for a socket that is there");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
