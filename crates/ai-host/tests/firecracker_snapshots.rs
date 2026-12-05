//! End-to-end runs of Firecracker sessions that start from templates,
//! of the warm pool, and of Firecracker's jailer. Ignored by default: each
//! needs root, KVM and programs this repository doesn't download.
//!
//! ```text
//! AI_HOST_FIRECRACKER=/usr/local/bin/firecracker AI_HOST_KERNEL=OUT/vmlinux \
//! AI_HOST_FC_ROOTFS=OUT/rootfs.ext4 [AI_HOST_JAILER=/usr/local/bin/jailer] \
//!   cargo test -p ai-host --test firecracker_snapshots -- --ignored --nocapture --test-threads 1
//! ```
//!
//! The image's `ai6529-init` must be this build's: deploy/guest/build.sh
//! builds it, with the kernel. With `AI_HOST_JAILER`, every VM runs under
//! the jailer; `firecracker_jailer_confines_the_vmm` needs it. The host
//! needs iproute2, nftables and e2fsprogs, and nothing else on
//! 10.65.0.0/16. Run one test at a time: they measure start times, and
//! they share the firewall's table.
#![cfg(target_os = "linux")]

use std::collections::BTreeMap;
use std::convert::Infallible;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ai_egress::{ClientId, ClientPolicy, ClientRegistration, Egress, EgressConfig, ProviderPolicy};
use ai_host::firecracker::{SnapshotConfig, VmFolder};
use ai_host::helper::Duplex;
use ai_host::jailer::{JailState, JailerConfig};
use ai_host::net::{SessionRange, DEFAULT_PROXY};
use ai_host::runner::execute;
use ai_host::template::Shape;
use ai_host::{
    privileged, Backend, EgressSink, ExecRequest, FirecrackerBackend, FirecrackerConfig, ImageSpec, Limits,
    ProcessRunner, ProcessSpec, Session, SessionId, SessionKind, SessionNet, SessionSpec,
};
use http_body_util::Full;
use hyper::body::Bytes;
use hyper::service::service_fn;
use hyper::Response;
use hyper_util::rt::TokioIo;
use tokio::net::TcpListener;

fn env(name: &str) -> String {
    logs();
    std::env::var(name).unwrap_or_else(|_| panic!("set {name}; see the top of this file"))
}

/// Prints the backend's log on standard error, with the time, so a run
/// shows each start's steps and how long each took.
struct Stderr;

impl log::Log for Stderr {
    fn enabled(&self, m: &log::Metadata) -> bool {
        m.level() <= log::Level::Info
    }
    fn log(&self, r: &log::Record) {
        if self.enabled(r.metadata()) {
            eprintln!("{} {} {}", now_ms(), r.level(), r.args());
        }
    }
    fn flush(&self) {}
}

fn logs() {
    static LOGGER: Stderr = Stderr;
    if log::set_logger(&LOGGER).is_ok() {
        log::set_max_level(log::LevelFilter::Info);
    }
}

fn jailer() -> Option<JailerConfig> {
    std::env::var("AI_HOST_JAILER").ok().map(|jailer| JailerConfig {
        jailer,
        uid_base: ai_host::jailer::DEFAULT_UID_BASE,
        required: true,
        network_without: false,
    })
}

fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ai-host-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn config(root: &Path, snapshots: bool, warm_pool: u32, vsock_egress: bool) -> FirecrackerConfig {
    FirecrackerConfig {
        firecracker: env("AI_HOST_FIRECRACKER"),
        kernel: env("AI_HOST_KERNEL"),
        sessions_dir: root.join("sessions").to_string_lossy().into_owned(),
        vsock_egress,
        jailer: jailer(),
        snapshots: SnapshotConfig { enabled: snapshots, warm_pool, shapes: vec![Shape::of(&LIMITS)] },
        ..FirecrackerConfig::default()
    }
}

/// Every session's limits here: the one shape the backend builds
/// templates for.
const LIMITS: Limits = Limits { cpu_millis: 1000, memory_bytes: 512 << 20, disk_bytes: 256 << 20, pids: 128 };

fn spec(id: &str) -> SessionSpec {
    SessionSpec {
        id: SessionId::new(id).unwrap(),
        kind: SessionKind::Work,
        image: ImageSpec { digest: format!("sha256:{}", "0".repeat(64)), path: env("AI_HOST_FC_ROOTFS"), oci: None },
        process: ProcessSpec {
            argv: vec!["sleep".into(), "3600".into()],
            env: BTreeMap::new(),
            cwd: "/workspace".into(),
            uid: 1000,
            gid: 1000,
        },
        limits: LIMITS,
        egress: Default::default(),
        trust: None,
        sleepable: true,
        gpu: None,
    }
}

fn net(index: u16) -> SessionNet {
    SessionNet::for_index(SessionRange::DEFAULT, index, DEFAULT_PROXY)
}

fn ok(out: &ai_host::ExecOutput) -> String {
    assert_eq!(out.code, Some(0), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64
}

async fn site() -> SocketAddr {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let (s, _) = l.accept().await.unwrap();
            tokio::spawn(async move {
                let svc = service_fn(|_req| async {
                    Ok::<_, Infallible>(Response::new(Full::new(Bytes::from_static(b"from the host"))))
                });
                let _ = hyper::server::conn::http1::Builder::new().serve_connection(TokioIo::new(s), svc).await;
            });
        }
    });
    addr
}

/// The proxy on the sessions' address, which may reach loopback here, so
/// the test's site stands in for the internet.
fn proxy(root: &Path) -> Egress {
    let mut c = EgressConfig::new(root.join("egress"));
    c.provider = ProviderPolicy { refuse_non_public: false, ..ProviderPolicy::default() };
    Egress::new(c).unwrap()
}

struct ToProxy(Egress);

impl EgressSink for ToProxy {
    fn connection(&self, net: &SessionNet, stream: Box<dyn Duplex>) {
        self.0.serve_connection(stream, SocketAddr::from((net.guest_ip, 0)), SocketAddr::V4(net.proxy));
    }
}

/// Creates and starts a session and runs `true` in it: the time from the
/// request to a shell that answers.
async fn usable(s: &mut Session) -> Duration {
    let started = Instant::now();
    s.create(None).await.unwrap();
    s.start().await.unwrap();
    ok(&s.exec(&ExecRequest::new(["true"])).await.unwrap());
    started.elapsed()
}

fn millis(d: &[Duration]) -> String {
    let mut v: Vec<u128> = d.iter().map(Duration::as_millis).collect();
    let all = v.iter().map(|m| m.to_string()).collect::<Vec<_>>().join(", ");
    v.sort_unstable();
    format!("median {} ms, min {} ms, max {} ms ({all})", v[v.len() / 2], v[0], v[v.len() - 1])
}

/// What a guest says of its own randomness and identity.
#[derive(Debug)]
struct Identity {
    urandom: String,
    getrandom: String,
    boot_id: String,
    machine_id: String,
    hostname: String,
    clock_ms: u64,
}

async fn identity(s: &Session) -> Identity {
    let script = "head -c 32 /dev/urandom | od -An -tx1 | tr -d ' \\n'; echo; \
                  python3 -c 'import os; print(os.getrandom(32).hex())'; \
                  cat /proc/sys/kernel/random/boot_id /etc/machine-id; hostname; date +%s%3N";
    let out = ok(&s.exec(&ExecRequest::new(["sh", "-c", script])).await.unwrap());
    let l: Vec<&str> = out.lines().collect();
    assert_eq!(l.len(), 6, "{out}");
    Identity {
        urandom: l[0].into(),
        getrandom: l[1].into(),
        boot_id: l[2].into(),
        machine_id: l[3].into(),
        hostname: l[4].into(),
        clock_ms: l[5].parse().unwrap(),
    }
}

/// Two guests restored from one template share none of these.
fn unique(a: &Identity, b: &Identity) {
    println!("guest A: {a:?}\nguest B: {b:?}");
    for (what, x, y) in [
        ("/dev/urandom", &a.urandom, &b.urandom),
        ("getrandom", &a.getrandom, &b.getrandom),
        ("boot_id", &a.boot_id, &b.boot_id),
        ("machine-id", &a.machine_id, &b.machine_id),
    ] {
        assert_eq!(x.len(), y.len(), "{what}");
        assert!(x.len() >= 32, "{what}: {x}");
        assert_ne!(x, y, "{what} is the same in two restored guests");
    }
    let host = now_ms();
    for i in [a, b] {
        assert!(i.clock_ms.abs_diff(host) < 5_000, "the guest's clock {} is far from the host's {host}", i.clock_ms);
    }
}

/// Nothing of the VM is left on the host: no process, cgroup, mount, tap
/// device or folder of its own.
fn nothing_left(folder: &VmFolder, pid: Option<u32>, tap: Option<&str>) {
    if let Some(pid) = pid {
        assert!(!Path::new(&format!("/proc/{pid}")).exists(), "Firecracker, PID {pid}, still runs");
    }
    assert!(
        !Path::new(&format!("{}/{}", privileged::CGROUP_ROOT, folder.cgroup)).exists(),
        "the cgroup {} is still there",
        folder.cgroup
    );
    let mounts = std::fs::read_to_string("/proc/self/mountinfo").unwrap();
    assert!(!mounts.contains(&folder.root), "a mount is left under {}", folder.root);
    if let Some(dir) = &folder.own_dir {
        assert!(!Path::new(dir).exists(), "{dir} is still there");
    }
    if let Some(tap) = tap {
        assert!(!Path::new(&format!("/sys/class/net/{tap}")).exists(), "{tap} is still there");
    }
}

fn backend(c: FirecrackerConfig, egress: &Egress) -> Arc<FirecrackerBackend> {
    let b = FirecrackerBackend::new(c, ProcessRunner::default()).with_egress(Arc::new(ToProxy(egress.clone())));
    if jailer().is_some() {
        assert!(matches!(b.jail_state(), JailState::On(_)), "the jailer can't run: {:?}", b.jail_state());
    }
    Arc::new(b)
}

/// Sessions boot, then start from a template: how long each takes, that
/// a restored session works as a booted one does, sleeps and wakes, and
/// that two restored sessions share no randomness or identity.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs root, KVM, firecracker, and a kernel and an image whose ai6529-init is this build's"]
async fn firecracker_sessions_start_from_a_template() {
    let root = scratch("fc-tpl");
    let runner = ProcessRunner::default();
    let ruleset = root.join("ai6529.nft").to_string_lossy().into_owned();
    execute(&runner, &privileged::host_up(DEFAULT_PROXY, &ruleset)).await.unwrap();
    let egress = proxy(&root);
    let listener = TcpListener::bind(SocketAddr::V4(DEFAULT_PROXY)).await.unwrap();
    let e = egress.clone();
    tokio::spawn(async move { e.serve(listener).await });
    let site = site().await;

    // Before: sessions that boot.
    let cold_root = root.join("cold");
    let cold = backend(config(&cold_root, false, 0, false), &egress);
    let mut boots = Vec::new();
    for i in 0..5u16 {
        let mut s = Session::new(spec(&format!("e2e-boot-{i}")), net(130 + i), cold.clone(), root.join("cp")).unwrap();
        boots.push(usable(&mut s).await);
        s.destroy().await.unwrap();
    }
    println!("from the request to a shell, booting: {}", millis(&boots));

    // The template, built once.
    let fc = backend(config(&root, true, 0, false), &egress);
    let started = Instant::now();
    let t = fc.prepare_template(&spec("e2e-probe"), &net(139)).await.unwrap();
    let mem = std::fs::metadata(t.memory()).map(|m| m.len()).unwrap_or(0);
    println!(
        "template {} built in {} ms; its memory file is {mem} bytes long",
        t.key.id(),
        started.elapsed().as_millis()
    );
    let du = std::process::Command::new("du").args(["-sk", &t.dir]).output().unwrap();
    println!("the template takes {}", String::from_utf8_lossy(&du.stdout).trim());

    // After: sessions that start from it.
    let backend: Arc<dyn Backend> = fc.clone();
    let mut restores = Vec::new();
    let mut kept = Vec::new();
    for i in 0..6u16 {
        let id = format!("e2e-tpl-{i}");
        let n = net(140 + i);
        egress
            .register(ClientRegistration::with_source(
                ClientId::new(&id).unwrap(),
                IpAddr::V4(n.guest_ip),
                ClientPolicy::default(),
            ))
            .unwrap();
        let mut s = Session::new(spec(&id), n, backend.clone(), root.join("cp")).unwrap();
        restores.push(usable(&mut s).await);
        kept.push(s);
    }
    println!("from the request to a shell, from the template: {}", millis(&restores));

    // Two restored guests share no randomness, boot ID or machine ID.
    let a = identity(&kept[0]).await;
    let b = identity(&kept[1]).await;
    unique(&a, &b);
    assert_eq!(a.hostname, "e2e-tpl-0");
    let probe = ExecRequest::new(["sh", "-c", "ls /sys/bus/acpi/drivers/ 2>/dev/null | tr '\\n' ' '; echo; dmesg | grep -i -E 'vmgenid|crng|ai6529-init' | tail -8; true"]);
    println!("the restored guest's kernel:\n{}", ok(&kept[0].exec(&probe).await.unwrap()));

    // A restored session works as a booted one: its user, cgroup and
    // process limit, its workspace, and the proxy through its tap device.
    let s = &kept[0];
    let out = ok(&s
        .exec(&ExecRequest::new(["sh", "-c", "id -u; cat /proc/self/cgroup /sys/fs/cgroup/session/pids.max"]))
        .await
        .unwrap());
    assert_eq!(out, "1000\n0::/session\n128\n");
    let out = ok(&s
        .exec(&ExecRequest::new([
            "sh",
            "-c",
            "echo hi > /workspace/a.txt && cat /workspace/a.txt; df -k /workspace | tail -1",
        ]))
        .await
        .unwrap());
    assert!(out.starts_with("hi\n"), "{out}");
    let url = format!("http://127.0.0.1:{}/", site.port());
    let out = ok(&s.exec(&ExecRequest::new(["curl", "-sS", "--noproxy", "", &url])).await.unwrap());
    assert_eq!(out, "from the host", "through the proxy");
    let direct = ExecRequest {
        timeout: Some(Duration::from_secs(20)),
        ..ExecRequest::new(["curl", "-sS", "--noproxy", "*", "-m", "5", "http://1.1.1.1/"])
    };
    assert_ne!(s.exec(&direct).await.unwrap().code, Some(0));

    // A restored session sleeps and wakes, and its workspace survives.
    let mut s = kept.remove(0);
    let info = s.sleep().await.unwrap();
    println!("sleep of a restored session: {info:?}");
    let woke = s.wake(1).await.unwrap();
    println!("its wake: {woke:?}");
    assert_eq!(ok(&s.exec(&ExecRequest::new(["cat", "/workspace/a.txt"])).await.unwrap()), "hi\n");
    // A checkpoint of a stopped restored session starts a VM again.
    s.stop().await.unwrap();
    let cp = s.checkpoint().await.unwrap();
    ai_host::workspace::check(&cp.path).unwrap();
    kept.insert(0, s);

    // Every session ends with nothing left behind.
    for mut s in kept {
        let (folder, pid) = fc.vm_of(s.id()).unwrap();
        let tap = s.net().tap();
        s.destroy().await.unwrap();
        nothing_left(&folder, pid, Some(&tap));
    }
    execute(&runner, &privileged::host_down()).await.unwrap();
    let _ = std::fs::remove_dir_all(&root);
}

/// The warm pool: what its paused guests hold, and sessions that start
/// from one.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs root, KVM, firecracker, and a kernel and an image whose ai6529-init is this build's"]
async fn firecracker_warm_pool_hands_out_paused_guests() {
    let root = scratch("fc-pool");
    let runner = ProcessRunner::default();
    let ruleset = root.join("ai6529.nft").to_string_lossy().into_owned();
    execute(&runner, &privileged::host_up(DEFAULT_PROXY, &ruleset)).await.unwrap();
    let egress = proxy(&root);
    // AI_HOST_FC_VSOCK=1 runs the pool's VMs with no network device.
    let vsock = std::env::var_os("AI_HOST_FC_VSOCK").is_some();
    let fc = backend(config(&root, true, 2, vsock), &egress);
    fc.prepare_template(&spec("e2e-pool-probe"), &net(159)).await.unwrap();
    let started = Instant::now();
    while fc.warm_pool_len() < 2 {
        assert!(started.elapsed() < Duration::from_secs(60), "the warm pool never filled");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    println!("the warm pool filled in {} ms", started.elapsed().as_millis());
    for pid in fc.warm_pool_pids() {
        let rollup = std::fs::read_to_string(format!("/proc/{pid}/smaps_rollup")).unwrap_or_default();
        let line = |k: &str| {
            rollup.lines().find(|l| l.starts_with(k)).unwrap_or("").split_whitespace().nth(1).unwrap_or("?").to_string()
        };
        println!("a paused guest in the pool, PID {pid}: Rss {} kB, Pss {} kB", line("Rss:"), line("Pss:"));
    }

    let backend: Arc<dyn Backend> = fc.clone();
    let mut sessions = Vec::new();
    let mut times = Vec::new();
    for i in 0..2u16 {
        let mut s =
            Session::new(spec(&format!("e2e-pool-{i}")), net(160 + i), backend.clone(), root.join("cp")).unwrap();
        times.push(usable(&mut s).await);
        sessions.push(s);
    }
    println!("from the request to a shell, from the warm pool: {}", millis(&times));
    let (a, b) = (identity(&sessions[0]).await, identity(&sessions[1]).await);
    unique(&a, &b);
    assert_eq!(b.hostname, "e2e-pool-1");
    // The session's workspace, not the pool's stand-in, and its own size.
    let out = ok(&sessions[0]
        .exec(&ExecRequest::new(["sh", "-c", "echo x > /workspace/w && cat /workspace/w"]))
        .await
        .unwrap());
    assert_eq!(out, "x\n");

    // The pool fills again.
    let started = Instant::now();
    while fc.warm_pool_len() < 2 {
        assert!(started.elapsed() < Duration::from_secs(60), "the warm pool never filled again");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    // A session from the pool sleeps and wakes in a folder of its own.
    let mut s = sessions.remove(0);
    s.sleep().await.unwrap();
    s.wake(1).await.unwrap();
    assert_eq!(ok(&s.exec(&ExecRequest::new(["cat", "/workspace/w"])).await.unwrap()), "x\n");
    sessions.push(s);
    for mut s in sessions {
        let (folder, pid) = fc.vm_of(s.id()).unwrap();
        let tap = (!vsock).then(|| s.net().tap());
        s.destroy().await.unwrap();
        nothing_left(&folder, pid, tap.as_deref());
    }
    fc.end_warm_pool().await;
    let pool = root.join("sessions").join(".pool");
    let left: Vec<_> =
        std::fs::read_dir(&pool).map(|d| d.flatten().map(|e| e.file_name()).collect()).unwrap_or_default();
    assert!(left.iter().all(|n| n.to_string_lossy().ends_with(".console.log")), "{left:?}");
    execute(&runner, &privileged::host_down()).await.unwrap();
    let _ = std::fs::remove_dir_all(&root);
}

/// A session with no network device starts from a template, reaches the
/// proxy over vsock, sleeps and wakes.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs root, KVM, firecracker, and a kernel and an image whose ai6529-init is this build's"]
async fn firecracker_vsock_session_from_a_template() {
    let root = scratch("fc-tpl-vsock");
    let runner = ProcessRunner::default();
    let ruleset = root.join("ai6529.nft").to_string_lossy().into_owned();
    execute(&runner, &privileged::host_up(DEFAULT_PROXY, &ruleset)).await.unwrap();
    let egress = proxy(&root);
    let site = site().await;
    let fc = backend(config(&root, true, 0, true), &egress);
    let n = net(170);
    let client = ClientId::new("e2e-tpl-vsock").unwrap();
    egress
        .register(ClientRegistration::with_source(client.clone(), IpAddr::V4(n.guest_ip), ClientPolicy::default()))
        .unwrap();
    fc.prepare_template(&spec("e2e-tpl-vsock"), &n).await.unwrap();
    let backend: Arc<dyn Backend> = fc.clone();
    let mut s = Session::new(spec("e2e-tpl-vsock"), n.clone(), backend, root.join("cp")).unwrap();
    println!("from the request to a shell, from the template, over vsock: {} ms", usable(&mut s).await.as_millis());
    let links = ok(&s.exec(&ExecRequest::new(["ls", "/sys/class/net"])).await.unwrap());
    assert_eq!(links.split_whitespace().collect::<Vec<_>>(), ["lo"], "{links}");
    let url = format!("http://127.0.0.1:{}/", site.port());
    let get = ExecRequest::new(["curl", "-sS", "--noproxy", "", &url]);
    assert_eq!(ok(&s.exec(&get).await.unwrap()), "from the host", "through the proxy over vsock");
    s.sleep().await.unwrap();
    s.wake(1).await.unwrap();
    assert_eq!(ok(&s.exec(&get).await.unwrap()), "from the host", "after the wake");
    let (folder, pid) = fc.vm_of(s.id()).unwrap();
    s.destroy().await.unwrap();
    nothing_left(&folder, pid, None);
    assert!(egress.unregister(&client).unwrap().records >= 2);
    execute(&runner, &privileged::host_down()).await.unwrap();
    let _ = std::fs::remove_dir_all(&root);
}

/// A template whose guest can't refresh its randomness and identity: the
/// image has neither perl nor python3, so the guest can't have its kernel
/// reseed. The template builds, since a template's boot needs neither,
/// but the first guest a session takes refuses its adoption. That session
/// boots, no later one starts from the template, and its warm pool ends.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs root, KVM, firecracker, debugfs, and a kernel and an image whose ai6529-init is this build's"]
async fn firecracker_template_that_cant_refresh_boots_its_sessions() {
    // Short: under the jailer the sessions folder takes at most 45 characters.
    let root = scratch("fc-norefresh");
    let runner = ProcessRunner::default();
    let ruleset = root.join("ai6529.nft").to_string_lossy().into_owned();
    execute(&runner, &privileged::host_up(DEFAULT_PROXY, &ruleset)).await.unwrap();
    let egress = proxy(&root);
    let image = root.join("no-reseed.ext4");
    std::fs::copy(env("AI_HOST_FC_ROOTFS"), &image).unwrap();
    for program in ["/usr/bin/perl", "/usr/bin/python3"] {
        let out = std::process::Command::new("debugfs")
            .args(["-w", "-R", &format!("rm {program}")])
            .arg(&image)
            .output()
            .unwrap();
        assert!(out.status.success(), "debugfs: {}", String::from_utf8_lossy(&out.stderr));
    }
    let spec = |id: &str| SessionSpec {
        image: ImageSpec { path: image.to_string_lossy().into_owned(), ..spec(id).image },
        ..spec(id)
    };
    let fc = backend(config(&root, true, 1, false), &egress);
    fc.prepare_template(&spec("e2e-unrefreshed-probe"), &net(175)).await.unwrap();
    let started = Instant::now();
    while fc.warm_pool_len() < 1 {
        assert!(started.elapsed() < Duration::from_secs(60), "the warm pool never filled");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    let backend: Arc<dyn Backend> = fc.clone();
    let mut sessions = Vec::new();
    let mut ids = Vec::new();
    for i in 0..2u16 {
        let mut s = Session::new(spec(&format!("e2e-unrefreshed-{i}")), net(176 + i), backend.clone(), root.join("cp"))
            .unwrap();
        println!("from the request to a shell, session {i}: {} ms", usable(&mut s).await.as_millis());
        ids.push(ok(&s.exec(&ExecRequest::new(["cat", "/proc/sys/kernel/random/boot_id"])).await.unwrap()));
        sessions.push(s);
    }
    assert_ne!(ids[0], ids[1], "two booted guests have boot IDs of their own");
    let refused = fc.prepare_template(&spec("e2e-unrefreshed-probe"), &net(175)).await.unwrap_err().to_string();
    assert!(refused.contains("refused session e2e-unrefreshed-0"), "{refused}");
    assert!(refused.contains("neither perl nor python3"), "{refused}");
    assert_eq!(fc.warm_pool_len(), 0, "a template given up keeps no warm pool");
    for mut s in sessions {
        let (folder, pid) = fc.vm_of(s.id()).unwrap();
        let tap = s.net().tap();
        s.destroy().await.unwrap();
        nothing_left(&folder, pid, Some(&tap));
    }
    fc.end_warm_pool().await;
    execute(&runner, &privileged::host_down()).await.unwrap();
    let _ = std::fs::remove_dir_all(&root);
}

/// Firecracker under its jailer: its user, chroot, PID namespace, seccomp
/// and cgroup; a guest that sees no file of the host's and holds no more
/// memory than its limit; and nothing left once the session ends.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs root, KVM, firecracker and its jailer (AI_HOST_JAILER), cgroup v2, and the guest build.sh makes"]
async fn firecracker_jailer_confines_the_vmm() {
    assert!(jailer().is_some(), "set AI_HOST_JAILER to the jailer's program");
    let root = scratch("fc-jail");
    let runner = ProcessRunner::default();
    let ruleset = root.join("ai6529.nft").to_string_lossy().into_owned();
    execute(&runner, &privileged::host_up(DEFAULT_PROXY, &ruleset)).await.unwrap();
    let egress = proxy(&root);
    let fc = backend(config(&root, false, 0, false), &egress);
    let backend: Arc<dyn Backend> = fc.clone();
    let n = net(180);
    let mut s = Session::new(spec("e2e-jail"), n.clone(), backend, root.join("cp")).unwrap();
    println!("from the request to a shell, booting under the jailer: {} ms", usable(&mut s).await.as_millis());
    let (folder, pid) = fc.vm_of(s.id()).unwrap();
    let pid = pid.expect("Firecracker's PID");
    let jail = folder.jail.clone().expect("a jail");

    // Its own user, a PID namespace in which it is PID 1, and seccomp in
    // filter mode on every thread.
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
    let field = |k: &str| status.lines().find(|l| l.starts_with(k)).unwrap_or("").to_string();
    println!("{}\n{}\n{}\n{}", field("Uid:"), field("Gid:"), field("NSpid:"), field("Seccomp:"));
    let uid_line = field("Uid:");
    let uids: Vec<&str> = uid_line.split_whitespace().skip(1).collect();
    assert!(uids.iter().all(|u| *u == jail.uid.to_string()), "{uids:?}");
    let nspid_line = field("NSpid:");
    let nspid: Vec<&str> = nspid_line.split_whitespace().skip(1).collect();
    assert_eq!(nspid.len(), 2, "a PID namespace of its own: {nspid:?}");
    assert_eq!(nspid[1], "1", "Firecracker is PID 1 in it");
    assert_ne!(
        std::fs::read_link(format!("/proc/{pid}/ns/pid")).unwrap(),
        std::fs::read_link("/proc/self/ns/pid").unwrap()
    );
    for task in std::fs::read_dir(format!("/proc/{pid}/task")).unwrap().flatten() {
        let st = std::fs::read_to_string(task.path().join("status")).unwrap_or_default();
        let comm = std::fs::read_to_string(task.path().join("comm")).unwrap_or_default();
        assert!(
            st.lines().any(|l| l == "Seccomp:\t2"),
            "thread {} ({}) has no seccomp filter",
            task.file_name().to_string_lossy(),
            comm.trim()
        );
    }

    // Its root is the chroot, which holds only what the VM needs, and a
    // file of the host's isn't there.
    println!("Firecracker's root, as this process sees it: {:?}", std::fs::read_link(format!("/proc/{pid}/root")));
    let mut names: Vec<String> = std::fs::read_dir(&folder.root)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    println!("the chroot holds {names:?}");
    for n in &names {
        assert!(
            ["dev", "run", "rootfs.ext4", "workspace.ext4", "vmlinux", "firecracker.sock", "v.sock"]
                .contains(&n.as_str())
                || n.starts_with("firecracker"),
            "{n} in the chroot"
        );
    }
    let canary = root.join("host-canary.txt");
    let secret = format!("canary-{}", now_ms());
    std::fs::write(&canary, &secret).unwrap();
    let through = format!("/proc/{pid}/root{}", canary.display());
    assert!(std::fs::read(&through).is_err(), "Firecracker's root reaches {}", canary.display());
    let mounts = std::fs::read_to_string(format!("/proc/{pid}/mountinfo")).unwrap();
    println!("Firecracker's mounts:\n{mounts}");
    assert!(!mounts.contains(" /proc ") && !mounts.contains(" /sys "), "{mounts}");

    // The guest sees its own disks and nothing of the host's.
    let out = ok(&s.exec(&ExecRequest::new(["sh", "-c", "ls /sys/block | grep -v '^loop' | tr '\\n' ' '; grep -rl --exclude-dir=proc --exclude-dir=sys \"$1\" / 2>/dev/null | head -3; true", "sh", &secret])).await.unwrap());
    println!("the guest's block devices and any file with the canary: {out}");
    assert!(out.starts_with("vda vdb "), "{out}");
    assert!(!out.contains("canary"), "the guest found the host's file: {out}");

    // The cgroup holds the session's limits.
    let cg = format!("{}/{}", privileged::CGROUP_ROOT, folder.cgroup);
    let read = |f: &str| std::fs::read_to_string(format!("{cg}/{f}")).unwrap().trim().to_string();
    assert_eq!(read("memory.max"), ((512u64 << 20) + (64 << 20)).to_string());
    assert_eq!(read("cpu.max"), "100000 100000");
    assert_eq!(read("memory.swap.max"), "0");
    let procs = read("cgroup.procs");
    assert!(procs.split_whitespace().any(|p| p == pid.to_string()), "{procs}");

    // The guest fills its memory and more: its own kernel stops it, and
    // the host's cgroup never gives the VM more than its limit.
    let hog = ExecRequest {
        timeout: Some(Duration::from_secs(120)),
        ..ExecRequest::new([
            "python3",
            "-c",
            "b = []\nfor i in range(64):\n    b.append(bytearray(32 << 20))\nprint(len(b))",
        ])
    };
    let out = s.exec(&hog).await.unwrap();
    println!(
        "a 2 GiB allocation in a 512 MiB guest: exit {:?}, {}",
        out.code,
        String::from_utf8_lossy(&out.stderr).lines().last().unwrap_or("")
    );
    assert_ne!(out.code, Some(0), "the guest held 2 GiB");
    let peak: u64 = read("memory.peak").parse().unwrap();
    println!("the VM's cgroup peaked at {peak} bytes, against a limit of {}", read("memory.max"));
    assert!(peak <= (512u64 << 20) + (64 << 20));
    assert_eq!(ok(&s.exec(&ExecRequest::new(["echo", "still here"])).await.unwrap()), "still here\n");
    assert!(Path::new(&format!("/proc/{pid}")).exists(), "Firecracker survived");

    // Ending the session leaves no process, mount, cgroup, tap or chroot.
    s.destroy().await.unwrap();
    nothing_left(&folder, Some(pid), Some(&n.tap()));
    assert!(!Path::new(&jail.dir).exists());
    execute(&runner, &privileged::host_down()).await.unwrap();
    let _ = std::fs::remove_dir_all(&root);
}
