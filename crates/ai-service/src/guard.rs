//! The guard while the service runs: its status for the API and, when the
//! validator's pressure signal is polled, the back-off that pauses model
//! downloads and halves the CPU engines' threads.

use std::sync::Arc;
use std::time::Duration;

use ai_guard::pressure::{self, PressureSettings, Rules};
use ai_guard::GuardStatus;
use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::offer_config::Guard;

/// What an engine's launch needs to halve its threads.
#[derive(Clone)]
pub struct Halving {
    /// True while the service backs off.
    pub backing_off: watch::Receiver<bool>,
    pub physical_cores: u32,
    pub logical_cores: u32,
}

pub struct GuardRuntime {
    halving: Option<Halving>,
    stop: watch::Sender<bool>,
    tasks: Vec<JoinHandle<()>>,
}

impl GuardRuntime {
    /// Publishes the guard's status on `offers` and starts the pressure
    /// poll if the config names one. None when the guard is off.
    pub async fn start(cfg: &Guard, offers: &Arc<ai_api::Offers>) -> Option<GuardRuntime> {
        if !cfg.low_priority && cfg.pressure_url.is_none() {
            return None;
        }
        let (stop, stop_rx) = watch::channel(false);
        let (status_tx, status) =
            watch::channel(GuardStatus { low_priority: cfg.low_priority, ..GuardStatus::default() });
        offers.set_guard(status.clone());
        let Some(url) = cfg.pressure_url.clone() else {
            return Some(GuardRuntime { halving: None, stop, tasks: Vec::new() });
        };
        // The machine's memory decides the TDH rule, and its cores what
        // "half the threads" means for an engine that chose its own count.
        let (memory, physical, logical) = tokio::task::spawn_blocking(|| {
            let p = ai_probe::probe();
            (p.memory_bytes, p.cpu.physical_cores, p.cpu.logical_cores)
        })
        .await
        .unwrap_or((0, 0, 0));
        let logical = if logical > 0 {
            logical
        } else {
            std::thread::available_parallelism().map(|n| n.get() as u32).unwrap_or(1)
        };
        let physical = if physical > 0 { physical } else { logical };
        let settings = PressureSettings {
            url: url.clone(),
            every: Duration::from_secs(cfg.poll_seconds),
            total_memory_bytes: memory,
            rules: Rules::default(),
        };
        log::info!("polling the validator's pressure at {url} every {} s", cfg.poll_seconds);
        let poll = tokio::spawn(pressure::watch(settings, status_tx, stop_rx));
        let (backing_tx, backing_off) = watch::channel(false);
        let forward = tokio::spawn(forward_back_off(status, backing_tx));
        let halving = Halving { backing_off, physical_cores: physical, logical_cores: logical };
        Some(GuardRuntime { halving: Some(halving), stop, tasks: vec![poll, forward] })
    }

    /// The back-off as one flag, when the pressure signal is polled.
    pub fn backing_off(&self) -> Option<watch::Receiver<bool>> {
        self.halving.as_ref().map(|h| h.backing_off.clone())
    }

    pub fn halving(&self) -> Option<Halving> {
        self.halving.clone()
    }

    pub async fn stop(self) {
        let _ = self.stop.send(true);
        for t in self.tasks {
            if tokio::time::timeout(Duration::from_secs(10), t).await.is_err() {
                log::warn!("the pressure poll did not stop in time");
            }
        }
    }
}

/// Turns each status change into the one flag the downloads and engines
/// follow, sending only real changes so engines restart once per change.
async fn forward_back_off(mut status: watch::Receiver<GuardStatus>, flag: watch::Sender<bool>) {
    loop {
        let now = status.borrow_and_update().backing_off;
        flag.send_if_modified(|v| std::mem::replace(v, now) != now);
        if status.changed().await.is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn without_settings_the_guard_is_off() {
        let offers = ai_api::Offers::new();
        assert!(GuardRuntime::start(&Guard::default(), &offers).await.is_none());
        assert!(offers.guard().is_none());
        let low = Guard { low_priority: true, ..Guard::default() };
        let g = GuardRuntime::start(&low, &offers).await.unwrap();
        assert!(g.backing_off().is_none(), "nothing is polled");
        assert!(offers.guard().unwrap().low_priority);
        g.stop().await;
    }

    #[tokio::test]
    async fn only_changes_of_the_back_off_are_forwarded() {
        let (status_tx, status) = watch::channel(GuardStatus::default());
        let (flag_tx, mut flag) = watch::channel(false);
        let task = tokio::spawn(forward_back_off(status, flag_tx));
        status_tx.send_modify(|s| s.last_error = Some("no answer".into()));
        tokio::task::yield_now().await;
        assert!(!flag.has_changed().unwrap(), "an error alone is no back-off");
        status_tx.send_modify(|s| s.backing_off = true);
        tokio::time::timeout(Duration::from_secs(5), flag.changed()).await.unwrap().unwrap();
        assert!(*flag.borrow_and_update());
        drop(status_tx);
        task.await.unwrap();
    }
}
