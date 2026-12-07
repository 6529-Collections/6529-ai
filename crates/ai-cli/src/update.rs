//! `6529-ai-cli update ...` (`docs/updates.md`, section 5.3): the release
//! check and automatic updates, through the running service, in the words
//! the page uses; a list checked offline; and the updater.

use std::path::Path;

use serde_json::{json, Value};

use crate::Api;

/// The view in a few lines: the state's sentence, the lines under it, and
/// the updater's last result.
pub fn text(v: &Value) -> String {
    let mut out = String::new();
    let line = |o: &mut String, s: &str| {
        if !s.is_empty() {
            o.push_str(s);
            o.push('\n');
        }
    };
    if let Some(b) = v["banner"].as_str() {
        if v["headline"].as_str() != Some(b) {
            line(&mut out, b);
        }
    }
    line(&mut out, v["headline"].as_str().unwrap_or(""));
    for d in v["details"].as_array().into_iter().flatten() {
        line(&mut out, d.as_str().unwrap_or(""));
    }
    if let Some(a) = v["auto"].as_object() {
        let details = v["details"].as_array();
        for k in ["refused", "blocked"] {
            if let Some(s) = a.get(k).and_then(Value::as_str) {
                // Once: the details may say it already.
                if !details.is_some_and(|d| d.iter().any(|x| x.as_str() == Some(s))) {
                    line(&mut out, s);
                }
            }
        }
    }
    if let Some(r) = v["result"].as_object() {
        line(&mut out, r.get("line").and_then(Value::as_str).unwrap_or(""));
        if r.get("modelsStarting").and_then(Value::as_bool) == Some(true) {
            line(&mut out, ai_releases::words::MODELS_STARTING);
        }
    }
    if let Some(f) = v["file"].as_object() {
        if v["newer"].as_bool() == Some(true) {
            out.push_str(&format!(
                "File for this computer: {}, {} bytes, SHA-256 {}\n",
                f.get("name").and_then(Value::as_str).unwrap_or(""),
                f.get("size").and_then(Value::as_u64).unwrap_or(0),
                f.get("sha256").and_then(Value::as_str).unwrap_or("")
            ));
        }
    }
    let version = v["current"].as_str().unwrap_or("");
    out.push_str(&format!(
        "This is 6529 AI {version}, on the {} channel. Release list: {}.\n",
        v["channel"].as_str().unwrap_or("-"),
        match (v["sequence"].as_u64(), v["published"].as_str()) {
            (Some(s), Some(p)) => format!("sequence {s}, published {p}"),
            _ => "none held".into(),
        }
    ));
    out
}

/// The line `6529-ai-cli status` adds while something about updates
/// matters: a newer release, an urgent or red state, or a blocked updater.
pub fn status_line(v: &Value) -> Option<String> {
    let matters = v["newer"].as_bool() == Some(true)
        || v["tone"].as_str() != Some("quiet")
        || v["auto"]["blocked"].is_string()
        || v["result"].is_object();
    matters.then(|| format!("Update: {}\n", v["headline"].as_str().unwrap_or("")))
}

/// `update check --feed FILE`: a list and its signature, `FILE.sig`
/// beside it, checked with the keys built into this program, offline: the
/// signature and the post-quantum co-signature (`docs/updates.md`, section
/// 3.5). It passes only a list whose co-signature verifies with this
/// release's key, as the service and the updater take only such a list. A
/// list without one fails too: exit 1.
///
/// # Errors
///
/// A file that can't be read, or a list this release refuses, with why.
pub fn check_feed(file: &Path) -> Result<String, String> {
    check_feed_with(file, ai_releases::TRUSTED)
}

/// [`check_feed`] with the keys of `trust`.
fn check_feed_with(file: &Path, trust: ai_releases::Trust<'_>) -> Result<String, String> {
    let json = std::fs::read(file).map_err(|e| format!("couldn't read {}: {e}", file.display()))?;
    let sig_path = std::path::PathBuf::from(format!("{}.sig", file.display()));
    let sig = std::fs::read(&sig_path).map_err(|e| format!("couldn't read {}: {e}", sig_path.display()))?;
    let feed = ai_releases::verify(&json, &sig, trust).map_err(|e| format!("{} is refused: {e}", file.display()))?;
    let mut out = format!(
        "{}: signed by a key this release trusts; sequence {}, published {}\n",
        file.display(),
        feed.sequence,
        feed.published
    );
    if let Some(m) = &feed.min_supported {
        out.push_str(&format!("  min_supported {m}\n"));
    }
    for u in &feed.unsafe_versions {
        out.push_str(&format!("  unsafe {}: {}\n", u.version, u.reason));
    }
    for r in &feed.releases {
        out.push_str(&format!(
            "  {}, {}{}, {}, commit {}: {} files\n",
            r.version,
            r.channel,
            if r.is_urgent() { ", urgent" } else { "" },
            r.date,
            r.commit,
            r.files.len()
        ));
    }
    out.push_str(&format!("  {}\n", ai_releases::pq::check(&json, trust.pq).words()));
    Ok(out)
}

/// `update check`: the running service checks now.
pub async fn check(api: &Api) -> Result<String, String> {
    Ok(text(&api.call(reqwest::Method::POST, "/ai/v1/update/check", None).await?))
}

/// `update auto [on|off]`.
pub async fn auto(api: &Api, set: Option<bool>) -> Result<String, String> {
    let v = match set {
        Some(on) => api.call(reqwest::Method::POST, "/ai/v1/update/settings", Some(json!({ "auto": on }))).await?,
        None => api.call(reqwest::Method::GET, "/ai/v1/update", None).await?,
    };
    let mut out = String::new();
    if v["install"].is_null() {
        out.push_str(ai_releases::words::BY_HAND_INSTALL);
        out.push('\n');
        return Ok(out);
    }
    let on = v["autoOn"].as_bool() == Some(true) && v["check"].as_bool() == Some(true);
    out.push_str(if on { "Install updates automatically: on. " } else { "Install updates automatically: off. " });
    out.push_str(if on { ai_releases::words::AUTO_ON_WORDS } else { ai_releases::words::AUTO_OFF_WORDS });
    out.push('\n');
    if v["check"].as_bool() == Some(false) {
        out.push_str(ai_releases::words::NEEDS_CHECK);
        out.push('\n');
    }
    out.push_str(&text(&v));
    Ok(out)
}

/// `update now`: Update now.
pub async fn now(api: &Api) -> Result<String, String> {
    let v = api.call(reqwest::Method::POST, "/ai/v1/update/now", None).await?;
    Ok(format!(
        "6529 AI downloads {} now, and the updater installs it as soon as it is checked.\n{}",
        v["latest"].as_str().unwrap_or("the newest release"),
        text(&v)
    ))
}

/// `update check-disk-image FILE`: the Mac updater's own check of a disk
/// image (`docs/updates.md`, section 8.1, step 6).
///
/// # Errors
///
/// Why the updater would refuse it, or that this isn't a Mac.
pub fn check_disk_image(file: &Path) -> Result<String, String> {
    #[cfg(target_os = "macos")]
    return crate::updater::macos::disk_image_check(file)
        .map(|()| format!("{}: Gatekeeper accepts it as Notarized Developer ID\n", file.display()));
    #[cfg(not(target_os = "macos"))]
    {
        let _ = file;
        Err("the disk image check runs on a Mac".into())
    }
}

/// `update install-ready`: one run of the updater on this system.
///
/// # Errors
///
/// What stopped the run.
pub fn install_ready() -> Result<String, String> {
    #[cfg(windows)]
    let sys = crate::updater::windows::Win::open()?;
    #[cfg(target_os = "linux")]
    let sys = crate::updater::linux::Deb::open()?;
    #[cfg(target_os = "macos")]
    let sys = crate::updater::macos::Mac::open()?;
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    return Err("the updater runs on Windows, Linux and macOS".into());
    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    {
        // run() wrote what waits, is blocked or ended to the updater's log.
        Ok(match crate::updater::run(&sys)? {
            crate::updater::Ran::Nothing => "nothing to install\n".into(),
            crate::updater::Ran::Probation => "the release installed last is on probation\n".into(),
            _ => String::new(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `update check --feed` passes a list only when its co-signature
    /// verifies (docs/updates.md, section 3.5): a list without one, with
    /// one that doesn't verify, by another key or that can't be read fails,
    /// exit 1, and says why.
    #[test]
    fn the_offline_check_passes_only_a_co_signed_list() {
        use crate::updater::tests::{cosign, entry_by, feed, test_trust, with_member, SECRET};
        let dir = std::env::temp_dir().join(format!("ai-cli-feed-pq-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("releases.json");
        let check = |json: &[u8]| {
            let sig = ai_keys::ecdsa::sign_prehash(&SECRET, &ai_releases::digest(json)).unwrap();
            let address = ai_keys::ecdsa::address_of_secret(&SECRET).unwrap().to_string();
            std::fs::write(&f, json).unwrap();
            std::fs::write(dir.join("releases.json.sig"), ai_releases::SigFile::new(&address, &sig).to_bytes())
                .unwrap();
            check_feed_with(&f, test_trust())
        };
        let body = feed(10, "0.1.0-rc.3.1", b"rc31", &1_795_000_000).canonical();
        let said = check(&cosign(&body)).unwrap();
        assert!(said.contains("sequence 10"), "{said}");
        assert!(
            said.contains("post-quantum co-signature verified (key 0x1424d792f069405597873acf4f2970d2e8812501)"),
            "{said}"
        );
        let changed = String::from_utf8(cosign(&body)).unwrap().replacen("\"sequence\":10", "\"sequence\":11", 1);
        for (json, why) in [
            (body.clone(), "it carries no post-quantum co-signature, which this release requires"),
            (changed.into_bytes(), "does not verify"),
            (with_member(&body, &entry_by(&[0x77; 32], &body)), "by a key this release does not know"),
            (with_member(&body, ""), "cannot be read"),
        ] {
            let e = check(&json).unwrap_err();
            assert!(e.contains("is refused: ") && e.contains(why), "{e}");
        }
        // The keys built in refuse the test keys' list.
        let co_signed = cosign(&body);
        check(&co_signed).unwrap();
        assert!(check_feed(&f).unwrap_err().contains("is refused"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_view_reads_as_lines() {
        let v = json!({
            "headline": "0.1.0-rc.4 is available.",
            "details": ["Automatic updates are off (Settings)."],
            "current": "0.1.0-rc.3", "channel": "test", "sequence": 9, "published": "2026-11-17T12:00:00Z",
            "newer": true, "tone": "quiet",
            "file": {"name": "x.deb", "size": 3, "sha256": "ab"},
            "result": {"line": "Updated to 0.1.0-rc.3.", "modelsStarting": true}
        });
        let t = text(&v);
        assert!(t.starts_with("0.1.0-rc.4 is available.\nAutomatic updates are off (Settings).\nUpdated to 0.1.0-rc.3.\nModels are starting.\n"), "{t}");
        assert!(t.contains("File for this computer: x.deb, 3 bytes, SHA-256 ab"));
        assert!(t.ends_with("This is 6529 AI 0.1.0-rc.3, on the test channel. Release list: sequence 9, published 2026-11-17T12:00:00Z.\n"));
        assert_eq!(status_line(&v).unwrap(), "Update: 0.1.0-rc.4 is available.\n");
        assert_eq!(status_line(&json!({"newer": false, "tone": "quiet"})), None);
        // A refusal the details already say comes once.
        let back = "6529 AI went back from 0.1.0-rc.4, so it doesn't install it by itself.";
        let v = json!({"headline": "0.1.0-rc.4 is available.", "details": [back], "auto": {"refused": back}});
        assert_eq!(text(&v).matches(back).count(), 1);
    }

    #[test]
    fn a_list_offline_is_checked_with_the_built_in_keys() {
        let dir = std::env::temp_dir().join(format!("ai-cli-feed-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("releases.json");
        std::fs::write(&f, b"{\"format\":1}").unwrap();
        std::fs::write(
            dir.join("releases.json.sig"),
            b"{\"format\":1,\"algorithm\":\"ecdsa-secp256k1-sha256\",\"key\":\"0x00\",\"signature\":\"0x00\"}",
        )
        .unwrap();
        let e = check_feed(&f).unwrap_err();
        assert!(e.contains("is refused"), "{e}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
