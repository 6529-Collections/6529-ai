//! Below-normal CPU priority for the service and everything it starts.
//!
//! Children inherit the priority on every system, so lowering the service
//! once, early, covers the engines, Kubo and the sandboxes too.

/// The nice value spec 1.7 sets on Linux and macOS.
pub const NICE: i32 = 10;

/// Lowers this process's priority and says what it did, for the log.
///
/// Call it before the async runtime or any other thread starts: on Linux
/// the nice value belongs to each thread, and threads take theirs from the
/// thread that creates them.
pub fn lower() -> Result<String, String> {
    imp::lower()
}

#[cfg(unix)]
mod imp {
    use super::NICE;

    pub fn lower() -> Result<String, String> {
        let now = rustix::process::getpriority_process(None).map_err(|e| format!("cannot read the priority: {e}"))?;
        // Never raise it: a service started at nice 15 stays there.
        let mut done = if now >= NICE {
            format!("nice {now} already")
        } else {
            rustix::process::setpriority_process(None, NICE).map_err(|e| format!("cannot set nice {NICE}: {e}"))?;
            format!("nice {NICE}")
        };
        #[cfg(target_os = "linux")]
        done.push_str(&io_idle());
        #[cfg(not(target_os = "linux"))]
        let _ = &mut done;
        Ok(done)
    }

    /// The idle I/O class, through util-linux's `ionice`: model downloads,
    /// Kubo and session disks then read and write only when the disk has
    /// nothing else to do. Like the nice value it passes to new threads and
    /// children.
    #[cfg(target_os = "linux")]
    fn io_idle() -> String {
        let pid = std::process::id().to_string();
        match std::process::Command::new("ionice").args(["-c", "3", "-p", &pid]).output() {
            Ok(out) if out.status.success() => ", idle I/O class".into(),
            Ok(out) => format!(", I/O class unchanged: ionice said {}", String::from_utf8_lossy(&out.stderr).trim()),
            Err(e) => format!(", I/O class unchanged: no ionice ({e})"),
        }
    }
}

#[cfg(windows)]
mod imp {
    use std::os::windows::process::CommandExt;

    /// CREATE_NO_WINDOW, so no console flashes up.
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    /// Windows has no safe call for a process's priority class in the
    /// standard library or a safe crate, so PowerShell sets it. Programs
    /// started afterwards inherit BELOW_NORMAL_PRIORITY_CLASS, because a
    /// below-normal parent passes its class on.
    pub fn lower() -> Result<String, String> {
        let script = format!("(Get-Process -Id {}).PriorityClass = 'BelowNormal'", std::process::id());
        let out = std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| format!("cannot run PowerShell: {e}"))?;
        if out.status.success() {
            Ok("below-normal priority class".into())
        } else {
            Err(format!("PowerShell could not set the priority class: {}", String::from_utf8_lossy(&out.stderr).trim()))
        }
    }
}

#[cfg(not(any(unix, windows)))]
mod imp {
    pub fn lower() -> Result<String, String> {
        Err("lowering the priority is not supported on this system".into())
    }
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    #[test]
    fn lowering_sets_nice_ten_or_keeps_a_lower_priority() {
        // A child thread, so the test runner's own threads keep theirs.
        std::thread::spawn(|| {
            let said = super::lower().unwrap();
            assert!(said.starts_with("nice"), "{said}");
            assert!(rustix::process::getpriority_process(None).unwrap() >= super::NICE);
        })
        .join()
        .unwrap();
    }
}
