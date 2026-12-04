//! The `.deb`'s purge script, `deploy/release/linux/debian/postrm`. The
//! CPU package and the CUDA package share the config, the data folders and
//! the user `ai6529`. Purging the one that was replaced must leave them to
//! the one still installed, and purging the last one deletes them.
//!
//! Each test runs the script with `sh` under `DPKG_ROOT`, a folder of its
//! own in the system's temporary folder, and puts stand-ins for `dpkg-query`, `getent`, `userdel`,
//! `groupdel` and `systemctl` first on `PATH`. The stand-ins record their
//! calls in `calls.log`.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const SHARED: [&str; 4] = ["etc/6529-ai", "var/lib/6529-ai", "var/lib/6529-ai-updater", "var/lib/6529-ai-sandbox"];

fn postrm() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../deploy/release/linux/debian/postrm")
}

fn stub(bin: &Path, name: &str, body: &str) {
    let path = bin.join(name);
    std::fs::write(&path, format!("#!/bin/sh\necho \"{name} $*\" >> \"$CALLS\"\n{body}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn temp_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ai-service-postrm-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Runs `postrm purge` as `package`, with `other_status` as what
/// `dpkg-query` prints for the other package ("" for no record), and a
/// chat's folder in /var/lib/6529-ai-folders when `folder` is set.
/// Returns the test's folder, the calls the stand-ins saw and what the
/// script wrote to standard error. It must write nothing to standard
/// output: once the script sources debconf's confmodule, debconf runs it
/// again with standard output as its pipe, and reads each line there as a
/// command.
fn purge_with(tag: &str, package: &str, other_status: &str, folder: bool) -> (PathBuf, String, String) {
    let dir = temp_dir(tag);
    let root = dir.join("root");
    for d in SHARED {
        std::fs::create_dir_all(root.join(d)).unwrap();
        std::fs::write(root.join(d).join("kept.txt"), "x").unwrap();
    }
    if folder {
        std::fs::create_dir_all(root.join("var/lib/6529-ai-folders/a-chat")).unwrap();
    }
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let query = if other_status.is_empty() {
        "echo \"dpkg-query: no packages found matching $3\" >&2; exit 1".to_string()
    } else {
        format!("printf '%s' '{other_status}'")
    };
    stub(&bin, "dpkg-query", &query);
    stub(&bin, "getent", "exit 0");
    stub(&bin, "userdel", "exit 0");
    stub(&bin, "groupdel", "exit 0");
    stub(&bin, "systemctl", "exit 0");
    let calls = dir.join("calls.log");
    std::fs::write(&calls, "").unwrap();

    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default());
    let out = Command::new("sh")
        .arg(postrm())
        .arg("purge")
        .env("PATH", path)
        .env("DPKG_ROOT", root.as_os_str())
        .env("DPKG_MAINTSCRIPT_PACKAGE", package)
        .env("CALLS", &calls)
        .output()
        .unwrap();
    assert!(out.status.success(), "postrm failed: {}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(String::from_utf8_lossy(&out.stdout), "", "postrm wrote to standard output");
    let seen = std::fs::read_to_string(&calls).unwrap();
    (dir, seen, String::from_utf8_lossy(&out.stderr).into_owned())
}

fn purge(tag: &str, package: &str, other_status: &str) -> (PathBuf, String, String) {
    purge_with(tag, package, other_status, false)
}

fn kept(dir: &Path) -> Vec<bool> {
    SHARED.iter().map(|d| dir.join("root").join(d).join("kept.txt").exists()).collect()
}

#[test]
fn purging_the_replaced_cpu_package_keeps_what_the_cuda_package_uses() {
    let (dir, calls, out) = purge("cpu", "6529-ai", "install ok installed");
    assert_eq!(kept(&dir), [true; 4]);
    assert!(calls.contains("dpkg-query -W -f=${Status} 6529-ai-cuda"), "{calls}");
    assert!(!calls.contains("userdel") && !calls.contains("groupdel"), "{calls}");
    assert!(out.contains("6529-ai-cuda is installed"), "{out}");
}

#[test]
fn purging_the_replaced_cuda_package_keeps_what_the_cpu_package_uses() {
    let (dir, calls, _) = purge("cuda", "6529-ai-cuda", "install ok installed");
    assert_eq!(kept(&dir), [true; 4]);
    assert!(calls.contains("dpkg-query -W -f=${Status} 6529-ai\n"), "{calls}");
    assert!(!calls.contains("userdel"), "{calls}");
}

#[test]
fn a_half_configured_other_package_still_counts_as_installed() {
    let (dir, _, _) = purge("half", "6529-ai", "install ok half-configured");
    assert_eq!(kept(&dir), [true; 4]);
}

#[test]
fn purging_the_last_package_deletes_everything() {
    for (i, status) in ["", "deinstall ok config-files", "unknown ok not-installed"].into_iter().enumerate() {
        let (dir, calls, _) = purge(&format!("last{i}"), "6529-ai", status);
        assert_eq!(kept(&dir), [false; 4], "other package: {status:?}");
        assert!(calls.contains("userdel ai6529") && calls.contains("groupdel ai6529"), "{calls}");
    }
}

/// `apt purge` failed with code 128 while /var/lib/6529-ai-folders held a
/// chat's folder: the script said so on standard output before it sourced
/// debconf's confmodule, and debconf, running it again, read the message
/// as a command. The folder stays, and the message goes to standard error.
#[test]
fn a_purge_that_keeps_a_chats_folder_says_so_on_standard_error() {
    let (dir, calls, err) = purge_with("folders", "6529-ai", "", true);
    assert!(dir.join("root/var/lib/6529-ai-folders/a-chat").is_dir());
    assert!(err.contains("kept /var/lib/6529-ai-folders"), "{err}");
    assert!(!calls.contains("groupdel 6529-ai-folders"), "{calls}");
    let (dir, calls, _) = purge_with("no-folders", "6529-ai", "", false);
    assert!(!dir.join("root/var/lib/6529-ai-folders").exists());
    assert!(calls.contains("groupdel ai6529"), "{calls}");
}
