//! An end-to-end run of the Mac backend: a Linux VM on Apple's
//! Virtualization framework, through the VM runner. Ignored by default: it
//! needs a Mac with Apple silicon, the runner deploy/release/macos/vm
//! builds, and the 64-bit ARM kernel and image deploy/guest/build.sh makes
//! on aarch64 Linux:
//!
//! ```text
//! deploy/release/macos/vm/build.sh target/vm
//! AI_HOST_VM_RUNNER=target/vm/6529-ai-vm AI_HOST_KERNEL=/srv/guest/Image \
//! AI_HOST_VZ_ROOTFS=/srv/guest/rootfs.ext4 \
//!   cargo test -p ai-host --test mac_backend -- --ignored --nocapture
//! ```
//!
//! It runs as the user who runs it; nothing here needs root.
#![cfg(target_os = "macos")]

use std::collections::BTreeMap;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ai_egress::{ClientId, ClientPolicy, ClientRegistration, Egress, EgressConfig, HostPattern, ProviderPolicy};
use ai_host::helper::Duplex;
use ai_host::net::{SessionRange, DEFAULT_PROXY};
use ai_host::{
    Backend, EgressSink, ExecOutput, ExecRequest, GuestStatus, HostError, ImageSpec, Limits, ProcessSpec, Session,
    SessionId, SessionKind, SessionNet, SessionSpec, SessionTrust, VzBackend, VzConfig,
};
use http_body_util::Full;
use hyper::body::Bytes;
use hyper::service::service_fn;
use hyper::Response;
use hyper_util::rt::TokioIo;
use tokio::net::TcpListener;

fn env(name: &str) -> String {
    let v = std::env::var(name).unwrap_or_else(|_| panic!("set {name}; see the top of this file"));
    std::fs::canonicalize(&v).unwrap_or_else(|e| panic!("{name}={v}: {e}")).to_string_lossy().into_owned()
}

fn scratch(name: &str) -> PathBuf {
    // Short: macOS takes socket paths up to 103 bytes.
    let d = PathBuf::from(format!("/tmp/vz-e2e-{name}-{}", std::process::id()));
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
        limits: Limits { cpu_millis: 2000, memory_bytes: 1024 << 20, disk_bytes: 256 << 20, pids: 128 },
        egress: Default::default(),
        trust: None,
        sleepable: false,
        gpu: None,
    }
}

/// A plain HTTP site on this Mac's loopback, which only the proxy reaches.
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

/// Hands each VM connection to the proxy as its session's, as the service
/// does.
struct ToProxy(Egress);

impl EgressSink for ToProxy {
    fn connection(&self, net: &SessionNet, stream: Box<dyn Duplex>) {
        self.0.serve_connection(stream, SocketAddr::from((net.guest_ip, 0)), SocketAddr::V4(net.proxy));
    }
}

fn ok(out: &ExecOutput) -> String {
    assert_eq!(out.code, Some(0), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn sh(script: &str) -> ExecRequest {
    ExecRequest { timeout: Some(Duration::from_secs(60)), ..ExecRequest::new(["sh", "-c", script]) }
}

async fn wait_exited(b: &dyn Backend, id: &SessionId) -> GuestStatus {
    for _ in 0..100 {
        let s = b.status(id).await.unwrap();
        if matches!(s, GuestStatus::Exited(_)) {
            return s;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("{id} never exited");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a Mac with Apple silicon, the VM runner, and the arm64 kernel and image deploy/guest/build.sh makes"]
async fn vz_session_end_to_end() {
    let root = scratch("life");
    let mut egress_config = EgressConfig::new(root.join("egress"));
    egress_config.provider = ProviderPolicy { refuse_non_public: false, ..ProviderPolicy::default() };
    let egress = Egress::new(egress_config).unwrap();
    let site = site().await;
    let net = SessionNet::for_index(SessionRange::DEFAULT, 102, DEFAULT_PROXY);
    let client = ClientId::new("e2e-vz").unwrap();
    // It may reach the site alone.
    let policy =
        ClientPolicy { allow: Some(vec![HostPattern::parse("127.0.0.1").unwrap()]), ..ClientPolicy::default() };
    egress.register(ClientRegistration::with_source(client.clone(), net.guest_ip.into(), policy)).unwrap();

    let config = VzConfig {
        runner: env("AI_HOST_VM_RUNNER"),
        kernel: env("AI_HOST_KERNEL"),
        sessions_dir: root.join("sessions").to_string_lossy().into_owned(),
        sockets_dir: root.join("s").to_string_lossy().into_owned(),
        ..VzConfig::default()
    };
    let backend: Arc<dyn Backend> = Arc::new(VzBackend::new(config, Arc::new(ToProxy(egress.clone()))));
    let image = env("AI_HOST_VZ_ROOTFS");
    let mut s = Session::new(spec("e2e-vz", image.clone()), net, backend.clone(), root.join("checkpoints")).unwrap();
    let boot = Instant::now();
    s.create(None).await.unwrap();
    s.start().await.unwrap();
    println!("create and start took {} ms", boot.elapsed().as_millis());

    // The guest's own kernel on 64-bit ARM, the session's user, its cgroup,
    // two cores and no network device but the loopback.
    let out = s.exec(&sh("uname -rm; id -u; cat /proc/self/cgroup; nproc; ls /sys/class/net")).await.unwrap();
    println!("in the VM: {}", ok(&out).replace('\n', " | "));
    assert!(ok(&out).contains(" aarch64\n1000\n0::/session\n2\nlo\n"), "{}", ok(&out));
    let out = s.exec(&ExecRequest::new(["cat", "/sys/fs/cgroup/session/pids.max"])).await.unwrap();
    assert_eq!(ok(&out).trim(), "128");
    // The workspace the guest formatted, owned by the session's user.
    let out = s.exec(&sh("stat -c %u /workspace; df -k /workspace | tail -1")).await.unwrap();
    assert!(ok(&out).starts_with("1000\n/dev/vdb "), "{}", ok(&out));
    let out = s.exec(&sh("echo hi > /workspace/a.txt && cat /workspace/a.txt")).await.unwrap();
    assert_eq!(ok(&out), "hi\n");
    let out = s.exec(&sh("grep -c '^overlay / overlay' /proc/mounts")).await.unwrap();
    assert_eq!(ok(&out).trim(), "1", "the root is an overlay held in memory");

    std::fs::write(root.join("in.bin"), vec![42u8; 300_000]).unwrap();
    s.copy_in(&root.join("in.bin"), "/workspace/in.bin").await.unwrap();
    s.copy_out("/workspace/in.bin", &root.join("out.bin")).await.unwrap();
    assert_eq!(std::fs::read(root.join("out.bin")).unwrap(), vec![42u8; 300_000]);

    // Through the proxy, over the VM's vsock, to an allowed host. NO_PROXY
    // names 127.0.0.1, which inside the VM is the VM itself.
    let url = format!("http://127.0.0.1:{}/", site.port());
    let out = s.exec(&ExecRequest::new(["curl", "-sS", "--noproxy", "", &url])).await.unwrap();
    assert_eq!(ok(&out), "from the host", "through the proxy");
    // A host the session's list leaves out: the proxy refuses it.
    let out = s
        .exec(&ExecRequest::new(["curl", "-sS", "-o", "/dev/null", "-w", "%{http_code}", "http://example.com/"]))
        .await
        .unwrap();
    assert_eq!(ok(&out), "403", "a host the list leaves out");
    let out = s.exec(&sh("curl -sS -m 10 https://example.com/ 2>&1; echo \" exit $?\"")).await.unwrap();
    assert!(!ok(&out).trim().ends_with("exit 0"), "HTTPS to a host the list leaves out: {}", ok(&out));
    // Without the proxy nothing gets out, at once: the VM has no route.
    let direct = ExecRequest {
        timeout: Some(Duration::from_secs(20)),
        ..ExecRequest::new(["curl", "-sS", "--noproxy", "*", "-m", "5", "http://1.1.1.1/"])
    };
    let started = Instant::now();
    let out = s.exec(&direct).await.unwrap();
    assert_ne!(out.code, Some(0));
    println!("a direct connection: {}", String::from_utf8_lossy(&out.stderr).trim());
    assert!(started.elapsed() < Duration::from_secs(4), "took {:?}", started.elapsed());
    let records = std::fs::read_to_string(egress.records_path(&client)).unwrap();
    assert!(records.lines().any(|l| l.contains("\"status\":200")), "{records}");
    assert!(records.lines().any(|l| l.contains("example.com") && l.contains("\"refused\"")), "{records}");

    // A command that outlives its timeout is killed in the guest.
    let slow = ExecRequest { timeout: Some(Duration::from_secs(2)), ..ExecRequest::new(["sleep", "30"]) };
    assert!(matches!(s.exec(&slow).await, Err(HostError::Timeout(_))));
    tokio::time::sleep(Duration::from_millis(500)).await;
    let out = s.exec(&sh("pgrep -x sleep | wc -l")).await.unwrap();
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
    assert!(!root.join("sessions").join("e2e-vz").exists(), "the workspace goes with the session");
    let head = egress.unregister(&client).unwrap();
    assert!(head.records >= 3, "{head:?}");

    // A new session from the checkpoint, unpacked by its own guest, finds
    // the file with its owner. It records TLS, so its guest trusts the
    // proxy's authority.
    let net2 = SessionNet::for_index(SessionRange::DEFAULT, 103, DEFAULT_PROXY);
    let mut from = spec("e2e-vz-2", image.clone());
    from.trust = Some(SessionTrust { ca_pem: "SESSION CA\n".into(), bundle_pem: "ROOTS\nSESSION CA\n".into() });
    let mut again = Session::new(from, net2, backend.clone(), root.join("checkpoints")).unwrap();
    again.create(Some(&running)).await.unwrap();
    again.start().await.unwrap();
    let out = again.exec(&ExecRequest::new(["stat", "-c", "%u %n", "/workspace/a.txt"])).await.unwrap();
    assert_eq!(ok(&out), "1000 /workspace/a.txt\n");
    let out = again.exec(&sh("cat \"$SSL_CERT_FILE\" /etc/ssl/certs/ca-certificates.crt")).await.unwrap();
    assert_eq!(ok(&out), "ROOTS\nSESSION CA\nROOTS\nSESSION CA\n");
    again.destroy().await.unwrap();

    // A main process that ends shows as the session's exit, with its code.
    let net3 = SessionNet::for_index(SessionRange::DEFAULT, 104, DEFAULT_PROXY);
    let mut short = spec("e2e-vz-3", image);
    short.process.argv = vec!["sh".into(), "-c".into(), "exit 7".into()];
    let mut ends = Session::new(short, net3, backend.clone(), root.join("checkpoints")).unwrap();
    ends.create(None).await.unwrap();
    ends.start().await.unwrap();
    assert_eq!(wait_exited(backend.as_ref(), ends.id()).await, GuestStatus::Exited(Some(7)));
    ends.destroy().await.unwrap();
    let _ = std::fs::remove_dir_all(&root);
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

/// The sleeping sessions' tests on a Mac: a process that counts in memory
/// sleeps, wakes and carries on, in a backend that knew nothing of it; the
/// clock is right after the wake; a second wake of a generation is refused.
/// It needs macOS 14 or later, and a signed-in user: Apple's framework
/// keeps the saved state under a key in that user's keychain.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a Mac with macOS 14, a signed-in user, the VM runner, and the 64-bit ARM kernel and an image whose ai6529-init is this build's"]
async fn vz_session_sleeps_and_wakes() {
    let root = scratch("sleep");
    let mut egress_config = EgressConfig::new(root.join("egress"));
    egress_config.provider = ProviderPolicy { refuse_non_public: false, ..ProviderPolicy::default() };
    let egress = Egress::new(egress_config).unwrap();
    let config = VzConfig {
        runner: env("AI_HOST_VM_RUNNER"),
        kernel: env("AI_HOST_KERNEL"),
        sessions_dir: root.join("sessions").to_string_lossy().into_owned(),
        sockets_dir: root.join("s").to_string_lossy().into_owned(),
        ..VzConfig::default()
    };
    let backend: Arc<dyn Backend> = Arc::new(VzBackend::new(config.clone(), Arc::new(ToProxy(egress.clone()))));
    let net = SessionNet::for_index(SessionRange::DEFAULT, 110, DEFAULT_PROXY);
    let mut counting = spec("e2e-vz-sleep", env("AI_HOST_VZ_ROOTFS"));
    counting.sleepable = true;
    counting.limits.memory_bytes = 512 << 20;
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

    tokio::time::sleep(Duration::from_secs(10)).await;

    let after_restart: Arc<dyn Backend> = Arc::new(VzBackend::new(config.clone(), Arc::new(ToProxy(egress.clone()))));
    assert_eq!(after_restart.asleep().await.unwrap().len(), 1);
    let record = s.record().clone();
    let mut woken =
        Session::asleep(counting.clone(), net.clone(), after_restart.clone(), root.join("checkpoints"), record)
            .unwrap();
    let woke = woken.wake(1).await.unwrap();
    println!("wake: {woke:?}");
    let host_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;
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
    assert!(e.contains("runs") || e.contains("wakes once"), "{e}");
    assert_eq!(woken.sleep().await.unwrap().generation, 2);
    woken.wake(2).await.unwrap();
    assert_eq!(count(&woken).await.0, before.0);
    woken.destroy().await.unwrap();

    // A session that started without a sleep policy can't sleep on a Mac.
    let plain_net = SessionNet::for_index(SessionRange::DEFAULT, 111, DEFAULT_PROXY);
    let mut plain = Session::new(
        spec("e2e-vz-plain", env("AI_HOST_VZ_ROOTFS")),
        plain_net,
        backend.clone(),
        root.join("checkpoints"),
    )
    .unwrap();
    plain.create(None).await.unwrap();
    plain.start().await.unwrap();
    assert!(matches!(plain.sleep().await, Err(HostError::NotSupported(_))));
    plain.destroy().await.unwrap();
    let _ = std::fs::remove_dir_all(&root);
}
