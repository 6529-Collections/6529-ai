//! Runs a helper program (nvidia-smi, sysctl, pmset, reg, powershell) with a
//! deadline, because a wedged driver can make such a tool hang for minutes and
//! `probe()` promises to return in about three seconds.

use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

/// Enough for nvidia-smi on a machine full of GPUs; anything larger is not
/// output we know how to read.
const MAX_OUTPUT: u64 = 1 << 20;

/// Standard output of a program that exited successfully before `deadline`.
/// None when the program is missing, fails, or runs too long; a program still
/// running at the deadline is killed.
pub(crate) fn run(program: &str, args: &[&str], deadline: Instant) -> Option<String> {
    if Instant::now() >= deadline {
        return None;
    }
    let mut command = Command::new(program);
    command.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // A service has no console; without this flag each helper would open one.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = command.spawn().ok()?;
    let stdout = child.stdout.take()?;

    // Read on another thread so a chatty program can't fill the pipe and stall
    // while we wait for it to exit.
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.take(MAX_OUTPUT).read_to_end(&mut buf);
        let _ = tx.send(buf);
    });

    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                // A grandchild can keep the pipe open after the program exits,
                // so the read is bounded by the same deadline.
                let out = rx.recv_timeout(remaining(deadline)).ok()?;
                return status.success().then(|| String::from_utf8_lossy(&out).into_owned());
            }
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

pub(crate) fn remaining(deadline: Instant) -> Duration {
    deadline.saturating_duration_since(Instant::now())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_program_gives_none() {
        let deadline = Instant::now() + Duration::from_secs(2);
        assert_eq!(run("ai-probe-no-such-program", &[], deadline), None);
    }

    #[test]
    fn a_passed_deadline_runs_nothing() {
        assert_eq!(run("ai-probe-no-such-program", &[], Instant::now()), None);
    }
}
