//! The automatic download, Update now's download and the way back's
//! (`docs/updates.md`, section 7.1): this computer's file of a release,
//! from beside the list, resumed after a drop or a restart, and kept only
//! when its size and SHA-256 are the list's.

use std::collections::VecDeque;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ai_releases::records::{Ready, WayBack, RECORD_FORMAT};
use http_body_util::BodyExt;

use super::store::{self, Partial};
use super::{install, now_unix, random_u64, Updates};

/// What a download is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose {
    /// The newer release, for the updater to install.
    Update,
    /// The running release's own file, for going back.
    WayBack,
}

/// A file to download, as the list names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub version: String,
    pub name: String,
    pub size: u64,
    pub sha256: String,
}

/// Where a download is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Dl {
    #[default]
    Idle,
    Downloading {
        version: String,
        done: u64,
        size: u64,
        rate: u64,
        eta_unix: Option<u64>,
    },
    Ready {
        version: String,
    },
    Failed {
        version: String,
        why: String,
    },
}

/// No byte for this long ends an attempt.
const STALL: Duration = Duration::from_secs(120);
/// One attempt lasts at most this long; the next goes on from there.
const ATTEMPT: Duration = Duration::from_secs(3600);
/// Attempts in a row that bring nothing before the download fails.
const EMPTY_ATTEMPTS: u32 = 3;

/// The SHA-256 of a file, in lowercase hex.
pub fn sha256_file(path: &Path) -> std::io::Result<String> {
    use sha2::Digest;
    let mut f = std::fs::File::open(path)?;
    let mut h = sha2::Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(ai_releases::hex(&h.finalize()))
}

fn dir_of(data: &Path, p: Purpose) -> PathBuf {
    match p {
        Purpose::Update => store::download_dir(data),
        Purpose::WayBack => store::way_back_dir(data),
    }
}

enum Attempt {
    /// Bytes came; the part is longer.
    Progress,
    /// Nothing came, and why.
    Nothing(String),
    /// The download was stopped.
    Stopped,
}

impl Updates {
    fn set_slot(&self, p: Purpose, d: Dl) {
        let mut st = self.lock();
        match p {
            Purpose::Update => st.dl = d,
            Purpose::WayBack => st.way_back = d,
        }
    }

    /// Starts downloading `t` unless it is under way or done. The way back
    /// waits while the update downloads.
    pub(crate) fn start_download(self: &Arc<Self>, t: Target, p: Purpose) {
        let gen = {
            let mut st = self.lock();
            let (mine, other) = match p {
                Purpose::Update => (&st.dl, &st.way_back),
                Purpose::WayBack => (&st.way_back, &st.dl),
            };
            match mine {
                Dl::Downloading { version, .. } if *version == t.version => return,
                // Automatic rounds skip a finished file. Update now
                // checks its contents again and can repair it.
                Dl::Ready { version }
                    if *version == t.version
                        && (p == Purpose::WayBack
                            || (st.now_asked.as_ref() != Some(&t) && self.ready_for(&t).is_some())) =>
                {
                    return
                }
                _ => {}
            }
            if p == Purpose::WayBack && matches!(other, Dl::Downloading { .. }) {
                return;
            }
            if p == Purpose::Update && matches!(other, Dl::Downloading { .. }) {
                st.stop_gen += 1;
            }
            let d = Dl::Downloading { version: t.version.clone(), done: 0, size: t.size, rate: 0, eta_unix: None };
            match p {
                Purpose::Update => st.dl = d,
                Purpose::WayBack => st.way_back = d,
            }
            st.stop_gen
        };
        let me = self.clone();
        tokio::spawn(async move {
            let outcome = me.download(&t, p, gen).await;
            me.after(&t, p, outcome);
        });
    }

    /// Whether `update/ready.json` and the downloaded file are `t`'s.
    pub(super) fn ready_for(&self, t: &Target) -> Option<Ready> {
        let r: Ready = store::read_json(&store::ready_path(&self.data))?;
        (r.format == RECORD_FORMAT
            && r.version == t.version
            && r.name == t.name
            && r.sha256 == t.sha256
            && r.size == t.size
            && std::fs::metadata(store::download_dir(&self.data).join(&t.name))
                .is_ok_and(|m| m.is_file() && m.len() == t.size))
        .then_some(r)
    }

    /// Only the download the person chose may start the updater now.
    fn mark_now(&self, t: &Target, now: u64) -> Result<bool, String> {
        let Some(mut r) = self.ready_for(t) else { return Ok(false) };
        r.now = true;
        r.now_at = now;
        store::write_json(&store::ready_path(&self.data), &r)
            .map_err(|e| format!("couldn't mark ready.json for Update now: {e}"))?;
        Ok(true)
    }

    /// Turning updates back on must not revive an earlier Update now.
    pub(super) fn cancel_now(&self) -> Result<(), String> {
        let path = store::ready_path(&self.data);
        match std::fs::symlink_metadata(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Ok(meta) if meta.is_file() => {}
            _ => return Err("Couldn't read ready.json to cancel Update now.".into()),
        }
        let mut r = store::read_json::<Ready>(&path)
            .filter(|r| r.format == RECORD_FORMAT)
            .ok_or("Couldn't read ready.json to cancel Update now.")?;
        if !r.now {
            return Ok(());
        }
        r.now = false;
        r.now_at = 0;
        store::write_json(&path, &r).map_err(|e| format!("couldn't cancel Update now: {e}"))
    }

    fn after(self: &Arc<Self>, t: &Target, p: Purpose, outcome: Result<bool, String>) {
        let now = now_unix();
        match outcome {
            Ok(true) => {
                self.set_slot(p, Dl::Ready { version: t.version.clone() });
                if p == Purpose::Update {
                    let mut st = self.lock();
                    if let Some(r) = st.auto.as_mut() {
                        r.failures = 0;
                        r.retry_at = 0;
                        r.failed = None;
                    }
                    let asked = st.now_asked.as_ref() == Some(t);
                    if asked {
                        if self.target_for(&st).as_ref().map(|(target, _)| target) != Some(t)
                            || st
                                .held
                                .as_ref()
                                .and_then(|h| ai_releases::records::list_time_error(h.feed.published_unix(), now))
                                .is_some()
                        {
                            st.now_asked = None;
                            return;
                        }
                        match self.mark_now(t, now) {
                            Ok(true) => st.now_asked = None,
                            Ok(false) => return,
                            Err(e) => {
                                log::warn!("update: {e}");
                                return;
                            }
                        }
                    }
                    drop(st);
                    log::info!("update: {} is downloaded and matches the list; the updater installs it", t.version);
                    if asked {
                        if let Err(e) = install::kick_updater(&self.here, &self.data) {
                            log::info!("update: couldn't start the updater now ({e}); it runs within 15 minutes");
                        }
                    }
                } else {
                    log::info!("update: kept {}'s own package for going back", t.version);
                }
            }
            Ok(false) => self.set_slot(p, Dl::Idle),
            Err(why) => {
                log::info!("update: the download of {} failed: {why}", t.name);
                self.set_slot(p, Dl::Failed { version: t.version.clone(), why: why.clone() });
                if p == Purpose::Update {
                    let mut st = self.lock();
                    if st.now_asked.as_ref() == Some(t) {
                        st.now_asked = None;
                    }
                    if let Some(r) = st.auto.as_mut() {
                        r.failures += 1;
                        // An hour or two later.
                        r.retry_at = now + 3600 + random_u64() % 3601;
                        if why.contains("didn't match the list twice") {
                            r.failed = Some(why);
                        }
                        let rec = r.clone();
                        drop(st);
                        let _ = store::write_json(&store::auto_path(&self.data), &rec);
                    }
                }
            }
        }
    }

    /// Downloads `t`: `Ok(true)` once the checked file is in place,
    /// `Ok(false)` when stopped.
    async fn download(&self, t: &Target, p: Purpose, gen: u64) -> Result<bool, String> {
        let dir = dir_of(&self.data, p);
        std::fs::create_dir_all(&dir).map_err(|e| format!("couldn't make {}: {e}", dir.display()))?;
        let done_path = dir.join(&t.name);
        let part = dir.join(format!("{}.part", t.name));
        let partial_path = dir.join("partial.json");
        // Parts and files of any other release go.
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for e in entries.flatten() {
                let n = e.file_name().to_string_lossy().to_string();
                let mine = n == t.name || n == format!("{}.part", t.name) || n == "partial.json";
                if !mine && e.path().is_file() {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
        if done_path.is_file() && std::fs::metadata(&done_path).map(|m| m.len()).ok() == Some(t.size) {
            let path = done_path.clone();
            let sum = tokio::task::spawn_blocking(move || sha256_file(&path)).await.ok().and_then(Result::ok);
            if sum.as_deref() == Some(t.sha256.as_str()) {
                self.write_record(t, p)?;
                return Ok(true);
            }
            let _ = std::fs::remove_file(&done_path);
            if p == Purpose::Update {
                let _ = std::fs::remove_file(store::ready_path(&self.data));
            }
        }
        let want = Partial { version: t.version.clone(), name: t.name.clone(), size: t.size, sha256: t.sha256.clone() };
        if store::read_json::<Partial>(&partial_path).as_ref() != Some(&want) {
            let _ = std::fs::remove_file(&part);
        }
        store::write_json(&partial_path, &want)
            .map_err(|e| format!("couldn't write {}: {e}", partial_path.display()))?;
        let url = ai_releases::file_url(&self.cfg.url, &t.version, &t.name);
        let mut started_over = false;
        let mut empty = 0u32;
        let mut attempt = 0u32;
        loop {
            if self.lock().stop_gen != gen {
                return Ok(false);
            }
            let have = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
            if have > t.size {
                let _ = std::fs::remove_file(&part);
                continue;
            }
            if have == t.size {
                let path = part.clone();
                let sum = tokio::task::spawn_blocking(move || sha256_file(&path))
                    .await
                    .map_err(|e| e.to_string())?
                    .map_err(|e| format!("couldn't read {}: {e}", part.display()))?;
                if sum == t.sha256 {
                    std::fs::rename(&part, &done_path)
                        .map_err(|e| format!("couldn't move {} into place: {e}", t.name))?;
                    let _ = std::fs::remove_file(&partial_path);
                    self.write_record(t, p)?;
                    return Ok(true);
                }
                let _ = std::fs::remove_file(&part);
                if started_over {
                    let _ = std::fs::remove_file(&partial_path);
                    return Err(format!("{} didn't match the list twice", t.name));
                }
                log::info!("update: {} doesn't match the list; downloading it once more from the start", t.name);
                started_over = true;
                continue;
            }
            match self.attempt(&url, &part, have, t, p, gen, attempt > 0).await {
                Attempt::Progress => empty = 0,
                Attempt::Stopped => return Ok(false),
                Attempt::Nothing(why) => {
                    empty += 1;
                    if empty >= EMPTY_ATTEMPTS {
                        return Err(why);
                    }
                    tokio::time::sleep(Duration::from_secs(5 * u64::from(empty))).await;
                }
            }
            attempt += 1;
        }
    }

    fn write_record(&self, t: &Target, p: Purpose) -> Result<(), String> {
        match p {
            Purpose::Update => {
                // The file can finish a second check while Update now
                // marks it. Keep the mark on that exact file.
                let _guard = self.lock();
                if self.ready_for(t).is_some() {
                    return Ok(());
                }
                let r = Ready {
                    format: RECORD_FORMAT,
                    version: t.version.clone(),
                    name: t.name.clone(),
                    size: t.size,
                    sha256: t.sha256.clone(),
                    now: false,
                    now_at: 0,
                };
                store::write_json(&store::ready_path(&self.data), &r)
                    .map_err(|e| format!("couldn't write ready.json: {e}"))
            }
            Purpose::WayBack => {
                let w = WayBack {
                    format: RECORD_FORMAT,
                    version: t.version.clone(),
                    name: t.name.clone(),
                    size: t.size,
                    sha256: t.sha256.clone(),
                };
                store::write_json(&store::way_back_dir(&self.data).join("way-back.json"), &w)
                    .map_err(|e| format!("couldn't write way-back.json: {e}"))
            }
        }
    }

    /// One attempt: asks for the rest of the file from `have`, following up
    /// to 3 redirects to https addresses, and appends what comes.
    #[allow(clippy::too_many_arguments)]
    async fn attempt(
        &self,
        url: &str,
        part: &Path,
        have: u64,
        t: &Target,
        p: Purpose,
        gen: u64,
        fresh: bool,
    ) -> Attempt {
        let mut url = url.to_string();
        let mut answer = None;
        for _ in 0..4 {
            match self.client.get(&url, have, fresh).await {
                Ok(a) if (300..400).contains(&a.status) => match a.location.as_deref() {
                    Some(l) if l.starts_with("https://") => url = l.to_string(),
                    _ => {
                        return Attempt::Nothing(format!("{} answered HTTP {} with no https address", t.name, a.status))
                    }
                },
                Ok(a) => {
                    answer = Some(a);
                    break;
                }
                Err(e) => return Attempt::Nothing(e),
            }
        }
        let Some(mut a) = answer else { return Attempt::Nothing(format!("{}: too many redirects", t.name)) };
        let from = match a.status {
            206 if a.range_start == Some(have) => have,
            206 => return Attempt::Nothing(format!("{}: the server sent another part than asked", t.name)),
            200 => 0,
            s => return Attempt::Nothing(format!("{}: HTTP {s}", t.name)),
        };
        let file = std::fs::OpenOptions::new().create(true).write(true).truncate(false).open(part);
        let mut file = match file {
            Ok(f) => f,
            Err(e) => return Attempt::Nothing(format!("couldn't write {}: {e}", part.display())),
        };
        if file.set_len(from).and_then(|_| file.seek(SeekFrom::Start(from))).is_err() {
            return Attempt::Nothing(format!("couldn't write {}", part.display()));
        }
        let start = Instant::now();
        let mut done = from;
        let mut samples: VecDeque<(Instant, u64)> = VecDeque::new();
        let mut brought = false;
        loop {
            if self.lock().stop_gen != gen {
                let _ = file.flush();
                return Attempt::Stopped;
            }
            if start.elapsed() > ATTEMPT {
                break;
            }
            let frame = match tokio::time::timeout(STALL, a.body.frame()).await {
                Err(_) => {
                    let _ = file.flush();
                    return if brought {
                        Attempt::Progress
                    } else {
                        Attempt::Nothing(format!("{}: nothing came for 2 minutes", t.name))
                    };
                }
                Ok(None) => break,
                Ok(Some(Err(e))) => {
                    let _ = file.flush();
                    return if brought {
                        Attempt::Progress
                    } else {
                        Attempt::Nothing(format!("{} broke off: {e}", t.name))
                    };
                }
                Ok(Some(Ok(f))) => f,
            };
            let Ok(data) = frame.into_data() else { continue };
            let room = t.size.saturating_sub(done);
            let take = data.len().min(usize::try_from(room).unwrap_or(usize::MAX));
            if take > 0 {
                if let Err(e) = file.write_all(&data[..take]) {
                    return Attempt::Nothing(format!("couldn't write {}: {e}", part.display()));
                }
                done += take as u64;
                brought = true;
            }
            let now = Instant::now();
            samples.push_back((now, done));
            while samples.front().is_some_and(|(t0, _)| now.duration_since(*t0) > Duration::from_secs(60)) {
                samples.pop_front();
            }
            let (rate, eta) = match samples.front() {
                Some((t0, d0)) if now.duration_since(*t0) >= Duration::from_secs(1) => {
                    let secs = now.duration_since(*t0).as_secs_f64();
                    let rate = ((done - d0) as f64 / secs) as u64;
                    let eta = (start.elapsed() >= Duration::from_secs(30) && rate > 0)
                        .then(|| now_unix() + (t.size - done) / rate.max(1));
                    (rate, eta)
                }
                _ => (0, None),
            };
            self.set_slot(p, Dl::Downloading { version: t.version.clone(), done, size: t.size, rate, eta_unix: eta });
            if done >= t.size {
                break;
            }
        }
        let _ = file.flush();
        let _ = file.sync_all();
        if brought {
            Attempt::Progress
        } else {
            Attempt::Nothing(format!("{}: the answer ended with no bytes", t.name))
        }
    }

    /// Where the automatic download is.
    #[cfg(test)]
    pub(crate) fn dl_view(&self) -> Dl {
        self.lock().dl.clone()
    }
}

#[cfg(test)]
mod tests {
    /// A downloaded release's SHA-256, read in pieces of 1 MiB, against
    /// Python's hashlib.
    #[test]
    fn a_download_s_sha256_is_the_known_answer() {
        let dir = std::env::temp_dir().join(format!("ai-service-sha256-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("package");
        let bytes: Vec<u8> = (0..3 * 1024 * 1024 + 7).map(|i: u32| (i % 251) as u8).collect();
        std::fs::write(&file, bytes).unwrap();
        assert_eq!(
            super::sha256_file(&file).unwrap(),
            "f578a61853ca2f4272dba551bd868420e22302fbb6d6dfc0cc80da1d2c7b779f"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
