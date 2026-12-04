//! `6529-ai-tray`, the tray icon of 6529 AI on Windows, in
//! `C:\Program Files\6529 AI\bin` beside 6529-ai-cli.exe. The installer's
//! scheduled task `\6529 AI\Tray` starts it when you sign in to Windows.
//!
//!   6529-ai-tray.exe          shows the icon, unless it shows already
//!   6529-ai-tray.exe open     opens the page signed in, as the Start
//!                             menu's 6529 AI does, and shows the icon
//!                             unless it shows already
//!   6529-ai-tray.exe service --config PATH
//!                             runs 6529-ai.exe with no window, for the
//!                             task of an account that runs the service
//!                             only while signed in (hidden.rs says when)
//!
//! It is a program of the Windows subsystem, so Windows opens no console
//! for it. On a Mac, 6529 AI.app's own program shows the menu bar icon
//! (crates/ai-mac-app); Linux has no icon.

#![cfg_attr(windows, windows_subsystem = "windows")]

use std::process::ExitCode;

#[cfg(windows)]
fn main() -> ExitCode {
    use ai_tray::ui::{log, run, run_cli, Config};

    let args: Vec<String> = std::env::args().skip(1).collect();
    let data = ai_tray::single::data_dir();
    let exe = std::env::current_exe().unwrap_or_default();
    if let Some(config) = ai_tray::hidden::parse(&args) {
        let log = |line: &str| {
            let cfg = Config { cli: exe.clone(), app: None, log: Some(data.join("logs").join("6529-ai-tray.log")) };
            ai_tray::ui::log(&cfg, line);
        };
        return match config.and_then(|c| ai_tray::hidden::run(&exe.with_file_name("6529-ai.exe"), &c, &data)) {
            Ok(code) => ExitCode::from(u8::try_from(code).unwrap_or(1)),
            Err(e) => {
                log(&format!("service: {e}"));
                ExitCode::FAILURE
            }
        };
    }
    let cfg = Config {
        cli: exe.with_file_name("6529-ai-cli.exe"),
        app: None,
        log: Some(data.join("logs").join("6529-ai-tray.log")),
    };
    match args.as_slice() {
        [] => {}
        [a] if a == "open" => {
            // The page first: it is what you asked for.
            let cli = cfg.cli.clone();
            let opened = std::thread::spawn(move || run_cli(&cli, &["open"]));
            if let Ok(Err(e)) = opened.join() {
                log(&cfg, &format!("open: {e}"));
            }
        }
        _ => {
            log(&cfg, &format!("unknown arguments {args:?}; it takes none, open, or service --config PATH"));
            return ExitCode::from(2);
        }
    }
    let _held = match ai_tray::single::hold_within(&data, std::time::Duration::from_secs(5)) {
        Ok(Some(lock)) => Some(lock),
        Ok(None) => return ExitCode::SUCCESS,
        Err(e) => {
            log(&cfg, &format!("{e}; showing the icon without the lock"));
            None
        }
    };
    run(cfg)
}

#[cfg(not(windows))]
fn main() -> ExitCode {
    eprintln!(
        "6529-ai-tray is the tray icon of 6529 AI on Windows. On a Mac, 6529 AI.app shows the menu bar icon; Linux has no icon"
    );
    ExitCode::from(2)
}
