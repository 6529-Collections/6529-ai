//! LoRAs for image models: the files the owner adds in the page, kept in
//! `loras/` in the data folder, and the requests that use them.
//!
//! - `GET /ai/v1/loras` lists them, with the families and the image models
//!   this computer serves.
//! - `POST /ai/v1/loras?name=..&family=..` adds one: the file's bytes are
//!   the body, at most [`MAX_LORA_BYTES`]. Only a safetensors file with
//!   LoRA tensors passes (`ai_models::lora`), and it is kept as
//!   `<SHA-256>.safetensors`.
//! - `POST /ai/v1/loras/{id}` `{name, family}` renames one or changes its
//!   family; `DELETE /ai/v1/loras/{id}` deletes it.
//!
//! These paths are under `/ai/`, so they answer the owner alone, on the
//! local listener alone.
//!
//! An image request names LoRAs in `x6529.lora`. The service checks each
//! one and hands it to sd-server the way the engine's OpenAI route takes
//! it: an `<sd_cpp_extra_args>` block at the end of the prompt, whose
//! `lora` list gives each file's path and strength. sd-server applies the
//! list to that request alone. That route opens whatever path the block
//! names, so the service refuses any prompt that brings a `lora` list of
//! its own, from this computer or from the network: a stranger could
//! otherwise make the engine read the owner's LoRAs or any other file.

// Handlers return a response either way; see routes.rs.
#![allow(clippy::result_large_err)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use ai_models::lora::{self as checks, Family, FAMILIES};
use bytes::Bytes;
use http_body_util::BodyExt;
use hyper::body::Incoming;
use hyper::header::CONTENT_LENGTH;
use hyper::{Method, Request, Response, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

use crate::reply::{bad_request, error, json, not_found, Body, Reply};
use crate::routes::{read_body, Ctx};

/// The folder in the data folder that holds the LoRAs.
pub const DIR: &str = "loras";
/// The list of LoRAs, in that folder: each one's name and family.
const LIST: &str = "loras.json";
/// The largest LoRA the service takes: 1 GiB. A public SDXL LoRA of rank 4
/// on the U-Net takes 11.9 MB, and the size grows in step with the rank:
/// by that count, 760 MB at rank 256.
pub const MAX_LORA_BYTES: u64 = 1 << 30;
/// The most LoRAs one request applies. sd-server takes a list and applies
/// each one to the weights it changes.
pub const MAX_PER_REQUEST: usize = 4;
/// A LoRA's strength: sd-server's multiplier. 1 applies it as trained, 0
/// not at all, and a negative one pushes the other way.
pub const MIN_STRENGTH: f64 = -2.0;
pub const MAX_STRENGTH: f64 = 2.0;
/// A LoRA's name, in characters.
pub const MAX_NAME_CHARS: usize = 80;

/// The tag sd-server's OpenAI route reads from a prompt.
const OPEN: &str = "<sd_cpp_extra_args>";
const CLOSE: &str = "</sd_cpp_extra_args>";

/// One LoRA as `loras.json` keeps it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Saved {
    /// The file's SHA-256, lowercase hex: its ID and its file's name.
    id: String,
    name: String,
    /// A family ID from `ai_models::lora::FAMILIES`, or None when nobody
    /// knows it.
    family: Option<String>,
    /// Whether the family came from the file rather than the person.
    family_from_file: bool,
    bytes: u64,
    added_at: i64,
}

/// One LoRA, as the page shows it.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct LoraView {
    /// The file's SHA-256: the ID a request names it by.
    pub id: String,
    pub name: String,
    /// Its family's ID, such as `sdxl`, or null when unknown.
    pub family: Option<String>,
    /// Its family's name, such as "SDXL".
    pub family_name: Option<String>,
    /// Whether the family was read from the file.
    pub family_from_file: bool,
    pub bytes: u64,
    pub added_at: i64,
}

/// A family a LoRA can be for.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct FamilyView {
    pub id: String,
    pub name: String,
}

/// An image model this computer serves, with its family when known.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct ImageModelView {
    pub id: String,
    pub family: Option<String>,
}

/// `GET /ai/v1/loras`.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct LorasReply {
    pub loras: Vec<LoraView>,
    pub families: Vec<FamilyView>,
    /// The image models this computer serves. LoRAs apply to these alone.
    pub models: Vec<ImageModelView>,
    pub max_bytes: u64,
    pub min_strength: f64,
    pub max_strength: f64,
    pub per_request: u32,
}

/// `POST /ai/v1/loras/{id}`: the name, and the family or null for one
/// nobody knows.
#[derive(Clone, Debug, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct LoraChangeBody {
    pub name: String,
    pub family: Option<String>,
}

/// The LoRAs kept here.
pub struct Loras {
    /// `loras/` in the data folder, or None without one.
    dir: Option<PathBuf>,
    list: Mutex<Vec<Saved>>,
    read_only: bool,
    /// Free space to keep on the data folder's disk, from the config's
    /// `disk_reserve_gb`.
    reserve: AtomicU64,
}

/// Why a change to the LoRAs failed, as an API error.
#[derive(Debug, PartialEq)]
pub enum LoraError {
    NoDataFolder,
    NotFound(String),
    Invalid(String),
    Exists(String),
    NotSafetensors(String),
    TooLarge(u64),
    LengthRequired,
    DiskReserve { needed: u64, free: u64, reserve: u64 },
    Disk(String),
}

impl LoraError {
    pub fn response(&self) -> Response<Body> {
        match self {
            LoraError::NoDataFolder => error(
                StatusCode::SERVICE_UNAVAILABLE,
                "lora_unavailable",
                "the service has no data folder to keep LoRAs in; give the config a data_dir",
            ),
            LoraError::NotFound(id) => error(
                StatusCode::NOT_FOUND,
                "lora_not_found",
                format!("no LoRA {id} on this computer; GET /ai/v1/loras lists them"),
            ),
            LoraError::Invalid(m) => bad_request(m.clone()),
            LoraError::Exists(name) => {
                error(StatusCode::CONFLICT, "lora_exists", format!("this file is here already, as the LoRA {name}"))
            }
            LoraError::NotSafetensors(why) => {
                error(StatusCode::BAD_REQUEST, "not_safetensors", format!("the file was refused: {why}"))
            }
            LoraError::TooLarge(n) => error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "request_too_large",
                format!("the file has {n} bytes; a LoRA may have at most {MAX_LORA_BYTES} (1 GiB)"),
            ),
            LoraError::LengthRequired => error(
                StatusCode::LENGTH_REQUIRED,
                "length_required",
                "send the file with a Content-Length header",
            ),
            LoraError::DiskReserve { needed, free, reserve } => error(
                StatusCode::INSUFFICIENT_STORAGE,
                "disk_reserve",
                format!(
                    "the LoRA needs {} and the disk has {} free, which must stay above disk_reserve_gb's {}; free some space or lower disk_reserve_gb",
                    ai_models::gb(*needed),
                    ai_models::gb(*free),
                    ai_models::gb(*reserve)
                ),
            ),
            LoraError::Disk(m) => error(StatusCode::INTERNAL_SERVER_ERROR, "server_error", m.clone()),
        }
    }
}

fn is_id(id: &str) -> bool {
    id.len() == 64 && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn file_name(id: &str) -> String {
    format!("{id}.safetensors")
}

/// The name a LoRA gets: trimmed, 1 to [`MAX_NAME_CHARS`] characters, no
/// control characters.
fn check_name(name: &str) -> Result<String, LoraError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(LoraError::Invalid("give the LoRA a name".into()));
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(LoraError::Invalid(format!("a LoRA's name has at most {MAX_NAME_CHARS} characters")));
    }
    if name.chars().any(char::is_control) {
        return Err(LoraError::Invalid("a LoRA's name is one line, with no control characters".into()));
    }
    Ok(name.to_string())
}

fn check_family(id: &str) -> Result<&'static Family, LoraError> {
    checks::family(id).ok_or_else(|| {
        let known: Vec<&str> = FAMILIES.iter().map(|f| f.id).collect();
        LoraError::Invalid(format!("family {id:?} is not one of {}", known.join(", ")))
    })
}

impl Loras {
    /// Only a complete list tells us which files we can delete.
    pub fn load(data_dir: Option<PathBuf>) -> Loras {
        let dir = data_dir.map(|d| d.join(DIR));
        let mut list = Vec::new();
        let mut read_only = false;
        if let Some(dir) = &dir {
            (list, read_only) = read_list(dir);
            if read_only {
                log::error!("LoRAs are read-only. Check {} and restart the service.", dir.display());
            } else {
                Self::remove_strays(dir, &list);
            }
        }
        Loras { dir, list: Mutex::new(list), read_only, reserve: AtomicU64::new(0) }
    }

    fn remove_strays(dir: &Path, list: &[Saved]) {
        if let Ok(entries) = std::fs::read_dir(dir) {
            for e in entries.flatten() {
                let name = e.file_name().to_string_lossy().to_string();
                let kept = name == LIST || list.iter().any(|s| file_name(&s.id) == name);
                if !kept && (name.ends_with(".safetensors") || name.ends_with(".part")) {
                    match std::fs::remove_file(e.path()) {
                        Ok(()) => log::info!("loras: deleted {name}, which no LoRA names"),
                        Err(err) => log::warn!("loras: cannot delete {name}, which no LoRA names: {err}"),
                    }
                }
            }
        }
    }

    /// The free space an upload must leave on the disk, in bytes.
    pub fn set_disk_reserve(&self, bytes: u64) {
        self.reserve.store(bytes, Ordering::Relaxed);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Saved>> {
        self.list.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn writable_dir(&self) -> Result<&Path, LoraError> {
        if self.read_only {
            return Err(LoraError::Disk("Check loras.json and the LoRA files, then restart the service.".into()));
        }
        self.dir.as_deref().ok_or(LoraError::NoDataFolder)
    }

    pub fn views(&self) -> Vec<LoraView> {
        let mut out: Vec<LoraView> = self.lock().iter().map(view).collect();
        out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then(a.id.cmp(&b.id)));
        out
    }

    /// The LoRA `id` and its file.
    fn find(&self, id: &str) -> Option<(Saved, PathBuf)> {
        let dir = self.dir.as_ref()?;
        let s = self.lock().iter().find(|s| s.id == id).cloned()?;
        let path = dir.join(file_name(&s.id));
        Some((s, std::path::absolute(&path).unwrap_or(path)))
    }

    fn save(&self, list: &[Saved]) -> Result<(), LoraError> {
        let dir = self.writable_dir()?;
        let mut bytes = serde_json::to_vec_pretty(list).map_err(|e| LoraError::Disk(e.to_string()))?;
        bytes.push(b'\n');
        let path = dir.join(LIST);
        ai_keys::files::write_private(&path, &bytes)
            .map_err(|e| LoraError::Disk(format!("cannot write {}: {e}; nothing changed", path.display())))
    }

    /// Renames LoRA `id` and sets its family.
    pub fn change(&self, id: &str, body: LoraChangeBody) -> Result<LoraView, LoraError> {
        let name = check_name(&body.name)?;
        let family = match body.family.as_deref() {
            None => None,
            Some(f) => Some(check_family(f)?.id.to_string()),
        };
        let mut list = self.lock();
        let mut next = list.clone();
        let s = next.iter_mut().find(|s| s.id == id).ok_or_else(|| LoraError::NotFound(id.into()))?;
        if s.family != family {
            s.family_from_file = false;
        }
        s.name = name;
        s.family = family;
        let changed = s.clone();
        self.save(&next)?;
        *list = next;
        log::info!(
            "loras: {} is now {:?}, {}",
            changed.id,
            changed.name,
            changed.family.as_deref().unwrap_or("family unknown")
        );
        Ok(view(&changed))
    }

    /// Deletes LoRA `id`. A file an engine still holds open, as Windows
    /// can refuse, goes when the service next starts.
    pub fn delete(&self, id: &str) -> Result<LoraView, LoraError> {
        let dir = self.writable_dir()?.to_path_buf();
        let mut list = self.lock();
        let gone = list.iter().find(|s| s.id == id).cloned().ok_or_else(|| LoraError::NotFound(id.into()))?;
        let next: Vec<Saved> = list.iter().filter(|s| s.id != id).cloned().collect();
        self.save(&next)?;
        *list = next;
        drop(list);
        let path = dir.join(file_name(id));
        match std::fs::remove_file(&path) {
            Ok(()) => log::info!("loras: deleted {} ({})", gone.name, gone.id),
            Err(e) => {
                log::warn!("loras: {} is off the list; its file stays until the service starts again: {e}", gone.id)
            }
        }
        Ok(view(&gone))
    }

    /// Adds a checked file: `tmp` holds its bytes, whose SHA-256 is `id`.
    fn add(
        &self,
        tmp: &Path,
        id: &str,
        name: String,
        family: Option<String>,
        from_file: bool,
        bytes: u64,
    ) -> Result<LoraView, LoraError> {
        let dir = self.writable_dir()?;
        let mut list = self.lock();
        if let Some(s) = list.iter().find(|s| s.id == id) {
            let _ = std::fs::remove_file(tmp);
            return Err(LoraError::Exists(s.name.clone()));
        }
        let path = dir.join(file_name(id));
        std::fs::rename(tmp, &path).map_err(|e| {
            let _ = std::fs::remove_file(tmp);
            LoraError::Disk(format!("cannot keep the LoRA as {}: {e}", path.display()))
        })?;
        let saved =
            Saved { id: id.into(), name, family, family_from_file: from_file, bytes, added_at: ai_store::now_unix() };
        let mut next = list.clone();
        next.push(saved.clone());
        if let Err(e) = self.save(&next) {
            let _ = std::fs::remove_file(&path);
            return Err(e);
        }
        *list = next;
        log::info!(
            "loras: added {:?} ({id}, {bytes} bytes, {})",
            saved.name,
            saved.family.as_deref().unwrap_or("family unknown")
        );
        Ok(view(&saved))
    }
}

// A first upload can leave a .part file before the list exists. A
// finished file without a list needs recovery before we accept writes.
fn first_use(dir: &Path) -> bool {
    match std::fs::read_dir(dir) {
        Ok(mut entries) => entries.all(|entry| {
            entry.is_ok_and(|e| {
                let name = e.file_name();
                name != LIST && !name.to_string_lossy().ends_with(".safetensors")
            })
        }),
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
    }
}

/// Returns the usable entries and whether changes must wait for repair.
fn read_list(dir: &Path) -> (Vec<Saved>, bool) {
    let path = dir.join(LIST);
    let saved: Vec<Saved> = match std::fs::read(&path) {
        Ok(bytes) => match serde_json::from_slice(&bytes) {
            Ok(list) => list,
            Err(e) => {
                log::error!("{} is not a list of LoRAs ({e})", path.display());
                return (Vec::new(), true);
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && first_use(dir) => return (Vec::new(), false),
        Err(e) => {
            log::error!("cannot read {}: {e}", path.display());
            return (Vec::new(), true);
        }
    };
    let mut read_only = false;
    let mut out: Vec<Saved> = Vec::new();
    for s in saved {
        // The ID names a file, so it holds nothing but hex.
        let family_ok = s.family.as_deref().is_none_or(|f| checks::family(f).is_some());
        if !is_id(&s.id) || out.iter().any(|o| o.id == s.id) || check_name(&s.name).is_err() || !family_ok {
            log::error!("{}: the entry {:?} is not valid; leaving it out", path.display(), s.id);
            read_only = true;
            continue;
        }
        out.push(s);
    }
    out.retain(|s| {
        let file = dir.join(file_name(&s.id));
        match file.metadata() {
            Ok(meta) if meta.is_file() => return true,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return false,
            Ok(_) => log::error!("{} is not a file", file.display()),
            Err(e) => log::error!("cannot check {}: {e}", file.display()),
        }
        read_only = true;
        false
    });
    (out, read_only)
}

fn view(s: &Saved) -> LoraView {
    LoraView {
        id: s.id.clone(),
        name: s.name.clone(),
        family: s.family.clone(),
        family_name: s.family.as_deref().and_then(checks::family).map(|f| f.name.to_string()),
        family_from_file: s.family_from_file,
        bytes: s.bytes,
        added_at: s.added_at,
    }
}

/// `/ai/v1/loras` and the paths under it; `rest` is what follows.
pub(crate) async fn route(req: Request<Incoming>, ctx: &Ctx, rest: &str) -> Reply {
    let loras = &ctx.state.loras;
    let method = req.method().clone();
    let parts: Vec<&str> = rest.trim_start_matches('/').split('/').filter(|p| !p.is_empty()).collect();
    match (&method, parts.as_slice()) {
        (&Method::GET, []) => Ok(json(StatusCode::OK, &reply(ctx))),
        (&Method::POST, []) => {
            let query = req.uri().query().unwrap_or("").to_string();
            let added = upload(req, loras, &query).await.map_err(|e| e.response())?;
            Ok(json(StatusCode::CREATED, &added))
        }
        (&Method::POST, [id]) => {
            let body = read_body(req, 16 << 10).await?;
            let c: LoraChangeBody =
                serde_json::from_slice(&body).map_err(|e| bad_request(format!("bad change to a LoRA: {e}")))?;
            Ok(json(StatusCode::OK, &loras.change(id, c).map_err(|e| e.response())?))
        }
        (&Method::DELETE, [id]) => Ok(json(StatusCode::OK, &loras.delete(id).map_err(|e| e.response())?)),
        _ => Err(not_found()),
    }
}

fn reply(ctx: &Ctx) -> LorasReply {
    let mut models: Vec<ImageModelView> = ctx
        .state
        .engines
        .handles()
        .iter()
        .filter(|h| h.modality == ai_types::Modality::Image && !h.is_upstream())
        .map(|h| ImageModelView {
            id: h.model_id.clone(),
            family: checks::model_family(&h.model_id).map(|f| f.id.to_string()),
        })
        .collect();
    models.sort_by(|a, b| a.id.cmp(&b.id));
    LorasReply {
        loras: ctx.state.loras.views(),
        families: FAMILIES.iter().map(|f| FamilyView { id: f.id.into(), name: f.name.into() }).collect(),
        models,
        max_bytes: MAX_LORA_BYTES,
        min_strength: MIN_STRENGTH,
        max_strength: MAX_STRENGTH,
        per_request: MAX_PER_REQUEST as u32,
    }
}

/// `%XX` and `+` in a query value, as a browser's `URLSearchParams` writes
/// them.
fn query_value(query: &str, key: &str) -> Result<Option<String>, LoraError> {
    let Some(raw) = query.split('&').find_map(|kv| kv.strip_prefix(key).and_then(|v| v.strip_prefix('='))) else {
        return Ok(None);
    };
    let bad = || LoraError::Invalid(format!("the {key} in the address is not percent-encoded UTF-8"));
    let mut out = Vec::with_capacity(raw.len());
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' => {
                let hex = bytes.get(i + 1..i + 3).ok_or_else(bad)?;
                let hex = std::str::from_utf8(hex).map_err(|_| bad())?;
                out.push(u8::from_str_radix(hex, 16).map_err(|_| bad())?);
                i += 2;
            }
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8(out).map(Some).map_err(|_| bad())
}

/// A file being received: its temporary path, deleted unless kept.
struct Upload {
    path: PathBuf,
    kept: bool,
}

impl Drop for Upload {
    fn drop(&mut self) {
        if !self.kept {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// Takes a LoRA file from the request's body. Its header is checked as
/// soon as it has arrived, and a file that fails is read to its end and
/// dropped, so the client sees the answer rather than a reset connection.
async fn upload(req: Request<Incoming>, loras: &Loras, query: &str) -> Result<LoraView, LoraError> {
    let dir = loras.writable_dir()?.to_path_buf();
    let name = query_value(query, "name")?;
    let asked_family = query_value(query, "family")?.filter(|f| !f.is_empty());
    if let Some(n) = &name {
        check_name(n)?;
    }
    let family_choice = match asked_family.as_deref() {
        None => None,
        Some("unknown") => Some(None),
        Some(f) => Some(Some(check_family(f)?.id.to_string())),
    };
    let declared: u64 = req
        .headers()
        .get(CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse().ok())
        .ok_or(LoraError::LengthRequired)?;
    if declared > MAX_LORA_BYTES {
        return Err(LoraError::TooLarge(declared));
    }
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|e| LoraError::Disk(format!("cannot make {}: {e}", dir.display())))?;
    let reserve = loras.reserve.load(Ordering::Relaxed);
    let free = ai_models::fetch::available_space(&dir)
        .map_err(|e| LoraError::Disk(format!("cannot read the free space of {}: {e}", dir.display())))?;
    if free < declared.saturating_add(reserve) {
        return Err(LoraError::DiskReserve { needed: declared, free, reserve });
    }

    let mut tmp = Upload { path: dir.join(format!(".upload-{}.part", ai_store::random_base32(10))), kept: false };
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp.path)
        .await
        .map_err(|e| LoraError::Disk(format!("cannot write {}: {e}", tmp.path.display())))?;
    let mut hasher = Sha256::new();
    let mut head: Vec<u8> = Vec::new();
    let mut need: Option<u64> = None;
    let mut checked: Option<Result<checks::Checked, String>> = None;
    let mut total: u64 = 0;
    let mut body = req.into_body();
    while let Some(frame) = body.frame().await {
        let frame = frame.map_err(|e| LoraError::Invalid(format!("the upload broke off: {e}")))?;
        let Ok(data) = frame.into_data() else { continue };
        total += data.len() as u64;
        if total > declared {
            return Err(LoraError::Invalid("the body is longer than its Content-Length".into()));
        }
        if matches!(checked, Some(Err(_))) {
            continue;
        }
        if checked.is_none() {
            head.extend_from_slice(&data);
            if need.is_none() && head.len() >= 8 {
                match checks::header_len(&head) {
                    Ok(n) => need = Some(n),
                    Err(e) => checked = Some(Err(e)),
                }
            }
            if let Some(n) = need {
                if head.len() as u64 >= 8 + n {
                    checked = Some(checks::check(&head[8..8 + n as usize], declared));
                    head = Vec::new();
                }
            }
        }
        if matches!(checked, Some(Err(_))) {
            continue;
        }
        hasher.update(&data);
        file.write_all(&data)
            .await
            .map_err(|e| LoraError::Disk(format!("cannot write {}: {e}", tmp.path.display())))?;
    }
    if total != declared {
        return Err(LoraError::Invalid(format!("the upload ended after {total} of its {declared} bytes")));
    }
    let checked = match checked {
        Some(Ok(c)) => c,
        Some(Err(why)) => return Err(LoraError::NotSafetensors(why)),
        None if need.is_none() => return Err(LoraError::NotSafetensors(checks::header_len(&head).unwrap_err())),
        None => return Err(LoraError::NotSafetensors("the file ends inside its safetensors header".into())),
    };
    file.sync_all().await.map_err(|e| LoraError::Disk(format!("cannot write {}: {e}", tmp.path.display())))?;
    drop(file);
    let id = ai_models::hex(&hasher.finalize());
    let name = match name {
        Some(n) => check_name(&n)?,
        // A title the file gives must pass as a name too, or the list
        // would drop the LoRA at the next start.
        None => {
            checked.title.as_deref().and_then(|t| check_name(t).ok()).unwrap_or_else(|| format!("LoRA {}", &id[..8]))
        }
    };
    let (family, from_file) = match family_choice {
        Some(f) => (f, false),
        None => (checked.family.map(|f| f.id.to_string()), checked.family.is_some()),
    };
    let added = loras.add(&tmp.path, &id, name, family, from_file, total)?;
    tmp.kept = true;
    Ok(added)
}

/// One LoRA a request applies: its file and its strength.
#[derive(Clone, Debug, PartialEq)]
pub struct Use {
    pub path: PathBuf,
    pub strength: f64,
}

/// What `x6529.lora` asks for: each LoRA's ID and strength. An empty list
/// when the request names none.
pub fn asked(request: &Value) -> Result<Vec<(String, f64)>, String> {
    let Some(list) = request.pointer("/x6529/lora") else { return Ok(Vec::new()) };
    let list = list.as_array().ok_or("x6529.lora must be a list of {\"id\", \"strength\"}")?;
    if list.len() > MAX_PER_REQUEST {
        return Err(format!("x6529.lora names {} LoRAs; a request applies at most {MAX_PER_REQUEST}", list.len()));
    }
    let mut out: Vec<(String, f64)> = Vec::new();
    for item in list {
        let obj = item.as_object().ok_or("each entry of x6529.lora is {\"id\", \"strength\"}")?;
        if let Some(k) = obj.keys().find(|k| *k != "id" && *k != "strength") {
            return Err(format!("x6529.lora: unknown field {k:?}; an entry has id and strength"));
        }
        let id = obj.get("id").and_then(Value::as_str).ok_or("each entry of x6529.lora needs an id")?;
        if !is_id(id) {
            return Err(format!("x6529.lora: {id:?} is not a LoRA's ID, its SHA-256 in lowercase hex"));
        }
        let strength = match obj.get("strength") {
            None => 1.0,
            Some(v) => v.as_f64().ok_or("x6529.lora: strength must be a number")?,
        };
        if !(MIN_STRENGTH..=MAX_STRENGTH).contains(&strength) {
            return Err(format!("x6529.lora: strength {strength} is outside {MIN_STRENGTH} to {MAX_STRENGTH}"));
        }
        if out.iter().any(|(i, _)| i == id) {
            return Err(format!("x6529.lora names {id} twice"));
        }
        out.push((id.to_string(), strength));
    }
    Ok(out)
}

/// The LoRAs `asked` names, checked against what is kept here and against
/// the image model `model`: each must exist, and a LoRA and a model whose
/// families are both known must share one.
pub fn uses(loras: &Loras, asked: &[(String, f64)], model: &str) -> Result<Vec<Use>, Response<Body>> {
    let model_family = checks::model_family(model);
    let mut out = Vec::with_capacity(asked.len());
    for (id, strength) in asked {
        let (saved, path) = loras.find(id).ok_or_else(|| LoraError::NotFound(id.clone()).response())?;
        if let (Some(lf), Some(mf)) = (saved.family.as_deref().and_then(checks::family), model_family) {
            if lf.id != mf.id {
                return Err(error(
                    StatusCode::BAD_REQUEST,
                    "lora_mismatch",
                    format!(
                        "the LoRA {} is for {}, and {model} is {}; pick a LoRA for {}",
                        saved.name, lf.name, mf.name, mf.name
                    ),
                ));
            }
        }
        out.push(Use { path, strength: *strength });
    }
    Ok(out)
}

/// A block's place in the prompt, tags included, and its JSON object.
type Block = (std::ops::Range<usize>, Map<String, Value>);

/// The `<sd_cpp_extra_args>` blocks in `prompt`, each with its place and
/// its JSON object, as sd-server's OpenAI route finds them: the text from
/// each opening tag to the next closing one, on one line. Refused: a block
/// sd-server would read otherwise, one that isn't a JSON object, and one
/// with a `lora` list.
fn blocks(prompt: &str) -> Result<Vec<Block>, String> {
    let mut out = Vec::new();
    for (start, _) in prompt.match_indices(OPEN) {
        let inner_start = start + OPEN.len();
        let Some(len) = prompt[inner_start..].find(CLOSE) else {
            return Err("the prompt has an <sd_cpp_extra_args> without its closing tag".into());
        };
        let inner = &prompt[inner_start..inner_start + len];
        if inner.contains(['\n', '\r']) {
            return Err("an <sd_cpp_extra_args> block in the prompt must be one line".into());
        }
        let obj: Map<String, Value> = serde_json::from_str(inner)
            .map_err(|e| format!("an <sd_cpp_extra_args> block in the prompt is not a JSON object: {e}"))?;
        if obj.contains_key("lora") {
            return Err("the prompt's <sd_cpp_extra_args> names LoRAs; name them in x6529.lora instead".into());
        }
        out.push((start..inner_start + len + CLOSE.len(), obj));
    }
    Ok(out)
}

/// The prompt sd-server gets: the same prompt when no LoRA applies, else
/// with its blocks taken out and one block put at the end, holding the
/// first block's settings and the LoRAs. sd-server reads only the first
/// block, so nothing it would have read is lost.
pub fn engine_prompt(prompt: &str, uses: &[Use]) -> Result<String, String> {
    let found = blocks(prompt)?;
    if uses.is_empty() {
        return Ok(prompt.to_string());
    }
    let mut settings = found.first().map(|(_, o)| o.clone()).unwrap_or_default();
    let list: Vec<Value> =
        uses.iter().map(|u| json!({"path": u.path.to_string_lossy(), "multiplier": u.strength})).collect();
    settings.insert("lora".into(), Value::Array(list));
    let block = serde_json::to_string(&settings).map_err(|e| e.to_string())?;
    if block.contains(CLOSE) || block.contains(['\n', '\r']) {
        return Err("a LoRA's path can't be passed to the engine in a prompt".into());
    }
    let mut text = String::with_capacity(prompt.len() + block.len() + 64);
    let mut at = 0;
    for (range, _) in &found {
        text.push_str(&prompt[at..range.start]);
        at = range.end;
    }
    text.push_str(&prompt[at..]);
    let text = text.trim_end();
    Ok(format!("{text} {OPEN}{block}{CLOSE}"))
}

/// Checks an image request's prompt for blocks that name files, as
/// [`engine_prompt`] does: for a request from the network, which no LoRA
/// of this computer's applies to. The caller then sends the engine the
/// JSON it checked, written anew.
pub fn check_request(request: &Value) -> Result<(), String> {
    engine_body(request.clone(), &[]).map(|_| ())
}

/// The JSON body an image request's engine gets: the caller's request
/// without `x6529`, its prompt checked and given the LoRAs. It is always
/// written anew from what the service read, so sd-server parses exactly
/// what the service checked.
pub fn engine_body(mut request: Value, uses: &[Use]) -> Result<Bytes, String> {
    let obj = request.as_object_mut().ok_or("the request is not a JSON object")?;
    obj.remove("x6529");
    match obj.get("prompt") {
        Some(Value::String(p)) => {
            let p = engine_prompt(p, uses)?;
            obj.insert("prompt".into(), Value::String(p));
        }
        Some(_) => return Err("prompt must be a string".into()),
        None if !uses.is_empty() => return Err("the request needs a prompt".into()),
        None => {}
    }
    serde_json::to_vec(&request).map(Bytes::from).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ai-api-loras-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn use_of(path: &str, strength: f64) -> Use {
        Use { path: PathBuf::from(path), strength }
    }

    #[test]
    fn a_prompt_without_loras_goes_as_it_came() {
        for p in ["a cat", "a cat <sd_cpp_extra_args>{\"seed\":7}</sd_cpp_extra_args>", ""] {
            assert_eq!(engine_prompt(p, &[]).unwrap(), p);
        }
    }

    #[test]
    fn the_loras_go_in_one_block_at_the_end() {
        let p = engine_prompt("a lighthouse", &[use_of("/data/loras/a.safetensors", 0.8)]).unwrap();
        assert_eq!(
            p,
            "a lighthouse <sd_cpp_extra_args>{\"lora\":[{\"multiplier\":0.8,\"path\":\"/data/loras/a.safetensors\"}]}</sd_cpp_extra_args>"
        );
        // The first block's settings stay; sd-server ignored the second.
        let p = engine_prompt(
            "a <sd_cpp_extra_args>{\"seed\":7}</sd_cpp_extra_args>cat <sd_cpp_extra_args>{\"seed\":9}</sd_cpp_extra_args>",
            &[use_of("/x.safetensors", 1.0), use_of("/y.safetensors", -0.5)],
        )
        .unwrap();
        let (text, block) = p.split_once(OPEN).unwrap();
        assert_eq!(text, "a cat ");
        let v: Value = serde_json::from_str(block.strip_suffix(CLOSE).unwrap()).unwrap();
        assert_eq!(v["seed"], 7);
        assert_eq!(v["lora"][1], json!({"path": "/y.safetensors", "multiplier": -0.5}));
        assert_eq!(p.matches(OPEN).count(), 1);
    }

    #[test]
    fn a_windows_path_goes_escaped_on_one_line() {
        let p = engine_prompt("x", &[use_of(r"C:\Users\a b\loras\f.safetensors", 1.0)]).unwrap();
        assert!(p.contains(r#""path":"C:\\Users\\a b\\loras\\f.safetensors""#), "{p}");
        assert!(!p.contains('\n'));
    }

    #[test]
    fn a_prompt_that_names_files_itself_is_refused() {
        let lora = "a <sd_cpp_extra_args>{\"lora\":[{\"path\":\"/etc/passwd\"}]}</sd_cpp_extra_args>";
        assert!(engine_prompt(lora, &[]).unwrap_err().contains("x6529.lora"));
        // An escaped key is the same key.
        let escaped = "a <sd_cpp_extra_args>{\"l\\u006fra\":[]}</sd_cpp_extra_args>";
        assert!(engine_prompt(escaped, &[]).is_err());
        for bad in [
            "a <sd_cpp_extra_args>{\"seed\":1}",
            "a <sd_cpp_extra_args>{\"seed\":\n1}</sd_cpp_extra_args>",
            "a <sd_cpp_extra_args>[1]</sd_cpp_extra_args>",
            "a <sd_cpp_extra_args><sd_cpp_extra_args>{\"lora\":[]}</sd_cpp_extra_args>",
            "a <sd_cpp_extra_args>{\"x\":\"<sd_cpp_extra_args>\"}</sd_cpp_extra_args> {\"lora\":[]}</sd_cpp_extra_args>",
        ] {
            assert!(engine_prompt(bad, &[]).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_body_loses_x6529_and_is_written_anew() {
        let req = json!({"model": "sdxl", "prompt": "a cat", "x6529": {"lora": []}, "size": "512x512"});
        let body: Value = serde_json::from_slice(&engine_body(req, &[use_of("/l.safetensors", 1.0)]).unwrap()).unwrap();
        assert!(body.get("x6529").is_none());
        assert_eq!(body["size"], "512x512");
        assert!(body["prompt"].as_str().unwrap().starts_with("a cat <sd_cpp_extra_args>"));
        assert!(engine_body(json!({"model": "m", "prompt": ["a"]}), &[]).is_err());
        assert!(engine_body(json!({"model": "m"}), &[use_of("/l", 1.0)]).is_err());
        assert!(engine_body(json!([1]), &[]).is_err());
    }

    #[test]
    fn x6529_lora_is_checked() {
        let id = "a".repeat(64);
        let ask = |v: Value| asked(&json!({"x6529": {"lora": v}}));
        assert_eq!(asked(&json!({"prompt": "x"})).unwrap(), vec![]);
        assert_eq!(ask(json!([{"id": id}])).unwrap(), vec![(id.clone(), 1.0)]);
        assert_eq!(ask(json!([{"id": id, "strength": -2}])).unwrap(), vec![(id.clone(), -2.0)]);
        assert!(ask(json!({"id": id})).unwrap_err().contains("must be a list"));
        assert!(ask(json!([{"id": id, "strength": 2.5}])).unwrap_err().contains("outside -2 to 2"));
        assert!(ask(json!([{"id": id, "strength": "1"}])).unwrap_err().contains("a number"));
        assert!(ask(json!([{"id": "ABC"}])).unwrap_err().contains("not a LoRA's ID"));
        assert!(ask(json!([{"id": id.to_uppercase()}])).is_err());
        assert!(ask(json!([{"id": id}, {"id": id}])).unwrap_err().contains("twice"));
        assert!(ask(json!([{"id": id, "weight": 1}])).unwrap_err().contains("unknown field"));
        let five: Vec<Value> = (0..5).map(|i| json!({"id": format!("{i}").repeat(64)})).collect();
        assert!(ask(Value::Array(five)).unwrap_err().contains("at most 4"));
    }

    #[test]
    fn query_values_are_decoded() {
        let q = "name=Water%20color+v1&family=sdxl";
        assert_eq!(query_value(q, "name").unwrap().as_deref(), Some("Water color v1"));
        assert_eq!(query_value(q, "family").unwrap().as_deref(), Some("sdxl"));
        assert_eq!(query_value(q, "fam").unwrap(), None);
        assert_eq!(query_value("name=%C3%A9t%C3%A9", "name").unwrap().as_deref(), Some("été"));
        assert!(query_value("name=%ZZ", "name").is_err());
        assert!(query_value("name=%C3", "name").is_err());
        assert!(query_value("name=%4", "name").is_err());
    }

    #[test]
    fn names_and_families_are_checked() {
        assert_eq!(check_name("  Watercolor  ").unwrap(), "Watercolor");
        assert!(check_name(" ").is_err());
        assert!(check_name(&"x".repeat(81)).is_err());
        assert!(check_name("a\nb").is_err());
        assert!(check_family("sdxl").is_ok());
        assert!(check_family("SDXL").is_err());
    }

    #[test]
    fn restart_keeps_weights_with_a_broken_list() {
        check_recovery("broken", |path| std::fs::write(path, b"[").unwrap());
    }

    #[test]
    fn restart_keeps_weights_with_an_unreadable_list() {
        check_recovery("unreadable", |path| {
            std::fs::remove_file(path).unwrap();
            std::fs::create_dir(path).unwrap();
        });
    }

    #[test]
    fn restart_keeps_weights_without_a_list() {
        check_recovery("absent", |path| std::fs::remove_file(path).unwrap());
    }

    fn check_recovery(tag: &str, damage: impl FnOnce(&Path)) {
        let data = temp(tag);
        let dir = data.join(DIR);
        std::fs::create_dir_all(&dir).unwrap();
        let list = dir.join(LIST);
        let tmp = dir.join(".upload.part");
        let id = "a".repeat(64);
        let loras = Loras::load(Some(data.clone()));
        std::fs::write(&tmp, b"saved").unwrap();
        loras.add(&tmp, &id, "One".into(), None, false, 5).unwrap();
        let original = std::fs::read(&list).unwrap();
        damage(&list);
        let again = Loras::load(Some(data.clone()));
        assert_eq!(std::fs::read(dir.join(file_name(&id))).unwrap(), b"saved");
        std::fs::write(&tmp, b"new").unwrap();
        assert!(matches!(again.add(&tmp, &id, "New".into(), None, false, 3), Err(LoraError::Disk(_))));
        if list.is_dir() {
            std::fs::remove_dir(&list).unwrap();
        }
        std::fs::write(&list, original).unwrap();
        let repaired = Loras::load(Some(data.clone()));
        assert_eq!(repaired.views(), loras.views());
        repaired.delete(&id).unwrap();
        std::fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn a_partial_list_allows_reads_but_never_replaces_the_original() {
        let data = temp("partial");
        let dir = data.join(DIR);
        std::fs::create_dir_all(&dir).unwrap();
        let list = dir.join(LIST);
        let tmp = dir.join(".upload.part");
        let a = "a".repeat(64);
        let b = "b".repeat(64);
        let loras = Loras::load(Some(data.clone()));
        for id in [&a, &b] {
            std::fs::write(&tmp, id).unwrap();
            loras.add(&tmp, id, id[..1].into(), None, false, 64).unwrap();
        }
        let mut partial = loras.lock().clone();
        partial[1].family = Some("future".into());
        let rejected = serde_json::to_vec(&partial).unwrap();
        std::fs::write(&list, &rejected).unwrap();
        for _ in 0..2 {
            let again = Loras::load(Some(data.clone()));
            assert!(again.find(&a).is_some());
            assert!(again.find(&b).is_none());
            let change = LoraChangeBody { name: "New".into(), family: None };
            assert!(matches!(again.change(&a, change), Err(LoraError::Disk(_))));
            assert!(matches!(again.delete(&a), Err(LoraError::Disk(_))));
            assert_eq!(std::fs::read(&list).unwrap(), rejected);
            assert_eq!(std::fs::read_to_string(dir.join(file_name(&b))).unwrap(), b);
        }
        std::fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn restart_distinguishes_a_missing_weight_from_a_directory() {
        let data = temp("metadata");
        let dir = data.join(DIR);
        std::fs::create_dir_all(&dir).unwrap();
        let tmp = dir.join(".upload.part");
        std::fs::write(&tmp, b"unfinished").unwrap();
        let loras = Loras::load(Some(data.clone()));
        assert!(!tmp.exists());
        let id = "a".repeat(64);
        std::fs::write(&tmp, b"saved").unwrap();
        loras.add(&tmp, &id, "One".into(), None, false, 5).unwrap();
        let path = dir.join(file_name(&id));
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        std::fs::write(&tmp, b"pending").unwrap();
        let again = Loras::load(Some(data.clone()));
        assert!(again.views().is_empty());
        assert!(matches!(again.writable_dir(), Err(LoraError::Disk(_))));
        assert!(tmp.exists());
        std::fs::remove_dir(path).unwrap();
        let missing = Loras::load(Some(data.clone()));
        assert!(missing.views().is_empty());
        assert!(missing.writable_dir().is_ok());
        assert!(!tmp.exists());
        std::fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn the_list_survives_a_restart_and_drops_strays() {
        let data = temp("list");
        let dir = data.join(DIR);
        std::fs::create_dir_all(&dir).unwrap();
        let loras = Loras::load(Some(data.clone()));
        let id = "b".repeat(64);
        let tmp = dir.join(".upload-x.part");
        std::fs::write(&tmp, b"bytes").unwrap();
        let v = loras.add(&tmp, &id, "One".into(), Some("sdxl".into()), true, 5).unwrap();
        assert_eq!((v.family_name.as_deref(), v.family_from_file), (Some("SDXL"), true));
        // The same file again.
        std::fs::write(&tmp, b"bytes").unwrap();
        assert_eq!(loras.add(&tmp, &id, "Two".into(), None, false, 5), Err(LoraError::Exists("One".into())));
        assert!(!tmp.exists());
        // A stray file and a cut-off upload go at the next start.
        std::fs::write(dir.join(format!("{}.safetensors", "c".repeat(64))), b"x").unwrap();
        std::fs::write(dir.join(".upload-y.part"), b"x").unwrap();
        let again = Loras::load(Some(data.clone()));
        assert_eq!(again.views().len(), 1);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2, "the list and the one LoRA");
        let changed = again.change(&id, LoraChangeBody { name: "Renamed".into(), family: None }).unwrap();
        assert_eq!((changed.name.as_str(), changed.family, changed.family_from_file), ("Renamed", None, false));
        assert!(matches!(
            again.change(&id, LoraChangeBody { name: "x".into(), family: Some("nope".into()) }),
            Err(LoraError::Invalid(_))
        ));
        assert_eq!(again.delete(&id).unwrap().name, "Renamed");
        assert!(!dir.join(format!("{id}.safetensors")).exists());
        assert_eq!(again.delete(&id), Err(LoraError::NotFound(id.clone())));
        assert!(Loras::load(Some(data.clone())).views().is_empty());
        let _ = std::fs::remove_dir_all(&data);
    }

    #[test]
    fn a_lora_must_match_the_models_family() {
        let data = temp("match");
        let dir = data.join(DIR);
        std::fs::create_dir_all(&dir).unwrap();
        let loras = Loras::load(Some(data.clone()));
        let tmp = dir.join(".t.part");
        let (sdxl, flux, unknown) = ("1".repeat(64), "2".repeat(64), "3".repeat(64));
        for (id, family) in [(&sdxl, Some("sdxl")), (&flux, Some("flux2-klein-4b")), (&unknown, None)] {
            std::fs::write(&tmp, id.as_bytes()).unwrap();
            loras.add(&tmp, id, id[..4].into(), family.map(String::from), false, 64).unwrap();
        }
        let ok = uses(&loras, &[(sdxl.clone(), 0.7)], "sdxl-base-1.0").unwrap();
        assert_eq!(ok[0].strength, 0.7);
        assert!(ok[0].path.is_absolute() && ok[0].path.ends_with(format!("{sdxl}.safetensors")));
        assert!(uses(&loras, &[(sdxl.clone(), 1.0)], "illustrious-xl-v2.0").is_ok());
        let wrong = uses(&loras, &[(flux.clone(), 1.0)], "sdxl-base-1.0").unwrap_err();
        assert_eq!(wrong.status(), 400);
        // An unknown family on either side goes ahead.
        assert!(uses(&loras, &[(unknown.clone(), 1.0)], "sdxl-base-1.0").is_ok());
        assert!(uses(&loras, &[(flux.clone(), 1.0)], "my-own-model").is_ok());
        assert_eq!(uses(&loras, &[("4".repeat(64), 1.0)], "sdxl-base-1.0").unwrap_err().status(), 404);
        let _ = std::fs::remove_dir_all(&data);
    }
}
