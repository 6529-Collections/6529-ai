//! Services: long-running apps with a restart policy, a health check, and
//! ports published on the host's loopback.
//!
//! Inbound traffic reaches a service only through its published loopback
//! port. An [`InboundHook`] hears when a port is published or withdrawn;
//! the only hook here, [`LoopbackOnly`], does nothing with it. Nothing
//! outside this crate uses this module, so a hosting session that the
//! service runs has no published port at all.

use std::io;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::sync::Arc;
use std::time::Duration;

use http_body_util::Empty;
use hyper::body::Bytes;
use hyper::Request;
use hyper_util::rt::TokioIo;
use serde::{Deserialize, Serialize};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{watch, Mutex};
use tokio::task::JoinHandle;
use tokio::time::Instant;

use crate::backend::{Backend, ExecRequest, GuestStatus};
use crate::error::HostError;
use crate::session::Session;
use crate::spec::SessionId;
use crate::BoxFuture;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "policy", rename_all = "kebab-case")]
pub enum RestartPolicy {
    Never,
    /// Restart after a non-zero exit or a failed health check.
    OnFailure {
        max_restarts: u32,
    },
    /// Restart after any exit or a failed health check.
    Always {
        max_restarts: u32,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Probe {
    /// GET on the guest's address and port; 2xx and 3xx are healthy.
    Http { port: u16, path: String },
    /// A command inside the guest; exit code 0 is healthy.
    Command { argv: Vec<String> },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthCheck {
    pub probe: Probe,
    pub interval_ms: u64,
    pub timeout_ms: u64,
    /// Consecutive failures before the service counts as unhealthy.
    pub failures: u32,
    /// Checks wait this long after each start, while the app boots.
    pub grace_ms: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublishedPort {
    pub guest_port: u16,
    /// On 127.0.0.1; 0 lets the host pick.
    pub host_port: u16,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceSpec {
    pub restart: RestartPolicy,
    pub health: Option<HealthCheck>,
    #[serde(default)]
    pub publish: Vec<PublishedPort>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Health {
    Starting,
    Healthy,
    Unhealthy,
    Exited(Option<i32>),
    /// The restart policy's limit was reached; the supervisor has stopped.
    GaveUp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceStatus {
    pub health: Health,
    pub restarts: u32,
    pub consecutive_failures: u32,
}

pub trait HealthProbe: Send + Sync {
    fn check(&self) -> BoxFuture<'_, bool>;
}

/// What the supervisor needs from a running service.
pub trait ServiceControl: Send + Sync {
    fn status(&self) -> BoxFuture<'_, Result<GuestStatus, HostError>>;
    fn restart(&self) -> BoxFuture<'_, Result<(), HostError>>;
}

/// Watches a service until told to stop or until its policy gives up.
/// Without a health check it still restarts a process that exits.
pub async fn supervise(
    spec: ServiceSpec,
    probe: Option<Arc<dyn HealthProbe>>,
    control: Arc<dyn ServiceControl>,
    status: watch::Sender<ServiceStatus>,
    mut stop: watch::Receiver<bool>,
) {
    let interval = Duration::from_millis(spec.health.as_ref().map(|h| h.interval_ms).unwrap_or(5_000).max(10));
    let mut st = ServiceStatus { health: Health::Starting, restarts: 0, consecutive_failures: 0 };
    status.send_replace(st);
    let mut started = Instant::now();

    let max = match spec.restart {
        RestartPolicy::Never => 0,
        RestartPolicy::OnFailure { max_restarts } | RestartPolicy::Always { max_restarts } => max_restarts,
    };

    loop {
        tokio::select! {
            _ = tokio::time::sleep(interval) => {}
            _ = stop.changed() => return,
        }

        let failed = match control.status().await {
            Ok(GuestStatus::Exited(code)) => {
                st.health = Health::Exited(code);
                status.send_replace(st);
                let restart = match spec.restart {
                    RestartPolicy::Never => false,
                    RestartPolicy::OnFailure { .. } => code != Some(0),
                    RestartPolicy::Always { .. } => true,
                };
                if !restart {
                    return;
                }
                true
            }
            // Can't tell how it is; that counts as a failed check.
            Err(_) => health_failed(&spec, &mut st),
            Ok(_) => match (&spec.health, &probe) {
                (Some(h), Some(p)) => {
                    if started.elapsed() < Duration::from_millis(h.grace_ms) {
                        continue;
                    }
                    let ok =
                        tokio::time::timeout(Duration::from_millis(h.timeout_ms), p.check()).await.unwrap_or(false);
                    if ok {
                        st.consecutive_failures = 0;
                        st.health = Health::Healthy;
                        false
                    } else {
                        health_failed(&spec, &mut st)
                    }
                }
                _ => {
                    st.health = Health::Healthy;
                    false
                }
            },
        };
        status.send_replace(st);
        if !failed || spec.restart == RestartPolicy::Never {
            continue;
        }
        if st.restarts >= max {
            st.health = Health::GaveUp;
            status.send_replace(st);
            return;
        }
        // Back off 1, 2, 4 ... up to 60 seconds, so a service that dies at
        // once doesn't spin the host.
        let backoff = Duration::from_secs(1u64 << st.restarts.min(6)).min(Duration::from_secs(60));
        tokio::select! {
            _ = tokio::time::sleep(backoff) => {}
            _ = stop.changed() => return,
        }
        // A failed restart counts against the limit too, so a service that
        // can't start at all ends in GaveUp rather than retrying forever.
        let _ = control.restart().await;
        st.restarts += 1;
        st.consecutive_failures = 0;
        st.health = Health::Starting;
        status.send_replace(st);
        started = Instant::now();
    }
}

/// Counts a failed check; true once there are enough in a row to act.
fn health_failed(spec: &ServiceSpec, st: &mut ServiceStatus) -> bool {
    st.consecutive_failures += 1;
    let needed = spec.health.as_ref().map(|h| h.failures.max(1)).unwrap_or(1);
    if st.consecutive_failures >= needed {
        st.health = Health::Unhealthy;
        true
    } else {
        false
    }
}

/// HTTP health check against the guest's address, which the host can
/// reach on the session's link.
pub struct HttpProbe {
    pub addr: SocketAddr,
    pub path: String,
}

impl HealthProbe for HttpProbe {
    fn check(&self) -> BoxFuture<'_, bool> {
        Box::pin(async move {
            let attempt = async {
                let stream = TcpStream::connect(self.addr).await.ok()?;
                let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream)).await.ok()?;
                tokio::spawn(conn);
                let req = Request::get(self.path.as_str())
                    .header("host", self.addr.to_string())
                    .header("user-agent", "6529-ai-health")
                    .body(Empty::<Bytes>::new())
                    .ok()?;
                let resp = sender.send_request(req).await.ok()?;
                Some(resp.status().is_success() || resp.status().is_redirection())
            };
            attempt.await.unwrap_or(false)
        })
    }
}

/// Command health check, run inside the guest.
pub struct CommandProbe {
    pub backend: Arc<dyn Backend>,
    pub id: SessionId,
    pub argv: Vec<String>,
}

impl HealthProbe for CommandProbe {
    fn check(&self) -> BoxFuture<'_, bool> {
        Box::pin(async move {
            let req = ExecRequest::new(self.argv.clone());
            matches!(self.backend.exec(&self.id, &req).await, Ok(out) if out.success())
        })
    }
}

/// The probe a health check asks for, pointed at this session.
pub fn probe_for(check: &HealthCheck, session: &Session, backend: Arc<dyn Backend>) -> Arc<dyn HealthProbe> {
    match &check.probe {
        Probe::Http { port, path } => Arc::new(HttpProbe {
            addr: SocketAddr::V4(SocketAddrV4::new(session.net().guest_ip, *port)),
            path: path.clone(),
        }),
        Probe::Command { argv } => Arc::new(CommandProbe { backend, id: session.id().clone(), argv: argv.clone() }),
    }
}

/// A session behind a lock, so the supervisor and the host's API can both
/// act on it.
pub struct SessionControl(pub Arc<Mutex<Session>>);

impl ServiceControl for SessionControl {
    fn status(&self) -> BoxFuture<'_, Result<GuestStatus, HostError>> {
        Box::pin(async move { self.0.lock().await.status().await })
    }

    fn restart(&self) -> BoxFuture<'_, Result<(), HostError>> {
        Box::pin(async move { self.0.lock().await.restart().await })
    }
}

/// Where inbound access would attach. When a service's port is published
/// on loopback, `published` is called with that address. No hook that
/// carries traffic from beyond the machine, such as an onion service or a
/// public HTTPS proxy, is built. The host itself never exposes a service
/// beyond loopback.
pub trait InboundHook: Send + Sync {
    fn published(&self, service: &SessionId, guest_port: u16, local: SocketAddr);
    fn withdrawn(&self, service: &SessionId, guest_port: u16);
}

/// The default: loopback only.
pub struct LoopbackOnly;

impl InboundHook for LoopbackOnly {
    fn published(&self, _: &SessionId, _: u16, _: SocketAddr) {}
    fn withdrawn(&self, _: &SessionId, _: u16) {}
}

/// A port forwarded from the host's loopback to the guest. Dropping it
/// closes the listener and tells the hook.
pub struct Published {
    pub local: SocketAddr,
    pub guest_port: u16,
    service: SessionId,
    hook: Arc<dyn InboundHook>,
    task: JoinHandle<()>,
}

impl Drop for Published {
    fn drop(&mut self) {
        self.task.abort();
        self.hook.withdrawn(&self.service, self.guest_port);
    }
}

/// Listens on 127.0.0.1 and copies each connection to `target`, the
/// guest's address on its link. In user space, so publishing needs no
/// firewall change and no root.
pub async fn publish(
    service: &SessionId,
    port: PublishedPort,
    target: SocketAddr,
    hook: Arc<dyn InboundHook>,
) -> io::Result<Published> {
    let listener = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port.host_port)).await?;
    let local = listener.local_addr()?;
    let task = tokio::spawn(async move {
        loop {
            let Ok((mut inbound, _)) = listener.accept().await else {
                tokio::time::sleep(Duration::from_millis(50)).await;
                continue;
            };
            tokio::spawn(async move {
                if let Ok(mut outbound) = TcpStream::connect(target).await {
                    let _ = tokio::io::copy_bidirectional(&mut inbound, &mut outbound).await;
                }
            });
        }
    });
    hook.published(service, port.guest_port, local);
    Ok(Published { local, guest_port: port.guest_port, service: service.clone(), hook, task })
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::convert::Infallible;
    use std::sync::Mutex as StdMutex;

    use http_body_util::Full;
    use hyper::service::service_fn;
    use hyper::{Response, StatusCode};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::*;

    #[derive(Default)]
    struct ScriptedProbe(StdMutex<VecDeque<bool>>);

    impl HealthProbe for ScriptedProbe {
        fn check(&self) -> BoxFuture<'_, bool> {
            let ok = self.0.lock().unwrap().pop_front().unwrap_or(true);
            Box::pin(async move { ok })
        }
    }

    #[derive(Default)]
    struct FakeService {
        statuses: StdMutex<VecDeque<GuestStatus>>,
        restarts: StdMutex<u32>,
    }

    impl ServiceControl for FakeService {
        fn status(&self) -> BoxFuture<'_, Result<GuestStatus, HostError>> {
            let s = self.statuses.lock().unwrap().pop_front().unwrap_or(GuestStatus::Running);
            Box::pin(async move { Ok(s) })
        }
        fn restart(&self) -> BoxFuture<'_, Result<(), HostError>> {
            *self.restarts.lock().unwrap() += 1;
            Box::pin(async { Ok(()) })
        }
    }

    fn spec(restart: RestartPolicy) -> ServiceSpec {
        ServiceSpec {
            restart,
            health: Some(HealthCheck {
                probe: Probe::Http { port: 80, path: "/".into() },
                interval_ms: 1_000,
                timeout_ms: 500,
                failures: 3,
                grace_ms: 0,
            }),
            publish: vec![],
        }
    }

    struct Run {
        status: watch::Receiver<ServiceStatus>,
        stop: watch::Sender<bool>,
        task: JoinHandle<()>,
        service: Arc<FakeService>,
    }

    fn run(spec: ServiceSpec, checks: &[bool], statuses: &[GuestStatus]) -> Run {
        let probe = Arc::new(ScriptedProbe(StdMutex::new(checks.iter().copied().collect())));
        let service =
            Arc::new(FakeService { statuses: StdMutex::new(statuses.iter().copied().collect()), ..Default::default() });
        let (tx, status) =
            watch::channel(ServiceStatus { health: Health::Starting, restarts: 0, consecutive_failures: 0 });
        let (stop, stop_rx) = watch::channel(false);
        let task = tokio::spawn(supervise(spec, Some(probe), service.clone(), tx, stop_rx));
        Run { status, stop, task, service }
    }

    #[tokio::test(start_paused = true)]
    async fn a_healthy_service_is_left_alone() {
        let r = run(spec(RestartPolicy::Always { max_restarts: 3 }), &[true; 5], &[]);
        tokio::time::sleep(Duration::from_millis(5_500)).await;
        assert_eq!(r.status.borrow().health, Health::Healthy);
        assert_eq!(*r.service.restarts.lock().unwrap(), 0);
        r.stop.send_replace(true);
        r.task.await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn three_failed_checks_in_a_row_restart_it() {
        // Checks each second: two failures, a success that resets the
        // count, then three failures, the third at 6 s.
        let r =
            run(spec(RestartPolicy::OnFailure { max_restarts: 5 }), &[false, false, true, false, false, false], &[]);
        tokio::time::sleep(Duration::from_millis(5_500)).await;
        assert_eq!(r.status.borrow().health, Health::Healthy);
        assert_eq!(r.status.borrow().consecutive_failures, 2);
        tokio::time::sleep(Duration::from_millis(1_000)).await;
        assert_eq!(r.status.borrow().health, Health::Unhealthy);
        assert_eq!(*r.service.restarts.lock().unwrap(), 0);
        // The first restart waits one second of back-off.
        tokio::time::sleep(Duration::from_millis(1_000)).await;
        assert_eq!(*r.service.restarts.lock().unwrap(), 1);
        assert_eq!(r.status.borrow().restarts, 1);
        tokio::time::sleep(Duration::from_millis(1_000)).await;
        assert_eq!(r.status.borrow().health, Health::Healthy);
        r.stop.send_replace(true);
        r.task.await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn the_policy_gives_up_after_its_limit() {
        let r = run(spec(RestartPolicy::OnFailure { max_restarts: 2 }), &[false; 100], &[]);
        r.task.await.unwrap();
        assert_eq!(r.status.borrow().health, Health::GaveUp);
        assert_eq!(*r.service.restarts.lock().unwrap(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn exits_follow_the_policy() {
        // A clean exit under on-failure stays down.
        let r = run(spec(RestartPolicy::OnFailure { max_restarts: 5 }), &[], &[GuestStatus::Exited(Some(0))]);
        r.task.await.unwrap();
        assert_eq!(r.status.borrow().health, Health::Exited(Some(0)));
        assert_eq!(*r.service.restarts.lock().unwrap(), 0);

        // A crash under on-failure comes back.
        let r = run(spec(RestartPolicy::OnFailure { max_restarts: 5 }), &[], &[GuestStatus::Exited(Some(1))]);
        tokio::time::sleep(Duration::from_millis(2_500)).await;
        assert_eq!(*r.service.restarts.lock().unwrap(), 1);
        r.stop.send_replace(true);
        r.task.await.unwrap();

        // A clean exit under always comes back too.
        let r = run(spec(RestartPolicy::Always { max_restarts: 5 }), &[], &[GuestStatus::Exited(Some(0))]);
        tokio::time::sleep(Duration::from_millis(2_500)).await;
        assert_eq!(*r.service.restarts.lock().unwrap(), 1);
        r.stop.send_replace(true);
        r.task.await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn never_restart_reports_unhealthy_and_keeps_watching() {
        let r = run(spec(RestartPolicy::Never), &[false, false, false, true], &[]);
        tokio::time::sleep(Duration::from_millis(3_500)).await;
        assert_eq!(r.status.borrow().health, Health::Unhealthy);
        tokio::time::sleep(Duration::from_millis(1_000)).await;
        assert_eq!(r.status.borrow().health, Health::Healthy);
        assert_eq!(*r.service.restarts.lock().unwrap(), 0);
        r.stop.send_replace(true);
        r.task.await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn checks_wait_out_the_grace_period() {
        let mut s = spec(RestartPolicy::Always { max_restarts: 1 });
        s.health.as_mut().unwrap().grace_ms = 10_000;
        let r = run(s, &[false; 100], &[]);
        tokio::time::sleep(Duration::from_millis(9_500)).await;
        assert_eq!(r.status.borrow().health, Health::Starting);
        assert_eq!(r.status.borrow().consecutive_failures, 0);
        r.stop.send_replace(true);
        r.task.await.unwrap();
    }

    async fn web(status: StatusCode) -> SocketAddr {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let (s, _) = l.accept().await.unwrap();
                tokio::spawn(async move {
                    let svc = service_fn(move |_req| async move {
                        let mut r = Response::new(Full::new(Bytes::from_static(b"ok")));
                        *r.status_mut() = status;
                        Ok::<_, Infallible>(r)
                    });
                    let _ = hyper::server::conn::http1::Builder::new().serve_connection(TokioIo::new(s), svc).await;
                });
            }
        });
        addr
    }

    #[tokio::test]
    async fn the_http_probe_reads_the_status() {
        assert!(HttpProbe { addr: web(StatusCode::OK).await, path: "/health".into() }.check().await);
        assert!(HttpProbe { addr: web(StatusCode::FOUND).await, path: "/".into() }.check().await);
        assert!(!HttpProbe { addr: web(StatusCode::SERVICE_UNAVAILABLE).await, path: "/".into() }.check().await);
        let closed = TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap();
        assert!(!HttpProbe { addr: closed, path: "/".into() }.check().await);
    }

    #[derive(Default)]
    struct RecordingHook(StdMutex<Vec<String>>);

    impl InboundHook for RecordingHook {
        fn published(&self, service: &SessionId, guest_port: u16, local: SocketAddr) {
            assert!(local.ip().is_loopback());
            self.0.lock().unwrap().push(format!("published {service}:{guest_port}"));
        }
        fn withdrawn(&self, service: &SessionId, guest_port: u16) {
            self.0.lock().unwrap().push(format!("withdrawn {service}:{guest_port}"));
        }
    }

    #[tokio::test]
    async fn a_published_port_reaches_the_guest_and_tells_the_hook() {
        // An echo server stands in for the guest's app.
        let app = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let target = app.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let (mut s, _) = app.accept().await.unwrap();
                tokio::spawn(async move {
                    let (mut r, mut w) = s.split();
                    let _ = tokio::io::copy(&mut r, &mut w).await;
                });
            }
        });
        let hook = Arc::new(RecordingHook::default());
        let id = SessionId::new("web-1").unwrap();
        let p = publish(&id, PublishedPort { guest_port: 8080, host_port: 0 }, target, hook.clone()).await.unwrap();
        assert!(p.local.ip().is_loopback());

        let mut c = TcpStream::connect(p.local).await.unwrap();
        c.write_all(b"ping").await.unwrap();
        let mut buf = [0u8; 4];
        c.read_exact(&mut buf).await.unwrap();
        assert_eq!(&buf, b"ping");

        drop(p);
        assert_eq!(*hook.0.lock().unwrap(), ["published web-1:8080", "withdrawn web-1:8080"]);
    }

    #[test]
    fn service_specs_read_from_json() {
        let s: ServiceSpec = serde_json::from_str(
            r#"{"restart": {"policy": "on-failure", "max_restarts": 3},
                "health": {"probe": {"kind": "command", "argv": ["pg_isready"]},
                           "interval_ms": 5000, "timeout_ms": 2000, "failures": 3, "grace_ms": 30000},
                "publish": [{"guest_port": 5432, "host_port": 0}]}"#,
        )
        .unwrap();
        assert_eq!(s.restart, RestartPolicy::OnFailure { max_restarts: 3 });
        assert_eq!(s.health.unwrap().probe, Probe::Command { argv: vec!["pg_isready".into()] });
    }
}
