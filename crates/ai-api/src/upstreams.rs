//! Closed models that the person adds in the page: a company's API, such
//! as OpenAI's, Anthropic's or Google's, with the person's own key.
//!
//! Each one the person adds is kept in two files in the data folder:
//! `upstreams.json` names the company, its base URL and the models chosen
//! from its list, and `keys/upstream-<id>.key` holds the key. The key file
//! is 0600 on Unix. On Windows it takes the data folder's ACL, which the
//! service sets again before it writes a key, and the key isn't kept when
//! that fails.
//!
//! The chosen models serve this computer alone, under the ID
//! `<id>/<model>`: on the local surface, to the owner and to app keys that
//! name them. They are never in the engines, which the 6529 AI network
//! reads, and never on the gateway surface. The key goes in a header to
//! the company's own base URL and nowhere else: the client follows no
//! redirect, no log line holds it, and every error from the company is
//! cleared of anything that looks like it before it is passed on.
//!
//! The service also reads each company's model list by itself, with its
//! key: about a minute after it starts, then about once a day
//! ([`Upstreams::spawn_reads`]). The list it last read is kept in
//! `upstreams.json`, so the page can show the models the company added
//! since the person last chose, and the chosen models it no longer lists.
//! A read never changes which models the person chose.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use ai_engines::Secret;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::anthropic;

/// The list of added companies, in the data folder.
pub const FILE: &str = "upstreams.json";

/// The most companies the page may add.
const MAX_UPSTREAMS: usize = 16;
/// The most models a company's list may hold for 6529 AI to read it.
const MAX_LISTED: usize = 5_000;
/// The most bytes of a model list read.
const MAX_LIST_BYTES: usize = 8 << 20;

/// Which kind of API a company has.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "kebab-case")]
pub enum UpstreamKind {
    Openai,
    Anthropic,
    Google,
    /// Any other API in OpenAI's shape, at a base URL the person gives.
    OpenaiCompatible,
}

impl UpstreamKind {
    pub const ALL: [UpstreamKind; 4] =
        [UpstreamKind::Openai, UpstreamKind::Anthropic, UpstreamKind::Google, UpstreamKind::OpenaiCompatible];

    /// The company's name, or None for another API, which the person names.
    pub fn company(self) -> Option<&'static str> {
        match self {
            UpstreamKind::Openai => Some("OpenAI"),
            UpstreamKind::Anthropic => Some("Anthropic"),
            UpstreamKind::Google => Some("Google"),
            UpstreamKind::OpenaiCompatible => None,
        }
    }

    /// The API's base URL, or None for another API.
    pub fn base_url(self) -> Option<&'static str> {
        match self {
            UpstreamKind::Openai => Some("https://api.openai.com/v1"),
            UpstreamKind::Anthropic => Some("https://api.anthropic.com/v1"),
            // Google's OpenAI-compatible API for Gemini.
            UpstreamKind::Google => Some("https://generativelanguage.googleapis.com/v1beta/openai"),
            UpstreamKind::OpenaiCompatible => None,
        }
    }

    fn id(self) -> Option<&'static str> {
        match self {
            UpstreamKind::Openai => Some("openai"),
            UpstreamKind::Anthropic => Some("anthropic"),
            UpstreamKind::Google => Some("google"),
            UpstreamKind::OpenaiCompatible => None,
        }
    }
}

/// One model chosen from a company's list, as `upstreams.json` keeps it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpstreamModel {
    /// The model's name at the company, such as `gpt-4o`.
    pub name: String,
    /// The company's list says it reads images.
    #[serde(default)]
    pub vision: bool,
    /// The most output tokens the company's list gives for it, when it
    /// gives one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u64>,
}

/// One added company, as `upstreams.json` keeps it. The key is never here.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Saved {
    id: String,
    kind: UpstreamKind,
    name: String,
    base_url: String,
    #[serde(default)]
    models: Vec<UpstreamModel>,
    #[serde(default)]
    added_at: u64,
    /// The company's model list as last read, and when: null before the
    /// first read, which a file from before the lists were kept lacks.
    #[serde(default)]
    listed: Vec<UpstreamModel>,
    #[serde(default)]
    listed_at: Option<u64>,
    /// The names in the list when the person last opened Choose models, or
    /// added the company. A model the list holds beyond them is new.
    #[serde(default)]
    seen: Option<Vec<String>>,
}

impl Saved {
    /// The models the list holds that the person hasn't seen in it.
    fn new_models(&self) -> Vec<String> {
        match (&self.seen, self.listed_at) {
            (Some(seen), Some(_)) => {
                self.listed.iter().filter(|m| !seen.contains(&m.name)).map(|m| m.name.clone()).collect()
            }
            _ => Vec::new(),
        }
    }

    /// Whether a chosen model is missing from the list last read.
    fn retired(&self, name: &str) -> bool {
        self.listed_at.is_some() && !self.listed.iter().any(|m| m.name == name)
    }
}

/// What the last check of the key found.
#[derive(Clone, Debug, PartialEq, Eq)]
enum KeyState {
    /// Not checked since the service started.
    Unchecked,
    Accepted,
    /// The company refused it, with what it said.
    Refused(String),
    /// The check didn't get an answer about the key.
    Unknown(String),
    /// The key file is missing or unreadable.
    Missing(String),
}

struct Entry {
    saved: Saved,
    key: Option<Secret>,
    state: KeyState,
    checked_at: Option<u64>,
}

/// Where requests to one closed model go.
#[derive(Clone, Debug)]
pub struct Target {
    /// `<id>/<model>`.
    pub model_id: String,
    pub kind: UpstreamKind,
    /// The company's name, for messages.
    pub company: String,
    pub base_url: String,
    pub key: Secret,
    pub model: UpstreamModel,
}

/// A closed model in `/v1/models`.
#[derive(Clone, Debug)]
pub struct Listed {
    pub model_id: String,
    pub company: String,
    pub vision: bool,
    pub added_at: u64,
    /// The company's list no longer holds it. It stays chosen until the
    /// person unticks it, since a list can drop a model for a while.
    pub retired: bool,
    /// OpenAI's, Anthropic's and Google's chat models take tools; another
    /// API's may or may not.
    pub tools: bool,
}

/// Why adding a company or reading its list failed.
#[derive(Debug, PartialEq, Eq)]
pub enum UpstreamError {
    /// The request itself is wrong; nothing was sent.
    Invalid(String),
    NotFound(String),
    /// The company refused the key.
    Refused(String),
    /// The company didn't answer in time.
    Timeout(String),
    /// No answer about the key: unreachable, an error, or a reply 6529 AI
    /// can't read.
    Failed(String),
    /// The service couldn't keep the change; nothing changed.
    Save(String),
}

impl std::fmt::Display for UpstreamError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (UpstreamError::Invalid(m)
        | UpstreamError::NotFound(m)
        | UpstreamError::Refused(m)
        | UpstreamError::Timeout(m)
        | UpstreamError::Failed(m)
        | UpstreamError::Save(m)) = self;
        f.write_str(m)
    }
}

/// How long the service waits on a company.
#[derive(Clone, Copy, Debug)]
pub struct Timeouts {
    /// For the whole check of a key: the model list.
    pub check: Duration,
    /// For a chat request's answer to start. A long answer then streams
    /// for as long as it takes.
    pub answer: Duration,
}

impl Default for Timeouts {
    fn default() -> Self {
        Timeouts { check: Duration::from_secs(20), answer: Duration::from_secs(300) }
    }
}

/// When the service reads each company's model list by itself.
#[derive(Clone, Copy, Debug)]
pub struct ReadSchedule {
    /// The first read after the start, plus a random part up to half of it.
    pub first: Duration,
    /// The time between reads, plus a random part up to `spread`.
    pub every: Duration,
    pub spread: Duration,
}

impl Default for ReadSchedule {
    /// About a minute after the start, then 23.5 to 24.5 hours apart, at a
    /// random minute, so installs that started together don't all call the
    /// company together.
    fn default() -> Self {
        ReadSchedule {
            first: Duration::from_secs(60),
            every: Duration::from_secs(23 * 3600 + 1800),
            spread: Duration::from_secs(3600),
        }
    }
}

/// A random time from zero up to `d`.
fn random_below(d: Duration) -> Duration {
    let ms = u64::try_from(d.as_millis()).unwrap_or(u64::MAX);
    if ms == 0 {
        return Duration::ZERO;
    }
    let bytes: [u8; 8] = ai_store::random_bytes(8).try_into().unwrap_or([0; 8]);
    Duration::from_millis(u64::from_le_bytes(bytes) % ms)
}

/// The companies added in the page, their keys and their chosen models.
pub struct Upstreams {
    read_only: bool,
    dir: Option<PathBuf>,
    entries: RwLock<Vec<Entry>>,
    /// Held across each change to the files, so two changes can't
    /// interleave.
    writing: Mutex<()>,
    client: reqwest::Client,
    bases: RwLock<HashMap<UpstreamKind, String>>,
    timeouts: RwLock<Timeouts>,
    schedule: RwLock<ReadSchedule>,
    /// Anthropic's replies with tool calls, to send back with the calls'
    /// results.
    turns: Arc<anthropic::Turns>,
}

fn read<T>(l: &RwLock<T>) -> std::sync::RwLockReadGuard<'_, T> {
    l.read().unwrap_or_else(|e| e.into_inner())
}

fn write<T>(l: &RwLock<T>) -> std::sync::RwLockWriteGuard<'_, T> {
    l.write().unwrap_or_else(|e| e.into_inner())
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

impl Upstreams {
    /// Reads the companies kept in `dir`, the data folder, and their keys.
    /// Without a data folder nothing can be added. `client` must follow no
    /// redirect, so a key never goes to another host.
    pub fn load(dir: Option<PathBuf>, client: reqwest::Client) -> Upstreams {
        let (entries, read_only) = dir.as_deref().map(load_entries).unwrap_or_default();
        if read_only {
            log::error!("Company settings are read-only. Check upstreams.json and the company keys, then restart.");
        }
        if !entries.is_empty() {
            let names: Vec<&str> = entries.iter().map(|e| e.saved.name.as_str()).collect();
            log::info!("closed models: {} added in the page, used from this computer alone", names.join(", "));
        }
        Upstreams {
            read_only,
            dir,
            entries: RwLock::new(entries),
            writing: Mutex::new(()),
            client,
            bases: RwLock::new(HashMap::new()),
            timeouts: RwLock::new(Timeouts::default()),
            schedule: RwLock::new(ReadSchedule::default()),
            turns: Arc::new(anthropic::Turns::default()),
        }
    }

    fn check_writable(&self) -> Result<(), UpstreamError> {
        if self.read_only {
            return Err(UpstreamError::Save(
                "Check upstreams.json and the company keys, then restart the service.".into(),
            ));
        }
        Ok(())
    }

    /// Points `kind` at another base URL, HTTPS or plain HTTP to loopback.
    /// The tests point it at a fake company on loopback; the service never
    /// calls it.
    pub fn set_base(&self, kind: UpstreamKind, base_url: &str) -> Result<(), String> {
        let url = check_base_url(base_url)?;
        write(&self.bases).insert(kind, url);
        Ok(())
    }

    /// Changes how long the service waits; the tests shorten it.
    pub fn set_timeouts(&self, t: Timeouts) {
        *write(&self.timeouts) = t;
    }

    pub fn timeouts(&self) -> Timeouts {
        *read(&self.timeouts)
    }

    /// Changes when the lists are read by themselves; the tests shorten it.
    /// It counts from the next wait on.
    pub fn set_schedule(&self, s: ReadSchedule) {
        *write(&self.schedule) = s;
    }

    /// Starts reading each company's model list by itself, as
    /// [`ReadSchedule`] says: about a minute after now, then about once a
    /// day. Each read is the request [`Upstreams::refresh`] makes. The task
    /// ends once the service lets go of the companies.
    pub fn spawn_reads(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        let me = Arc::downgrade(self);
        tokio::spawn(async move {
            let first = me.upgrade().map(|u| *read(&u.schedule)).unwrap_or_default().first;
            tokio::time::sleep(first + random_below(first / 2)).await;
            loop {
                let Some(ups) = me.upgrade() else { return };
                ups.read_all().await;
                let s = *read(&ups.schedule);
                drop(ups);
                tokio::time::sleep(s.every + random_below(s.spread)).await;
            }
        })
    }

    /// Reads every company's model list once, and keeps each list that
    /// comes. A refused key shows in the key's state. A network error or a
    /// timeout changes nothing, and the next read tries again. The chosen
    /// models never change.
    pub async fn read_all(&self) {
        if self.read_only {
            return;
        }
        let companies: Vec<(String, UpstreamKind, String, String, Secret)> = read(&self.entries)
            .iter()
            .filter_map(|e| {
                let key = e.key.clone()?;
                Some((e.saved.id.clone(), e.saved.kind, e.saved.name.clone(), e.saved.base_url.clone(), key))
            })
            .collect();
        for (id, kind, name, base, key) in companies {
            match self.list(kind, &name, &base, &key).await {
                Ok(listed) => match self.keep_list(&id, listed, false) {
                    Ok(said) => log::info!("closed models: read {name}'s model list: {said}"),
                    Err(e) => log::warn!("closed models: {e}"),
                },
                Err(UpstreamError::Refused(m)) => {
                    log::warn!("closed models: {m}; Settings shows it");
                    self.set_state(&id, KeyState::Refused(m));
                }
                Err(e) => {
                    log::info!("closed models: {name}'s model list didn't come ({e}); the next daily read tries again")
                }
            }
        }
    }

    fn set_state(&self, id: &str, state: KeyState) {
        if let Some(e) = write(&self.entries).iter_mut().find(|e| e.saved.id == id) {
            e.state = state;
            e.checked_at = Some(now());
        }
    }

    /// Keeps a list the company just gave, in memory and in
    /// `upstreams.json`. With `seen_now`, the person sees the list now, so
    /// none of its models count as new. Says what the list holds.
    fn keep_list(&self, id: &str, listed: Vec<UpstreamModel>, seen_now: bool) -> Result<String, UpstreamError> {
        self.check_writable()?;
        let dir = self.dir.clone().ok_or_else(|| not_added(id))?;
        let _w = self.writing.lock().unwrap_or_else(|e| e.into_inner());
        let mut next: Vec<Saved> = read(&self.entries).iter().map(|e| e.saved.clone()).collect();
        let s = next.iter_mut().find(|s| s.id == id).ok_or_else(|| not_added(id))?;
        if seen_now || s.seen.is_none() {
            s.seen = Some(listed.iter().map(|m| m.name.clone()).collect());
        }
        s.listed = listed;
        s.listed_at = Some(now());
        let kept = s.clone();
        save_list(&dir, &next).map_err(UpstreamError::Save)?;
        let said = format!(
            "{} models, {} new since Choose models was last opened, {} chosen ones no longer listed",
            kept.listed.len(),
            kept.new_models().len(),
            kept.models.iter().filter(|m| kept.retired(&m.name)).count()
        );
        if let Some(e) = write(&self.entries).iter_mut().find(|e| e.saved.id == id) {
            e.saved = kept;
            e.state = KeyState::Accepted;
            e.checked_at = Some(now());
        }
        Ok(said)
    }

    /// Anthropic's recent replies with tool calls.
    pub(crate) fn anthropic_turns(&self) -> Arc<anthropic::Turns> {
        self.turns.clone()
    }

    pub(crate) fn client(&self) -> &reqwest::Client {
        &self.client
    }

    fn base_of(&self, kind: UpstreamKind) -> Option<String> {
        read(&self.bases).get(&kind).cloned().or_else(|| kind.base_url().map(str::to_string))
    }

    /// The closed models that take requests, in the order they were added.
    pub fn models(&self) -> Vec<Listed> {
        read(&self.entries)
            .iter()
            .filter(|e| e.key.is_some())
            .flat_map(|e| {
                e.saved.models.iter().map(|m| Listed {
                    model_id: format!("{}/{}", e.saved.id, m.name),
                    company: e.saved.name.clone(),
                    vision: m.vision,
                    added_at: e.saved.added_at,
                    retired: e.saved.retired(&m.name),
                    tools: e.saved.kind != UpstreamKind::OpenaiCompatible,
                })
            })
            .collect()
    }

    /// Where a request for `model_id` goes, if it names a chosen model.
    pub fn find(&self, model_id: &str) -> Option<Target> {
        let (id, name) = model_id.split_once('/')?;
        let entries = read(&self.entries);
        let e = entries.iter().find(|e| e.saved.id == id)?;
        let model = e.saved.models.iter().find(|m| m.name == name)?.clone();
        Some(Target {
            model_id: model_id.to_string(),
            kind: e.saved.kind,
            company: e.saved.name.clone(),
            base_url: e.saved.base_url.clone(),
            key: e.key.clone()?,
            model,
        })
    }

    /// Every added company, for the page. Never the key.
    pub fn views(&self) -> Vec<UpstreamView> {
        read(&self.entries).iter().map(view).collect()
    }

    pub fn view(&self, id: &str) -> Option<UpstreamView> {
        read(&self.entries).iter().find(|e| e.saved.id == id).map(view)
    }

    /// What the page offers to add: each kind, its company and base URL.
    pub fn kinds(&self) -> Vec<KindView> {
        UpstreamKind::ALL
            .iter()
            .map(|k| KindView {
                kind: *k,
                company: k.company().map(str::to_string),
                base_url: self.base_of(*k).filter(|_| *k != UpstreamKind::OpenaiCompatible),
                added: k.id().is_some_and(|id| read(&self.entries).iter().any(|e| e.saved.id == id)),
            })
            .collect()
    }

    /// Checks the key with one call to the company's model list, and keeps
    /// the company and its key only when the company accepts it. Returns
    /// the company and its list, from which the page chooses models.
    pub async fn add(&self, body: AddUpstreamBody) -> Result<(UpstreamView, Vec<AvailableModel>), UpstreamError> {
        self.check_writable()?;
        let dir = self.dir.clone().ok_or_else(|| {
            UpstreamError::Invalid("this service has no data folder to keep a key in, so it can't add a company".into())
        })?;
        let key = check_key(&body.key).map_err(UpstreamError::Invalid)?;
        let (name, base_url, wanted_id) = match body.kind {
            UpstreamKind::OpenaiCompatible => {
                let name = check_name(body.name.as_deref().unwrap_or(""))?;
                let base = body.base_url.as_deref().unwrap_or("");
                let base = check_base_url(base).map_err(UpstreamError::Invalid)?;
                let id = slug(&name);
                (name, base, id)
            }
            k => {
                if body.base_url.is_some() {
                    return Err(UpstreamError::Invalid(format!(
                        "{} has its own base URL; give one only for another OpenAI-compatible API",
                        k.company().unwrap_or("")
                    )));
                }
                let base = self.base_of(k).unwrap_or_default();
                (k.company().unwrap_or("").to_string(), base, k.id().unwrap_or("").to_string())
            }
        };
        let id = {
            let entries = read(&self.entries);
            if entries.len() >= MAX_UPSTREAMS {
                return Err(UpstreamError::Invalid(format!("at most {MAX_UPSTREAMS} companies; remove one first")));
            }
            if body.kind != UpstreamKind::OpenaiCompatible {
                if entries.iter().any(|e| e.saved.id == wanted_id) {
                    return Err(UpstreamError::Invalid(format!(
                        "{name} is added already; to change its key, remove it and add it again"
                    )));
                }
                wanted_id
            } else {
                free_id(&wanted_id, |id| entries.iter().any(|e| e.saved.id == id))
            }
        };
        let listed = self.list(body.kind, &name, &base_url, &key).await?;
        // On Windows the key file takes the data folder's ACL, so the
        // folder is made the user's alone again first, in case someone
        // loosened it. It runs whoami and icacls, off the async threads.
        #[cfg(windows)]
        {
            let d = dir.clone();
            tokio::task::spawn_blocking(move || crate::discovery::make_data_folder_private(&d))
                .await
                .map_err(|e| UpstreamError::Save(e.to_string()))?
                .map_err(|e| {
                    UpstreamError::Save(format!(
                        "cannot make {} readable by your account alone ({e}), so the key was not kept; move the data folder under %LOCALAPPDATA%",
                        dir.display()
                    ))
                })?;
        }

        let saved = Saved {
            id: id.clone(),
            kind: body.kind,
            name: name.clone(),
            base_url,
            models: vec![],
            added_at: now(),
            listed: listed.clone(),
            listed_at: Some(now()),
            seen: Some(listed.iter().map(|m| m.name.clone()).collect()),
        };
        let _w = self.writing.lock().unwrap_or_else(|e| e.into_inner());
        if read(&self.entries).iter().any(|e| e.saved.id == id) {
            return Err(UpstreamError::Invalid(format!("{name} was added meanwhile; read the list again")));
        }
        save_key(&dir, &id, &key).map_err(UpstreamError::Save)?;
        let mut next: Vec<Saved> = read(&self.entries).iter().map(|e| e.saved.clone()).collect();
        next.push(saved.clone());
        if let Err(e) = save_list(&dir, &next) {
            let _ = std::fs::remove_file(key_path(&dir, &id));
            return Err(UpstreamError::Save(e));
        }
        let entry = Entry { saved, key: Some(key), state: KeyState::Accepted, checked_at: Some(now()) };
        let v = view(&entry);
        write(&self.entries).push(entry);
        log::info!("closed models: added {name} ({id}); its key is in keys/upstream-{id}.key");
        Ok((v, available(&listed, &[], None)))
    }

    /// Reads the company's model list again with its key, which also checks
    /// the key, and keeps what the check found. The person opened Choose
    /// models: the models new to them are marked in the answer, and none
    /// counts as new after it.
    pub async fn refresh(&self, id: &str) -> Result<Vec<AvailableModel>, UpstreamError> {
        self.check_writable()?;
        let (kind, name, base, key) = {
            let entries = read(&self.entries);
            let e = entries.iter().find(|e| e.saved.id == id).ok_or_else(|| not_added(id))?;
            let key = e.key.clone().ok_or_else(|| {
                UpstreamError::Failed(format!(
                    "the key of {} is missing from keys/upstream-{id}.key; remove {} and add it again",
                    e.saved.name, e.saved.name
                ))
            })?;
            (e.saved.kind, e.saved.name.clone(), e.saved.base_url.clone(), key)
        };
        match self.list(kind, &name, &base, &key).await {
            Ok(listed) => {
                let before = read(&self.entries)
                    .iter()
                    .find(|e| e.saved.id == id)
                    .map(|e| e.saved.clone())
                    .ok_or_else(|| not_added(id))?;
                let shown = available(&listed, &before.models, before.seen.as_deref());
                self.keep_list(id, listed, true)?;
                Ok(shown)
            }
            Err(e) => {
                self.set_state(
                    id,
                    match &e {
                        UpstreamError::Refused(m) => KeyState::Refused(m.clone()),
                        other => KeyState::Unknown(other.to_string()),
                    },
                );
                Err(e)
            }
        }
    }

    /// Shows `models`, by their names at the company, in Chat and
    /// `/v1/models`, and no other model of the company. Each must be in the
    /// company's list as last read, or chosen already: a chosen model the
    /// list dropped stays until the person unticks it. A company whose list
    /// was never read has it read first.
    pub async fn choose(&self, id: &str, models: &[String]) -> Result<UpstreamView, UpstreamError> {
        self.check_writable()?;
        let dir = self.dir.clone().ok_or_else(|| not_added(id))?;
        if models.len() > 200 {
            return Err(UpstreamError::Invalid("choose at most 200 models".into()));
        }
        let saved_of = || read(&self.entries).iter().find(|e| e.saved.id == id).map(|e| e.saved.clone());
        let mut saved = saved_of().ok_or_else(|| not_added(id))?;
        if saved.listed_at.is_none() && !models.is_empty() {
            self.refresh(id).await?;
            saved = saved_of().ok_or_else(|| not_added(id))?;
        }
        let mut chosen: Vec<UpstreamModel> = Vec::new();
        for name in models {
            let m = saved.listed.iter().chain(&saved.models).find(|m| &m.name == name).ok_or_else(|| {
                UpstreamError::Invalid(format!("the company's list has no model named {name}; read its list again"))
            })?;
            if !chosen.iter().any(|c| c.name == m.name) {
                chosen.push(m.clone());
            }
        }
        let _w = self.writing.lock().unwrap_or_else(|e| e.into_inner());
        let mut next: Vec<Saved> = read(&self.entries).iter().map(|e| e.saved.clone()).collect();
        let s = next.iter_mut().find(|s| s.id == id).ok_or_else(|| not_added(id))?;
        s.models = chosen.clone();
        save_list(&dir, &next).map_err(UpstreamError::Save)?;
        let mut entries = write(&self.entries);
        let e = entries.iter_mut().find(|e| e.saved.id == id).ok_or_else(|| not_added(id))?;
        e.saved.models = chosen;
        log::info!("closed models: {} now shows {} of its models", e.saved.name, e.saved.models.len());
        Ok(view(e))
    }

    /// Forgets a company: its models leave Chat and `/v1/models` at once,
    /// and its key file is deleted.
    pub fn remove(&self, id: &str) -> Result<UpstreamView, UpstreamError> {
        self.check_writable()?;
        let dir = self.dir.clone().ok_or_else(|| not_added(id))?;
        let _w = self.writing.lock().unwrap_or_else(|e| e.into_inner());
        let (gone, next): (Vec<Saved>, Vec<Saved>) =
            read(&self.entries).iter().map(|e| e.saved.clone()).partition(|s| s.id == id);
        if gone.is_empty() {
            return Err(not_added(id));
        }
        save_list(&dir, &next).map_err(UpstreamError::Save)?;
        let removed = {
            let mut entries = write(&self.entries);
            let i = entries.iter().position(|e| e.saved.id == id).ok_or_else(|| not_added(id))?;
            entries.remove(i)
        };
        let path = key_path(&dir, id);
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => log::warn!("closed models: cannot delete {}: {e}; delete it by hand", path.display()),
        }
        log::info!("closed models: removed {} ({id}) and its key", removed.saved.name);
        Ok(view(&removed))
    }

    /// The company's model list, read with `key`.
    async fn list(
        &self,
        kind: UpstreamKind,
        company: &str,
        base: &str,
        key: &Secret,
    ) -> Result<Vec<UpstreamModel>, UpstreamError> {
        let limit = self.timeouts().check;
        let req = match kind {
            UpstreamKind::Anthropic => anthropic_headers(self.client.get(format!("{base}/models?limit=1000")), key),
            _ => self.client.get(format!("{base}/models")).bearer_auth(key.expose()),
        };
        let fetched =
            tokio::time::timeout(limit, async {
                let mut resp = req.send().await.map_err(|e| {
                    UpstreamError::Failed(format!("cannot reach {company} at {base}: {}", without_key(&e, key)))
                })?;
                let status = resp.status().as_u16();
                let mut body = Vec::new();
                while let Some(chunk) = resp.chunk().await.map_err(|e| {
                    UpstreamError::Failed(format!("{company}'s answer broke off: {}", without_key(&e, key)))
                })? {
                    if body.len() + chunk.len() > MAX_LIST_BYTES {
                        return Err(UpstreamError::Failed(format!("{company}'s model list is over 8 MiB")));
                    }
                    body.extend_from_slice(&chunk);
                }
                Ok((status, body))
            })
            .await;
        let (status, body) = match fetched {
            Ok(r) => r?,
            Err(_) => {
                return Err(UpstreamError::Timeout(format!(
                    "{company} did not answer within {} s at {base}",
                    limit.as_secs_f32()
                )))
            }
        };
        let said = || message_of(&body).map(|m| format!(": {}", redact(&m, key))).unwrap_or_default();
        match status {
            200..=299 => {}
            // Google answers a key it doesn't know with 400.
            400 | 401 | 403 => {
                return Err(UpstreamError::Refused(format!("{company} refused the key (HTTP {status}){}", said())))
            }
            300..=399 => {
                return Err(UpstreamError::Failed(format!(
                    "{company} answered HTTP {status}, a redirect; 6529 AI follows none, so the key never goes to another host. Check the base URL"
                )))
            }
            404 => {
                return Err(UpstreamError::Failed(format!(
                    "{company} has no model list at {base}/models (HTTP 404); check the base URL"
                )))
            }
            _ => return Err(UpstreamError::Failed(format!("{company} answered HTTP {status}{}", said()))),
        }
        parse_list(kind, &body).map_err(|e| UpstreamError::Failed(format!("{company}'s model list: {e}")))
    }
}

/// `x-api-key` and the API version, which Anthropic's API wants in place
/// of a bearer token.
pub(crate) fn anthropic_headers(rb: reqwest::RequestBuilder, key: &Secret) -> reqwest::RequestBuilder {
    rb.header("x-api-key", key.expose()).header("anthropic-version", anthropic::VERSION)
}

/// reqwest's message names the URL, which holds no key; the key is taken
/// out all the same.
pub(crate) fn without_key(e: &reqwest::Error, key: &Secret) -> String {
    redact(&e.to_string(), key)
}

fn not_added(id: &str) -> UpstreamError {
    UpstreamError::NotFound(format!("no company with the ID {id} is added"))
}

/// The models the page may choose from: the list, each marked when it is
/// chosen and when `seen`, the names the person saw before, lacks it. Then
/// each chosen model the list no longer holds, so the person can untick it.
fn available(listed: &[UpstreamModel], chosen: &[UpstreamModel], seen: Option<&[String]>) -> Vec<AvailableModel> {
    let mut out: Vec<AvailableModel> = listed
        .iter()
        .map(|m| AvailableModel {
            name: m.name.clone(),
            vision: m.vision,
            chosen: chosen.iter().any(|c| c.name == m.name),
            retired: false,
            new_model: seen.is_some_and(|s| !s.contains(&m.name)),
        })
        .collect();
    out.extend(chosen.iter().filter(|c| !listed.iter().any(|m| m.name == c.name)).map(|c| AvailableModel {
        name: c.name.clone(),
        vision: c.vision,
        chosen: true,
        retired: true,
        new_model: false,
    }));
    out
}

/// A company's model list: OpenAI's shape, `{"data": [{"id": ...}]}`,
/// which Anthropic's list also has, with `max_tokens` and `capabilities`.
fn parse_list(kind: UpstreamKind, body: &[u8]) -> Result<Vec<UpstreamModel>, String> {
    let v: Value = serde_json::from_slice(body).map_err(|e| format!("not JSON: {e}"))?;
    let data = v.get("data").and_then(Value::as_array).ok_or("no data list")?;
    let mut out: Vec<UpstreamModel> = Vec::new();
    for m in data.iter().take(MAX_LISTED) {
        let Some(id) = m.get("id").and_then(Value::as_str) else { continue };
        // Google's list names each model `models/<name>`; requests name it
        // without the prefix.
        let name = id.strip_prefix("models/").unwrap_or(id);
        if check_model_name(name).is_err() || out.iter().any(|o| o.name == name) {
            continue;
        }
        let vision = match kind {
            // Every Claude model since Claude 3 reads images; the list says
            // so for each one that has `capabilities`.
            UpstreamKind::Anthropic => m
                .get("capabilities")
                .and_then(|c| c.get("image_input"))
                .and_then(|c| c.get("supported"))
                .and_then(Value::as_bool)
                .unwrap_or(true),
            // Every Gemini model reads images.
            UpstreamKind::Google => name.starts_with("gemini"),
            // OpenAI's list, and other OpenAI-compatible lists, don't say.
            _ => false,
        };
        let max_tokens = m.get("max_tokens").and_then(Value::as_u64).filter(|_| kind == UpstreamKind::Anthropic);
        out.push(UpstreamModel { name: name.to_string(), vision, max_tokens });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

/// The message in a company's error: OpenAI's and Anthropic's
/// `{"error": {"message"}}`, Google's list of those, or a plain
/// `message`. At most 300 characters.
pub(crate) fn message_of(body: &[u8]) -> Option<String> {
    let v: Value = serde_json::from_slice(body).ok()?;
    let v = match &v {
        Value::Array(list) => list.first()?.clone(),
        _ => v,
    };
    let m = v
        .get("error")
        .and_then(|e| e.get("message").or(Some(e)))
        .and_then(Value::as_str)
        .or_else(|| v.get("message").and_then(Value::as_str))?;
    let m: String = m.chars().filter(|c| !c.is_control()).take(300).collect();
    (!m.trim().is_empty()).then_some(m)
}

/// `text` with the key, and anything that looks like part of it, taken
/// out. OpenAI's answer to a wrong key shows its first and last letters
/// with stars between, so a word with a run of stars goes too, and so
/// does a word that ends in the key's last 4 letters.
pub fn redact(text: &str, key: &Secret) -> String {
    let key = key.expose();
    let text = if key.is_empty() { text.to_string() } else { text.replace(key, "[key]") };
    let tail: Option<String> = (key.chars().count() >= 12).then(|| key.chars().skip(key.chars().count() - 4).collect());
    let mut out = String::with_capacity(text.len());
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut String| {
        let bare = word.trim_matches(|c: char| !c.is_alphanumeric() && c != '*' && c != '-' && c != '_');
        let masked = bare.contains("***") || tail.as_deref().is_some_and(|t| bare.len() > 4 && bare.ends_with(t));
        if masked && !bare.is_empty() {
            out.push_str(&word.replacen(bare, "[key]", 1));
        } else {
            out.push_str(word);
        }
        word.clear();
    };
    for c in text.chars() {
        if c.is_whitespace() || c == '"' || c == '\'' {
            flush(&mut word, &mut out);
            out.push(c);
        } else {
            word.push(c);
        }
    }
    flush(&mut word, &mut out);
    out
}

/// A key as the company gives it: one line of printable characters, at
/// most 4,096 bytes.
fn check_key(key: &str) -> Result<Secret, String> {
    let key = key.trim();
    if key.is_empty() {
        return Err("paste the API key".into());
    }
    if key.len() > 4096 || !key.bytes().all(|b| (0x21..=0x7e).contains(&b)) {
        return Err("the key must be one line of letters, digits and signs, as the company gives it".into());
    }
    Ok(Secret::new(key))
}

fn check_name(name: &str) -> Result<String, UpstreamError> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 40 || name.chars().any(char::is_control) {
        return Err(UpstreamError::Invalid("name the API in 1 to 40 characters, such as the company's name".into()));
    }
    if slug(name).is_empty() {
        return Err(UpstreamError::Invalid("the name needs a letter or a digit".into()));
    }
    Ok(name.to_string())
}

fn check_model_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name.len() > 200 || name.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("a model name is 1 to 200 characters with no spaces".into());
    }
    Ok(())
}

/// An API's base URL: HTTPS, or plain HTTP to this computer's loopback,
/// with no user, query or fragment. The trailing slash goes.
pub fn check_base_url(url: &str) -> Result<String, String> {
    let url = url.trim().trim_end_matches('/');
    let parsed = reqwest::Url::parse(url).map_err(|e| format!("the base URL {url:?} doesn't read as a URL: {e}"))?;
    let allowed = parsed.scheme() == "https" || (parsed.scheme() == "http" && ai_models::is_loopback_http(url));
    if !allowed {
        return Err(
            "the base URL must start with https:// (plain http:// only to 127.0.0.1, [::1] or localhost)".into()
        );
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("the base URL must not hold a user name or password; the key goes in its own box".into());
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err("the base URL must not have a query (?) or a fragment (#); the key goes in its own box".into());
    }
    if parsed.host_str().unwrap_or("").is_empty() {
        return Err("the base URL needs a host".into());
    }
    Ok(url.to_string())
}

/// An ID from a name: lowercase letters, digits and hyphens.
fn slug(name: &str) -> String {
    let mut s = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            s.push(c.to_ascii_lowercase());
        } else if !s.ends_with('-') && !s.is_empty() {
            s.push('-');
        }
    }
    let s: String = s.trim_end_matches('-').chars().take(32).collect();
    s.trim_end_matches('-').to_string()
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 40 && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// The ID for another API: `wanted`, or `wanted-2`, `wanted-3` and so on,
/// the first one not taken. The three companies' own IDs stay theirs.
fn free_id(wanted: &str, taken: impl Fn(&str) -> bool) -> String {
    let reserved = |id: &str| UpstreamKind::ALL.iter().any(|k| k.id() == Some(id));
    let mut n = 1;
    loop {
        let id = if n == 1 { wanted.to_string() } else { format!("{wanted}-{n}") };
        if !taken(&id) && !reserved(&id) {
            return id;
        }
        n += 1;
    }
}

fn key_path(dir: &Path, id: &str) -> PathBuf {
    dir.join("keys").join(format!("upstream-{id}.key"))
}

/// Writes the key, 0600 on Unix; on Windows the caller has made the data
/// folder the user's alone first.
fn save_key(dir: &Path, id: &str, key: &Secret) -> Result<(), String> {
    let path = key_path(dir, id);
    let mut bytes = key.expose().as_bytes().to_vec();
    bytes.push(b'\n');
    ai_keys::files::write_private(&path, &bytes)
        .map_err(|e| format!("cannot write {}: {e}; the key was not kept", path.display()))
}

fn save_list(dir: &Path, list: &[Saved]) -> Result<(), String> {
    let path = dir.join(FILE);
    let mut bytes = serde_json::to_vec_pretty(list).map_err(|e| e.to_string())?;
    bytes.push(b'\n');
    ai_keys::files::write_private(&path, &bytes)
        .map_err(|e| format!("cannot write {}: {e}; nothing changed", path.display()))
}

// A missing list can mean first use, or a lost list with keys still on disk.
fn first_use(dir: &Path) -> bool {
    if !matches!(dir.join(FILE).symlink_metadata(), Err(e) if e.kind() == std::io::ErrorKind::NotFound) {
        return false;
    }
    match std::fs::read_dir(dir.join("keys")) {
        Ok(mut files) => files.all(|file| {
            file.is_ok_and(|f| {
                let name = f.file_name();
                let name = name.to_string_lossy();
                !(name.starts_with("upstream-") && name.ends_with(".key"))
            })
        }),
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
    }
}

/// Returns the entries we can use and whether the list must stay read-only.
fn load_entries(dir: &Path) -> (Vec<Entry>, bool) {
    let path = dir.join(FILE);
    let saved: Vec<Saved> = match std::fs::read(&path) {
        Ok(bytes) => match serde_json::from_slice(&bytes) {
            Ok(list) => list,
            Err(e) => {
                log::error!("{} is not a list of closed models' APIs ({e})", path.display());
                return (Vec::new(), true);
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && first_use(dir) => return (Vec::new(), false),
        Err(e) => {
            log::error!("cannot read {}: {e}", path.display());
            return (Vec::new(), true);
        }
    };
    let count = saved.len();
    let mut out: Vec<Entry> = Vec::new();
    for s in saved {
        // The ID names a file, so it holds nothing but a plain name.
        if !valid_id(&s.id) || out.iter().any(|e| e.saved.id == s.id) || check_base_url(&s.base_url).is_err() {
            log::error!("{}: the entry {:?} is not valid; leaving it out", path.display(), s.id);
            continue;
        }
        let kp = key_path(dir, &s.id);
        keep_private(&kp);
        let (key, state) = match std::fs::read_to_string(&kp) {
            Ok(text) => match check_key(&text) {
                Ok(k) => (Some(k), KeyState::Unchecked),
                Err(e) => (None, KeyState::Missing(format!("{} holds no key: {e}", kp.display()))),
            },
            Err(e) => (None, KeyState::Missing(format!("cannot read {}: {e}", kp.display()))),
        };
        if let KeyState::Missing(why) = &state {
            log::error!("closed models: {}: {why}; remove it in Settings and add it again", s.name);
        }
        out.push(Entry { saved: s, key, state, checked_at: None });
    }
    let incomplete = out.len() != count;
    (out, incomplete)
}

/// A key file someone loosened by hand goes back to its owner only.
#[cfg(unix)]
fn keep_private(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    if let Ok(meta) = std::fs::metadata(path) {
        if meta.permissions().mode() & 0o077 != 0 {
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        }
    }
}

#[cfg(not(unix))]
fn keep_private(_: &Path) {}

fn view(e: &Entry) -> UpstreamView {
    let (state, detail) = match &e.state {
        KeyState::Unchecked => ("unchecked", None),
        KeyState::Accepted => ("accepted", None),
        KeyState::Refused(m) => ("refused", Some(m.clone())),
        KeyState::Unknown(m) => ("unknown", Some(m.clone())),
        KeyState::Missing(m) => ("missing", Some(m.clone())),
    };
    UpstreamView {
        id: e.saved.id.clone(),
        kind: e.saved.kind,
        name: e.saved.name.clone(),
        base_url: e.saved.base_url.clone(),
        models: e
            .saved
            .models
            .iter()
            .map(|m| UpstreamModelView {
                id: format!("{}/{}", e.saved.id, m.name),
                name: m.name.clone(),
                vision: m.vision,
                retired: e.saved.retired(&m.name),
            })
            .collect(),
        new_models: e.saved.new_models(),
        listed_at: e.saved.listed_at,
        key: state,
        key_detail: detail,
        checked_at: e.checked_at,
        added_at: e.saved.added_at,
    }
}

/// `POST /ai/v1/upstreams`.
#[derive(Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AddUpstreamBody {
    pub kind: UpstreamKind,
    pub key: String,
    /// For another OpenAI-compatible API: its name in the page.
    #[cfg_attr(test, ts(optional))]
    pub name: Option<String>,
    /// For another OpenAI-compatible API: its base URL, such as
    /// `https://api.example.com/v1`.
    #[cfg_attr(test, ts(optional))]
    pub base_url: Option<String>,
}

/// `POST /ai/v1/upstreams/{id}/models`: the models to show, by their
/// names at the company.
#[derive(Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChooseModelsBody {
    pub models: Vec<String>,
}

/// One added company, as the page shows it. Never the key.
#[derive(Clone, Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct UpstreamView {
    /// The prefix of its models' IDs, such as `openai`.
    pub id: String,
    pub kind: UpstreamKind,
    pub name: String,
    pub base_url: String,
    pub models: Vec<UpstreamModelView>,
    /// The models its list holds that weren't in it when the person last
    /// opened Choose models.
    pub new_models: Vec<String>,
    /// Unix seconds of the list last read, null before the first read.
    pub listed_at: Option<u64>,
    /// What the last check found.
    #[cfg_attr(test, ts(type = "\"unchecked\" | \"accepted\" | \"refused\" | \"unknown\" | \"missing\""))]
    pub key: &'static str,
    pub key_detail: Option<String>,
    /// Unix seconds of the last check, null before one since the start.
    pub checked_at: Option<u64>,
    pub added_at: u64,
}

/// A chosen model, as the page shows it.
#[derive(Clone, Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct UpstreamModelView {
    /// The ID in `/v1/models`, such as `openai/gpt-4o`.
    pub id: String,
    /// The name at the company, such as `gpt-4o`.
    pub name: String,
    pub vision: bool,
    /// The company's list no longer holds it. It stays chosen until the
    /// person unticks it.
    pub retired: bool,
}

/// A model in the company's list, for choosing.
#[derive(Clone, Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct AvailableModel {
    pub name: String,
    /// The company's list says it reads images.
    pub vision: bool,
    pub chosen: bool,
    /// Chosen, and no longer in the company's list.
    pub retired: bool,
    /// In the list, and not in it when the person last opened Choose models.
    pub new_model: bool,
}

/// A kind the page offers to add.
#[derive(Clone, Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct KindView {
    pub kind: UpstreamKind,
    /// The company's name; null for another OpenAI-compatible API.
    pub company: Option<String>,
    pub base_url: Option<String>,
    /// Whether the company is added already.
    pub added: bool,
}

/// `GET /ai/v1/upstreams`.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct UpstreamsReply {
    pub data: Vec<UpstreamView>,
    pub kinds: Vec<KindView>,
}

/// `POST /ai/v1/upstreams` and `GET /ai/v1/upstreams/{id}/available`: the
/// company, and the models its list holds.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct UpstreamModelsReply {
    pub upstream: UpstreamView,
    pub available: Vec<AvailableModel>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn restart(dir: &Path) -> Upstreams {
        let client = reqwest::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).build().unwrap();
        Upstreams::load(Some(dir.to_owned()), client)
    }

    #[tokio::test]
    async fn an_incomplete_company_list_blocks_edits_and_daily_saves_until_repaired() {
        use std::fs;
        let dir = std::env::temp_dir().join(format!("ai-upstream-repair-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join(FILE);
        let key = key_path(&dir, "one");
        fs::create_dir(dir.join("keys")).unwrap();
        fs::write(&key, b"synthetic").unwrap();
        let mock = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        mock.set_nonblocking(true).unwrap();
        let base = format!("http://{}", mock.local_addr().unwrap());
        let mut companies = serde_json::json!([
            {"id":"one", "kind":"openai-compatible", "name":"One", "baseUrl":base},
            {"id":"two", "kind":"openai-compatible", "name":"Two", "baseUrl":"https://two.example"}
        ]);
        let original = serde_json::to_vec(&companies).unwrap();
        companies[1]["baseUrl"] = "invalid".into();
        let partial = serde_json::to_vec(&companies).unwrap();
        fs::write(&path, &partial).unwrap();
        for _ in 0..2 {
            let loaded = restart(&dir);
            assert!(loaded.view("one").is_some());
            assert!(loaded.view("two").is_none());
            tokio::time::timeout(Duration::from_secs(1), loaded.read_all()).await.unwrap();
            assert!(matches!(loaded.refresh("one").await, Err(UpstreamError::Save(_))));
            assert_eq!(mock.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
            // A successful daily reply would otherwise replace both entries with one.
            assert!(matches!(loaded.keep_list("one", vec![], false), Err(UpstreamError::Save(_))));
            assert!(matches!(loaded.choose("one", &[]).await, Err(UpstreamError::Save(_))));
            assert!(matches!(loaded.remove("one"), Err(UpstreamError::Save(_))));
            assert_eq!(fs::read(&path).unwrap(), partial);
            assert_eq!(fs::read(&key).unwrap(), b"synthetic");
        }
        fs::write(&path, original).unwrap();
        let repaired = restart(&dir);
        repaired.keep_list("one", vec![], false).unwrap();
        assert_eq!(restart(&dir).views().len(), 2);
        fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn a_damaged_company_list_stops_add_before_key_validation() {
        use std::fs;
        let dir = std::env::temp_dir().join(format!("ai-upstream-add-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join(FILE);
        let add = || AddUpstreamBody { kind: UpstreamKind::Openai, name: None, base_url: None, key: String::new() };
        assert!(matches!(restart(&dir).add(add()).await, Err(UpstreamError::Invalid(_))));
        fs::create_dir(dir.join("keys")).unwrap();
        let key = key_path(&dir, "openai");
        fs::write(&key, b"synthetic").unwrap();
        assert!(matches!(restart(&dir).add(add()).await, Err(UpstreamError::Save(_))));
        fs::create_dir(&path).unwrap();
        assert!(matches!(restart(&dir).add(add()).await, Err(UpstreamError::Save(_))));
        fs::remove_dir(&path).unwrap();
        for bytes in ["[", r#"[{"id":"one","kind":"future","name":"One","baseUrl":"https://one.example"}]"#] {
            fs::write(&path, bytes).unwrap();
            assert!(matches!(restart(&dir).add(add()).await, Err(UpstreamError::Save(_))));
            assert_eq!(fs::read_to_string(&path).unwrap(), bytes);
        }
        assert_eq!(fs::read(&key).unwrap(), b"synthetic");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn base_urls_are_https_or_loopback() {
        assert_eq!(check_base_url("https://api.example.com/v1/").unwrap(), "https://api.example.com/v1");
        assert!(check_base_url("http://127.0.0.1:8080/v1").is_ok());
        assert!(check_base_url("http://localhost:11434/v1").is_ok());
        for bad in [
            "http://api.example.com/v1",
            "https://user:pw@api.example.com/v1",
            "https://api.example.com/v1?key=sk-1",
            "https://api.example.com/v1#x",
            "ftp://api.example.com",
            "api.example.com",
            "",
        ] {
            assert!(check_base_url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn keys_names_and_ids() {
        assert_eq!(check_key("  sk-abc123\n").unwrap().expose(), "sk-abc123");
        assert!(check_key("").is_err());
        assert!(check_key("sk abc").is_err());
        assert!(check_key("sk-\u{e9}").is_err());
        assert_eq!(slug("Groq Cloud!"), "groq-cloud");
        assert_eq!(slug("  --LM Studio--  "), "lm-studio");
        assert_eq!(slug("***"), "");
        assert!(check_name("***").is_err());
        assert!(check_name(&"x".repeat(41)).is_err());
        assert_eq!(free_id("groq", |id| id == "groq"), "groq-2");
        // Another API named OpenAI doesn't take OpenAI's own ID.
        assert_eq!(free_id("openai", |_| false), "openai-2");
        assert!(valid_id("groq-2") && !valid_id("../x") && !valid_id("A") && !valid_id(""));
    }

    #[test]
    fn a_key_never_survives_redaction() {
        let key = Secret::new("sk-proj-abcdefghijklmnop1234");
        let said = "Incorrect API key provided: sk-proj-****************1234. You can find your key at x.";
        let r = redact(said, &key);
        assert!(!r.contains("1234") && !r.contains("****"), "{r}");
        assert!(r.starts_with("Incorrect API key provided: [key]. You can"), "{r}");
        let r = redact("key \"sk-proj-abcdefghijklmnop1234\" refused", &key);
        assert_eq!(r, "key \"[key]\" refused");
        assert_eq!(redact("model gpt-4o not found", &key), "model gpt-4o not found");
    }

    #[test]
    fn model_lists_in_each_shape() {
        let openai =
            br#"{"object":"list","data":[{"id":"gpt-4o"},{"id":"gpt-4o"},{"id":"bad name"},{"id":"dall-e-3"}]}"#;
        let l = parse_list(UpstreamKind::Openai, openai).unwrap();
        assert_eq!(l.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), ["dall-e-3", "gpt-4o"]);
        assert!(l.iter().all(|m| !m.vision && m.max_tokens.is_none()));
        let google = br#"{"data":[{"id":"models/gemini-2.5-flash"},{"id":"models/text-embedding-004"}]}"#;
        let l = parse_list(UpstreamKind::Google, google).unwrap();
        assert_eq!(l[0], UpstreamModel { name: "gemini-2.5-flash".into(), vision: true, max_tokens: None });
        assert!(!l[1].vision);
        let anthropic = br#"{"data":[{"type":"model","id":"claude-x","max_tokens":128000,
            "capabilities":{"image_input":{"supported":false}}},{"id":"claude-y"}],"has_more":false}"#;
        let l = parse_list(UpstreamKind::Anthropic, anthropic).unwrap();
        assert_eq!(l[0], UpstreamModel { name: "claude-x".into(), vision: false, max_tokens: Some(128_000) });
        assert!(l[1].vision);
        assert!(parse_list(UpstreamKind::Openai, b"<html>").is_err());
        assert!(parse_list(UpstreamKind::Openai, b"{}").is_err());
    }

    #[test]
    fn new_and_retired_models_are_marked_against_what_was_seen() {
        let m = |name: &str| UpstreamModel { name: name.into(), vision: false, max_tokens: None };
        let mut s = Saved {
            id: "x".into(),
            kind: UpstreamKind::Openai,
            name: "X".into(),
            base_url: "https://a.example/v1".into(),
            models: vec![m("a"), m("gone")],
            added_at: 0,
            listed: vec![m("a"), m("b")],
            listed_at: None,
            seen: Some(vec!["a".into()]),
        };
        // Before any list was read, nothing is new and nothing retired.
        assert!(s.new_models().is_empty() && !s.retired("gone"));
        s.listed_at = Some(1);
        assert_eq!(s.new_models(), ["b"]);
        assert!(s.retired("gone") && !s.retired("a"));
        let shown = available(&s.listed, &s.models, s.seen.as_deref());
        let marks: Vec<(&str, bool, bool, bool)> =
            shown.iter().map(|a| (a.name.as_str(), a.chosen, a.new_model, a.retired)).collect();
        assert_eq!(marks, [("a", true, false, false), ("b", false, true, false), ("gone", true, false, true)]);
        // A file from before the seen names were kept marks nothing new.
        s.seen = None;
        assert!(s.new_models().is_empty());
        assert!(available(&s.listed, &[], None).iter().all(|a| !a.new_model));
    }

    #[test]
    fn the_daily_wait_falls_within_its_spread() {
        let d = ReadSchedule::default();
        assert_eq!(d.first, Duration::from_secs(60));
        assert_eq!(d.every + d.spread / 2, Duration::from_secs(24 * 3600));
        for _ in 0..100 {
            assert!(random_below(d.spread) < d.spread);
        }
        assert_eq!(random_below(Duration::ZERO), Duration::ZERO);
    }

    #[test]
    fn error_messages_in_each_shape() {
        assert_eq!(message_of(br#"{"error":{"message":"bad key","type":"x"}}"#).as_deref(), Some("bad key"));
        assert_eq!(
            message_of(br#"[{"error":{"code":400,"message":"API key not valid."}}]"#).as_deref(),
            Some("API key not valid.")
        );
        assert_eq!(
            message_of(br#"{"type":"error","error":{"type":"authentication_error","message":"invalid x-api-key"}}"#)
                .as_deref(),
            Some("invalid x-api-key")
        );
        assert_eq!(message_of(br#"{"error":"plain"}"#).as_deref(), Some("plain"));
        assert_eq!(message_of(b"not json"), None);
        assert_eq!(message_of(&format!("{{\"message\":\"{}\"}}", "x".repeat(400)).into_bytes()).unwrap().len(), 300);
    }
}
