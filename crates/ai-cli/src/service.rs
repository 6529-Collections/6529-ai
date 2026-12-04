//! `6529-ai-cli stop`, `start` and `service`: the background service as
//! this computer runs it for you. The menu bar icon on a Mac and the tray
//! icon on Windows (crates/ai-tray) run these commands; you can run them
//! in a terminal too.
//!
//! - macOS: the service is your LaunchAgent `io.6529.ai`, which 6529
//!   AI.app writes. `stop` boots it out of launchd, so it stays stopped
//!   until `start`, until you open 6529 AI, or until you log in again.
//! - Windows: the service is the scheduled task `\6529 AI\Service`, which
//!   runs as you at every boot. `stop` runs the task `\6529 AI\Stop`, which
//!   ends that task and the programs it started, and `start` runs the
//!   service's task. The installer lets you run both tasks, so neither
//!   needs an administrator.
//! - Linux: the service is the system service `6529-ai`, which only root
//!   may stop, so `stop` and `start` refuse and name the systemctl
//!   command.
//!
//! The updater reads the same state before it installs a release
//! (`updater::Sys::stopped`), so a service stopped here stays stopped
//! through an update.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use serde_json::{json, Value};

/// The LaunchAgent's label on a Mac.
pub const MAC_LABEL: &str = "io.6529.ai";
/// The scheduled task on Windows.
pub const WINDOWS_TASK: &str = r"\6529 AI\Service";
/// The scheduled task that stops it, as SYSTEM, for you.
pub const WINDOWS_STOP_TASK: &str = r"\6529 AI\Stop";
/// The task's last result while it runs: SCHED_S_TASK_RUNNING, 0x41301.
/// schtasks prints it as a number in every language, where its Status
/// column is in the language of Windows.
const TASK_RUNNING: &str = "267009";
/// How long `stop` waits for the service to end.
const STOP_WAIT: Duration = Duration::from_secs(60);

/// What a program printed, and how it ended: its exit code, or none when
/// it couldn't run or a signal ended it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ran {
    pub code: Option<i32>,
    pub out: String,
    pub err: String,
}

impl Ran {
    fn ok(&self) -> bool {
        self.code == Some(0)
    }

    /// What it said, for an error message: its error output, else its
    /// output, on one line.
    fn said(&self) -> String {
        let text = if self.err.trim().is_empty() { &self.out } else { &self.err };
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    }
}

/// The system's tools, which the tests replace with stand-ins.
pub trait Tools {
    /// Runs `program` with `args` and waits for it.
    fn run(&self, program: &Path, args: &[&str]) -> Ran;
    /// Whether a file is there.
    fn exists(&self, path: &Path) -> bool;
    /// Waits.
    fn sleep(&self, d: Duration);
}

/// The real tools.
pub struct System;

impl Tools for System {
    fn run(&self, program: &Path, args: &[&str]) -> Ran {
        let mut cmd = Command::new(program);
        cmd.args(args);
        // launchctl's words are English whatever the language; schtasks
        // has no such switch, so only its numbers are read.
        cmd.env("LC_ALL", "C");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // CREATE_NO_WINDOW: the tray icon runs this program with no
            // console, and schtasks would otherwise open one.
            cmd.creation_flags(0x0800_0000);
        }
        match cmd.output() {
            Ok(o) => Ran {
                code: o.status.code(),
                out: String::from_utf8_lossy(&o.stdout).into_owned(),
                err: String::from_utf8_lossy(&o.stderr).into_owned(),
            },
            Err(e) => Ran { code: None, out: String::new(), err: format!("couldn't run {}: {e}", program.display()) },
        }
    }
    fn exists(&self, path: &Path) -> bool {
        path.exists()
    }
    fn sleep(&self, d: Duration) {
        std::thread::sleep(d);
    }
}

/// How this computer runs the service. A build makes only its own system's
/// variant; the tests make each.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(not(test), allow(dead_code))]
pub enum Platform {
    /// The LaunchAgent of the user `uid`, from `plist`.
    Mac { uid: u32, plist: PathBuf },
    /// The scheduled task, through `schtasks`, `tasklist` and `taskkill`
    /// in `system32`.
    Windows { system32: PathBuf },
    /// The system service, through `systemctl`.
    Linux,
}

impl Platform {
    /// This computer's.
    pub fn here() -> Platform {
        #[cfg(target_os = "macos")]
        {
            let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
            Platform::Mac {
                uid: rustix::process::getuid().as_raw(),
                plist: home.join("Library/LaunchAgents").join(format!("{MAC_LABEL}.plist")),
            }
        }
        #[cfg(windows)]
        {
            let root =
                std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
            Platform::Windows { system32: root.join("System32") }
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        Platform::Linux
    }
}

const LAUNCHCTL: &str = "/bin/launchctl";
const SYSTEMCTL: &str = "systemctl";

/// What the system says about the service.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Managed {
    /// It runs.
    Running,
    /// It is set up, and doesn't run.
    Stopped,
    /// Nothing runs it for you here: no LaunchAgent.
    Missing,
    /// The system's tool failed, with what it said.
    Unknown(String),
}

/// The service's state as the system sees it.
pub fn managed(p: &Platform, t: &dyn Tools) -> Managed {
    match p {
        Platform::Mac { uid, plist } => {
            let r = t.run(Path::new(LAUNCHCTL), &["print", &format!("gui/{uid}/{MAC_LABEL}")]);
            if r.ok() {
                // launchctl print lists the job's state as "state = running"
                // while its process runs.
                if r.out.lines().any(|l| l.trim() == "state = running") {
                    Managed::Running
                } else {
                    Managed::Stopped
                }
            } else if t.exists(plist) {
                Managed::Stopped
            } else {
                Managed::Missing
            }
        }
        Platform::Windows { system32 } => {
            let r = t.run(&system32.join("schtasks.exe"), &["/Query", "/TN", WINDOWS_TASK, "/FO", "CSV", "/NH", "/V"]);
            if !r.ok() {
                return Managed::Unknown(format!("schtasks /Query /TN \"{WINDOWS_TASK}\": {}", r.said()));
            }
            match task_last_result(&r.out) {
                Some(last) if last == TASK_RUNNING => Managed::Running,
                Some(_) => Managed::Stopped,
                None => Managed::Unknown(format!("schtasks /Query printed no row for {WINDOWS_TASK}")),
            }
        }
        Platform::Linux => {
            let r = t.run(Path::new(SYSTEMCTL), &["is-active", "6529-ai.service"]);
            match r.out.trim() {
                "active" | "activating" | "reloading" | "deactivating" => Managed::Running,
                "" => Managed::Unknown(format!("systemctl is-active 6529-ai.service: {}", r.said())),
                _ => Managed::Stopped,
            }
        }
    }
}

/// The task's "Last Result", the seventh column of `schtasks /Query /FO CSV
/// /NH /V`. A task with several triggers prints one row each, alike in that
/// column.
fn task_last_result(csv: &str) -> Option<String> {
    let line = csv.lines().find(|l| !l.trim().is_empty())?;
    csv_fields(line).into_iter().nth(6)
}

/// The fields of one CSV line: quoted fields with "" for a quote, as
/// schtasks writes them, or bare ones.
fn csv_fields(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut chars = line.trim_end_matches(['\r', '\n']).chars().peekable();
    while let Some(c) = chars.next() {
        match (c, quoted) {
            ('"', true) if chars.peek() == Some(&'"') => {
                cur.push('"');
                chars.next();
            }
            ('"', _) => quoted = !quoted,
            (',', false) => fields.push(std::mem::take(&mut cur)),
            (c, _) => cur.push(c),
        }
    }
    fields.push(cur);
    fields
}

/// Windows: whether the process `pid` is the service, 6529-ai.exe, by
/// `tasklist`, whose CSV holds the image name and the process ID in every
/// language of Windows. Elsewhere the system ends the service itself.
fn service_runs(p: &Platform, t: &dyn Tools, pid: u32) -> bool {
    let Platform::Windows { system32 } = p else { return false };
    let r = t.run(&system32.join("tasklist.exe"), &["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"]);
    r.out
        .lines()
        .map(csv_fields)
        .any(|f| f.first().is_some_and(|n| n.eq_ignore_ascii_case("6529-ai.exe")) && f.get(1) == Some(&pid.to_string()))
}

/// What to tell someone on Linux.
fn linux_refusal(verb: &str) -> String {
    format!(
        "on Linux 6529 AI runs as the system service 6529-ai, which only root may {verb}: run sudo systemctl {verb} 6529-ai"
    )
}

/// `stop`: stops the service and waits up to a minute for it to end.
/// `pid` is the service's process as `run/api.json` names it, if any.
///
/// # Errors
///
/// Linux; nothing set up; the system's tool refused; or the service still
/// runs after a minute.
pub fn stop(p: &Platform, t: &dyn Tools, pid: Option<u32>) -> Result<String, String> {
    // A stale api.json names a process that ended, or another program's.
    let alive = pid.filter(|n| service_runs(p, t, *n));
    match managed(p, t) {
        Managed::Missing => return Err(missing_words(p)),
        Managed::Stopped if alive.is_none() => return Ok("6529 AI is stopped already.\n".into()),
        _ => {}
    }
    match p {
        Platform::Mac { uid, .. } => {
            // bootout can return before launchd has let the job go, and
            // fails for a job that ended meanwhile; the wait below decides.
            // launchd ends the service's process group, the engines in it.
            t.run(Path::new(LAUNCHCTL), &["bootout", &format!("gui/{uid}/{MAC_LABEL}")]);
        }
        Platform::Windows { system32 } => {
            // The task runs service.ps1 stop-service as SYSTEM. It ends the
            // service's task, which marks it ended (0x41306), as the updater
            // reads a stop, and then the service and the engines, Kubo and
            // OpenVMM it started: ending the task ends only the cmd.exe that
            // started them, and you can't end them yourself when your
            // account is an administrator's, whose service's first process
            // holds the full token while its lowered copy runs.
            let r = t.run(&system32.join("schtasks.exe"), &["/Run", "/TN", WINDOWS_STOP_TASK]);
            if !r.ok() {
                return Err(format!(
                    "Windows didn't run the task {WINDOWS_STOP_TASK}, which stops the service: {}",
                    r.said()
                ));
            }
        }
        Platform::Linux => return Err(linux_refusal("stop")),
    }
    let step = Duration::from_secs(1);
    let mut waited = Duration::ZERO;
    loop {
        let ended = match p {
            // Booted out: launchd no longer knows the job. Until then it may
            // list it as not running while it lets it go.
            Platform::Mac { uid, .. } => {
                !t.run(Path::new(LAUNCHCTL), &["print", &format!("gui/{uid}/{MAC_LABEL}")]).ok()
            }
            _ => alive.is_none_or(|n| !service_runs(p, t, n)),
        };
        match managed(p, t) {
            Managed::Unknown(e) => return Err(e),
            Managed::Stopped | Managed::Missing if ended => return Ok("Stopped 6529 AI.\n".into()),
            _ if waited >= STOP_WAIT => {
                return Err(format!(
                    "6529 AI still runs {} seconds after it was asked to stop; try again, or restart the computer",
                    STOP_WAIT.as_secs()
                ))
            }
            _ => {
                t.sleep(step);
                waited += step;
            }
        }
    }
}

/// `start`: starts the service. It answers on its page once it has
/// started, which takes seconds; `service` says when.
///
/// # Errors
///
/// Linux; nothing set up; or the system's tool refused.
pub fn start(p: &Platform, t: &dyn Tools) -> Result<String, String> {
    let state = managed(p, t);
    match state {
        Managed::Missing => return Err(missing_words(p)),
        Managed::Running => return Ok("6529 AI runs already.\n".into()),
        Managed::Stopped | Managed::Unknown(_) => {}
    }
    match p {
        Platform::Mac { uid, plist } => {
            let job = format!("gui/{uid}/{MAC_LABEL}");
            // Loaded and not running: launchd starts it again. Booted out
            // by stop: it loads again from the file, and RunAtLoad starts
            // it. A job switched off with launchctl disable loads only once
            // it is enabled, as opening 6529 AI does too.
            let loaded = t.run(Path::new(LAUNCHCTL), &["print", &job]).ok();
            let r = if loaded {
                t.run(Path::new(LAUNCHCTL), &["kickstart", &job])
            } else {
                t.run(Path::new(LAUNCHCTL), &["enable", &job]);
                let plist = plist.to_string_lossy();
                t.run(Path::new(LAUNCHCTL), &["bootstrap", &format!("gui/{uid}"), &plist])
            };
            if !r.ok() {
                return Err(format!(
                    "macOS didn't start 6529 AI's service ({}). If 6529 AI is switched off in System Settings, General, Login Items, switch it on",
                    r.said()
                ));
            }
        }
        Platform::Windows { system32 } => {
            let r = t.run(&system32.join("schtasks.exe"), &["/Run", "/TN", WINDOWS_TASK]);
            if !r.ok() {
                return Err(format!("Windows didn't run the task {WINDOWS_TASK}: {}", r.said()));
            }
        }
        Platform::Linux => return Err(linux_refusal("start")),
    }
    Ok("Started 6529 AI. It answers on its page within a minute.\n".into())
}

fn missing_words(p: &Platform) -> String {
    match p {
        Platform::Mac { plist, .. } => format!(
            "6529 AI isn't set up for you on this Mac: there is no {}. Open 6529 AI from Applications to set it up",
            plist.display()
        ),
        Platform::Windows { .. } => format!("there is no scheduled task {WINDOWS_TASK}: install 6529 AI again"),
        Platform::Linux => "the system service 6529-ai isn't installed".into(),
    }
}

/// The service's state as the icons show it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// It answers on its page.
    Running,
    /// The system runs it, and it doesn't answer yet.
    Starting,
    Stopped,
    Missing,
    /// The system's tool failed.
    Unknown,
}

impl State {
    fn word(self) -> &'static str {
        match self {
            State::Running => "running",
            State::Starting => "starting",
            State::Stopped => "stopped",
            State::Missing => "missing",
            State::Unknown => "unknown",
        }
    }
}

/// What `service` found: the state, and from a running service its
/// models and any update news.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub state: State,
    /// The models this computer serves and their states, from `/v1/models`.
    pub models: Vec<(String, String)>,
    /// The Update screen's headline, when it has news.
    pub update: Option<String>,
    /// What went wrong, for Unknown.
    pub detail: Option<String>,
}

impl Found {
    /// From the system alone, for a service that doesn't answer.
    pub fn from_managed(m: Managed) -> Found {
        let (state, detail) = match m {
            Managed::Running => (State::Starting, None),
            Managed::Stopped => (State::Stopped, None),
            Managed::Missing => (State::Missing, None),
            Managed::Unknown(e) => (State::Unknown, Some(e)),
        };
        Found { state, models: Vec::new(), update: None, detail }
    }

    /// From a service that answers: its `/v1/models` and `/ai/v1/update`.
    pub fn from_answers(models: &Value, update: Option<&Value>) -> Found {
        let models = models["data"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter(|m| m["owned_by"].as_str() == Some("local"))
                    .filter_map(|m| {
                        Some((m["id"].as_str()?.to_string(), m["state"].as_str().unwrap_or("").to_string()))
                    })
                    .collect()
            })
            .unwrap_or_default();
        // News: any state of the Update screen's indicator but "Up to date",
        // which the menu leaves out.
        let update = update
            .filter(|u| u["label"].as_str().is_some_and(|l| !l.is_empty() && l != "Up to date"))
            .map(|u| format!("Update: {}", u["headline"].as_str().unwrap_or("")));
        Found { state: State::Running, models, update, detail: None }
    }

    /// The first line: the state in a sentence.
    pub fn headline(&self, p: &Platform) -> String {
        match self.state {
            State::Running => "6529 AI is running".into(),
            State::Starting => "6529 AI is starting".into(),
            State::Stopped => "6529 AI is stopped".into(),
            State::Missing => match p {
                Platform::Mac { .. } => "6529 AI isn't set up for you on this Mac".into(),
                _ => "6529 AI isn't set up for you on this computer".into(),
            },
            State::Unknown => "6529 AI's state couldn't be read".into(),
        }
    }

    /// The lines under it: what the service serves, or what went wrong.
    pub fn lines(&self) -> Vec<String> {
        match self.state {
            State::Running => {
                let ready: Vec<&str> =
                    self.models.iter().filter(|(_, s)| s == "ready").map(|(id, _)| id.as_str()).collect();
                let other: Vec<&str> =
                    self.models.iter().filter(|(_, s)| s != "ready").map(|(id, _)| id.as_str()).collect();
                let mut out = Vec::new();
                if !ready.is_empty() {
                    out.push(format!("Serving {}", names(&ready)));
                }
                if !other.is_empty() {
                    out.push(format!("Starting {}", names(&other)));
                }
                if out.is_empty() {
                    out.push("Serving no model on this computer".into());
                }
                out
            }
            State::Unknown => self.detail.iter().cloned().collect(),
            _ => Vec::new(),
        }
    }

    /// For the icons: `{"state", "headline", "lines", "update"}`.
    pub fn json(&self, p: &Platform) -> Value {
        json!({
            "state": self.state.word(),
            "headline": self.headline(p),
            "lines": self.lines(),
            "update": self.update,
        })
    }

    /// For you: the headline, the lines, and the update news.
    pub fn text(&self, p: &Platform) -> String {
        let mut out = format!("{}.\n", self.headline(p));
        for l in self.lines() {
            out.push_str(&l);
            out.push('\n');
        }
        if let Some(u) = &self.update {
            out.push_str(u);
            out.push('\n');
        }
        out
    }
}

/// Up to three names, then how many more: "a", "a and b", "a, b and c",
/// "a, b, c and 2 more".
fn names(all: &[&str]) -> String {
    match all {
        [] => String::new(),
        [one] => (*one).to_string(),
        [rest @ .., last] if all.len() <= 3 => format!("{} and {last}", rest.join(", ")),
        _ => format!("{} and {} more", all[..3].join(", "), all.len() - 3),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::VecDeque;

    /// Answers each program from a queue of results, in order, and records
    /// every command line.
    struct Stand {
        answers: RefCell<VecDeque<(&'static str, Ran)>>,
        ran: RefCell<Vec<String>>,
        files: Vec<PathBuf>,
        slept: RefCell<u64>,
    }

    impl Stand {
        fn new(answers: Vec<(&'static str, Ran)>) -> Stand {
            Stand {
                answers: RefCell::new(answers.into()),
                ran: RefCell::new(Vec::new()),
                files: Vec::new(),
                slept: RefCell::new(0),
            }
        }
        fn ran(&self) -> Vec<String> {
            self.ran.borrow().clone()
        }
    }

    impl Tools for Stand {
        fn run(&self, program: &Path, args: &[&str]) -> Ran {
            // The file name alone, read the same on every system.
            let path = program.to_string_lossy();
            let name = path.rsplit(['/', '\\']).next().unwrap_or_default();
            let line = format!("{name} {}", args.join(" "));
            self.ran.borrow_mut().push(line.clone());
            let (want, r) = self.answers.borrow_mut().pop_front().unwrap_or_else(|| panic!("no answer for {line}"));
            assert!(line.starts_with(want), "ran {line:?}, the test expected {want:?}");
            r
        }
        fn exists(&self, path: &Path) -> bool {
            self.files.iter().any(|f| f == path)
        }
        fn sleep(&self, d: Duration) {
            *self.slept.borrow_mut() += d.as_secs();
        }
    }

    fn code(c: i32, out: &str) -> Ran {
        Ran { code: Some(c), out: out.into(), err: String::new() }
    }

    fn mac() -> Platform {
        Platform::Mac { uid: 501, plist: PathBuf::from("/Users/a/Library/LaunchAgents/io.6529.ai.plist") }
    }

    fn win() -> Platform {
        Platform::Windows { system32: PathBuf::from(r"C:\Windows\System32") }
    }

    const LOADED_RUNNING: &str = "gui/501/io.6529.ai = {\n\tactive count = 1\n\tstate = running\n\tpid = 712\n}\n";
    const LOADED_IDLE: &str = "gui/501/io.6529.ai = {\n\tactive count = 0\n\tstate = not running\n}\n";

    fn task_row(last: &str) -> String {
        format!(
            "\"HOST\",\"\\6529 AI\\Service\",\"N/A\",\"Running\",\"Interactive/Background\",\"11/23/2026 8:00:00 AM\",\"{last}\",\"HOST\\a\",\"C:\\Windows\\System32\\cmd.exe /d /c \"\"mkdir x\"\"\",\"C:\\Program Files\\6529 AI\"\r\n"
        )
    }

    #[test]
    fn launchd_says_running_loaded_or_not_there() {
        let mut s = Stand::new(vec![("launchctl print gui/501/io.6529.ai", code(0, LOADED_RUNNING))]);
        assert_eq!(managed(&mac(), &s), Managed::Running);
        s = Stand::new(vec![("launchctl print", code(0, LOADED_IDLE))]);
        assert_eq!(managed(&mac(), &s), Managed::Stopped);
        // Booted out: launchd doesn't know the job, and the file is there.
        s = Stand::new(vec![("launchctl print", code(113, ""))]);
        s.files.push(PathBuf::from("/Users/a/Library/LaunchAgents/io.6529.ai.plist"));
        assert_eq!(managed(&mac(), &s), Managed::Stopped);
        s = Stand::new(vec![("launchctl print", code(113, ""))]);
        assert_eq!(managed(&mac(), &s), Managed::Missing);
    }

    #[test]
    fn the_tasks_last_result_says_whether_it_runs_in_any_language() {
        let s = Stand::new(vec![(
            "schtasks.exe /Query /TN \\6529 AI\\Service /FO CSV /NH /V",
            code(0, &task_row("267009")),
        )]);
        assert_eq!(managed(&win(), &s), Managed::Running);
        // Ended by /End: 0x41306.
        let s = Stand::new(vec![("schtasks.exe /Query", code(0, &task_row("267014")))]);
        assert_eq!(managed(&win(), &s), Managed::Stopped);
        let s = Stand::new(vec![(
            "schtasks.exe /Query",
            Ran { code: Some(1), out: String::new(), err: "ERROR: Access is denied.\r\n".into() },
        )]);
        assert_eq!(
            managed(&win(), &s),
            Managed::Unknown("schtasks /Query /TN \"\\6529 AI\\Service\": ERROR: Access is denied.".into())
        );
        let s = Stand::new(vec![("schtasks.exe /Query", code(0, "\r\n"))]);
        assert!(matches!(managed(&win(), &s), Managed::Unknown(_)));
    }

    #[test]
    fn csv_fields_keep_quotes_and_commas_inside() {
        assert_eq!(csv_fields("\"a\",\"b,c\",\"d \"\"e\"\"\",f"), vec!["a", "b,c", "d \"e\"", "f"]);
        assert_eq!(task_last_result(&task_row("0")), Some("0".into()));
    }

    #[test]
    fn systemd_says_active_or_not() {
        let s = Stand::new(vec![("systemctl is-active 6529-ai.service", code(0, "active\n"))]);
        assert_eq!(managed(&Platform::Linux, &s), Managed::Running);
        let s = Stand::new(vec![("systemctl is-active", code(3, "inactive\n"))]);
        assert_eq!(managed(&Platform::Linux, &s), Managed::Stopped);
        let s = Stand::new(vec![("systemctl is-active", code(3, "failed\n"))]);
        assert_eq!(managed(&Platform::Linux, &s), Managed::Stopped);
    }

    #[test]
    fn stop_on_a_mac_boots_the_agent_out_and_waits_for_launchd_to_let_it_go() {
        let s = Stand::new(vec![
            ("launchctl print", code(0, LOADED_RUNNING)),
            ("launchctl bootout gui/501/io.6529.ai", code(0, "")),
            ("launchctl print", code(0, LOADED_RUNNING)),
            ("launchctl print", code(0, LOADED_RUNNING)),
            // Not running, and still listed while launchd lets it go.
            ("launchctl print", code(0, LOADED_IDLE)),
            ("launchctl print", code(0, LOADED_IDLE)),
            ("launchctl print", code(113, "")),
            ("launchctl print", code(113, "")),
        ]);
        assert_eq!(stop(&mac(), &s, Some(712)).unwrap(), "Stopped 6529 AI.\n");
        assert_eq!(*s.slept.borrow(), 2);
    }

    #[test]
    fn stop_gives_up_after_a_minute() {
        let mut answers = vec![("launchctl print", code(0, LOADED_RUNNING)), ("launchctl bootout", code(0, ""))];
        answers.extend((0..=123).map(|_| ("launchctl print", code(0, LOADED_RUNNING))));
        let s = Stand::new(answers);
        let e = stop(&mac(), &s, None).unwrap_err();
        assert!(e.contains("still runs 60 seconds"), "{e}");
    }

    #[test]
    fn stop_of_a_stopped_or_missing_service_runs_nothing_more() {
        let s = Stand::new(vec![("launchctl print", code(0, LOADED_IDLE))]);
        assert_eq!(stop(&mac(), &s, None).unwrap(), "6529 AI is stopped already.\n");
        assert_eq!(s.ran().len(), 1);
        let s = Stand::new(vec![("launchctl print", code(113, ""))]);
        assert!(stop(&mac(), &s, None).unwrap_err().contains("Open 6529 AI from Applications"));
    }

    const SERVICE_ROW: &str = "\"6529-ai.exe\",\"7316\",\"Services\",\"0\",\"60,512 K\"\r\n";
    const NO_ROW: &str = "INFO: No tasks are running which match the specified criteria.\r\n";

    #[test]
    fn stop_on_windows_runs_the_stop_task_and_waits_for_the_service_to_end() {
        let s = Stand::new(vec![
            ("tasklist.exe /FI PID eq 7316 /FO CSV /NH", code(0, SERVICE_ROW)),
            ("schtasks.exe /Query", code(0, &task_row("267009"))),
            ("schtasks.exe /Run /TN \\6529 AI\\Stop", code(0, "SUCCESS: Attempted to run the scheduled task.")),
            ("tasklist.exe /FI PID eq 7316", code(0, SERVICE_ROW)),
            ("schtasks.exe /Query", code(0, &task_row("267014"))),
            ("tasklist.exe /FI PID eq 7316", code(0, NO_ROW)),
            ("schtasks.exe /Query", code(0, &task_row("267014"))),
        ]);
        assert_eq!(stop(&win(), &s, Some(7316)).unwrap(), "Stopped 6529 AI.\n");
        assert_eq!(*s.slept.borrow(), 1, "the task ended before the service did");
        // A stale api.json: its process is gone, or another program's.
        let s = Stand::new(vec![
            ("tasklist.exe /FI PID eq 7316", code(0, "\"notepad.exe\",\"7316\",\"Console\",\"1\",\"9,000 K\"\r\n")),
            ("schtasks.exe /Query", code(0, &task_row("267009"))),
            ("schtasks.exe /Run /TN \\6529 AI\\Stop", code(0, "SUCCESS")),
            ("schtasks.exe /Query", code(0, &task_row("267014"))),
        ]);
        assert_eq!(stop(&win(), &s, Some(7316)).unwrap(), "Stopped 6529 AI.\n");
        let s = Stand::new(vec![
            ("schtasks.exe /Query", code(0, &task_row("267009"))),
            ("schtasks.exe /Run /TN \\6529 AI\\Stop", code(0, "SUCCESS")),
            ("schtasks.exe /Query", code(0, &task_row("267014"))),
        ]);
        assert_eq!(stop(&win(), &s, None).unwrap(), "Stopped 6529 AI.\n");
    }

    #[test]
    fn a_service_left_without_its_task_is_stopped_too() {
        // The task ended, and the service it started still runs.
        let s = Stand::new(vec![
            ("tasklist.exe /FI PID eq 7316", code(0, SERVICE_ROW)),
            ("schtasks.exe /Query", code(0, &task_row("267014"))),
            ("schtasks.exe /Run /TN \\6529 AI\\Stop", code(0, "SUCCESS")),
            ("tasklist.exe /FI PID eq 7316", code(0, NO_ROW)),
            ("schtasks.exe /Query", code(0, &task_row("267014"))),
        ]);
        assert_eq!(stop(&win(), &s, Some(7316)).unwrap(), "Stopped 6529 AI.\n");
        // Without the right to run the stop task, it says so.
        let s = Stand::new(vec![
            ("tasklist.exe /FI PID eq 7316", code(0, SERVICE_ROW)),
            ("schtasks.exe /Query", code(0, &task_row("267009"))),
            ("schtasks.exe /Run", Ran { code: Some(1), out: String::new(), err: "ERROR: Access is denied.".into() }),
        ]);
        assert_eq!(
            stop(&win(), &s, Some(7316)).unwrap_err(),
            "Windows didn't run the task \\6529 AI\\Stop, which stops the service: ERROR: Access is denied."
        );
    }

    #[test]
    fn start_on_windows_runs_the_services_task() {
        let s = Stand::new(vec![
            ("schtasks.exe /Query", code(0, &task_row("267014"))),
            ("schtasks.exe /Run /TN \\6529 AI\\Service", code(0, "SUCCESS: Attempted to run the scheduled task.")),
        ]);
        assert!(start(&win(), &s).unwrap().starts_with("Started 6529 AI."));
        let s = Stand::new(vec![
            ("schtasks.exe /Query", code(0, &task_row("267014"))),
            ("schtasks.exe /Run", Ran { code: Some(1), out: String::new(), err: "ERROR: Access is denied.".into() }),
        ]);
        assert_eq!(
            start(&win(), &s).unwrap_err(),
            "Windows didn't run the task \\6529 AI\\Service: ERROR: Access is denied."
        );
    }

    #[test]
    fn start_on_a_mac_kickstarts_a_loaded_agent_and_bootstraps_one_booted_out() {
        let s = Stand::new(vec![
            ("launchctl print", code(0, LOADED_IDLE)),
            ("launchctl print", code(0, LOADED_IDLE)),
            ("launchctl kickstart gui/501/io.6529.ai", code(0, "")),
        ]);
        assert!(start(&mac(), &s).is_ok());
        let mut s = Stand::new(vec![
            ("launchctl print", code(113, "")),
            ("launchctl print", code(113, "")),
            ("launchctl enable gui/501/io.6529.ai", code(0, "")),
            ("launchctl bootstrap gui/501 /Users/a/Library/LaunchAgents/io.6529.ai.plist", code(0, "")),
        ]);
        s.files.push(PathBuf::from("/Users/a/Library/LaunchAgents/io.6529.ai.plist"));
        assert!(start(&mac(), &s).is_ok());
        let mut s = Stand::new(vec![
            ("launchctl print", code(113, "")),
            ("launchctl print", code(113, "")),
            ("launchctl enable", code(0, "")),
            (
                "launchctl bootstrap",
                Ran { code: Some(5), out: String::new(), err: "Bootstrap failed: 5: Input/output error".into() },
            ),
        ]);
        s.files.push(PathBuf::from("/Users/a/Library/LaunchAgents/io.6529.ai.plist"));
        let e = start(&mac(), &s).unwrap_err();
        assert!(e.contains("Bootstrap failed: 5") && e.contains("Login Items"), "{e}");
    }

    #[test]
    fn linux_refuses_and_names_systemctl() {
        let s = Stand::new(vec![("systemctl is-active", code(0, "active\n"))]);
        assert_eq!(
            stop(&Platform::Linux, &s, None).unwrap_err(),
            "on Linux 6529 AI runs as the system service 6529-ai, which only root may stop: run sudo systemctl stop 6529-ai"
        );
        let s = Stand::new(vec![("systemctl is-active", code(3, "inactive\n"))]);
        assert!(start(&Platform::Linux, &s).unwrap_err().ends_with("sudo systemctl start 6529-ai"));
    }

    #[test]
    fn the_icons_words_for_each_state() {
        let models = json!({"data": [
            {"id": "qwen3-4b", "owned_by": "local", "state": "ready"},
            {"id": "gemma-3-12b", "owned_by": "local", "state": "starting"},
            {"id": "far-away", "owned_by": "network", "state": "ready"},
            {"id": "gpt-5", "owned_by": "upstream", "state": "ready"},
        ]});
        let update = json!({"label": "Update available", "headline": "6529 AI 0.1.0-rc.6 is ready to install."});
        let f = Found::from_answers(&models, Some(&update));
        assert_eq!(
            f.json(&mac()),
            json!({
                "state": "running",
                "headline": "6529 AI is running",
                "lines": ["Serving qwen3-4b", "Starting gemma-3-12b"],
                "update": "Update: 6529 AI 0.1.0-rc.6 is ready to install.",
            })
        );
        // Up to date is no news, even with a check's result to show.
        let quiet = json!({"label": "Up to date", "tone": "ok", "headline": "You're on the newest release. Checked 12:00 UTC.", "result": {}});
        let f = Found::from_answers(&json!({"data": []}), Some(&quiet));
        assert_eq!(f.lines(), vec!["Serving no model on this computer"]);
        assert_eq!(f.update, None);
        let failed = json!({"label": "Update failed", "headline": "0.1.0-rc.6 couldn't be installed."});
        assert_eq!(
            Found::from_answers(&json!({"data": []}), Some(&failed)).update.as_deref(),
            Some("Update: 0.1.0-rc.6 couldn't be installed.")
        );
        assert_eq!(f.text(&win()), "6529 AI is running.\nServing no model on this computer\n");

        assert_eq!(Found::from_managed(Managed::Running).headline(&win()), "6529 AI is starting");
        assert_eq!(Found::from_managed(Managed::Stopped).json(&win())["state"], "stopped");
        assert_eq!(Found::from_managed(Managed::Missing).headline(&mac()), "6529 AI isn't set up for you on this Mac");
        let u = Found::from_managed(Managed::Unknown("schtasks: ERROR: Access is denied.".into()));
        assert_eq!(u.json(&win())["lines"], json!(["schtasks: ERROR: Access is denied."]));
    }

    #[test]
    fn names_stop_at_three() {
        assert_eq!(names(&["a"]), "a");
        assert_eq!(names(&["a", "b"]), "a and b");
        assert_eq!(names(&["a", "b", "c"]), "a, b and c");
        assert_eq!(names(&["a", "b", "c", "d", "e"]), "a, b, c and 2 more");
    }
}
