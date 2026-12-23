//! The release check's rules, against a stand-in server on 127.0.0.1.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use ai_releases::feed::{Release, ReleaseFile};
use ai_releases::{Feed, SigFile};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::*;

const SECRET: [u8; 32] = [0x65; 32];

fn test_key() -> [u8; 65] {
    ai_keys::ecdsa::public_key_of_secret(&SECRET).unwrap()
}

fn sign(secret: &[u8; 32], json: &[u8]) -> Vec<u8> {
    let sig = ai_keys::ecdsa::sign_prehash(secret, &ai_releases::digest(json)).unwrap();
    SigFile::new(&ai_keys::ecdsa::address_of_secret(secret).unwrap().to_string(), &sig).to_bytes()
}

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
fn test_trust() -> ai_releases::Trust<'static> {
    use aws_lc_rs::signature::KeyPair as _;
    static ECDSA: OnceLock<[[u8; 65]; 1]> = OnceLock::new();
    static PQ_KEY: OnceLock<(Vec<u8>, String)> = OnceLock::new();
    static PQ: OnceLock<[ai_releases::PqKey<'static>; 1]> = OnceLock::new();
    let (public, id) = PQ_KEY.get_or_init(|| {
        let (pair, id) = pq_pair(&PQ_SEED);
        let public: &[u8] = pair.public_key().as_ref();
        (public.to_vec(), id)
    });
    ai_releases::Trust {
        ecdsa: ECDSA.get_or_init(|| [test_key()]),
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
fn with_member(body: &[u8], entries: &str) -> Vec<u8> {
    let end = body.strip_suffix(b"\n").unwrap_or(body);
    let mut out = end[..end.len() - 1].to_vec();
    out.extend_from_slice(b",\"pq_signatures\":[");
    out.extend_from_slice(entries.as_bytes());
    out.extend_from_slice(b"]}");
    out.extend_from_slice(&body[end.len()..]);
    out
}

/// The entry of the ML-DSA-87 signature of `body` by the key from `seed`.
fn entry_by(seed: &[u8; 32], body: &[u8]) -> String {
    use base64::Engine as _;
    let (pair, id) = pq_pair(seed);
    let mut sig = [0u8; ai_releases::pq::ML_DSA_87_SIGNATURE_BYTES];
    pair.sign(&ai_releases::pq::signed_message(body), &mut sig).unwrap();
    let sig = base64::engine::general_purpose::STANDARD.encode(sig);
    format!("{{\"algorithm\":\"ml-dsa-87\",\"key\":\"{id}\",\"signature\":\"{sig}\"}}")
}

/// `body`, a list as `canonical()` writes it, co-signed with the test key.
fn cosign(body: &[u8]) -> Vec<u8> {
    with_member(body, &entry_by(&PQ_SEED, body))
}

/// `body` co-signed and signed with the test keys, as a held list.
fn verified(body: &[u8]) -> ai_releases::Held {
    let json = cosign(body);
    ai_releases::Held::verify(&json, &sign(&SECRET, &json), test_trust()).unwrap()
}

fn feed(seq: u64, newest: &str, file: (&str, &[u8])) -> Feed {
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
    let mut releases = vec![rel(
        newest,
        vec![ReleaseFile { name: file.0.into(), size: file.1.len() as u64, sha256: ai_releases::sha256_hex(file.1) }],
    )];
    if newest != env!("CARGO_PKG_VERSION") {
        releases.push(rel(
            env!("CARGO_PKG_VERSION"),
            vec![ReleaseFile { name: "x".into(), size: 1, sha256: "0".repeat(64) }],
        ));
    }
    Feed {
        format: 1,
        sequence: seq,
        published: ai_releases::time::format_utc(now_unix() - 60),
        download_page: None,
        min_supported: None,
        deadline: None,
        deadline_reason: None,
        unsafe_versions: vec![],
        releases,
    }
}

/// One answer of the stand-in: status, headers, body.
#[derive(Clone)]
struct Canned {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    /// Bytes sent before the connection is dropped, for a broken download.
    cut_at: Option<usize>,
}

#[derive(Clone, Default)]
struct Server {
    routes: Arc<Mutex<HashMap<String, Vec<Canned>>>>,
    hits: Arc<AtomicUsize>,
    ranges: Arc<Mutex<Vec<Option<String>>>>,
}

impl Server {
    /// Answers `path` with these, in turn; the last one stays.
    fn set(&self, path: &str, answers: Vec<Canned>) {
        self.routes.lock().unwrap().insert(path.to_string(), answers);
    }

    async fn start(&self) -> u16 {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let me = self.clone();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let me = me.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    let mut got = Vec::new();
                    loop {
                        let n = sock.read(&mut buf).await.unwrap_or(0);
                        if n == 0 {
                            return;
                        }
                        got.extend_from_slice(&buf[..n]);
                        if got.windows(4).any(|w| w == b"\r\n\r\n") {
                            break;
                        }
                    }
                    let head = String::from_utf8_lossy(&got).to_string();
                    let path =
                        head.split_whitespace().nth(1).unwrap_or("/").split('?').next().unwrap_or("/").to_string();
                    let range = head
                        .lines()
                        .find(|l| l.to_ascii_lowercase().starts_with("range:"))
                        .map(|l| l[6..].trim().to_string());
                    me.hits.fetch_add(1, Ordering::SeqCst);
                    me.ranges.lock().unwrap().push(range.clone());
                    let answer = {
                        let mut routes = me.routes.lock().unwrap();
                        match routes.get_mut(&path) {
                            Some(v) if v.len() > 1 => Some(v.remove(0)),
                            Some(v) => v.first().cloned(),
                            None => None,
                        }
                    };
                    let mut a =
                        answer.unwrap_or(Canned { status: 404, headers: vec![], body: b"no".to_vec(), cut_at: None });
                    let from = range
                        .as_deref()
                        .and_then(|r| r.strip_prefix("bytes="))
                        .and_then(|r| r.trim_end_matches('-').parse::<usize>().ok());
                    if let (Some(from), 200) = (from, a.status) {
                        let total = a.body.len();
                        a.body = a.body[from.min(total)..].to_vec();
                        a.status = 206;
                        a.headers.push((
                            "Content-Range".into(),
                            format!("bytes {from}-{}/{total}", total.saturating_sub(1)),
                        ));
                    }
                    let mut out =
                        format!("HTTP/1.1 {} X\r\nContent-Length: {}\r\nConnection: close\r\n", a.status, a.body.len());
                    for (k, v) in &a.headers {
                        out.push_str(&format!("{k}: {v}\r\n"));
                    }
                    out.push_str("\r\n");
                    let _ = sock.write_all(out.as_bytes()).await;
                    let body = match a.cut_at {
                        Some(n) => &a.body[..n.min(a.body.len())],
                        None => &a.body[..],
                    };
                    let _ = sock.write_all(body).await;
                    let _ = sock.shutdown().await;
                });
            }
        });
        port
    }
}

fn ok(body: &[u8], pair: Option<&str>) -> Canned {
    Canned {
        status: 200,
        headers: pair.map(|p| vec![("X-Release-List-Pair".to_string(), p.to_string())]).unwrap_or_default(),
        body: body.to_vec(),
        cut_at: None,
    }
}

fn updates(port: u16, dir: &std::path::Path, here: Here) -> Arc<Updates> {
    let cfg = UpdateConfig { url: format!("http://127.0.0.1:{port}/ai/releases.json"), ..UpdateConfig::default() };
    let engines = ai_engines::Engines::new(ai_engines::SupervisorOptions::default()).unwrap();
    let u = Updates {
        data: dir.to_path_buf(),
        version: env!("CARGO_PKG_VERSION").into(),
        cfg,
        here,
        client: http::Client::new(http::Route::LocalPlain).unwrap(),
        engines,
        offers: ai_api::Offers::new(),
        keys: test_trust(),
        started: now_unix(),
        started_mono: Instant::now(),
        st: Mutex::new(State {
            held: None,
            checked: None,
            error: None,
            failures: 0,
            next_check: 0,
            settings: store::read_settings(dir),
            auto: None,
            dl: Dl::Idle,
            way_back: Dl::Idle,
            seen: SeenRecord::default(),
            notes: BTreeMap::new(),
            now_asked: None,
            stop_gen: 0,
        }),
        wake: Notify::new(),
    };
    Arc::new(u)
}

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ai-update-{name}-{}-{}", std::process::id(), random_u64() % 100_000));
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn checks_come_hourly_and_sooner_after_a_failure() {
    let now = 1_795_000_123;
    let next = next_hour_slot(now, 7);
    assert_eq!(next, now - now % 3600 + 3600 + 7);
    for f in 1..=3 {
        let t = next_after_failure(now, f, 12_345);
        assert!((now + 300..=now + 900).contains(&t), "{f}");
    }
    assert_eq!(next_after_failure(now, 4, 9), next_hour_slot(now, 9));
}

#[test]
fn the_config_refuses_plain_http_and_odd_channels() {
    assert!(UpdateConfig::default().check().is_ok());
    let bad = UpdateConfig { url: "http://6529.io/ai/releases.json".into(), ..UpdateConfig::default() };
    assert!(bad.check().is_err());
    let e2e = UpdateConfig { channel: Some("e2e".into()), ..UpdateConfig::default() };
    assert!(e2e.check().is_err(), "a channel is lowercase letters");
    let e2e = UpdateConfig { channel: Some("endtoend".into()), ..UpdateConfig::default() };
    assert!(e2e.check().is_ok());
}

#[tokio::test]
async fn a_good_list_is_kept_and_a_lower_or_forged_one_refused() {
    let server = Server::default();
    let port = server.start().await;
    let dir = tmp("check");
    let u = updates(port, &dir, Here::default());
    let json = cosign(&feed(100, env!("CARGO_PKG_VERSION"), ("f", b"x")).canonical());
    let sig = sign(&SECRET, &json);
    server.set("/ai/releases.json", vec![ok(&json, Some("p1"))]);
    server.set("/ai/releases.json.sig", vec![ok(&sig, Some("p1"))]);
    u.check_once().await.unwrap();
    assert_eq!(u.lock().held.as_ref().unwrap().feed.sequence, 100);
    let kept = std::fs::read(store::envelope_path(&dir)).unwrap();
    let stored = ai_releases::Held::from_envelope(&kept, test_trust()).unwrap();
    assert_eq!(stored.feed.sequence, 100);

    // A fresh signature of the same list is fine. Changing the file
    // requires a new sequence, even with both signatures.
    u.take(verified(&stored.feed.canonical())).unwrap();
    let conflict = verified(&feed(100, env!("CARGO_PKG_VERSION"), ("f", b"y")).canonical());
    assert!(u.take(conflict).unwrap_err().contains("same sequence"));
    assert_eq!(std::fs::read(store::envelope_path(&dir)).unwrap(), kept);

    // A lower sequence: refused, the held list stays.
    let old = cosign(&feed(99, env!("CARGO_PKG_VERSION"), ("f", b"x")).canonical());
    server.set("/ai/releases.json", vec![ok(&old, None)]);
    server.set("/ai/releases.json.sig", vec![ok(&sign(&SECRET, &old), None)]);
    let e = u.check_once().await.unwrap_err();
    assert!(e.contains("older than the one 6529 AI holds"), "{e}");
    assert_eq!(u.lock().held.as_ref().unwrap().feed.sequence, 100);

    // A bad signature, and a key 6529 AI doesn't trust.
    let newer = cosign(&feed(101, env!("CARGO_PKG_VERSION"), ("f", b"x")).canonical());
    server.set("/ai/releases.json", vec![ok(&newer, None)]);
    server.set("/ai/releases.json.sig", vec![ok(&sig, None)]);
    assert!(u.check_once().await.unwrap_err().contains("its signature is not 6529's"));
    server.set("/ai/releases.json.sig", vec![ok(&sign(&[0x77; 32], &newer), None)]);
    assert!(u.check_once().await.unwrap_err().contains("a key this release does not know"));
    assert_eq!(u.lock().held.as_ref().unwrap().feed.sequence, 100);
    // The service keeps the list it held across a restart.
    let again = updates(port, &dir, Here::default());
    again.load_held();
    assert_eq!(again.lock().held.as_ref().unwrap().feed.sequence, 100);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A list without a valid post-quantum co-signature is refused like any
/// list that doesn't verify (docs/updates.md, section 3.5): none, one that
/// doesn't verify, one by a key this release doesn't know, one that can't be
/// read. The list held stays, and a later co-signed list is taken.
#[tokio::test]
async fn a_list_without_a_valid_co_signature_is_refused_and_a_later_co_signed_one_taken() {
    let server = Server::default();
    let port = server.start().await;
    let dir = tmp("pq");
    let u = updates(port, &dir, Here::default());
    let serve = |json: &[u8]| {
        server.set("/ai/releases.json", vec![ok(json, None)]);
        server.set("/ai/releases.json.sig", vec![ok(&sign(&SECRET, json), None)]);
    };
    let first = cosign(&feed(100, env!("CARGO_PKG_VERSION"), ("f", b"x")).canonical());
    serve(&first);
    u.check_once().await.unwrap();
    assert_eq!(u.lock().held.as_ref().unwrap().feed.sequence, 100);

    let body = feed(101, env!("CARGO_PKG_VERSION"), ("f", b"x")).canonical();
    let changed = String::from_utf8(cosign(&body)).unwrap().replacen("\"sequence\":101", "\"sequence\":102", 1);
    let refused = [
        (body.clone(), "it carries no post-quantum co-signature, which this release requires"),
        (changed.into_bytes(), "does not verify"),
        (with_member(&body, &entry_by(&[0x77; 32], &body)), "by a key this release does not know"),
        (with_member(&body, ""), "cannot be read"),
    ];
    for (json, why) in &refused {
        serve(json);
        let e = u.check_once().await.unwrap_err();
        assert!(e.contains(*why), "{e}");
        assert_eq!(u.lock().held.as_ref().unwrap().feed.sequence, 100);
        let kept = std::fs::read(store::envelope_path(&dir)).unwrap();
        assert_eq!(ai_releases::Held::from_envelope(&kept, test_trust()).unwrap().json, first);
    }

    // A later list, co-signed: taken, kept, and held again after a restart.
    let later = cosign(&body);
    serve(&later);
    u.check_once().await.unwrap();
    assert_eq!(u.lock().held.as_ref().unwrap().feed.sequence, 101);
    let kept = std::fs::read(store::envelope_path(&dir)).unwrap();
    assert_eq!(ai_releases::Held::from_envelope(&kept, test_trust()).unwrap().json, later);
    let again = updates(port, &dir, Here::default());
    again.load_held();
    assert_eq!(again.lock().held.as_ref().unwrap().json, later);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A list kept before co-signing began, with the ECDSA signature alone, isn't
/// held at start, quietly: no error shows, as before the first check
/// (docs/updates.md, section 3.5). The next co-signed list is taken.
#[tokio::test]
async fn a_kept_list_without_a_co_signature_is_not_held_at_start() {
    let dir = tmp("pq-start");
    let body = feed(100, env!("CARGO_PKG_VERSION"), ("f", b"x")).canonical();
    let unsigned = ai_releases::envelope::encode(&body, &sign(&SECRET, &body));
    store::write_atomic(&store::envelope_path(&dir), &unsigned).unwrap();
    let u = updates(9, &dir, Here::default());
    u.load_held();
    {
        let st = u.lock();
        assert!(st.held.is_none());
        assert_eq!(st.error, None);
    }
    u.take(verified(&feed(101, env!("CARGO_PKG_VERSION"), ("f", b"x")).canonical())).unwrap();
    assert_eq!(u.lock().held.as_ref().unwrap().feed.sequence, 101);
    let kept = std::fs::read(store::envelope_path(&dir)).unwrap();
    assert_eq!(ai_releases::Held::from_envelope(&kept, test_trust()).unwrap().feed.sequence, 101);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn the_service_refuses_a_future_list_on_fetch_and_restart() {
    let dir = tmp("future-list");
    let u = updates(9, &dir, Here::default());
    let mut list = feed(50, env!("CARGO_PKG_VERSION"), ("f", b"x"));
    list.published = ai_releases::time::format_utc(now_unix() + 3600);
    let h = verified(&list.canonical());
    assert_eq!(u.take(h.clone()).unwrap_err(), words::LIST_IN_FUTURE);
    store::write_atomic(&store::envelope_path(&dir), &h.envelope()).unwrap();
    u.load_held();
    assert!(u.lock().held.is_none());
    u.take(verified(&feed(10, env!("CARGO_PKG_VERSION"), ("f", b"x")).canonical())).unwrap();
    assert_eq!(u.lock().held.as_ref().unwrap().feed.sequence, 10);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_mixed_pair_is_fetched_again_and_never_refused() {
    let server = Server::default();
    let port = server.start().await;
    let dir = tmp("pair");
    let u = updates(port, &dir, Here::default());
    let json = cosign(&feed(200, env!("CARGO_PKG_VERSION"), ("f", b"x")).canonical());
    let sig = sign(&SECRET, &json);
    // The first pair came from two publishes; the second is whole.
    server.set("/ai/releases.json", vec![ok(&json, Some("new")), ok(&json, Some("new"))]);
    server.set("/ai/releases.json.sig", vec![ok(b"{\"old\":1}", Some("old")), ok(&sig, Some("new"))]);
    u.check_once().await.unwrap();
    assert_eq!(u.lock().held.as_ref().unwrap().feed.sequence, 200);
    // Mixed three times: "being published", with no refusal.
    server.set("/ai/releases.json", vec![ok(&json, Some("a"))]);
    server.set("/ai/releases.json.sig", vec![ok(&sig, Some("b"))]);
    let e = u.check_once().await.unwrap_err();
    assert!(e.contains("being published"), "{e}");
    // Too large: refused before reading on.
    server.set("/ai/releases.json", vec![ok(&vec![b' '; ai_releases::MAX_FEED_BYTES + 1], None)]);
    assert!(u.check_once().await.unwrap_err().contains("larger than"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_download_resumes_and_is_kept_only_when_it_matches() {
    let server = Server::default();
    let port = server.start().await;
    let dir = tmp("download");
    let here = Here {
        install: Some(ai_releases::records::Install::Windows),
        deb: None,
        blocked: None,
        updater_dir: Some(dir.join("updater")),
    };
    let u = updates(port, &dir, here);
    let body: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
    let name = "6529-ai-9.9.9-windows-x64-setup.exe";
    let json = feed(300, "9.9.9", (name, &body)).canonical();
    u.take(verified(&json)).unwrap();
    let (t, urgent) = u.target().unwrap();
    assert_eq!((t.name.as_str(), urgent), (name, false));
    // The first answer breaks off; the second resumes with a range.
    let path = format!("/ai/download/9.9.9/{name}");
    server.set(
        &path,
        vec![Canned { status: 200, headers: vec![], body: body.clone(), cut_at: Some(70_000) }, ok(&body, None)],
    );
    u.start_download(t.clone(), download::Purpose::Update);
    for _ in 0..200 {
        if matches!(u.dl_view(), Dl::Ready { .. } | Dl::Failed { .. }) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(u.dl_view(), Dl::Ready { version: "9.9.9".into() });
    let ranges = server.ranges.lock().unwrap().clone();
    assert!(
        ranges.iter().any(|r| r.as_deref().is_some_and(|r| r.starts_with("bytes=") && r != "bytes=0-")),
        "{ranges:?}"
    );
    let ready: ai_releases::records::Ready = store::read_json(&store::ready_path(&dir)).unwrap();
    assert_eq!((ready.name.as_str(), ready.size, ready.now), (name, body.len() as u64, false));
    assert_eq!(std::fs::read(store::download_dir(&dir).join(name)).unwrap(), body);
    // Ready: the next rounds neither read the file again nor fetch it.
    let hits = server.hits.load(Ordering::SeqCst);
    let mut marked = body.clone();
    marked[0] ^= 1;
    std::fs::write(store::download_dir(&dir).join(name), &marked).unwrap();
    u.start_download(t.clone(), download::Purpose::Update);
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert_eq!(u.dl_view(), Dl::Ready { version: "9.9.9".into() });
    assert_eq!(server.hits.load(Ordering::SeqCst), hits);
    assert_eq!(std::fs::read(store::download_dir(&dir).join(name)).unwrap(), marked);
    std::fs::write(store::download_dir(&dir).join(name), &body).unwrap();

    // A file that doesn't match the list twice is removed, and fails.
    let dir2 = tmp("download-bad");
    let u2 = updates(port, &dir2, Here { updater_dir: None, ..u.here.clone() });
    u2.take(verified(&json)).unwrap();
    let mut wrong = body.clone();
    wrong[5] ^= 1;
    server.set(&path, vec![ok(&wrong, None)]);
    u2.start_download(t, download::Purpose::Update);
    for _ in 0..200 {
        if matches!(u2.dl_view(), Dl::Ready { .. } | Dl::Failed { .. }) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    match u2.dl_view() {
        Dl::Failed { why, .. } => assert!(why.contains("didn't match the list twice"), "{why}"),
        other => panic!("{other:?}"),
    }
    assert!(!store::download_dir(&dir2).join(name).exists());
    assert!(!store::ready_path(&dir2).exists());
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&dir2);
}

#[tokio::test]
async fn a_list_naming_another_file_counts_the_failures_again() {
    let dir = tmp("refile");
    let here =
        Here { install: Some(ai_releases::records::Install::Windows), deb: None, blocked: None, updater_dir: None };
    let u = updates(1, &dir, here);
    let name = "6529-ai-9.9.9-windows-x64-setup.exe";
    let hold = |seq: u64, body: &[u8]| {
        let json = feed(seq, "9.9.9", (name, body)).canonical();
        u.take(verified(&json)).unwrap();
    };
    hold(400, b"one");
    let later = now_unix() + 86_400;
    u.lock().auto = Some(AutoRecord {
        version: "9.9.9".into(),
        sha256: ai_releases::sha256_hex(b"one"),
        first_seen: 1,
        download_at: later,
        failures: 2,
        retry_at: later,
        failed: Some("6529-ai-9.9.9-windows-x64-setup.exe didn't match the list twice".into()),
    });
    // The same file: the failure stands, and nothing downloads.
    u.auto_tick();
    assert!(u.lock().auto.as_ref().unwrap().failed.is_some());
    assert_eq!(u.dl_view(), Dl::Idle);
    // A list naming another file for 9.9.9: its download may come.
    hold(401, b"two");
    u.auto_tick();
    let r = u.lock().auto.clone().unwrap();
    assert_eq!((r.failed, r.failures, r.retry_at), (None, 0, 0));
    assert_eq!(r.sha256, ai_releases::sha256_hex(b"two"));
    assert_eq!(r.download_at, later, "the wait drawn before stays");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn the_releases_own_file_comes_only_while_it_is_the_newest() {
    let server = Server::default();
    let port = server.start().await;
    let windows =
        || Here { install: Some(ai_releases::records::Install::Windows), deb: None, blocked: None, updater_dir: None };
    let v = env!("CARGO_PKG_VERSION");
    let name = format!("6529-ai-{v}-windows-x64-setup.exe");
    let body: Vec<u8> = (0..50_000u32).map(|i| (i % 253) as u8).collect();
    server.set(&format!("/ai/download/{v}/{name}"), vec![ok(&body, None)]);
    let noon = ai_releases::time::parse_utc("2026-11-17T12:00:00Z").unwrap();
    let plan_of = |dir: &std::path::Path| store::read_json::<store::WayBackPlan>(&store::way_back_plan_path(dir));
    let hold = |u: &Arc<Updates>, json: Vec<u8>| {
        u.take(verified(&json)).unwrap();
    };
    // The newest in the list held: a time within 6 hours, then the download.
    let dir = tmp("wayback-newest");
    let u = updates(port, &dir, windows());
    hold(&u, feed(600, v, (&name, &body)).canonical());
    u.way_back_tick(noon);
    let plan = plan_of(&dir).unwrap();
    assert_eq!((plan.version.as_str(), plan.sha256.clone()), (v, ai_releases::sha256_hex(&body)));
    assert!((noon..=noon + WAY_BACK_SPREAD_SECS).contains(&plan.at), "{plan:?}");
    let at = noon + 100;
    store::write_json(&store::way_back_plan_path(&dir), &store::WayBackPlan { at, ..plan }).unwrap();
    u.way_back_tick(at - 1);
    assert_eq!(server.hits.load(Ordering::SeqCst), 0, "not before its time");
    u.way_back_tick(at);
    for _ in 0..200 {
        if store::way_back_dir(&dir).join("way-back.json").exists() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(std::fs::read(store::way_back_dir(&dir).join(&name)).unwrap(), body);
    let _ = std::fs::remove_dir_all(&dir);

    // A newer release listed before its time: the file never comes, so the
    // updater has no way back to this release.
    let dir = tmp("wayback-overtaken");
    let hits = server.hits.load(Ordering::SeqCst);
    let u = updates(port, &dir, windows());
    hold(&u, feed(700, v, (&name, &body)).canonical());
    u.way_back_tick(noon);
    let plan = plan_of(&dir).unwrap();
    let mut newer = feed(701, "9.9.9", ("6529-ai-9.9.9-windows-x64-setup.exe", b"new"));
    newer.releases[1].files =
        vec![ReleaseFile { name: name.clone(), size: body.len() as u64, sha256: ai_releases::sha256_hex(&body) }];
    hold(&u, newer.canonical());
    u.way_back_tick(plan.at + WAY_BACK_SPREAD_SECS);
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert_eq!(server.hits.load(Ordering::SeqCst), hits);
    assert!(!store::way_back_dir(&dir).join("way-back.json").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_download_of_another_file_is_not_ready() {
    let dir = tmp("ready-other");
    let here =
        Here { install: Some(ai_releases::records::Install::Windows), deb: None, blocked: None, updater_dir: None };
    let u = updates(1, &dir, here);
    let name = "6529-ai-9.9.9-windows-x64-setup.exe";
    let json = feed(800, "9.9.9", (name, b"signed")).canonical();
    u.take(verified(&json)).unwrap();
    let mut ready = ai_releases::records::Ready {
        format: 1,
        version: "9.9.9".into(),
        name: name.into(),
        size: 8,
        sha256: ai_releases::sha256_hex(b"unsigned"),
        now: false,
        now_at: 0,
    };
    // Kept from a list that named another file for 9.9.9.
    u.lock().dl = Dl::Ready { version: ready.version.clone() };
    store::write_json(&store::ready_path(&dir), &ready).unwrap();
    let v = view::compose(&u);
    assert!(!v.headline.contains("ready to install"), "{}", v.headline);
    assert_ne!(v.auto.unwrap().state, "READY");
    // The file the list names: ready.
    std::fs::create_dir_all(store::download_dir(&dir)).unwrap();
    std::fs::write(store::download_dir(&dir).join(name), b"signed").unwrap();
    ready.size = 6;
    ready.sha256 = ai_releases::sha256_hex(b"signed");
    store::write_json(&store::ready_path(&dir), &ready).unwrap();
    let v = view::compose(&u);
    assert!(v.headline.starts_with("9.9.9 is ready to install."), "{}", v.headline);
    assert_eq!(v.auto.unwrap().state, "READY");
    std::fs::remove_file(store::download_dir(&dir).join(name)).unwrap();
    let v = view::compose(&u);
    assert!(!v.headline.contains("ready to install"));
    assert_ne!(v.auto.unwrap().state, "READY");
    // A file for a different platform is still in the list, on disk,
    // and recorded as complete, but this computer cannot install it.
    let mut list = feed(801, "9.9.9", (name, b"signed"));
    ready.name = "6529-ai_9.9.9_amd64.deb".into();
    list.releases[0].files.push(ReleaseFile {
        name: ready.name.clone(),
        size: ready.size,
        sha256: ready.sha256.clone(),
    });
    u.take(verified(&list.canonical())).unwrap();
    std::fs::write(store::download_dir(&dir).join(&ready.name), b"signed").unwrap();
    store::write_json(&store::ready_path(&dir), &ready).unwrap();
    let v = view::compose(&u);
    assert!(!v.headline.contains("ready to install"));
    assert_ne!(v.auto.unwrap().state, "READY");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_download_no_longer_to_install_is_removed() {
    let dir = tmp("leftover");
    let here =
        Here { install: Some(ai_releases::records::Install::Windows), deb: None, blocked: None, updater_dir: None };
    let u = updates(1, &dir, here);
    let name = "6529-ai-9.9.9-windows-x64-setup.exe";
    let ready = ai_releases::records::Ready {
        format: 1,
        version: "9.9.9".into(),
        name: name.into(),
        size: 3,
        sha256: ai_releases::sha256_hex(b"one"),
        now: false,
        now_at: 0,
    };
    std::fs::create_dir_all(store::download_dir(&dir)).unwrap();
    std::fs::write(store::download_dir(&dir).join(name), b"one").unwrap();
    store::write_json(&store::ready_path(&dir), &ready).unwrap();
    // No list held yet, as at a start: the download stays.
    u.auto_tick();
    assert!(store::ready_path(&dir).exists());
    // A list that no longer offers 9.9.9: it goes.
    let json = feed(500, env!("CARGO_PKG_VERSION"), ("f", b"x")).canonical();
    u.take(verified(&json)).unwrap();
    u.auto_tick();
    assert!(!store::ready_path(&dir).exists());
    assert!(!store::download_dir(&dir).join(name).exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn admission_acknowledges_the_lock_before_reporting_active_requests() {
    let dir = tmp("drain");
    let path = dir.join("shown").join(records::ADMISSION_LOCK);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let u = updates(1, &dir, Here { updater_dir: Some(dir.clone()), ..Default::default() });
    let activity = u.engines.activity();
    let work = activity.try_begin().unwrap();
    assert!(!u.gap().draining, "no file");
    let owner = std::fs::File::create(&path).unwrap();
    assert!(!u.gap().draining, "an unlocked file cannot pause requests");
    owner.try_lock().unwrap();
    assert!(!u.gap_now().draining, "rendering a view cannot request a pause");
    let reply = u.gap();
    assert!(reply.draining);
    assert_eq!(reply.gap, GapKind::Busy);
    drop(work);
    assert!(activity.try_begin().is_none());
    assert_eq!(activity.in_flight(), 0);
    assert_eq!(u.gap().gap, GapKind::Idle);
    assert!(u.gap().draining);
    drop(owner);
    assert!(activity.try_begin().is_some(), "no further updater call is required");
    assert!(!u.gap().draining);
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn the_gap_follows_the_requests_in_flight() {
    let dir = tmp("gap");
    let u = updates(1, &dir, Here::default());
    assert_eq!(u.gap_now().gap, GapKind::Safe);
    let a = u.engines.activity();
    let g = a.try_begin().unwrap();
    let gap = u.gap_now();
    assert_eq!((gap.gap, gap.version.as_str()), (GapKind::Busy, env!("CARGO_PKG_VERSION")));
    drop(g);
    assert_eq!(u.gap_now().gap, GapKind::Idle, "a request started within 5 minutes");
    let _ = a.begin_at(now_unix() - 301);
    assert_eq!(u.gap_now().gap, GapKind::Idle, "the latest start counts");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn update_now_applies_only_to_the_chosen_file_while_both_switches_are_on() {
    use ai_releases::records::{DebPackage, Install};
    let dir = tmp("update-now");
    let here = Here { install: Some(Install::Deb), deb: Some(DebPackage::CudaArm64), ..Default::default() };
    let server = Server::default();
    let u = updates(server.start().await, &dir, here);
    let name = "6529-ai-cuda_9.9.9_arm64.deb";
    let hold = |seq, bytes: &[u8]| u.take(verified(&feed(seq, "9.9.9", (name, bytes)).canonical())).unwrap();
    hold(1, b"first");
    u.set(None, Some(false)).unwrap();
    assert_eq!(u.update_now().unwrap_err(), words::AUTO_OFF);
    u.set(Some(false), Some(true)).unwrap();
    assert_eq!(u.update_now().unwrap_err(), words::CHECK_OFF);
    assert!(u.lock().now_asked.is_none());
    u.set(Some(true), Some(true)).unwrap();
    u.update_now().unwrap();
    assert!(u.lock().now_asked.is_some());
    hold(2, b"other");
    u.auto_tick();
    assert!(u.lock().now_asked.is_none());
    assert_eq!(u.dl_view(), Dl::Idle);
    assert!(!store::now_mark(&dir).exists());

    let t = u.target().unwrap().0;
    std::fs::create_dir_all(store::download_dir(&dir)).unwrap();
    std::fs::write(store::download_dir(&dir).join(name), b"other").unwrap();
    let r = Ready {
        format: records::RECORD_FORMAT,
        version: t.version,
        name: t.name,
        size: t.size,
        sha256: t.sha256,
        now: false,
        now_at: 0,
    };
    store::write_json(&store::ready_path(&dir), &r).unwrap();
    server.set(&format!("/ai/download/9.9.9/{name}"), vec![ok(b"other", None)]);
    // A failed write must leave the request pending for the next check.
    let blocked = store::ready_path(&dir).with_extension("json.new");
    std::fs::create_dir(&blocked).unwrap();
    u.update_now().unwrap();
    u.auto_tick();
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while matches!(u.dl_view(), Dl::Downloading { .. }) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(matches!(u.dl_view(), Dl::Ready { .. }));
    assert!(u.lock().now_asked.is_some());
    assert!(!store::read_json::<Ready>(&store::ready_path(&dir)).unwrap().now);
    assert!(!store::now_mark(&dir).exists());
    std::fs::remove_dir(blocked).unwrap();
    for damaged in [false, true] {
        if damaged {
            std::fs::remove_file(store::now_mark(&dir)).unwrap();
            std::fs::write(store::download_dir(&dir).join(name), b"wrong").unwrap();
            u.update_now().unwrap();
        }
        u.auto_tick();
        for _ in 0..200 {
            if store::now_mark(&dir).exists() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert!(u.lock().now_asked.is_none());
        assert!(store::now_mark(&dir).exists());
        assert!(store::read_json::<Ready>(&store::ready_path(&dir)).unwrap().now);
        assert_eq!(std::fs::read(store::download_dir(&dir).join(name)).unwrap(), b"other");
        assert_eq!(server.hits.load(Ordering::SeqCst), usize::from(damaged));
    }
    u.set(None, Some(false)).unwrap();
    u.set(None, Some(true)).unwrap();
    let r = store::read_json::<Ready>(&store::ready_path(&dir)).unwrap();
    assert_eq!((r.now, r.now_at), (false, 0));
    let mut old = feed(3, "9.9.9", (name, b"other"));
    old.published = ai_releases::time::format_utc(now_unix() - records::FRESH_SECS - 1);
    u.take(verified(&old.canonical())).unwrap();
    assert_eq!(u.update_now().unwrap_err(), words::LIST_TOO_OLD);
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn unreadable_ready_record_keeps_updates_disabled() {
    let dir = tmp("bad-ready");
    let u = updates(1, &dir, Here::default());
    let path = store::ready_path(&dir);
    u.set(None, Some(false)).unwrap();
    store::write_atomic(&path, b"{").unwrap();
    assert!(u.set(None, Some(true)).is_err());
    assert_eq!(store::read_settings(&dir).unwrap().auto, Some(false));
    assert_eq!(std::fs::read(&path).unwrap(), b"{");
    std::fs::remove_file(path).unwrap();
    u.set(None, Some(true)).unwrap();
    assert_eq!(store::read_settings(&dir).unwrap().auto, Some(true));
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn unreadable_choices_pause_checks_and_remain_intact() {
    let dir = tmp("bad-settings");
    let path = store::settings_path(&dir);
    std::fs::write(&path, "{").unwrap();
    let start = || {
        Updates::new(
            dir.clone(),
            UpdateConfig::default(),
            Here::default(),
            http::Route::LocalPlain,
            ai_engines::Engines::new(ai_engines::SupervisorOptions::default()).unwrap(),
            ai_api::Offers::new(),
        )
        .unwrap()
    };
    let u = start();
    assert_eq!(u.switches(), (false, false));
    let page = view::compose(&u);
    assert_eq!(page.error.as_deref(), Some(records::SETTINGS_ERROR));
    assert!(u.set(Some(true), Some(true)).is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "{");
    std::fs::write(&path, r#"{"auto":false}"#).unwrap();
    let restored = start();
    assert_eq!(restored.switches(), (true, false));
    restored.set(None, Some(true)).unwrap();
    assert_eq!(restored.switches(), (true, true));
    std::fs::write(&path, r#"{"check":"bad"}"#).unwrap();
    assert!(restored.set(None, Some(false)).is_err());
    assert_eq!(restored.switches(), (false, false));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), r#"{"check":"bad"}"#);
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn the_switches_persist_and_turning_auto_off_stops_a_download() {
    let dir = tmp("switch");
    let u = updates(1, &dir, Here::default());
    assert_eq!(u.switches(), (true, true));
    u.set(None, Some(false)).unwrap();
    assert_eq!(u.switches(), (true, false));
    let kept: Settings = store::read_json(&store::settings_path(&dir)).unwrap();
    assert_eq!(kept.auto, Some(false));
    {
        let mut st = u.lock();
        st.dl = Dl::Downloading { version: "v".into(), done: 1, size: 2, rate: 0, eta_unix: None };
    }
    let gen = u.lock().stop_gen;
    u.stop_downloads("test");
    assert_eq!(u.lock().stop_gen, gen + 1);
    let _ = std::fs::remove_dir_all(&dir);
}
