//! `6529-ai-app`, the program of `6529 AI.app` on macOS
//! (`Contents/MacOS/6529-ai-app`). It does one of two things:
//!
//! - Opened from the Finder, or with `alone` or `validator`: it runs the
//!   app's script, `Contents/Resources/6529-ai-app.sh`
//!   (`deploy/release/macos/app.sh` in this repository), with `/bin/bash`
//!   and its own arguments, and exits with the script's status. The script
//!   sets the service up, sets the menu bar icon up, and opens the page.
//! - With `menu`: it shows the menu bar icon (crates/ai-tray) until Quit
//!   menu. The LaunchAgent `io.6529.ai.menu`, which the script writes,
//!   starts it so at login.
//!
//! The app's program is this one, not the script, because macOS reads an
//! app's processor from its program: an app whose program is a script has
//! none, and on an Apple silicon Mac without Rosetta, macOS asks to install
//! Rosetta before it opens the app.

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

/// The app's `Contents` folder, from its program's path
/// `X.app/Contents/MacOS/6529-ai-app`.
fn contents_of(program: &Path) -> Option<&Path> {
    program.parent()?.parent()
}

/// The script of the app whose program is `program`:
/// `X.app/Contents/MacOS/6529-ai-app` runs
/// `X.app/Contents/Resources/6529-ai-app.sh`.
fn script_for(program: &Path) -> Option<PathBuf> {
    Some(contents_of(program)?.join("Resources").join("6529-ai-app.sh"))
}

/// The command line in the same app, which the menu runs.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn cli_for(program: &Path) -> Option<PathBuf> {
    Some(contents_of(program)?.join("Resources/6529-ai/bin/6529-ai-cli"))
}

/// The app itself, `X.app`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn app_for(program: &Path) -> Option<PathBuf> {
    Some(contents_of(program)?.parent()?.to_path_buf())
}

/// The exit status to pass on: the script's, or 1 when a signal ended it.
fn status_code(code: Option<i32>) -> u8 {
    code.and_then(|c| u8::try_from(c).ok()).unwrap_or(1)
}

/// What the arguments ask for.
#[derive(Debug, PartialEq, Eq)]
enum Mode {
    /// The setup script, with these arguments.
    Setup,
    /// The menu bar icon.
    Menu,
}

fn mode(args: &[String]) -> Mode {
    match args {
        [m] if m == "menu" => Mode::Menu,
        _ => Mode::Setup,
    }
}

fn main() -> ExitCode {
    if !cfg!(target_os = "macos") {
        eprintln!("6529-ai-app is the program of 6529 AI.app, and runs on macOS only");
        return ExitCode::from(2);
    }
    let program = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("6529-ai-app: cannot find its own path: {e}");
            return ExitCode::FAILURE;
        }
    };
    let args: Vec<String> = std::env::args().skip(1).collect();
    if mode(&args) == Mode::Menu {
        return menu(&program);
    }
    let Some(script) = script_for(&program) else {
        eprintln!("6529-ai-app: {} is not inside an app's Contents/MacOS", program.display());
        return ExitCode::FAILURE;
    };
    match Command::new("/bin/bash").arg(&script).args(std::env::args_os().skip(1)).status() {
        Ok(s) => ExitCode::from(status_code(s.code())),
        Err(e) => {
            eprintln!("6529-ai-app: cannot run /bin/bash {}: {e}", script.display());
            ExitCode::FAILURE
        }
    }
}

/// The menu bar icon, until Quit menu. Its log is standard error, which
/// the LaunchAgent sends to ~/Library/Logs/6529-ai-menu.log.
#[cfg(target_os = "macos")]
fn menu(program: &Path) -> ExitCode {
    let (Some(cli), Some(app)) = (cli_for(program), app_for(program)) else {
        eprintln!("6529-ai-app: {} is not inside an app's Contents/MacOS", program.display());
        return ExitCode::FAILURE;
    };
    let cfg = ai_tray::ui::Config { cli, app: Some(app), log: None };
    let _held = match ai_tray::single::hold_within(&ai_tray::single::data_dir(), std::time::Duration::from_secs(5)) {
        Ok(Some(lock)) => Some(lock),
        Ok(None) => {
            ai_tray::ui::log(&cfg, "another copy shows the menu bar icon already");
            return ExitCode::SUCCESS;
        }
        Err(e) => {
            ai_tray::ui::log(&cfg, &format!("{e}; showing the icon without the lock"));
            None
        }
    };
    ai_tray::ui::run(cfg)
}

#[cfg(not(target_os = "macos"))]
fn menu(_program: &Path) -> ExitCode {
    ExitCode::from(2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_script_and_the_command_line_are_in_the_apps_resources() {
        let program = Path::new("/Applications/6529 AI.app/Contents/MacOS/6529-ai-app");
        assert_eq!(
            script_for(program),
            Some(PathBuf::from("/Applications/6529 AI.app/Contents/Resources/6529-ai-app.sh"))
        );
        assert_eq!(
            cli_for(program),
            Some(PathBuf::from("/Applications/6529 AI.app/Contents/Resources/6529-ai/bin/6529-ai-cli"))
        );
        assert_eq!(app_for(program), Some(PathBuf::from("/Applications/6529 AI.app")));
        assert_eq!(script_for(Path::new("6529-ai-app")), None);
    }

    #[test]
    fn menu_alone_shows_the_icon_and_anything_else_goes_to_the_script() {
        let a = |s: &[&str]| s.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(mode(&a(&["menu"])), Mode::Menu);
        assert_eq!(mode(&a(&[])), Mode::Setup);
        assert_eq!(mode(&a(&["alone"])), Mode::Setup);
        assert_eq!(mode(&a(&["validator"])), Mode::Setup);
        assert_eq!(mode(&a(&["menu", "x"])), Mode::Setup);
    }

    #[test]
    fn the_scripts_status_is_passed_on() {
        assert_eq!(status_code(Some(0)), 0);
        assert_eq!(status_code(Some(2)), 2);
        assert_eq!(status_code(None), 1, "ended by a signal");
        assert_eq!(status_code(Some(-1)), 1);
        assert_eq!(status_code(Some(300)), 1);
    }
}
