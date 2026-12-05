//! The icon and its menu on screen, with Tauri's tray-icon and tao: on
//! Windows an icon in the taskbar's notification area, on a Mac an item
//! in the menu bar. The event loop runs on the program's first thread, as
//! both systems need. A second thread asks the command line for the state,
//! and each Stop, Start or Open page runs on a thread of its own, so the
//! menu never waits for a command.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use tao::event::{Event, StartCause};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tray_icon::menu::{Menu as Items, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

use crate::icon;
use crate::menu::{menu, Action, Doing, Menu, Shown, State};

/// How often the icon asks for the state.
const EVERY: Duration = Duration::from_secs(10);
/// How often while the service starts.
const STARTING_EVERY: Duration = Duration::from_secs(2);

/// What the icon runs, and where it says what went wrong.
pub struct Config {
    /// 6529-ai-cli, beside the icon's program.
    pub cli: PathBuf,
    /// macOS: the app. Opening it from the Finder while the menu runs
    /// reaches the menu's program, which opens the app again in a new
    /// copy, so the app sets the service up and opens the page as always.
    pub app: Option<PathBuf>,
    /// A file to append to, or standard error when none.
    pub log: Option<PathBuf>,
}

enum UserEvent {
    /// The state, and when the poller asked for it.
    Shown(Shown, Instant),
    Done(Action, Result<(), String>),
    Menu(MenuEvent),
}

/// Appends a line to the log.
pub fn log(cfg: &Config, line: &str) {
    let stamped = format!("{} 6529 AI icon: {line}", unix_now());
    match &cfg.log {
        Some(p) => {
            if let Some(dir) = p.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
                let _ = writeln!(f, "{stamped}");
            }
        }
        None => eprintln!("{stamped}"),
    }
}

fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Runs the command line with `args` and waits: its output, or what its
/// error output said.
pub fn run_cli(cli: &Path, args: &[&str]) -> Result<String, String> {
    let mut cmd = Command::new(cli);
    cmd.args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW: the command line is a console program, and the
        // icon has no console to lend it.
        cmd.creation_flags(0x0800_0000);
    }
    let out = cmd.output().map_err(|e| format!("couldn't run {}: {e}", cli.display()))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        let err = err.trim();
        Err(if err.is_empty() { format!("{} ended with {}", cli.display(), out.status) } else { err.to_string() })
    }
}

/// The state, as `6529-ai-cli service --json` says it.
fn ask(cli: &Path) -> Shown {
    match run_cli(cli, &["service", "--json"]) {
        Ok(text) => Shown::parse(&text).unwrap_or_else(|e| Shown::failed(&format!("6529-ai-cli service: {e}"))),
        Err(e) => Shown::failed(&e),
    }
}

/// Asks for the state until the event loop ends, and again at once when
/// poked.
fn poll(cli: PathBuf, proxy: EventLoopProxy<UserEvent>, poked: mpsc::Receiver<()>) {
    loop {
        let asked = Instant::now();
        let shown = ask(&cli);
        let wait = if shown.state == State::Starting { STARTING_EVERY } else { EVERY };
        if proxy.send_event(UserEvent::Shown(shown, asked)).is_err() {
            return;
        }
        match poked.recv_timeout(wait) {
            Ok(()) | Err(RecvTimeoutError::Timeout) => while poked.try_recv().is_ok() {},
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// The icon's picture for `stopped`, sized for this screen.
fn picture(stopped: bool, scale: f64) -> Option<Icon> {
    let (ico, want) = if cfg!(target_os = "macos") {
        (if stopped { icon::MENUBAR_STOPPED } else { icon::MENUBAR }, 44)
    } else {
        // Windows draws notification area icons 16 pixels square at 100%
        // scaling, and larger by the screen's scale.
        let want = (16.0 * scale).round().clamp(16.0, 64.0) as u32;
        (if stopped { icon::TRAY_STOPPED } else { icon::TRAY }, want)
    };
    let img = icon::pick(ico, want).ok()?;
    Icon::from_rgba(img.rgba, img.size, img.size).ok()
}

/// The menu's items for `m`. IDs stay the same from one menu to the next,
/// so a click on an item of the menu before is still understood.
fn items(m: &Menu) -> Result<Items, String> {
    let menu = Items::new();
    let add = |item: &dyn tray_icon::menu::IsMenuItem| menu.append(item).map_err(|e| e.to_string());
    add(&MenuItem::with_id("headline", &m.headline, false, None))?;
    for (n, l) in m.lines.iter().enumerate() {
        add(&MenuItem::with_id(format!("line-{n}"), l, false, None))?;
    }
    if let Some(u) = &m.update {
        add(&MenuItem::with_id("update", u, true, None))?;
    }
    if let Some(e) = &m.error {
        add(&MenuItem::with_id("error", e, false, None))?;
    }
    add(&PredefinedMenuItem::separator())?;
    add(&MenuItem::with_id(Action::Open.id(), crate::menu::OPEN, m.open, None))?;
    let toggle_id = m.toggle_action.map(Action::id).unwrap_or("busy");
    add(&MenuItem::with_id(toggle_id, m.toggle, m.toggle_action.is_some(), None))?;
    add(&PredefinedMenuItem::separator())?;
    add(&MenuItem::with_id(Action::Quit.id(), m.quit, true, None))?;
    Ok(menu)
}

struct App {
    cfg: Config,
    tray: Option<TrayIcon>,
    shown: Shown,
    doing: Option<Doing>,
    /// When Stop or Start ended: its words stay until a state asked for
    /// after that, since one asked before still says what was.
    done_at: Option<Instant>,
    error: Option<String>,
    /// The menu on screen, so an unchanged one isn't made again.
    current: Option<Menu>,
    scale: f64,
    proxy: EventLoopProxy<UserEvent>,
    poke: mpsc::Sender<()>,
}

impl App {
    fn model(&self) -> Menu {
        menu(&self.shown, self.doing, self.error.as_deref())
    }

    fn make_tray(&mut self) {
        let m = self.model();
        let built = items(&m).and_then(|menu| {
            let mut b = TrayIconBuilder::new().with_menu(Box::new(menu)).with_tooltip(&m.tooltip);
            if let Some(img) = picture(m.stopped_look, self.scale) {
                // macOS draws a template image in the menu bar's own color.
                #[cfg(target_os = "macos")]
                {
                    b = b.with_icon_templated(img);
                }
                #[cfg(not(target_os = "macos"))]
                {
                    b = b.with_icon(img);
                }
            }
            b.build().map_err(|e| e.to_string())
        });
        match built {
            Ok(t) => {
                self.tray = Some(t);
                log(&self.cfg, &format!("shown, menu: {}", words(&m)));
                self.current = Some(m);
            }
            Err(e) => log(&self.cfg, &format!("the icon couldn't be made: {e}")),
        }
    }

    /// Shows the menu and the icon for the state now, when they changed.
    fn refresh(&mut self) {
        let m = self.model();
        if self.current.as_ref() == Some(&m) {
            return;
        }
        let Some(tray) = &self.tray else { return };
        let look_changed = self.current.as_ref().map(|c| c.stopped_look) != Some(m.stopped_look);
        match items(&m) {
            Ok(menu) => tray.set_menu(Some(Box::new(menu))),
            Err(e) => log(&self.cfg, &format!("the menu couldn't be made: {e}")),
        }
        if look_changed {
            #[cfg(target_os = "macos")]
            let set = tray.set_icon_templated(picture(m.stopped_look, self.scale));
            #[cfg(not(target_os = "macos"))]
            let set = tray.set_icon(picture(m.stopped_look, self.scale));
            if let Err(e) = set {
                log(&self.cfg, &format!("the icon couldn't change: {e}"));
            }
        }
        let _ = tray.set_tooltip(Some(&m.tooltip));
        log(&self.cfg, &format!("menu: {}", words(&m)));
        self.current = Some(m);
    }

    /// Runs an item's command on a thread of its own.
    fn act(&mut self, action: Action) {
        let Some(args) = action.args() else { return };
        match action {
            Action::Stop => self.doing = Some(Doing::Stopping),
            Action::Start => self.doing = Some(Doing::Starting),
            Action::Open | Action::Quit => {}
        }
        if self.doing.is_some() {
            self.done_at = None;
        }
        self.error = None;
        self.refresh();
        log(&self.cfg, &format!("{}: 6529-ai-cli {}", action.id(), args.join(" ")));
        let cli = self.cfg.cli.clone();
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            let r = run_cli(&cli, args).map(|_| ());
            let _ = proxy.send_event(UserEvent::Done(action, r));
        });
    }

    fn done(&mut self, action: Action, r: Result<(), String>) {
        match r {
            Ok(()) => {
                log(&self.cfg, &format!("{}: done", action.id()));
                if matches!(action, Action::Stop | Action::Start) {
                    self.done_at = Some(Instant::now());
                }
            }
            Err(e) => {
                log(&self.cfg, &format!("{}: {e}", action.id()));
                self.error = Some(action.failed(&e));
                self.doing = None;
            }
        }
        let _ = self.poke.send(());
        self.refresh();
    }

    fn shown(&mut self, s: Shown, asked: Instant) {
        if let Some(t) = self.done_at {
            if asked < t {
                return;
            }
            self.done_at = None;
            self.doing = None;
        }
        self.shown = s;
        self.refresh();
    }

    /// macOS: you opened the app while the menu runs. A new copy of the app
    /// sets up and opens the page; this copy goes on showing the menu.
    fn reopen(&self) {
        let Some(app) = &self.cfg.app else { return };
        log(&self.cfg, &format!("the app was opened again: open -n {}", app.display()));
        if let Err(e) = Command::new("/usr/bin/open").arg("-n").arg(app).spawn() {
            log(&self.cfg, &format!("couldn't open {}: {e}", app.display()));
        }
    }
}

/// The menu as one log line.
fn words(m: &Menu) -> String {
    let mut w = vec![m.headline.clone()];
    w.extend(m.lines.iter().cloned());
    w.extend(m.update.iter().cloned());
    w.extend(m.error.iter().cloned());
    w.push(format!("{}{}", crate::menu::OPEN, if m.open { "" } else { " (off)" }));
    w.push(format!("{}{}", m.toggle, if m.toggle_action.is_some() { "" } else { " (off)" }));
    w.push(m.quit.to_string());
    w.join(" | ")
}

/// Shows the icon until Quit menu. It never returns.
pub fn run(cfg: Config) -> ! {
    #[allow(unused_mut)]
    let mut event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    #[cfg(target_os = "macos")]
    {
        // A menu bar item alone: no Dock icon and no app menu, as
        // LSUIElement in the app's Info.plist says too.
        use tao::platform::macos::{ActivationPolicy, EventLoopExtMacOS};
        event_loop.set_activation_policy(ActivationPolicy::Accessory);
    }
    let proxy = event_loop.create_proxy();
    let p = proxy.clone();
    // muda 0.22 takes the handler as an Arc.
    MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |e| {
        let _ = p.send_event(UserEvent::Menu(e));
    })));
    let (poke, poked) = mpsc::channel();
    let cli = cfg.cli.clone();
    let p = proxy.clone();
    std::thread::spawn(move || poll(cli, p, poked));
    log(&cfg, &format!("started; the command line is {}", cfg.cli.display()));
    let mut app = App {
        cfg,
        tray: None,
        shown: Shown::reading(),
        doing: None,
        done_at: None,
        error: None,
        current: None,
        scale: 1.0,
        proxy,
        poke,
    };
    event_loop.run(move |event, target, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            // The icon is made once the loop runs: macOS needs its
            // application started first.
            Event::NewEvents(StartCause::Init) => {
                app.scale = target.primary_monitor().map(|m| m.scale_factor()).unwrap_or(1.0);
                app.make_tray();
            }
            Event::UserEvent(UserEvent::Shown(s, asked)) => app.shown(s, asked),
            Event::UserEvent(UserEvent::Done(a, r)) => app.done(a, r),
            Event::UserEvent(UserEvent::Menu(e)) => match Action::of_id(e.id.as_ref()) {
                Some(Action::Quit) => {
                    log(&app.cfg, "Quit menu: the icon ends; the service is left as it is");
                    app.tray = None;
                    *control_flow = ControlFlow::Exit;
                }
                Some(a) => app.act(a),
                None => {}
            },
            Event::Reopen { .. } => app.reopen(),
            _ => {}
        }
    })
}
