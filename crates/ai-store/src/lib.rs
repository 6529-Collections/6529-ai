//! SQLite storage for app keys and API keys.
//!
//! App keys (local mode) and API keys (gateway mode) live in one table. A key
//! is shown once, when it is made, and only its SHA-256 is stored, so a copy
//! of the database lets nobody in. The schema also has a settings table,
//! names to values, that nothing in the service reads or writes.
//!
//! The `sessions`, `mcp` and `metrics` columns came after the schema's
//! first version. Each is added to an older database without raising
//! `user_version`, so a release from before it, which reads the columns it
//! names, still opens the database after an update goes back.

use std::fmt;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub mod chat_grants;

/// Every key starts with this, so a leaked one is easy to spot in a log or a
/// repository scan.
pub const KEY_PREFIX: &str = "6529ai_";
/// Spec 2.1: an app key must expire, at most 90 days after it is made.
pub const MAX_KEY_DAYS: i64 = 90;
const DAY: i64 = 24 * 60 * 60;
/// 16 random bytes make 26 base32 characters, the length spec 2.1 sets.
const KEY_RANDOM_BYTES: usize = 16;

/// The schema version this code writes, kept in SQLite's `user_version`.
const SCHEMA_VERSION: i64 = 1;

#[derive(Debug)]
pub enum StoreError {
    Sqlite(rusqlite::Error),
    /// The request breaks a rule, such as an expiry past 90 days.
    Invalid(String),
    NotFound,
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StoreError::Sqlite(e) => write!(f, "database error: {e}"),
            StoreError::Invalid(m) => f.write_str(m),
            StoreError::NotFound => f.write_str("not found"),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<rusqlite::Error> for StoreError {
    fn from(e: rusqlite::Error) -> Self {
        StoreError::Sqlite(e)
    }
}

pub type Result<T> = std::result::Result<T, StoreError>;

/// A key as the store describes it. The key itself is never here.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct AppKey {
    pub id: i64,
    pub name: String,
    /// The models the key may use; None means every model.
    pub models: Option<Vec<String>>,
    /// Browser origins allowed to send the key, such as "http://127.0.0.1:3000".
    pub origins: Vec<String>,
    /// Unix seconds.
    pub created_at: i64,
    pub expires_at: i64,
    pub revoked_at: Option<i64>,
    /// Whether the key may start VM and hosting sessions on this computer,
    /// and use the ones it started. It never reaches another key's
    /// sessions, or the owner's.
    #[serde(default)]
    pub sessions: bool,
    /// Whether the key may use this computer's tools over MCP, at `/mcp`.
    #[serde(default)]
    pub mcp: bool,
    /// Whether the key may read `GET /metrics`, the service's counters
    /// for Prometheus. A key made for that alone may name no model.
    #[serde(default)]
    pub metrics: bool,
}

impl AppKey {
    pub fn allows_model(&self, model: &str) -> bool {
        self.models.as_ref().is_none_or(|m| m.iter().any(|x| x == model))
    }

    pub fn allows_origin(&self, origin: &str) -> bool {
        self.origins.iter().any(|o| o.eq_ignore_ascii_case(origin))
    }

    pub fn is_live(&self, now: i64) -> bool {
        self.revoked_at.is_none() && self.expires_at > now
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewKey {
    pub name: String,
    #[serde(default)]
    pub models: Option<Vec<String>>,
    #[serde(default)]
    pub origins: Vec<String>,
    pub expires_at: i64,
    #[serde(default)]
    pub sessions: bool,
    #[serde(default)]
    pub mcp: bool,
}

/// What `create_key` returns: the key, shown this once, and its record.
#[derive(Clone, PartialEq, Eq)]
pub struct CreatedKey {
    pub key: String,
    pub info: AppKey,
}

impl fmt::Debug for CreatedKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CreatedKey").field("key", &"[redacted]").field("info", &self.info).finish()
    }
}

/// The SQLite store. Calls are short, so one connection behind a mutex is
/// enough; it keeps SQLite's single-writer rule out of every caller's mind.
pub struct Store {
    conn: Mutex<Connection>,
}

impl Store {
    /// Opens or creates the database at `path`, creating its folder.
    pub fn open(path: &Path) -> Result<Store> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)
                .map_err(|e| StoreError::Invalid(format!("cannot create {}: {e}", dir.display())))?;
        }
        let conn = Connection::open(path)?;
        // WAL lets the CLI read while the service writes.
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        Store::init(conn)
    }

    pub fn open_in_memory() -> Result<Store> {
        Store::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Store> {
        conn.pragma_update(None, "foreign_keys", "ON")?;
        let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if version > SCHEMA_VERSION {
            return Err(StoreError::Invalid(format!(
                "the database is schema version {version}, newer than this program's {SCHEMA_VERSION}"
            )));
        }
        if version < 1 {
            conn.execute_batch(
                "BEGIN;
                 CREATE TABLE keys (
                     id INTEGER PRIMARY KEY,
                     name TEXT NOT NULL,
                     hash BLOB NOT NULL UNIQUE,
                     models TEXT,
                     origins TEXT NOT NULL,
                     created_at INTEGER NOT NULL,
                     expires_at INTEGER NOT NULL,
                     revoked_at INTEGER
                 );
                 CREATE TABLE settings (
                     name TEXT PRIMARY KEY,
                     value TEXT NOT NULL
                 );
                 PRAGMA user_version = 1;
                 COMMIT;",
            )?;
        }
        let has_sessions =
            conn.prepare("SELECT 1 FROM pragma_table_info('keys') WHERE name = 'sessions'")?.exists([])?;
        if !has_sessions {
            conn.execute_batch("ALTER TABLE keys ADD COLUMN sessions INTEGER NOT NULL DEFAULT 0;")?;
        }
        let has_mcp = conn.prepare("SELECT 1 FROM pragma_table_info('keys') WHERE name = 'mcp'")?.exists([])?;
        if !has_mcp {
            conn.execute_batch("ALTER TABLE keys ADD COLUMN mcp INTEGER NOT NULL DEFAULT 0;")?;
        }
        let has_metrics = conn.prepare("SELECT 1 FROM pragma_table_info('keys') WHERE name = 'metrics'")?.exists([])?;
        if !has_metrics {
            conn.execute_batch("ALTER TABLE keys ADD COLUMN metrics INTEGER NOT NULL DEFAULT 0;")?;
        }
        chat_grants::init(&conn)?;
        Ok(Store { conn: Mutex::new(conn) })
    }

    fn conn(&self) -> MutexGuard<'_, Connection> {
        // A panic while holding the lock can't leave SQLite half-written: each
        // call is its own statement or transaction.
        self.conn.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Makes a key. `now` is passed in so tests can control time.
    pub fn create_key(&self, new: NewKey, now: i64) -> Result<CreatedKey> {
        self.create_key_with_metrics(new, false, now)
    }

    /// Makes a key that may also read `GET /metrics` when `metrics` is
    /// true. Such a key may give an empty model list, which allows no
    /// model, so a key made for a metrics scraper reaches nothing else.
    pub fn create_key_with_metrics(&self, new: NewKey, metrics: bool, now: i64) -> Result<CreatedKey> {
        validate_new_key(&new, metrics, now)?;
        let key = format!("{KEY_PREFIX}{}", random_base32(KEY_RANDOM_BYTES));
        let models = new.models.as_ref().map(|m| serde_json::to_string(m).unwrap_or_default());
        let origins = serde_json::to_string(&new.origins).unwrap_or_else(|_| "[]".into());
        let conn = self.conn();
        conn.execute(
            "INSERT INTO keys (name, hash, models, origins, created_at, expires_at, sessions, mcp, metrics) \n             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                new.name,
                hash_key(&key).as_slice(),
                models,
                origins,
                now,
                new.expires_at,
                new.sessions,
                new.mcp,
                metrics
            ],
        )?;
        let id = conn.last_insert_rowid();
        let info = AppKey {
            id,
            name: new.name,
            models: new.models,
            origins: new.origins,
            created_at: now,
            expires_at: new.expires_at,
            revoked_at: None,
            sessions: new.sessions,
            mcp: new.mcp,
            metrics,
        };
        Ok(CreatedKey { key, info })
    }

    pub fn list_keys(&self) -> Result<Vec<AppKey>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT id, name, models, origins, created_at, expires_at, revoked_at, sessions, mcp, metrics FROM keys ORDER BY id",
        )?;
        let rows = stmt.query_map([], row_to_key)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Revokes a key. Revoking twice keeps the first time.
    pub fn revoke_key(&self, id: i64, now: i64) -> Result<AppKey> {
        let conn = self.conn();
        conn.execute("UPDATE keys SET revoked_at = ?1 WHERE id = ?2 AND revoked_at IS NULL", params![now, id])?;
        conn.query_row(
            "SELECT id, name, models, origins, created_at, expires_at, revoked_at, sessions, mcp, metrics FROM keys WHERE id = ?1",
            [id],
            row_to_key,
        )
        .optional()?
        .ok_or(StoreError::NotFound)
    }

    /// The key's record when `presented` is a live key: known, not revoked,
    /// not expired. Lookup is by hash, so timing reveals nothing of the key.
    pub fn check_key(&self, presented: &str, now: i64) -> Result<Option<AppKey>> {
        if !presented.starts_with(KEY_PREFIX) {
            return Ok(None);
        }
        let conn = self.conn();
        let key = conn
            .query_row(
                "SELECT id, name, models, origins, created_at, expires_at, revoked_at, sessions, mcp, metrics FROM keys WHERE hash = ?1",
                [hash_key(presented).as_slice()],
                row_to_key,
            )
            .optional()?;
        Ok(key.filter(|k| k.is_live(now)))
    }

    pub fn setting(&self, name: &str) -> Result<Option<String>> {
        let conn = self.conn();
        Ok(conn.query_row("SELECT value FROM settings WHERE name = ?1", [name], |r| r.get(0)).optional()?)
    }

    pub fn set_setting(&self, name: &str, value: &str) -> Result<()> {
        self.conn().execute(
            "INSERT INTO settings (name, value) VALUES (?1, ?2) ON CONFLICT(name) DO UPDATE SET value = excluded.value",
            params![name, value],
        )?;
        Ok(())
    }
}

fn row_to_key(r: &rusqlite::Row<'_>) -> rusqlite::Result<AppKey> {
    let models: Option<String> = r.get(2)?;
    let origins: String = r.get(3)?;
    Ok(AppKey {
        id: r.get(0)?,
        name: r.get(1)?,
        // Only a SQL NULL gives access to every model.
        models: models.map(|m| serde_json::from_str(&m).unwrap_or_default()),
        origins: serde_json::from_str(&origins).unwrap_or_default(),
        created_at: r.get(4)?,
        expires_at: r.get(5)?,
        revoked_at: r.get(6)?,
        sessions: r.get(7)?,
        mcp: r.get(8)?,
        metrics: r.get(9)?,
    })
}

fn validate_new_key(new: &NewKey, metrics: bool, now: i64) -> Result<()> {
    let invalid = |m: &str| Err(StoreError::Invalid(m.to_string()));
    let name = new.name.trim();
    if name.is_empty() || name.len() > 100 || name.chars().any(char::is_control) {
        return invalid("a key needs a name of 1 to 100 printable characters");
    }
    if new.expires_at <= now {
        return invalid("the expiry must be in the future");
    }
    if new.expires_at > now + MAX_KEY_DAYS * DAY {
        return invalid("a key may last at most 90 days");
    }
    if let Some(models) = &new.models {
        if (models.is_empty() && !metrics) || models.iter().any(|m| m.trim().is_empty()) {
            return invalid("the model list must name at least one model, or be left out for all");
        }
    }
    for origin in &new.origins {
        if !is_origin(origin) {
            return Err(StoreError::Invalid(format!(
                "{origin:?} is not an origin; write it as scheme://host[:port], such as http://127.0.0.1:3000"
            )));
        }
    }
    Ok(())
}

/// An origin is a scheme, a host and maybe a port, with no path.
fn is_origin(s: &str) -> bool {
    let rest = s.strip_prefix("http://").or_else(|| s.strip_prefix("https://"));
    match rest {
        Some(host) => {
            !host.is_empty() && !host.contains(['/', '?', '#', '@']) && host.chars().all(|c| c.is_ascii_graphic())
        }
        None => false,
    }
}

/// SHA-256 of a key, as stored.
pub fn hash_key(key: &str) -> [u8; 32] {
    Sha256::digest(key.as_bytes()).into()
}

/// Seconds since 1970, UTC.
pub fn now_unix() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Unix seconds as "2026-11-12 23:14:05" in UTC, for logs and tables. The
/// store keeps plain seconds; this is only for people to read.
pub fn utc_text(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // Howard Hinnant's days-to-civil-date algorithm.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02}", rem / 3600, rem / 60 % 60, rem % 60)
}

/// `n` bytes from the operating system's random source, in base32.
pub fn random_base32(n: usize) -> String {
    base32(&random_bytes(n))
}

/// Bytes from the operating system's random source.
pub fn random_bytes(n: usize) -> Vec<u8> {
    let mut buf = vec![0u8; n];
    // Without randomness every key and token would be guessable; stopping is
    // the only safe answer.
    getrandom::fill(&mut buf).expect("the operating system's random source failed");
    buf
}

/// RFC 4648 base32 in lower case, without padding. Lower case reads better
/// after the `6529ai_` prefix, and keys are compared exactly, never decoded.
pub fn base32(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";
    let mut out = String::with_capacity(bytes.len().div_ceil(5) * 8);
    let mut buffer: u32 = 0;
    let mut bits = 0;
    for &b in bytes {
        buffer = (buffer << 8) | u32::from(b);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(ALPHABET[((buffer >> bits) & 31) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(ALPHABET[((buffer << (5 - bits)) & 31) as usize] as char);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000;

    fn new_key(name: &str, models: Option<Vec<&str>>) -> NewKey {
        NewKey {
            name: name.into(),
            models: models.map(|m| m.into_iter().map(String::from).collect()),
            origins: vec![],
            expires_at: NOW + 30 * DAY,
            sessions: false,
            mcp: false,
        }
    }

    #[test]
    fn base32_matches_rfc_4648_vectors() {
        let cases = [
            ("", ""),
            ("f", "my"),
            ("fo", "mzxq"),
            ("foo", "mzxw6"),
            ("foob", "mzxw6yq"),
            ("fooba", "mzxw6ytb"),
            ("foobar", "mzxw6ytboi"),
        ];
        for (input, want) in cases {
            assert_eq!(base32(input.as_bytes()), want, "{input}");
        }
    }

    #[test]
    fn utc_text_reads_as_a_calendar_date() {
        assert_eq!(utc_text(0), "1970-01-01 00:00:00");
        assert_eq!(utc_text(NOW), "2027-01-15 08:00:00");
        assert_eq!(utc_text(951_782_400), "2000-02-29 00:00:00");
        assert_eq!(utc_text(-1), "1969-12-31 23:59:59");
    }

    #[test]
    fn keys_have_the_spec_form() {
        let store = Store::open_in_memory().unwrap();
        let k = store.create_key(new_key("app", None), NOW).unwrap();
        let rest = k.key.strip_prefix(KEY_PREFIX).unwrap();
        assert_eq!(rest.len(), 26);
        assert!(rest.chars().all(|c| c.is_ascii_lowercase() || ('2'..='7').contains(&c)));
        assert!(!format!("{k:?}").contains(&k.key), "Debug must not print the key");
    }

    #[test]
    fn a_created_key_checks_and_an_unknown_one_does_not() {
        let store = Store::open_in_memory().unwrap();
        let k = store.create_key(new_key("app", Some(vec!["qwen"])), NOW).unwrap();
        let found = store.check_key(&k.key, NOW + 1).unwrap().unwrap();
        assert_eq!(found.id, k.info.id);
        assert!(found.allows_model("qwen"));
        assert!(!found.allows_model("other"));
        assert!(store.check_key("6529ai_aaaaaaaaaaaaaaaaaaaaaaaaaa", NOW).unwrap().is_none());
        assert!(store.check_key("not-a-key", NOW).unwrap().is_none());
    }

    #[test]
    fn a_damaged_allowlist_never_gives_access_to_every_model() {
        let store = Store::open_in_memory().unwrap();
        let made = store.create_key(new_key("app", Some(vec!["a"])), NOW).unwrap();
        for bad in ["[", "null", "{}", "[123]"] {
            store.conn().execute("UPDATE keys SET models = ?1", [bad]).unwrap();
            let key = store.check_key(&made.key, NOW).unwrap().unwrap();
            assert!(!key.allows_model("b"));
            assert_eq!(key.models, Some(vec![]));
        }
    }

    #[test]
    fn only_the_hash_is_stored() {
        let store = Store::open_in_memory().unwrap();
        let k = store.create_key(new_key("app", None), NOW).unwrap();
        let conn = store.conn();
        let mut stmt = conn.prepare("SELECT * FROM keys").unwrap();
        let n = stmt.column_count();
        let mut rows = stmt.query([]).unwrap();
        while let Some(row) = rows.next().unwrap() {
            for i in 0..n {
                let v: rusqlite::types::Value = row.get(i).unwrap();
                let text = format!("{v:?}");
                assert!(!text.contains(&k.key), "column {i} holds the key");
            }
            let hash: Vec<u8> = row.get(2).unwrap();
            assert_eq!(hash, hash_key(&k.key));
        }
    }

    #[test]
    fn expired_and_revoked_keys_fail() {
        let store = Store::open_in_memory().unwrap();
        let k = store.create_key(new_key("app", None), NOW).unwrap();
        assert!(store.check_key(&k.key, NOW + 30 * DAY).unwrap().is_none(), "expired");
        let revoked = store.revoke_key(k.info.id, NOW + 5).unwrap();
        assert_eq!(revoked.revoked_at, Some(NOW + 5));
        assert!(store.check_key(&k.key, NOW + 6).unwrap().is_none(), "revoked");
        // A second revoke keeps the first time.
        assert_eq!(store.revoke_key(k.info.id, NOW + 9).unwrap().revoked_at, Some(NOW + 5));
        assert!(matches!(store.revoke_key(999, NOW), Err(StoreError::NotFound)));
    }

    #[test]
    fn expiry_and_scopes_are_checked() {
        let store = Store::open_in_memory().unwrap();
        let mut k = new_key("app", None);
        k.expires_at = NOW + 91 * DAY;
        assert!(matches!(store.create_key(k, NOW), Err(StoreError::Invalid(_))));
        let mut k = new_key("app", None);
        k.expires_at = NOW;
        assert!(store.create_key(k, NOW).is_err());
        assert!(store.create_key(new_key(" ", None), NOW).is_err());
        assert!(store.create_key(new_key("app", Some(vec![])), NOW).is_err());
        let mut k = new_key("app", None);
        k.origins = vec!["http://127.0.0.1:3000/path".into()];
        assert!(store.create_key(k, NOW).is_err());
        let mut k = new_key("app", None);
        k.origins = vec!["https://app.example".into()];
        let made = store.create_key(k, NOW).unwrap();
        assert!(made.info.allows_origin("https://APP.example"));
        assert!(!made.info.allows_origin("https://other.example"));
    }

    #[test]
    fn keys_list_in_order_with_their_scopes() {
        let store = Store::open_in_memory().unwrap();
        store.create_key(new_key("a", Some(vec!["m1", "m2"])), NOW).unwrap();
        store.create_key(new_key("b", None), NOW).unwrap();
        let keys = store.list_keys().unwrap();
        assert_eq!(keys.len(), 2);
        assert_eq!(keys[0].name, "a");
        assert_eq!(keys[0].models.as_deref(), Some(&["m1".to_string(), "m2".to_string()][..]));
        assert_eq!(keys[1].models, None);
    }

    #[test]
    fn a_key_for_sessions_says_so_and_others_do_not() {
        let store = Store::open_in_memory().unwrap();
        let mut agent = new_key("agent", None);
        agent.sessions = true;
        let made = store.create_key(agent, NOW).unwrap();
        assert!(made.info.sessions);
        assert!(store.check_key(&made.key, NOW).unwrap().unwrap().sessions);
        let plain = store.create_key(new_key("chat", None), NOW).unwrap();
        assert!(!store.check_key(&plain.key, NOW).unwrap().unwrap().sessions);
        let listed: Vec<bool> = store.list_keys().unwrap().iter().map(|k| k.sessions).collect();
        assert_eq!(listed, [true, false]);
    }

    #[test]
    fn a_key_for_metrics_alone_may_name_no_model_and_then_reaches_none() {
        let store = Store::open_in_memory().unwrap();
        let scraper = store.create_key_with_metrics(new_key("prometheus", Some(vec![])), true, NOW).unwrap();
        let k = store.check_key(&scraper.key, NOW).unwrap().unwrap();
        assert!(k.metrics);
        assert!(!k.allows_model("qwen3-0.6b"));
        assert_eq!(k.models.as_deref(), Some(&[][..]));
        // An empty list without the metrics scope is still refused.
        assert!(matches!(store.create_key(new_key("empty", Some(vec![])), NOW), Err(StoreError::Invalid(_))));
        let plain = store.create_key(new_key("chat", None), NOW).unwrap();
        assert!(!store.check_key(&plain.key, NOW).unwrap().unwrap().metrics);
        let listed: Vec<bool> = store.list_keys().unwrap().iter().map(|k| k.metrics).collect();
        assert_eq!(listed, [true, false]);
        assert!(store.revoke_key(k.id, NOW).unwrap().metrics);
    }

    #[test]
    fn a_database_from_before_the_sessions_column_opens_and_stays_readable_by_it() {
        let dir = std::env::temp_dir().join(format!("ai-store-v1-{}-{}", std::process::id(), now_unix()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("ai.sqlite");
        {
            // The first schema, as a release before the column wrote it.
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE keys (id INTEGER PRIMARY KEY, name TEXT NOT NULL, hash BLOB NOT NULL UNIQUE,
                   models TEXT, origins TEXT NOT NULL, created_at INTEGER NOT NULL, expires_at INTEGER NOT NULL,
                   revoked_at INTEGER);
                 CREATE TABLE settings (name TEXT PRIMARY KEY, value TEXT NOT NULL);
                 PRAGMA user_version = 1;",
            )
            .unwrap();
            conn.execute(
                "INSERT INTO keys (name, hash, models, origins, created_at, expires_at) VALUES ('old', ?1, NULL, '[]', 1, ?2)",
                params![hash_key("6529ai_old").as_slice(), NOW + DAY],
            )
            .unwrap();
        }
        let store = Store::open(&path).unwrap();
        let keys = store.list_keys().unwrap();
        assert_eq!((keys[0].name.as_str(), keys[0].sessions, keys[0].metrics), ("old", false, false));
        drop(store);
        // The older release's own statements still work on it.
        let conn = Connection::open(&path).unwrap();
        let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
        assert_eq!(version, 1);
        conn.execute(
            "INSERT INTO keys (name, hash, models, origins, created_at, expires_at) VALUES ('older', ?1, NULL, '[]', 1, ?2)",
            params![hash_key("6529ai_older").as_slice(), NOW + DAY],
        )
        .unwrap();
        drop(conn);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn settings_round_trip() {
        let store = Store::open_in_memory().unwrap();
        assert_eq!(store.setting("x").unwrap(), None);
        store.set_setting("x", "1").unwrap();
        store.set_setting("x", "2").unwrap();
        assert_eq!(store.setting("x").unwrap().as_deref(), Some("2"));
    }

    #[test]
    fn a_file_store_keeps_keys_across_opens() {
        let dir = std::env::temp_dir().join(format!("ai-store-test-{}-{}", std::process::id(), now_unix()));
        let path = dir.join("db").join("ai.sqlite");
        let key = {
            let store = Store::open(&path).unwrap();
            store.create_key(new_key("app", None), NOW).unwrap().key
        };
        let store = Store::open(&path).unwrap();
        assert!(store.check_key(&key, NOW).unwrap().is_some());
        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
