//! Records: one JSON line per request, in an append-only file per session,
//! chained by SHA-256 so one hash commits to all of them. Signed receipts,
//! which would carry that hash, are not built.
//!
//! Each line carries `prev`, the SHA-256 of the line before it (64 zeros
//! for the first). The session's head is the SHA-256 of its last line, so
//! changing, dropping or reordering any line changes the head.

use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::lock;

pub const GENESIS: &str = "0000000000000000000000000000000000000000000000000000000000000000";

/// One request through the proxy, as the session's file holds it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
// TypeScript has a Record type of its own.
#[cfg_attr(feature = "ts", ts(rename = "EgressRecord"))]
pub struct Record {
    /// Position in the session's file, from 0.
    pub seq: u64,
    /// SHA-256 of the previous line, hex.
    pub prev: String,
    pub session: String,
    /// When the request reached the proxy, Unix milliseconds.
    pub time_ms: u64,
    pub method: String,
    pub host: String,
    pub port: u16,
    /// Path and query for plain HTTP, and for HTTPS the proxy read under
    /// TLS recording; a replay needs them. Absent for CONNECT.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// The credential route the request named, if it named one. Its `path`
    /// is the path the API got, without the secret when the route puts it
    /// in the query.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route: Option<String>,
    /// SHA-256 of the header value, or of the `name=value` query pair, that
    /// carried the route's secret, once the proxy sent it. The secret
    /// itself is never recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential_sha256: Option<String>,
    /// What the proxy did with TLS, for a client with TLS recording on.
    /// Absent for plain HTTP, and for every record of a client with it off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tls: Option<TlsHandling>,
    /// Why a CONNECT under TLS recording went through unread, or was
    /// refused or cut unread.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tls_reason: Option<String>,
    /// The internet access provider whose proxy the connection left
    /// through, by peer ID, when the session's policy names one. That
    /// proxy keeps its own record of the connection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub egress_provider: Option<String>,
    /// The status the proxy gave the client: the upstream's for a request
    /// it read, 200 for an opened tunnel, or the proxy's own refusal or
    /// failure.
    pub status: u16,
    /// Body or tunnel bytes from the client to the upstream. For a CONNECT
    /// the proxy read, the TLS bytes between the client and the proxy.
    pub bytes_up: u64,
    /// Body or tunnel bytes from the upstream to the client.
    pub bytes_down: u64,
    pub duration_ms: u64,
    /// SHA-256 of the request body bytes that passed, for a request the
    /// proxy read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_sha256: Option<String>,
    /// True when both bodies are in the content-addressed folder under
    /// their hashes.
    #[serde(default)]
    pub bodies_kept: bool,
    /// True when the request's body is in that folder, whatever became of
    /// the response's; left out when false. A reopened log counts each
    /// kept body against the session's allowance by these two.
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "ts", ts(skip))]
    pub request_kept: bool,
    /// True when the response's body is in that folder.
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "ts", ts(skip))]
    pub response_kept: bool,
    /// Why the proxy refused the request, if it did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused: Option<String>,
    /// Why a transfer stopped before its end, if it did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cut: Option<String>,
}

/// What the proxy did with a client's TLS under TLS recording.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "lowercase")]
pub enum TlsHandling {
    /// The proxy ended the client's TLS and read what went through: on a
    /// CONNECT, and on each request inside it.
    Recorded,
    /// The proxy passed the CONNECT's bytes through unread, as a tunnel.
    Tunneled,
}

/// The head of a records file: how many records, and the last line's hash.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct RecordsHead {
    pub records: u64,
    pub sha256: String,
}

impl RecordsHead {
    pub fn empty() -> Self {
        RecordsHead { records: 0, sha256: GENESIS.to_string() }
    }
}

#[derive(Debug)]
pub enum VerifyError {
    Io(io::Error),
    /// A line that isn't a record, or breaks the chain. `line` counts from 1.
    Broken {
        line: u64,
        why: String,
    },
}

impl fmt::Display for VerifyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            VerifyError::Io(e) => write!(f, "can't read the records: {e}"),
            VerifyError::Broken { line, why } => write!(f, "records broken at line {line}: {why}"),
        }
    }
}

impl std::error::Error for VerifyError {}

impl From<io::Error> for VerifyError {
    fn from(e: io::Error) -> Self {
        VerifyError::Io(e)
    }
}

fn is_false(b: &bool) -> bool {
    !*b
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

pub fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(DIGITS[(b >> 4) as usize] as char);
        s.push(DIGITS[(b & 15) as usize] as char);
    }
    s
}

/// Checks a session's file line by line and returns its head.
pub fn verify_log(path: &Path) -> Result<RecordsHead, VerifyError> {
    let file = match File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(RecordsHead::empty()),
        Err(e) => return Err(e.into()),
    };
    let (head, _, _) = scan(BufReader::new(file), false)?;
    Ok(head)
}

/// Reads complete lines and checks the chain. With `allow_torn_tail`, a
/// last line without its newline is skipped, and the returned length says
/// where the good part ends. Also returns the bytes of the bodies the
/// records say were kept.
fn scan(mut reader: impl BufRead, allow_torn_tail: bool) -> Result<(RecordsHead, u64, u64), VerifyError> {
    let mut head = RecordsHead::empty();
    let mut good_len = 0u64;
    let mut kept = 0u64;
    let mut buf = Vec::new();
    loop {
        buf.clear();
        let n = reader.read_until(b'\n', &mut buf)?;
        if n == 0 {
            break;
        }
        let line_no = head.records + 1;
        if buf.last() != Some(&b'\n') {
            if allow_torn_tail {
                break;
            }
            return Err(VerifyError::Broken { line: line_no, why: "no newline at the end".into() });
        }
        let line = &buf[..buf.len() - 1];
        let rec: Record = serde_json::from_slice(line)
            .map_err(|e| VerifyError::Broken { line: line_no, why: format!("not a record: {e}") })?;
        if rec.seq != head.records {
            return Err(VerifyError::Broken {
                line: line_no,
                why: format!("seq {} where {} was due", rec.seq, head.records),
            });
        }
        if rec.prev != head.sha256 {
            return Err(VerifyError::Broken { line: line_no, why: "prev doesn't match the line before".into() });
        }
        head = RecordsHead { records: head.records + 1, sha256: sha256_hex(line) };
        good_len += n as u64;
        // A record from before the two flags says only whether both were.
        if rec.bodies_kept || rec.request_kept {
            kept = kept.saturating_add(rec.bytes_up);
        }
        if rec.bodies_kept || rec.response_kept {
            kept = kept.saturating_add(rec.bytes_down);
        }
    }
    Ok((head, good_len, kept))
}

/// One session's append-only file.
#[derive(Debug)]
pub struct SessionLog {
    path: PathBuf,
    state: Mutex<LogState>,
    /// Set when a write fails; the proxy then refuses the session's
    /// traffic, since traffic without records can't be audited.
    failed: AtomicBool,
    /// Lines written since open; tests and status pages read it.
    written: AtomicU64,
    /// The file's size in bytes.
    bytes: AtomicU64,
    /// The bytes of the session's bodies the proxy kept, as its records
    /// say, and those being kept now.
    kept: AtomicU64,
    /// Set once a body would have passed the session's limit on kept bytes.
    kept_full: AtomicBool,
}

#[derive(Debug)]
struct LogState {
    file: File,
    head: RecordsHead,
}

impl SessionLog {
    /// Opens or creates the file. An existing file is checked and its chain
    /// continued. A torn last line, from a crash mid-write, was never part
    /// of any head anyone saw, so it is cut off.
    pub fn open(path: &Path) -> Result<SessionLog, VerifyError> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let mut file = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(path)?;
        let (head, good_len, kept) = scan(BufReader::new(&mut file), true)?;
        if file.metadata()?.len() != good_len {
            file.set_len(good_len)?;
        }
        drop(file);
        let file = OpenOptions::new().append(true).open(path)?;
        Ok(SessionLog {
            path: path.to_path_buf(),
            state: Mutex::new(LogState { file, head }),
            failed: AtomicBool::new(false),
            written: AtomicU64::new(0),
            bytes: AtomicU64::new(good_len),
            kept: AtomicU64::new(kept),
            kept_full: AtomicBool::new(false),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn head(&self) -> RecordsHead {
        lock(&self.state).head.clone()
    }

    pub fn is_failed(&self) -> bool {
        self.failed.load(Ordering::Relaxed)
    }

    pub fn written(&self) -> u64 {
        self.written.load(Ordering::Relaxed)
    }

    /// The file's size in bytes.
    pub fn bytes(&self) -> u64 {
        self.bytes.load(Ordering::Relaxed)
    }

    /// Whether the file has reached `limit` bytes, past which the proxy
    /// takes no more of the session's requests.
    pub fn full(&self, limit: u64) -> bool {
        self.bytes() >= limit
    }

    /// The bytes of the session's kept bodies, those being kept included.
    pub fn kept_bytes(&self) -> u64 {
        self.kept.load(Ordering::Relaxed)
    }

    /// Counts `n` more bytes of kept body, unless that would pass `limit`.
    /// Once it would, [`SessionLog::kept_full`] says so from then on.
    pub(crate) fn reserve_kept(&self, n: u64, limit: u64) -> bool {
        let ok = self
            .kept
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |k| k.checked_add(n).filter(|&total| total <= limit))
            .is_ok();
        if !ok {
            self.kept_full.store(true, Ordering::Relaxed);
        }
        ok
    }

    /// Whether a body has passed, or would have passed, the session's limit
    /// on kept bytes since the file was opened.
    pub fn kept_full(&self) -> bool {
        self.kept_full.load(Ordering::Relaxed)
    }

    /// Gives back bytes reserved for a body that wasn't kept after all.
    pub(crate) fn release_kept(&self, n: u64) {
        let _ = self.kept.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |k| Some(k.saturating_sub(n)));
    }

    /// Fills in `seq` and `prev`, writes the line, and moves the head.
    pub fn append(&self, mut rec: Record) -> io::Result<Record> {
        let mut st = lock(&self.state);
        rec.seq = st.head.records;
        rec.prev = st.head.sha256.clone();
        let line = serde_json::to_vec(&rec).map_err(io::Error::other)?;
        let mut out = Vec::with_capacity(line.len() + 1);
        out.extend_from_slice(&line);
        out.push(b'\n');
        // One write of the whole line, so a crash leaves at worst a torn
        // last line, which `open` cuts off.
        if let Err(e) = st.file.write_all(&out).and_then(|_| st.file.flush()) {
            self.failed.store(true, Ordering::Relaxed);
            return Err(e);
        }
        st.head = RecordsHead { records: st.head.records + 1, sha256: sha256_hex(&line) };
        self.written.fetch_add(1, Ordering::Relaxed);
        self.bytes.fetch_add(out.len() as u64, Ordering::Relaxed);
        Ok(rec)
    }

    /// Flushes the file to disk, for when the session ends and its head
    /// goes into the session record.
    pub fn sync(&self) -> io::Result<()> {
        lock(&self.state).file.sync_data()
    }
}

/// The content-addressed folder for kept bodies: `<dir>/<first two hex
/// digits>/<sha256>`, so no folder grows past 256 entries per level.
#[derive(Clone, Debug)]
pub struct BodyStore {
    dir: PathBuf,
}

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

impl BodyStore {
    pub fn new(dir: PathBuf) -> io::Result<BodyStore> {
        fs::create_dir_all(dir.join("tmp"))?;
        Ok(BodyStore { dir })
    }

    pub fn path_of(&self, sha256: &str) -> PathBuf {
        self.dir.join(&sha256[..2]).join(sha256)
    }

    pub fn get(&self, sha256: &str) -> io::Result<Vec<u8>> {
        if sha256.len() != 64 || !sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a SHA-256"));
        }
        fs::read(self.path_of(sha256))
    }

    pub(crate) fn begin(&self) -> io::Result<BodyWriter> {
        let n = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let tmp = self.dir.join("tmp").join(format!("{}-{n}", std::process::id()));
        let file = File::create(&tmp)?;
        Ok(BodyWriter { store: self.clone(), tmp, file: Some(file) })
    }
}

/// A body on its way into the store. Dropping it without `finish` removes
/// the temporary file.
#[derive(Debug)]
pub(crate) struct BodyWriter {
    store: BodyStore,
    tmp: PathBuf,
    file: Option<File>,
}

impl BodyWriter {
    pub(crate) fn write(&mut self, data: &[u8]) -> io::Result<()> {
        match self.file.as_mut() {
            Some(f) => f.write_all(data),
            None => Err(io::Error::other("body writer already closed")),
        }
    }

    pub(crate) fn finish(mut self, sha256: &str) -> io::Result<()> {
        if let Some(f) = self.file.take() {
            f.sync_data()?;
        }
        let dest = self.store.path_of(sha256);
        if dest.exists() {
            // Same hash, same bytes: the copy already there will do.
            let _ = fs::remove_file(&self.tmp);
            return Ok(());
        }
        fs::create_dir_all(dest.parent().unwrap_or(&self.store.dir))?;
        fs::rename(&self.tmp, &dest)
    }
}

impl Drop for BodyWriter {
    fn drop(&mut self) {
        if self.file.take().is_some() {
            let _ = fs::remove_file(&self.tmp);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A record's `prev` and a body's hash, against Python's hashlib.
    #[test]
    fn record_hashes_are_the_known_answers() {
        assert_eq!(sha256_hex(b""), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        assert_eq!(sha256_hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(
            sha256_hex(&vec![b'a'; 1_000_000]),
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
        );
    }

    fn temp_dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ai-egress-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn rec(method: &str) -> Record {
        Record {
            session: "s1".into(),
            method: method.into(),
            host: "example.com".into(),
            port: 80,
            ..Record::default()
        }
    }

    #[test]
    fn chain_links_each_line_to_the_one_before() {
        let dir = temp_dir("chain");
        let path = dir.join("s1.jsonl");
        let log = SessionLog::open(&path).unwrap();
        let a = log.append(rec("GET")).unwrap();
        let b = log.append(rec("POST")).unwrap();
        assert_eq!(a.prev, GENESIS);
        assert_eq!(b.seq, 1);
        let text = fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(b.prev, sha256_hex(lines[0].as_bytes()));
        let head = verify_log(&path).unwrap();
        assert_eq!(head, RecordsHead { records: 2, sha256: sha256_hex(lines[1].as_bytes()) });
        assert_eq!(head, log.head());
    }

    #[test]
    fn reopening_continues_the_chain() {
        let dir = temp_dir("reopen");
        let path = dir.join("s1.jsonl");
        SessionLog::open(&path).unwrap().append(rec("GET")).unwrap();
        let log = SessionLog::open(&path).unwrap();
        assert_eq!(log.append(rec("GET")).unwrap().seq, 1);
        assert_eq!(verify_log(&path).unwrap().records, 2);
    }

    #[test]
    fn a_torn_last_line_is_cut_off_on_open() {
        let dir = temp_dir("torn");
        let path = dir.join("s1.jsonl");
        let log = SessionLog::open(&path).unwrap();
        log.append(rec("GET")).unwrap();
        let head = log.head();
        drop(log);
        OpenOptions::new().append(true).open(&path).unwrap().write_all(b"{\"seq\":1,\"pr").unwrap();
        assert!(verify_log(&path).is_err());
        let log = SessionLog::open(&path).unwrap();
        assert_eq!(log.head(), head);
        assert_eq!(verify_log(&path).unwrap(), head);
    }

    #[test]
    fn tampering_breaks_the_chain() {
        let dir = temp_dir("tamper");
        let path = dir.join("s1.jsonl");
        let log = SessionLog::open(&path).unwrap();
        for _ in 0..3 {
            log.append(rec("GET")).unwrap();
        }
        let text = fs::read_to_string(&path).unwrap();

        let edited = text.replacen("example.com", "evil.example", 1);
        fs::write(&path, &edited).unwrap();
        match verify_log(&path) {
            Err(VerifyError::Broken { line: 2, .. }) => {}
            other => panic!("expected a break at line 2, got {other:?}"),
        }

        let lines: Vec<&str> = text.lines().collect();
        fs::write(&path, format!("{}\n{}\n", lines[0], lines[2])).unwrap();
        assert!(matches!(verify_log(&path), Err(VerifyError::Broken { line: 2, .. })));

        // Dropping the last line keeps a valid chain, which is why the head
        // holds the count as well as the hash.
        fs::write(&path, format!("{}\n{}\n", lines[0], lines[1])).unwrap();
        assert_eq!(verify_log(&path).unwrap().records, 2);
    }

    #[test]
    fn the_log_counts_its_size_and_kept_bodies_across_a_reopen() {
        let dir = temp_dir("sizes");
        let path = dir.join("s1.jsonl");
        let log = SessionLog::open(&path).unwrap();
        log.append(Record { bytes_up: 10, bytes_down: 30, bodies_kept: true, ..rec("POST") }).unwrap();
        log.append(rec("GET")).unwrap();
        assert_eq!(log.bytes(), fs::metadata(&path).unwrap().len());
        assert!(log.full(log.bytes()) && !log.full(log.bytes() + 1));
        assert!(log.reserve_kept(5, 100));
        assert!(!log.kept_full());
        assert!(!log.reserve_kept(96, 100), "5 reserved and 96 more pass 100");
        assert!(log.kept_full(), "and the log says so");
        log.release_kept(5);
        let again = SessionLog::open(&path).unwrap();
        assert_eq!(again.bytes(), log.bytes());
        assert_eq!(again.kept_bytes(), 40, "the kept record's two bodies");
    }

    /// A request's body can be kept and its response's not, or the other
    /// way round. A reopened log counted neither, so each reopen gave the
    /// session room again for bodies already on the disk.
    #[test]
    fn a_reopen_counts_each_body_kept_alone() {
        let dir = temp_dir("half-kept");
        let path = dir.join("s1.jsonl");
        let log = SessionLog::open(&path).unwrap();
        log.append(Record { bytes_up: 10, bytes_down: 30, request_kept: true, ..rec("POST") }).unwrap();
        log.append(Record { bytes_up: 7, bytes_down: 50, response_kept: true, ..rec("GET") }).unwrap();
        log.append(Record { bytes_up: 1, bytes_down: 2, ..rec("GET") }).unwrap();
        drop(log);
        assert_eq!(SessionLog::open(&path).unwrap().kept_bytes(), 10 + 50);
        // A flag that is false isn't written, so a record of bodies not
        // kept reads the same as before the flags.
        let text = fs::read_to_string(&path).unwrap();
        let last = text.lines().last().unwrap();
        assert!(!last.contains("request_kept") && !last.contains("response_kept"), "{last}");
        assert_eq!(text.matches("\"request_kept\":true").count(), 1, "{text}");
    }

    #[test]
    fn bodies_are_kept_by_hash() {
        let dir = temp_dir("bodies");
        let store = BodyStore::new(dir.clone()).unwrap();
        let mut w = store.begin().unwrap();
        w.write(b"hello ").unwrap();
        w.write(b"world").unwrap();
        let sha = sha256_hex(b"hello world");
        w.finish(&sha).unwrap();
        assert_eq!(store.get(&sha).unwrap(), b"hello world");

        let mut w = store.begin().unwrap();
        w.write(b"abandoned").unwrap();
        drop(w);
        assert_eq!(fs::read_dir(dir.join("tmp")).unwrap().count(), 0);
        assert!(store.get("../../etc/passwd").is_err());
    }
}
