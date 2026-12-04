//! On Windows the service never runs with an administrator's full token.
//!
//! The installer registers the task `\6529 AI\Service`, which runs the
//! service as the person who installed 6529 AI whether they are logged on
//! or not (an S4U logon). For an administrator's account, Task Scheduler
//! gives such a logon the account's full token, at high integrity, and
//! ignores the task's limited run level: on Windows Server 2025 a task of
//! that kind showed the Administrators group enabled, high integrity and
//! 24 privileges, at the limited run level and at the highest alike.
//!
//! So the service, started with an administrator's full token, starts
//! itself again with a token that Windows' Software Restriction rules make
//! for a normal user (the Administrators group for deny only, the
//! administrators' privileges gone) at medium integrity, through the
//! deelevate crate, and waits for it. That copy runs the service, and the
//! engines, Kubo and OpenVMM it starts inherit its token. The first copy
//! only waits and passes the second's exit code on; it keeps the full
//! token, at high integrity, which the second can't reach.

use std::ffi::OsString;

/// The argument the first copy gives the second, so the second never
/// starts a third.
pub const LOWERED: &str = "--lowered";

/// What to do with this process's token.
#[derive(Debug, PartialEq, Eq)]
pub enum Plan {
    /// It holds no administrator's full token: run the service here.
    Run,
    /// It holds one: start a lowered copy and wait for it.
    Lower,
    /// It still holds one, as a lowered copy: refuse to run.
    Refuse,
}

/// The plan for a token that is an administrator's full one or not, in
/// the first copy or in a lowered one.
pub fn plan(full_admin: bool, lowered: bool) -> Plan {
    match (full_admin, lowered) {
        (false, _) => Plan::Run,
        (true, false) => Plan::Lower,
        (true, true) => Plan::Refuse,
    }
}

/// The lowered copy's arguments: this program, its own arguments, and
/// `--lowered`.
pub fn lowered_argv(exe: OsString, args: impl Iterator<Item = OsString>) -> Vec<OsString> {
    let mut argv = vec![exe];
    argv.extend(args);
    argv.push(OsString::from(LOWERED));
    argv
}

/// Whether this process's token is an administrator's full one: an
/// elevated token, or a high integrity one with the Administrators group
/// enabled, as an S4U logon gives.
#[cfg(windows)]
pub fn full_admin() -> Result<bool, String> {
    use deelevate::{PrivilegeLevel, Token};
    let token = Token::with_current_process().map_err(|e| format!("cannot read this process's token: {e}"))?;
    match token.privilege_level().map_err(|e| format!("cannot read this process's token: {e}"))? {
        PrivilegeLevel::NotPrivileged => Ok(false),
        PrivilegeLevel::Elevated | PrivilegeLevel::HighIntegrityAdmin => Ok(true),
    }
}

/// Starts the lowered copy with this process's standard handles, waits for
/// it, and returns its exit code.
#[cfg(windows)]
pub fn run_lowered(argv: Vec<OsString>) -> Result<u32, String> {
    use deelevate::{Command, Token};
    let token = Token::with_current_process().map_err(|e| format!("cannot read this process's token: {e}"))?;
    let medium = token
        .as_medium_integrity_safer_token()
        .map_err(|e| format!("cannot make a medium integrity token from this process's: {e}"))?;
    let mut cmd = Command::with_environment_for_token(&medium)
        .map_err(|e| format!("cannot make the lowered copy's environment: {e}"))?;
    cmd.set_argv(argv);
    let child = cmd.spawn_as_user(&medium).map_err(|e| format!("cannot start the lowered copy: {e}"))?;
    child.wait_for(None).map_err(|e| format!("cannot wait for the lowered copy: {e}"))?;
    child.exit_code().map_err(|e| format!("cannot read the lowered copy's exit code: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_full_admin_token_is_lowered_and_only_once() {
        assert_eq!(plan(false, false), Plan::Run);
        assert_eq!(plan(true, false), Plan::Lower);
        // A lowered copy that still holds a full token never starts a
        // third, and never runs the service.
        assert_eq!(plan(true, true), Plan::Refuse);
        assert_eq!(plan(false, true), Plan::Run);
    }

    #[test]
    fn the_lowered_copy_gets_the_same_arguments_and_the_mark() {
        let argv = lowered_argv(
            OsString::from(r"C:\Program Files\6529 AI\bin\6529-ai.exe"),
            ["--config", r"C:\Program Files\6529 AI\6529-ai.toml"].iter().map(OsString::from),
        );
        assert_eq!(
            argv,
            [
                r"C:\Program Files\6529 AI\bin\6529-ai.exe",
                "--config",
                r"C:\Program Files\6529 AI\6529-ai.toml",
                "--lowered"
            ]
            .iter()
            .map(OsString::from)
            .collect::<Vec<_>>()
        );
    }
}
