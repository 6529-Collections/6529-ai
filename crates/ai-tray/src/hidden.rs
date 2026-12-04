//! `6529-ai-tray.exe service --config PATH`: the service with no window,
//! for an account that runs it only while signed in.
//!
//! Windows lets only an administrator's account register a task that runs
//! whether it is signed in or not, and only for itself. When a standard
//! account installs 6529 AI, with an administrator's approval, the task
//! `\6529 AI\Service` runs only while that account is signed in, in its own
//! session. 6529-ai.exe is a console program and would show a console
//! window there for as long as it runs. This program, of the Windows
//! subsystem, shows none: it starts the service with a console that has
//! no window, which the engines the service starts share, sends the
//! service's output to the data folder's `logs\6529-ai.log`, appended, as
//! the other task's cmd.exe does, and ends with the service's exit code.

use std::path::{Path, PathBuf};

/// The config path from `service --config PATH`, `None` for other
/// arguments.
pub fn parse(args: &[String]) -> Option<Result<PathBuf, String>> {
    match args {
        [s, ..] if s == "service" => Some(match &args[1..] {
            [c, path] if c == "--config" => Ok(PathBuf::from(path)),
            _ => Err("service takes --config PATH".into()),
        }),
        _ => None,
    }
}

/// The service's log in the data folder.
pub fn log_path(data: &Path) -> PathBuf {
    data.join("logs").join("6529-ai.log")
}

/// Runs `exe --config config` with no window, its output appended to the
/// log, and waits: its exit code.
///
/// # Errors
///
/// The log can't be opened, or the service can't start.
#[cfg(windows)]
pub fn run(exe: &Path, config: &Path, data: &Path) -> Result<i32, String> {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    let log = log_path(data);
    if let Some(dir) = log.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("couldn't make {}: {e}", dir.display()))?;
    }
    let out = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log)
        .map_err(|e| format!("couldn't open {}: {e}", log.display()))?;
    let err = out.try_clone().map_err(|e| format!("couldn't open {} twice: {e}", log.display()))?;
    let status = Command::new(exe)
        .arg("--config")
        .arg(config)
        .stdin(Stdio::null())
        .stdout(out)
        .stderr(err)
        // CREATE_NO_WINDOW: a console without a window, which the
        // service's engines, console programs too, share.
        .creation_flags(0x0800_0000)
        .status()
        .map_err(|e| format!("couldn't start {}: {e}", exe.display()))?;
    Ok(status.code().unwrap_or(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(s: &[&str]) -> Vec<String> {
        s.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn service_takes_the_config_alone() {
        assert_eq!(
            parse(&a(&["service", "--config", r"C:\Program Files\6529 AI\6529-ai.toml"])),
            Some(Ok(PathBuf::from(r"C:\Program Files\6529 AI\6529-ai.toml")))
        );
        assert!(parse(&a(&["service"])).unwrap().is_err());
        assert!(parse(&a(&["service", "--config"])).unwrap().is_err());
        assert!(parse(&a(&["service", "--config", "a", "b"])).unwrap().is_err());
        assert_eq!(parse(&a(&["open"])), None);
        assert_eq!(parse(&a(&[])), None);
    }

    #[test]
    fn the_log_is_the_services_own() {
        assert_eq!(
            log_path(Path::new(r"C:\Users\a\AppData\Local\6529-ai")),
            PathBuf::from(r"C:\Users\a\AppData\Local\6529-ai").join("logs").join("6529-ai.log")
        );
    }
}
