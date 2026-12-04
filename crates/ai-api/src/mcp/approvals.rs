//! The person's yes or no for an MCP client's call that writes, deletes or
//! runs code. The call waits here while the page shows it; the person
//! allows it, allows the tool for that key from then on, or refuses it.
//!
//! An answer belongs to one call: the key, the tool, the folder the call
//! works in and its arguments, hashed. A call that leaves the folder out
//! gets the one shared folder, so the folder the person saw is part of
//! the answer: once another folder is the shared one, the same arguments
//! ask again. A call that gave up waiting can come again with the same
//! arguments, and runs once the person allowed it. A refusal stays for 10
//! minutes from the answer, and the same call is refused at once
//! meanwhile, so an app that sends it again and again asks the person
//! once. Letting the key use that tool from then on clears the key's
//! refusals of it. Nothing here outlasts a restart, and an entry goes 10
//! minutes after it was asked or answered.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::sync::watch;

use crate::tools::PickedFolder;

/// How long an entry stays: waiting for an answer, or answered and
/// waiting for its call to come again.
pub const KEEP: Duration = Duration::from_secs(10 * 60);
/// The most calls one key may have waiting at once.
pub const MAX_WAITING: usize = 10;

/// A call waiting for the person, as the page shows it.
#[derive(Clone, Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ApprovalView {
    pub id: String,
    pub key_id: i64,
    pub key_name: String,
    pub tool: String,
    /// The call's arguments, as the client sent them.
    #[cfg_attr(test, ts(type = "Record<string, unknown>"))]
    pub arguments: Value,
    /// The folder a folder tool works in.
    pub folder: Option<PickedFolder>,
    /// The hosts a run's session may reach.
    pub run_hosts: Vec<String>,
    /// Unix milliseconds.
    pub asked_at: u64,
}

/// The person's answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "lowercase")]
pub enum Answer {
    /// This call, once.
    Allow,
    /// This call, and every call of this tool from this key from now on.
    Always,
    Refuse,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Waiting,
    Allowed,
    Refused,
}

struct Entry {
    view: ApprovalView,
    digest: [u8; 32],
    state: State,
    at: Instant,
}

/// What became of a call that asks first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Asked {
    /// The person allowed it: run it now.
    Allowed,
    /// The person refused this call.
    Refused,
    /// It waits for the person, under this ID.
    Waiting(String),
    /// The key has too many calls waiting already.
    Full,
}

/// The calls waiting for the person, and the answers not yet used.
pub struct Approvals {
    entries: Mutex<Vec<Entry>>,
    changed: watch::Sender<u64>,
}

impl Default for Approvals {
    fn default() -> Self {
        Approvals { entries: Mutex::new(Vec::new()), changed: watch::channel(0).0 }
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The hash that names one call: the key, the tool, the ID of the folder
/// it works in, if any, and its arguments.
pub fn digest(key_id: i64, tool: &str, folder: Option<&str>, arguments: &Value) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(key_id.to_be_bytes());
    h.update(tool.as_bytes());
    h.update([0]);
    h.update(folder.unwrap_or("").as_bytes());
    h.update([0]);
    let mut text = String::new();
    canonical(arguments, &mut text);
    h.update(text.as_bytes());
    h.finalize().into()
}

/// JSON text with every object's keys in order, so equal arguments give
/// equal text whatever order they came in.
fn canonical(v: &Value, out: &mut String) {
    match v {
        Value::Object(o) => {
            let mut keys: Vec<&String> = o.keys().collect();
            keys.sort();
            out.push('{');
            for (i, k) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&Value::String(k.clone()).to_string());
                out.push(':');
                canonical(&o[k], out);
            }
            out.push('}');
        }
        Value::Array(a) => {
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                canonical(x, out);
            }
            out.push(']');
        }
        other => out.push_str(&other.to_string()),
    }
}

impl Approvals {
    /// Counts each change, for the page's long poll.
    pub fn version(&self) -> u64 {
        *self.changed.borrow()
    }

    fn bump(&self) {
        self.changed.send_modify(|v| *v += 1);
    }

    fn sweep(entries: &mut Vec<Entry>) -> bool {
        let before = entries.len();
        entries.retain(|e| e.at.elapsed() < KEEP);
        entries.len() != before
    }

    /// The calls waiting for an answer, oldest first.
    pub fn waiting(&self) -> Vec<ApprovalView> {
        let mut entries = lock(&self.entries);
        if Self::sweep(&mut entries) {
            self.bump();
        }
        entries.iter().filter(|e| e.state == State::Waiting).map(|e| e.view.clone()).collect()
    }

    /// Asks for a call: uses up the person's yes to the same call, finds
    /// the same call waiting, or adds it.
    pub fn ask(&self, view: ApprovalView) -> Asked {
        let d = digest(view.key_id, &view.tool, view.folder.as_ref().map(|f| f.id.as_str()), &view.arguments);
        let mut entries = lock(&self.entries);
        let swept = Self::sweep(&mut entries);
        if let Some(at) = entries.iter().position(|e| e.digest == d) {
            match entries[at].state {
                State::Allowed => {
                    entries.remove(at);
                    drop(entries);
                    self.bump();
                    return Asked::Allowed;
                }
                State::Refused => return Asked::Refused,
                State::Waiting => return Asked::Waiting(entries[at].view.id.clone()),
            }
        }
        let waiting = entries.iter().filter(|e| e.view.key_id == view.key_id && e.state == State::Waiting).count();
        if waiting >= MAX_WAITING {
            if swept {
                drop(entries);
                self.bump();
            }
            return Asked::Full;
        }
        let id = view.id.clone();
        entries.push(Entry { view, digest: d, state: State::Waiting, at: Instant::now() });
        drop(entries);
        self.bump();
        Asked::Waiting(id)
    }

    /// Waits up to `max` for the person's answer to `id`, calling `tick`
    /// every 10 seconds meanwhile. An allowed call is used up here.
    pub async fn wait<F, Fut>(&self, id: &str, max: Duration, mut tick: F) -> Asked
    where
        F: FnMut() -> Fut,
        Fut: std::future::Future<Output = ()>,
    {
        let mut rx = self.changed.subscribe();
        let until = tokio::time::Instant::now() + max;
        loop {
            {
                let mut entries = lock(&self.entries);
                match entries.iter().position(|e| e.view.id == id) {
                    Some(at) if entries[at].state == State::Allowed => {
                        entries.remove(at);
                        drop(entries);
                        self.bump();
                        return Asked::Allowed;
                    }
                    Some(at) if entries[at].state == State::Refused => return Asked::Refused,
                    Some(_) => {}
                    None => return Asked::Waiting(id.to_string()),
                }
            }
            let now = tokio::time::Instant::now();
            if now >= until {
                return Asked::Waiting(id.to_string());
            }
            let step = (until - now).min(Duration::from_secs(10));
            match tokio::time::timeout(step, rx.changed()).await {
                Ok(Ok(())) => {}
                Ok(Err(_)) => return Asked::Waiting(id.to_string()),
                Err(_) => tick().await,
            }
        }
    }

    /// The person's answer to a waiting call; the call's view, or None when
    /// no call waits under `id`.
    pub fn answer(&self, id: &str, answer: Answer) -> Option<ApprovalView> {
        let mut entries = lock(&self.entries);
        Self::sweep(&mut entries);
        let e = entries.iter_mut().find(|e| e.view.id == id && e.state == State::Waiting)?;
        e.state = if answer == Answer::Refuse { State::Refused } else { State::Allowed };
        e.at = Instant::now();
        let view = e.view.clone();
        drop(entries);
        self.bump();
        Some(view)
    }

    /// Drops the refusals of key `key_id`'s calls of these tools: the
    /// person now lets the key use them without asking.
    pub fn forget_refusals(&self, key_id: i64, tools: &[String]) {
        let mut entries = lock(&self.entries);
        let before = entries.len();
        entries.retain(|e| !(e.state == State::Refused && e.view.key_id == key_id && tools.contains(&e.view.tool)));
        let changed = entries.len() != before;
        drop(entries);
        if changed {
            self.bump();
        }
    }

    /// Waits until the count passes `after`, or `max` goes by.
    pub async fn changed_after(&self, after: u64, max: Duration) {
        let mut rx = self.changed.subscribe();
        let _ = tokio::time::timeout(max, rx.wait_for(|v| *v > after)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn view(id: &str, key: i64, args: Value) -> ApprovalView {
        ApprovalView {
            id: id.into(),
            key_id: key,
            key_name: "k".into(),
            tool: "write_file".into(),
            arguments: args,
            folder: None,
            run_hosts: vec![],
            asked_at: 0,
        }
    }

    #[tokio::test]
    async fn a_yes_is_used_once_by_the_same_call() {
        let a = Approvals::default();
        let v0 = a.version();
        assert_eq!(a.ask(view("a1", 1, json!({"path": "x"}))), Asked::Waiting("a1".into()));
        assert!(a.version() > v0);
        // The same call again finds the one waiting; another call is new.
        assert_eq!(a.ask(view("a2", 1, json!({"path": "x"}))), Asked::Waiting("a1".into()));
        assert_eq!(a.ask(view("a3", 1, json!({"path": "y"}))), Asked::Waiting("a3".into()));
        assert_eq!(a.ask(view("a4", 2, json!({"path": "x"}))), Asked::Waiting("a4".into()));
        assert_eq!(a.waiting().len(), 3);
        assert_eq!(a.answer("a1", Answer::Allow).unwrap().id, "a1");
        assert!(a.answer("a1", Answer::Allow).is_none(), "an answered call isn't waiting");
        assert_eq!(a.ask(view("a5", 1, json!({"path": "x"}))), Asked::Allowed);
        assert_eq!(a.ask(view("a6", 1, json!({"path": "x"}))), Asked::Waiting("a6".into()), "the yes was used");
        a.answer("a3", Answer::Refuse);
        assert_eq!(a.ask(view("a7", 1, json!({"path": "y"}))), Asked::Refused);
        assert!(a.answer("nope", Answer::Allow).is_none());
    }

    #[tokio::test]
    async fn a_waiting_call_hears_the_answer_or_gives_up() {
        let a = std::sync::Arc::new(Approvals::default());
        assert!(matches!(a.ask(view("w1", 1, json!({}))), Asked::Waiting(_)));
        let b = a.clone();
        let waiter = tokio::spawn(async move { b.wait("w1", Duration::from_secs(20), || async {}).await });
        tokio::time::sleep(Duration::from_millis(50)).await;
        a.answer("w1", Answer::Always);
        assert_eq!(waiter.await.unwrap(), Asked::Allowed);
        assert!(a.waiting().is_empty());

        assert!(matches!(a.ask(view("w2", 1, json!({"n": 1}))), Asked::Waiting(_)));
        let got = a.wait("w2", Duration::from_millis(100), || async {}).await;
        assert_eq!(got, Asked::Waiting("w2".into()));
        assert_eq!(a.waiting().len(), 1, "it still waits for the person");
    }

    #[test]
    fn a_refusal_holds_until_the_tool_is_allowed_from_then_on() {
        let a = Approvals::default();
        assert!(matches!(a.ask(view("r1", 1, json!({"path": "x"}))), Asked::Waiting(_)));
        assert!(matches!(a.ask(view("r2", 2, json!({"path": "x"}))), Asked::Waiting(_)));
        a.answer("r1", Answer::Refuse);
        a.answer("r2", Answer::Refuse);
        assert_eq!(a.ask(view("r3", 1, json!({"path": "x"}))), Asked::Refused, "a retry asks nobody");
        a.forget_refusals(1, &["run_code".into()]);
        assert_eq!(a.ask(view("r4", 1, json!({"path": "x"}))), Asked::Refused, "another tool's grant leaves it");
        let v = a.version();
        a.forget_refusals(1, &["write_file".into()]);
        assert!(a.version() > v);
        assert_eq!(a.ask(view("r5", 1, json!({"path": "x"}))), Asked::Waiting("r5".into()));
        assert_eq!(a.ask(view("r6", 2, json!({"path": "x"}))), Asked::Refused, "another key's refusal stays");
    }

    #[test]
    fn a_key_can_have_only_so_many_calls_waiting() {
        let a = Approvals::default();
        for n in 0..MAX_WAITING {
            assert!(matches!(a.ask(view(&format!("f{n}"), 1, json!({"n": n}))), Asked::Waiting(_)));
        }
        assert_eq!(a.ask(view("over", 1, json!({"n": "over"}))), Asked::Full);
        assert!(matches!(a.ask(view("other", 2, json!({}))), Asked::Waiting(_)));
    }

    #[test]
    fn equal_arguments_give_equal_digests() {
        let x: Value = serde_json::from_str(r#"{"b":1,"a":2}"#).unwrap();
        let y: Value = serde_json::from_str(r#"{"a":2,"b":1}"#).unwrap();
        assert_eq!(digest(1, "t", None, &x), digest(1, "t", None, &y));
        assert_ne!(digest(1, "t", None, &x), digest(2, "t", None, &x));
        assert_ne!(digest(1, "t", None, &x), digest(1, "u", None, &x));
        assert_ne!(digest(1, "t", Some("f1"), &x), digest(1, "t", Some("f2"), &x));
    }

    #[test]
    fn a_yes_holds_for_the_folder_the_person_saw() {
        let a = Approvals::default();
        let in_folder = |id: &str, folder: &str| ApprovalView {
            folder: Some(PickedFolder {
                id: folder.into(),
                path: format!("/srv/{folder}"),
                added_at: 0,
                identity: None,
            }),
            ..view(id, 1, json!({"path": "notes.txt"}))
        };
        assert!(matches!(a.ask(in_folder("y1", "aaaa")), Asked::Waiting(_)));
        a.answer("y1", Answer::Allow);
        assert_eq!(a.ask(in_folder("y2", "bbbb")), Asked::Waiting("y2".into()), "another folder asks again");
        assert_eq!(a.ask(in_folder("y3", "aaaa")), Asked::Allowed);
    }
}
