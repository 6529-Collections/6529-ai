//! The three roles of `ai6529-init` inside the VM: the init (PID 1), the
//! agent (`ai6529-init agent`) and the exec step every command passes
//! through (`ai6529-init exec UID GID -- COMMAND...`).

use std::ffi::CString;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::net::{SocketAddrV4, TcpListener};
use std::os::unix::fs::symlink;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use ai_host::agent::{Adoption, AgentRequest, GuestAddress, DEFAULT_PORT};
use rustix::mount::{mount, mount_move, mount_remount, unmount, MountFlags, UnmountFlags};
use rustix::process::{
    getpid, kill_process, kill_process_group, pivot_root, Pid, Resource, Rlimit, Signal, WaitOptions,
};
use rustix::system::{reboot, RebootCommand};
use socket2::{Domain, SockAddr, Socket, Type};

use crate::boot::{BootArgs, Halt};
use crate::forward::{self, Pipe};
use crate::netlink;
use crate::refresh::{self, Refresh};
use crate::serve::{serve, Agent, Guest, Refusal, Stream};

/// Where the image keeps this program, used when argv[0] isn't a path.
const DEFAULT_SELF: &str = "/sbin/ai6529-init";
/// The cgroup every command runs in. The init and the agent stay outside
/// it, so a session that fills it can still be stopped and checkpointed.
const SESSION_CGROUP: &str = "/sys/fs/cgroup/session";
const PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";
/// The open-file limit a command starts with, the same as a gVisor
/// session's.
const NOFILE: u64 = 65536;
/// Any guest CID, for the agent's listening socket.
const VMADDR_CID_ANY: u32 = u32::MAX;
/// The host's vsock CID, where the guest's connections to the proxy go.
const VMADDR_CID_HOST: u32 = 2;
/// The agent's environment: how the VM ends, and where the guest's
/// connections to the proxy are carried.
const HALT_ENV: &str = "AI6529_HALT";
const EGRESS_ENV: &str = "AI6529_EGRESS";
/// Set in the agent's environment when the guest booted as a template.
const TEMPLATE_ENV: &str = "AI6529_TEMPLATE";
/// The workspace is formatted only when this much of its start holds
/// nothing but zeros, so a damaged file system is never formatted over.
const BLANK_PROBE: usize = 1 << 20;

/// How this VM ends, once the boot arguments are read.
static HALT: OnceLock<Halt> = OnceLock::new();

fn halt() -> Halt {
    *HALT.get_or_init(|| {
        // Before the boot arguments, and in the agent, which reads the
        // init's choice from its environment. A 64-bit ARM guest powers
        // off: Apple's Virtualization framework ends the VM on that.
        match std::env::var(HALT_ENV).as_deref() {
            Ok("poweroff") => Halt::PowerOff,
            Ok("reboot") => Halt::Reboot,
            _ if cfg!(target_arch = "aarch64") => Halt::PowerOff,
            _ => Halt::Reboot,
        }
    })
}

fn end_vm() -> rustix::io::Result<()> {
    match halt() {
        Halt::PowerOff => reboot(RebootCommand::PowerOff),
        Halt::Reboot => reboot(RebootCommand::Restart),
    }
}

pub fn main() {
    if getpid().is_init() {
        init();
    }
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("agent") => agent(),
        Some("exec") => exec(&args[2..]),
        _ => {
            eprintln!(
                "ai6529-init is a session VM's init. It also runs as `ai6529-init agent` and \
                 `ai6529-init exec UID GID -- COMMAND...`, which the init and the agent start themselves."
            );
            std::process::exit(2);
        }
    }
}

fn this_program() -> String {
    std::env::args().next().filter(|a| a.starts_with('/')).unwrap_or_else(|| DEFAULT_SELF.into())
}

/// Writes to the kernel log, which the serial console carries to the
/// session's console log on the host.
fn log(msg: &str) {
    match OpenOptions::new().write(true).open("/dev/kmsg") {
        Ok(mut k) => {
            let _ = k.write_all(format!("<6>ai6529-init: {msg}\n").as_bytes());
        }
        Err(_) => eprintln!("ai6529-init: {msg}"),
    }
}

// The init.

/// PID 1. Never returns: it powers the VM off when it can't go on.
pub fn init() -> ! {
    if let Err(e) = early_mounts() {
        power_off_now(&format!("cannot mount /dev and /proc: {e}"));
    }
    let cmdline = fs::read_to_string("/proc/cmdline").unwrap_or_default();
    let (boot, problems) = BootArgs::parse(&cmdline);
    let _ = HALT.set(boot.halt);
    for p in problems {
        log(&p);
    }
    match overlay_root() {
        Ok(()) => {
            if let Err(e) = enter_overlay() {
                power_off_now(&format!("cannot move into the overlay root: {e}"));
            }
        }
        Err(e) => {
            log(&format!(
                "no overlay over the image ({e}); the root stays read-only, with /tmp and /var/tmp in memory"
            ));
            for dir in ["/tmp", "/var/tmp"] {
                if let Err(e) = mount("tmpfs", dir, "tmpfs", MountFlags::NOSUID | MountFlags::NODEV, c"mode=1777") {
                    log(&format!("cannot mount {dir}: {e}"));
                }
            }
        }
    }
    if let Err(e) = system_mounts() {
        power_off_now(&format!("cannot mount the system's file systems: {e}"));
    }
    if let Err(e) = loopback(&boot) {
        // Without it the guest's commands reach neither the proxy nor
        // their own localhost.
        log(&format!("cannot set up the loopback device: {e}"));
    }
    // Ports below 1024 for every user, as a gVisor session's process has
    // CAP_NET_BIND_SERVICE: a service can listen on 80 without root.
    if let Err(e) = fs::write("/proc/sys/net/ipv4/ip_unprivileged_port_start", "0") {
        log(&format!("cannot open ports below 1024 to every user: {e}"));
    }
    if boot.template {
        // A template holds nothing of any session's: the agent mounts the
        // workspace and makes the session's cgroup when it adopts a
        // restored copy of this guest.
        let agent = match start_agent(&boot) {
            Ok(child) => child,
            Err(e) => power_off_now(&format!("cannot start the agent: {e}")),
        };
        log(&format!("a template: the agent listens on vsock port {} for its adoption", boot.agent_port));
        reap(agent.id())
    }
    if let Some(owner) = boot.format_owner {
        if let Err(e) = format_if_blank(&boot.workspace, owner) {
            power_off_now(&format!("cannot format the workspace {}: {e}", boot.workspace));
        }
    }
    if let Err(e) = mount_workspace(&boot.workspace) {
        power_off_now(&format!("cannot mount the workspace {} at {}: {e}", boot.workspace, ai_host::WORKSPACE));
    }
    if let Err(e) = session_cgroup(boot.pids) {
        // Every command then fails to join the cgroup and says so.
        log(&format!("cannot make the session's cgroup {SESSION_CGROUP}: {e}; no command will run"));
    }
    let agent = match start_agent(&boot) {
        Ok(child) => child,
        Err(e) => power_off_now(&format!("cannot start the agent: {e}")),
    };
    log(&format!("the agent listens on vsock port {}", boot.agent_port));
    reap(agent.id())
}

fn early_mounts() -> io::Result<()> {
    // A kernel with CONFIG_DEVTMPFS_MOUNT has mounted /dev already.
    if !Path::new("/dev/null").exists() {
        mount("devtmpfs", "/dev", "devtmpfs", MountFlags::NOSUID, c"mode=0755")?;
    }
    mount("proc", "/proc", "proc", MountFlags::NOSUID | MountFlags::NODEV | MountFlags::NOEXEC, None)?;
    Ok(())
}

const OVERLAY: &str = "/run/ai6529";

/// An overlay with the image as its lower layer and memory as its upper:
/// processes can write anywhere, as in a gVisor session, and the image
/// itself, which every VM shares read-only, is never written.
fn overlay_root() -> io::Result<()> {
    mount("tmpfs", "/run", "tmpfs", MountFlags::NOSUID | MountFlags::NODEV, c"mode=0755")?;
    for dir in ["upper", "work", "root"] {
        fs::create_dir_all(format!("{OVERLAY}/{dir}"))?;
    }
    let opts = CString::new(format!("lowerdir=/,upperdir={OVERLAY}/upper,workdir={OVERLAY}/work"))?;
    mount("overlay", format!("{OVERLAY}/root"), "overlay", MountFlags::empty(), opts.as_c_str())?;
    Ok(())
}

fn enter_overlay() -> io::Result<()> {
    let root = format!("{OVERLAY}/root");
    mount_move("/dev", format!("{root}/dev"))?;
    mount_move("/proc", format!("{root}/proc"))?;
    std::env::set_current_dir(&root)?;
    // pivot_root(2) documents this form: the old root ends up on top of
    // the new one, and the detach takes it away.
    pivot_root(".", ".")?;
    unmount(".", UnmountFlags::DETACH)?;
    std::env::set_current_dir("/")?;
    // The overlay's /run is the image's empty folder.
    mount("tmpfs", "/run", "tmpfs", MountFlags::NOSUID | MountFlags::NODEV, c"mode=0755")?;
    Ok(())
}

fn system_mounts() -> io::Result<()> {
    let hidden = MountFlags::NOSUID | MountFlags::NODEV | MountFlags::NOEXEC;
    mount("sysfs", "/sys", "sysfs", hidden, None)?;
    mount("cgroup2", "/sys/fs/cgroup", "cgroup2", hidden, None)?;
    fs::create_dir_all("/dev/pts")?;
    mount(
        "devpts",
        "/dev/pts",
        "devpts",
        MountFlags::NOSUID | MountFlags::NOEXEC,
        c"newinstance,ptmxmode=0666,mode=0620,gid=5",
    )?;
    fs::create_dir_all("/dev/shm")?;
    mount("tmpfs", "/dev/shm", "tmpfs", MountFlags::NOSUID | MountFlags::NODEV, c"mode=1777")?;
    for (link, target) in [
        ("/dev/fd", "/proc/self/fd"),
        ("/dev/stdin", "/proc/self/fd/0"),
        ("/dev/stdout", "/proc/self/fd/1"),
        ("/dev/stderr", "/proc/self/fd/2"),
    ] {
        if !Path::new(link).exists() {
            symlink(target, link)?;
        }
    }
    Ok(())
}

/// Brings the loopback device up and, in a VM whose way to the proxy is
/// vsock, gives it the proxy's address, where the agent then listens.
fn loopback(boot: &BootArgs) -> Result<(), String> {
    let index =
        fs::read_to_string("/sys/class/net/lo/ifindex").ok().and_then(|s| s.trim().parse::<u32>().ok()).unwrap_or(1);
    // AF_NETLINK, NETLINK_ROUTE.
    let sock = Socket::new(Domain::from(16), Type::RAW, None).map_err(|e| format!("a netlink socket: {e}"))?;
    let ask = |msg: Vec<u8>, seq: u32, what: &str| -> Result<(), String> {
        sock.send(&msg).map_err(|e| format!("{what}: {e}"))?;
        let mut reply = [0u8; 512];
        let n = (&sock).read(&mut reply).map_err(|e| format!("{what}: {e}"))?;
        netlink::ack(&reply[..n], seq).map_err(|e| format!("{what}: {e}"))
    };
    ask(netlink::link_up(index, 1), 1, "bringing up lo")?;
    if let (Some(_), Some(proxy)) = (boot.egress_port, boot.proxy_addr()) {
        ask(netlink::add_address(index, *proxy.ip(), 2), 2, &format!("giving lo the address {}", proxy.ip()))?;
    }
    Ok(())
}

/// Makes an ext4 file system on a workspace device whose first MiB holds
/// only zeros, with its root owned by the session's user. A device that
/// holds anything else is left for the mount to take or refuse.
fn format_if_blank(device: &str, (uid, gid): (u32, u32)) -> Result<(), String> {
    let mut head = vec![0u8; BLANK_PROBE];
    let mut f = fs::File::open(device).map_err(|e| e.to_string())?;
    let mut got = 0;
    while got < head.len() {
        match f.read(&mut head[got..]) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(e) => return Err(e.to_string()),
        }
    }
    if head[..got].iter().any(|&b| b != 0) {
        return Ok(());
    }
    log(&format!("{device} is blank; making an ext4 file system on it"));
    let owner = format!("root_owner={uid}:{gid},nodiscard");
    let out = Command::new("/usr/sbin/mkfs.ext4")
        .args(["-q", "-F", "-m", "0", "-L", "workspace", "-E", &owner, device])
        .env_clear()
        .env("PATH", PATH)
        .output()
        .map_err(|e| format!("cannot run /usr/sbin/mkfs.ext4: {e}"))?;
    if !out.status.success() {
        return Err(format!("mkfs.ext4 failed ({}): {}", out.status, String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(())
}

fn mount_workspace(device: &str) -> io::Result<()> {
    fs::create_dir_all(ai_host::WORKSPACE)?;
    mount(device, ai_host::WORKSPACE, "ext4", MountFlags::NOSUID | MountFlags::NODEV, None)?;
    Ok(())
}

/// A cgroup that counts every process and thread the session's commands
/// make, up to the session's limit.
fn session_cgroup(pids: u32) -> io::Result<()> {
    fs::write("/sys/fs/cgroup/cgroup.subtree_control", "+pids")?;
    fs::create_dir_all(SESSION_CGROUP)?;
    fs::write(format!("{SESSION_CGROUP}/pids.max"), pids.to_string())?;
    Ok(())
}

fn start_agent(boot: &BootArgs) -> io::Result<Child> {
    let console = || OpenOptions::new().write(true).open("/dev/console");
    let mut cmd = Command::new(this_program());
    cmd.arg("agent")
        .env_clear()
        .env("PATH", PATH)
        .env("AI6529_AGENT_PORT", boot.agent_port.to_string())
        .env(HALT_ENV, if halt() == Halt::PowerOff { "poweroff" } else { "reboot" })
        .env(TEMPLATE_ENV, if boot.template { "1" } else { "0" })
        .stdin(Stdio::null())
        .stdout(console()?)
        .stderr(console()?);
    if let Some(proxy) = &boot.proxy {
        for key in ["http_proxy", "https_proxy", "HTTP_PROXY", "HTTPS_PROXY"] {
            cmd.env(key, proxy);
        }
    }
    if let (Some(port), Some(addr)) = (boot.egress_port, boot.proxy_addr()) {
        cmd.env(EGRESS_ENV, format!("{addr}={port}"));
    }
    cmd.spawn()
}

/// Reaps every process that ends: the init's own children, and orphans,
/// which the kernel hands to PID 1. Without the agent the host can't reach
/// the VM, so its end powers the VM off.
fn reap(agent: u32) -> ! {
    loop {
        match rustix::process::wait(WaitOptions::empty()) {
            Ok(Some((pid, status))) if pid.as_raw_nonzero().get() as u32 == agent => {
                power_off_now(&format!("the agent ended ({status:?})"));
            }
            Ok(_) | Err(rustix::io::Errno::INTR) => {}
            Err(_) => thread::sleep(Duration::from_secs(1)),
        }
    }
}

/// Flushes what it can and ends the VM: a reboot, which ends Firecracker
/// under the host's `reboot=k`, or a power-off.
fn power_off_now(why: &str) -> ! {
    log(&format!("{why}; powering off"));
    rustix::fs::sync();
    let _ = end_vm();
    // PID 1 must never exit, or the kernel panics.
    loop {
        thread::sleep(Duration::from_secs(60));
    }
}

// The agent.

struct Vsock(Socket);

impl io::Read for Vsock {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}

impl io::Write for Vsock {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

impl Stream for Vsock {
    fn try_clone(&self) -> io::Result<Self> {
        self.0.try_clone().map(Vsock)
    }
}

impl Pipe for Vsock {
    fn try_clone(&self) -> io::Result<Self> {
        self.0.try_clone().map(Vsock)
    }
    fn shutdown_write(&self) {
        let _ = self.0.shutdown(std::net::Shutdown::Write);
    }
}

/// `ADDR=PORT` from the init: listen on ADDR and carry each connection to
/// the host's vsock PORT.
fn egress_from_env() -> Option<(SocketAddrV4, u32)> {
    let value = std::env::var(EGRESS_ENV).ok()?;
    let (addr, port) = value.split_once('=')?;
    Some((addr.parse().ok()?, port.parse().ok()?))
}

/// Carries the guest's connections to the proxy over vsock, on a thread of
/// the agent's own.
fn start_egress() {
    let Some((addr, port)) = egress_from_env() else { return };
    match TcpListener::bind(addr) {
        Ok(listener) => {
            thread::spawn(move || {
                forward::serve(listener, move || {
                    let s = Socket::new(Domain::VSOCK, Type::STREAM, None)?;
                    s.connect(&SockAddr::vsock(VMADDR_CID_HOST, port))?;
                    Ok(Vsock(s))
                })
            });
            eprintln!("ai6529-init agent: the proxy is at {addr}, carried to the host's vsock port {port}");
        }
        Err(e) => eprintln!("ai6529-init agent: cannot listen on {addr} for the proxy: {e}"),
    }
}

/// Listens on vsock and serves each connection on a thread of its own.
pub fn agent() -> ! {
    let port = std::env::var("AI6529_AGENT_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(DEFAULT_PORT);
    let listener = match listen(port) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("ai6529-init agent: cannot listen on vsock port {port}: {e}");
            std::process::exit(1);
        }
    };
    start_egress();
    let template = std::env::var(TEMPLATE_ENV).as_deref() == Ok("1");
    let agent = Agent::new(Arc::new(LinuxGuest { program: this_program(), template, adopted: AtomicBool::new(false) }));
    loop {
        match listener.accept() {
            Ok((conn, _)) => {
                let agent = agent.clone();
                thread::spawn(move || serve(Vsock(conn), agent));
            }
            Err(e) => {
                eprintln!("ai6529-init agent: accept failed: {e}");
                thread::sleep(Duration::from_millis(100));
            }
        }
    }
}

fn listen(port: u32) -> io::Result<Socket> {
    let s = Socket::new(Domain::VSOCK, Type::STREAM, None)?;
    s.bind(&SockAddr::vsock(VMADDR_CID_ANY, port))?;
    s.listen(64)?;
    Ok(s)
}

struct LinuxGuest {
    program: String,
    /// The guest booted as a template, for no session yet.
    template: bool,
    /// A template's restored copy belongs to a session now.
    adopted: AtomicBool,
}

impl LinuxGuest {
    /// A template that no session has adopted: it has no session cgroup
    /// and no workspace.
    fn unadopted(&self) -> bool {
        self.template && !self.adopted.load(Ordering::SeqCst)
    }
}

impl Guest for LinuxGuest {
    fn spawn(&self, req: &AgentRequest) -> io::Result<Child> {
        let mut cmd = Command::new(&self.program);
        cmd.arg("exec")
            .arg(req.uid.to_string())
            .arg(req.gid.to_string())
            .arg("--")
            .args(&req.argv)
            .env_clear()
            .envs(&req.env)
            .current_dir(&req.cwd)
            .process_group(0);
        if req.detach {
            cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        } else {
            cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        }
        cmd.spawn()
    }

    fn kill_group(&self, pid: u32) {
        if let Some(pid) = Pid::from_raw(pid as i32) {
            let _ = kill_process_group(pid, Signal::KILL);
        }
    }

    fn checkpoint(&self, out: &mut dyn Write) -> Result<(), String> {
        let _frozen = Frozen::new()?;
        rustix::fs::sync();
        ai_host::workspace::write_tar_to(Path::new(ai_host::WORKSPACE), out)
            .map(|_| ())
            .map_err(|e| format!("writing the tar of {}: {e}", ai_host::WORKSPACE))
    }

    fn restore(&self, tar: &mut dyn Read) -> Result<(), String> {
        let done = ai_host::workspace::restore_reader(tar, Path::new(ai_host::WORKSPACE), true)
            .map_err(|e| format!("unpacking into {}: {e}", ai_host::WORKSPACE));
        rustix::fs::sync();
        done
    }

    fn poweroff(&self, grace: Duration) -> String {
        // A checkpoint cut short could leave the session frozen, and a
        // frozen process can't act on SIGTERM.
        let _ = fs::write(format!("{SESSION_CGROUP}/cgroup.freeze"), "0");
        let me = std::process::id();
        signal_all(me, Signal::TERM);
        let deadline = Instant::now() + grace;
        while Instant::now() < deadline && !others(me).is_empty() {
            thread::sleep(Duration::from_millis(50));
        }
        signal_all(me, Signal::KILL);
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline && !others(me).is_empty() {
            thread::sleep(Duration::from_millis(20));
        }
        rustix::fs::sync();
        if let Err(e) = unmount(ai_host::WORKSPACE, UnmountFlags::empty()) {
            log(&format!("cannot unmount {}: {e}; making it read-only", ai_host::WORKSPACE));
            let _ = mount_remount(ai_host::WORKSPACE, MountFlags::RDONLY, "");
        }
        rustix::fs::sync();
        log("powering off, as the host asked");
        match end_vm() {
            Ok(()) => "powering off".into(),
            Err(e) => format!("ending the VM failed: {e}"),
        }
    }

    fn sleep(&self) -> Result<(), String> {
        if self.unadopted() {
            // Before the template's snapshot: no session's processes to
            // freeze, and the caches go, the workspace device's included,
            // so no restored copy reads a block the template read.
            rustix::fs::sync();
            fs::write("/proc/sys/vm/drop_caches", "3").map_err(|e| format!("cannot drop the caches: {e}"))?;
            log("the template is ready for its snapshot");
            return Ok(());
        }
        freeze()?;
        // What the session wrote reaches the workspace's disk, so the disk
        // file matches the guest's memory of it, and the clean page cache
        // goes: pages that come back from the disks when read need no
        // room in the memory file.
        rustix::fs::sync();
        if let Err(e) = fs::write("/proc/sys/vm/drop_caches", "1") {
            log(&format!("cannot drop the page cache before a sleep: {e}"));
        }
        log("the session's processes are frozen for a sleep");
        Ok(())
    }

    fn woke(&self, unix_ms: u64, seed: &[u8]) -> Result<String, String> {
        let notes = refresh::after_wake(&System, unix_ms, seed);
        thaw()?;
        log("the session's processes run again after a wake");
        Ok(notes.join("; "))
    }

    fn adopt(&self, a: &Adoption) -> Result<String, Refusal> {
        if !self.template {
            return Err("this guest booted for a session, not as a template".into());
        }
        if self.adopted.swap(true, Ordering::SeqCst) {
            return Err("this guest already belongs to a session".into());
        }
        let seed = unhex(&a.seed).ok_or("the seed is not hex")?;
        if seed.len() < 32 {
            return Err(format!("the seed is {} bytes; it takes at least 32", seed.len()).into());
        }
        // Before anything else: no command of the session's draws on the
        // generator, or sees the machine ID, before they are this guest's
        // own. One that can't be refreshed fails the adoption, and the
        // host boots the session instead.
        let notes = refresh::for_adoption(&System, a.unix_ms, &seed, &a.hostname)
            .map_err(|why| Refusal { why, template_unusable: true })?;
        if let Some(net) = a.network {
            eth0(net).map_err(|e| format!("cannot give eth0 its address: {e}"))?;
        }
        // The template dropped its caches before its snapshot, and nothing
        // has read the workspace's device since; this drops anything that
        // has, so the mount reads the session's disk and not the
        // template's.
        let _ = fs::write("/proc/sys/vm/drop_caches", "3");
        mount_workspace(&a.workspace)
            .map_err(|e| format!("cannot mount the workspace {} at {}: {e}", a.workspace, ai_host::WORKSPACE))?;
        session_cgroup(a.pids).map_err(|e| format!("cannot make the session's cgroup {SESSION_CGROUP}: {e}"))?;
        log(&format!("adopted for session {}", a.hostname));
        Ok(notes.join("; "))
    }
}

/// The guest's own system calls for [`refresh`].
struct System;

impl Refresh for System {
    fn set_clock(&self, unix_ms: u64) -> Result<(), String> {
        let now =
            rustix::time::Timespec { tv_sec: (unix_ms / 1000) as i64, tv_nsec: ((unix_ms % 1000) * 1_000_000) as _ };
        rustix::time::clock_settime(rustix::time::ClockId::Realtime, now)
            .map_err(|e| format!("the clock stays as it was: {e}"))
    }

    /// Mixed into the input pool, uncredited, as a write to the device
    /// does for any program.
    fn add_randomness(&self, seed: &[u8]) -> Result<(), String> {
        OpenOptions::new()
            .write(true)
            .open("/dev/urandom")
            .and_then(|mut f| f.write_all(seed))
            .map_err(|e| format!("the host's randomness wasn't added: {e}"))
    }

    fn reseed(&self) -> Result<(), String> {
        reseed()
    }

    /// The root is the overlay in memory, so the image keeps its own.
    fn new_machine_id(&self) -> Result<(), String> {
        let mut id = [0u8; 16];
        fs::File::open("/dev/urandom")
            .and_then(|mut f| f.read_exact(&mut id))
            .map_err(|e| format!("no new machine ID: {e}"))?;
        let hex: String = id.iter().map(|b| format!("{b:02x}")).collect();
        let line = format!("{hex}\n");
        fs::write("/etc/machine-id", &line).map_err(|e| format!("no new machine ID: {e}"))?;
        match fs::read_to_string("/etc/machine-id") {
            Ok(read) if read == line => Ok(()),
            Ok(_) => Err("no new machine ID: /etc/machine-id doesn't hold the one written".into()),
            Err(e) => Err(format!("no new machine ID: {e}")),
        }
    }

    fn set_hostname(&self, name: &str) -> Result<(), String> {
        rustix::system::sethostname(name.as_bytes()).map_err(|e| format!("the host name stays as it was: {e}"))
    }
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect()
}

/// Gives `eth0` the session's address, brings it up and routes through
/// the host's end of the link, as the kernel's `ip=` setting does at a
/// boot.
fn eth0(net: GuestAddress) -> Result<(), String> {
    let index = fs::read_to_string("/sys/class/net/eth0/ifindex")
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok())
        .ok_or("the guest has no eth0")?;
    // AF_NETLINK, NETLINK_ROUTE.
    let sock = Socket::new(Domain::from(16), Type::RAW, None).map_err(|e| format!("a netlink socket: {e}"))?;
    let ask = |msg: Vec<u8>, seq: u32, what: &str| -> Result<(), String> {
        sock.send(&msg).map_err(|e| format!("{what}: {e}"))?;
        let mut reply = [0u8; 512];
        let n = (&sock).read(&mut reply).map_err(|e| format!("{what}: {e}"))?;
        netlink::ack(&reply[..n], seq).map_err(|e| format!("{what}: {e}"))
    };
    ask(netlink::add_link_address(index, net.address, net.prefix, 1), 1, "the address")?;
    ask(netlink::link_up(index, 2), 2, "bringing eth0 up")?;
    ask(netlink::add_default_route(net.gateway, 3), 3, "the default route")
}

/// RNDRESEEDCRNG, which asks the kernel to reseed its generator from its
/// input pool at once.
const RNDRESEEDCRNG: &str = "0x5207";

/// Asks the kernel to reseed its generator now, through the image's perl
/// or python3, since the ioctl needs code the workspace's rule against
/// `unsafe` keeps out of this program. Linux 5.18 and later also reseeds
/// when Firecracker changes the VM generation ID at a load. Says why it
/// couldn't; an image with neither program can't.
fn reseed() -> Result<(), String> {
    let perl =
        format!("open(my $f, '<', '/dev/urandom') or die \"$!\\n\"; ioctl($f, {RNDRESEEDCRNG}, 0) or die \"$!\\n\";");
    let python = format!("import fcntl, os; fcntl.ioctl(os.open('/dev/urandom', os.O_RDONLY), {RNDRESEEDCRNG})");
    let programs =
        [("/usr/bin/perl", &perl), ("/bin/perl", &perl), ("/usr/bin/python3", &python), ("/bin/python3", &python)];
    let Some((program, script)) = programs.into_iter().find(|(p, _)| Path::new(p).exists()) else {
        return Err("no reseed (RNDRESEEDCRNG): the image has neither perl nor python3, so the generator reseeds \
                    only at the VM generation ID's change"
            .into());
    };
    let flag = if program.ends_with("perl") { "-e" } else { "-c" };
    match Command::new(program).args([flag, script.as_str()]).env_clear().env("PATH", PATH).output() {
        Ok(out) if out.status.success() => Ok(()),
        Ok(out) => Err(format!("the reseed failed: {}", String::from_utf8_lossy(&out.stderr).trim())),
        Err(e) => Err(format!("the reseed didn't run: {e}")),
    }
}

/// Freezes the session's processes and waits until the kernel says they
/// are.
fn freeze() -> Result<(), String> {
    fs::write(format!("{SESSION_CGROUP}/cgroup.freeze"), "1")
        .map_err(|e| format!("cannot freeze the session's processes in {SESSION_CGROUP}: {e}"))?;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let events = fs::read_to_string(format!("{SESSION_CGROUP}/cgroup.events")).unwrap_or_default();
        if events.lines().any(|l| l.trim() == "frozen 1") {
            return Ok(());
        }
        if Instant::now() > deadline {
            let _ = thaw();
            return Err("the session's processes didn't freeze within 10 s".into());
        }
        thread::sleep(Duration::from_millis(10));
    }
}

fn thaw() -> Result<(), String> {
    fs::write(format!("{SESSION_CGROUP}/cgroup.freeze"), "0")
        .map_err(|e| format!("cannot thaw the session's processes in {SESSION_CGROUP}: {e}"))
}

/// The session's processes, held still while a checkpoint reads the
/// workspace, as `runsc pause` holds a gVisor session's. They go on when
/// this is dropped, whatever happened in between.
struct Frozen;

impl Frozen {
    fn new() -> Result<Frozen, String> {
        freeze()?;
        Ok(Frozen)
    }
}

impl Drop for Frozen {
    fn drop(&mut self) {
        let _ = thaw();
    }
}

/// Every live process but the init, this one and the kernel's threads.
fn others(me: u32) -> Vec<Pid> {
    let Ok(dir) = fs::read_dir("/proc") else { return Vec::new() };
    dir.filter_map(|e| e.ok()?.file_name().to_str()?.parse::<u32>().ok())
        .filter(|&pid| pid != 1 && pid != me)
        .filter(|&pid| {
            let stat = fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
            user_process(&stat)
        })
        .filter_map(|pid| Pid::from_raw(pid as i32))
        .collect()
}

/// Whether a `/proc/<pid>/stat` line is a live user process: not a kernel
/// thread (kthreadd, PID 2, or one of its children) and not a zombie.
pub(crate) fn user_process(stat: &str) -> bool {
    let Some(close) = stat.rfind(')') else { return false };
    let pid = stat.split_whitespace().next().unwrap_or("");
    let mut rest = stat[close + 1..].split_whitespace();
    let (state, ppid) = (rest.next().unwrap_or("Z"), rest.next().unwrap_or("2"));
    pid != "2" && ppid != "2" && state != "Z" && state != "X"
}

fn signal_all(me: u32, signal: Signal) {
    for pid in others(me) {
        let _ = kill_process(pid, signal);
    }
}

// The exec step.

/// `ai6529-init exec UID GID -- COMMAND...`: joins the session's cgroup,
/// raises the open-file limit, sets no-new-privileges, drops to UID and
/// GID with no supplementary groups, and becomes COMMAND. It runs as root
/// up to the last step, so a command never gets the chance to leave the
/// cgroup or to gain root through a setuid file.
pub fn exec(args: &[String]) -> ! {
    fn fail(code: i32, msg: &str) -> ! {
        eprintln!("ai6529-init: {msg}");
        std::process::exit(code);
    }
    let (uid, gid, argv) = match args {
        [uid, gid, dashes, argv @ ..] if dashes == "--" && !argv.is_empty() => match (uid.parse(), gid.parse()) {
            (Ok(uid), Ok(gid)) => (uid, gid, argv),
            _ => fail(2, &format!("exec: user {uid:?} and group {gid:?} must be numbers")),
        },
        _ => fail(2, "usage: ai6529-init exec UID GID -- COMMAND..."),
    };
    if let Err(e) = fs::write(format!("{SESSION_CGROUP}/cgroup.procs"), std::process::id().to_string()) {
        fail(126, &format!("cannot join the session's cgroup {SESSION_CGROUP}: {e}"));
    }
    let limit = Rlimit { current: Some(NOFILE), maximum: Some(NOFILE) };
    if let Err(e) = rustix::process::setrlimit(Resource::Nofile, limit) {
        fail(126, &format!("cannot set the open-file limit to {NOFILE}: {e}"));
    }
    if let Err(e) = rustix::thread::set_no_new_privs(true) {
        fail(126, &format!("cannot set no-new-privileges: {e}"));
    }
    let err = Command::new(&argv[0]).args(&argv[1..]).uid(uid).gid(gid).exec();
    let code = if err.kind() == io::ErrorKind::NotFound { 127 } else { 126 };
    fail(code, &format!("cannot run {}: {err}", argv[0]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unhex_reads_pairs_of_digits() {
        assert_eq!(unhex("00ff7a"), Some(vec![0, 255, 0x7a]));
        assert_eq!(unhex(""), Some(vec![]));
        assert_eq!(unhex("abc"), None);
        assert_eq!(unhex("zz"), None);
    }

    #[test]
    fn kernel_threads_and_zombies_are_not_processes_to_stop() {
        assert!(user_process("312 (python3) S 1 312 312 0 -1 4194560 1 0 0 0"));
        assert!(user_process("40 (a (weird) name) R 39 40 40 0 -1"));
        assert!(!user_process("2 (kthreadd) S 0 0 0 0 -1"));
        assert!(!user_process("17 (kworker/0:1) I 2 0 0 0 -1"));
        assert!(!user_process("88 (sh) Z 1 88 88 0 -1"));
        assert!(!user_process("garbage"));
    }
}
