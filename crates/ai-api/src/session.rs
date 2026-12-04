//! Sign-in for the page: one-time links and the sessions they open.
//!
//! - **Reads and changes** under `/ai/` and on `/v1`: a session in
//!   `Authorization: Session`, or a key in `Authorization: Bearer`.
//! - **Every request that changes something** with a session also needs
//!   the session's CSRF token in the `X-CSRF-Token` header and an `Origin`
//!   equal to the page's own ([`crate::login`]).
//!
//! A session starts from a one-time login link (`/login?token=...`) that
//! the service writes to `run/login-url` at start, and that
//! `6529-ai-cli open` asks for. The link works once, for 24 hours. There
//! is no lockout: a token is 256 random bits, so guessing is hopeless, and
//! a lockout would let any web page shut the owner out with a few
//! cross-site `GET /login?token=x`. The route ignores cross-site requests
//! instead (`Sec-Fetch-Site`).
//!
//! Sessions outlast a restart: the service keeps them in
//! [`SESSIONS_FILE`] in the data folder, 0600 on Unix. The file holds each
//! session's SHA-256, never the session itself, with its CSRF token and
//! when it ends. A file without [`FILE_VERSION`], from a release whose
//! page signed in with a cookie, is read as empty, so those sessions end
//! and each browser signs in once more. Whoever reads the data folder can
//! already read the owner token in `run/api.json`, so the file lets nobody
//! in who couldn't get in before. Unused login links live in memory only:
//! each start writes a fresh one.
//!
//! Copied from the 6529 validator (Apache-2.0) and changed for 6529 AI.
//! `crates/ai-keys/copied.tsv` names the source file and commit, and what
//! changed.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// How long a login link stays usable.
pub const LOGIN_TTL: Duration = Duration::from_secs(24 * 3600);
/// How long a session lives without use.
pub const SESSION_TTL: Duration = Duration::from_secs(7 * 24 * 3600);
/// Where in the data folder the sessions are kept.
pub const SESSIONS_FILE: &str = "ui/sessions.json";
/// The sessions file's version. Version 2 holds the sessions a page sends
/// in `Authorization: Session`.
pub const FILE_VERSION: u32 = 2;
const MAX_SESSIONS: usize = 64;
const MAX_LOGINS: usize = 16;
/// A session's use moves its end without a write until the end has moved
/// this far past the one in the file. A crash then costs a session at
/// most this much of its 7 days.
const SAVE_SLACK: Duration = Duration::from_secs(3600);

/// 32 random bytes as 64 hex digits, from the operating system.
pub fn random_token() -> String {
    ai_store::random_bytes(32).iter().map(|x| format!("{x:02x}")).collect()
}

/// Equality in time independent of where two strings first differ.
pub fn same(a: &str, b: &str) -> bool {
    crate::auth::constant_time_eq(a.as_bytes(), b.as_bytes())
}

/// What the file and the table key a session by: the SHA-256 of the
/// session's id, in hex.
fn digest(id: &str) -> String {
    Sha256::digest(id.as_bytes()).iter().map(|x| format!("{x:02x}")).collect()
}

#[derive(Debug)]
struct Session {
    csrf: String,
    expires: Instant,
    /// The end the file has for it.
    saved: Instant,
}

/// A live session, as a request finds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Live {
    /// Its CSRF token for `X-CSRF-Token`.
    pub csrf: String,
}

#[derive(Debug)]
struct Login {
    token: String,
    expires: Instant,
}

#[derive(Debug, Default)]
struct State {
    logins: Vec<Login>,
    /// By [`digest`] of the session's id.
    sessions: HashMap<String, Session>,
}

/// What a login link gave.
#[derive(Debug, PartialEq, Eq)]
pub enum Redeem {
    /// A new session: its id, which the page sends back.
    Session(String),
    /// Wrong, used or expired.
    Refused,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionsFile {
    /// Missing in files from before [`FILE_VERSION`] 2.
    #[serde(default)]
    version: u32,
    sessions: Vec<KeptSession>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct KeptSession {
    id_sha256: String,
    csrf: String,
    expires_unix: u64,
}

fn is_hex64(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The service's login tokens and sessions.
#[derive(Debug)]
pub struct Sessions {
    state: Mutex<State>,
    /// Where the sessions are kept; `None` keeps them in memory only.
    file: Option<PathBuf>,
    /// One moment as an `Instant` and as Unix seconds, to turn the one into
    /// the other for the file.
    base: (Instant, u64),
}

impl Default for Sessions {
    fn default() -> Self {
        Sessions::new()
    }
}

fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

impl Sessions {
    /// Sessions in memory only: a restart ends them.
    pub fn new() -> Self {
        Sessions { state: Mutex::new(State::default()), file: None, base: (Instant::now(), unix_now()) }
    }

    /// Sessions kept in `file`, with the ones it holds that haven't ended.
    /// A file that can't be read is set aside with a warning in the log,
    /// and every browser signs in again.
    pub fn kept_in(file: PathBuf) -> Self {
        Sessions::kept_in_at(file, Instant::now(), unix_now())
    }

    fn kept_in_at(file: PathBuf, now: Instant, now_unix: u64) -> Self {
        let mut state = State::default();
        match std::fs::read(&file) {
            Ok(bytes) => match serde_json::from_slice::<SessionsFile>(&bytes) {
                Ok(kept) if kept.version != FILE_VERSION => {
                    log::info!(
                        "the page's sessions in {} are from an earlier release; every browser signs in again \
                         with 6529-ai-cli open",
                        file.display()
                    )
                }
                Ok(kept) => {
                    let mut live: Vec<KeptSession> = kept
                        .sessions
                        .into_iter()
                        .filter(|k| is_hex64(&k.id_sha256) && is_hex64(&k.csrf) && k.expires_unix > now_unix)
                        .collect();
                    live.sort_by_key(|k| std::cmp::Reverse(k.expires_unix));
                    live.truncate(MAX_SESSIONS);
                    for k in live {
                        // A clock set back since the file was written never
                        // stretches a session past a fresh one's length.
                        let left = Duration::from_secs(k.expires_unix - now_unix).min(SESSION_TTL);
                        let expires = now + left;
                        state.sessions.insert(
                            k.id_sha256.to_ascii_lowercase(),
                            Session { csrf: k.csrf.to_ascii_lowercase(), expires, saved: expires },
                        );
                    }
                }
                Err(e) => {
                    log::warn!("ignoring {}: {e}; every browser signs in again with 6529-ai-cli open", file.display())
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                log::warn!("cannot read {}: {e}; every browser signs in again with 6529-ai-cli open", file.display())
            }
        }
        Sessions { state: Mutex::new(state), file: Some(file), base: (now, now_unix) }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn unix_of(&self, at: Instant) -> u64 {
        let (base, base_unix) = self.base;
        match at.checked_duration_since(base) {
            Some(after) => base_unix + after.as_secs(),
            None => base_unix.saturating_sub(base.duration_since(at).as_secs()),
        }
    }

    /// Writes the table to the file, under the caller's lock so writes
    /// keep the order of the changes. A failed write keeps the table in
    /// memory and says so in the log; the sessions then end at a restart.
    fn save(&self, state: &mut State) {
        let Some(file) = &self.file else { return };
        let mut sessions: Vec<KeptSession> = state
            .sessions
            .iter()
            .map(|(id, s)| KeptSession {
                id_sha256: id.clone(),
                csrf: s.csrf.clone(),
                expires_unix: self.unix_of(s.expires),
            })
            .collect();
        sessions.sort_by(|a, b| a.id_sha256.cmp(&b.id_sha256));
        let body = serde_json::to_vec_pretty(&SessionsFile { version: FILE_VERSION, sessions }).unwrap_or_default();
        match ai_keys::files::write_private(file, &body) {
            Ok(()) => {
                for s in state.sessions.values_mut() {
                    s.saved = s.expires;
                }
            }
            Err(e) => log::warn!("cannot keep the page's sessions in {}: {e}; a restart ends them", file.display()),
        }
    }

    /// A new one-time login token.
    pub fn mint_login(&self, now: Instant) -> String {
        let t = random_token();
        let mut s = self.lock();
        s.logins.retain(|l| l.expires > now);
        if s.logins.len() >= MAX_LOGINS {
            s.logins.remove(0);
        }
        s.logins.push(Login { token: t.clone(), expires: now + LOGIN_TTL });
        t
    }

    /// Whether a login token from a link would open a session now, without
    /// using it.
    pub fn login_usable(&self, token: &str, now: Instant) -> bool {
        self.lock().logins.iter().any(|l| l.expires > now && same(&l.token, token))
    }

    /// Uses a login token from a link: a session on success, at most once
    /// per token.
    pub fn redeem(&self, token: &str, now: Instant) -> Redeem {
        let mut s = self.lock();
        s.logins.retain(|l| l.expires > now);
        let Some(i) = s.logins.iter().position(|l| same(&l.token, token)) else {
            return Redeem::Refused;
        };
        s.logins.remove(i);
        s.sessions.retain(|_, v| v.expires > now);
        if s.sessions.len() >= MAX_SESSIONS {
            if let Some(oldest) = s.sessions.iter().min_by_key(|(_, v)| v.expires).map(|(k, _)| k.clone()) {
                s.sessions.remove(&oldest);
            }
        }
        let id = random_token();
        let expires = now + SESSION_TTL;
        s.sessions.insert(digest(&id), Session { csrf: random_token(), expires, saved: expires });
        self.save(&mut s);
        Redeem::Session(id)
    }

    /// The session if `id` is a live one (and extends it).
    pub fn session(&self, id: &str, now: Instant) -> Option<Live> {
        let wanted = digest(id);
        let mut s = self.lock();
        let key = s.sessions.keys().find(|k| same(k, &wanted)).cloned()?;
        let live = s.sessions.get_mut(&key)?;
        if live.expires <= now {
            s.sessions.remove(&key);
            return None;
        }
        live.expires = now + SESSION_TTL;
        let csrf = live.csrf.clone();
        let stale = live.expires.checked_duration_since(live.saved).is_some_and(|d| d >= SAVE_SLACK);
        if stale {
            self.save(&mut s);
        }
        Some(Live { csrf })
    }

    /// Ends a session.
    pub fn logout(&self, id: &str) {
        let wanted = digest(id);
        let mut s = self.lock();
        if let Some(key) = s.sessions.keys().find(|k| same(k, &wanted)).cloned() {
            s.sessions.remove(&key);
            self.save(&mut s);
        }
    }

    /// The file the sessions are kept in, if any.
    pub fn file(&self) -> Option<&Path> {
        self.file.as_deref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_random_hex() {
        let a = random_token();
        assert_eq!(a.len(), 64);
        assert!(a.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_ne!(a, random_token());
        assert!(same("abc", "abc"));
        assert!(!same("abc", "abd"));
        assert!(!same("abc", "abcd"));
    }

    #[test]
    fn a_login_link_works_once() {
        let auth = Sessions::new();
        let now = Instant::now();
        let t = auth.mint_login(now);
        let Redeem::Session(id) = auth.redeem(&t, now) else { panic!("first use") };
        assert_eq!(auth.redeem(&t, now), Redeem::Refused, "second use");
        let live = auth.session(&id, now).unwrap();
        assert_eq!(live.csrf.len(), 64);
        assert_ne!(live.csrf, id);
        assert_eq!(auth.session(&id, now), Some(live));
        assert_eq!(auth.session("nope", now), None);
        auth.logout(&id);
        assert_eq!(auth.session(&id, now), None);
    }

    #[test]
    fn links_and_sessions_expire() {
        let auth = Sessions::new();
        let now = Instant::now();
        let t = auth.mint_login(now);
        assert_eq!(auth.redeem(&t, now + LOGIN_TTL + Duration::from_secs(1)), Redeem::Refused);
        let t = auth.mint_login(now);
        let Redeem::Session(id) = auth.redeem(&t, now) else { panic!() };
        assert_eq!(auth.session(&id, now + SESSION_TTL + Duration::from_secs(1)), None);
        // Use keeps a session alive.
        let t = auth.mint_login(now);
        let Redeem::Session(id) = auth.redeem(&t, now) else { panic!() };
        let later = now + SESSION_TTL - Duration::from_secs(1);
        assert!(auth.session(&id, later).is_some());
        assert!(auth.session(&id, later + SESSION_TTL - Duration::from_secs(1)).is_some());
    }

    /// A lockout after wrong tries would let any web page shut the owner
    /// out. Wrong tries cost nothing; the right link still works.
    #[test]
    fn wrong_tries_never_lock_the_owner_out() {
        let auth = Sessions::new();
        let now = Instant::now();
        let good = auth.mint_login(now);
        for _ in 0..100 {
            assert_eq!(auth.redeem("x", now), Redeem::Refused);
        }
        assert!(matches!(auth.redeem(&good, now), Redeem::Session(_)), "the owner's link still works");
    }

    #[test]
    fn at_most_16_links_and_64_sessions() {
        let auth = Sessions::new();
        let now = Instant::now();
        let first = auth.mint_login(now);
        for _ in 0..16 {
            auth.mint_login(now);
        }
        assert_eq!(auth.redeem(&first, now), Redeem::Refused, "the oldest link gave way");
        let ids: Vec<String> = (0..65)
            .map(|i| match auth.redeem(&auth.mint_login(now), now + Duration::from_secs(i)) {
                Redeem::Session(id) => id,
                Redeem::Refused => panic!("a fresh link"),
            })
            .collect();
        assert!(auth.session(&ids[0], now + Duration::from_secs(70)).is_none(), "the oldest session gave way");
        assert!(auth.session(&ids[64], now + Duration::from_secs(70)).is_some());
    }

    fn temp_file(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ai-api-sessions-{name}-{}", random_token()));
        dir.join("ui").join("sessions.json")
    }

    fn sign_in(auth: &Sessions, now: Instant) -> String {
        match auth.redeem(&auth.mint_login(now), now) {
            Redeem::Session(id) => id,
            Redeem::Refused => panic!("a fresh link"),
        }
    }

    /// The page says a sign-in lasts 7 days or until you sign out; a
    /// restart of the service must not end it.
    #[test]
    fn a_session_outlasts_a_restart() {
        let file = temp_file("restart");
        let (now, unix) = (Instant::now(), 1_800_000_000);
        let first = Sessions::kept_in_at(file.clone(), now, unix);
        let id = sign_in(&first, now);
        let csrf = first.session(&id, now).unwrap().csrf;
        let link = first.mint_login(now);
        drop(first);

        let text = std::fs::read_to_string(&file).unwrap();
        assert!(!text.contains(&id), "the file holds the session's id: {text}");
        assert!(text.contains(&digest(&id)));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
        }

        // The service starts again an hour later.
        let later = now + Duration::from_secs(3600);
        let second = Sessions::kept_in_at(file.clone(), later, unix + 3600);
        assert_eq!(second.session(&id, later), Some(Live { csrf }), "the same session, and its CSRF token");
        assert_eq!(second.redeem(&link, later), Redeem::Refused, "an unused link ends with the run that made it");
        assert_eq!(second.session("not-a-session", later), None);
        let _ = std::fs::remove_dir_all(file.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn sign_out_and_the_end_of_7_days_outlast_a_restart_too() {
        let file = temp_file("ends");
        let (now, unix) = (Instant::now(), 1_800_000_000);
        let first = Sessions::kept_in_at(file.clone(), now, unix);
        let out = sign_in(&first, now);
        let stays = sign_in(&first, now);
        let used = sign_in(&first, now);
        first.logout(&out);
        // Two days on, one session is used: its end moves past the file's
        // by more than an hour, so it is written again.
        let two_days = Duration::from_secs(2 * 24 * 3600);
        assert!(first.session(&used, now + two_days).is_some());
        drop(first);

        let eight_days = Duration::from_secs(8 * 24 * 3600);
        let second = Sessions::kept_in_at(file.clone(), now + eight_days, unix + eight_days.as_secs());
        let at = now + eight_days;
        assert_eq!(second.session(&out, at), None, "signed out before the restart");
        assert_eq!(second.session(&stays, at), None, "7 days without use");
        assert!(second.session(&used, at).is_some(), "used on day 2, so it lasts to day 9");
        let _ = std::fs::remove_dir_all(file.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn a_clock_set_back_never_stretches_a_session() {
        let file = temp_file("clock");
        let (now, unix) = (Instant::now(), 1_800_000_000);
        let first = Sessions::kept_in_at(file.clone(), now, unix);
        let id = sign_in(&first, now);
        drop(first);
        // The clock went back a year: the file's end is a year and 7 days off.
        let back = 365 * 24 * 3600;
        let second = Sessions::kept_in_at(file.clone(), now, unix - back);
        assert!(second.session(&id, now + SESSION_TTL - Duration::from_secs(1)).is_some());
        let third = Sessions::kept_in_at(file.clone(), now, unix - back);
        assert_eq!(third.session(&id, now + SESSION_TTL + Duration::from_secs(1)), None);
        let _ = std::fs::remove_dir_all(file.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn a_damaged_file_signs_everyone_out_and_is_replaced() {
        let file = temp_file("damaged");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, b"{not json").unwrap();
        let now = Instant::now();
        let auth = Sessions::kept_in_at(file.clone(), now, 1_800_000_000);
        assert_eq!(auth.file(), Some(file.as_path()));
        let id = sign_in(&auth, now);
        let kept: SessionsFile = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(kept.sessions.len(), 1);
        assert_eq!(kept.sessions[0].id_sha256, digest(&id));
        // Entries that aren't sessions are skipped, not trusted.
        std::fs::write(
            &file,
            br#"{"version":2,"sessions":[{"idSha256":"zz","csrf":"00","expiresUnix":1900000000},
                {"idSha256":"0000000000000000000000000000000000000000000000000000000000000000","csrf":"short","expiresUnix":1900000000}]}"#,
        )
        .unwrap();
        let again = Sessions::kept_in_at(file.clone(), now, 1_800_000_000);
        assert!(again.lock().sessions.is_empty());
        let _ = std::fs::remove_dir_all(file.parent().unwrap().parent().unwrap());
    }

    /// A file a release whose page signed in with a cookie wrote holds no
    /// version: its sessions end, and the next write replaces it.
    #[test]
    fn sessions_from_before_version_2_end() {
        let file = temp_file("version");
        let (now, unix) = (Instant::now(), 1_800_000_000);
        let first = Sessions::kept_in_at(file.clone(), now, unix);
        let id = sign_in(&first, now);
        drop(first);
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("\"version\": 2"), "{text}");
        assert!(Sessions::kept_in_at(file.clone(), now, unix).session(&id, now).is_some());

        let old = text.replacen("\"version\": 2,", "", 1);
        assert!(!old.contains("version"), "{old}");
        std::fs::write(&file, old).unwrap();
        let second = Sessions::kept_in_at(file.clone(), now, unix);
        assert_eq!(second.session(&id, now), None, "a session from before version 2 ends");
        let fresh = sign_in(&second, now);
        let kept: SessionsFile = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!((kept.version, kept.sessions.len()), (FILE_VERSION, 1));
        assert_eq!(kept.sessions[0].id_sha256, digest(&fresh));
        let _ = std::fs::remove_dir_all(file.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn a_link_can_be_checked_without_using_it() {
        let auth = Sessions::new();
        let now = Instant::now();
        let t = auth.mint_login(now);
        assert!(auth.login_usable(&t, now));
        assert!(auth.login_usable(&t, now), "checking uses nothing");
        assert!(!auth.login_usable("nope", now));
        assert!(!auth.login_usable(&t, now + LOGIN_TTL + Duration::from_secs(1)), "too old");
        assert!(matches!(auth.redeem(&t, now), Redeem::Session(_)));
        assert!(!auth.login_usable(&t, now), "used");
    }

    #[test]
    fn memory_only_sessions_write_nothing() {
        let auth = Sessions::new();
        assert_eq!(auth.file(), None);
        let now = Instant::now();
        let id = sign_in(&auth, now);
        assert!(auth.session(&id, now).is_some());
    }
}
