//! Founder-run champions: AI agents with a wallet of their own, which wake
//! on a schedule, read the sources their charter names, decide with a model
//! on the 6529 AI network, keep what they learn in knowledge stores on
//! IPFS, and act within the caps their founder set.
//!
//! This is the first of the three versions of a champion: run by its
//! founder, through the network. The founder holds the wallet's passphrase,
//! and so the champion's key and its encrypted stores' key, and can pause
//! it, stop it, change its charter and withdraw its money. Champions that
//! run with no founder, on keys the validators hold, are not built.
//!
//! Each champion lives in `champions/<address>/` in the data folder:
//!
//! | File | What |
//! | --- | --- |
//! | `champion.json` | Its name, charter, schedule, model, state, today's spending and the sources it read |
//! | `wallet.json` | Its secp256k1 key, sealed under the founder's passphrase as the chain wallet's is |
//! | `log.jsonl` | Every act, one JSON line each |
//! | `stores/<index>/` | Each knowledge store's book and files ([`knowledge`]) |
//!
//! [`spawn`] wakes each running, unlocked champion when its time comes.
//! A wake ([`wake`]) reads, decides and acts; the routes are in
//! [`routes`]. The amounts are $fake6529, worth nothing.

pub mod charter;
pub mod knowledge;
pub mod routes;
pub mod wake;

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ai_chain::register;
use ai_chain::tx::Body;
use ai_chain::wallet::{amount_text, Wallet, WalletError};
use ai_keys::{Address, B32};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::chain::{lock, now_ms};
use charter::{Caps, Charter};
use knowledge::SourceEntry;

/// The file format of `champion.json`.
pub const FORMAT: u32 = 1;
/// The most champions one computer keeps.
pub const MAX_CHAMPIONS: usize = 8;
/// The shortest and longest time between wakes, in minutes.
pub const MIN_EVERY: u32 = 10;
pub const MAX_EVERY: u32 = 7 * 24 * 60;
/// The most log entries kept in memory for the page; the file keeps all.
pub const LOG_KEEP: usize = 300;
/// The most wakes that run at once on this computer.
pub const MAX_WAKING: usize = 2;
/// How often the scheduler looks for a champion whose time has come.
const TICK: Duration = Duration::from_secs(20);
/// The most sources the champion remembers; the oldest that no store cites
/// go first.
const MAX_SOURCES_KEPT: usize = 512;

/// Whether a champion wakes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RunState {
    /// It wakes on its schedule while its key is unlocked.
    Running,
    /// Its founder paused it: it wakes only when the founder asks.
    Paused,
    /// Its founder stopped it and its key is locked.
    Stopped,
}

/// A STORE_ROOT_SET the champion sent.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RootMark {
    pub store: u8,
    pub chain_version: u32,
    pub root: String,
    pub tx_id: String,
    pub sent_ms: u64,
}

/// `champion.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChampionFile {
    pub format: u32,
    pub name: String,
    pub address: String,
    /// Where the founder's withdrawals go.
    #[serde(default)]
    pub founder: Option<String>,
    pub created_ms: u64,
    pub state: RunState,
    pub charter: Charter,
    pub charter_version: u32,
    /// SHA-256 of the charter's text, hex.
    pub charter_sha256: String,
    pub every_minutes: u32,
    /// The model on the network it decides with.
    pub model: String,
    #[serde(default)]
    pub last_wake_ms: u64,
    #[serde(default)]
    pub wakes: u64,
    /// The UTC day `spent_today` counts, and what left the wallet that day,
    /// each transaction's most fee included, in base units.
    #[serde(default)]
    pub spent_day: u64,
    #[serde(default)]
    pub spent_today: String,
    /// Every source read, by ID.
    #[serde(default)]
    pub sources: Vec<SourceEntry>,
    #[serde(default)]
    pub next_source: u32,
    /// The SHA-256 of what each address gave at the last read.
    #[serde(default)]
    pub last_read: BTreeMap<String, String>,
    /// The CHAMPION_CREATE that put it on the chain, once sent.
    #[serde(default)]
    pub chain_create_tx: Option<String>,
    #[serde(default)]
    pub roots: Vec<RootMark>,
    /// The champion's 6529 identity, whose one wallet is the champion's,
    /// as the founder names it: the principal its chain records are under.
    #[serde(default)]
    pub identity: Option<String>,
    /// The founder's identity, the principal its CHAMPION_CREATE and
    /// CHAMPION_UPDATE are signed under by this computer's chain wallet.
    #[serde(default)]
    pub founder_identity: Option<String>,
}

impl ChampionFile {
    fn spent_on(&self, day: u64) -> u128 {
        if self.spent_day == day {
            self.spent_today.parse().unwrap_or(u128::MAX)
        } else {
            0
        }
    }
}

/// One line of a champion's log.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LogEntry {
    pub t: u64,
    /// The wake it belongs to, 0 for the founder's acts.
    pub wake: u64,
    /// `wake`, `read`, `think`, `accept`, `refuse`, `root`, `pay`,
    /// `channel`, `post`, `claim`, `founder`, `problem` or `sleep`.
    pub kind: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tx_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub amount: Option<String>,
}

/// The UTC day of a time in ms.
pub fn utc_day(ms: u64) -> u64 {
    ms / 86_400_000
}

/// One champion on this computer.
pub struct Champion {
    pub address: Address,
    dir: PathBuf,
    file: Mutex<ChampionFile>,
    key: Mutex<Option<Arc<Wallet>>>,
    log: Mutex<VecDeque<LogEntry>>,
    /// What it does now, for the page.
    doing: Mutex<Option<String>>,
    /// One wake at a time.
    waking: tokio::sync::Mutex<()>,
    /// The founder asked for a wake now.
    wake_now: AtomicBool,
}

impl Champion {
    fn file_path(&self) -> PathBuf {
        self.dir.join("champion.json")
    }

    fn wallet_path(&self) -> PathBuf {
        self.dir.join("wallet.json")
    }

    /// A copy of the champion's file.
    pub fn snapshot(&self) -> ChampionFile {
        lock(&self.file).clone()
    }

    /// Changes the file and writes it.
    ///
    /// # Errors
    ///
    /// The file can't be written; the change stays in memory.
    pub fn change<T>(&self, f: impl FnOnce(&mut ChampionFile) -> T) -> Result<T, String> {
        let mut g = lock(&self.file);
        let out = f(&mut g);
        let bytes = serde_json::to_vec_pretty(&*g).map_err(|e| e.to_string())?;
        ai_keys::files::write_private(&self.file_path(), &bytes).map_err(|e| format!("champion.json: {e}"))?;
        Ok(out)
    }

    /// The unlocked wallet, while it is.
    pub fn wallet(&self) -> Option<Arc<Wallet>> {
        lock(&self.key).clone()
    }

    pub fn unlocked(&self) -> bool {
        lock(&self.key).is_some()
    }

    fn set_key(&self, w: Option<Arc<Wallet>>) {
        *lock(&self.key) = w;
    }

    /// Adds a line to the log, in memory and in `log.jsonl`.
    pub fn note(&self, wake: u64, kind: &str, text: impl Into<String>) {
        self.note_entry(LogEntry {
            t: now_ms(),
            wake,
            kind: kind.into(),
            text: text.into(),
            tx_id: None,
            cid: None,
            amount: None,
        })
    }

    pub fn note_entry(&self, e: LogEntry) {
        log::info!("champion {}: {} {}", self.address, e.kind, e.text);
        if let Ok(mut line) = serde_json::to_vec(&e) {
            line.push(b'\n');
            if let Err(err) = append(&self.dir.join("log.jsonl"), &line) {
                log::warn!("champion {}: the log file: {err}", self.address);
            }
        }
        let mut l = lock(&self.log);
        l.push_back(e);
        while l.len() > LOG_KEEP {
            l.pop_front();
        }
    }

    /// The newest `n` log entries, newest last.
    pub fn log_tail(&self, n: usize) -> Vec<LogEntry> {
        let l = lock(&self.log);
        l.iter().skip(l.len().saturating_sub(n)).cloned().collect()
    }

    pub fn doing(&self) -> Option<String> {
        lock(&self.doing).clone()
    }

    pub fn set_doing(&self, what: Option<&str>) {
        *lock(&self.doing) = what.map(String::from);
    }

    /// What it may still send out today, fees included.
    pub fn left_today(&self, caps: &Caps, now: u64) -> u128 {
        caps.daily.saturating_sub(lock(&self.file).spent_on(utc_day(now)))
    }

    /// Counts `amount` as sent today.
    fn count_spent(&self, amount: u128, now: u64) -> Result<(), String> {
        self.change(|f| {
            let day = utc_day(now);
            let spent = f.spent_on(day).saturating_add(amount);
            f.spent_day = day;
            f.spent_today = spent.to_string();
        })
    }

    /// When the next scheduled wake is due: right away for one that never
    /// woke.
    pub fn next_wake_ms(&self) -> u64 {
        let f = lock(&self.file);
        if f.last_wake_ms == 0 {
            0
        } else {
            f.last_wake_ms.saturating_add(u64::from(f.every_minutes) * 60_000)
        }
    }

    /// Whether the scheduler should wake it now.
    fn due(&self, now: u64) -> bool {
        if !self.unlocked() {
            return false;
        }
        if self.wake_now.load(Ordering::Relaxed) {
            return true;
        }
        lock(&self.file).state == RunState::Running && now >= self.next_wake_ms()
    }

    /// Adds a source read now, or finds the one read before with the same
    /// text; its ID.
    pub fn source_for(&self, url: &str, sha256: &str, trusted: bool, now: u64) -> Result<u32, String> {
        self.change(|f| {
            if let Some(s) = f.sources.iter().find(|s| s.url == url && s.sha256 == sha256) {
                return s.id;
            }
            let id = f.next_source;
            f.next_source += 1;
            f.sources.push(SourceEntry { id, url: url.into(), retrieved_ms: now, sha256: sha256.into(), trusted });
            f.last_read.insert(url.to_string(), sha256.to_string());
            if f.sources.len() > MAX_SOURCES_KEPT {
                f.sources.remove(0);
            }
            id
        })
    }
}

fn append(path: &Path, line: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
    f.write_all(line)
}

/// The champions this computer runs.
pub struct Champions {
    dir: Option<PathBuf>,
    list: Mutex<BTreeMap<Address, Arc<Champion>>>,
    problem: Mutex<Option<String>>,
    /// One PBKDF2 at a time: create, unlock and key exports.
    opening: tokio::sync::Mutex<()>,
    waking: Arc<tokio::sync::Semaphore>,
}

impl Champions {
    /// Loads the champions kept in `data_dir`'s `champions/`. One that
    /// doesn't load is left on disk and named in [`Champions::problem`].
    pub fn load(data_dir: Option<PathBuf>) -> Champions {
        let dir = data_dir.map(|d| d.join("champions"));
        let mut list = BTreeMap::new();
        let mut problems = Vec::new();
        if let Some(d) = &dir {
            if let Ok(entries) = std::fs::read_dir(d) {
                for e in entries.flatten() {
                    match load_one(&e.path()) {
                        Ok(c) => {
                            list.insert(c.address, Arc::new(c));
                        }
                        Err(err) => problems.push(format!("{}: {err}", e.file_name().to_string_lossy())),
                    }
                }
            }
        }
        for p in &problems {
            log::warn!("champions: {p}");
        }
        Champions {
            dir,
            list: Mutex::new(list),
            problem: Mutex::new(if problems.is_empty() { None } else { Some(problems.join("; ")) }),
            opening: tokio::sync::Mutex::new(()),
            waking: Arc::new(tokio::sync::Semaphore::new(MAX_WAKING)),
        }
    }

    pub fn problem(&self) -> Option<String> {
        lock(&self.problem).clone()
    }

    pub fn all(&self) -> Vec<Arc<Champion>> {
        lock(&self.list).values().cloned().collect()
    }

    pub fn get(&self, address: &Address) -> Option<Arc<Champion>> {
        lock(&self.list).get(address).cloned()
    }

    /// Makes a champion: a new wallet sealed under `passphrase`, its
    /// charter, and its file. It starts running, unlocked.
    ///
    /// # Errors
    ///
    /// No data folder, too many champions, a charter or setting it refuses,
    /// a short passphrase, or a file that can't be written.
    pub async fn create(&self, c: NewChampion) -> Result<Arc<Champion>, String> {
        let root = self.dir.clone().ok_or("this service has no data folder for champions")?;
        c.charter.check(&c.name)?;
        check_every(c.every_minutes)?;
        check_model(&c.model)?;
        if let Some(f) = &c.founder {
            Address::parse(f).map_err(|e| format!("founder: {e}"))?;
        }
        if lock(&self.list).len() >= MAX_CHAMPIONS {
            return Err(format!("this computer runs at most {MAX_CHAMPIONS} champions"));
        }
        let _one = self.opening.lock().await;
        // The wallet is made in a folder of its own first, then the folder
        // takes the address's name.
        let tmp = root.join(format!("new-{}", ai_keys::hex::encode(&ai_store::random_bytes(8))));
        let pass = zeroize::Zeroizing::new(c.passphrase.clone());
        let wpath = tmp.join("wallet.json");
        let w = tokio::task::spawn_blocking(move || Wallet::create(&wpath, &pass))
            .await
            .map_err(|e| e.to_string())?
            .map_err(wallet_words)?;
        let address = w.address();
        let dir = root.join(address.to_string());
        std::fs::rename(&tmp, &dir).map_err(|e| format!("the champion's folder: {e}"))?;
        let now = now_ms();
        let file = ChampionFile {
            format: FORMAT,
            name: c.name.trim().to_string(),
            address: address.to_string(),
            founder: c.founder.map(|f| f.trim().to_ascii_lowercase()),
            created_ms: now,
            state: RunState::Running,
            charter_version: 1,
            charter_sha256: ai_keys::hex::encode(&c.charter.hash(c.name.trim())),
            charter: c.charter,
            every_minutes: c.every_minutes,
            model: c.model.trim().to_string(),
            last_wake_ms: 0,
            wakes: 0,
            spent_day: 0,
            spent_today: "0".into(),
            sources: Vec::new(),
            next_source: 1,
            last_read: BTreeMap::new(),
            chain_create_tx: None,
            roots: Vec::new(),
            identity: None,
            founder_identity: None,
        };
        let champion = Arc::new(Champion {
            address,
            dir,
            file: Mutex::new(file),
            key: Mutex::new(Some(Arc::new(w))),
            log: Mutex::new(VecDeque::new()),
            doing: Mutex::new(None),
            waking: tokio::sync::Mutex::new(()),
            wake_now: AtomicBool::new(false),
        });
        champion.change(|_| ())?;
        let f = champion.snapshot();
        champion.note(0, "founder", format!("Made {} with charter version 1, SHA-256 {}.", f.name, f.charter_sha256));
        lock(&self.list).insert(address, champion.clone());
        Ok(champion)
    }

    /// Unlocks a champion's key with its passphrase.
    ///
    /// # Errors
    ///
    /// A wrong passphrase, or a wallet file that can't be read.
    pub async fn unlock(&self, c: &Arc<Champion>, passphrase: String) -> Result<(), String> {
        let w = self.open_wallet(c, passphrase).await?;
        c.set_key(Some(Arc::new(w)));
        Ok(())
    }

    /// The champion's wallet opened from its file with `passphrase`, apart
    /// from the one unlocked: for a key export, which asks again.
    ///
    /// # Errors
    ///
    /// A wrong passphrase, or a wallet file that can't be read.
    pub async fn open_wallet(&self, c: &Arc<Champion>, passphrase: String) -> Result<Wallet, String> {
        let _one = self.opening.lock().await;
        let path = c.wallet_path();
        let pass = zeroize::Zeroizing::new(passphrase);
        let w = tokio::task::spawn_blocking(move || Wallet::unlock(&path, &pass))
            .await
            .map_err(|e| e.to_string())?
            .map_err(wallet_words)?;
        if w.address() != c.address {
            return Err("the wallet file holds another address than the champion's".into());
        }
        Ok(w)
    }
}

fn wallet_words(e: WalletError) -> String {
    e.to_string()
}

fn load_one(dir: &Path) -> Result<Champion, String> {
    let bytes = std::fs::read(dir.join("champion.json")).map_err(|e| format!("champion.json: {e}"))?;
    let file: ChampionFile = serde_json::from_slice(&bytes).map_err(|e| format!("champion.json: {e}"))?;
    if file.format != FORMAT {
        return Err(format!("format {} is not this program's", file.format));
    }
    let address = Address::parse(&file.address).map_err(|e| format!("address: {e}"))?;
    match ai_chain::wallet::address_at(&dir.join("wallet.json")) {
        Ok(Some(a)) if a == address => {}
        Ok(_) => return Err("its wallet file is missing or holds another address".into()),
        Err(e) => return Err(format!("wallet.json: {e}")),
    }
    // The newest lines of the log, for the page.
    let mut log = VecDeque::new();
    if let Ok(text) = std::fs::read_to_string(dir.join("log.jsonl")) {
        for line in text.lines().rev().take(LOG_KEEP) {
            if let Ok(e) = serde_json::from_str::<LogEntry>(line) {
                log.push_front(e);
            }
        }
    }
    Ok(Champion {
        address,
        dir: dir.to_path_buf(),
        file: Mutex::new(file),
        key: Mutex::new(None),
        log: Mutex::new(log),
        doing: Mutex::new(None),
        waking: tokio::sync::Mutex::new(()),
        wake_now: AtomicBool::new(false),
    })
}

/// What the founder gives to make a champion.
pub struct NewChampion {
    pub name: String,
    pub passphrase: String,
    pub charter: Charter,
    pub every_minutes: u32,
    pub model: String,
    pub founder: Option<String>,
}

/// The time between wakes: [`MIN_EVERY`] to [`MAX_EVERY`] minutes.
///
/// # Errors
///
/// A time out of bounds.
pub fn check_every(m: u32) -> Result<(), String> {
    if (MIN_EVERY..=MAX_EVERY).contains(&m) {
        Ok(())
    } else {
        Err(format!("a wake every {MIN_EVERY} minutes to 7 days"))
    }
}

/// A model's name as the network takes it: 1 to 200 printable characters.
///
/// # Errors
///
/// An empty or odd name.
pub fn check_model(m: &str) -> Result<(), String> {
    let m = m.trim();
    if m.is_empty() || m.len() > 200 || m.chars().any(char::is_control) {
        return Err("the model's name on the network, such as qwen3-8b".into());
    }
    Ok(())
}

/// A transaction the champion sent.
#[derive(Clone, Debug)]
pub struct Sent {
    pub op: &'static str,
    pub tx_id: B32,
    pub max_fee: u128,
}

/// Drafts `body` for the champion's wallet through the chain's node,
/// checked as every draft is, signs it while the key is unlocked, and sends
/// it. With `capped`, what it sends out, `amount` and the most fee, must
/// fit what is left of today's cap, and counts toward it; the founder's
/// own acts aren't capped. `need_op` is the operation the chain must list.
///
/// # Errors
///
/// The chain is off or doesn't run the operation, the champion is locked,
/// the cap is used up, or the node or chain refused.
pub async fn send_body(
    state: &crate::ApiState,
    c: &Champion,
    principal: &B32,
    body: Body,
    amount: u128,
    capped: Option<&Caps>,
) -> Result<Sent, String> {
    let d = state.chain().ok_or("the 6529 chain is off on this computer")?;
    let w = c.wallet().ok_or("the champion's key is locked")?;
    let network = crate::chain::signing_network(&d).map_err(|_| "the chain hasn't been read yet".to_string())?;
    let api = d.api();
    let (_, ops, currency) = api.ops().await.map_err(|e| format!("the chain's operations: {e}"))?;
    if currency != register::fake6529() {
        return Err("the chain's currency isn't $fake6529, so the champion sends nothing".into());
    }
    let op = body.op_name();
    if !ops.contains(&body.op_type()) {
        return Err(format!("the chain's rule version doesn't run {op} yet"));
    }
    let limits = register::Limits { max_fee: d.settings().max_fee, ..register::Limits::default() };
    let prepared = register::prepare_as(&api, &network, &c.address, principal, body, limits).await?;
    let max_fee = prepared.tx.header.max_fee;
    let now = now_ms();
    // The chain refuses a frozen or paused champion's transactions, and
    // one past its daily cap, at no fee: said here first, by name.
    if let Some(id) = identity(&c.snapshot()) {
        if ops.contains(&ai_chain::champion::ids::CHAMPION_CREATE) {
            if let Ok((read, Some(v))) = api.state_head(&ai_chain::champion::champion_key(&id)).await {
                if let Ok(rec) = ai_chain::champion::ChampionRecord::decode(&v) {
                    if rec.frozen_at(read.time_ms) {
                        return Err("the chain holds it frozen: its level went below zero".into());
                    }
                    if rec.paused != 0 {
                        return Err("its founder paused it on the chain".into());
                    }
                    let left = rec.left_at(read.time_ms);
                    if amount.saturating_add(max_fee) > left {
                        return Err(format!(
                            "{op} would pass the chain's daily cap: {} $fake6529 left today",
                            amount_text(left)
                        ));
                    }
                }
            }
        }
    }
    if let Some(caps) = capped {
        let out = amount.saturating_add(max_fee);
        let left = c.left_today(caps, now);
        if out > left {
            return Err(format!(
                "{op} would send {} $fake6529 with its most fee, over the {} left of today's cap",
                amount_text(out),
                amount_text(left)
            ));
        }
    }
    let sig = w.sign(&prepared.tx_id)?;
    let signed = prepared.signed(&c.address, &sig)?;
    // Counted before it goes: a submit whose answer is lost may still land.
    if capped.is_some() {
        c.count_spent(amount.saturating_add(max_fee), now)?;
    }
    d.note_body(op, &prepared.tx.body, &c.address, &prepared.tx_id, false);
    let id = api.submit(&signed).await.map_err(|e| {
        if let ai_chain::api::ApiError::Refused { .. } = e {
            d.note_refused(&prepared.tx_id, &e.to_string());
        }
        e.to_string()
    })?;
    if id != prepared.tx_id {
        return Err("the node took the transaction under another txId".into());
    }
    d.note_body(op, &prepared.tx.body, &c.address, &id, true);
    Ok(Sent { op, tx_id: id, max_fee })
}

/// Wakes each champion whose time has come, at most [`MAX_WAKING`] at once,
/// until the task is aborted.
pub fn spawn(state: &Arc<crate::ApiState>) -> tokio::task::JoinHandle<()> {
    let weak = Arc::downgrade(state);
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(TICK).await;
            let Some(state) = weak.upgrade() else { return };
            let now = now_ms();
            // The champions' channels pay for their own requests alone.
            if let Some(d) = state.chain() {
                d.keep_apart(state.champions.all().iter().map(|c| c.address));
            }
            for c in state.champions.all() {
                if !c.due(now) || c.waking.try_lock().is_err() {
                    continue;
                }
                let Ok(permit) = state.champions.waking.clone().try_acquire_owned() else { break };
                let why = if c.wake_now.swap(false, Ordering::Relaxed) { "the founder asked" } else { "its schedule" };
                let st = state.clone();
                tokio::spawn(async move {
                    wake::wake(&st, &c, why).await;
                    drop(permit);
                });
            }
        }
    })
}

/// The champion's identity on the chain, when its founder named one.
pub fn identity(f: &ChampionFile) -> Option<B32> {
    f.identity.as_deref().and_then(|s| ai_keys::hex::decode_fixed::<32>(s).ok())
}

/// The founder's identity on the chain, when the founder named one.
pub fn founder_identity(f: &ChampionFile) -> Option<B32> {
    f.founder_identity.as_deref().and_then(|s| ai_keys::hex::decode_fixed::<32>(s).ok())
}

/// An identity's ID as typed: 0x and 64 hex digits.
///
/// # Errors
///
/// Text of another form.
pub fn check_identity(s: &str) -> Result<String, String> {
    let s = s.trim().to_ascii_lowercase();
    ai_keys::hex::decode_fixed::<32>(&s).map_err(|_| "an identity's ID: 0x and 64 hex digits".to_string())?;
    Ok(s)
}

/// The champion as the page shows it, without what the chain holds.
pub fn view(c: &Champion, now: u64) -> Value {
    let f = c.snapshot();
    let caps = f.charter.check(&f.name).ok();
    let left = caps.as_ref().map(|k| c.left_today(k, now));
    json!({
        "address": f.address,
        "name": f.name,
        "founder": f.founder,
        "createdMs": f.created_ms,
        "state": f.state,
        "unlocked": c.unlocked(),
        "doing": c.doing(),
        "charter": f.charter,
        "charterVersion": f.charter_version,
        "charterSha256": f.charter_sha256,
        "charterText": f.charter.text(&f.name),
        "everyMinutes": f.every_minutes,
        "model": f.model,
        "lastWakeMs": f.last_wake_ms,
        "nextWakeMs": if f.state == RunState::Running && c.unlocked() { Some(c.next_wake_ms().max(now)) } else { None },
        "wakes": f.wakes,
        "spentToday": amount_text(f.spent_on(utc_day(now))),
        "leftToday": left.map(amount_text),
        "chainCreateTx": f.chain_create_tx,
        "roots": f.roots,
        "identity": f.identity,
        "founderIdentity": f.founder_identity,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::champions::knowledge::tests::temp;

    pub(crate) fn sample_new(name: &str) -> NewChampion {
        NewChampion {
            name: name.into(),
            passphrase: "a long passphrase".into(),
            charter: Charter {
                purpose: "Keep notes.".into(),
                sources: vec![charter::Source { url: "https://example.org/".into(), trusted: true }],
                stores: vec![charter::StoreDecl { name: "notes".into(), encrypted: false }],
                limits: charter::Limits::default(),
            },
            every_minutes: 60,
            model: "qwen3-8b".into(),
            founder: Some("0x00000000000000000000000000000000000000aa".into()),
        }
    }

    #[tokio::test]
    async fn a_champion_is_made_kept_and_loaded_again_locked() {
        let d = temp("make");
        let cs = Champions::load(Some(d.clone()));
        let c = cs.create(sample_new("Scribe")).await.unwrap();
        assert!(c.unlocked());
        assert!(c.due(now_ms()), "a new champion wakes at once");
        let f = c.snapshot();
        assert_eq!(f.state, RunState::Running);
        assert_eq!(f.charter_sha256.len(), 64);
        assert_eq!(c.log_tail(5).len(), 1);
        let again = Champions::load(Some(d.clone()));
        let c2 = again.get(&c.address).unwrap();
        assert!(!c2.unlocked(), "a restart locks every key");
        assert!(!c2.due(now_ms()));
        assert_eq!(c2.snapshot(), f);
        assert_eq!(c2.log_tail(5), c.log_tail(5));
        assert!(again.unlock(&c2, "a wrong passphrase".into()).await.is_err());
        again.unlock(&c2, "a long passphrase".into()).await.unwrap();
        assert!(c2.unlocked());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[tokio::test]
    async fn bad_settings_make_no_champion() {
        let d = temp("bad");
        let cs = Champions::load(Some(d.clone()));
        let mut n = sample_new("Scribe");
        n.every_minutes = 1;
        assert!(cs.create(n).await.is_err());
        let mut n = sample_new("Scribe");
        n.passphrase = "short".into();
        assert!(cs.create(n).await.is_err());
        let mut n = sample_new("Scribe");
        n.founder = Some("nope".into());
        assert!(cs.create(n).await.is_err());
        assert!(cs.all().is_empty());
        assert!(Champions::load(None).create(sample_new("x")).await.is_err(), "no data folder");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[tokio::test]
    async fn spending_counts_by_utc_day() {
        let d = temp("spend");
        let cs = Champions::load(Some(d.clone()));
        let c = cs.create(sample_new("Scribe")).await.unwrap();
        let caps = c.snapshot().charter.check("Scribe").unwrap();
        let day = 20_000 * 86_400_000;
        c.count_spent(100, day + 5).unwrap();
        assert_eq!(c.left_today(&caps, day + 6), caps.daily - 100);
        assert_eq!(c.left_today(&caps, day + 86_400_000), caps.daily, "a new day");
        let _ = std::fs::remove_dir_all(&d);
    }
}
