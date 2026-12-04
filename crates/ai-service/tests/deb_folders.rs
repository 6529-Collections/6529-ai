//! The place for chats' folders on Linux: `deploy/release/linux/folders.sh`,
//! which `setup.sh` runs at each install, and the purge in
//! `deploy/release/linux/debian/postrm`.
//!
//! Each test runs the script with `sh` under a folder of its own in the
//! system's temporary folder, `FOLDERS_ROOT` or `DPKG_ROOT`, and puts
//! stand-ins for `getent`, `groupadd`, `groupdel`, `usermod`, `userdel`,
//! `id`, `chown`, `dpkg-query` and `systemctl` first on `PATH`. The
//! stand-ins record their calls in `calls.log`.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

fn script(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../deploy/release/linux").join(rel)
}

fn stub(bin: &Path, name: &str, body: &str) {
    let path = bin.join(name);
    std::fs::write(&path, format!("#!/bin/sh\necho \"{name} $*\" >> \"$CALLS\"\n{body}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn temp_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ai-service-folders-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// What a stand-in system holds: whether the group exists, the groups
/// `id -nG` lists for the user who ran sudo, and whether `setfacl` is
/// there. Without it, `PATH` holds the stand-ins and the system's own
/// `mkdir`, `chmod`, `tr` and `grep` alone.
struct System {
    group_exists: bool,
    user_groups: &'static str,
    setfacl: bool,
}

/// Runs folders.sh with `sudo_user` as SUDO_USER. Returns the test's
/// folder, the calls and the output.
fn run_folders(tag: &str, sys: System, sudo_user: Option<&str>) -> (PathBuf, String, String) {
    let dir = temp_dir(tag);
    let root = dir.join("root");
    std::fs::create_dir_all(&root).unwrap();
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let group = if sys.group_exists { "exit 0" } else { "[ \"$1\" = group ] && exit 2; exit 0" };
    stub(&bin, "getent", group);
    stub(&bin, "groupadd", "exit 0");
    stub(&bin, "usermod", "exit 0");
    stub(&bin, "chown", "exit 0");
    let groups = sys.user_groups;
    stub(&bin, "id", &format!("[ \"$1\" = -nG ] && echo '{groups}'; [ \"$1\" = nobody-here ] && exit 1; exit 0"));
    let calls = dir.join("calls.log");
    std::fs::write(&calls, "").unwrap();
    let path = if sys.setfacl {
        stub(&bin, "setfacl", "exit 0");
        format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default())
    } else {
        for tool in ["mkdir", "chmod", "tr", "grep"] {
            let real = ["/usr/bin", "/bin"].iter().map(|d| Path::new(d).join(tool)).find(|p| p.is_file()).unwrap();
            std::os::unix::fs::symlink(real, bin.join(tool)).unwrap();
        }
        bin.display().to_string()
    };
    let mut cmd = Command::new("/bin/sh");
    cmd.arg(script("folders.sh")).env("PATH", path).env("FOLDERS_ROOT", root.as_os_str()).env("CALLS", &calls);
    match sudo_user {
        Some(u) => cmd.env("SUDO_USER", u),
        None => cmd.env_remove("SUDO_USER"),
    };
    let out = cmd.output().unwrap();
    assert!(out.status.success(), "folders.sh failed: {}", String::from_utf8_lossy(&out.stderr));
    let seen = std::fs::read_to_string(&calls).unwrap();
    (dir, seen, String::from_utf8_lossy(&out.stdout).into_owned())
}

fn place(dir: &Path) -> PathBuf {
    dir.join("root/var/lib/6529-ai-folders")
}

#[test]
fn the_place_is_made_for_its_own_group_setgid_2770_and_the_service_joins_it() {
    let (dir, calls, out) = run_folders("fresh", System { group_exists: false, user_groups: "", setfacl: true }, None);
    let meta = std::fs::metadata(place(&dir)).unwrap();
    assert!(meta.is_dir());
    assert_eq!(meta.permissions().mode() & 0o7777, 0o2770);
    assert!(calls.contains("groupadd --system 6529-ai-folders"), "{calls}");
    assert!(calls.contains("usermod -a -G 6529-ai-folders ai6529"), "{calls}");
    assert!(calls.contains(&format!("chown root:6529-ai-folders {}", place(&dir).display())), "{calls}");
    assert!(!calls.contains(" ai6529 6529"), "nobody joins the group ai6529: {calls}");
    let acl =
        format!("setfacl -m g:6529-ai-folders:rwx -m d:g:6529-ai-folders:rwx -m d:m::rwx {}", place(&dir).display());
    assert!(calls.contains(&acl), "the group writes what anyone makes there: {calls}");
    assert!(out.contains("made the group 6529-ai-folders"), "{out}");
}

#[test]
fn without_setfacl_the_place_is_made_and_the_install_says_how_to_add_it() {
    let (dir, calls, out) =
        run_folders("no-acl", System { group_exists: false, user_groups: "", setfacl: false }, None);
    assert_eq!(std::fs::metadata(place(&dir)).unwrap().permissions().mode() & 0o7777, 0o2770);
    assert!(calls.contains("usermod -a -G 6529-ai-folders ai6529"), "{calls}");
    assert!(!calls.contains("setfacl"), "{calls}");
    assert!(out.contains("setfacl is missing: it comes with the acl package."), "{out}");
    assert!(out.contains("sudo apt install acl && sudo /opt/6529-ai/share/folders.sh"), "{out}");
}

#[test]
fn the_user_who_ran_sudo_joins_the_group_and_is_told_when_it_counts() {
    let (_, calls, out) =
        run_folders("sudo", System { group_exists: true, user_groups: "alice adm sudo", setfacl: true }, Some("alice"));
    assert!(!calls.contains("groupadd"), "{calls}");
    assert!(calls.contains("usermod -a -G 6529-ai-folders alice"), "{calls}");
    assert!(out.contains("added alice to the group 6529-ai-folders"), "{out}");
    assert!(out.contains("counts from alice's next login"), "{out}");
    assert!(!calls.contains("-G ai6529"), "the user never joins the group ai6529: {calls}");
}

#[test]
fn root_a_member_already_and_an_unknown_user_are_left_as_they_are() {
    for (tag, user, groups) in [
        ("root", Some("root"), "root"),
        ("member", Some("bob"), "bob 6529-ai-folders"),
        ("unknown", Some("nobody-here"), ""),
        ("none", None, ""),
    ] {
        let (dir, calls, out) =
            run_folders(tag, System { group_exists: true, user_groups: groups, setfacl: true }, user);
        let added: Vec<&str> = calls.lines().filter(|l| l.starts_with("usermod")).collect();
        assert_eq!(added, ["usermod -a -G 6529-ai-folders ai6529"], "{tag}: {calls}");
        assert!(!out.contains("added"), "{tag}: {out}");
        assert_eq!(std::fs::metadata(place(&dir)).unwrap().permissions().mode() & 0o7777, 0o2770, "{tag}");
    }
}

#[test]
fn an_upgrade_keeps_what_the_place_holds_and_sets_its_mode_again() {
    let (dir, _, _) = run_folders("upgrade", System { group_exists: true, user_groups: "", setfacl: true }, None);
    std::fs::write(place(&dir).join("notes.txt"), "kept").unwrap();
    std::fs::set_permissions(place(&dir), std::fs::Permissions::from_mode(0o755)).unwrap();
    // Run again over the same root.
    let bin = dir.join("bin");
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default());
    let out = Command::new("sh")
        .arg(script("folders.sh"))
        .env("PATH", path)
        .env("FOLDERS_ROOT", dir.join("root").as_os_str())
        .env("CALLS", dir.join("calls.log"))
        .env_remove("SUDO_USER")
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(std::fs::read_to_string(place(&dir).join("notes.txt")).unwrap(), "kept");
    assert_eq!(std::fs::metadata(place(&dir)).unwrap().permissions().mode() & 0o7777, 0o2770);
}

/// Runs `postrm purge` with the place holding `files`, and the other
/// package `other_status`.
fn purge(tag: &str, files: &[&str], other_status: &str) -> (PathBuf, String, String) {
    let dir = temp_dir(tag);
    let root = dir.join("root");
    let folders = root.join("var/lib/6529-ai-folders");
    std::fs::create_dir_all(&folders).unwrap();
    for f in files {
        std::fs::write(folders.join(f), "x").unwrap();
    }
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let query = if other_status.is_empty() { "exit 1".to_string() } else { format!("printf '%s' '{other_status}'") };
    stub(&bin, "dpkg-query", &query);
    stub(&bin, "getent", "exit 0");
    stub(&bin, "userdel", "exit 0");
    stub(&bin, "groupdel", "exit 0");
    stub(&bin, "systemctl", "exit 0");
    let calls = dir.join("calls.log");
    std::fs::write(&calls, "").unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default());
    let out = Command::new("sh")
        .arg(script("debian/postrm"))
        .arg("purge")
        .env("PATH", path)
        .env("DPKG_ROOT", root.as_os_str())
        .env("DPKG_MAINTSCRIPT_PACKAGE", "6529-ai")
        .env("CALLS", &calls)
        .output()
        .unwrap();
    assert!(out.status.success(), "postrm failed: {}", String::from_utf8_lossy(&out.stderr));
    // debconf reads postrm's standard output as commands once the script
    // sources its confmodule: every message goes to standard error.
    assert_eq!(String::from_utf8_lossy(&out.stdout), "", "postrm wrote to standard output");
    (dir, std::fs::read_to_string(&calls).unwrap(), String::from_utf8_lossy(&out.stderr).into_owned())
}

#[test]
fn purge_deletes_an_empty_place_and_its_group() {
    let (dir, calls, out) = purge("purge-empty", &[], "");
    assert!(!place(&dir).exists());
    assert!(calls.contains("groupdel 6529-ai-folders"), "{calls}");
    assert!(!out.contains("kept /var/lib/6529-ai-folders"), "{out}");
}

#[test]
fn purge_keeps_a_place_that_holds_files_and_says_so() {
    let (dir, calls, out) = purge("purge-full", &["notes.txt"], "");
    assert!(place(&dir).join("notes.txt").exists());
    assert!(!calls.contains("groupdel 6529-ai-folders"), "the files keep their group: {calls}");
    assert!(out.contains("kept /var/lib/6529-ai-folders, which still holds chats' folders"), "{out}");
}

#[test]
fn purging_a_replaced_package_leaves_the_place_to_the_one_installed() {
    let (dir, calls, _) = purge("purge-shared", &[], "install ok installed");
    assert!(place(&dir).exists());
    assert!(!calls.contains("groupdel"), "{calls}");
}
