//! The validator's pressure signal (spec 1.7): `GET /api/v1/pressure` on
//! the validator that shares this computer, every few seconds.
//!
//! The validator's side is not built yet, so the reading below is this
//! side's proposal for it. Every field is optional and unknown fields are
//! ignored, so either side can grow without breaking the other.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tokio::sync::watch;

const GIB: u64 = 1 << 30;

/// One answer from the validator.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", default)]
pub struct Reading {
    /// Vote lateness, 95th percentile over the last 10 minutes.
    pub vote_lateness_p95_ms: Option<u64>,
    /// The share of the CPU in use, from 0 to 1. Shown, not acted on.
    pub cpu_busy: Option<f64>,
    pub free_memory_bytes: Option<u64>,
    /// Whether the daily TDH run is under way.
    pub tdh_running: Option<bool>,
}

/// When a reading counts as pressure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rules {
    pub max_vote_lateness_ms: u64,
    /// Free memory below this counts as pressure: the memory the validator
    /// keeps in reserve for itself.
    pub memory_floor_bytes: u64,
    /// TDH runs count as pressure only on machines with less memory than this.
    pub tdh_small_machine_bytes: u64,
    /// How long the back-off lasts after the signal clears.
    pub hold: Duration,
}

impl Default for Rules {
    fn default() -> Self {
        Rules {
            max_vote_lateness_ms: 1_000,
            memory_floor_bytes: 4 * GIB,
            tdh_small_machine_bytes: 16 * GIB,
            hold: Duration::from_secs(120),
        }
    }
}

/// Why a reading is pressure, or `None` when it isn't.
pub fn assess(r: &Reading, total_memory_bytes: u64, rules: &Rules) -> Option<String> {
    if let Some(ms) = r.vote_lateness_p95_ms.filter(|&ms| ms > rules.max_vote_lateness_ms) {
        return Some(format!("vote lateness P95 is {ms} ms, over {} ms", rules.max_vote_lateness_ms));
    }
    if let Some(free) = r.free_memory_bytes.filter(|&b| b < rules.memory_floor_bytes) {
        return Some(format!(
            "free memory is {:.1} GiB, under the {:.1} GiB floor",
            free as f64 / GIB as f64,
            rules.memory_floor_bytes as f64 / GIB as f64
        ));
    }
    if r.tdh_running == Some(true) && total_memory_bytes > 0 && total_memory_bytes < rules.tdh_small_machine_bytes {
        return Some("the daily TDH run is under way on a machine with under 16 GiB".into());
    }
    None
}

/// Keeps the back-off on until `hold` after the last reading that was
/// pressure, so a signal that flickers doesn't restart engines each time.
#[derive(Clone, Debug, Default)]
pub struct Hold {
    last_pressure: Option<Instant>,
}

impl Hold {
    /// Takes one assessment at `now` and says whether to back off.
    pub fn update(&mut self, now: Instant, pressure: bool, hold: Duration) -> bool {
        if pressure {
            self.last_pressure = Some(now);
        }
        self.last_pressure.is_some_and(|t| now.saturating_duration_since(t) < hold)
    }
}

/// What the guard is doing, for status pages.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GuardStatus {
    /// Whether the service runs below normal priority.
    pub low_priority: bool,
    /// The pressure URL polled, if any.
    pub polling: Option<String>,
    /// True while engines run on half their threads and downloads wait.
    pub backing_off: bool,
    /// The last reason pressure was seen.
    pub reason: Option<String>,
    /// Unix seconds when backing off last started or ended.
    pub since: Option<u64>,
    pub last_reading: Option<Reading>,
    /// Why the last poll failed, if it did. A validator that doesn't
    /// answer gives no signal, so the guard doesn't back off for that.
    pub last_error: Option<String>,
}

/// How to poll.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PressureSettings {
    /// For example "http://127.0.0.1:8080/api/v1/pressure".
    pub url: String,
    pub every: Duration,
    /// The machine's memory, for the TDH rule.
    pub total_memory_bytes: u64,
    pub rules: Rules,
}

/// The validator shares this computer, so its address is on loopback.
/// Anything else would send the poll, and trust its answer, off the
/// machine.
pub fn check_url(url: &str) -> Result<(), String> {
    let rest = url.strip_prefix("http://").ok_or_else(|| format!("{url}: the pressure URL must be http://"))?;
    let authority = rest.split('/').next().unwrap_or("");
    let host = match authority.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or(""),
        None => authority.rsplit_once(':').map(|(h, _)| h).unwrap_or(authority),
    };
    let loopback = host == "localhost" || host.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback());
    if loopback {
        Ok(())
    } else {
        Err(format!("{url}: the pressure URL must be on this computer's loopback, where the validator runs"))
    }
}

fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Polls until `stop` turns true or its sender goes, publishing each
/// change on `status`.
pub async fn watch(settings: PressureSettings, status: watch::Sender<GuardStatus>, mut stop: watch::Receiver<bool>) {
    let client = match reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(4))
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            status.send_modify(|s| s.last_error = Some(format!("cannot make an HTTP client: {e}")));
            return;
        }
    };
    status.send_modify(|s| s.polling = Some(settings.url.clone()));
    let mut hold = Hold::default();
    loop {
        let (reading, error) = match poll(&client, &settings.url).await {
            Ok(r) => (Some(r), None),
            Err(e) => (None, Some(e)),
        };
        let reason = reading.as_ref().and_then(|r| assess(r, settings.total_memory_bytes, &settings.rules));
        let backing_off = hold.update(Instant::now(), reason.is_some(), settings.rules.hold);
        status.send_if_modified(|s| {
            let was = s.backing_off;
            if backing_off != was {
                s.since = Some(unix_now());
                match (&reason, backing_off) {
                    (Some(r), true) => log::warn!("the validator reports pressure: {r}; backing off"),
                    (_, false) => log::info!("the validator's pressure has cleared; back to full speed"),
                    _ => {}
                }
            }
            if reason.is_some() {
                s.reason = reason.clone();
            }
            if error != s.last_error {
                if let Some(e) = &error {
                    log::warn!("pressure poll: {e}");
                }
            }
            s.backing_off = backing_off;
            s.last_error = error.clone();
            if reading.is_some() {
                s.last_reading = reading.clone();
            }
            // Only a change of state wakes the watchers that act on it.
            backing_off != was
        });
        tokio::select! {
            _ = tokio::time::sleep(settings.every) => {}
            changed = stop.changed() => {
                if changed.is_err() || *stop.borrow() {
                    break;
                }
            }
        }
    }
}

async fn poll(client: &reqwest::Client, url: &str) -> Result<Reading, String> {
    let resp = client.get(url).send().await.map_err(|e| format!("no answer from {url}: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("{url} answered HTTP {}", resp.status().as_u16()));
    }
    let bytes = resp.bytes().await.map_err(|e| format!("reading {url}: {e}"))?;
    if bytes.len() > 64 * 1024 {
        return Err(format!("{url} answered with more than 64 KiB"));
    }
    serde_json::from_slice(&bytes).map_err(|e| format!("{url} answered something that is not a reading: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn each_rule_names_its_reason() {
        let rules = Rules::default();
        let calm = Reading {
            vote_lateness_p95_ms: Some(300),
            cpu_busy: Some(0.97),
            free_memory_bytes: Some(20 * GIB),
            tdh_running: Some(true),
        };
        assert_eq!(assess(&calm, 64 * GIB, &rules), None, "TDH on a big machine is no pressure");
        let late = Reading { vote_lateness_p95_ms: Some(1_500), ..calm.clone() };
        assert!(assess(&late, 64 * GIB, &rules).unwrap().contains("1500 ms"));
        let tight = Reading { free_memory_bytes: Some(3 * GIB), ..calm.clone() };
        assert!(assess(&tight, 64 * GIB, &rules).unwrap().contains("floor"));
        assert!(assess(&calm, 8 * GIB, &rules).unwrap().contains("TDH"));
        assert_eq!(assess(&Reading::default(), 8 * GIB, &rules), None, "an empty reading says nothing");
    }

    #[test]
    fn readings_ignore_fields_they_do_not_know() {
        let r: Reading = serde_json::from_str(r#"{"voteLatenessP95Ms": 12, "somethingNew": [1]}"#).unwrap();
        assert_eq!(r.vote_lateness_p95_ms, Some(12));
        assert_eq!(r.tdh_running, None);
    }

    #[test]
    fn the_back_off_lasts_until_the_hold_after_the_last_pressure() {
        let hold = Duration::from_secs(120);
        let t0 = Instant::now();
        let mut h = Hold::default();
        assert!(!h.update(t0, false, hold));
        assert!(h.update(t0, true, hold));
        assert!(h.update(t0 + Duration::from_secs(60), false, hold));
        assert!(h.update(t0 + Duration::from_secs(100), true, hold));
        assert!(h.update(t0 + Duration::from_secs(219), false, hold));
        assert!(!h.update(t0 + Duration::from_secs(221), false, hold));
    }

    #[test]
    fn only_loopback_urls_are_polled() {
        for ok in ["http://127.0.0.1:8080/api/v1/pressure", "http://[::1]:9/api/v1/pressure", "http://localhost/p"] {
            assert!(check_url(ok).is_ok(), "{ok}");
        }
        for bad in ["https://127.0.0.1/p", "http://192.0.2.1:8080/p", "http://validator.example/p", "ftp://x"] {
            assert!(check_url(bad).is_err(), "{bad}");
        }
    }

    /// A validator on loopback answering whatever the test sets.
    async fn fake_validator(answer: Arc<Mutex<String>>) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/api/v1/pressure", listener.local_addr().unwrap());
        tokio::spawn(async move {
            loop {
                let Ok((mut s, _)) = listener.accept().await else { return };
                let body = answer.lock().unwrap().clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = s.read(&mut buf).await;
                    let reply = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(reply.as_bytes()).await;
                });
            }
        });
        url
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_poll_backs_off_under_pressure_and_recovers() {
        let answer = Arc::new(Mutex::new(r#"{"voteLatenessP95Ms": 5000}"#.to_string()));
        let url = fake_validator(answer.clone()).await;
        let settings = PressureSettings {
            url: url.clone(),
            every: Duration::from_millis(20),
            total_memory_bytes: 64 * GIB,
            rules: Rules { hold: Duration::from_millis(200), ..Rules::default() },
        };
        let (status_tx, mut status) = watch::channel(GuardStatus::default());
        let (stop_tx, stop_rx) = watch::channel(false);
        let task = tokio::spawn(watch(settings, status_tx, stop_rx));

        let s = tokio::time::timeout(Duration::from_secs(10), status.wait_for(|s| s.backing_off)).await.unwrap();
        assert!(s.unwrap().reason.clone().unwrap().contains("5000 ms"));
        *answer.lock().unwrap() = r#"{"voteLatenessP95Ms": 10}"#.into();
        let s = tokio::time::timeout(Duration::from_secs(10), status.wait_for(|s| !s.backing_off)).await.unwrap();
        let s = s.unwrap().clone();
        assert_eq!(s.polling.as_deref(), Some(url.as_str()));
        assert_eq!(s.last_reading.unwrap().vote_lateness_p95_ms, Some(10));

        stop_tx.send(true).unwrap();
        tokio::time::timeout(Duration::from_secs(5), task).await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn a_silent_validator_is_no_pressure() {
        // Bound and closed: nothing listens there now.
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let settings = PressureSettings {
            url: format!("http://127.0.0.1:{port}/api/v1/pressure"),
            every: Duration::from_millis(20),
            total_memory_bytes: 64 * GIB,
            rules: Rules::default(),
        };
        let (status_tx, mut status) = watch::channel(GuardStatus::default());
        let (stop_tx, stop_rx) = watch::channel(false);
        let task = tokio::spawn(watch(settings, status_tx, stop_rx));
        tokio::time::timeout(Duration::from_secs(10), async {
            while status.borrow().last_error.is_none() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert!(!status.borrow_and_update().backing_off);
        drop(stop_tx);
        tokio::time::timeout(Duration::from_secs(5), task).await.unwrap().unwrap();
    }
}
