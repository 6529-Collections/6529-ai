//! The updater's rules, with a stand-in system: each refusal, the gap, the
//! watch, the probation, going back, and what was installed by hand. Its
//! test keys and co-signed lists serve `update check --feed`'s tests too.

use std::cell::{Cell, RefCell};

use ai_releases::feed::{Release, ReleaseFile};
use ai_releases::records::{GapKind, ModelState};
use ai_releases::SigFile;

use super::*;

pub(crate) const SECRET: [u8; 32] = [0x65; 32];

/// The seed of the test post-quantum key: ML-DSA-87 from `[0x65; 32]`, the
/// key test-feed builds trust beside 6529's (docs/updates.md, section 3.5).
const PQ_SEED: [u8; 32] = [0x65; 32];

/// The ML-DSA-87 key from `seed`, and its id.
fn pq_pair(seed: &[u8; 32]) -> (aws_lc_rs::signature::PqdsaKeyPair, String) {
    use aws_lc_rs::signature::KeyPair as _;
    let pair = aws_lc_rs::signature::PqdsaKeyPair::from_seed(&aws_lc_rs::signature::ML_DSA_87_SIGNING, seed).unwrap();
    let id = format!("0x{}", ai_releases::hex(&ai_keys::keccak256(pair.public_key().as_ref())[..20]));
    (pair, id)
}

/// What the tests' lists are checked with: the test ECDSA key and the test
/// post-quantum key.
pub(crate) fn test_trust() -> ai_releases::Trust<'static> {
    use aws_lc_rs::signature::KeyPair as _;
    static ECDSA: std::sync::OnceLock<[[u8; 65]; 1]> = std::sync::OnceLock::new();
    static PQ_KEY: std::sync::OnceLock<(Vec<u8>, String)> = std::sync::OnceLock::new();
    static PQ: std::sync::OnceLock<[ai_releases::PqKey<'static>; 1]> = std::sync::OnceLock::new();
    let (public, id) = PQ_KEY.get_or_init(|| {
        let (pair, id) = pq_pair(&PQ_SEED);
        let public: &[u8] = pair.public_key().as_ref();
        (public.to_vec(), id)
    });
    ai_releases::Trust {
        ecdsa: ECDSA.get_or_init(|| [ai_keys::ecdsa::public_key_of_secret(&SECRET).unwrap()]),
        pq: PQ.get_or_init(move || {
            [ai_releases::PqKey {
                algorithm: ai_releases::pq::ML_DSA_87,
                id: id.as_str(),
                public_key: public.as_slice(),
            }]
        }),
    }
}

/// `body` with the member holding `entries` put last, as release.py writes
/// it.
pub(crate) fn with_member(body: &[u8], entries: &str) -> Vec<u8> {
    let end = body.strip_suffix(b"\n").unwrap_or(body);
    let mut out = end[..end.len() - 1].to_vec();
    out.extend_from_slice(b",\"pq_signatures\":[");
    out.extend_from_slice(entries.as_bytes());
    out.extend_from_slice(b"]}");
    out.extend_from_slice(&body[end.len()..]);
    out
}

/// The entry of the ML-DSA-87 signature of `body` by the key from `seed`.
pub(crate) fn entry_by(seed: &[u8; 32], body: &[u8]) -> String {
    use base64::Engine as _;
    let (pair, id) = pq_pair(seed);
    let mut sig = [0u8; ai_releases::pq::ML_DSA_87_SIGNATURE_BYTES];
    pair.sign(&ai_releases::pq::signed_message(body), &mut sig).unwrap();
    let sig = base64::engine::general_purpose::STANDARD.encode(sig);
    format!("{{\"algorithm\":\"ml-dsa-87\",\"key\":\"{id}\",\"signature\":\"{sig}\"}}")
}

/// `body`, a list as `canonical()` writes it, co-signed with the test key.
pub(crate) fn cosign(body: &[u8]) -> Vec<u8> {
    with_member(body, &entry_by(&PQ_SEED, body))
}

const T0: u64 = 1_795_000_000 - 1_795_000_000 % 86_400 + 12 * 3600;

struct Fake {
    dir: PathBuf,
    previous: &'static str,
    data: PathBuf,
    installed: RefCell<Installed>,
    check_fails: RefCell<Option<String>>,
    stopped: Cell<bool>,
    outcome: RefCell<RunEnd>,
    back_outcome: RefCell<RunEnd>,
    on_copy: Cell<Option<fn(&Fake)>>,
    on_stage: Cell<Option<fn(&Fake)>>,
    on_install: Cell<Option<fn(&Fake)>>,
    on_drain: Cell<Option<fn(&Fake)>>,
    miss_restored_version: Cell<bool>,
    boot: Cell<&'static str>,
    channel: Cell<Option<&'static str>>,
    /// Versions that answer when they run.
    healthy: RefCell<Vec<String>>,
    gap: Cell<GapKind>,
    legacy: Cell<bool>,
    unreadable: Cell<bool>,
    gap_why: Cell<Option<&'static str>>,
    models: RefCell<Vec<ModelState>>,
    now: Cell<u64>,
    mono: Cell<u64>,
    lines: RefCell<Vec<String>>,
    installs: Cell<u32>,
    config: RefCell<String>,
    file_n: Cell<u32>,
    /// status.json as the release asked last read it.
    status_seen: RefCell<Option<UpdaterStatus>>,
    /// A `.deb` install of this flavor; the Windows installer when unset.
    deb: Cell<Option<DebPackage>>,
    /// The relations of the package's Depends that the system lacks, and
    /// a check that can't run.
    lacks: RefCell<Vec<String>>,
    deps_fail: RefCell<Option<String>>,
    /// Calls of `unmet`, with what they asked.
    unmet_asked: RefCell<Vec<String>>,
}

impl Fake {
    fn new(name: &str) -> Fake {
        let base = std::env::temp_dir().join(format!("ai-updater-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let data = base.join("data");
        std::fs::create_dir_all(data.join("update").join("download")).unwrap();
        Fake {
            dir: base.join("updater"),
            previous: "0.1.0-rc.3",
            data,
            installed: RefCell::new(Installed { version: "0.1.0-rc.3".into(), file_id: "f0".into() }),
            check_fails: RefCell::new(None),
            stopped: Cell::new(false),
            outcome: RefCell::new(RunEnd::Done),
            back_outcome: RefCell::new(RunEnd::Done),
            on_copy: Cell::new(None),
            on_stage: Cell::new(None),
            on_install: Cell::new(None),
            on_drain: Cell::new(None),
            miss_restored_version: Cell::new(false),
            boot: Cell::new("boot"),
            channel: Cell::new(None),
            healthy: RefCell::new(vec!["0.1.0-rc.3".into(), "0.1.0-rc.3.1".into()]),
            gap: Cell::new(GapKind::Safe),
            legacy: Cell::new(false),
            unreadable: Cell::new(false),
            gap_why: Cell::new(None),
            models: RefCell::new(vec![]),
            now: Cell::new(T0),
            mono: Cell::new(0),
            lines: RefCell::new(vec![]),
            installs: Cell::new(0),
            config: RefCell::new("before".into()),
            file_n: Cell::new(1),
            status_seen: RefCell::new(None),
            deb: Cell::new(None),
            lacks: RefCell::new(vec![]),
            deps_fail: RefCell::new(None),
            unmet_asked: RefCell::new(vec![]),
        }
    }

    fn enforcing(name: &str) -> Fake {
        let mut f = Fake::new(name);
        f.previous = "0.1.0-rc.12";
        f.set_installed(f.previous);
        *f.healthy.borrow_mut() = vec![f.previous.into(), "0.1.0-rc.12.1".into()];
        f
    }

    fn set_installed(&self, v: &str) {
        let n = self.file_n.get() + 1;
        self.file_n.set(n);
        *self.installed.borrow_mut() = Installed { version: v.into(), file_id: format!("f{n}") };
    }

    /// `json` as the service's list, signed with `secret`.
    fn list(&self, json: &[u8], secret: &[u8; 32]) {
        let sig = ai_keys::ecdsa::sign_prehash(secret, &ai_releases::digest(json)).unwrap();
        let sig = SigFile::new(&ai_keys::ecdsa::address_of_secret(secret).unwrap().to_string(), &sig).to_bytes();
        std::fs::write(self.data.join("update/releases.envelope"), ai_releases::envelope::encode(json, &sig)).unwrap();
    }

    /// The service's list, co-signed with the test post-quantum key and
    /// signed with `secret`, and its download.
    fn offer(&self, seq: u64, version: &str, body: &[u8], secret: &[u8; 32]) -> Feed {
        let f = feed_from(self.previous, seq, version, body, &self.now.get());
        self.list(&cosign(&f.canonical()), secret);
        let name = format!("6529-ai-{version}-windows-x64-setup.exe");
        std::fs::write(self.data.join("update/download").join(&name), body).unwrap();
        let ready = Ready {
            format: 1,
            version: version.into(),
            name,
            size: body.len() as u64,
            sha256: ai_releases::sha256_hex(body),
            now: false,
            now_at: 0,
        };
        std::fs::write(self.data.join("update/ready.json"), serde_json::to_vec(&ready).unwrap()).unwrap();
        // The way back, as the service downloads it.
        std::fs::create_dir_all(self.data.join("update/way-back")).unwrap();
        let name = format!("6529-ai-{}-windows-x64-setup.exe", self.previous);
        std::fs::write(self.data.join("update/way-back").join(name), b"rc3").unwrap();
        f
    }

    /// A list whose releases each carry the four `.deb` flavors' files,
    /// co-signed and signed with the test keys, and the service's download
    /// of `ready`'s file of `version`, as if the service had picked that one.
    fn offer_debs(&self, seq: u64, version: &str, ready: DebPackage) -> Feed {
        let body = |p: DebPackage, v: &str| format!("{} {} {v}", p.package(), p.arch()).into_bytes();
        let rel = |v: &str| Release {
            version: v.into(),
            channel: "test".into(),
            severity: None,
            reason: None,
            date: "2026-11-22".into(),
            commit: "a".repeat(40),
            software_id: format!("0x{}", ai_releases::sha256_hex(v.as_bytes())),
            notes: "Notes.".into(),
            notes_url: None,
            files: DebPackage::ALL
                .iter()
                .map(|&p| {
                    let b = body(p, v);
                    ReleaseFile {
                        name: records::file_name(Install::Deb, Some(p), v).unwrap(),
                        size: b.len() as u64,
                        sha256: ai_releases::sha256_hex(&b),
                    }
                })
                .collect(),
        };
        let f = Feed {
            format: 1,
            sequence: seq,
            published: ai_releases::time::format_utc(self.now.get() - 3600),
            download_page: None,
            min_supported: None,
            deadline: None,
            deadline_reason: None,
            unsafe_versions: vec![],
            releases: vec![rel(version), rel(self.previous)],
        };
        self.list(&cosign(&f.canonical()), &SECRET);
        let name = records::file_name(Install::Deb, Some(ready), version).unwrap();
        let b = body(ready, version);
        std::fs::write(self.data.join("update/download").join(&name), &b).unwrap();
        let r = Ready {
            format: 1,
            version: version.into(),
            name,
            size: b.len() as u64,
            sha256: ai_releases::sha256_hex(&b),
            now: false,
            now_at: 0,
        };
        std::fs::write(self.data.join("update/ready.json"), serde_json::to_vec(&r).unwrap()).unwrap();
        let previous = records::file_name(Install::Deb, Some(ready), self.previous).unwrap();
        let old = self.data.join("update/way-back");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join(previous), body(ready, self.previous)).unwrap();
        f
    }

    fn update_now(&self) {
        let p = self.data.join("update/ready.json");
        let mut r: Ready = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
        r.now = true;
        r.now_at = self.now.get();
        std::fs::write(&p, serde_json::to_vec(&r).unwrap()).unwrap();
    }

    fn result(&self) -> Option<UpdaterResult> {
        serde_json::from_slice(&std::fs::read(self.dir.join("shown/result.json")).ok()?).ok()
    }

    fn state(&self) -> State {
        serde_json::from_slice(&std::fs::read(self.dir.join("state.json")).unwrap()).unwrap()
    }
}

pub(crate) fn feed(seq: u64, newest: &str, body: &[u8], now: &u64) -> Feed {
    feed_from("0.1.0-rc.3", seq, newest, body, now)
}

fn feed_from(previous: &str, seq: u64, newest: &str, body: &[u8], now: &u64) -> Feed {
    let rel = |v: &str, files: Vec<ReleaseFile>| Release {
        version: v.into(),
        channel: "test".into(),
        severity: None,
        reason: None,
        date: "2026-11-17".into(),
        commit: "a".repeat(40),
        software_id: format!("0x{}", ai_releases::sha256_hex(v.as_bytes())),
        notes: "Notes.".into(),
        notes_url: None,
        files,
    };
    let file = |v: &str, b: &[u8]| ReleaseFile {
        name: format!("6529-ai-{v}-windows-x64-setup.exe"),
        size: b.len() as u64,
        sha256: ai_releases::sha256_hex(b),
    };
    let mut releases = vec![];
    if newest != previous {
        releases.push(rel(newest, vec![file(newest, body)]));
    }
    releases.push(rel(previous, vec![file(previous, b"rc3")]));
    Feed {
        format: 1,
        sequence: seq,
        published: ai_releases::time::format_utc(*now - 3600),
        download_page: None,
        min_supported: None,
        deadline: None,
        deadline_reason: None,
        unsafe_versions: vec![],
        releases,
    }
}

impl Sys for Fake {
    fn keys(&self) -> ai_releases::Trust<'static> {
        test_trust()
    }
    fn install(&self) -> (Install, Option<DebPackage>) {
        match self.deb.get() {
            Some(p) => (Install::Deb, Some(p)),
            None => (Install::Windows, None),
        }
    }
    fn dir(&self) -> &Path {
        &self.dir
    }
    fn config_update(&self) -> Result<super::UpdateConfig, String> {
        Ok(UpdateConfig { channel: self.channel.get().map(String::from), ..UpdateConfig::default() })
    }
    fn data(&self) -> &Path {
        &self.data
    }
    fn installed(&self) -> Result<Installed, String> {
        if self.installs.get() > 0
            && self.installed.borrow().version == self.previous
            && self.miss_restored_version.replace(false)
        {
            return Err("the restored program isn't readable yet".into());
        }
        Ok(self.installed.borrow().clone())
    }
    fn copy_data(&self, rel: &Path, to: &Path, max: u64) -> Result<u64, String> {
        let n = fsx::copy(&self.data, rel, to, max)?;
        if let Some(change) = self.on_copy.take() {
            change(self);
        }
        Ok(n)
    }
    fn system_check(&self, _file: &Path, _version: &str) -> Result<(), String> {
        match self.check_fails.borrow().clone() {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }
    fn depends(&self, _file: &Path) -> Result<String, String> {
        Ok(match self.deb.get() {
            Some(_) => "libc6 (>= 2.34), debconf (>= 0.5) | debconf-2.0, passwd, acl".into(),
            None => String::new(),
        })
    }
    fn unmet(&self, depends: &str) -> Result<Vec<String>, String> {
        self.unmet_asked.borrow_mut().push(depends.to_string());
        if let Some(e) = self.deps_fail.borrow().clone() {
            return Err(e);
        }
        let lacks = self.lacks.borrow();
        Ok(depends.split(',').map(str::trim).filter(|g| lacks.iter().any(|l| l == g)).map(str::to_string).collect())
    }
    fn stage_package(&self, _file: &Path) -> Result<Option<StagedApp>, String> {
        let Some(change) = self.on_stage.take() else { return Ok(None) };
        let app = self.dir.join("copying/6529 AI.app");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::write(app.join("version"), "candidate").unwrap();
        change(self);
        Ok(Some(StagedApp(app)))
    }
    fn stopped(&self) -> bool {
        self.stopped.get()
    }
    fn crashed(&self) -> bool {
        !self.healthy.borrow().contains(&self.installed.borrow().version)
    }
    fn install_package(&self, _file: &Path, version: &str, _keep_stopped: bool) -> RunEnd {
        self.installs.set(self.installs.get() + 1);
        let o = self.outcome.borrow().clone();
        if matches!(o, RunEnd::Done | RunEnd::RegistrationFailed) {
            self.set_installed(version);
            *self.config.borrow_mut() = "after".into();
        }
        if let Some(change) = self.on_install.take() {
            change(self);
        }
        o
    }
    fn go_back(&self, kept: Option<&Path>, version: &str, _keep_stopped: bool) -> RunEnd {
        assert!(draining(self), "admission stays closed during recovery");
        let expected = self
            .deb
            .get()
            .map_or_else(|| "rc3".to_owned(), |pkg| format!("{} {} {version}", pkg.package(), pkg.arch()));
        assert!(
            kept.is_some_and(|k| std::fs::read(k).unwrap() == expected.as_bytes()),
            "the way back is the checked package"
        );
        let o = self.back_outcome.borrow().clone();
        if matches!(o, RunEnd::Done | RunEnd::RegistrationFailed) {
            self.set_installed(version);
        }
        o
    }
    fn ask(&self) -> Option<Gap> {
        if draining(self) {
            if let Some(change) = self.on_drain.take() {
                change(self);
            }
        }
        let v = self.installed.borrow().version.clone();
        *self.status_seen.borrow_mut() =
            std::fs::read(self.dir.join("shown/status.json")).ok().and_then(|b| serde_json::from_slice(&b).ok());
        if self.stopped.get() || self.unreadable.get() || !self.healthy.borrow().contains(&v) {
            return None;
        }
        Some(Gap {
            version: v,
            pid: 7,
            draining: !self.legacy.get() && draining(self),
            gap: self.gap.get(),
            why: self.gap_why.get().map(String::from),
            models: self.models.borrow().clone(),
            now_unix: self.now.get(),
            started_unix: 0,
        })
    }
    fn keep_config(&self, to: &Path) -> Result<bool, String> {
        std::fs::write(to, self.config.borrow().as_bytes()).map_err(|e| e.to_string())?;
        Ok(true)
    }
    fn deb_config(&self) -> Option<Vec<u8>> {
        Some(self.config.borrow().as_bytes().to_vec())
    }
    fn restore_config(&self, from: &Path) -> Result<(), String> {
        assert!(self.deb.get().is_none(), "the Debian updater must not replace the settings file");
        *self.config.borrow_mut() = std::fs::read_to_string(from).map_err(|e| e.to_string())?;
        Ok(())
    }
    fn now(&self) -> u64 {
        self.now.get()
    }
    fn mono(&self) -> u64 {
        self.mono.get()
    }
    fn sleep(&self, secs: u64) {
        self.mono.set(self.mono.get() + secs);
        self.now.set(self.now.get() + secs);
    }
    fn boot_id(&self) -> String {
        self.boot.get().into()
    }
    fn log(&self, line: &str) {
        self.lines.borrow_mut().push(line.to_string());
    }
}

#[test]
fn admission_closes_before_the_installer_and_reopens_when_it_returns() {
    let f = Fake::enforcing("activation-lock");
    f.offer(10, "0.1.0-rc.12.1", b"rc31", &SECRET);
    f.on_install.set(Some(|f| assert!(draining(f), "the installer can race a new request")));
    assert!(matches!(run(&f).unwrap(), Ran::Result(Outcome::Updated, _)));
    assert!(!draining(&f));
}

fn draining(f: &Fake) -> bool {
    std::fs::File::open(shown(f).join("admission.lock"))
        .is_ok_and(|file| matches!(file.try_lock_shared(), Err(std::fs::TryLockError::WouldBlock)))
}

#[test]
fn admission_requires_a_response_from_a_live_service_even_after_an_hour() {
    let f = Fake::enforcing("drain-no-reply");
    f.offer(10, "0.1.0-rc.12.1", b"rc31", &SECRET);
    f.unreadable.set(true);
    for _ in 0..5 {
        assert!(matches!(run(&f).unwrap(), Ran::Waiting(_)));
        assert!(!draining(&f));
        f.sleep(900);
    }
    assert_eq!(f.installs.get(), 0);
    f.unreadable.set(false);
    assert!(matches!(run(&f).unwrap(), Ran::Result(Outcome::Updated, _)));
}

#[test]
fn admission_with_an_older_service_requires_a_stop_or_an_explicit_request() {
    for stopped in [true, false] {
        let f = Fake::enforcing(if stopped { "older-stop" } else { "older-request" });
        f.offer(10, "0.1.0-rc.12.1", b"rc31", &SECRET);
        f.legacy.set(true);
        assert!(matches!(run(&f).unwrap(), Ran::Waiting(s) if s.contains("pause new requests")));
        assert_eq!(f.installs.get(), 0);
        assert!(!draining(&f));
        if stopped {
            f.stopped.set(true);
        } else {
            f.update_now();
        }
        assert!(matches!(run(&f).unwrap(), Ran::Result(Outcome::Updated, _)));
        assert_eq!(f.state().stopped, stopped);
        assert!(!draining(&f));
    }
}

#[test]
fn admission_reopens_when_a_probe_or_installer_cancels() {
    let f = Fake::enforcing("drain-cancel");
    f.offer(10, "0.1.0-rc.12.1", b"rc31", &SECRET);
    f.on_drain.set(Some(|f| f.gap.set(GapKind::Busy)));
    assert!(matches!(run(&f).unwrap(), Ran::Waiting(_)));
    assert!(!draining(&f));
    f.gap.set(GapKind::Safe);
    f.on_drain.set(Some(|f| f.sleep(11 * 3600)));
    assert!(matches!(run(&f).unwrap(), Ran::Waiting(w) if w.contains("after 01:30 UTC")));
    assert_eq!(f.installs.get(), 0);
    assert!(!draining(&f));
    f.sleep(3 * 3600);
    *f.outcome.borrow_mut() = RunEnd::Later("another installer is busy".into());
    assert!(matches!(run(&f).unwrap(), Ran::Waiting(_)));
    assert_eq!(f.installs.get(), 1);
    assert!(!draining(&f));
}

#[test]
fn admission_rechecks_the_users_choice_after_the_service_replies() {
    let f = Fake::enforcing("drain-settings");
    f.offer(10, "0.1.0-rc.12.1", b"rc31", &SECRET);
    f.on_drain.set(Some(|f| std::fs::write(f.data.join("update.json"), br#"{"auto":false}"#).unwrap()));
    assert!(matches!(run(&f).unwrap(), Ran::Nothing));
    assert!(!draining(&f));
    std::fs::remove_file(f.data.join("update.json")).unwrap();
    f.on_drain.set(Some(Fake::update_now));
    assert!(matches!(run(&f).unwrap(), Ran::Waiting(w) if w.contains("changed")));
    assert!(!draining(&f));
    f.on_drain.set(Some(|f| f.sleep(3600)));
    assert!(matches!(run(&f).unwrap(), Ran::Waiting(w) if w.contains("expired")));
    assert_eq!(f.installs.get(), 0);
    assert!(!draining(&f));
}

#[test]
fn admission_rechecks_a_stopped_service_that_starts_during_the_probe() {
    let f = Fake::enforcing("drain-stopped");
    f.offer(10, "0.1.0-rc.12.1", b"rc31", &SECRET);
    f.stopped.set(true);
    f.on_drain.set(Some(|f| {
        f.stopped.set(false);
        f.unreadable.set(true);
    }));
    assert!(matches!(run(&f).unwrap(), Ran::Waiting(_)));
    assert_eq!(f.installs.get(), 0);
    assert!(!draining(&f));
    f.unreadable.set(false);
    assert!(matches!(run(&f).unwrap(), Ran::Result(Outcome::Updated, _)));
    assert!(!f.state().stopped);
}

#[test]
fn admission_lock_contention_never_unlocks_a_peer() {
    let f = Fake::enforcing("drain-peer");
    f.offer(10, "0.1.0-rc.12.1", b"rc31", &SECRET);
    std::fs::create_dir_all(shown(&f)).unwrap();
    let peer = close_admission(&f).unwrap();
    assert!(run(&f).unwrap_err().contains("holds the admission lock"));
    assert!(draining(&f));
    assert_eq!(f.installs.get(), 0);
    drop(peer);
    assert!(!draining(&f));
    assert!(matches!(run(&f).unwrap(), Ran::Result(Outcome::Updated, _)));
}

#[cfg(unix)]
#[test]
fn admission_lock_is_released_while_a_duplicate_descriptor_survives() {
    let f = Fake::new("drain-inheritance");
    std::fs::create_dir_all(shown(&f)).unwrap();
    let guard = close_admission(&f).unwrap();
    let duplicate = guard.0.try_clone().unwrap();
    assert!(draining(&f));
    drop(guard);
    assert!(!draining(&f));
    let next = close_admission(&f).unwrap();
    drop(duplicate);
    assert!(draining(&f));
    drop(next);
}

#[test]
fn a_good_release_installs_is_watched_and_kept() {
    let f = Fake::new("good");
    f.offer(10, "0.1.0-rc.3.1", b"rc31", &SECRET);
    let ran = run(&f).unwrap();
    assert_eq!(ran, Ran::Result(Outcome::Updated, "Updated to 0.1.0-rc.3.1.".into()));
    assert_eq!(f.installed.borrow().version, "0.1.0-rc.3.1");
    let st = f.state();
    assert_eq!((st.phase, st.from.as_str(), st.to.as_str()), (Phase::Probation, "0.1.0-rc.3", "0.1.0-rc.3.1"));
    let r = f.result().unwrap();
    assert_eq!((r.outcome, r.from.as_str(), r.list_sequence), (Outcome::Updated, "0.1.0-rc.3", 10));
    // The status names the release in place as the run ended.
    let status: UpdaterStatus =
        serde_json::from_slice(&std::fs::read(f.dir.join("shown/status.json")).unwrap()).unwrap();
    assert_eq!(status.installed.as_deref(), Some("0.1.0-rc.3.1"));
    // The way back was kept, checked.
    assert!(f.dir.join("kept/way-back/6529-ai-0.1.0-rc.3-windows-x64-setup.exe").is_file());
    // The next run is on probation, and nothing installs again.
    f.sleep(900);
    assert_eq!(run(&f).unwrap(), Ran::Probation);
    assert_eq!(f.installs.get(), 1);
    // A day on, the probation ends.
    f.now.set(f.now.get() + 25 * 3600);
    assert_eq!(run(&f).unwrap(), Ran::Nothing);
    assert_eq!(f.state().phase, Phase::Idle);
    // Said once a list, not on every run.
    let said: Vec<String> = f.lines.borrow().iter().filter(|l| l.starts_with("release list 10: ")).cloned().collect();
    let id = pq_pair(&PQ_SEED).1;
    assert_eq!(said, [format!("release list 10: post-quantum co-signature verified (key {id})")]);
}

/// A list without a valid post-quantum co-signature installs nothing
/// (docs/updates.md, section 3.5): none, one that doesn't verify, one by a
/// key this release doesn't know, one that can't be read. The updater has
/// no list that verifies, and says why.
#[test]
fn a_list_without_a_valid_co_signature_installs_nothing() {
    fn refused(name: &str, list: impl Fn(&[u8]) -> Vec<u8>, why: &str) {
        let f = Fake::new(name);
        let body = f.offer(10, "0.1.0-rc.3.1", b"rc31", &SECRET).canonical();
        f.list(&list(&body), &SECRET);
        let ran = run(&f).unwrap();
        assert!(
            matches!(&ran, Ran::Waiting(w) if w.contains("no release list that verifies") && w.contains(why)),
            "{name}: {ran:?}"
        );
        assert_eq!(f.installs.get(), 0, "{name}");
        assert_eq!(f.installed.borrow().version, "0.1.0-rc.3", "{name}");
    }
    refused("pq-none", |b: &[u8]| b.to_vec(), "it carries no post-quantum co-signature, which this release requires");
    refused(
        "pq-fails",
        |b: &[u8]| String::from_utf8(cosign(b)).unwrap().replacen("\"sequence\":10", "\"sequence\":11", 1).into_bytes(),
        "does not verify",
    );
    refused("pq-other", |b: &[u8]| with_member(b, &entry_by(&[0x77; 32], b)), "by a key this release does not know");
    refused("pq-unread", |b: &[u8]| with_member(b, ""), "cannot be read");
}

/// A later co-signed list follows the one held (docs/updates.md, section
/// 3.5): the updater takes it, keeps it, raises its floor and installs
/// what it offers. A newer list without a co-signature before it is
/// refused, and the list kept stands.
#[test]
fn a_later_co_signed_list_is_taken() {
    let f = Fake::new("pq-later");
    f.offer(10, "0.1.0-rc.3", b"", &SECRET);
    assert_eq!(run(&f).unwrap(), Ran::Nothing);
    assert_eq!(f.state().floor, 10);
    // A newer list with the ECDSA signature alone: refused.
    f.list(&feed(12, "0.1.0-rc.3.1", b"rc31", &f.now.get()).canonical(), &SECRET);
    assert_eq!(run(&f).unwrap(), Ran::Nothing);
    assert!(f
        .lines
        .borrow()
        .iter()
        .any(|l| l.starts_with("the service's release list doesn't verify")
            && l.contains("no post-quantum co-signature")));
    assert_eq!(f.state().floor, 10);
    assert_eq!(kept_list(&f).unwrap().feed.sequence, 10);
    assert_eq!(f.installs.get(), 0);
    // A later list, co-signed, at the next run: taken, kept, and its
    // release installs.
    f.sleep(900);
    f.offer(11, "0.1.0-rc.3.1", b"rc31", &SECRET);
    assert_eq!(run(&f).unwrap(), Ran::Result(Outcome::Updated, "Updated to 0.1.0-rc.3.1.".into()));
    assert_eq!(f.state().floor, 11);
    assert_eq!(kept_list(&f).unwrap().feed.sequence, 11);
}

#[test]
fn neither_copy_can_lower_the_floor() {
    let f = Fake::new("restored-list");
    f.offer(12, "0.1.0-rc.3", b"", &SECRET);
    assert_eq!(run(&f).unwrap(), Ran::Nothing);
    // A backup restored the older list but left state.json in place.
    f.offer(10, "0.1.0-rc.3.1", b"rc31", &SECRET);
    let service = f.data.join("update/releases.envelope");
    std::fs::copy(&service, kept(&f).join(LIST_FILE)).unwrap();
    assert!(matches!(run(&f).unwrap(), Ran::Waiting(_)));
    std::fs::remove_file(service).unwrap();
    assert!(matches!(run(&f).unwrap(), Ran::Waiting(_)));
    assert_eq!(f.installs.get(), 0);
    assert_eq!(f.state().floor, 12);
    f.offer(13, "0.1.0-rc.3.1", b"rc31", &SECRET);
    assert!(matches!(run(&f).unwrap(), Ran::Result(Outcome::Updated, _)));
    assert_eq!(kept_list(&f).unwrap().feed.sequence, 13);
}

#[test]
fn two_lists_at_one_sequence_cannot_change_the_offer() {
    let f = Fake::new("conflicting-list");
    f.offer(10, "0.1.0-rc.3", b"", &SECRET);
    assert_eq!(run(&f).unwrap(), Ran::Nothing);
    let original = kept_list(&f).unwrap();
    f.offer(10, "0.1.0-rc.3.1", b"rc31", &SECRET);
    assert!(matches!(run(&f).unwrap(), Ran::Waiting(w) if w.contains("same sequence")));
    assert_eq!(f.installs.get(), 0);
    assert_eq!(kept_list(&f).unwrap(), original);
}

#[test]
fn recovery_waits_for_both_signatures_at_or_above_the_floor() {
    let f = Fake::enforcing("recovery-list");
    let body = f.offer(10, "0.1.0-rc.12.1", b"rc31", &SECRET).canonical();
    assert!(matches!(run(&f).unwrap(), Ran::Result(Outcome::Updated, _)));
    f.healthy.borrow_mut().retain(|v| v != "0.1.0-rc.12.1");
    // The cached and incoming lists both have only an ECDSA signature.
    f.list(&body, &SECRET);
    let service = f.data.join("update/releases.envelope");
    std::fs::copy(&service, kept(&f).join(LIST_FILE)).unwrap();
    for _ in 0..2 {
        f.sleep(900);
        assert_eq!(run(&f).unwrap(), Ran::Probation);
    }
    assert_eq!(f.state().silent, 0);
    f.offer(11, "0.1.0-rc.12.1", b"rc31", &SECRET);
    f.sleep(900);
    assert_eq!(run(&f).unwrap(), Ran::Probation);
    // The updater can now use its own checked copy offline.
    std::fs::remove_file(service).unwrap();
    f.sleep(900);
    assert!(matches!(run(&f).unwrap(), Ran::Result(Outcome::RolledBack, _)));
    assert_eq!(f.state().floor, 11);
}

#[test]
fn a_future_list_never_sets_the_floor_or_restores_a_release() {
    let f = Fake::enforcing("future-list");
    let mut list = f.offer(50, "0.1.0-rc.12.1", b"rc31", &SECRET);
    list.published = ai_releases::time::format_utc(T0 + 301);
    f.list(&cosign(&list.canonical()), &SECRET);
    assert!(matches!(run(&f).unwrap(), Ran::Waiting(w) if w.contains(words::LIST_IN_FUTURE)));
    assert_eq!(f.state().floor, 0);
    assert_eq!(f.installs.get(), 0);
    let future = std::fs::read(f.data.join("update/releases.envelope")).unwrap();
    f.offer(10, "0.1.0-rc.12.1", b"rc31", &SECRET);
    assert!(matches!(run(&f).unwrap(), Ran::Result(Outcome::Updated, _)));
    f.healthy.borrow_mut().retain(|v| v != "0.1.0-rc.12.1");
    f.now.set(T0 - 3600);
    std::fs::write(kept(&f).join(LIST_FILE), &future).unwrap();
    std::fs::write(f.data.join("update/releases.envelope"), future).unwrap();
    for _ in 0..2 {
        assert_eq!(run(&f).unwrap(), Ran::Probation);
    }
    assert_eq!(f.installed.borrow().version, "0.1.0-rc.12.1");
    assert_eq!(f.state().floor, 10);
}

#[test]
fn a_saved_watch_of_two_legacy_releases_cannot_restore_the_first() {
    let f = Fake::new("legacy-resume");
    f.offer(10, "0.1.0-rc.11", b"rc11", &SECRET);
    f.set_installed("0.1.0-rc.11");
    let saved = State {
        format: RECORD_FORMAT,
        phase: Phase::Installing,
        from: f.previous.into(),
        to: "0.1.0-rc.11".into(),
        floor: 10,
        ..State::default()
    };
    std::fs::create_dir_all(kept(&f).join("way-back")).unwrap();
    let name = "6529-ai-0.1.0-rc.3-windows-x64-setup.exe";
    std::fs::copy(f.data.join("update/way-back").join(name), kept(&f).join("way-back").join(name)).unwrap();
    write_json(&f.dir.join(STATE_FILE), &saved).unwrap();
    assert!(matches!(run(&f).unwrap(), Ran::Result(Outcome::Failed, w) if w.contains("can't restore")));
    assert_eq!(f.installed.borrow().version, "0.1.0-rc.11");
    assert_eq!(f.state().floor, 10);
}

#[test]
fn the_first_enforcing_release_cannot_restore_a_legacy_updater() {
    let f = Fake::new("legacy-back");
    let list = f.offer(10, "0.1.0-rc.12", b"rc12", &SECRET);
    assert!(list.min_supported.is_none());
    assert!(matches!(run(&f).unwrap(), Ran::Result(Outcome::Failed, _)));
    assert_eq!(f.installed.borrow().version, "0.1.0-rc.12");
    assert_eq!(f.installs.get(), 1);
}

#[test]
fn a_different_installed_release_is_never_replaced_during_recovery() {
    let mut f = Fake::enforcing("changed-before-recovery");
    f.previous = "0.1.0-rc.12.1";
    f.set_installed(f.previous);
    f.healthy.borrow_mut().push("0.1.0-rc.12.2".into());
    let list = f.offer(10, "0.1.0-rc.12.2", b"rc32", &SECRET);
    assert!(matches!(run(&f).unwrap(), Ran::Result(Outcome::Updated, _)));
    let mut st = f.state();
    assert_eq!((st.from.as_str(), st.to.as_str()), ("0.1.0-rc.12.1", "0.1.0-rc.12.2"));
    assert!(ai_releases::may_go_back(&list, &st.from, &st.to));
    assert!(way_back_file(&f, &list, &st.from).is_some());
    let mut status: UpdaterStatus =
        serde_json::from_slice(&std::fs::read(f.dir.join("shown/status.json")).unwrap()).unwrap();

    // Someone installed another release after the updater read its state.
    f.set_installed("0.1.0-rc.12.3");
    let ran = go_back(&f, &mut st, &mut status, &list, BackWhy::Silent).unwrap();
    assert!(matches!(ran, Ran::Result(Outcome::Failed, w) if w.contains("can't restore")));
    assert_eq!(f.installed.borrow().version, "0.1.0-rc.12.3");
    assert_eq!(*f.config.borrow(), "after");
}

#[test]
fn recovery_refuses_a_release_below_the_signed_minimum() {
    let f = Fake::enforcing("unsupported-back");
    let mut list = f.offer(10, "0.1.0-rc.12.2", b"rc32", &SECRET);
    list.min_supported = Some("0.1.0-rc.12.2".into());
    f.list(&cosign(&list.canonical()), &SECRET);
    assert!(matches!(run(&f).unwrap(), Ran::Result(Outcome::Failed, _)));
    assert_eq!(f.installed.borrow().version, "0.1.0-rc.12.2");
    assert_eq!(f.installs.get(), 1);
}

#[test]
fn a_list_that_expires_during_the_watch_cannot_authorize_recovery() {
    let f = Fake::enforcing("watch-expiry");
    f.offer(10, "0.1.0-rc.12.2", b"rc32", &SECRET);
    // The list starts an hour old. It expires a minute into the watch.
    f.now.set(T0 + records::FRESH_SECS - 3600 - 60);
    assert_eq!(run(&f).unwrap(), Ran::Blocked(words::LIST_TOO_OLD.into()));
    assert_eq!(f.installed.borrow().version, "0.1.0-rc.12.2");
    assert_eq!(f.state().phase, Phase::Installing);
    f.offer(11, "0.1.0-rc.12.2", b"rc32", &SECRET);
    assert!(matches!(run(&f).unwrap(), Ran::Result(Outcome::RolledBack, _)));
    assert_eq!(f.installed.borrow().version, "0.1.0-rc.12");
}

/// Each pair of an installed `.deb` flavor and a downloaded one: an install
/// takes its own flavor's file from a list that carries all four, and no
/// other: not the CPU package for the CUDA one, nor another architecture's.
#[test]
fn a_deb_install_takes_its_own_flavor_alone() {
    for mine in DebPackage::ALL {
        for offered in DebPackage::ALL {
            let f = Fake::enforcing(&format!(
                "deb-{}-{}-{}-{}",
                mine.package(),
                mine.arch(),
                offered.package(),
                offered.arch()
            ));
            f.deb.set(Some(mine));
            f.offer_debs(10, "0.1.0-rc.12.1", offered);
            let ran = run(&f).unwrap();
            if offered == mine {
                assert_eq!(ran, Ran::Result(Outcome::Updated, "Updated to 0.1.0-rc.12.1.".into()), "{mine:?}");
                assert_eq!(f.installs.get(), 1, "{mine:?}");
                let kept = f
                    .dir
                    .join("kept/installed")
                    .join(records::file_name(Install::Deb, Some(mine), "0.1.0-rc.12.1").unwrap());
                assert!(kept.is_file(), "{mine:?} keeps its own package for the next way back");
            } else {
                assert!(
                    matches!(&ran, Ran::Waiting(w) if w.contains("isn't the file the list names")),
                    "{mine:?} took {offered:?}: {ran:?}"
                );
                assert_eq!(f.installs.get(), 0, "{mine:?} installed {offered:?}");
            }
            let _ = std::fs::remove_dir_all(f.dir.parent().unwrap());
        }
    }
}

#[test]
fn an_existing_way_back_survives_a_retry_after_rollback() {
    let f = Fake::enforcing("deb-retry");
    let pkg = DebPackage::ALL[0];
    f.deb.set(Some(pkg));
    f.offer_debs(10, "0.1.0-rc.12.1", pkg);
    let previous = "0.1.0-rc.12";
    let name = records::file_name(Install::Deb, Some(pkg), previous).unwrap();
    let bytes = format!("{} {} {previous}", pkg.package(), pkg.arch()).into_bytes();
    let downloaded = f.data.join("update/way-back").join(&name);
    assert_eq!(std::fs::read(&downloaded).unwrap(), bytes);
    assert!(matches!(run(&f).unwrap(), Ran::Result(Outcome::Updated, _)));
    let feed = kept_list(&f).unwrap().feed;
    let rollback = way_back_file(&f, &feed, previous).unwrap();
    std::fs::remove_file(downloaded).unwrap();
    keep_way_back(&f, &feed, previous).unwrap();
    assert_eq!(std::fs::read(rollback).unwrap(), bytes);
}

#[test]
fn the_restored_updater_can_keep_its_package_after_the_service_replaced_its_download() {
    for deb in DebPackage::ALL.into_iter().map(Some).chain([None]) {
        let f = Fake::enforcing(&format!("keep-restored-{deb:?}"));
        f.deb.set(deb);
        let next = "0.1.0-rc.12.1";
        if let Some(pkg) = deb {
            f.offer_debs(10, next, pkg);
        } else {
            f.offer(10, next, b"rc31", &SECRET);
        }
        let name = records::file_name(f.install().0, deb, f.previous).unwrap();
        let downloaded = f.data.join("update/way-back").join(&name);
        let bytes = std::fs::read(&downloaded).unwrap();
        assert!(matches!(run(&f).unwrap(), Ran::Result(Outcome::Updated, _)));
        std::fs::remove_file(downloaded).unwrap();
        f.healthy.borrow_mut().retain(|v| v != next);
        f.sleep(900);
        assert_eq!(run(&f).unwrap(), Ran::Probation);
        f.sleep(900);
        assert!(matches!(run(&f).unwrap(), Ran::Result(Outcome::RolledBack, _)));
        // RC12 clears this directory before looking for its own package.
        std::fs::remove_dir_all(kept(&f).join("way-back")).unwrap();
        assert_eq!(std::fs::read(kept(&f).join("installed").join(&name)).unwrap(), bytes);
        std::fs::remove_dir_all(f.dir.parent().unwrap()).unwrap();
    }
}

#[test]
fn failure_to_keep_a_second_name_does_not_block_recovery() {
    let f = Fake::enforcing("restore-link-failure");
    let pkg = DebPackage::ALL[0];
    f.deb.set(Some(pkg));
    let next = "0.1.0-rc.12.1";
    f.offer_debs(10, next, pkg);
    assert!(matches!(run(&f).unwrap(), Ran::Result(Outcome::Updated, _)));
    let name = records::file_name(Install::Deb, Some(pkg), f.previous).unwrap();
    let dir = kept(&f).join("installed");
    std::fs::create_dir(dir.join(&name)).unwrap();
    f.healthy.borrow_mut().retain(|v| v != next);
    f.sleep(900);
    assert_eq!(run(&f).unwrap(), Ran::Probation);
    f.sleep(900);
    assert!(matches!(run(&f).unwrap(), Ran::Result(Outcome::RolledBack, _)));
    assert!(way_back_file(&f, &kept_list(&f).unwrap().feed, f.previous).is_some());
    assert!(dir.join(records::file_name(Install::Deb, Some(pkg), next).unwrap()).is_file());
    assert!(!dir.join("restored.new").exists());
    assert!(f.lines.borrow().iter().any(|line| line.contains("couldn't keep the package")));
    std::fs::remove_dir_all(f.dir.parent().unwrap()).unwrap();
}

#[test]
fn a_deb_requires_a_checked_way_back_unless_the_list_forbids_it_and_intervention_is_urgent() {
    for (case, should_install) in [
        ("absent", false),
        ("bad", false),
        ("expired", false),
        ("urgent", false),
        ("skip", false),
        ("urgent-skip", true),
        ("unsafe", true),
        ("minimum", true),
    ] {
        let f = Fake::enforcing(&format!("deb-guard-{case}"));
        let pkg = DebPackage::ALL[0];
        f.deb.set(Some(pkg));
        let mut feed = f.offer_debs(10, "0.1.0-rc.12.1", pkg);
        let old = records::file_name(Install::Deb, Some(pkg), f.previous).unwrap();
        let downloaded = f.data.join("update/way-back").join(old);
        if case == "bad" {
            let n = std::fs::read(&downloaded).unwrap().len();
            std::fs::write(&downloaded, vec![0; n]).unwrap();
        } else {
            std::fs::remove_file(&downloaded).unwrap();
        }
        if case == "expired" {
            f.update_now();
            f.on_copy.set(Some(|f| f.sleep(3601)));
        }
        if case.starts_with("urgent") {
            feed.releases[0].severity = Some("urgent".into());
            feed.releases[0].reason = Some("Prepare for an urgent change.".into());
        }
        if case.ends_with("skip") || case == "unsafe" {
            feed.unsafe_versions.push(ai_releases::UnsafeVersion {
                version: if case == "unsafe" { f.previous.into() } else { "0.1.0-rc.12.0".into() },
                reason: "Do not run this version.".into(),
            });
        }
        if case == "minimum" {
            feed.min_supported = Some("0.1.0-rc.12.1".into());
        }
        f.list(&cosign(&feed.canonical()), &SECRET);
        let ran = run(&f).unwrap();
        if should_install {
            assert!(matches!(ran, Ran::Result(Outcome::Updated, _)), "{case}: {ran:?}");
        } else {
            assert!(matches!(&ran, Ran::Blocked(why) if why.contains("Update now")), "{case}: {ran:?}");
            let status: UpdaterStatus =
                serde_json::from_slice(&std::fs::read(f.dir.join("shown/status.json")).unwrap()).unwrap();
            assert!(status.needs.unwrap().contains("back up"));
            assert_eq!(f.installs.get(), 0);
            assert_eq!(f.state().phase, Phase::Idle);
            f.update_now();
            assert!(matches!(run(&f).unwrap(), Ran::Result(Outcome::Updated, _)), "{case}");
        }
        assert_eq!(f.installs.get(), 1);
        assert!(way_back_file(&f, &feed, f.previous).is_none());
    }
}

/// A hard shutdown after dpkg completes can lose an older updater's
/// post-install copy. Restoring the cache never runs the installer again.
#[test]
fn a_deb_watch_recovers_only_verified_installer_bytes() {
    for (case, expected) in [("work", true), ("download", true), ("bad", false), ("changed", false)] {
        let f = Fake::enforcing(&format!("deb-resume-{case}"));
        let pkg = DebPackage::ALL[0];
        f.deb.set(Some(pkg));
        let version = "0.1.0-rc.12.1";
        f.offer_debs(10, version, pkg);
        assert!(matches!(run(&f).unwrap(), Ran::Result(Outcome::Updated, _)));
        let name = records::file_name(Install::Deb, Some(pkg), version).unwrap();
        let destination = kept(&f).join("installed").join(&name);
        let staged = work(&f).join(&name);
        let download = f.data.join("update/download").join(&name);
        let bytes = std::fs::read(&destination).unwrap();
        std::fs::rename(&destination, &staged).unwrap();
        let mut interrupted = f.state();
        interrupted.phase = Phase::Installing;
        if case == "changed" {
            interrupted.to_sha256 = "f".repeat(64);
        }
        if case == "work" {
            std::fs::remove_file(&download).unwrap();
        } else {
            std::fs::write(&staged, b"partial").unwrap();
        }
        if case == "bad" {
            std::fs::write(&download, vec![0; bytes.len()]).unwrap();
        }
        write_json(&f.dir.join(STATE_FILE), &interrupted).unwrap();
        f.boot.set("restarted");
        assert!(matches!(run(&f).unwrap(), Ran::Result(Outcome::Updated, _)));
        if expected {
            assert_eq!(std::fs::read(&destination).unwrap(), bytes);
            assert!(!staged.exists());
        } else {
            assert!(!destination.exists());
            assert!(f.lines.borrow().iter().any(|line| line.contains("couldn't recover the installed package")));
        }
        assert_eq!(run(&f).unwrap(), Ran::Probation);
        assert_eq!(f.installs.get(), 1);
    }
}

/// A `.deb` that needs a package the system lacks: nothing installs, the
/// running release stays, and the result says what to install. It isn't
/// refused: once the package is there, the next run installs it.
#[test]
fn a_deb_that_needs_a_missing_package_waits_for_it() {
    let f = Fake::enforcing("deb-lacks");
    let mine = DebPackage::ALL[0];
    f.deb.set(Some(mine));
    f.offer_debs(10, "0.1.0-rc.12.1", mine);
    *f.lacks.borrow_mut() = vec!["acl".into(), "debconf (>= 0.5) | debconf-2.0".into()];
    let line =
        "0.1.0-rc.12.1 needs the packages debconf and acl: run sudo apt install debconf acl, then Update now. 6529 AI \
                still runs 0.1.0-rc.12 until then.";
    assert_eq!(run(&f).unwrap(), Ran::Result(Outcome::Failed, line.into()));
    assert_eq!(f.installs.get(), 0);
    assert_eq!(f.installed.borrow().version, "0.1.0-rc.12");
    let st = f.state();
    assert_eq!((st.phase, st.refused.len(), st.tries), (Phase::Idle, 0, 0));
    let r = f.result().unwrap();
    assert_eq!((r.outcome, r.line.as_str(), r.from.as_str()), (Outcome::Failed, line, "0.1.0-rc.12"));
    let status: UpdaterStatus =
        serde_json::from_slice(&std::fs::read(f.dir.join("shown/status.json")).unwrap()).unwrap();
    assert_eq!((status.needs.as_deref(), status.refused), (Some(line), None));
    assert_eq!(std::fs::read_dir(f.dir.join("work")).unwrap().count(), 0, "the copy is removed");

    // The next runs ask about what it lacked alone, keep the result as it
    // was, and install nothing, Update now or not.
    f.sleep(900);
    f.unmet_asked.borrow_mut().clear();
    let at = r.at_unix;
    assert_eq!(run(&f).unwrap(), Ran::Blocked(line.into()));
    assert_eq!(*f.unmet_asked.borrow(), ["debconf (>= 0.5) | debconf-2.0, acl"]);
    assert_eq!(f.result().unwrap().at_unix, at, "a closed notice stays closed");
    f.update_now();
    assert_eq!(run(&f).unwrap(), Ran::Blocked(line.into()));
    assert_eq!(f.installs.get(), 0);

    // One of the two added: the result names the other.
    f.sleep(900);
    *f.lacks.borrow_mut() = vec!["acl".into()];
    let one = "0.1.0-rc.12.1 needs the package acl: run sudo apt install acl, then Update now. 6529 AI still runs \
               0.1.0-rc.12 until then.";
    assert_eq!(run(&f).unwrap(), Ran::Result(Outcome::Failed, one.into()));

    // Added: Update now installs it.
    f.sleep(900);
    f.lacks.borrow_mut().clear();
    f.update_now();
    assert_eq!(run(&f).unwrap(), Ran::Result(Outcome::Updated, "Updated to 0.1.0-rc.12.1.".into()));
    assert_eq!(f.installs.get(), 1);
    assert_eq!(f.state().lacking, None);
}

/// A dependency check that can't run installs nothing, and refuses nothing.
#[test]
fn a_deb_whose_needs_cant_be_checked_waits() {
    let f = Fake::enforcing("deb-deps-fail");
    let mine = DebPackage::ALL[0];
    f.deb.set(Some(mine));
    f.offer_debs(10, "0.1.0-rc.12.1", mine);
    *f.deps_fail.borrow_mut() = Some("dpkg-query failed: the database is locked".into());
    let ran = run(&f).unwrap();
    assert!(matches!(&ran, Ran::Waiting(w) if w.contains("couldn't check what 0.1.0-rc.12.1 needs")), "{ran:?}");
    assert_eq!((f.installs.get(), f.state().refused.len()), (0, 0));
    *f.deps_fail.borrow_mut() = None;
    f.sleep(900);
    assert_eq!(run(&f).unwrap(), Ran::Result(Outcome::Updated, "Updated to 0.1.0-rc.12.1.".into()));
}

#[test]
fn a_release_that_doesnt_answer_goes_back_and_isnt_tried_again() {
    let f = Fake::enforcing("back");
    f.offer(10, "0.1.0-rc.12.2", b"rc32", &SECRET);
    f.healthy.borrow_mut().retain(|v| v != "0.1.0-rc.12.2");
    let ran = run(&f).unwrap();
    assert_eq!(
        ran,
        Ran::Result(
            Outcome::RolledBack,
            "0.1.0-rc.12.2 didn't run properly, so 6529 AI went back to 0.1.0-rc.12. Settings changed since 0.1.0-rc.12.2 was installed are back as they were."
                .into()
        )
    );
    assert_eq!(f.installed.borrow().version, "0.1.0-rc.12");
    assert_eq!(*f.config.borrow(), "before", "the config is put back");
    // While the release before was watched, the status already named the
    // refusal, so its service didn't fetch 0.1.0-rc.12.2 again.
    let seen = f.status_seen.borrow().clone().unwrap();
    assert_eq!(seen.to.as_deref(), Some("0.1.0-rc.12"));
    assert_eq!(seen.refused.map(|r| (r.version, r.outcome)), Some(("0.1.0-rc.12.2".into(), Outcome::RolledBack)));
    // As the run ends, the status is idle again, with the refusal.
    let end: UpdaterStatus = serde_json::from_slice(&std::fs::read(f.dir.join("shown/status.json")).unwrap()).unwrap();
    assert_eq!((end.phase.as_str(), end.to), ("idle", None));
    assert_eq!(end.refused.map(|r| r.version), Some("0.1.0-rc.12.2".into()));
    // Not tried again while the list offers the same file.
    let ran = run(&f).unwrap();
    assert!(matches!(&ran, Ran::Waiting(w) if w.starts_with("6529 AI went back from 0.1.0-rc.12.2")), "{ran:?}");
    assert_eq!(f.installs.get(), 1);
    // A new file of the same release is tried.
    f.offer(11, "0.1.0-rc.12.2", b"rc32 fixed", &SECRET);
    f.healthy.borrow_mut().push("0.1.0-rc.12.2".into());
    assert!(matches!(run(&f).unwrap(), Ran::Result(Outcome::Updated, _)));
}

#[test]
fn a_busy_recovery_preserves_settings_and_tries_again() {
    let f = Fake::enforcing("recovery-busy");
    f.offer(10, "0.1.0-rc.12.2", b"rc32", &SECRET);
    *f.back_outcome.borrow_mut() = RunEnd::Later("busy".into());
    assert_eq!(run(&f).unwrap(), Ran::Waiting("busy".into()));
    assert_eq!(*f.config.borrow(), "after");
    assert_eq!(f.state().phase, Phase::Installing);
    assert!(f.result().is_none());
    *f.back_outcome.borrow_mut() = RunEnd::Done;
    assert!(matches!(run(&f).unwrap(), Ran::Result(Outcome::RolledBack, _)));
    assert_eq!(*f.config.borrow(), "before");
    assert_eq!(f.installs.get(), 1);
}

#[test]
fn windows_registration_failure_recovers_the_previous_release() {
    let f = Fake::enforcing("registration");
    f.offer(10, "0.1.0-rc.12.1", b"rc31", &SECRET);
    *f.outcome.borrow_mut() = inno_outcome(Some(20));
    assert!(matches!(run(&f).unwrap(), Ran::Result(Outcome::RolledBack, _)));
    assert_eq!(f.installed.borrow().version, f.previous);
    assert_eq!(f.state().phase, Phase::Idle);
    assert_eq!(f.state().refused.last().unwrap().outcome, Outcome::RolledBack);
    assert_eq!(*f.config.borrow(), "before");
    assert!(f.mono() >= HEALTHY_SECS);
    let _ = run(&f).unwrap();
    assert_eq!(f.installs.get(), 1);
}

#[test]
fn windows_registration_failure_never_reports_a_stopped_or_half_restored_service_as_healthy() {
    for (label, stopped) in [("registration-stopped", true), ("registration-back", false)] {
        let f = Fake::enforcing(label);
        f.offer(10, "0.1.0-rc.12.1", b"rc31", &SECRET);
        f.stopped.set(stopped);
        *f.outcome.borrow_mut() = inno_outcome(Some(20));
        *f.back_outcome.borrow_mut() = inno_outcome(Some(20));
        let ran = run(&f).unwrap();
        assert!(matches!(&ran, Ran::Result(Outcome::Failed, line) if line.contains("Task Scheduler")), "{ran:?}");
        let expected = if stopped { "0.1.0-rc.12.1" } else { f.previous };
        assert_eq!(f.installed.borrow().version, expected);
        assert_eq!(f.state().phase, Phase::Idle);
        assert!(f.state().recovering.is_none());
        assert_eq!(f.state().refused.last().unwrap().outcome, Outcome::Failed);
        let _ = run(&f).unwrap();
        assert_eq!(f.installs.get(), 1);
    }
}

#[test]
fn failed_registration_respects_work_and_intervening_manual_changes() {
    for label in ["registration-busy", "registration-manual", "registration-settings"] {
        let f = Fake::enforcing(label);
        f.offer(10, "0.1.0-rc.12.1", b"rc31", &SECRET);
        *f.outcome.borrow_mut() = inno_outcome(Some(20));
        f.on_install.set(Some(match label {
            "registration-busy" => |f| f.gap.set(GapKind::Busy),
            "registration-manual" => |f| f.set_installed("0.1.0-rc.13"),
            _ => |f| std::fs::write(f.data.join("update.json"), b"{").unwrap(),
        }));
        let ran = run(&f).unwrap();
        assert!(matches!(&ran, Ran::Result(Outcome::Failed, line) if line.contains("Task Scheduler")), "{ran:?}");
        let expected = if label == "registration-manual" { "0.1.0-rc.13" } else { "0.1.0-rc.12.1" };
        assert_eq!(f.installed.borrow().version, expected);
        assert_eq!(f.state().phase, Phase::Idle);
        assert_eq!(f.state().refused.last().unwrap().outcome, Outcome::Failed);
        assert_eq!(*f.config.borrow(), "after");
    }
}

#[test]
fn a_windows_restart_waits_for_both_the_boot_and_the_watch() {
    let f = Fake::enforcing("install-restart");
    f.offer(10, "0.1.0-rc.12.1", b"rc31", &SECRET);
    *f.outcome.borrow_mut() = RunEnd::RestartNeeded;
    assert!(matches!(run(&f).unwrap(), Ran::Blocked(_)));
    f.set_installed("0.1.0-rc.12.1");
    assert!(matches!(run(&f).unwrap(), Ran::Blocked(_)));
    assert!(f.result().is_none());
    f.boot.set("next");
    assert!(matches!(run(&f).unwrap(), Ran::Result(Outcome::Updated, _)));
    assert!(f.mono() >= HEALTHY_SECS);
    assert_eq!(f.installs.get(), 1);
}

#[test]
fn an_interrupted_recovery_resumes_the_watch_without_reinstalling() {
    let f = Fake::enforcing("interrupted-back");
    f.offer(10, "0.1.0-rc.12.2", b"rc32", &SECRET);
    f.miss_restored_version.set(true);
    assert!(run(&f).unwrap_err().contains("restored program"));
    assert_eq!(f.state().recovering, Some(BackWhy::Watch));
    assert_eq!(f.state().refused.last().unwrap().outcome, Outcome::Failed);
    let before = f.mono();
    assert!(matches!(run(&f).unwrap(), Ran::Result(Outcome::RolledBack, _)));
    assert!(f.mono() >= before + HEALTHY_SECS);
    assert_eq!(f.installs.get(), 1);
}

#[test]
fn a_recovery_that_also_needs_a_windows_restart_waits_for_the_second_boot() {
    let f = Fake::enforcing("restart-twice");
    f.offer(10, "0.1.0-rc.12.2", b"rc32", &SECRET);
    *f.outcome.borrow_mut() = RunEnd::RestartNeeded;
    *f.back_outcome.borrow_mut() = RunEnd::RestartNeeded;
    assert!(matches!(run(&f).unwrap(), Ran::Blocked(_)));
    f.set_installed("0.1.0-rc.12.2");
    f.boot.set("second");
    let pending = Ran::Blocked(words::restart_windows(f.previous));
    assert_eq!(run(&f).unwrap(), pending);
    assert_eq!(f.state().last_boot, "second");
    assert_eq!(f.state().refused.last().unwrap().outcome, Outcome::Failed);
    f.set_installed(f.previous);
    assert_eq!(run(&f).unwrap(), pending);
    assert!(f.result().is_none());
    f.boot.set("third");
    assert!(matches!(run(&f).unwrap(), Ran::Result(Outcome::RolledBack, _)));
    assert_eq!(f.installs.get(), 1);
}

#[test]
fn recovery_after_restart_checks_the_installed_version_and_service() {
    for restored in [false, true] {
        let f = Fake::enforcing(if restored { "restart-back" } else { "restart-failed" });
        f.offer(10, "0.1.0-rc.12.2", b"rc32", &SECRET);
        *f.back_outcome.borrow_mut() = RunEnd::RestartNeeded;
        let pending = Ran::Blocked(words::restart_windows(f.previous));
        assert_eq!(run(&f).unwrap(), pending);
        if restored {
            f.set_installed(f.previous);
        }
        assert_eq!(run(&f).unwrap(), pending);
        assert!(f.result().is_none());
        assert_eq!(f.state().phase, Phase::Restart);
        f.boot.set("next");
        let before = f.mono();
        let ran = run(&f).unwrap();
        if restored {
            assert!(matches!(ran, Ran::Result(Outcome::RolledBack, _)));
            assert!(f.mono() >= before + HEALTHY_SECS);
            assert_eq!(*f.config.borrow(), "before");
        } else {
            assert!(matches!(ran, Ran::Result(Outcome::Failed, _)));
            assert_eq!(*f.config.borrow(), "after");
        }
        assert_eq!(f.state().phase, Phase::Idle);
        assert_eq!(f.installs.get(), 1);
    }
}

#[test]
fn recovery_checks_the_kept_copy_against_the_newest_list() {
    let f = Fake::enforcing("recovery-size");
    let mut list = f.offer(10, "0.1.0-rc.12.1", b"rc31", &SECRET);
    assert!(matches!(run(&f).unwrap(), Ran::Result(Outcome::Updated, _)));
    assert!(way_back_file(&f, &list, f.previous).is_some());
    list.sequence += 1;
    list.releases[1].files[0].size += 1;
    f.list(&cosign(&list.canonical()), &SECRET);
    f.healthy.borrow_mut().retain(|v| v != "0.1.0-rc.12.1");
    assert_eq!(run(&f).unwrap(), Ran::Probation);
    assert!(matches!(run(&f).unwrap(), Ran::Result(Outcome::Failed, w) if w.contains("no installer")));
    assert_eq!(*f.config.borrow(), "after");
}

#[test]
fn recovery_waits_through_the_vote_window_even_when_the_watch_started_before_it() {
    let f = Fake::enforcing("recovery-vote");
    f.offer(10, "0.1.0-rc.12.2", b"rc32", &SECRET);
    f.sleep(11 * 3600 - 30);
    assert!(matches!(run(&f).unwrap(), Ran::Waiting(w) if w.contains("vote window")));
    assert_eq!(*f.config.borrow(), "after");
    f.sleep(3 * 3600);
    assert!(matches!(run(&f).unwrap(), Ran::Result(Outcome::RolledBack, _)));
    assert_eq!(f.installs.get(), 1);
}

#[test]
fn each_check_refuses_what_fails_it() {
    // A list signed by another key: nothing installs.
    let f = Fake::new("key");
    f.offer(10, "0.1.0-rc.3.1", b"rc31", &[0x77; 32]);
    assert!(matches!(run(&f).unwrap(), Ran::Waiting(w) if w.contains("no release list that verifies")));
    assert_eq!(f.installs.get(), 0);

    // A bad signature: the list's bytes changed after signing.
    let f = Fake::new("sig");
    f.offer(10, "0.1.0-rc.3.1", b"rc31", &SECRET);
    let p = f.data.join("update/releases.envelope");
    let mut env = std::fs::read(&p).unwrap();
    let i = env.windows(4).position(|w| w == b"Note").unwrap();
    env[i] = b'n';
    std::fs::write(&p, env).unwrap();
    assert!(matches!(run(&f).unwrap(), Ran::Waiting(w) if w.contains("its signature is not 6529's")));
    assert_eq!(f.installs.get(), 0);

    // A wrong SHA-256: the download isn't the file the list names.
    let f = Fake::new("sha");
    f.offer(10, "0.1.0-rc.3.1", b"rc31", &SECRET);
    std::fs::write(f.data.join("update/download/6529-ai-0.1.0-rc.3.1-windows-x64-setup.exe"), b"RC31").unwrap();
    assert!(matches!(run(&f).unwrap(), Ran::Waiting(w) if w.contains("doesn't match the list's SHA-256")));
    assert_eq!(f.installs.get(), 0);

    // A file signed by someone else, or unsigned: the system's check.
    let f = Fake::new("signer");
    f.offer(10, "0.1.0-rc.3.1", b"rc31", &SECRET);
    *f.check_fails.borrow_mut() = Some("its signer is not 6529 Collection LLC".into());
    let ran = run(&f).unwrap();
    assert!(
        matches!(&ran, Ran::Result(Outcome::Failed, l) if l.contains("its signer is not 6529 Collection LLC")),
        "{ran:?}"
    );
    assert_eq!(f.installs.get(), 0);

    // A lower sequence than the floor: the list kept stands.
    let f = Fake::new("floor");
    f.offer(10, "0.1.0-rc.3", b"", &SECRET);
    assert_eq!(run(&f).unwrap(), Ran::Nothing);
    assert_eq!(f.state().floor, 10);
    f.offer(9, "0.1.0-rc.3.1", b"rc31", &SECRET);
    assert_eq!(run(&f).unwrap(), Ran::Nothing, "the older list's release isn't seen");
    assert!(f.lines.borrow().iter().any(|l| l.contains("below the floor 10")));
    assert_eq!(f.installs.get(), 0);
}

#[test]
fn a_list_more_than_30_days_old_installs_nothing() {
    let f = Fake::new("old");
    f.offer(10, "0.1.0-rc.3.1", b"rc31", &SECRET);
    f.now.set(f.now.get() + 31 * 86_400);
    assert_eq!(run(&f).unwrap(), Ran::Blocked(words::LIST_TOO_OLD.into()));
}

#[test]
fn the_gap_decides_and_update_now_goes_at_once() {
    let f = Fake::new("gap");
    f.offer(10, "0.1.0-rc.3.1", b"rc31", &SECRET);
    f.gap.set(GapKind::Busy);
    assert!(matches!(run(&f).unwrap(), Ran::Waiting(w) if w == "It installs once 6529 AI is idle."));
    f.gap.set(GapKind::Idle);
    assert!(matches!(run(&f).unwrap(), Ran::Waiting(_)), "a normal release waits for a safe gap");
    // After 24 hours, an idle moment will do.
    f.now.set(f.now.get() + 24 * 3600 + 60);
    assert!(matches!(run(&f).unwrap(), Ran::Result(Outcome::Updated, _)));
    let f2 = Fake::new("gap-now");
    f2.offer(10, "0.1.0-rc.3.1", b"rc31", &SECRET);
    f2.gap.set(GapKind::Busy);
    f2.update_now();
    assert!(matches!(run(&f2).unwrap(), Ran::Result(Outcome::Updated, _)), "Update now installs at once");
    // The vote window: nothing but Update now.
    let f3 = Fake::new("gap-vote");
    f3.now.set(T0 - T0 % 86_400 + 23 * 3600 + 600);
    f3.offer(10, "0.1.0-rc.3.1", b"rc31", &SECRET);
    assert!(matches!(run(&f3).unwrap(), Ran::Waiting(w) if w.contains("after 01:30 UTC")));
    f3.stopped.set(true);
    assert!(matches!(run(&f3).unwrap(), Ran::Waiting(w) if w.contains("after 01:30 UTC")));
    assert_eq!(f3.installs.get(), 0);
    f3.update_now();
    assert!(matches!(run(&f3).unwrap(), Ran::Result(Outcome::Updated, _)));
}

#[cfg(unix)]
#[test]
fn a_duplicate_descriptor_does_not_prolong_the_updater_lock() {
    let f = Fake::new("inherited-lock");
    std::fs::create_dir_all(f.dir()).unwrap();
    let active = lock_run(f.dir()).unwrap().unwrap();
    let duplicate = active.0.try_clone().unwrap();
    assert!(lock_run(f.dir()).unwrap().is_none());
    drop(active);
    let next = lock_run(f.dir()).unwrap().unwrap();
    drop(duplicate);
    assert!(lock_run(f.dir()).unwrap().is_none());
    drop(next);
    assert!(lock_run(f.dir()).unwrap().is_some());
}

#[test]
fn a_second_updater_leaves_the_active_run_alone() {
    let f = Fake::new("parallel-updater");
    f.offer(10, "0.1.0-rc.3.1", b"rc31", &SECRET);
    std::fs::create_dir_all(work(&f)).unwrap();
    let active = lock_run(f.dir()).unwrap().unwrap();
    let file = work(&f).join("active.part");
    std::fs::write(&file, "partial").unwrap();
    assert!(matches!(run(&f).unwrap(), Ran::Waiting(w) if w.contains("already running")));
    assert_eq!(f.installs.get(), 0);
    assert!(!f.dir().join(STATE_FILE).exists());
    assert_eq!(std::fs::read_to_string(file).unwrap(), "partial");
    drop(active);
    assert!(matches!(run(&f).unwrap(), Ran::Result(Outcome::Updated, _)));
    assert_eq!(f.installs.get(), 1);
    assert!(lock_run(f.dir()).unwrap().is_some());
}

#[test]
fn a_cancelled_disk_image_leaves_the_recovery_copies_in_place() {
    let f = Fake::new("cancel-staging");
    f.offer(10, "0.1.0-rc.3.1", b"rc31", &SECRET);
    for folder in ["previous", "new", "back"] {
        let app = f.dir.join(folder).join("6529 AI.app");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::write(app.join("version"), folder).unwrap();
    }
    f.on_stage.set(Some(|f| f.gap.set(GapKind::Busy)));
    assert!(matches!(run(&f).unwrap(), Ran::Waiting(w) if w.contains("idle")));
    assert!(!f.dir.join("copying/6529 AI.app").exists());
    f.gap.set(GapKind::Safe);
    f.on_stage.set(Some(|f| {
        std::fs::write(f.data.join("update.json"), br#"{"auto":false}"#).unwrap();
    }));
    assert_eq!(run(&f).unwrap(), Ran::Nothing);
    assert!(f.on_stage.get().is_none());
    assert_eq!((f.installs.get(), f.state().tries), (0, 0));
    assert!(!f.dir.join("copying/6529 AI.app").exists());
    for folder in ["previous", "new", "back"] {
        let saved = f.dir.join(folder).join("6529 AI.app/version");
        assert_eq!(std::fs::read_to_string(saved).unwrap(), folder);
    }
    std::fs::remove_file(f.data.join("update.json")).unwrap();
    assert!(matches!(run(&f).unwrap(), Ran::Result(Outcome::Updated, _)));
}

#[test]
fn the_updater_asks_again_after_copying_the_package() {
    let f = Fake::new("gap-after-copy");
    f.offer(10, "0.1.0-rc.3.1", b"rc31", &SECRET);
    f.on_copy.set(Some(|f| f.gap.set(GapKind::Busy)));
    assert!(matches!(run(&f).unwrap(), Ran::Waiting(w) if w.contains("idle")));
    assert_eq!(std::fs::read_dir(work(&f)).unwrap().count(), 0);
    f.gap.set(GapKind::Safe);
    f.on_copy.set(Some(|f| f.sleep(11 * 3600)));
    assert!(matches!(run(&f).unwrap(), Ran::Waiting(w) if w.contains("after 01:30 UTC")));
    f.now.set(T0 + 86_400);
    f.on_copy.set(Some(|f| {
        std::fs::write(f.data.join("update.json"), br#"{"auto":false}"#).unwrap();
    }));
    assert_eq!(run(&f).unwrap(), Ran::Nothing);
    std::fs::remove_file(f.data.join("update.json")).unwrap();
    f.on_copy.set(Some(|f| {
        f.offer(11, "0.1.0-rc.3.1", b"rc31", &SECRET);
    }));
    assert!(matches!(run(&f).unwrap(), Ran::Waiting(w) if w.contains("release list changed")));
    assert_eq!(f.state().floor, 11);
    f.on_copy.set(Some(|f| f.set_installed("0.1.0-rc.4")));
    assert!(matches!(run(&f).unwrap(), Ran::Waiting(_)));
    assert_eq!((f.installs.get(), f.state().tries), (0, 0));
    assert_eq!(*f.config.borrow(), "before");
}

#[test]
fn one_missed_probe_after_a_busy_hour_is_not_an_hour_of_silence() {
    let f = Fake::new("busy-hour");
    f.offer(10, "0.1.0-rc.3.1", b"rc31", &SECRET);
    f.gap.set(GapKind::Busy);
    for _ in 0..5 {
        assert!(matches!(run(&f).unwrap(), Ran::Waiting(_)));
        f.sleep(900);
    }
    f.healthy.borrow_mut().retain(|v| v != f.previous);
    for _ in 0..4 {
        assert!(matches!(run(&f).unwrap(), Ran::Waiting(w) if w.contains("an hour")));
        f.sleep(900);
    }
    assert_eq!(f.installs.get(), 0);
    assert!(matches!(run(&f).unwrap(), Ran::Result(Outcome::Updated, _)));
}

#[test]
fn an_expired_or_future_request_cannot_interrupt_work() {
    let f = Fake::new("expired-request");
    f.offer(10, "0.1.0-rc.3.1", b"rc31", &SECRET);
    f.gap.set(GapKind::Busy);
    f.update_now();
    f.now.set(T0 - 1);
    assert!(matches!(run(&f).unwrap(), Ran::Waiting(_)));
    f.now.set(T0 + 3599);
    f.on_copy.set(Some(|f| f.sleep(1)));
    assert!(matches!(run(&f).unwrap(), Ran::Waiting(_)));
    assert_eq!(f.installs.get(), 0);
}

#[test]
fn the_installed_config_must_be_readable_before_using_its_defaults() {
    let f = Fake::new("settings-config");
    std::fs::create_dir_all(&f.dir).unwrap();
    let path = f.dir.join("6529-ai.toml");
    assert!(read_config(&path, &f.data).is_err());
    std::fs::create_dir(&path).unwrap();
    assert!(read_config(&path, &f.data).is_err());
    std::fs::remove_dir(&path).unwrap();
    for bad in [
        "[update",
        "[update]\nauto = 'false'",
        "[update]\nchannel = 'X'",
        "[update]\ncheck = false\nauto = 2",
        "[update]\nurl = 'not a URL'",
        "data_dir = 10",
    ] {
        std::fs::write(&path, bad).unwrap();
        assert!(read_config(&path, &f.data).is_err(), "{bad}");
    }
    std::fs::write(&path, "mode = 'alone'").unwrap();
    assert_eq!(read_config(&path, &f.data).unwrap(), (f.data.clone(), UpdateConfig::default()));
    std::fs::write(&path, "data_dir = 'new'\n[update]\nauto = false\nchannel = 'test'").unwrap();
    let (data, cfg) = read_config(&path, &f.data).unwrap();
    assert_eq!(data, f.dir.join("new"));
    assert!(cfg.check && !cfg.auto);
    assert_eq!(cfg.channel.as_deref(), Some("test"));
    assert!(current_config(&path, &f.data, &f.data).is_err());
}

#[test]
fn a_bad_page_setting_blocks_the_package_until_repaired() {
    let f = Fake::new("settings-bad");
    f.offer(10, "0.1.0-rc.3.1", b"rc31", &SECRET);
    f.update_now();
    let path = f.data.join("update.json");
    std::fs::create_dir(&path).unwrap();
    assert!(matches!(run(&f).unwrap(), Ran::Blocked(w) if w.contains("update.json")));
    std::fs::remove_dir(&path).unwrap();
    for bad in ["{", r#"{"auto":null}"#, r#"{"check":"false"}"#, r#"{"aut":true}"#] {
        std::fs::write(&path, bad).unwrap();
        assert!(matches!(run(&f).unwrap(), Ran::Blocked(w) if w.contains("update.json")));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), bad);
    }
    std::fs::write(&path, format!("{{}}{}", " ".repeat(4096))).unwrap();
    assert!(matches!(run(&f).unwrap(), Ran::Blocked(_)));
    assert_eq!((f.installs.get(), f.state().tries), (0, 0));
    std::fs::write(&path, r#"{"check":true}"#).unwrap();
    assert!(matches!(run(&f).unwrap(), Ran::Result(Outcome::Updated, _)));
    assert_eq!(f.installs.get(), 1);
}

#[test]
fn settings_are_checked_again_after_copying_the_package() {
    let f = Fake::new("settings-copy");
    f.offer(10, "0.1.0-rc.3.1", b"rc31", &SECRET);
    f.on_copy.set(Some(|f| std::fs::write(f.data.join("update.json"), "{").unwrap()));
    assert!(matches!(run(&f).unwrap(), Ran::Blocked(_)));
    std::fs::remove_file(f.data.join("update.json")).unwrap();
    f.on_copy.set(Some(|f| f.channel.set(Some("beta"))));
    assert!(matches!(run(&f).unwrap(), Ran::Waiting(w) if w.contains("settings changed")));
    assert_eq!((f.installs.get(), f.state().tries), (0, 0));
}

#[test]
fn turning_automatic_updates_off_stops_it() {
    let f = Fake::new("off");
    f.offer(10, "0.1.0-rc.3.1", b"rc31", &SECRET);
    std::fs::write(f.data.join("update.json"), br#"{"auto":false}"#).unwrap();
    f.update_now();
    assert_eq!(run(&f).unwrap(), Ran::Nothing);
    std::fs::write(f.data.join("update.json"), br#"{"check":false}"#).unwrap();
    assert_eq!(run(&f).unwrap(), Ran::Nothing);
    assert_eq!(f.installs.get(), 0);
}

#[test]
fn deb_recovery_keeps_live_settings_after_a_legacy_power_cut() {
    for backup in ["", "stale"] {
        let f = Fake::enforcing(&format!("deb-power-cut-{backup}"));
        let pkg = DebPackage::ALL[0];
        f.deb.set(Some(pkg));
        let version = "0.1.0-rc.12.1";
        f.offer_debs(10, version, pkg);
        assert!(matches!(run(&f).unwrap(), Ran::Result(Outcome::Updated, _)));
        let mut state = serde_json::to_value(f.state()).unwrap();
        state["phase"] = "installing".into();
        state["config_kept"] = true.into();
        state.as_object_mut().unwrap().remove("config_before_sha256");
        write_json(&f.dir.join(STATE_FILE), &state).unwrap();
        std::fs::write(kept(&f).join("config-before"), backup).unwrap();
        f.boot.set("restarted");
        let live = "# operator settings\n".repeat(10);
        *f.config.borrow_mut() = live.clone();
        assert!(matches!(run(&f).unwrap(), Ran::Result(Outcome::Updated, _)));
        f.healthy.borrow_mut().retain(|v| v != version);
        f.sleep(900);
        assert_eq!(run(&f).unwrap(), Ran::Probation);
        f.sleep(900);
        let result = run(&f).unwrap();
        assert_eq!(*f.config.borrow(), live);
        assert!(
            matches!(result, Ran::Result(Outcome::RolledBack, line) if !line.contains(&words::settings_back(version)))
        );
        assert_eq!(f.installed.borrow().version, f.previous);
    }
}

#[test]
fn deb_settings_snapshot_matches_the_install_and_survives_a_cancelled_attempt() {
    let mut f = Fake::enforcing("deb-settings-check");
    let pkg = DebPackage::ALL[0];
    f.deb.set(Some(pkg));
    f.offer_debs(10, "0.1.0-rc.12.1", pkg);
    let before = kept(&f).join("config-before");
    let staged = before.with_extension("new");
    f.on_install.set(Some(|f| {
        let state = f.state();
        assert_eq!(state.phase, Phase::Installing);
        assert!(!state.config_kept);
        assert_eq!(state.config_before_sha256, Some(ai_releases::sha256_hex(b"before")));
    }));
    assert!(matches!(run(&f).unwrap(), Ran::Result(Outcome::Updated, _)));
    assert_eq!(std::fs::read(&before).unwrap(), b"before");
    f.sleep(PROBATION_SECS + 1);
    assert_eq!(run(&f).unwrap(), Ran::Nothing);
    f.previous = "0.1.0-rc.12.1";
    f.healthy.borrow_mut().push("0.1.0-rc.12.2".into());
    f.offer_debs(11, "0.1.0-rc.12.2", pkg);
    f.on_drain.set(Some(|f| *f.config.borrow_mut() = "edited".into()));
    assert!(matches!(run(&f).unwrap(), Ran::Waiting(w) if w.contains("settings changed")));
    f.on_drain.set(Some(|f| std::fs::write(kept(f).join("config-before.new"), b"damage").unwrap()));
    assert!(matches!(run(&f).unwrap(), Ran::Waiting(w) if w.contains("settings changed")));
    assert_eq!(f.installs.get(), 1);
    assert_eq!(std::fs::read(&before).unwrap(), b"before");
    assert!(!staged.exists());
    assert_eq!(f.state().config_before_sha256, Some(ai_releases::sha256_hex(b"before")));
    std::fs::write(&before, b"").unwrap();
    std::fs::write(&staged, b"unfinished").unwrap();
    assert!(matches!(run(&f).unwrap(), Ran::Result(Outcome::Updated, _)));
    assert_eq!(std::fs::read(&before).unwrap(), b"edited");
    assert_eq!(f.state().config_before_sha256, Some(ai_releases::sha256_hex(b"edited")));
    assert!(!staged.exists());
}

#[test]
fn deb_recovery_keeps_operator_edits_when_a_model_fails() {
    for case in ["session-defaults", "operator", "failed", "busy", "interrupted", "opt-out"] {
        let f = Fake::enforcing(&format!("deb-settings-{case}"));
        let pkg = DebPackage::ALL[0];
        f.deb.set(Some(pkg));
        f.offer_debs(10, "0.1.0-rc.12.1", pkg);
        f.models.borrow_mut().push(ModelState { model: "qwen3-4b".into(), state: "ready".into() });
        assert!(matches!(run(&f).unwrap(), Ran::Result(Outcome::Updated, _)));
        let live = if case == "session-defaults" { "before\n[offers.vm]\n[offers.hosting]\n" } else { "# edited\n" };
        *f.config.borrow_mut() = live.into();
        f.models.borrow_mut()[0].state = "failed".into();
        let undo = kept(&f).join("config-after");
        std::fs::write(&undo, "stale").unwrap();
        match case {
            "failed" => *f.back_outcome.borrow_mut() = RunEnd::Failed("dpkg failed".into()),
            "busy" => *f.back_outcome.borrow_mut() = RunEnd::Later("dpkg busy".into()),
            "interrupted" => f.miss_restored_version.set(true),
            "opt-out" => std::fs::write(f.data.join("update.json"), br#"{"auto":false}"#).unwrap(),
            "operator" => std::fs::write(kept(&f).join("config-before"), b"damage").unwrap(),
            _ => {}
        }
        let ran = run(&f);
        assert_eq!(*f.config.borrow(), live);
        assert_eq!(std::fs::read(&undo).unwrap(), b"stale");
        match case {
            "failed" => assert!(matches!(ran.unwrap(), Ran::Result(Outcome::Failed, _))),
            "busy" => assert!(matches!(ran.unwrap(), Ran::Waiting(_))),
            "opt-out" => assert_eq!(ran.unwrap(), Ran::Nothing),
            "interrupted" => {
                assert!(ran.unwrap_err().contains("restored program"));
                *f.config.borrow_mut() = "# edited after restart".into();
                assert!(matches!(run(&f).unwrap(), Ran::Result(Outcome::RolledBack, _)));
                assert_eq!(*f.config.borrow(), "# edited after restart");
            }
            _ => assert!(matches!(ran.unwrap(), Ran::Result(Outcome::RolledBack, line)
                if !line.contains("Settings changed"))),
        }
    }
}

#[test]
fn deb_interrupted_legacy_recovery_does_not_replay_an_undo_copy() {
    let f = Fake::enforcing("deb-legacy-undo");
    let pkg = DebPackage::ALL[0];
    f.deb.set(Some(pkg));
    f.offer_debs(10, "0.1.0-rc.12.1", pkg);
    assert!(matches!(run(&f).unwrap(), Ran::Result(Outcome::Updated, _)));
    let mut state = f.state();
    state.phase = Phase::Installing;
    state.recovering = Some(BackWhy::Watch);
    state.config_kept = true;
    state.config_before_sha256 = None;
    write_json(&f.dir.join(STATE_FILE), &state).unwrap();
    let undo = kept(&f).join("config-after");
    std::fs::write(&undo, "").unwrap();
    *f.config.borrow_mut() = "edited".into();
    f.boot.set("restarted");
    assert!(matches!(run(&f).unwrap(), Ran::Result(Outcome::Failed, _)));
    assert_eq!(*f.config.borrow(), "edited");
    assert!(!f.state().config_kept);
    assert!(undo.exists());
}

#[test]
fn deb_failure_leaves_changes_made_during_the_install_in_place() {
    let f = Fake::enforcing("deb-forward-failure");
    let pkg = DebPackage::ALL[0];
    f.deb.set(Some(pkg));
    f.offer_debs(10, "0.1.0-rc.12.1", pkg);
    f.on_install.set(Some(|f| *f.config.borrow_mut() = "edited".into()));
    *f.outcome.borrow_mut() = RunEnd::Failed("dpkg error".into());
    assert!(matches!(run(&f).unwrap(), Ran::Result(Outcome::Failed, _)));
    assert_eq!(*f.config.borrow(), "edited");
}

#[test]
fn silence_on_probation_sends_it_back() {
    let f = Fake::enforcing("silent");
    f.offer(10, "0.1.0-rc.12.1", b"rc31", &SECRET);
    assert!(matches!(run(&f).unwrap(), Ran::Result(Outcome::Updated, _)));
    f.healthy.borrow_mut().retain(|v| v != "0.1.0-rc.12.1");
    f.sleep(900);
    assert_eq!(run(&f).unwrap(), Ran::Probation, "one silent run");
    f.sleep(900);
    let ran = run(&f).unwrap();
    assert!(
        matches!(&ran, Ran::Result(Outcome::RolledBack, l) if l.starts_with("0.1.0-rc.12.1 stopped answering")),
        "{ran:?}"
    );
    // A person's stop is never silence.
    let g = Fake::enforcing("stopped");
    g.offer(10, "0.1.0-rc.12.1", b"rc31", &SECRET);
    assert!(matches!(run(&g).unwrap(), Ran::Result(Outcome::Updated, _)));
    g.stopped.set(true);
    for _ in 0..3 {
        g.sleep(900);
        assert_eq!(run(&g).unwrap(), Ran::Probation);
    }
}

#[test]
fn a_model_the_release_before_served_must_start() {
    let f = Fake::enforcing("model");
    f.offer(10, "0.1.0-rc.12.1", b"rc31", &SECRET);
    *f.models.borrow_mut() = vec![ModelState { model: "qwen3-4b".into(), state: "ready".into() }];
    assert!(matches!(run(&f).unwrap(), Ran::Result(Outcome::Updated, _)));
    *f.models.borrow_mut() = vec![ModelState { model: "qwen3-4b".into(), state: "starting".into() }];
    f.sleep(900);
    assert_eq!(run(&f).unwrap(), Ran::Probation, "it has 30 minutes");
    f.sleep(31 * 60);
    f.gap.set(GapKind::Busy);
    assert!(matches!(run(&f).unwrap(), Ran::Waiting(_)));
    assert_eq!(*f.config.borrow(), "after");
    f.gap_why.set(Some(records::MODEL_STARTING));
    f.models.borrow_mut().push(ModelState { model: "other".into(), state: "preparing".into() });
    assert!(matches!(run(&f).unwrap(), Ran::Waiting(_)));
    f.models.borrow_mut().pop();
    let ran = run(&f).unwrap();
    assert_eq!(
        ran,
        Ran::Result(Outcome::RolledBack, "0.1.0-rc.12.1 couldn't start qwen3-4b, which 0.1.0-rc.12 served, so 6529 AI went back to 0.1.0-rc.12. Settings changed since 0.1.0-rc.12.1 was installed are back as they were.".into())
    );
}

#[test]
fn only_an_urgent_release_on_the_configured_channel_cuts_probation_short() {
    let f = Fake::enforcing("probation-channel");
    f.offer(10, "0.1.0-rc.12.1", b"rc31", &SECRET);
    assert!(matches!(run(&f).unwrap(), Ran::Result(Outcome::Updated, _)));
    f.channel.set(Some("beta"));
    f.healthy.borrow_mut().push("0.1.0-rc.12.2".into());
    let mut list = f.offer(11, "0.1.0-rc.12.2", b"rc32", &SECRET);
    list.releases[0].severity = Some("urgent".into());
    f.list(&cosign(&list.canonical()), &SECRET);
    assert_eq!(run(&f).unwrap(), Ran::Probation);
    list.sequence += 1;
    list.releases[0].channel = "beta".into();
    f.list(&cosign(&list.canonical()), &SECRET);
    assert!(matches!(run(&f).unwrap(), Ran::Result(Outcome::Updated, _)));
    assert_eq!(f.installed.borrow().version, "0.1.0-rc.12.2");
}

#[test]
fn a_deferred_probation_failure_is_checked_again_after_the_deadline() {
    for recovered in [true, false] {
        let f = Fake::enforcing(if recovered { "model-late" } else { "model-failed" });
        f.offer(10, "0.1.0-rc.12.1", b"rc31", &SECRET);
        f.models.borrow_mut().push(ModelState { model: "qwen3-4b".into(), state: "ready".into() });
        assert!(matches!(run(&f).unwrap(), Ran::Result(Outcome::Updated, _)));
        f.sleep(PROBATION_SECS - 60);
        f.models.borrow_mut()[0].state = "failed".into();
        f.gap.set(GapKind::Busy);
        assert!(matches!(run(&f).unwrap(), Ran::Waiting(_)));
        f.sleep(900);
        f.gap.set(GapKind::Safe);
        if recovered {
            f.models.borrow_mut()[0].state = "ready".into();
            assert_eq!(run(&f).unwrap(), Ran::Probation);
            assert_eq!(run(&f).unwrap(), Ran::Nothing);
            assert_eq!(*f.config.borrow(), "after");
        } else {
            assert!(matches!(run(&f).unwrap(), Ran::Result(Outcome::RolledBack, _)));
            assert_eq!(*f.config.borrow(), "before");
        }
    }
}

#[test]
fn installs_by_hand_are_noticed() {
    let f = Fake::new("byhand");
    f.offer(10, "0.1.0-rc.3.1", b"rc31", &SECRET);
    assert!(matches!(run(&f).unwrap(), Ran::Result(Outcome::Updated, _)));
    // The person goes back to rc.3 by hand.
    f.set_installed("0.1.0-rc.3");
    let ran = run(&f).unwrap();
    assert!(matches!(&ran, Ran::Waiting(w) if w.starts_with("You went back from 0.1.0-rc.3.1")), "{ran:?}");
    assert_eq!(f.installs.get(), 1);
    // A failed backup must leave the manual refusal in place.
    let backup = kept(&f).join("config-before");
    std::fs::remove_file(&backup).unwrap();
    std::fs::create_dir(&backup).unwrap();
    f.update_now();
    assert!(matches!(run(&f).unwrap(), Ran::Blocked(w) if w.contains("6529-ai.toml")));
    assert_eq!(f.installs.get(), 1);
    assert_eq!(f.state().refused.last().unwrap().outcome, Outcome::ByHand);
    std::fs::remove_dir(backup).unwrap();
    // Update now installs it.
    f.update_now();
    assert!(matches!(run(&f).unwrap(), Ran::Result(Outcome::Updated, _)));
    // The same release installed again by hand: a newer one waits.
    f.offer(12, "0.1.0-rc.4", b"rc4", &SECRET);
    std::fs::write(f.data.join("update/way-back/6529-ai-0.1.0-rc.3.1-windows-x64-setup.exe"), b"rc31").unwrap();
    f.set_installed("0.1.0-rc.3.1");
    let st = f.state();
    assert_eq!(st.phase, Phase::Probation);
    let ran = run(&f).unwrap();
    assert!(matches!(&ran, Ran::Waiting(w) if w.starts_with("6529 AI was installed again by hand here")), "{ran:?}");
}

#[test]
fn a_failed_install_counts_and_a_busy_installer_doesnt() {
    let f = Fake::new("tries");
    f.offer(10, "0.1.0-rc.3.1", b"rc31", &SECRET);
    *f.outcome.borrow_mut() = RunEnd::Later("Setup couldn't prepare to install".into());
    assert!(matches!(run(&f).unwrap(), Ran::Waiting(_)));
    assert_eq!(f.state().tries, 0);
    *f.outcome.borrow_mut() = RunEnd::Failed("Setup ended with code 4".into());
    let before = f.installs.get();
    // Three tries, as updates.md says, then the release is refused.
    for n in 1..=2 {
        let ran = run(&f).unwrap();
        assert_eq!(
            ran,
            Ran::Result(Outcome::Failed, "0.1.0-rc.3.1 couldn't be installed: Setup ended with code 4. 6529 AI still runs 0.1.0-rc.3, and tries 0.1.0-rc.3.1 again within 15 minutes.".into()),
            "try {n}"
        );
        assert_eq!((f.state().tries, f.state().refused.len()), (n, 0));
    }
    let ran = run(&f).unwrap();
    assert_eq!(
        ran,
        Ran::Result(Outcome::Failed, "0.1.0-rc.3.1 couldn't be installed: Setup ended with code 4. 6529 AI still runs 0.1.0-rc.3, and installs the next release by itself.".into())
    );
    assert_eq!(f.installs.get() - before, 3);
    assert!(matches!(run(&f).unwrap(), Ran::Waiting(w) if w.contains("didn't install here")));
    assert_eq!(f.installs.get() - before, 3);
    f.offer(11, "0.1.0-rc.3.1", b"rc31 fixed", &SECRET);
    assert!(matches!(run(&f).unwrap(), Ran::Result(Outcome::Failed, _)));
    assert_eq!(f.state().tries, 1);
}

#[test]
fn going_back_needs_an_adjacent_release_and_a_checked_copy() {
    let f = Fake::enforcing("adjacent");
    f.offer(10, "0.1.0-rc.12.2", b"rc32", &SECRET);
    std::fs::remove_file(f.data.join("update/way-back/6529-ai-0.1.0-rc.12-windows-x64-setup.exe")).unwrap();
    f.healthy.borrow_mut().retain(|v| v != "0.1.0-rc.12.2");
    let ran = run(&f).unwrap();
    assert!(
        matches!(&ran, Ran::Result(Outcome::Failed, l) if l.contains("going back to 0.1.0-rc.12 failed: no installer of 0.1.0-rc.12 is kept on this computer, and 6529 AI hasn't downloaded it")),
        "{ran:?}"
    );
}

#[test]
fn installers_and_versions_read_right() {
    assert_eq!(inno_outcome(Some(0)), RunEnd::Done);
    assert_eq!(inno_outcome(Some(3010)), RunEnd::RestartNeeded);
    assert_eq!(inno_outcome(Some(20)), RunEnd::RegistrationFailed);
    assert!(matches!(inno_outcome(Some(7)), RunEnd::Later(_)));
    assert!(matches!(inno_outcome(Some(5)), RunEnd::Failed(_)));
    assert!(matches!(inno_outcome(Some(4)), RunEnd::Failed(_)));
    assert!(matches!(
        dpkg_outcome(Some(2), "dpkg: error: dpkg frontend lock was locked by another process"),
        RunEnd::Later(_)
    ));
    assert!(matches!(dpkg_outcome(Some(1), "dpkg: error: No space left on device"), RunEnd::DiskFull(_)));
    assert!(matches!(dpkg_outcome(Some(1), "dpkg: error processing archive x"), RunEnd::Failed(_)));
    assert_eq!(version_of("6529-ai 0.1.0-rc.3.1\n").as_deref(), Some("0.1.0-rc.3.1"));
    assert_eq!(version_of("6529-ai 0.1.0-rc.3\n6529 AI TEST-FEED build").as_deref(), Some("0.1.0-rc.3"));
    assert_eq!(version_of("something else"), None);
    assert_eq!(log_safe("open http://127.0.0.1:1/login?token=abc now"), "open [link removed] now");
}

#[test]
fn gatekeeper_reads_right() {
    // spctl's words for 0.1.0-rc.8's stapled disk image, on macOS 15.8.
    let accepted = "/private/tmp/x/6529-ai-0.1.0-rc.8-macos-arm64.dmg: accepted\nsource=Notarized Developer ID\n";
    assert_eq!(gatekeeper_outcome(Some(0), "", accepted), Ok(()));
    let with_origin = format!("{accepted}origin=Developer ID Application: 6529 Collection LLC (TEAMID1234)\n");
    assert_eq!(gatekeeper_outcome(Some(0), "", &with_origin), Ok(()));
    let rejected = "/private/tmp/x/a.dmg: rejected\nsource=Unnotarized Developer ID\n";
    let e = gatekeeper_outcome(Some(3), "", rejected).unwrap_err();
    assert!(e.contains("refuses") && e.contains("Unnotarized Developer ID") && !e.contains("/private/tmp"), "{e}");
    let e = gatekeeper_outcome(Some(0), "", "a.dmg: accepted\nsource=Developer ID\n").unwrap_err();
    assert!(e.contains("not as notarized"), "{e}");
    assert!(gatekeeper_outcome(Some(0), "", "a.dmg: accepted\n").is_err());
    let e = gatekeeper_outcome(None, "", "couldn't run \"/usr/sbin/spctl\": not found").unwrap_err();
    assert!(e.contains("spctl didn't run"), "{e}");
}

/// The Mac updater runs only programs that every Mac has. A program from
/// Xcode's command line tools, such as `xcrun stapler`, is missing on most
/// Macs, and its failure refused every release there from 0.1.0-rc.5 to
/// 0.1.0-rc.8.
#[test]
fn the_mac_updater_needs_no_developer_tools() {
    let base = [
        "/usr/bin/codesign",
        "/usr/libexec/PlistBuddy",
        "/bin/launchctl",
        "/usr/sbin/spctl",
        "/usr/bin/hdiutil",
        "/usr/bin/ditto",
        "/usr/sbin/sysctl",
    ];
    let src = include_str!("macos.rs");
    let mut programs = Vec::new();
    for part in src.split("Command::new(").skip(1) {
        if let Some(rest) = part.strip_prefix('"') {
            programs.push(rest.split('"').next().unwrap_or_default());
        }
    }
    assert!(programs.contains(&"/usr/sbin/spctl"), "{programs:?}");
    for p in programs {
        assert!(base.contains(&p), "the Mac updater runs {p}, which not every Mac has");
    }
    for word in ["xcrun", "stapler"] {
        let called = src.lines().any(|l| !l.trim_start().starts_with("//") && l.contains(&format!("\"{word}\"")));
        assert!(!called, "the Mac updater names {word} as a program or argument");
    }
}

/// A package's SHA-256, read in pieces of 1 MiB, against Python's hashlib.
#[test]
fn a_package_s_sha256_is_the_known_answer() {
    let dir = std::env::temp_dir().join(format!("ai-cli-sha256-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("package");
    let bytes: Vec<u8> = (0..3 * 1024 * 1024 + 7).map(|i: u32| (i % 251) as u8).collect();
    std::fs::write(&file, &bytes).unwrap();
    let mut record = ai_releases::ReleaseFile {
        name: "package".into(),
        size: bytes.len() as u64,
        sha256: "f578a61853ca2f4272dba551bd868420e22302fbb6d6dfc0cc80da1d2c7b779f".into(),
    };
    assert!(matches_release(&file, &record).unwrap());
    record.size -= 1;
    assert!(!matches_release(&file, &record).unwrap());
    record.size += 2;
    assert!(!matches_release(&file, &record).unwrap());
    std::fs::remove_dir_all(&dir).unwrap();
}
