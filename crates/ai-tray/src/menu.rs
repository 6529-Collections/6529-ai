//! The menu's words, and which of its items work, from what `6529-ai-cli
//! service --json` printed and what the menu is doing at the moment.

use serde_json::Value;

/// The service's state, as the command line reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// It answers on its page.
    Running,
    /// The system runs it, and it doesn't answer yet.
    Starting,
    Stopped,
    /// Nothing runs it for you on this computer.
    Missing,
    /// The state couldn't be read.
    Unknown,
}

/// What `6529-ai-cli service --json` printed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shown {
    pub state: State,
    /// The state in a sentence: "6529 AI is running".
    pub headline: String,
    /// The lines under it: the models it serves, or what went wrong.
    pub lines: Vec<String>,
    /// The Update screen's news, when there is any.
    pub update: Option<String>,
}

impl Shown {
    /// Reads the command line's answer.
    ///
    /// # Errors
    ///
    /// Not the JSON `service --json` prints.
    pub fn parse(text: &str) -> Result<Shown, String> {
        let v: Value = serde_json::from_str(text.trim()).map_err(|e| format!("its answer isn't JSON: {e}"))?;
        let state = match v["state"].as_str() {
            Some("running") => State::Running,
            Some("starting") => State::Starting,
            Some("stopped") => State::Stopped,
            Some("missing") => State::Missing,
            Some("unknown") => State::Unknown,
            other => return Err(format!("its answer names no state it knows: {other:?}")),
        };
        let headline = v["headline"].as_str().ok_or("its answer has no headline")?.to_string();
        let lines = v["lines"]
            .as_array()
            .map(|a| a.iter().filter_map(|l| l.as_str().map(String::from)).collect())
            .unwrap_or_default();
        let update = v["update"].as_str().map(String::from);
        Ok(Shown { state, headline, lines, update })
    }

    /// Before the command line first answers.
    pub fn reading() -> Shown {
        Shown { state: State::Unknown, headline: "Reading 6529 AI's state".into(), lines: Vec::new(), update: None }
    }

    /// When the command line couldn't say: `why` is what went wrong.
    pub fn failed(why: &str) -> Shown {
        Shown {
            state: State::Unknown,
            headline: "6529 AI's state couldn't be read".into(),
            lines: vec![short(why)],
            update: None,
        }
    }
}

/// What a menu item asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Open page, and the update news: `6529-ai-cli open`.
    Open,
    /// `6529-ai-cli stop`.
    Stop,
    /// `6529-ai-cli start`.
    Start,
    /// Quit menu: ends the icon's program alone.
    Quit,
}

impl Action {
    /// The menu item's ID.
    pub fn id(self) -> &'static str {
        match self {
            Action::Open => "open",
            Action::Stop => "stop",
            Action::Start => "start",
            Action::Quit => "quit",
        }
    }

    /// The action of the item with this ID. The update news opens the page.
    pub fn of_id(id: &str) -> Option<Action> {
        match id {
            "open" | "update" => Some(Action::Open),
            "stop" => Some(Action::Stop),
            "start" => Some(Action::Start),
            "quit" => Some(Action::Quit),
            _ => None,
        }
    }

    /// The command line's arguments, for all but Quit.
    pub fn args(self) -> Option<&'static [&'static str]> {
        match self {
            Action::Open => Some(&["open"]),
            Action::Stop => Some(&["stop"]),
            Action::Start => Some(&["start"]),
            Action::Quit => None,
        }
    }

    /// The words for its failure, with what the command line said.
    pub fn failed(self, why: &str) -> String {
        let what = match self {
            Action::Open => "open the page",
            Action::Stop => "stop 6529 AI",
            Action::Start => "start 6529 AI",
            Action::Quit => "quit",
        };
        short(&format!("Couldn't {what}: {}", why.trim().trim_start_matches("6529-ai-cli: ")))
    }
}

/// A menu line of 120 characters at most, on one line: macOS and Windows
/// draw a menu as wide as its widest item.
fn short(text: &str) -> String {
    let one = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() <= 120 {
        one
    } else {
        format!("{}...", one.chars().take(117).collect::<String>())
    }
}

pub const OPEN: &str = "Open page";
pub const STOP: &str = "Stop 6529 AI";
pub const START: &str = "Start 6529 AI";
pub const STOPPING: &str = "Stopping 6529 AI";
pub const STARTING: &str = "Starting 6529 AI";
/// Quit menu while the service runs: it keeps running.
pub const QUIT_RUNNING: &str = "Quit menu (6529 AI keeps running)";
/// Quit menu while it doesn't.
pub const QUIT: &str = "Quit menu";

/// Stop or Start, while its command runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Doing {
    Stopping,
    Starting,
}

/// The menu, from the top: the state, the lines under it, the update news,
/// an action's failure, then Open page, Stop or Start, and Quit menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Menu {
    pub headline: String,
    pub lines: Vec<String>,
    /// The update news, which opens the page.
    pub update: Option<String>,
    /// What the last action said when it failed.
    pub error: Option<String>,
    /// Whether Open page works: only while the service answers.
    pub open: bool,
    /// Stop or Start, or what runs.
    pub toggle: &'static str,
    /// What it does, or none while it can't be chosen.
    pub toggle_action: Option<Action>,
    pub quit: &'static str,
    /// The icon of a service that doesn't run.
    pub stopped_look: bool,
    /// The words beside the icon when the pointer rests on it.
    pub tooltip: String,
}

/// The menu for `shown`, while `doing` runs, with the last failure.
pub fn menu(shown: &Shown, doing: Option<Doing>, error: Option<&str>) -> Menu {
    let alive = matches!(shown.state, State::Running | State::Starting);
    let (toggle, toggle_action) = match (doing, shown.state) {
        (Some(Doing::Stopping), _) => (STOPPING, None),
        (Some(Doing::Starting), _) => (STARTING, None),
        (None, State::Running | State::Starting) => (STOP, Some(Action::Stop)),
        (None, State::Missing) => (START, None),
        (None, State::Stopped | State::Unknown) => (START, Some(Action::Start)),
    };
    Menu {
        headline: shown.headline.clone(),
        lines: shown.lines.clone(),
        update: shown.update.clone(),
        error: error.map(String::from),
        open: shown.state == State::Running && doing.is_none(),
        toggle,
        toggle_action,
        quit: if alive { QUIT_RUNNING } else { QUIT },
        stopped_look: !alive,
        tooltip: shown.headline.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(state: &str) -> Shown {
        Shown::parse(&format!(
            r#"{{"state":"{state}","headline":"6529 AI is {state}","lines":["Serving qwen3-4b"],"update":null}}"#
        ))
        .unwrap()
    }

    #[test]
    fn the_command_lines_answer_reads_into_the_state() {
        let s = Shown::parse(
            r#"{"state":"running","headline":"6529 AI is running","lines":["Serving qwen3-4b","Starting gemma-3-12b"],"update":"Update: 6529 AI 0.1.0-rc.6 is ready to install."}"#,
        )
        .unwrap();
        assert_eq!(s.state, State::Running);
        assert_eq!(s.lines, vec!["Serving qwen3-4b", "Starting gemma-3-12b"]);
        assert_eq!(s.update.as_deref(), Some("Update: 6529 AI 0.1.0-rc.6 is ready to install."));
        assert!(Shown::parse("6529-ai-cli: unknown command").unwrap_err().contains("isn't JSON"));
        assert!(Shown::parse(r#"{"state":"dancing","headline":"x"}"#).unwrap_err().contains("dancing"));
        assert!(Shown::parse(r#"{"state":"running"}"#).is_err());
    }

    #[test]
    fn a_running_service_offers_open_and_stop_and_says_quit_leaves_it_running() {
        let m = menu(&shown("running"), None, None);
        assert_eq!(m.headline, "6529 AI is running");
        assert!(m.open);
        assert_eq!((m.toggle, m.toggle_action), ("Stop 6529 AI", Some(Action::Stop)));
        assert_eq!(m.quit, "Quit menu (6529 AI keeps running)");
        assert!(!m.stopped_look);
        assert_eq!(m.tooltip, "6529 AI is running");
    }

    #[test]
    fn a_starting_service_can_be_stopped_and_its_page_waits() {
        let m = menu(&shown("starting"), None, None);
        assert!(!m.open);
        assert_eq!(m.toggle_action, Some(Action::Stop));
        assert!(!m.stopped_look);
    }

    #[test]
    fn a_stopped_service_offers_start_and_the_stopped_icon() {
        let m = menu(&shown("stopped"), None, None);
        assert!(!m.open);
        assert_eq!((m.toggle, m.toggle_action), ("Start 6529 AI", Some(Action::Start)));
        assert_eq!(m.quit, "Quit menu");
        assert!(m.stopped_look);
    }

    #[test]
    fn nothing_to_start_when_nothing_is_set_up() {
        let m = menu(&shown("missing"), None, None);
        assert_eq!((m.toggle, m.toggle_action), ("Start 6529 AI", None));
        assert!(!m.open && m.stopped_look);
    }

    #[test]
    fn an_unread_state_still_offers_start() {
        let m = menu(&Shown::failed("6529-ai-cli wasn't found"), None, None);
        assert_eq!(m.headline, "6529 AI's state couldn't be read");
        assert_eq!(m.lines, vec!["6529-ai-cli wasn't found"]);
        assert_eq!(m.toggle_action, Some(Action::Start));
        assert_eq!(menu(&Shown::reading(), None, None).headline, "Reading 6529 AI's state");
    }

    #[test]
    fn while_stop_or_start_runs_its_item_says_so_and_waits() {
        let m = menu(&shown("running"), Some(Doing::Stopping), None);
        assert_eq!((m.toggle, m.toggle_action), ("Stopping 6529 AI", None));
        assert!(!m.open);
        let m = menu(&shown("stopped"), Some(Doing::Starting), None);
        assert_eq!((m.toggle, m.toggle_action), ("Starting 6529 AI", None));
    }

    #[test]
    fn a_failure_shows_what_the_command_line_said() {
        let e = Action::Stop
            .failed("6529-ai-cli: Windows didn't end the task \\6529 AI\\Service: ERROR: Access is denied.\r\n");
        assert_eq!(
            e,
            "Couldn't stop 6529 AI: Windows didn't end the task \\6529 AI\\Service: ERROR: Access is denied."
        );
        let m = menu(&shown("running"), None, Some(&e));
        assert_eq!(m.error.as_deref(), Some(e.as_str()));
        let long = Action::Open.failed(&"x".repeat(300));
        assert_eq!(long.chars().count(), 120);
        assert!(long.ends_with("..."));
    }

    #[test]
    fn each_item_runs_its_command() {
        for a in [Action::Open, Action::Stop, Action::Start, Action::Quit] {
            assert_eq!(Action::of_id(a.id()), Some(a));
        }
        assert_eq!(Action::of_id("update"), Some(Action::Open));
        assert_eq!(Action::of_id("headline"), None);
        assert_eq!(Action::Open.args(), Some(&["open"][..]));
        assert_eq!(Action::Stop.args(), Some(&["stop"][..]));
        assert_eq!(Action::Start.args(), Some(&["start"][..]));
        assert_eq!(Action::Quit.args(), None);
    }
}
