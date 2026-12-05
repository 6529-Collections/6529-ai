//! End-to-end runs of the real backends. Ignored by default: each needs
//! root and programs this repository doesn't download.
//!
//! gVisor, as root:
//!
//! ```text
//! AI_HOST_RUNSC=/usr/local/bin/runsc AI_HOST_ROOTFS=/srv/rootfs \
//!   cargo test -p ai-host --test linux_backends -- --ignored gvisor
//! ```
//!
//! The root filesystem needs `sh`, `cat`, `sleep`, `sync`, `tar` and
//! `wget` (busybox has them all). The host needs iproute2, nftables and
//! e2fsprogs 1.43 or later, and nothing else on 10.65.0.0/16.
//!
//! Firecracker, as root on a machine with /dev/kvm:
//!
//! ```text
//! AI_HOST_FIRECRACKER=/usr/local/bin/firecracker AI_HOST_KERNEL=/srv/vmlinux \
//! AI_HOST_FC_ROOTFS=/srv/rootfs.ext4 \
//!   cargo test -p ai-host --test linux_backends -- --ignored firecracker
//! ```
//!
//! The image must carry `ai6529-init` (crates/ai-guest) as its init.
//! deploy/guest/build.sh builds such an image and its kernel. With
//! `AI_HOST_JAILER=/path/to/jailer` every Firecracker test runs its VMs
//! under Firecracker's jailer.
#![cfg(target_os = "linux")]

use std::collections::BTreeMap;
use std::convert::Infallible;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ai_egress::{ClientId, ClientPolicy, ClientRegistration, Egress, EgressConfig, ProviderPolicy};
use ai_host::helper::Duplex;
use ai_host::net::{SessionRange, DEFAULT_PROXY};
use ai_host::runner::execute;
use ai_host::{
    privileged, Backend, EgressSink, ExecRequest, FirecrackerBackend, FirecrackerConfig, GuestStatus, GvisorBackend,
    GvisorConfig, HostError, ImageSpec, Limits, ProcessRunner, ProcessSpec, Session, SessionId, SessionKind,
    SessionNet, SessionSpec,
};
use http_body_util::Full;
use hyper::body::Bytes;
use hyper::service::service_fn;
use hyper::Response;
use hyper_util::rt::TokioIo;
use tokio::net::TcpListener;

/// Firecracker's jailer, when `AI_HOST_JAILER` names its program: the
/// Firecracker tests then run every VM under it, and refuse to run
/// without it.
fn jailer_config() -> Option<ai_host::jailer::JailerConfig> {
    std::env::var("AI_HOST_JAILER").ok().map(|jailer| ai_host::jailer::JailerConfig {
        jailer,
        uid_base: ai_host::jailer::DEFAULT_UID_BASE,
        required: true,
        network_without: false,
    })
}

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("set {name}; see the top of this file"))
}

fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ai-host-e2e-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn spec(id: &str, image: String) -> SessionSpec {
    SessionSpec {
        id: SessionId::new(id).unwrap(),
        kind: SessionKind::Work,
        image: ImageSpec { digest: format!("sha256:{}", "0".repeat(64)), path: image, oci: None },
        process: ProcessSpec {
            argv: vec!["sleep".into(), "3600".into()],
            env: BTreeMap::new(),
            cwd: "/workspace".into(),
            uid: 1000,
            gid: 1000,
        },
        limits: Limits { cpu_millis: 1000, memory_bytes: 512 << 20, disk_bytes: 256 << 20, pids: 128 },
        egress: Default::default(),
        trust: None,
        sleepable: false,
        gpu: None,
    }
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

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs root, runsc, an unpacked root filesystem, iproute2, nftables and e2fsprogs"]
async fn gvisor_session_end_to_end() {
    let root = scratch("gvisor");
    let runner = ProcessRunner::default();
    let ruleset = root.join("ai6529.nft").to_string_lossy().into_owned();
    execute(&runner, &privileged::host_up(DEFAULT_PROXY, &ruleset)).await.unwrap();

    // The internet access proxy on the sessions' proxy address. It may
    // reach loopback here, so the test's site can stand in for the internet.
    let mut egress_config = EgressConfig::new(root.join("egress"));
    egress_config.provider = ProviderPolicy { refuse_non_public: false, ..ProviderPolicy::default() };
    let egress = Egress::new(egress_config).unwrap();
    let net = SessionNet::for_index(SessionRange::DEFAULT, 100, DEFAULT_PROXY);
    let client = ClientId::new("e2e-gvisor").unwrap();
    egress
        .register(ClientRegistration::with_source(client.clone(), IpAddr::V4(net.guest_ip), ClientPolicy::default()))
        .unwrap();
    let listener = TcpListener::bind(SocketAddr::V4(DEFAULT_PROXY)).await.unwrap();
    let e = egress.clone();
    tokio::spawn(async move { e.serve(listener).await });
    let site = site().await;

    let config = GvisorConfig {
        runsc: env("AI_HOST_RUNSC"),
        state_dir: root.join("runsc").to_string_lossy().into_owned(),
        sessions_dir: root.join("sessions").to_string_lossy().into_owned(),
        ..GvisorConfig::default()
    };
    let backend: Arc<dyn Backend> = Arc::new(GvisorBackend::new(config, ProcessRunner::default()));
    let image = env("AI_HOST_ROOTFS");
    let mut s =
        Session::new(spec("e2e-gvisor", image.clone()), net, backend.clone(), root.join("checkpoints")).unwrap();
    s.create(None).await.unwrap();
    s.start().await.unwrap();

    let out =
        s.exec(&ExecRequest::new(["sh", "-c", "echo hi > /workspace/a.txt && cat /workspace/a.txt"])).await.unwrap();
    assert_eq!(out.stdout, b"hi\n", "{}", String::from_utf8_lossy(&out.stderr));

    let url = format!("http://127.0.0.1:{}/", site.port());
    let out = s.exec(&ExecRequest::new(["wget", "-q", "-O", "-", &url])).await.unwrap();
    assert_eq!(out.stdout, b"from the host", "through the proxy: {}", String::from_utf8_lossy(&out.stderr));

    // Without the proxy nothing gets out, and it fails fast.
    let direct = ExecRequest {
        timeout: Some(Duration::from_secs(20)),
        ..ExecRequest::new(["sh", "-c", "unset http_proxy HTTP_PROXY; wget -q -T 5 -O - http://1.1.1.1/"])
    };
    let started = Instant::now();
    assert_ne!(s.exec(&direct).await.unwrap().code, Some(0));
    assert!(started.elapsed() < Duration::from_secs(4), "took {:?}", started.elapsed());

    let cp = s.checkpoint().await.unwrap();
    s.stop().await.unwrap();
    s.destroy().await.unwrap();
    let head = egress.unregister(&client).unwrap();
    assert!(head.records >= 1);
    s.set_egress(head.records, head.sha256);
    assert_eq!(s.record().checkpoints[0].sha256, cp.sha256);

    // A new session from the checkpoint finds the file.
    let net2 = SessionNet::for_index(SessionRange::DEFAULT, 101, DEFAULT_PROXY);
    let mut again = Session::new(spec("e2e-gvisor-2", image), net2, backend, root.join("checkpoints")).unwrap();
    again.create(Some(&cp)).await.unwrap();
    again.start().await.unwrap();
    let out = again.exec(&ExecRequest::new(["cat", "/workspace/a.txt"])).await.unwrap();
    assert_eq!(out.stdout, b"hi\n");
    again.destroy().await.unwrap();

    execute(&runner, &privileged::host_down()).await.unwrap();
}

/// Polls the backend until the session's main process has ended.
async fn wait_exited(backend: &dyn Backend, id: &SessionId) -> GuestStatus {
    for _ in 0..100 {
        let status = backend.status(id).await.unwrap();
        if matches!(status, GuestStatus::Exited(_)) {
            return status;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("{id}'s main process never ended");
}

fn ok(out: &ai_host::ExecOutput) -> String {
    assert_eq!(out.code, Some(0), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs root, KVM, firecracker, and the kernel and image deploy/guest/build.sh makes"]
async fn firecracker_session_end_to_end() {
    let root = scratch("firecracker");
    let runner = ProcessRunner::default();
    let ruleset = root.join("ai6529.nft").to_string_lossy().into_owned();
    execute(&runner, &privileged::host_up(DEFAULT_PROXY, &ruleset)).await.unwrap();

    let mut egress_config = EgressConfig::new(root.join("egress"));
    egress_config.provider = ProviderPolicy { refuse_non_public: false, ..ProviderPolicy::default() };
    let egress = Egress::new(egress_config).unwrap();
    let net = SessionNet::for_index(SessionRange::DEFAULT, 102, DEFAULT_PROXY);
    let client = ClientId::new("e2e-firecracker").unwrap();
    egress
        .register(ClientRegistration::with_source(client.clone(), IpAddr::V4(net.guest_ip), ClientPolicy::default()))
        .unwrap();
    let listener = TcpListener::bind(SocketAddr::V4(DEFAULT_PROXY)).await.unwrap();
    let e = egress.clone();
    tokio::spawn(async move { e.serve(listener).await });
    let site = site().await;

    let config = FirecrackerConfig {
        firecracker: env("AI_HOST_FIRECRACKER"),
        kernel: env("AI_HOST_KERNEL"),
        sessions_dir: root.join("sessions").to_string_lossy().into_owned(),
        jailer: jailer_config(),
        ..FirecrackerConfig::default()
    };
    let backend: Arc<dyn Backend> = Arc::new(FirecrackerBackend::new(config, ProcessRunner::default()));
    let image = env("AI_HOST_FC_ROOTFS");
    let mut s =
        Session::new(spec("e2e-firecracker", image.clone()), net, backend.clone(), root.join("checkpoints")).unwrap();
    let boot = Instant::now();
    s.create(None).await.unwrap();
    s.start().await.unwrap();
    println!("create and start took {} ms", boot.elapsed().as_millis());

    // The guest's own kernel, the session's user, and its cgroup.
    let out = s.exec(&ExecRequest::new(["sh", "-c", "uname -r; id -u; cat /proc/self/cgroup"])).await.unwrap();
    println!("in the VM: {}", ok(&out).replace('\n', " | "));
    assert!(ok(&out).contains("\n1000\n0::/session\n"), "{}", ok(&out));
    let out = s.exec(&ExecRequest::new(["cat", "/sys/fs/cgroup/session/pids.max"])).await.unwrap();
    assert_eq!(ok(&out).trim(), "128");

    let out =
        s.exec(&ExecRequest::new(["sh", "-c", "echo hi > /workspace/a.txt && cat /workspace/a.txt"])).await.unwrap();
    assert_eq!(ok(&out), "hi\n");
    // The root is an overlay held in memory, over the read-only image.
    let out = s.exec(&ExecRequest::new(["sh", "-c", "grep -c '^overlay / overlay' /proc/mounts"])).await.unwrap();
    assert_eq!(ok(&out).trim(), "1");

    // Files in and out, through the agent.
    std::fs::write(root.join("in.bin"), vec![42u8; 300_000]).unwrap();
    s.copy_in(&root.join("in.bin"), "/workspace/in.bin").await.unwrap();
    s.copy_out("/workspace/in.bin", &root.join("out.bin")).await.unwrap();
    assert_eq!(std::fs::read(root.join("out.bin")).unwrap(), vec![42u8; 300_000]);

    // Through the proxy. The environment's NO_PROXY names 127.0.0.1, which
    // inside the VM is the VM itself, so curl is told to ignore it.
    let url = format!("http://127.0.0.1:{}/", site.port());
    let out = s.exec(&ExecRequest::new(["curl", "-sS", "--noproxy", "", &url])).await.unwrap();
    assert_eq!(ok(&out), "from the host", "through the proxy");

    // Without the proxy nothing gets out, and it fails fast.
    let direct = ExecRequest {
        timeout: Some(Duration::from_secs(20)),
        ..ExecRequest::new(["curl", "-sS", "--noproxy", "*", "-m", "5", "http://1.1.1.1/"])
    };
    let started = Instant::now();
    assert_ne!(s.exec(&direct).await.unwrap().code, Some(0));
    assert!(started.elapsed() < Duration::from_secs(4), "took {:?}", started.elapsed());

    // A command that outlives its timeout is killed in the guest.
    let slow = ExecRequest { timeout: Some(Duration::from_secs(2)), ..ExecRequest::new(["sleep", "30"]) };
    assert!(matches!(s.exec(&slow).await, Err(HostError::Timeout(_))));
    tokio::time::sleep(Duration::from_millis(500)).await;
    let out = s.exec(&ExecRequest::new(["sh", "-c", "pgrep -x sleep | wc -l"])).await.unwrap();
    assert_eq!(ok(&out).trim(), "1", "only the session's own sleep is left");

    // A checkpoint while it runs, then one while it is stopped, which boots
    // the VM again to read the workspace: the same files, the same bytes.
    let running = s.checkpoint().await.unwrap();
    s.stop().await.unwrap();
    assert!(matches!(backend.status(s.id()).await.unwrap(), GuestStatus::Exited(_)));
    let stopped = s.checkpoint().await.unwrap();
    assert_eq!(stopped.sha256, running.sha256);
    ai_host::workspace::check(&running.path).unwrap();

    // A restart boots it again, with the workspace as it was.
    s.start().await.unwrap();
    let out = s.exec(&ExecRequest::new(["cat", "/workspace/a.txt"])).await.unwrap();
    assert_eq!(ok(&out), "hi\n");
    s.stop().await.unwrap();
    s.destroy().await.unwrap();
    let head = egress.unregister(&client).unwrap();
    assert!(head.records >= 1);

    // A new session from the checkpoint finds the file, with its owner.
    let net2 = SessionNet::for_index(SessionRange::DEFAULT, 103, DEFAULT_PROXY);
    let mut again =
        Session::new(spec("e2e-firecracker-2", image.clone()), net2, backend.clone(), root.join("checkpoints"))
            .unwrap();
    again.create(Some(&running)).await.unwrap();
    again.start().await.unwrap();
    let out = again.exec(&ExecRequest::new(["stat", "-c", "%u %n", "/workspace/a.txt"])).await.unwrap();
    assert_eq!(ok(&out), "1000 /workspace/a.txt\n");
    again.destroy().await.unwrap();

    // A main process that ends shows as the session's exit, with its code.
    let net3 = SessionNet::for_index(SessionRange::DEFAULT, 104, DEFAULT_PROXY);
    let mut short = spec("e2e-firecracker-3", image);
    short.process.argv = vec!["sh".into(), "-c".into(), "exit 7".into()];
    let mut ends = Session::new(short, net3, backend.clone(), root.join("checkpoints")).unwrap();
    ends.create(None).await.unwrap();
    ends.start().await.unwrap();
    assert_eq!(wait_exited(backend.as_ref(), ends.id()).await, GuestStatus::Exited(Some(7)));
    ends.destroy().await.unwrap();

    execute(&runner, &privileged::host_down()).await.unwrap();
}

/// Hands each VM connection to the proxy as its session's, as the service
/// does.
struct ToProxy(Egress);

impl EgressSink for ToProxy {
    fn connection(&self, net: &SessionNet, stream: Box<dyn Duplex>) {
        self.0.serve_connection(stream, SocketAddr::from((net.guest_ip, 0)), SocketAddr::V4(net.proxy));
    }
}

/// A Firecracker session with no network device: the guest has only `lo`,
/// reaches the proxy over vsock, and after a sleep and a wake reaches it
/// again on a new connection.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs root, KVM, firecracker, and a kernel and an image whose ai6529-init is this build's"]
async fn firecracker_session_over_vsock() {
    let root = scratch("fc-vsock");
    let runner = ProcessRunner::default();
    let ruleset = root.join("ai6529.nft").to_string_lossy().into_owned();
    execute(&runner, &privileged::host_up(DEFAULT_PROXY, &ruleset)).await.unwrap();

    let mut egress_config = EgressConfig::new(root.join("egress"));
    egress_config.provider = ProviderPolicy { refuse_non_public: false, ..ProviderPolicy::default() };
    let egress = Egress::new(egress_config).unwrap();
    let net = SessionNet::for_index(SessionRange::DEFAULT, 105, DEFAULT_PROXY);
    let client = ClientId::new("e2e-fc-vsock").unwrap();
    egress
        .register(ClientRegistration::with_source(client.clone(), IpAddr::V4(net.guest_ip), ClientPolicy::default()))
        .unwrap();
    let site = site().await;

    let config = FirecrackerConfig {
        firecracker: env("AI_HOST_FIRECRACKER"),
        kernel: env("AI_HOST_KERNEL"),
        sessions_dir: root.join("sessions").to_string_lossy().into_owned(),
        jailer: jailer_config(),
        vsock_egress: true,
        ..FirecrackerConfig::default()
    };
    let backend: Arc<dyn Backend> = Arc::new(
        FirecrackerBackend::new(config.clone(), ProcessRunner::default())
            .with_egress(Arc::new(ToProxy(egress.clone()))),
    );
    let mut sleepy = spec("e2e-fc-vsock", env("AI_HOST_FC_ROOTFS"));
    sleepy.sleepable = true;
    let mut s = Session::new(sleepy.clone(), net.clone(), backend.clone(), root.join("checkpoints")).unwrap();
    s.create(None).await.unwrap();
    s.start().await.unwrap();
    assert!(!std::path::Path::new(&format!("/sys/class/net/{}", net.tap())).exists(), "no tap device");
    let links = ok(&s.exec(&ExecRequest::new(["sh", "-c", "ls /sys/class/net"])).await.unwrap());
    assert_eq!(links.split_whitespace().collect::<Vec<_>>(), ["lo"], "the guest's links: {links}");

    let url = format!("http://127.0.0.1:{}/", site.port());
    let get = ExecRequest::new(["curl", "-sS", "--noproxy", "", &url]);
    assert_eq!(ok(&s.exec(&get).await.unwrap()), "from the host", "through the proxy over vsock");
    // Nothing gets out but through the proxy.
    let direct = ExecRequest {
        timeout: Some(Duration::from_secs(20)),
        ..ExecRequest::new(["curl", "-sS", "--noproxy", "*", "-m", "5", "http://1.1.1.1/"])
    };
    assert_ne!(s.exec(&direct).await.unwrap().code, Some(0));

    // A sleep and a wake, in a backend that knew nothing of the session:
    // the proxy is reached again, on a connection opened after the wake.
    s.sleep().await.unwrap();
    let after_restart: Arc<dyn Backend> = Arc::new(
        FirecrackerBackend::new(config, ProcessRunner::default()).with_egress(Arc::new(ToProxy(egress.clone()))),
    );
    let record = s.record().clone();
    let mut woken = Session::asleep(sleepy, net, after_restart, root.join("checkpoints"), record).unwrap();
    let woke = woken.wake(1).await.unwrap();
    println!("wake over vsock: {woke:?}");
    assert_eq!(ok(&woken.exec(&get).await.unwrap()), "from the host", "through the proxy after the wake");

    woken.destroy().await.unwrap();
    let head = egress.unregister(&client).unwrap();
    assert!(head.records >= 2, "{head:?}");
    execute(&runner, &privileged::host_down()).await.unwrap();
}

/// What the counting main process last wrote: its PID and its count, or
/// zeros before its first write.
async fn count(s: &Session) -> (u32, u64) {
    let out = s.exec(&ExecRequest::new(["cat", "/workspace/count"])).await.unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    let mut words = text.split_whitespace();
    let pid = words.next().and_then(|w| w.parse().ok()).unwrap_or(0);
    let n = words.next().and_then(|w| w.parse().ok()).unwrap_or(0);
    (pid, n)
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64
}

/// The four tests of a first step for sleeping sessions: a process that
/// counts in memory sleeps, wakes and carries on; a session wakes in a
/// backend that knew nothing of it, as after a restart of the service; the
/// guest's clock is right after a wake; and a second wake of a generation
/// is refused.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs root, KVM, firecracker, and a kernel and an image whose ai6529-init is this build's"]
async fn firecracker_session_sleeps_and_wakes() {
    let root = scratch("fc-sleep");
    let runner = ProcessRunner::default();
    let ruleset = root.join("ai6529.nft").to_string_lossy().into_owned();
    execute(&runner, &privileged::host_up(DEFAULT_PROXY, &ruleset)).await.unwrap();
    let config = FirecrackerConfig {
        firecracker: env("AI_HOST_FIRECRACKER"),
        kernel: env("AI_HOST_KERNEL"),
        sessions_dir: root.join("sessions").to_string_lossy().into_owned(),
        jailer: jailer_config(),
        ..FirecrackerConfig::default()
    };
    let backend: Arc<dyn Backend> = Arc::new(FirecrackerBackend::new(config.clone(), ProcessRunner::default()));
    let net = SessionNet::for_index(SessionRange::DEFAULT, 110, DEFAULT_PROXY);
    let mut counting = spec("e2e-fc-sleep", env("AI_HOST_FC_ROOTFS"));
    let script = "i=0; while :; do i=$((i+1)); echo \"$$ $i\" > /workspace/count; sleep 0.1; done";
    counting.process.argv = vec!["sh".into(), "-c".into(), script.into()];
    let mut s = Session::new(counting.clone(), net.clone(), backend.clone(), root.join("checkpoints")).unwrap();
    s.create(None).await.unwrap();
    s.start().await.unwrap();
    let started = Instant::now();
    while count(&s).await.1 < 20 {
        assert!(started.elapsed() < Duration::from_secs(30), "the count never reached 20");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let before = count(&s).await;
    let probe = ExecRequest::new(["sh", "-c", "dmesg | grep -i -E 'vmgenid|random' | tail -5; true"]);
    println!("the guest's kernel on its random state:\n{}", ok(&s.exec(&probe).await.unwrap()));
    let rss = std::process::Command::new("sh")
        .args(["-c", "grep VmRSS /proc/$(pgrep -f -- '--id e2e-fc-sleep' | head -1)/status"])
        .output()
        .unwrap();
    println!("Firecracker's resident memory on the host: {}", String::from_utf8_lossy(&rss.stdout).trim());

    let info = s.sleep().await.unwrap();
    println!("sleep: {info:?}");
    assert_eq!(info.generation, 1);
    assert!(info.memory_kept_bytes < info.memory_bytes, "holes where the memory held zeros: {info:?}");
    assert_eq!(backend.status(s.id()).await.unwrap(), GuestStatus::Asleep);
    let dir = root.join("sessions").join("e2e-fc-sleep");
    for f in ["sleep.json", "sleep-1.memory", "sleep-1.vmstate", "workspace.ext4"] {
        assert!(dir.join(f).is_file(), "{f} is kept");
    }
    // No VM runs, and no tap device is left.
    let fc = std::process::Command::new("pgrep").args(["-f", "--id e2e-fc-sleep"]).output().unwrap();
    assert!(fc.stdout.is_empty(), "a Firecracker process runs: {}", String::from_utf8_lossy(&fc.stdout));
    assert!(!std::path::Path::new(&format!("/sys/class/net/{}", net.tap())).exists());

    tokio::time::sleep(Duration::from_secs(20)).await;

    // A backend that never saw the session, as after the service starts
    // again, finds it from its files and wakes it.
    let after_restart: Arc<dyn Backend> = Arc::new(FirecrackerBackend::new(config.clone(), ProcessRunner::default()));
    let found = after_restart.asleep().await.unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!((found[0].spec.id.as_str(), found[0].info.generation), ("e2e-fc-sleep", 1));
    let record = s.record().clone();
    let mut woken =
        Session::asleep(counting.clone(), net.clone(), after_restart.clone(), root.join("checkpoints"), record)
            .unwrap();
    let woke = woken.wake(1).await.unwrap();
    println!("wake: {woke:?}");

    // The clock is the host's, not the one the sleep left.
    let host_ms = now_ms();
    let out = woken.exec(&ExecRequest::new(["date", "+%s%3N"])).await.unwrap();
    let guest_ms: u64 = ok(&out).trim().parse().unwrap();
    println!("guest clock {guest_ms}, host clock {host_ms}");
    assert!(guest_ms.abs_diff(host_ms) < 2_000, "the guest's clock is {guest_ms}, the host's {host_ms}");

    // The same process counts on from where it was.
    let right_after = count(&woken).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let later = count(&woken).await;
    println!("count before the sleep {before:?}, at the wake {right_after:?}, a second later {later:?}");
    assert_eq!(right_after.0, before.0, "the same main process");
    assert!(right_after.1 >= before.1 && right_after.1 < before.1 + 100, "it carried on: {before:?} {right_after:?}");
    assert!(later.1 > right_after.1, "it counts: {right_after:?} {later:?}");
    assert_eq!(after_restart.status(woken.id()).await.unwrap(), GuestStatus::Running);

    // A second wake of generation 1 is refused, by either backend.
    for b in [&after_restart, &backend] {
        let e = b.wake(woken.id(), 1).await.unwrap_err().to_string();
        assert!(e.contains("runs") || e.contains("wakes once"), "{e}");
    }

    // A checkpoint of the woken session works as before.
    let cp = woken.checkpoint().await.unwrap();
    ai_host::workspace::check(&cp.path).unwrap();

    // Generation 2: its files replace generation 1's, and generation 1
    // stays spent.
    let info2 = woken.sleep().await.unwrap();
    println!("second sleep: {info2:?}");
    assert_eq!(info2.generation, 2);
    assert!(!dir.join("sleep-1.memory").exists() && dir.join("sleep-2.memory").is_file());
    let e = after_restart.wake(woken.id(), 1).await.unwrap_err().to_string();
    assert!(e.contains("generation 2"), "{e}");
    woken.wake(2).await.unwrap();
    assert_eq!(count(&woken).await.0, before.0);
    let e = after_restart.wake(woken.id(), 2).await.unwrap_err().to_string();
    assert!(e.contains("runs"), "{e}");

    // A session that ends asleep leaves nothing behind.
    woken.sleep().await.unwrap();
    woken.destroy().await.unwrap();
    assert!(!dir.exists(), "{} is gone", dir.display());
    execute(&runner, &privileged::host_down()).await.unwrap();
}

/// The same tests for gVisor, whose `runsc checkpoint` saves the sandbox
/// and `runsc restore` starts it again.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs root, runsc, an unpacked root filesystem with coreutils, iproute2, nftables and e2fsprogs"]
async fn gvisor_session_sleeps_and_wakes() {
    let root = scratch("gv-sleep");
    let runner = ProcessRunner::default();
    let ruleset = root.join("ai6529.nft").to_string_lossy().into_owned();
    execute(&runner, &privileged::host_up(DEFAULT_PROXY, &ruleset)).await.unwrap();
    let config = GvisorConfig {
        runsc: env("AI_HOST_RUNSC"),
        state_dir: root.join("runsc").to_string_lossy().into_owned(),
        sessions_dir: root.join("sessions").to_string_lossy().into_owned(),
        ..GvisorConfig::default()
    };
    let backend: Arc<dyn Backend> = Arc::new(GvisorBackend::new(config.clone(), ProcessRunner::default()));
    let net = SessionNet::for_index(SessionRange::DEFAULT, 120, DEFAULT_PROXY);
    let mut counting = spec("e2e-gv-sleep", env("AI_HOST_ROOTFS"));
    let script = "i=0; while :; do i=$((i+1)); echo \"$$ $i\" > /workspace/count; sleep 0.1; done";
    counting.process.argv = vec!["sh".into(), "-c".into(), script.into()];
    let mut s = Session::new(counting.clone(), net.clone(), backend.clone(), root.join("checkpoints")).unwrap();
    s.create(None).await.unwrap();
    s.start().await.unwrap();
    let started = Instant::now();
    while count(&s).await.1 < 20 {
        assert!(started.elapsed() < Duration::from_secs(30), "the count never reached 20");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let before = count(&s).await;
    let info = s.sleep().await.unwrap();
    println!("sleep: {info:?}");
    assert_eq!(info.generation, 1);
    assert_eq!(backend.status(s.id()).await.unwrap(), GuestStatus::Asleep);
    let dir = root.join("sessions").join("e2e-gv-sleep");
    assert!(dir.join("sleep.json").is_file() && dir.join("sleep-1").is_dir());
    assert!(!std::path::Path::new(&format!("/run/netns/{}", net.netns())).exists(), "its namespace is down");

    tokio::time::sleep(Duration::from_secs(10)).await;

    let after_restart: Arc<dyn Backend> = Arc::new(GvisorBackend::new(config.clone(), ProcessRunner::default()));
    let found = after_restart.asleep().await.unwrap();
    assert_eq!(found.len(), 1);
    let record = s.record().clone();
    let mut woken =
        Session::asleep(counting.clone(), net.clone(), after_restart.clone(), root.join("checkpoints"), record)
            .unwrap();
    let woke = woken.wake(1).await.unwrap();
    println!("wake: {woke:?}");
    let host_ms = now_ms();
    let out = woken.exec(&ExecRequest::new(["date", "+%s%3N"])).await.unwrap();
    let guest_ms: u64 = ok(&out).trim().parse().unwrap();
    println!("guest clock {guest_ms}, host clock {host_ms}");
    assert!(guest_ms.abs_diff(host_ms) < 2_000, "the guest's clock is {guest_ms}, the host's {host_ms}");
    let right_after = count(&woken).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let later = count(&woken).await;
    println!("count before the sleep {before:?}, at the wake {right_after:?}, a second later {later:?}");
    assert_eq!(right_after.0, before.0, "the same main process");
    assert!(right_after.1 >= before.1 && right_after.1 < before.1 + 100, "it carried on: {before:?} {right_after:?}");
    assert!(later.1 > right_after.1, "it counts: {right_after:?} {later:?}");
    let e = after_restart.wake(woken.id(), 1).await.unwrap_err().to_string();
    assert!(e.contains("wakes once"), "{e}");
    assert_eq!(woken.sleep().await.unwrap().generation, 2);
    assert!(!dir.join("sleep-1").exists());
    woken.wake(2).await.unwrap();
    assert_eq!(count(&woken).await.0, before.0);
    woken.destroy().await.unwrap();
    assert!(!dir.exists(), "{} is gone", dir.display());
    execute(&runner, &privileged::host_down()).await.unwrap();
}

/// A gVisor session with a GPU runs CUDA through nvproxy, and one without
/// a grant finds no NVIDIA device. As root on a computer with an NVIDIA GPU
/// and a driver runsc's nvproxy supports:
///
/// ```text
/// AI_HOST_RUNSC=/usr/local/bin/runsc AI_HOST_GPU_ROOTFS=/srv/cuda-sample \
/// AI_HOST_GPU_CUDA=/cuda-samples/vectorAdd \
///   cargo test -p ai-host --test linux_backends -- --ignored gvisor_session_with_a_gpu
/// ```
///
/// The root filesystem is a CUDA program's image, unpacked, with `sh`,
/// `sleep` and `test`; `AI_HOST_GPU_CUDA` is the command line that runs
/// the program, which must exit 0 when its CUDA work succeeds.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs root, runsc, an NVIDIA GPU whose driver runsc supports, and a CUDA program's root filesystem"]
async fn gvisor_session_with_a_gpu_runs_cuda() {
    let root = scratch("gv-gpu");
    let runner = ProcessRunner::default();
    let ruleset = root.join("ai6529.nft").to_string_lossy().into_owned();
    execute(&runner, &privileged::host_up(DEFAULT_PROXY, &ruleset)).await.unwrap();
    let runsc = env("AI_HOST_RUNSC");
    let host = ai_host::gpu::probe(&runner, &runsc).await.unwrap();
    let device = host.devices.iter().find(|d| !d.mig).expect("a GPU that isn't in MIG mode").clone();
    let config = GvisorConfig {
        runsc,
        state_dir: root.join("runsc").to_string_lossy().into_owned(),
        sessions_dir: root.join("sessions").to_string_lossy().into_owned(),
        nvidia: Some(host.clone()),
        ..GvisorConfig::default()
    };
    let backend: Arc<dyn Backend> = Arc::new(GvisorBackend::new(config, ProcessRunner::default()));
    let image = env("AI_HOST_GPU_ROOTFS");
    let cuda: Vec<String> = env("AI_HOST_GPU_CUDA").split_whitespace().map(str::to_string).collect();
    let grant = ai_host::GpuGrant::of(&device, &host.driver);
    let slot = |n: u16| SessionNet::for_index(SessionRange::DEFAULT, n, DEFAULT_PROXY);

    let mut with = spec("e2e-gpu", image.clone());
    with.gpu = Some(grant.clone());
    let mut s = Session::new(with, slot(130), backend.clone(), root.join("checkpoints")).unwrap();
    s.create(None).await.unwrap();
    s.start().await.unwrap();
    assert_eq!(s.record().gpu.as_ref(), Some(&grant));
    let out = s.exec(&ExecRequest::new(["nvidia-smi", "-L"])).await.unwrap();
    let listed = String::from_utf8_lossy(&out.stdout).into_owned();
    assert_eq!(out.code, Some(0), "nvidia-smi -L: {listed}{}", String::from_utf8_lossy(&out.stderr));
    assert!(listed.contains(&device.uuid), "{listed}");
    assert_eq!(listed.lines().filter(|l| l.starts_with("GPU ")).count(), 1, "{listed}");
    let run = ExecRequest { timeout: Some(Duration::from_secs(300)), ..ExecRequest::new(cuda.clone()) };
    let out = s.exec(&run).await.unwrap();
    assert_eq!(
        out.code,
        Some(0),
        "CUDA in the session with a GPU: {}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    // The GPU is one session's at a time.
    let mut twin = spec("e2e-gpu-twin", image.clone());
    twin.gpu = Some(grant.clone());
    let mut t = Session::new(twin, slot(131), backend.clone(), root.join("checkpoints")).unwrap();
    let err = t.create(None).await.unwrap_err().to_string();
    assert!(err.contains("one session's at a time"), "{err}");

    // A session without a grant has no NVIDIA device file and none of the
    // driver's files, and CUDA finds no GPU. The image may hold the empty
    // folder /usr/local/nvidia, which runsc made as a mount point.
    let mut plain =
        Session::new(spec("e2e-gpu-none", image), slot(132), backend.clone(), root.join("checkpoints")).unwrap();
    plain.create(None).await.unwrap();
    plain.start().await.unwrap();
    let look = "for f in /dev/nvidiactl /dev/nvidia-uvm /dev/nvidia0 /dev/nvidia1 /usr/local/nvidia/lib64 \
                /usr/local/nvidia/bin; do test -e $f && echo $f; done; true";
    let out = plain.exec(&ExecRequest::new(["sh", "-c", look])).await.unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout), "", "a session without a grant sees these");
    let out = plain.exec(&run).await.unwrap();
    assert_ne!(out.code, Some(0), "CUDA ran without a grant: {}", String::from_utf8_lossy(&out.stdout));

    plain.destroy().await.unwrap();
    s.destroy().await.unwrap();
    let _ = t.destroy().await;
    // Once the holder ends, the GPU is free.
    let mut next = spec("e2e-gpu-next", env("AI_HOST_GPU_ROOTFS"));
    next.gpu = Some(grant);
    let mut n = Session::new(next, slot(133), backend.clone(), root.join("checkpoints")).unwrap();
    n.create(None).await.unwrap();
    n.destroy().await.unwrap();
    execute(&runner, &privileged::host_down()).await.unwrap();
}
