//! Host commands, and the steps a backend plans before it runs them.
//!
//! Backends first plan what they will do as a list of steps, then run the
//! list. The plan is plain data, so tests check it on any OS, and an
//! operator can print it as a shell script to see exactly what a session
//! does to the host.

use std::fmt::Write as _;
use std::io;
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Serialize;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};

use crate::error::HostError;
use crate::BoxFuture;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct HostCommand {
    pub program: String,
    pub args: Vec<String>,
    /// Needs root: network devices, firewall, mounts, cgroups.
    pub privileged: bool,
}

impl HostCommand {
    pub fn new<I, S>(program: &str, args: I) -> HostCommand
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        HostCommand {
            program: program.to_string(),
            args: args.into_iter().map(Into::into).collect(),
            privileged: false,
        }
    }

    pub fn privileged<I, S>(program: &str, args: I) -> HostCommand
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        HostCommand { privileged: true, ..HostCommand::new(program, args) }
    }

    /// The command as one line a POSIX shell runs unchanged.
    pub fn shell_line(&self) -> String {
        let mut s = shell_quote(&self.program);
        for a in &self.args {
            s.push(' ');
            s.push_str(&shell_quote(a));
        }
        s
    }
}

fn shell_quote(s: &str) -> String {
    let plain = !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_./=:,+@%".contains(&b));
    if plain {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CommandOutput {
    pub code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

impl CommandOutput {
    pub fn success(&self) -> bool {
        self.code == Some(0)
    }
}

/// Runs host commands. The real one starts processes; tests use a fake
/// that records what it was asked.
pub trait Runner: Send + Sync {
    fn run<'a>(
        &'a self,
        cmd: &'a HostCommand,
        stdin: &'a [u8],
        timeout: Option<Duration>,
    ) -> BoxFuture<'a, io::Result<CommandOutput>>;
}

/// How long to keep reading a command's pipes after it exits.
const PIPE_DRAIN: Duration = Duration::from_secs(2);

/// The most of a command's standard output, and of its standard error,
/// that a run keeps. A session's command can write without end, and the
/// service holds what it keeps in memory, so a run stops reading a pipe
/// at this size.
pub const MAX_OUTPUT: usize = 8 << 20;

/// What a run says on standard error when it stopped reading a pipe at
/// [`MAX_OUTPUT`].
pub fn cut_note(pipe: &str) -> String {
    format!("\n6529-ai: the command's {pipe} passed {MAX_OUTPUT} bytes; the rest was not read\n")
}

/// Appends what a pipe gives to `buf` until it closes or fails, or `buf`
/// holds `limit` bytes. At the limit it closes the pipe, so a command that
/// goes on writing gets EPIPE, as under `head -c`, rather than filling
/// memory. Returns true when it stopped at the limit.
async fn collect<R: AsyncRead + Unpin>(mut pipe: R, buf: Arc<Mutex<Vec<u8>>>, limit: usize) -> bool {
    let mut chunk = [0u8; 8192];
    loop {
        match pipe.read(&mut chunk).await {
            Ok(0) | Err(_) => return false,
            Ok(n) => {
                let mut b = buf.lock().unwrap_or_else(|e| e.into_inner());
                let room = limit.saturating_sub(b.len());
                b.extend_from_slice(&chunk[..n.min(room)]);
                if n > room {
                    return true;
                }
            }
        }
    }
}

/// Starts real processes. When the service doesn't run as root, privileged
/// commands go through `privileged_prefix`, for example `["sudo", "-n"]`,
/// so one sudoers rule can list the programs. Work the service does in its
/// own process, such as a checkpoint restore, gets no prefix;
/// [`crate::privileged`] says what that leaves out.
#[derive(Clone, Debug, Default)]
pub struct ProcessRunner {
    pub privileged_prefix: Vec<String>,
}

impl Runner for ProcessRunner {
    fn run<'a>(
        &'a self,
        cmd: &'a HostCommand,
        stdin: &'a [u8],
        timeout: Option<Duration>,
    ) -> BoxFuture<'a, io::Result<CommandOutput>> {
        Box::pin(async move {
            let (program, args): (&str, Vec<&str>) = match (cmd.privileged, self.privileged_prefix.split_first()) {
                (true, Some((first, rest))) => {
                    let mut a: Vec<&str> = rest.iter().map(String::as_str).collect();
                    a.push(&cmd.program);
                    a.extend(cmd.args.iter().map(String::as_str));
                    (first.as_str(), a)
                }
                _ => (cmd.program.as_str(), cmd.args.iter().map(String::as_str).collect()),
            };
            let mut child = tokio::process::Command::new(program)
                .args(&args)
                .stdin(if stdin.is_empty() { Stdio::null() } else { Stdio::piped() })
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true)
                .spawn()?;
            if let Some(mut input) = child.stdin.take() {
                input.write_all(stdin).await?;
                drop(input);
            }
            // Read both pipes on the side and wait for the process itself.
            // A command can leave a daemon holding our pipes after it exits,
            // as `runsc create` does with its sandbox, so waiting for the
            // pipes to close would wait as long as the daemon lives.
            let stdout = Arc::new(Mutex::new(Vec::new()));
            let stderr = Arc::new(Mutex::new(Vec::new()));
            let readers: Vec<_> = [
                child.stdout.take().map(|r| ("standard output", tokio::spawn(collect(r, stdout.clone(), MAX_OUTPUT)))),
                child.stderr.take().map(|r| ("standard error", tokio::spawn(collect(r, stderr.clone(), MAX_OUTPUT)))),
            ]
            .into_iter()
            .flatten()
            .collect();
            let status = match timeout {
                Some(t) => tokio::time::timeout(t, child.wait())
                    .await
                    .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, cmd.shell_line()))??,
                None => child.wait().await?,
            };
            let mut notes = String::new();
            for (pipe, mut reader) in readers {
                match tokio::time::timeout(PIPE_DRAIN, &mut reader).await {
                    Ok(Ok(true)) => notes.push_str(&cut_note(pipe)),
                    Ok(_) => {}
                    Err(_) => reader.abort(),
                }
            }
            let take = |b: &Arc<Mutex<Vec<u8>>>| std::mem::take(&mut *b.lock().unwrap_or_else(|e| e.into_inner()));
            let mut err = take(&stderr);
            err.extend_from_slice(notes.as_bytes());
            Ok(CommandOutput { code: status.code(), stdout: take(&stdout), stderr: err })
        })
    }
}

/// One thing a backend does to the host.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "step", rename_all = "kebab-case")]
pub enum Step {
    MkDir {
        path: String,
    },
    WriteFile {
        path: String,
        contents: String,
    },
    /// A file of the given length that takes no disk until written.
    SparseFile {
        path: String,
        bytes: u64,
    },
    /// Unpacks a checkpoint into a folder.
    /// With `owners`, files keep their owners from the checkpoint.
    Untar {
        tar: String,
        dir: String,
        owners: bool,
    },
    RemoveDir {
        path: String,
    },
    /// A hard link `to` of the file `from`, replacing whatever `to` was.
    /// Where the two are on different file systems, `from` is copied to
    /// `cache` once, when one is given, and `to` links that; without a
    /// cache, `from` is copied to `to`.
    HardLink {
        from: String,
        to: String,
        cache: Option<String>,
    },
    /// A symbolic link `link` to `target`, replacing whatever `link` was.
    Symlink {
        target: String,
        link: String,
    },
    /// Gives a file to a user and group, from inside this process, which
    /// needs root.
    Chown {
        path: String,
        uid: u32,
        gid: u32,
    },
    Run {
        cmd: HostCommand,
    },
    /// Cleanup that may find nothing to clean.
    TryRun {
        cmd: HostCommand,
    },
}

impl Step {
    pub fn run(cmd: HostCommand) -> Step {
        Step::Run { cmd }
    }

    pub fn try_run(cmd: HostCommand) -> Step {
        Step::TryRun { cmd }
    }

    pub fn is_privileged(&self) -> bool {
        matches!(self, Step::Run { cmd } | Step::TryRun { cmd } if cmd.privileged)
    }
}

/// The plan as a shell script, for operators and for review.
pub fn to_shell(steps: &[Step]) -> String {
    let mut s = String::from("#!/bin/sh\nset -e\n");
    for step in steps {
        let line = match step {
            Step::MkDir { path } => format!("mkdir -p {}", shell_quote(path)),
            Step::WriteFile { path, contents } => {
                format!("cat > {} <<'EOF'\n{}\nEOF", shell_quote(path), contents.trim_end())
            }
            Step::SparseFile { path, bytes } => format!("truncate -s {bytes} {}", shell_quote(path)),
            Step::Untar { tar, dir, .. } => format!("tar -xf {} -C {}", shell_quote(tar), shell_quote(dir)),
            Step::RemoveDir { path } => format!("rm -rf {}", shell_quote(path)),
            Step::HardLink { from, to, cache: None } => {
                format!("ln -f {f} {t} || cp {f} {t}", f = shell_quote(from), t = shell_quote(to))
            }
            Step::HardLink { from, to, cache: Some(cache) } => format!(
                "ln -f {f} {t} || {{ [ -f {c} ] || cp {f} {c}; ln -f {c} {t}; }}",
                f = shell_quote(from),
                t = shell_quote(to),
                c = shell_quote(cache)
            ),
            Step::Symlink { target, link } => format!("ln -sfn {} {}", shell_quote(target), shell_quote(link)),
            Step::Chown { path, uid, gid } => format!("chown {uid}:{gid} {}", shell_quote(path)),
            Step::Run { cmd } => cmd.shell_line(),
            Step::TryRun { cmd } => format!("{} || true", cmd.shell_line()),
        };
        let _ = writeln!(s, "{line}");
    }
    s
}

/// Runs the steps in order and stops at the first failure.
pub async fn execute(runner: &dyn Runner, steps: &[Step]) -> Result<(), HostError> {
    for step in steps {
        match step {
            Step::MkDir { path } => tokio::fs::create_dir_all(path).await?,
            Step::WriteFile { path, contents } => tokio::fs::write(path, contents).await?,
            Step::SparseFile { path, bytes } => {
                let f = tokio::fs::OpenOptions::new().write(true).create(true).truncate(true).open(path).await?;
                f.set_len(*bytes).await?;
            }
            Step::Untar { tar, dir, owners } => {
                let (tar, dir, owners) = (tar.clone(), dir.clone(), *owners);
                tokio::task::spawn_blocking(move || {
                    crate::workspace::restore(Path::new(&tar), Path::new(&dir), owners)
                })
                .await
                .map_err(|e| HostError::Io(io::Error::other(e)))?
                // A tar the restore refuses is the caller's to fix.
                .map_err(|e| match e.kind() {
                    io::ErrorKind::InvalidData => HostError::Invalid(e.to_string()),
                    _ => HostError::Io(e),
                })?;
            }
            Step::RemoveDir { path } => match tokio::fs::remove_dir_all(path).await {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            },
            Step::HardLink { from, to, cache } => {
                let (from, to, cache) = (from.clone(), to.clone(), cache.clone());
                tokio::task::spawn_blocking(move || hard_link(&from, &to, cache.as_deref()))
                    .await
                    .map_err(|e| HostError::Io(io::Error::other(e)))??;
            }
            Step::Symlink { target, link } => symlink(target, link)?,
            Step::Chown { path, uid, gid } => chown(path, *uid, *gid)?,
            Step::Run { cmd } => {
                check(cmd, runner.run(cmd, &[], Some(COMMAND_TIMEOUT)).await?)?;
            }
            Step::TryRun { cmd } => {
                let _ = runner.run(cmd, &[], Some(COMMAND_TIMEOUT)).await;
            }
        }
    }
    Ok(())
}

fn hard_link(from: &str, to: &str, cache: Option<&str>) -> Result<(), HostError> {
    let named = |e: io::Error, what: &str| HostError::Io(io::Error::new(e.kind(), format!("{what}: {e}")));
    let _ = std::fs::remove_file(to);
    if std::fs::hard_link(from, to).is_ok() {
        return Ok(());
    }
    match cache {
        Some(cache) => {
            if !Path::new(cache).is_file() {
                let tmp = format!("{cache}.part");
                std::fs::copy(from, &tmp).map_err(|e| named(e, &format!("copying {from} to {tmp}")))?;
                std::fs::rename(&tmp, cache).map_err(|e| named(e, &format!("{tmp} to {cache}")))?;
            }
            std::fs::hard_link(cache, to).map_err(|e| named(e, &format!("linking {cache} as {to}")))
        }
        None => std::fs::copy(from, to).map(|_| ()).map_err(|e| named(e, &format!("copying {from} to {to}"))),
    }
}

fn symlink(target: &str, link: &str) -> Result<(), HostError> {
    let _ = std::fs::remove_file(link);
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(target, link);
    #[cfg(not(unix))]
    let made: io::Result<()> = Err(io::Error::new(io::ErrorKind::Unsupported, "symbolic links here are Unix only"));
    made.map_err(|e| HostError::Io(io::Error::new(e.kind(), format!("linking {link} to {target}: {e}"))))
}

fn chown(path: &str, uid: u32, gid: u32) -> Result<(), HostError> {
    #[cfg(unix)]
    let done = std::os::unix::fs::chown(path, Some(uid), Some(gid));
    #[cfg(not(unix))]
    let done: io::Result<()> = {
        let _ = (uid, gid);
        Err(io::Error::new(io::ErrorKind::Unsupported, "owners here are Unix only"))
    };
    done.map_err(|e| HostError::Io(io::Error::new(e.kind(), format!("giving {path} to {uid}:{gid}: {e}"))))
}

/// Every planned command is quick; one that hangs is broken, not slow.
pub const COMMAND_TIMEOUT: Duration = Duration::from_secs(120);

pub fn check(cmd: &HostCommand, out: CommandOutput) -> Result<CommandOutput, HostError> {
    if out.success() {
        Ok(out)
    } else {
        Err(HostError::Command {
            command: cmd.shell_line(),
            code: out.code,
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        })
    }
}

#[cfg(test)]
pub(crate) mod fake {
    use std::collections::VecDeque;
    use std::sync::Mutex;

    use super::*;

    /// Records each command and answers from a script, or with success.
    #[derive(Default)]
    pub struct FakeRunner {
        pub calls: Mutex<Vec<(HostCommand, Vec<u8>)>>,
        pub replies: Mutex<VecDeque<CommandOutput>>,
    }

    impl FakeRunner {
        pub fn lines(&self) -> Vec<String> {
            self.calls.lock().unwrap().iter().map(|(c, _)| c.shell_line()).collect()
        }
    }

    impl Runner for FakeRunner {
        fn run<'a>(
            &'a self,
            cmd: &'a HostCommand,
            stdin: &'a [u8],
            _timeout: Option<Duration>,
        ) -> BoxFuture<'a, io::Result<CommandOutput>> {
            self.calls.lock().unwrap().push((cmd.clone(), stdin.to_vec()));
            let reply = self
                .replies
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or(CommandOutput { code: Some(0), ..CommandOutput::default() });
            Box::pin(async move { Ok(reply) })
        }
    }
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    #[tokio::test]
    async fn a_daemon_holding_the_pipes_does_not_hold_the_command() {
        use super::{HostCommand, ProcessRunner, Runner};
        let cmd = HostCommand::new("sh", ["-c", "sleep 30 & echo started"]);
        let start = std::time::Instant::now();
        let out = ProcessRunner::default().run(&cmd, b"", Some(std::time::Duration::from_secs(20))).await.unwrap();
        assert_eq!(out.code, Some(0));
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "started");
        assert!(start.elapsed() < std::time::Duration::from_secs(10), "waited {:?}", start.elapsed());
    }

    use super::*;

    #[tokio::test]
    async fn a_pipe_is_read_up_to_its_limit_and_no_further() {
        // A command that writes without end, as `cat /dev/zero` does.
        let endless = tokio::io::repeat(7);
        let buf = Arc::new(Mutex::new(Vec::new()));
        assert!(collect(endless, buf.clone(), 100_000).await, "it stopped at the limit");
        assert_eq!(buf.lock().unwrap().len(), 100_000);
        let short = Arc::new(Mutex::new(Vec::new()));
        assert!(!collect(&b"hello"[..], short.clone(), 100_000).await);
        assert_eq!(*short.lock().unwrap(), b"hello");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_command_that_writes_too_much_keeps_only_the_limit() {
        let cmd = HostCommand::new("sh", ["-c", "head -c 20000000 /dev/zero; echo done >&2"]);
        let out = ProcessRunner::default().run(&cmd, b"", Some(Duration::from_secs(60))).await.unwrap();
        assert_eq!(out.stdout.len(), MAX_OUTPUT);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains("standard output passed"), "{err}");
    }

    #[test]
    fn shell_lines_quote_only_what_needs_it() {
        let c =
            HostCommand::new("nft", ["add", "element", "inet", "ai6529", "sessions", "{ \"v6529h0\" . 10.65.0.2 }"]);
        assert_eq!(c.shell_line(), "nft add element inet ai6529 sessions '{ \"v6529h0\" . 10.65.0.2 }'");
        assert_eq!(HostCommand::new("echo", ["it's"]).shell_line(), "echo 'it'\\''s'");
        assert_eq!(HostCommand::new("echo", [""]).shell_line(), "echo ''");
    }

    #[test]
    fn plans_print_as_shell() {
        let steps = vec![
            Step::MkDir { path: "/a b".into() },
            Step::run(HostCommand::privileged("ip", ["link", "set", "x", "up"])),
            Step::try_run(HostCommand::privileged("ip", ["link", "del", "x"])),
        ];
        assert_eq!(to_shell(&steps), "#!/bin/sh\nset -e\nmkdir -p '/a b'\nip link set x up\nip link del x || true\n");
        assert!(steps[1].is_privileged() && !steps[0].is_privileged());
    }

    #[tokio::test]
    async fn the_fake_records_and_failures_stop_a_plan() {
        let fake = fake::FakeRunner::default();
        fake.replies.lock().unwrap().push_back(CommandOutput {
            code: Some(1),
            stderr: b"no".to_vec(),
            ..Default::default()
        });
        let steps = vec![
            Step::run(HostCommand::new("false", Vec::<String>::new())),
            Step::run(HostCommand::new("true", Vec::<String>::new())),
        ];
        let err = execute(&fake, &steps).await.unwrap_err();
        assert!(matches!(err, HostError::Command { code: Some(1), .. }));
        assert_eq!(fake.lines(), ["false"]);
    }
}
