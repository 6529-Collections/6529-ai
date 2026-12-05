//! `6529-ai-cli bench`: a fixed suite run against the service on this
//! computer, written to one JSON file ([`report`]) that holds the
//! service's version, the package's commit and engines, the models' files
//! by SHA-256, the machine, and every setting, so a rerun can ask the same
//! and compare.
//!
//! The suite, each part in turn:
//!
//! - chat: each model at 1, 8 and 32 streams at once, every reply
//!   streamed and run to the same number of tokens;
//! - an image at a fixed size, step count and seed, twice;
//! - a minute of audio transcribed, twice;
//! - sessions: started cold, then one put to sleep and woken.
//!
//! By default the bench serves each model itself, one at a time, records
//! the fit check's verdict, and stops serving it after its part, so no
//! model shares the memory with another. Each request goes through the
//! service's API with the owner token, as the command line's other
//! commands do.

mod answers;
mod report;
mod stream;
mod turns;
mod wav;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::Api;
pub use report::{tables, Run};
use report::{
    ChatResult, ChatSettings, ColdStart, EngineVersion, FileRecord, Fit, GpuRecord, ImageResult, ImageSettings, Level,
    Machine, ModelRecord, SessionSettings, SessionsResult, Settings, Skipped, SpeechResult, SpeechSettings,
    StreamSample, TimedRun, Wake, FORMAT,
};

/// The chat prompt every run sends: about 60 tokens, so the replies'
/// tokens weigh more than the prompt's.
pub const CHAT_PROMPT: &str = "Write a short story about a lighthouse keeper who finds a message in a bottle. \
     Describe the island, the weather that morning, what the message says, and what the keeper decides to do \
     about it. Use plain language and keep every sentence short.";
pub const IMAGE_PROMPT: &str = "a red lighthouse on a rocky island at sunrise, calm sea, photograph";

const DEFAULT_CHAT: [&str; 2] = ["qwen3-0.6b", "qwen3-4b-gguf"];
const DEFAULT_IMAGE: &str = "sdxl-base-1.0";
const DEFAULT_SPEECH: &str = "whisper-large-v3-turbo";
const SEED: u64 = 6529;
const IMAGE_SIZE: &str = "512x512";
const IMAGE_STEPS: u32 = 20;
const IMAGES: u32 = 2;
const TRANSCRIPTIONS: u32 = 2;
const AUDIO_SECONDS: u32 = 60;
/// A single stream runs three times; 8 and 32 streams once, which already
/// gives 8 and 32 samples.
const SINGLE_ROUNDS: u32 = 3;

/// The longest one request may take, an image on a slow CPU included.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30 * 60);
/// The longest a model may take to download and start.
const READY_TIMEOUT: Duration = Duration::from_secs(60 * 60);
/// How often the bench asks whether a model is ready. It asks the service
/// on this computer, never a remote one.
const READY_POLL: Duration = Duration::from_secs(3);

/// How long the bench waits for the service to answer again after it
/// stopped, such as when systemd starts it again.
const RECONNECT: Duration = Duration::from_secs(3 * 60);

const PARTS: [&str; 4] = ["chat", "image", "speech", "sessions"];

/// The service the bench talks to. Each start of the service writes a new
/// owner token to `run/api.json`, so after the service stops and starts
/// again the bench reads the file again and checks the new process's
/// identity, as every command does.
pub struct Service {
    data: PathBuf,
    conn: std::sync::Mutex<Conn>,
}

#[derive(Clone)]
struct Conn {
    url: String,
    token: String,
    pid: u32,
    client: reqwest::Client,
}

impl Conn {
    fn of(api: Api) -> Conn {
        Conn { url: api.info.url, token: api.info.token, pid: api.info.pid, client: api.client }
    }
}

impl Service {
    pub fn new(data: &Path, api: Api) -> Service {
        Service { data: data.to_path_buf(), conn: std::sync::Mutex::new(Conn::of(api)) }
    }

    fn conn(&self) -> Conn {
        self.conn.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn url(&self) -> String {
        self.conn().url
    }

    fn token(&self) -> String {
        self.conn().token
    }

    fn client(&self) -> reqwest::Client {
        self.conn().client
    }

    /// The service's process, as `run/api.json` named it when the bench
    /// last connected.
    fn pid(&self) -> u32 {
        self.conn().pid
    }

    /// Connects again, for up to `RECONNECT`. False when no service
    /// answered in that time.
    async fn reconnect(&self) -> bool {
        let t0 = Instant::now();
        while t0.elapsed() < RECONNECT {
            if let Ok(api) = Api::connect(&self.data).await {
                *self.conn.lock().unwrap_or_else(|e| e.into_inner()) = Conn::of(api);
                return true;
            }
            tokio::time::sleep(READY_POLL).await;
        }
        false
    }
}

/// What `bench` was asked to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    pub out: Option<PathBuf>,
    pub chat: Vec<String>,
    pub image: String,
    pub speech: String,
    pub audio: Option<PathBuf>,
    pub streams: Vec<u32>,
    pub tokens: u32,
    /// Cold starts and wakes; 0 skips sessions.
    pub sessions: u32,
    /// Sleeps and wakes, when not `sessions`; 0 puts no session to sleep,
    /// as on a Mac whose screen is locked, where a sleep needs the login
    /// keychain.
    pub wakes: Option<u32>,
    pub build_info: Option<PathBuf>,
    /// Serve each model, one at a time, and stop serving it after.
    pub serve: bool,
    pub skip: Vec<String>,
    /// The run's name for the service's settings, kept in the file.
    pub label: Option<String>,
    /// Turns of the conversation each chat model has; 0 skips the part.
    pub turns: u32,
    /// Asks each chat model the fixed questions of the answers part.
    pub answers: bool,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            out: None,
            chat: DEFAULT_CHAT.iter().map(|s| s.to_string()).collect(),
            image: DEFAULT_IMAGE.into(),
            speech: DEFAULT_SPEECH.into(),
            audio: None,
            streams: vec![1, 8, 32],
            tokens: 128,
            sessions: 3,
            wakes: None,
            build_info: None,
            serve: true,
            skip: Vec::new(),
            label: None,
            turns: 0,
            answers: false,
        }
    }
}

impl Options {
    fn skips(&self, part: &str) -> bool {
        self.skip.iter().any(|s| s == part)
    }
}

fn list(v: &str) -> Vec<String> {
    v.split(',').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect()
}

/// Reads `bench`'s options.
pub fn parse(opts: &[&str]) -> Result<Options, String> {
    let mut o = Options::default();
    let mut it = opts.iter();
    while let Some(flag) = it.next() {
        let mut value = || it.next().copied().ok_or(format!("{flag} needs a value"));
        match *flag {
            "--out" => o.out = Some(PathBuf::from(value()?)),
            "--chat" => o.chat = list(value()?),
            "--image" => o.image = value()?.to_string(),
            "--speech" => o.speech = value()?.to_string(),
            "--audio" => o.audio = Some(PathBuf::from(value()?)),
            "--streams" => {
                let v = value()?;
                o.streams = list(v)
                    .iter()
                    .map(|s| s.parse::<u32>().ok().filter(|n| (1..=256).contains(n)))
                    .collect::<Option<Vec<_>>>()
                    .filter(|v| !v.is_empty())
                    .ok_or(format!("--streams takes numbers from 1 to 256, such as 1,8,32, not {v}"))?;
            }
            "--tokens" => {
                o.tokens = value()?
                    .parse()
                    .ok()
                    .filter(|n| (2..=8192).contains(n))
                    .ok_or("--tokens takes a number from 2 to 8192")?
            }
            "--sessions" => {
                o.sessions =
                    value()?.parse().ok().filter(|n| *n <= 20).ok_or("--sessions takes a number from 0 to 20")?
            }
            "--wakes" => {
                o.wakes = Some(value()?.parse().ok().filter(|n| *n <= 20).ok_or("--wakes takes a number from 0 to 20")?)
            }
            "--build-info" => o.build_info = Some(PathBuf::from(value()?)),
            "--label" => {
                let v = value()?.trim();
                if v.is_empty() || v.len() > 80 || v.contains('|') {
                    return Err("--label takes a name of up to 80 characters, without |".into());
                }
                o.label = Some(v.to_string());
            }
            "--turns" => {
                let most = turns::QUESTIONS.len() as u32;
                o.turns = value()?
                    .parse()
                    .ok()
                    .filter(|n| *n <= most)
                    .ok_or(format!("--turns takes a number from 0 to {most}"))?
            }
            "--answers" => o.answers = true,
            "--no-serve" => o.serve = false,
            "--skip" => {
                let v = value()?;
                for p in list(v) {
                    if !PARTS.contains(&p.as_str()) {
                        return Err(format!("--skip takes {}, not {p}", PARTS.join(", ")));
                    }
                    o.skip.push(p);
                }
            }
            other => return Err(format!("unknown option {other}")),
        }
    }
    Ok(o)
}

/// `bench table FILE...`: the files' results as Markdown tables.
pub fn table(files: &[PathBuf]) -> Result<String, String> {
    let mut runs = Vec::new();
    for f in files {
        let text = std::fs::read_to_string(f).map_err(|e| format!("cannot read {}: {e}", f.display()))?;
        let run: Run = serde_json::from_str(&text).map_err(|e| format!("{} is not a bench file: {e}", f.display()))?;
        report::check(&run).map_err(|e| format!("{}: {e}", f.display()))?;
        runs.push(run);
    }
    Ok(tables(&runs))
}

/// A response's status and JSON body, whatever the status. When the
/// service doesn't answer, or refuses the token with HTTP 401 because it
/// started again with a new one, the bench connects again and sends the
/// request once more.
async fn call(api: &Service, method: reqwest::Method, path: &str, body: Option<Value>) -> Result<(u16, Value), String> {
    let mut again = true;
    loop {
        let c = api.conn();
        let mut rb = c.client.request(method.clone(), format!("{}{path}", c.url)).bearer_auth(&c.token);
        if let Some(b) = &body {
            rb = rb.json(b);
        }
        let sent = tokio::time::timeout(REQUEST_TIMEOUT, rb.send())
            .await
            .map_err(|_| format!("{path}: no answer in {} minutes", REQUEST_TIMEOUT.as_secs() / 60))?;
        let failed = match sent {
            Ok(r) if r.status() != reqwest::StatusCode::UNAUTHORIZED || !again => {
                let status = r.status().as_u16();
                return Ok((status, r.json::<Value>().await.unwrap_or(Value::Null)));
            }
            Ok(_) => format!("{path}: HTTP 401"),
            Err(e) => format!("{path}: {e}"),
        };
        if !again || !api.reconnect().await {
            return Err(failed);
        }
        again = false;
    }
}

fn message(v: &Value) -> String {
    v["error"]["message"].as_str().map(str::to_string).unwrap_or_else(|| v.to_string())
}

fn secs(d: Duration) -> f64 {
    (d.as_secs_f64() * 1000.0).round() / 1000.0
}

/// Runs the suite and writes its file. Returns what the command prints.
pub async fn run(api: &Service, o: &Options) -> Result<String, String> {
    let started = utc_now();
    let (code, status) = call(api, reqwest::Method::GET, "/ai/v1/status", None).await?;
    if code != 200 {
        return Err(format!("the service's status: {}", message(&status)));
    }
    let mut run = Run { format: FORMAT.into(), started, ..Run::default() };
    run.machine = machine_of(&status);
    run.app.version = status["version"].as_str().unwrap_or("").to_string();
    run.app.bench_version = bench_version();
    if let Some(info) = read_build_info(o.build_info.as_deref())? {
        apply_build_info(&mut run, &info);
    }
    run.settings = Settings {
        chat: ChatSettings {
            models: o.chat.clone(),
            prompt: CHAT_PROMPT.into(),
            max_tokens: o.tokens,
            streams: o.streams.clone(),
            rounds: o.streams.iter().map(|s| rounds_for(*s)).collect(),
            temperature: 0.0,
            seed: SEED,
            ignore_eos: true,
        },
        image: ImageSettings {
            model: Some(o.image.clone()),
            prompt: IMAGE_PROMPT.into(),
            size: IMAGE_SIZE.into(),
            steps: IMAGE_STEPS,
            seed: SEED,
            count: IMAGES,
        },
        speech: SpeechSettings {
            model: Some(o.speech.clone()),
            seconds: AUDIO_SECONDS as f64,
            language: "en".into(),
            count: TRANSCRIPTIONS,
            ..SpeechSettings::default()
        },
        sessions: SessionSettings { cold: o.sessions, wakes: o.wakes.unwrap_or(o.sessions) },
        serve: o.serve,
        label: o.label.clone(),
        turns: o.turns,
        answers: o.answers,
    };
    // The audio first, so a bad file stops the run before any model loads.
    let minute = if o.skips("speech") {
        None
    } else {
        match &o.audio {
            Some(path) => {
                let bytes = std::fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
                let wav = wav::Wav::parse(&bytes).map_err(|e| format!("{}: {e}", path.display()))?;
                let minute = wav.exactly(AUDIO_SECONDS);
                run.settings.speech.source_sha256 = Some(hex(&Sha256::digest(&bytes)));
                run.settings.speech.source_seconds = Some((wav.seconds() * 1000.0).round() / 1000.0);
                run.settings.speech.minute_sha256 = Some(hex(&Sha256::digest(&minute)));
                Some(minute)
            }
            None => {
                run.skipped.push(Skipped { part: "speech".into(), why: "no --audio file was given".into() });
                None
            }
        }
    };

    if o.skips("chat") {
        run.skipped.push(Skipped { part: "chat".into(), why: "--skip chat".into() });
    }
    // The chat models serve the chat part, the turns and the answers.
    if !o.skips("chat") || o.turns > 0 || o.answers {
        for model in &o.chat {
            let (rec, ours) = prepare(api, model, "chat", o.serve).await;
            let ok = rec.error.is_none();
            run.models.push(rec);
            if ok && !o.skips("chat") {
                eprintln!("bench: chat with {model}");
                run.chat.push(chat(api, model, o).await);
            }
            if ok && o.turns > 0 {
                eprintln!("bench: {} turns with {model}", o.turns);
                run.turns.push(turns::run(api, model, o.turns).await);
            }
            if ok && o.answers {
                eprintln!("bench: answers from {model}");
                run.answers.push(answers::run(api, model).await);
            }
            if ours {
                unserve(api, model).await;
            }
        }
    }
    for (part, model) in [("image", &o.image), ("speech", &o.speech)] {
        if o.skips(part) {
            run.skipped.push(Skipped { part: part.into(), why: format!("--skip {part}") });
            continue;
        }
        if part == "speech" && minute.is_none() {
            continue;
        }
        let (rec, ours) = prepare(api, model, part, o.serve).await;
        let ok = rec.error.is_none();
        run.models.push(rec);
        if ok {
            eprintln!("bench: {part} with {model}");
            if part == "image" {
                run.images.push(ImageResult { model: model.clone(), runs: images(api, model).await });
            } else if let Some(m) = &minute {
                run.speech.push(SpeechResult { model: model.clone(), runs: transcriptions(api, model, m).await });
            }
        }
        if ours {
            unserve(api, model).await;
        }
    }
    if o.skips("sessions") || o.sessions == 0 {
        run.skipped.push(Skipped { part: "sessions".into(), why: "--skip sessions, or --sessions 0".into() });
    } else {
        match sessions(api, o.sessions, o.wakes.unwrap_or(o.sessions)).await {
            Ok(s) => run.sessions = Some(s),
            Err(why) => run.skipped.push(Skipped { part: "sessions".into(), why }),
        }
    }
    run.ended = utc_now();

    let path = o.out.clone().unwrap_or_else(|| default_name(&run));
    let text = serde_json::to_string_pretty(&run).map_err(|e| e.to_string())?;
    std::fs::write(&path, text + "\n").map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    Ok(format!("{}\nwrote {}\n", tables(std::slice::from_ref(&run)), path.display()))
}

fn rounds_for(streams: u32) -> u32 {
    if streams == 1 {
        SINGLE_ROUNDS
    } else {
        1
    }
}

/// `bench-<machine>-<date>.json` in the current folder.
fn default_name(run: &Run) -> PathBuf {
    let machine: String = report::machine_name(&run.machine)
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '-' })
        .collect();
    PathBuf::from(format!("bench-{machine}-{}.json", run.started.get(..10).unwrap_or("run")))
}

fn bench_version() -> String {
    match option_env!("AI_6529_BENCH_COMMIT") {
        Some(c) => format!("{} {c}", env!("CARGO_PKG_VERSION")),
        None => env!("CARGO_PKG_VERSION").to_string(),
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The time now, UTC, as `2026-11-29T21:04:05Z`.
fn utc_now() -> String {
    ai_store::utc_text(ai_store::now_unix()).replacen(' ', "T", 1) + "Z"
}

/// The machine from the service's probe, and what the probe leaves out:
/// the OS release, the kernel and NVIDIA's driver.
fn machine_of(status: &Value) -> Machine {
    let p: ai_types::MachineProfile = serde_json::from_value(status["machine"].clone()).unwrap_or_default();
    let os = serde_json::to_value(p.os).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default();
    Machine {
        instance_type: p.cloud.as_ref().and_then(|c| c.instance_type.clone()),
        cloud: p
            .cloud
            .as_ref()
            .and_then(|c| serde_json::to_value(c.provider).ok())
            .and_then(|v| v.as_str().map(str::to_string)),
        os,
        os_release: os_release(),
        kernel: kernel(),
        arch: p.arch.clone(),
        cpu: p.cpu.model.clone(),
        logical_cores: p.cpu.logical_cores,
        memory_bytes: p.memory_bytes,
        gpus: p.gpus.iter().map(|g| GpuRecord { name: g.name.clone(), memory_bytes: g.memory_bytes }).collect(),
        driver: first_line("nvidia-smi", &["--query-gpu=driver_version", "--format=csv,noheader"]),
    }
}

fn first_line(program: &str, args: &[&str]) -> Option<String> {
    let out = std::process::Command::new(program).args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8_lossy(&out.stdout).lines().next().map(|l| l.trim().to_string()).filter(|l| !l.is_empty())
}

fn os_release() -> Option<String> {
    if cfg!(target_os = "linux") {
        let text = std::fs::read_to_string("/etc/os-release").ok()?;
        text.lines().find_map(|l| l.strip_prefix("PRETTY_NAME=")).map(|v| v.trim_matches('"').to_string())
    } else if cfg!(target_os = "macos") {
        first_line("sw_vers", &["-productVersion"]).map(|v| format!("macOS {v}"))
    } else {
        None
    }
}

fn kernel() -> Option<String> {
    if cfg!(windows) {
        None
    } else {
        first_line("uname", &["-r"])
    }
}

/// The package's build-info.json: the file named, else the one beside
/// the folder this program is in, where every package keeps it.
fn read_build_info(named: Option<&Path>) -> Result<Option<Value>, String> {
    let path = match named {
        Some(p) => p.to_path_buf(),
        None => {
            let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)) else {
                return Ok(None);
            };
            match [dir.join("build-info.json"), dir.join("..").join("build-info.json")]
                .into_iter()
                .find(|p| p.is_file())
            {
                Some(p) => p,
                None => return Ok(None),
            }
        }
    };
    let text = std::fs::read_to_string(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    serde_json::from_str(&text).map(Some).map_err(|e| format!("{} is not JSON: {e}", path.display()))
}

fn apply_build_info(run: &mut Run, info: &Value) {
    let text = |v: &Value| v.as_str().map(str::to_string);
    run.app.commit = text(&info["commit"]);
    run.app.dirty = info["dirty"].as_bool();
    run.app.target = text(&info["target"]);
    run.app.cuda = match &info["cuda"] {
        Value::Null => None,
        Value::String(s) => Some(s.clone()),
        other => Some(other.to_string()),
    };
    run.app.engines = info["engines"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|e| EngineVersion {
                    name: e["name"].as_str().unwrap_or("").to_string(),
                    tag: text(&e["tag"]),
                    commit: text(&e["commit"]),
                })
                .collect()
        })
        .unwrap_or_default();
}

/// The model's registry entry and its fit check verdict, served by the
/// bench when it isn't and `serve` says so. Returns whether the bench
/// served it, so it stops serving it after.
async fn prepare(api: &Service, name: &str, part: &str, serve: bool) -> (ModelRecord, bool) {
    let mut rec = ModelRecord {
        name: name.into(),
        part: part.into(),
        fit: Fit { verdict: "not_checked".into(), words: None },
        ..ModelRecord::default()
    };
    let path = format!("/ai/v1/registry/{name}");
    let detail = match call(api, reqwest::Method::GET, &path, None).await {
        Ok((200, v)) => v,
        Ok((_, v)) => {
            rec.error = Some(format!("not in the registry: {}", message(&v)));
            return (rec, false);
        }
        Err(e) => {
            rec.error = Some(e);
            return (rec, false);
        }
    };
    rec.engine = detail["engine"].as_str().map(str::to_string);
    rec.manifest_cid = detail["manifestCid"].as_str().map(str::to_string);
    rec.files = detail["files"]
        .as_array()
        .map(|fs| {
            fs.iter()
                .map(|f| FileRecord {
                    path: f["path"].as_str().unwrap_or("").into(),
                    sha256: f["sha256"].as_str().unwrap_or("").into(),
                    bytes: f["bytes"].as_u64().unwrap_or(0),
                })
                .collect()
        })
        .unwrap_or_default();
    let served = detail["served"].as_bool().unwrap_or(false);
    let mut ours = false;
    let t0 = Instant::now();
    let pid = api.pid();
    if !served {
        if !serve {
            rec.error = Some("not served here; serve it first, or run without --no-serve".into());
            return (rec, false);
        }
        match call(api, reqwest::Method::POST, &format!("{path}/serve"), Some(json!({"on": true}))).await {
            Ok((200, _)) => {
                // The serve passed the fit check by the files' size; the
                // check by working memory comes at the start, and a model
                // it holds back shows `notStarted` below.
                ours = true;
                rec.fit = Fit { verdict: "fits".into(), words: None };
            }
            Ok((409, v)) if v["error"]["code"] == "does_not_fit" => {
                rec.fit = Fit { verdict: "does_not_fit".into(), words: Some(message(&v)) };
                rec.error = Some("the fit check held it back".into());
                return (rec, false);
            }
            Ok((_, v)) => {
                rec.error = Some(format!("serving it failed: {}", message(&v)));
                return (rec, false);
            }
            Err(e) => {
                rec.error = Some(e);
                return (rec, false);
            }
        }
    }
    // Ready, held back at start, or failed.
    loop {
        let view = match call(api, reqwest::Method::GET, &path, None).await {
            Ok((200, v)) => v,
            Ok((_, v)) => {
                rec.error = Some(message(&v));
                break;
            }
            Err(e) => {
                rec.error = Some(format!("the service stopped answering while the model loaded: {e}"));
                break;
            }
        };
        if api.pid() != pid {
            rec.error = Some(format!(
                "the service started again while the model loaded, as process {} after {pid}; its log says why, \
                 such as a process the kernel killed for lack of memory",
                api.pid()
            ));
            break;
        }
        if let Some(words) = view["notStarted"].as_str() {
            rec.fit = Fit { verdict: "does_not_fit".into(), words: Some(words.to_string()) };
            rec.error = Some("the fit check held it back".into());
            break;
        }
        match view["engineState"].as_str() {
            Some("ready") => {
                rec.fit = Fit { verdict: "fits".into(), words: None };
                if ours {
                    rec.ready_seconds = Some(secs(t0.elapsed()));
                }
                break;
            }
            Some("failed") => {
                rec.fit = Fit { verdict: "fits".into(), words: None };
                rec.error = Some(format!("its engine failed: {}", view["engineDetail"].as_str().unwrap_or("")));
                break;
            }
            _ => {}
        }
        if view["fetch"]["state"] == "failed" {
            rec.error = Some(format!("its fetch failed: {}", view["fetch"]));
            break;
        }
        if t0.elapsed() > READY_TIMEOUT {
            rec.error = Some(format!("not ready after {} minutes", READY_TIMEOUT.as_secs() / 60));
            break;
        }
        tokio::time::sleep(READY_POLL).await;
    }
    (rec, ours)
}

/// Stops serving a model the bench served, and waits until its engine is
/// gone, so the next model has the memory alone.
async fn unserve(api: &Service, name: &str) {
    let path = format!("/ai/v1/registry/{name}");
    // A service that keeps starting again, the model with it, answers
    // between its starts: the call goes in then.
    let t0 = Instant::now();
    while call(api, reqwest::Method::POST, &format!("{path}/serve"), Some(json!({"on": false}))).await.is_err() {
        if t0.elapsed() > RECONNECT {
            eprintln!("bench: {name} could not be stopped: the service doesn't answer");
            return;
        }
    }
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_secs(120) {
        match call(api, reqwest::Method::GET, &path, None).await {
            Ok((200, v)) if !v["served"].as_bool().unwrap_or(false) => return,
            Ok(_) => {}
            Err(_) => return,
        }
        tokio::time::sleep(READY_POLL).await;
    }
    eprintln!("bench: {name} still runs 2 minutes after its serve was stopped");
}

fn chat_body(model: &str, max_tokens: u32) -> Value {
    json!({
        "model": model,
        "messages": [{"role": "user", "content": CHAT_PROMPT}],
        "max_tokens": max_tokens,
        "temperature": 0,
        "seed": SEED,
        "ignore_eos": true,
        "stream": true,
        "stream_options": {"include_usage": true},
    })
}

/// One streamed chat request, timed from the moment it is sent.
async fn one_stream(client: reqwest::Client, url: String, token: String, body: Value) -> StreamSample {
    stream_reply(client, url, token, body).await.0
}

/// One streamed chat request, timed from the moment it is sent, and the
/// reply's text without its reasoning.
async fn stream_reply(client: reqwest::Client, url: String, token: String, body: Value) -> (StreamSample, String) {
    let t0 = Instant::now();
    let mut sample = StreamSample::default();
    let deadline = t0 + REQUEST_TIMEOUT;
    let sent = tokio::time::timeout(REQUEST_TIMEOUT, client.post(&url).bearer_auth(&token).json(&body).send()).await;
    let mut resp = match sent {
        Ok(Ok(r)) => r,
        Ok(Err(e)) => {
            sample.error = Some(e.to_string());
            sample.seconds = secs(t0.elapsed());
            return (sample, String::new());
        }
        Err(_) => {
            sample.error = Some("no answer in time".into());
            sample.seconds = secs(t0.elapsed());
            return (sample, String::new());
        }
    };
    if !resp.status().is_success() {
        let status = resp.status().as_u16();
        let v: Value = resp.json().await.unwrap_or(Value::Null);
        sample.error = Some(format!("HTTP {status}: {}", message(&v)));
        sample.seconds = secs(t0.elapsed());
        return (sample, String::new());
    }
    let mut reader = stream::Reader::default();
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match tokio::time::timeout(left, resp.chunk()).await {
            Ok(Ok(Some(bytes))) => reader.feed(&bytes, Instant::now()),
            Ok(Ok(None)) => break,
            Ok(Err(e)) => {
                reader.error = Some(format!("the stream broke off: {e}"));
                break;
            }
            Err(_) => {
                reader.error = Some("the stream ran out of time".into());
                break;
            }
        }
    }
    sample.seconds = secs(t0.elapsed());
    sample.ttft_s = reader.first.map(|f| secs(f.saturating_duration_since(t0)));
    sample.tokens_per_s = reader.tokens_per_second().map(|r| (r * 100.0).round() / 100.0);
    sample.completion_tokens = reader.completion_tokens;
    sample.prompt_tokens = reader.prompt_tokens;
    sample.error = reader.error;
    sample.timings = reader.timings;
    (sample, reader.content)
}

async fn chat(api: &Service, model: &str, o: &Options) -> ChatResult {
    let url = format!("{}/v1/chat/completions", api.url());
    // One short reply first, so the first measured one doesn't load anything.
    let _ = one_stream(api.client(), url.clone(), api.token(), chat_body(model, 16)).await;
    let mut levels = Vec::new();
    for &streams in &o.streams {
        let rounds = rounds_for(streams);
        let mut samples = Vec::new();
        let mut walls = Vec::new();
        for _ in 0..rounds {
            let t0 = Instant::now();
            let mut set = tokio::task::JoinSet::new();
            for _ in 0..streams {
                let body = chat_body(model, o.tokens);
                set.spawn(one_stream(api.client(), url.clone(), api.token(), body));
            }
            let mut round = Vec::new();
            while let Some(done) = set.join_next().await {
                round.push(done.unwrap_or_else(|e| StreamSample {
                    error: Some(format!("the request's task failed: {e}")),
                    ..StreamSample::default()
                }));
            }
            let wall = t0.elapsed().as_secs_f64();
            let tokens: u64 = round.iter().filter(|s| s.error.is_none()).filter_map(|s| s.completion_tokens).sum();
            walls.push((tokens, wall));
            samples.extend(round);
        }
        let summary = report::summarize(&samples, &walls);
        eprintln!(
            "bench: {model}, {streams} streams: first token {} s, {} tokens/s per stream, {} in all",
            summary.ttft_p50_s.map_or("-".into(), |v| format!("{v:.2}")),
            summary.tokens_per_s_p50.map_or("-".into(), |v| format!("{v:.1}")),
            summary.throughput_tokens_per_s.map_or("-".into(), |v| format!("{v:.1}")),
        );
        levels.push(Level { streams, rounds, requests: samples, summary });
    }
    ChatResult { model: model.into(), levels }
}

fn image_prompt() -> String {
    format!(
        "{IMAGE_PROMPT} <sd_cpp_extra_args>{{\"sample_params\":{{\"sample_steps\":{IMAGE_STEPS}}},\"seed\":{SEED}}}</sd_cpp_extra_args>"
    )
}

async fn images(api: &Service, model: &str) -> Vec<TimedRun> {
    let body = json!({"model": model, "prompt": image_prompt(), "size": IMAGE_SIZE, "n": 1});
    let mut runs = Vec::new();
    for _ in 0..IMAGES {
        let t0 = Instant::now();
        let got = call(api, reqwest::Method::POST, "/v1/images/generations", Some(body.clone())).await;
        let seconds = secs(t0.elapsed());
        runs.push(match got {
            Ok((200, v)) => match v["data"][0]["b64_json"].as_str() {
                // A PNG's first bytes, in base64.
                Some(b64) if b64.starts_with("iVBORw0KGgo") => {
                    TimedRun { seconds, size: Some((b64.trim_end_matches('=').len() * 3 / 4) as u64), error: None }
                }
                _ => TimedRun { seconds, size: None, error: Some("no PNG came back".into()) },
            },
            Ok((status, v)) => TimedRun { seconds, size: None, error: Some(format!("HTTP {status}: {}", message(&v))) },
            Err(e) => TimedRun { seconds, size: None, error: Some(e) },
        });
    }
    runs
}

async fn transcriptions(api: &Service, model: &str, minute: &[u8]) -> Vec<TimedRun> {
    let mut runs = Vec::new();
    for _ in 0..TRANSCRIPTIONS {
        let parts = [
            ai_api::multipart::Part::text("model", model),
            ai_api::multipart::Part::text("language", "en"),
            ai_api::multipart::Part::text("temperature", "0"),
            ai_api::multipart::Part::text("response_format", "json"),
            ai_api::multipart::Part {
                name: "file".into(),
                filename: Some("minute.wav".into()),
                content_type: Some("audio/wav".into()),
                data: minute.to_vec().into(),
            },
        ];
        let (content_type, body) = ai_api::multipart::build(&parts);
        let t0 = Instant::now();
        let sent = tokio::time::timeout(
            REQUEST_TIMEOUT,
            api.client()
                .post(format!("{}/v1/audio/transcriptions", api.url()))
                .bearer_auth(api.token())
                .header(reqwest::header::CONTENT_TYPE, content_type)
                .body(body)
                .send(),
        )
        .await;
        let run = match sent {
            Ok(Ok(r)) => {
                let status = r.status().as_u16();
                let v: Value = r.json().await.unwrap_or(Value::Null);
                let seconds = secs(t0.elapsed());
                match v["text"].as_str() {
                    Some(text) if status == 200 && !text.trim().is_empty() => {
                        TimedRun { seconds, size: Some(text.chars().count() as u64), error: None }
                    }
                    _ => TimedRun { seconds, size: None, error: Some(format!("HTTP {status}: {}", message(&v))) },
                }
            }
            Ok(Err(e)) => TimedRun { seconds: secs(t0.elapsed()), size: None, error: Some(e.to_string()) },
            Err(_) => TimedRun { seconds: secs(t0.elapsed()), size: None, error: Some("no answer in time".into()) },
        };
        runs.push(run);
    }
    runs
}

/// The image a session boots, as the chat tools pick it: this computer's
/// own programs, else the Debian guest, else the first one listed.
fn pick_image(images: &Value) -> Option<(String, String)> {
    let list = images["data"].as_array()?;
    let pick = list
        .iter()
        .find(|i| i["host"] == true)
        .or_else(|| list.iter().find(|i| i["name"].as_str().is_some_and(|n| n.starts_with("debian-13"))))
        .or_else(|| list.first())?;
    Some((pick["name"].as_str()?.to_string(), pick["digest"].as_str()?.to_string()))
}

fn session_body(id: &str, image: &(String, String), sleep: bool) -> Value {
    let mut b = json!({
        "id": id,
        "kind": "work",
        "image": {"digest": image.1, "path": image.0},
        "process": {"argv": ["sleep", "2147483647"]},
    });
    if sleep {
        b["sleep"] = json!({});
    }
    b
}

/// Seconds of one call that must succeed, or why it didn't. A command's
/// exit code must be 0.
async fn timed(api: &Service, path: &str, body: Value) -> Result<f64, String> {
    let t0 = Instant::now();
    match call(api, reqwest::Method::POST, path, Some(body)).await? {
        (200..=299, v) if v.get("code").is_none_or(|c| c == 0) => Ok(secs(t0.elapsed())),
        (200..=299, v) => Err(format!("{path}: the command ended with {}", v["code"])),
        (status, v) => Err(format!("{path}: HTTP {status}: {}", message(&v))),
    }
}

async fn sessions(api: &Service, n: u32, wakes: u32) -> Result<SessionsResult, String> {
    let (_, offers) = call(api, reqwest::Method::GET, "/ai/v1/offers", None).await?;
    let vm = offers["offers"].as_array().and_then(|a| a.iter().find(|o| o["offer"] == "vm")).cloned();
    if vm.as_ref().map(|o| o["state"].clone()) != Some(json!("running")) {
        return Err("the VM offer isn't running; turn it on on the Provider screen".into());
    }
    let (code, images) = call(api, reqwest::Method::GET, "/ai/v1/vm/images", None).await?;
    if code != 200 {
        return Err(format!("the images: {}", message(&images)));
    }
    let image = pick_image(&images).ok_or("the VM offer has no image to boot")?;
    let mut result =
        SessionsResult { image: image.0.clone(), image_digest: image.1.clone(), ..SessionsResult::default() };
    let tag = &ai_store::random_base32(5);
    let exec = json!({"argv": ["true"], "timeoutMs": 60000});
    for i in 0..n {
        let id = format!("bench-{tag}-cold-{i}");
        let mut c = ColdStart::default();
        match timed(api, "/ai/v1/vm/sessions", session_body(&id, &image, false)).await {
            Ok(s) => {
                c.start_s = Some(s);
                match timed(api, &format!("/ai/v1/vm/sessions/{id}/exec"), exec.clone()).await {
                    Ok(s) => c.first_exec_s = Some(s),
                    Err(e) => c.error = Some(e),
                }
            }
            Err(e) => c.error = Some(e),
        }
        let _ = call(api, reqwest::Method::POST, &format!("/ai/v1/vm/sessions/{id}/stop"), None).await;
        result.cold.push(c);
    }
    if wakes == 0 {
        result.wake_error = Some("--wakes 0: no session was put to sleep".into());
        return Ok(result);
    }
    let id = format!("bench-{tag}-sleep");
    if let Err(e) = timed(api, "/ai/v1/vm/sessions", session_body(&id, &image, true)).await {
        result.wake_error = Some(e);
        return Ok(result);
    }
    for _ in 0..wakes {
        let mut w = Wake::default();
        match timed(api, &format!("/ai/v1/vm/sessions/{id}/sleep"), json!({})).await {
            Ok(s) => w.sleep_s = Some(s),
            Err(e) => {
                w.error = Some(e);
                result.wakes.push(w);
                break;
            }
        }
        match timed(api, &format!("/ai/v1/vm/sessions/{id}/wake"), json!({})).await {
            Ok(s) => w.wake_s = Some(s),
            Err(e) => {
                w.error = Some(e);
                result.wakes.push(w);
                break;
            }
        }
        match timed(api, &format!("/ai/v1/vm/sessions/{id}/exec"), exec.clone()).await {
            Ok(s) => w.exec_s = Some(s),
            Err(e) => w.error = Some(e),
        }
        result.wakes.push(w);
    }
    let _ = call(api, reqwest::Method::POST, &format!("/ai/v1/vm/sessions/{id}/stop"), None).await;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_default_to_the_published_suite() {
        let o = parse(&[]).unwrap();
        assert_eq!(o.chat, ["qwen3-0.6b", "qwen3-4b-gguf"]);
        assert_eq!((o.image.as_str(), o.speech.as_str()), ("sdxl-base-1.0", "whisper-large-v3-turbo"));
        assert_eq!((o.streams.as_slice(), o.tokens, o.sessions, o.serve), (&[1, 8, 32][..], 128, 3, true));
    }

    #[test]
    fn options_are_read_and_bad_ones_refused() {
        let o = parse(&[
            "--out",
            "r.json",
            "--chat",
            "a, b",
            "--streams",
            "2,4",
            "--tokens",
            "64",
            "--no-serve",
            "--skip",
            "image,sessions",
            "--audio",
            "jfk.wav",
        ])
        .unwrap();
        assert_eq!(o.chat, ["a", "b"]);
        assert_eq!(o.streams, [2, 4]);
        assert_eq!((o.tokens, o.serve), (64, false));
        assert!(o.skips("image") && o.skips("sessions") && !o.skips("chat"));
        assert_eq!(o.audio.as_deref(), Some(Path::new("jfk.wav")));
        assert_eq!(o.wakes, None);
        assert_eq!(parse(&["--wakes", "0"]).unwrap().wakes, Some(0));
        assert!(parse(&["--wakes", "21"]).is_err());
        assert!(parse(&["--streams", "0"]).is_err());
        assert!(parse(&["--streams", ""]).is_err());
        assert!(parse(&["--tokens", "1"]).is_err());
        assert!(parse(&["--skip", "everything"]).unwrap_err().contains("chat, image, speech, sessions"));
        assert!(parse(&["--out"]).unwrap_err().contains("needs a value"));
        assert!(parse(&["--fast"]).is_err());
    }

    #[test]
    fn the_turns_and_answers_parts_run_when_asked_and_a_label_names_the_run() {
        let o = parse(&[]).unwrap();
        assert_eq!((o.turns, o.answers, o.label.as_deref()), (0, false, None));
        let o = parse(&["--turns", "6", "--answers", "--label", "q8_0 cache"]).unwrap();
        assert_eq!((o.turns, o.answers, o.label.as_deref()), (6, true, Some("q8_0 cache")));
        assert!(parse(&["--turns", "7"]).is_err());
        assert!(parse(&["--label", " "]).is_err());
        assert!(parse(&["--label", "a|b"]).is_err(), "a pipe would split the tables' cells");
    }

    #[test]
    fn a_single_stream_runs_three_rounds_and_the_others_one() {
        assert_eq!([1, 8, 32].map(rounds_for), [3, 1, 1]);
    }

    #[test]
    fn the_image_prompt_sets_steps_and_seed_in_one_json_line() {
        let p = image_prompt();
        let block = p.split("<sd_cpp_extra_args>").nth(1).unwrap().strip_suffix("</sd_cpp_extra_args>").unwrap();
        let v: Value = serde_json::from_str(block).unwrap();
        assert_eq!(v, json!({"sample_params": {"sample_steps": 20}, "seed": 6529}));
        assert!(!block.contains('\n'));
    }

    #[test]
    fn the_chat_request_asks_for_a_fixed_length_and_its_usage() {
        let b = chat_body("m", 128);
        assert_eq!(b["max_tokens"], 128);
        assert_eq!(b["ignore_eos"], true);
        assert_eq!(b["stream_options"]["include_usage"], true);
        assert_eq!(b["temperature"], 0);
    }

    #[test]
    fn build_info_fills_the_commit_and_engines() {
        let info = json!({
            "version": "0.1.0-rc.7", "target": "linux-x86_64-cuda", "commit": "383e2d3", "dirty": false,
            "cuda": "12.9",
            "engines": [{"name": "llama.cpp", "tag": "b12110", "commit": "cd959bae"}],
        });
        let mut run = Run::default();
        apply_build_info(&mut run, &info);
        assert_eq!(run.app.commit.as_deref(), Some("383e2d3"));
        assert_eq!(run.app.target.as_deref(), Some("linux-x86_64-cuda"));
        assert_eq!(run.app.cuda.as_deref(), Some("12.9"));
        assert_eq!(run.app.engines[0].tag.as_deref(), Some("b12110"));
    }

    #[test]
    fn sessions_boot_the_image_the_chat_tools_would() {
        let images = json!({"data": [
            {"name": "busybox", "digest": "sha256:aa", "host": false},
            {"name": "debian-13-x86_64", "digest": "sha256:bb", "host": false},
        ]});
        assert_eq!(pick_image(&images), Some(("debian-13-x86_64".into(), "sha256:bb".into())));
        let with_host = json!({"data": [
            {"name": "busybox", "digest": "sha256:aa", "host": false},
            {"name": "this-computer", "digest": "sha256:cc", "host": true},
        ]});
        assert_eq!(pick_image(&with_host).unwrap().0, "this-computer");
        assert_eq!(pick_image(&json!({"data": []})), None);
        let b = session_body("s", &("img".into(), "sha256:dd".into()), true);
        assert_eq!(b["image"], json!({"digest": "sha256:dd", "path": "img"}));
        assert_eq!(b["sleep"], json!({}));
    }

    #[test]
    fn default_names_carry_the_machine_and_the_date() {
        let mut run = Run { started: "2026-11-29T21:00:00Z".into(), ..Run::default() };
        run.machine.instance_type = Some("g6.xlarge".into());
        assert_eq!(default_name(&run), PathBuf::from("bench-g6.xlarge-2026-11-29.json"));
        run.machine = Machine { os: "macos".into(), arch: "aarch64".into(), ..Machine::default() };
        assert_eq!(default_name(&run), PathBuf::from("bench-macos-aarch64-2026-11-29.json"));
    }
}
