use super::{agent_loaded, exchange, kept_app, replace_app, stop_for_swap, Mac, Sys};
use std::path::{Path, PathBuf};
use std::process::Command;

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let output = Command::new("/usr/bin/mktemp").args(["-d", "-t", "ai-updater"]).output().unwrap();
        assert!(output.status.success());
        Self(String::from_utf8(output.stdout).unwrap().trim().into())
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

fn bundle(root: &Path, name: &str, label: &str) -> PathBuf {
    let app = root.join(name).join("6529 AI.app");
    std::fs::create_dir_all(&app).unwrap();
    std::fs::write(app.join("label"), label).unwrap();
    app
}

fn label(app: &Path) -> String {
    std::fs::read_to_string(app.join("label")).unwrap()
}

#[test]
fn only_a_confirmed_stop_allows_an_exchange() {
    assert_eq!(agent_loaded(Some(113)), Ok(false));
    assert_eq!(agent_loaded(Some(0)), Ok(true));
    assert!(agent_loaded(Some(1)).is_err());
    assert!(agent_loaded(None).is_err());
    let mut waits = 0;
    assert!(stop_for_swap(false, || Ok(true), || Ok(()), || panic!(), || waits += 1).is_err());
    assert_eq!(waits, 60);
    for stopped in [false, true] {
        assert!(stop_for_swap(stopped, || Ok(stopped), || panic!(), || panic!(), || panic!()).is_err());
    }
    assert!(stop_for_swap(true, || Ok(false), || panic!(), || panic!(), || panic!()).is_ok());
    let mut states = [Some(0), Some(0), Some(113)].into_iter();
    stop_for_swap(false, || agent_loaded(states.next().unwrap()), || Ok(()), || panic!(), || {}).unwrap();
}

#[test]
fn a_failed_probe_reloads_the_service_only_after_a_successful_bootout() {
    assert!(stop_for_swap(false, || agent_loaded(None), || panic!(), || panic!(), || panic!()).is_err());
    assert!(stop_for_swap(false, || Ok(true), || Err("busy".into()), || panic!(), || panic!()).is_err());
    for (probe, fail_restore) in [(None, false), (Some(0), true)] {
        let mut states = [Some(0), probe, None].into_iter();
        let mut restores = 0;
        let error = stop_for_swap(
            false,
            || agent_loaded(states.next().unwrap()),
            || Ok(()),
            || {
                restores += 1;
                if fail_restore {
                    return Err("bootstrap failed".into());
                }
                Ok(())
            },
            || {},
        )
        .unwrap_err();
        assert_eq!(restores, 1);
        assert!(error.contains("couldn't confirm"));
        assert_eq!(error.contains("bootstrap failed"), fail_restore);
    }
}

#[test]
fn the_exchange_leaves_a_usable_previous_app() {
    let scratch = Scratch::new();
    let live = bundle(&scratch.0, "installed", "old");
    let next = bundle(&scratch.0, "copying", "next");
    let slot = bundle(&scratch.0, "previous", "older");
    replace_app(&live, &next, &slot).unwrap();
    assert_eq!(label(&live), "next");
    assert_eq!(label(&slot), "old");
    assert_eq!(label(&next), "older");
    exchange(&slot, &live).unwrap();
    assert_eq!(label(&live), "old");
    assert_eq!(label(&slot), "next");
    assert!(replace_app(&scratch.0.join("missing"), &next, &slot).is_err());
    assert_eq!(label(&slot), "next");
    assert_eq!(label(&next), "older");
    assert!(replace_app(&live, &next, &scratch.0.join("missing/app")).is_err());
    assert_eq!(label(&live), "old");
}

#[test]
fn an_interrupted_legacy_update_checks_each_copy_before_recovery() {
    for name in ["new", "back"] {
        let scratch = Scratch::new();
        bundle(&scratch.0, "previous", "wrong");
        let legacy = bundle(&scratch.0, name, "old");
        for _ in 0..2 {
            let found =
                kept_app(&scratch.0, |app| if label(app) == "old" { Ok(()) } else { Err("wrong version".into()) });
            assert_eq!(found.unwrap(), legacy);
        }
        assert!(kept_app(&scratch.0, |_| Err("refused".into())).is_err());
    }
}

fn version(app: &Path, expected: &str) {
    assert!(Command::new("/usr/bin/codesign")
        .args(["--verify", "--deep", "--strict"])
        .arg(app)
        .status()
        .unwrap()
        .success());
    let output = Command::new(app.join("Contents/Resources/6529-ai/bin/6529-ai")).arg("--version").output().unwrap();
    assert!(output.status.success());
    assert_eq!(String::from_utf8(output.stdout).unwrap().trim(), format!("6529-ai {expected}"));
}

fn test_mac(root: &Path, live: &Path) -> Mac {
    Mac {
        dir: root.join("updater"),
        update: root.join("update"),
        app: live.into(),
        data: root.join("synthetic data"),
        home: root.into(),
        team: "test".into(),
        start: std::time::Instant::now(),
        log: std::sync::Mutex::new(None),
    }
}

#[test]
fn restoring_the_config_leaves_a_custom_data_folder_untouched() {
    let scratch = Scratch::new();
    let mac = test_mac(&scratch.0, &scratch.0.join("installed.app"));
    std::fs::create_dir_all(mac.config().parent().unwrap()).unwrap();
    std::fs::create_dir_all(&mac.data).unwrap();
    let original = format!("data_dir = {:?}\n[update]\nauto = false\n", mac.data);
    std::fs::write(mac.config(), &original).unwrap();
    assert!(!mac.config_update().unwrap().auto);
    let user_backup = mac.data.join("6529-ai.toml.back");
    std::fs::write(&user_backup, "keep").unwrap();
    let saved = scratch.0.join("saved");
    assert!(mac.keep_config(&saved).unwrap());
    std::fs::write(mac.config(), "changed").unwrap();
    mac.restore_config(&saved).unwrap();
    assert_eq!(std::fs::read_to_string(mac.config()).unwrap(), original);
    assert_eq!(std::fs::read_to_string(user_backup).unwrap(), "keep");
}

fn cancelled_stage(root: &Path, live: &Path) {
    let mac = test_mac(root, live);
    let image = root.join("0.0.902/dist/6529-ai-0.0.902-macos-arm64.dmg");
    for folder in ["previous", "new", "back"] {
        bundle(&mac.update, folder, folder);
    }
    bundle(&mac.update, "copying", "stale");
    for _ in 0..2 {
        let staged = mac.stage_package(&image).unwrap().unwrap();
        assert_eq!(staged.0, mac.update.join("copying/6529 AI.app"));
        assert!(staged.0.join("Contents/Resources/6529-ai/bin/6529-ai").is_file());
        assert!(mac.check_app(&staged.0, "0.0.902").is_err());
        drop(staged);
        assert!(!mac.update.join("copying/6529 AI.app").exists());
        for folder in ["previous", "new", "back"] {
            assert_eq!(label(&mac.update.join(folder).join("6529 AI.app")), folder);
        }
        version(live, "0.0.901");
    }
    println!("Two cancelled copies preserved the installed app and all three recovery locations.");
}

// Only the disposable CI runner has this plist. It prints the version
// from the installed service, then stays alive until launchctl stops it.
fn check_launch_agent(root: &Path, live: &Path, expected: &str) {
    use rustix::process::{test_kill_process, Pid};
    use std::time::{Duration, Instant};

    assert_eq!(std::env::var("RUNNER_ENVIRONMENT").unwrap(), "github-hosted");
    let id = std::env::var("AI_TEST_AGENT_ID").unwrap();
    assert!(id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()));
    let label = format!("io.6529.ai.qualification.{id}");
    let mac = test_mac(root, live);
    let output = root.join("agent-output");
    assert!(!output.exists());
    mac.stop_agent(&label, true).unwrap();
    mac.start_agent(&label);
    let until = Instant::now() + Duration::from_secs(20);
    let pid = loop {
        let text = std::fs::read_to_string(&output).unwrap_or_default();
        if let [version, pid] = text.lines().collect::<Vec<_>>()[..] {
            assert_eq!(version, format!("6529-ai {expected}"));
            break Pid::from_raw(pid.parse().unwrap()).unwrap();
        }
        assert!(Instant::now() < until, "no response from LaunchAgent running {expected}");
        std::thread::sleep(Duration::from_millis(100));
    };
    test_kill_process(pid).unwrap();
    assert!(mac.stop_agent(&label, true).is_err());
    test_kill_process(pid).unwrap();
    mac.stop_agent(&label, false).unwrap();
    assert_eq!(super::service_loaded(&label), Ok(false));
    let until = Instant::now() + Duration::from_secs(10);
    while test_kill_process(pid) != Err(rustix::io::Errno::SRCH) {
        assert!(Instant::now() < until, "the LaunchAgent process survived bootout");
        std::thread::sleep(Duration::from_millis(100));
    }
    std::fs::remove_file(output).unwrap();
    println!("The isolated LaunchAgent ran {expected} and stopped.");
}

#[test]
#[ignore = "requires the disposable disk images from deploy/release/qualify_macos.py"]
fn packages() {
    let root = PathBuf::from(std::env::var_os("AI_TEST_BUNDLES").unwrap());
    let fixture = |name: &str| root.join(name).join("6529 AI.app");
    let live = fixture("0.0.901");
    let slot = fixture("previous");
    std::fs::create_dir(slot.parent().unwrap()).unwrap();
    version(&live, "0.0.901");
    cancelled_stage(&root, &live);
    check_launch_agent(&root, &live, "0.0.901");
    let mut from = "0.0.901";
    for next in ["0.0.902", "0.0.905"] {
        let candidate = fixture(next);
        version(&candidate, next);
        replace_app(&live, &candidate, &slot).unwrap();
        version(&live, next);
        version(&slot, from);
        exchange(&slot, &live).unwrap();
        version(&live, from);
        version(&slot, next);
        exchange(&slot, &live).unwrap();
        version(&live, next);
        check_launch_agent(&root, &live, next);
        println!("Restored {from} and launched the service binary for {next} again.");
        from = next;
    }
}
