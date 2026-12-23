//! The update view: what the list says, where automatic updates are, and
//! the words the page and the command line show (`docs/updates.md`,
//! sections 5 and 6, in the 6529 release standard's U1 to U15).

use ai_api::update::{AutoView, FileView, ProgressView, ResultView, UpdateView, WhatsNewView};
use ai_releases::records::{GapKind, Install, Outcome, UpdaterResult, UpdaterStatus, STALE_SECS};
use ai_releases::words::{self, Label, ReadyWhen};
use ai_releases::{assess, Assessment, Build, Feed};

use super::download::Dl;
use super::store::{AutoRecord, SeenRecord};
use super::Updates;

/// Everything the view is made of, gathered at one moment.
pub struct Snapshot {
    pub now: u64,
    pub version: String,
    pub channel: Option<String>,
    pub feed: Option<Feed>,
    pub checked: Option<u64>,
    pub error: Option<String>,
    pub check: bool,
    pub auto: bool,
    pub transport: String,
    pub install: Option<Install>,
    pub blocked: Option<String>,
    pub file_name: Option<String>,
    pub dl: Dl,
    pub auto_rec: Option<AutoRecord>,
    pub ready_version: Option<String>,
    pub status: Option<UpdaterStatus>,
    pub result: Option<UpdaterResult>,
    pub seen: SeenRecord,
    pub notes: Option<String>,
    pub whats_new_notes: Option<String>,
    pub uptime: u64,
    pub gap: GapKind,
    pub models_starting: bool,
    pub test_feed: bool,
    /// Update now was asked, and its download hasn't ended.
    pub now_asked: bool,
}

/// The view of `u` now.
pub fn compose(u: &Updates) -> UpdateView {
    render(&snapshot(u))
}

/// Gathers the snapshot.
pub fn snapshot(u: &Updates) -> Snapshot {
    let (check, auto) = u.switches();
    let (status, result) = u.updater_files();
    let gap = u.gap_now();
    let st = u.lock();
    let feed = st.held.as_ref().map(|h| h.feed.clone());
    let latest = feed.as_ref().and_then(|f| assess(f, &u.build()).latest.map(|r| r.version));
    // A finished download can have disappeared or belonged to another
    // package. Check the current target against both the record and file.
    let target = u.target_for(&st).map(|(t, _)| t);
    let ready = target.as_ref().and_then(|t| u.ready_for(t));
    Snapshot {
        now: super::now_unix(),
        version: u.version.clone(),
        channel: u.cfg.channel.clone(),
        checked: st.checked,
        error: st.settings.err().map(String::from).or_else(|| st.error.clone()),
        check,
        auto,
        transport: u.client.route().name().to_string(),
        install: u.here.install,
        blocked: u.here.blocked.clone(),
        file_name: latest.as_deref().and_then(|v| u.here.file_name(v)),
        notes: latest.as_ref().and_then(|v| st.notes.get(v).cloned()),
        whats_new_notes: st.notes.get(&u.version).cloned(),
        feed,
        dl: st.dl.clone(),
        auto_rec: st.auto.clone(),
        ready_version: ready.map(|r| r.version),
        status,
        result,
        seen: st.seen.clone(),
        uptime: u.uptime(),
        gap: gap.gap,
        models_starting: gap.models.iter().any(|m| matches!(m.state.as_str(), "preparing" | "starting" | "restarting")),
        test_feed: ai_releases::TEST_FEED,
        now_asked: target.is_some() && st.now_asked == target,
    }
}

const LEAVES: &str = "To check for updates, 6529 AI fetches 6529's signed release list from 6529.io once an hour, \
                      through Tor unless the network's transport is direct. With automatic updates on, \
                      it downloads this computer's file of the newest release the same way, and on \
                      Windows and Linux also this release's own package, once, for going back. Nothing else leaves \
                      this computer for updates.";

/// How the release reaches this computer from here on.
enum Path {
    /// Automatic updates install it.
    Auto,
    /// The user put a release back by hand. Only an explicit request can replace it.
    OnRequest(String),
    /// You install it: why, if a reason applies.
    ByHand(Option<String>),
}

/// The view, from a snapshot.
pub fn render(s: &Snapshot) -> UpdateView {
    let mut v = release_view(s);
    // Windows can run the new service before the restart finishes the
    // install. The same applies when the previous release is coming back.
    let restart = s
        .status
        .as_ref()
        .filter(|st| {
            s.install == Some(Install::Windows)
                && st.phase == "installing"
                && s.now.checked_sub(st.at_unix).is_some_and(|age| age < 3600)
        })
        .and_then(|st| st.needs.as_deref());
    if let Some(line) = restart {
        v.headline = match &v.unsafe_reason {
            Some(reason) => words::unsafe_release(&s.version, reason, line),
            None => line.to_string(),
        };
        v.tone = "red".into();
        v.label = Some(Label::NeedsYou.text().into());
        v.banner = Some(v.headline.clone());
        v.buttons.retain(|b| b == "Check now");
        v.auto = Some(AutoView { state: "INSTALLING".into(), ..Default::default() });
    }
    v
}

fn release_view(s: &Snapshot) -> UpdateView {
    let mut v = UpdateView {
        state: "UNKNOWN".into(),
        current: s.version.clone(),
        channel: s.channel.clone().unwrap_or_default(),
        download_page: ai_releases::DOWNLOAD_PAGE.into(),
        check: s.check,
        auto_on: s.auto,
        transport: s.transport.clone(),
        install: s.install.map(|i| i.as_str().to_string()),
        test_feed: s.test_feed,
        tone: "quiet".into(),
        error: s.error.clone(),
        checked_unix: s.checked,
        leaves: LEAVES.into(),
        ..Default::default()
    };
    v.result = result_view(s);
    v.whats_new = s.seen.whats_new.as_ref().filter(|w| **w == s.version).map(|w| WhatsNewView {
        version: w.clone(),
        notes: s
            .whats_new_notes
            .clone()
            .or_else(|| s.feed.as_ref().and_then(|f| f.release(w)).map(|r| r.notes.clone()))
            .unwrap_or_default(),
        full: s.whats_new_notes.is_some(),
        url: format!("https://6529.io/ai/releases#{w}"),
    });
    if s.check {
        v.buttons.push("Check now".into());
    }
    let Some(feed) = &s.feed else {
        v.channel =
            ai_releases::assess::channel_of(None, &Build { version: &s.version, channel: s.channel.as_deref() });
        match &s.error {
            Some(e) => {
                v.headline = words::couldnt_check(e);
                if s.check {
                    v.buttons = vec!["Try again".into()];
                }
            }
            None => v.headline = words::NOT_CHECKED.into(),
        }
        if !s.check {
            v.details.push(words::CHECK_OFF.into());
        }
        return v;
    };
    let a = assess(feed, &Build { version: &s.version, channel: s.channel.as_deref() });
    v.channel = a.channel.clone();
    v.state = a.verdict().as_str().into();
    v.sequence = Some(feed.sequence);
    v.published = Some(feed.published.clone());
    v.download_page = feed.download_page().into();
    v.newer = a.newer;
    v.urgent = a.is_urgent();
    v.unsafe_reason = a.unsafe_reason.clone();
    v.deadline_unix = a.deadline_unix;
    v.deadline_reason = a.deadline_unix.and(feed.deadline_reason.clone());
    v.reason = a.urgent.as_ref().and_then(|u| u.reason.clone());
    if let Some(l) = &a.latest {
        v.latest = Some(l.version.clone());
        v.date = Some(l.date.clone());
        v.notes = Some(l.notes.clone());
        v.notes_full = s.notes.clone();
        v.notes_url = Some(l.notes_url.clone().unwrap_or_else(|| format!("https://6529.io/ai/releases#{}", l.version)));
        v.file = s.file_name.as_deref().and_then(|n| l.file(n)).map(|f| FileView {
            name: f.name.clone(),
            size: f.size,
            sha256: f.sha256.clone(),
        });
    }
    let stale = s.now.saturating_sub(feed.published_unix()) > STALE_SECS;
    let unavailable = a.latest.as_ref().filter(|l| a.newer && !ai_releases::may_install(feed, &l.version));
    let path = if unavailable.is_some() {
        v.file = None;
        Path::ByHand(None)
    } else {
        path_of(s, feed, &a)
    };
    v.auto = s.install.map(|_| auto_view(s, &a, &path));
    if let Some(err) = &s.error {
        // The held list still speaks; the failure is a quiet line.
        v.details.push(words::couldnt_check(err));
    }
    let request = matches!(path, Path::OnRequest(_));
    if request {
        v.buttons.push("Update now".into());
    }
    if let Some(reason) = &a.unsafe_reason {
        let step = match (&path, &a.latest) {
            _ if unavailable.is_some() => words::unsafe_step_wait(),
            (Path::Auto, Some(l)) if a.newer => {
                auto_lines(s, &a, &l.version, &mut v);
                std::mem::take(&mut v.headline)
            }
            (_, Some(l)) if a.newer => words::unsafe_step_install(&l.version, request),
            _ => words::unsafe_step_wait(),
        };
        v.headline = words::unsafe_release(&s.version, reason, &step);
        v.tone = "red".into();
        v.label = Some(Label::NeedsYou.text().into());
        v.banner = Some(v.headline.clone());
    } else if let Some(l) = unavailable {
        v.headline = format!("Don't install {}. Wait for a supported release.", l.version);
        v.tone = "red".into();
        v.label = Some(Label::NeedsYou.text().into());
        v.banner = Some(v.headline.clone());
    } else if !a.newer {
        if stale {
            v.headline = words::couldnt_check(words::LIST_OUT_OF_DATE);
        } else {
            v.headline = words::up_to_date(s.checked.unwrap_or_else(|| feed.published_unix()), s.now);
            v.label = Some(Label::UpToDate.text().into());
        }
    } else {
        let l = a.latest.as_ref().map(|l| l.version.clone()).unwrap_or_default();
        match &path {
            Path::Auto => auto_lines(s, &a, &l, &mut v),
            Path::ByHand(_) | Path::OnRequest(_) => {
                if a.is_urgent() {
                    v.headline = words::urgent(&l, v.reason.as_deref(), a.deadline_unix);
                    v.tone = "red".into();
                    v.label = Some(Label::UrgentUpdate.text().into());
                    v.banner = Some(v.headline.clone());
                } else {
                    v.headline = words::available(&l);
                    v.label = Some(Label::UpdateAvailable.text().into());
                    if let Some(d) = a.deadline_unix {
                        v.details.push(format!("Install it before {}.", ai_releases::time::date_time(d)));
                        if s.now >= d || d.saturating_sub(s.now) <= 11 * 86_400 {
                            v.tone = "red".into();
                            v.banner =
                                Some(format!("{} {}", v.headline, v.details.last().cloned().unwrap_or_default()));
                        }
                    }
                }
            }
        }
    }
    if let Path::ByHand(Some(why)) | Path::OnRequest(why) = path {
        v.details.push(why);
    }
    if s.install.is_none() && unavailable.is_none() {
        v.details.push(words::BY_HAND_INSTALL.into());
    } else if !s.auto {
        v.details.push(words::AUTO_OFF.into());
    }
    if !s.check {
        v.details.push(words::CHECK_OFF.into());
    }
    v
}

/// Whether automatic updates bring the latest release, or why not.
fn path_of(s: &Snapshot, feed: &Feed, a: &Assessment) -> Path {
    let Some(l) = a.latest.as_ref().filter(|_| a.newer) else { return Path::ByHand(None) };
    if s.install.is_none() {
        return Path::ByHand(None);
    }
    if !(s.check && s.auto) {
        return Path::ByHand(None);
    }
    let status = s.status.as_ref();
    if let Some(b) = s.blocked.as_deref().or_else(|| status.and_then(|st| super::blocked_reason(st, s.now))) {
        return Path::ByHand(Some(words::cant_install(b)));
    }
    if let Some(why) = ai_releases::records::list_time_error(feed.published_unix(), s.now) {
        return Path::ByHand(Some(words::cant_install(why)));
    }
    let Some(file) = s.file_name.as_deref().and_then(|n| l.file(n)) else {
        return Path::ByHand(Some(words::no_file(&l.version)));
    };
    if let Some(r) = status.and_then(|st| st.refused.as_ref()) {
        let same_file = r.version == l.version && r.sha256.as_deref().is_none_or(|h| file.sha256 == h);
        if same_file || r.outcome == Outcome::Reinstalled {
            let why = words::refused(r.outcome, &l.version);
            return match r.outcome {
                Outcome::ByHand | Outcome::Reinstalled if s.now_asked => Path::Auto,
                Outcome::ByHand | Outcome::Reinstalled => Path::OnRequest(why),
                _ => Path::ByHand(Some(why)),
            };
        }
    }
    Path::Auto
}

/// The lines while automatic updates bring release `l`.
fn auto_lines(s: &Snapshot, a: &Assessment, l: &str, v: &mut UpdateView) {
    let status = s.status.as_ref();
    let phase = status.map(|st| st.phase.as_str()).unwrap_or("idle");
    let installing_this = status.and_then(|st| st.to.as_deref()) == Some(l);
    v.label = Some(Label::Updating.text().into());
    if let Some(n) = status.and_then(|st| st.needs.clone()) {
        v.headline = n;
        v.tone = "red".into();
        v.label = Some(Label::NeedsYou.text().into());
        v.banner = Some(v.headline.clone());
        // A package the system lacks: once it is added, Update now
        // installs. A restart Windows needs comes while installing.
        if phase == "idle" {
            v.buttons.push("Update now".into());
        }
    } else if installing_this && phase == "installing" {
        v.headline = words::installing(l);
    } else if installing_this && phase == "watching" {
        v.headline = words::checking(l);
    } else if s.ready_version.as_deref() == Some(l) && !s.now_asked {
        let silent = status.is_none_or(|st| s.now.saturating_sub(st.at_unix) > 3600) && s.uptime > 3600;
        if silent {
            v.headline =
                format!("{} {}", words::restart_to_install(s.install == Some(Install::Mac)), words::UPDATER_SILENT);
            v.tone = "red".into();
            v.label = Some(Label::NeedsYou.text().into());
            v.banner = Some(v.headline.clone());
        } else {
            let when = match status.and_then(|st| st.waiting_for.clone()) {
                Some(w) => ReadyWhen::Updater(w),
                None if ai_releases::records::in_vote_window(s.now) => ReadyWhen::VoteWindow,
                None if s.gap == GapKind::Safe || a.is_urgent() && s.gap == GapKind::Idle => ReadyWhen::Soon,
                None => ReadyWhen::Gap,
            };
            v.headline = words::ready(l, &when);
            if !v.buttons.iter().any(|b| b == "Install now") {
                v.buttons.push("Install now".into());
            }
        }
    } else if let Dl::Downloading { version, done, size, eta_unix, .. } = &s.dl {
        let left = eta_unix.map(|e| e.saturating_sub(s.now).div_ceil(60));
        v.headline = words::downloading(version, *done, *size, left);
    } else if s.now_asked {
        v.headline = words::downloading(l, 0, v.file.as_ref().map_or(0, |f| f.size), None);
    } else if let Dl::Failed { why, .. } = &s.dl {
        v.headline = words::available(l);
        v.tone = "warning".into();
        // A file that didn't match twice isn't fetched again by itself.
        let for_good = s.auto_rec.as_ref().is_some_and(|r| r.version == l && r.failed.is_some());
        let then = if for_good {
            "6529 AI downloads it again when 6529's list names another file for it, or when you choose Try again."
        } else {
            "6529 AI tries again in an hour or two."
        };
        v.details.push(format!("The download failed: {}. {then}", why.trim_end_matches('.')));
        v.buttons.push("Try again".into());
    } else if let Some(r) = s.auto_rec.as_ref().filter(|r| r.version == l) {
        v.headline = words::waiting(l, r.download_at.max(r.retry_at), s.now);
        v.label = Some(Label::UpdateAvailable.text().into());
        v.buttons.push("Update now".into());
    } else {
        v.headline = if a.unsafe_reason.is_some() { words::unsafe_step_auto(l) } else { words::available(l) };
        v.label = Some(Label::UpdateAvailable.text().into());
        v.buttons.push("Update now".into());
    }
    if a.is_urgent() && a.unsafe_reason.is_none() {
        // Automatic updates install it: a quiet note, no red.
        v.details.insert(0, words::urgent(l, v.reason.as_deref(), a.deadline_unix));
    }
}

fn auto_view(s: &Snapshot, a: &Assessment, path: &Path) -> AutoView {
    let mut out = AutoView::default();
    let status = s.status.as_ref();
    if let Some(st) = status {
        if st.phase == "probation" && st.to.as_deref() == Some(s.version.as_str()) {
            out.probation_until = st.probation_until;
        }
    }
    let blocked = s.blocked.as_deref().or_else(|| status.and_then(|st| super::blocked_reason(st, s.now)));
    out.state = if !(s.check && s.auto) {
        "OFF".into()
    } else if let Some(b) = blocked {
        out.blocked = Some(words::cant_install(b));
        "BLOCKED".into()
    } else if !a.newer {
        "IDLE".into()
    } else if let Path::ByHand(why) = path {
        out.refused = why.clone();
        "IDLE".into()
    } else if let Path::OnRequest(why) = path {
        out.refused = Some(why.clone());
        "IDLE".into()
    } else {
        let l = a.latest.as_ref().map(|r| r.version.as_str()).unwrap_or("");
        match (status.map(|st| st.phase.as_str()), status.and_then(|st| st.to.as_deref())) {
            (Some("installing" | "watching" | "going_back"), Some(to)) if to == l => "INSTALLING".into(),
            _ => match &s.dl {
                Dl::Downloading { done, size, rate, eta_unix, .. } => {
                    out.progress = Some(ProgressView { done: *done, size: *size, rate: *rate, eta_unix: *eta_unix });
                    "DOWNLOADING".into()
                }
                _ if s.now_asked => "DOWNLOADING".into(),
                _ if s.ready_version.as_deref() == Some(l) => "READY".into(),
                _ => {
                    out.download_at =
                        s.auto_rec.as_ref().filter(|r| r.version == l).map(|r| r.download_at.max(r.retry_at));
                    "WAITING".into()
                }
            },
        }
    };
    out
}

fn result_view(s: &Snapshot) -> Option<ResultView> {
    let r = s.result.as_ref()?;
    if r.at_unix <= s.seen.result_at || s.now.saturating_sub(r.at_unix) > 3 * 86_400 {
        return None;
    }
    if matches!(r.outcome, Outcome::ByHand | Outcome::Reinstalled) {
        return None;
    }
    let outcome = match r.outcome {
        Outcome::Updated => "UPDATED",
        Outcome::RolledBack => "ROLLED_BACK",
        _ => "FAILED",
    };
    Some(ResultView {
        outcome: outcome.into(),
        line: r.line.clone(),
        at_unix: r.at_unix,
        from: r.from.clone(),
        to: r.to.clone(),
        models_starting: r.outcome == Outcome::Updated && r.to == s.version && s.models_starting && s.uptime < 3600,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use ai_releases::feed::{Release, ReleaseFile};

    pub fn feed(versions: &[(&str, &str)]) -> Feed {
        Feed {
            format: 1,
            sequence: 1_795_000_000,
            published: "2026-11-17T12:00:00Z".into(),
            download_page: None,
            min_supported: None,
            deadline: None,
            deadline_reason: None,
            unsafe_versions: vec![],
            releases: versions
                .iter()
                .enumerate()
                .map(|(i, (v, ch))| Release {
                    version: v.to_string(),
                    channel: ch.to_string(),
                    severity: None,
                    reason: None,
                    date: "2026-11-17".into(),
                    commit: "a".repeat(40),
                    software_id: format!("0x{}", format!("{i:x}").repeat(64).get(..64).unwrap()),
                    notes: format!("{v} notes."),
                    notes_url: None,
                    files: vec![ReleaseFile {
                        name: format!("6529-ai-{v}-windows-x64-setup.exe"),
                        size: 94_000_000,
                        sha256: "ab".repeat(32),
                    }],
                })
                .collect(),
        }
    }

    pub fn snap() -> Snapshot {
        Snapshot {
            now: ai_releases::time::parse_utc("2026-11-17T14:00:00Z").unwrap(),
            version: "0.1.0-rc.3".into(),
            channel: None,
            feed: Some(feed(&[("0.1.0-rc.3", "test")])),
            checked: ai_releases::time::parse_utc("2026-11-17T13:59:00Z"),
            error: None,
            check: true,
            auto: true,
            transport: "tor".into(),
            install: Some(Install::Windows),
            blocked: None,
            file_name: None,
            dl: Dl::Idle,
            auto_rec: None,
            ready_version: None,
            status: None,
            result: None,
            seen: SeenRecord::default(),
            notes: None,
            whats_new_notes: None,
            uptime: 100,
            gap: GapKind::Safe,
            models_starting: false,
            test_feed: false,
            now_asked: false,
        }
    }

    fn newer(s: &mut Snapshot) {
        s.feed = Some(feed(&[("0.1.0-rc.4", "test"), ("0.1.0-rc.3", "test")]));
        s.file_name = Some("6529-ai-0.1.0-rc.4-windows-x64-setup.exe".into());
    }

    #[test]
    fn u1_u2_u3() {
        let mut s = snap();
        let v = render(&s);
        assert_eq!(v.headline, "You're on the newest release. Checked 13:59 UTC.");
        assert_eq!((v.label.as_deref(), v.tone.as_str(), v.state.as_str()), (Some("Up to date"), "quiet", "CURRENT"));
        s.feed = None;
        assert_eq!(render(&s).headline, "Not checked yet.");
        s.error = Some("the release list at https://6529.io/ai/releases.json: HTTP 503".into());
        let v = render(&s);
        assert!(v.headline.starts_with("Couldn't check for updates. The release list"), "{}", v.headline);
        assert!(v.headline.ends_with("6529 AI keeps working."));
        assert_eq!(v.label, None);
        assert_eq!(v.buttons, ["Try again"]);
        // A list over 90 days old never says up to date.
        let mut old = snap();
        old.now += 91 * 86_400;
        assert!(render(&old)
            .headline
            .starts_with("Couldn't check for updates. 6529's release list on this computer is out of date."));
    }

    #[test]
    fn u6_u7_u8_u9_while_automatic_updates_bring_it() {
        let mut s = snap();
        newer(&mut s);
        s.auto_rec = Some(AutoRecord {
            version: "0.1.0-rc.4".into(),
            first_seen: s.now,
            download_at: s.now + 3 * 3600,
            ..Default::default()
        });
        let v = render(&s);
        assert_eq!(v.headline, "6529 AI downloads 0.1.0-rc.4 by itself at about 17:00 UTC.");
        assert_eq!(v.auto.as_ref().unwrap().state, "WAITING");
        assert_eq!(v.label.as_deref(), Some("Update available"));
        assert!(v.buttons.contains(&"Update now".to_string()));
        s.dl = Dl::Downloading {
            version: "0.1.0-rc.4".into(),
            done: 42_000_000,
            size: 94_000_000,
            rate: 1,
            eta_unix: Some(s.now + 540),
        };
        let v = render(&s);
        assert_eq!(v.headline, "Downloading 0.1.0-rc.4: 42 MB of 94 MB, about 9 minutes left.");
        assert_eq!((v.auto.unwrap().state.as_str(), v.label.as_deref()), ("DOWNLOADING", Some("Updating")));
        s.dl = Dl::Ready { version: "0.1.0-rc.4".into() };
        s.ready_version = Some("0.1.0-rc.4".into());
        s.gap = GapKind::Busy;
        let v = render(&s);
        assert_eq!(v.headline, "0.1.0-rc.4 is ready to install. It installs once 6529 AI is idle.");
        assert!(v.buttons.contains(&"Install now".to_string()));
        s.gap = GapKind::Safe;
        assert_eq!(render(&s).headline, "0.1.0-rc.4 is ready to install. It installs within 15 minutes.");
        s.status = Some(UpdaterStatus {
            phase: "installing".into(),
            to: Some("0.1.0-rc.4".into()),
            at_unix: s.now,
            ..Default::default()
        });
        let v = render(&s);
        assert_eq!((v.headline.as_str(), v.auto.unwrap().state.as_str()), ("Installing 0.1.0-rc.4.", "INSTALLING"));
        s.status.as_mut().unwrap().phase = "watching".into();
        assert!(render(&s).headline.starts_with("Checking that 0.1.0-rc.4 runs properly."));
    }

    #[test]
    fn a_failed_download_says_when_it_is_tried_again() {
        let mut s = snap();
        newer(&mut s);
        s.dl = Dl::Failed { version: "0.1.0-rc.4".into(), why: "HTTP 503".into() };
        s.auto_rec = Some(AutoRecord { version: "0.1.0-rc.4".into(), failures: 1, ..Default::default() });
        let v = render(&s);
        assert!(v
            .details
            .contains(&"The download failed: HTTP 503. 6529 AI tries again in an hour or two.".to_string()));
        assert!(v.buttons.contains(&"Try again".to_string()));
        let why = "6529-ai-0.1.0-rc.4-windows-x64-setup.exe didn't match the list twice";
        s.dl = Dl::Failed { version: "0.1.0-rc.4".into(), why: why.into() };
        s.auto_rec.as_mut().unwrap().failed = Some(why.into());
        let v = render(&s);
        assert!(
            v.details.contains(&format!(
                "The download failed: {why}. 6529 AI downloads it again when 6529's list names another file for it, \
                 or when you choose Try again."
            )),
            "{:?}",
            v.details
        );
        // Try again: the download starts at once, and the view says so.
        s.now_asked = true;
        let v = render(&s);
        assert_eq!(v.headline, "Downloading 0.1.0-rc.4: 0 MB of 94 MB.");
        assert!(!v.buttons.contains(&"Try again".to_string()), "{:?}", v.buttons);
        s.auto = false;
        assert_eq!(render(&s).buttons, ["Check now"]);
        assert_eq!(render(&s).auto.unwrap().state, "OFF");
    }

    #[test]
    fn u15_when_the_updater_is_silent_or_windows_needs_a_restart() {
        let mut s = snap();
        newer(&mut s);
        s.dl = Dl::Ready { version: "0.1.0-rc.4".into() };
        s.ready_version = Some("0.1.0-rc.4".into());
        s.uptime = 2 * 3600;
        let v = render(&s);
        assert!(v.headline.starts_with("Restart this computer to install it."), "{}", v.headline);
        assert_eq!((v.tone.as_str(), v.label.as_deref()), ("red", Some("Needs you")));
        assert!(v.banner.is_some());
        s.install = Some(Install::Mac);
        assert!(render(&s).headline.starts_with("Log in again or restart this Mac to install it."));
        s.install = Some(Install::Windows);
        s.status = Some(UpdaterStatus {
            at_unix: s.now,
            phase: "installing".into(),
            to: Some("0.1.0-rc.4".into()),
            needs: Some(words::restart_windows("0.1.0-rc.4")),
            ..Default::default()
        });
        let v = render(&s);
        assert_eq!(v.headline, "Restart Windows to finish installing 0.1.0-rc.4.");
        assert!(!v.buttons.contains(&"Update now".to_string()), "{:?}", v.buttons);
    }

    #[test]
    fn a_running_windows_service_can_still_need_a_restart() {
        let mut s = snap();
        for to in ["0.1.0-rc.3", "0.1.0-rc.2"] {
            let line = words::restart_windows(to);
            s.status = Some(UpdaterStatus {
                at_unix: s.now,
                phase: "installing".into(),
                to: Some(to.into()),
                needs: Some(line.clone()),
                ..Default::default()
            });
            let v = render(&s);
            assert!(!v.newer);
            assert_eq!(v.headline, line);
            assert_eq!(v.label.as_deref(), Some("Needs you"));
            assert_eq!(v.auto.unwrap().state, "INSTALLING");
            assert_eq!(v.buttons, ["Check now"]);
        }
        s.now += 3600;
        assert_eq!(render(&s).label.as_deref(), Some("Up to date"));
    }

    #[test]
    fn a_package_the_system_lacks_names_the_step_and_update_now() {
        let mut s = snap();
        newer(&mut s);
        s.install = Some(Install::Deb);
        s.dl = Dl::Ready { version: "0.1.0-rc.4".into() };
        let line = words::lacks_packages("0.1.0-rc.4", &["acl".into()], "0.1.0-rc.3", false);
        s.status = Some(UpdaterStatus {
            at_unix: s.now,
            phase: "idle".into(),
            needs: Some(line.clone()),
            ..Default::default()
        });
        let v = render(&s);
        assert_eq!(
            v.headline,
            "0.1.0-rc.4 needs the package acl: run sudo apt install acl, then Update now. 6529 AI still runs \
             0.1.0-rc.3 until then."
        );
        assert_eq!((v.tone.as_str(), v.label.as_deref()), ("red", Some("Needs you")));
        assert_eq!(v.buttons.iter().filter(|b| *b == "Update now").count(), 1, "{:?}", v.buttons);
    }

    #[test]
    fn u4_u5_u13_u14_when_you_install_it() {
        let mut s = snap();
        newer(&mut s);
        s.auto = false;
        let v = render(&s);
        assert_eq!(v.headline, "0.1.0-rc.4 is available.");
        assert!(v.details.contains(&"Automatic updates are off (Settings).".to_string()));
        assert_eq!(v.auto.unwrap().state, "OFF");
        assert_eq!(v.buttons, ["Check now"]);
        // Urgent, and you must act: red.
        let mut f = s.feed.clone().unwrap();
        f.releases[0].severity = Some("urgent".into());
        f.releases[0].reason = Some("Fixes a crash".into());
        s.feed = Some(f);
        let v = render(&s);
        assert_eq!(v.headline, "0.1.0-rc.4 is an urgent update. Fixes a crash.");
        assert_eq!((v.tone.as_str(), v.label.as_deref()), ("red", Some("Urgent update")));
        // Urgent while automatic updates bring it: a quiet note.
        s.auto = true;
        let v = render(&s);
        assert_ne!(v.tone, "red");
        assert_eq!(v.details[0], "0.1.0-rc.4 is an urgent update. Fixes a crash.");
        // Blocked: U14.
        s.blocked = Some(words::NO_UPDATER_WINDOWS.into());
        let v = render(&s);
        assert_eq!(v.auto.unwrap().state, "BLOCKED");
        assert!(v
            .details
            .iter()
            .any(|d| d.starts_with("Updates don't install by themselves now. The automatic updater")));
        assert!(!v.buttons.contains(&"Update now".to_string()));
        // An install that updates by hand: no switch, its line.
        let mut h = snap();
        newer(&mut h);
        h.install = None;
        let v = render(&h);
        assert!(v.auto.is_none());
        assert!(v.details.contains(&words::BY_HAND_INSTALL.to_string()));
    }

    #[test]
    fn u12_unsafe() {
        let mut s = snap();
        newer(&mut s);
        let mut f = s.feed.clone().unwrap();
        f.unsafe_versions
            .push(ai_releases::UnsafeVersion { version: "0.1.0-rc.3".into(), reason: "It can leak a token".into() });
        s.feed = Some(f);
        let v = render(&s);
        assert_eq!(
            v.headline,
            "0.1.0-rc.3 is listed as unsafe. It can leak a token. 6529 AI installs 0.1.0-rc.4 by itself."
        );
        assert_eq!((v.tone.as_str(), v.label.as_deref(), v.state.as_str()), ("red", Some("Needs you"), "URGENT"));
        assert_eq!(v.banner.as_deref(), Some(v.headline.as_str()));
        assert!(v.buttons.iter().any(|b| b == "Update now"));
        s.ready_version = Some("0.1.0-rc.4".into());
        let ready = render(&s);
        assert!(ready.headline.contains("listed as unsafe"));
        assert!(ready.buttons.iter().any(|b| b == "Install now"));
        s.auto = false;
        let manual = render(&s);
        assert_eq!(manual.buttons, ["Check now"]);
        assert!(manual.headline.contains("from 6529.io/ai"));
        assert!(!manual.headline.contains("Update now"));
    }

    #[test]
    fn a_newer_release_listed_as_unsafe_is_never_offered_for_install() {
        let mut s = snap();
        newer(&mut s);
        s.feed
            .as_mut()
            .unwrap()
            .unsafe_versions
            .push(ai_releases::UnsafeVersion { version: "0.1.0-rc.4".into(), reason: "It fails to start.".into() });
        for auto in [true, false] {
            s.auto = auto;
            let v = render(&s);
            assert!(v.headline.contains("Don't install 0.1.0-rc.4"));
            assert_eq!(v.buttons, ["Check now"]);
            assert!(v.file.is_none());
        }
    }

    #[test]
    fn a_disabled_or_blocked_updater_offers_only_the_download_page() {
        let mut s = snap();
        newer(&mut s);
        s.install = Some(Install::Deb);
        let name = "6529-ai_0.1.0-rc.4_amd64.deb";
        s.feed.as_mut().unwrap().releases[0].files[0].name = name.into();
        s.file_name = Some(name.into());
        s.check = false;
        assert!(render(&s).buttons.is_empty());
        s.check = true;
        s.status = Some(UpdaterStatus { at_unix: s.now, blocked: Some(words::DISK_FULL.into()), ..Default::default() });
        assert_eq!(render(&s).buttons, ["Check now"]);
        s.now += 3601;
        assert!(render(&s).buttons.iter().any(|b| b == "Update now"));
        s.now += 31 * 86_400;
        assert_eq!(render(&s).buttons, ["Check now"]);
        s.feed = None;
        s.check = false;
        s.error = Some("The last check timed out.".into());
        assert!(render(&s).buttons.is_empty());
    }

    #[test]
    fn an_urgent_update_shows_the_support_deadline_only_below_the_minimum() {
        let mut s = snap();
        s.version = "0.1.0-rc.11".into();
        let mut f = feed(&[("0.1.0-rc.12", "test"), ("0.1.0-rc.11", "test")]);
        f.min_supported = Some("0.1.0-rc.12".into());
        f.deadline = Some("2026-11-24T12:00:00Z".into());
        f.releases[0].severity = Some("urgent".into());
        f.releases[0].reason = Some("Checks both signatures.".into());
        s.file_name = Some(f.releases[0].files[0].name.clone());
        let deadline = f.published_unix() + 7 * 86_400;
        s.feed = Some(f);
        let line = "0.1.0-rc.12 is an urgent update. Checks both signatures. Install it before 24 Nov 2026, 12:00 UTC.";
        let v = render(&s);
        assert_eq!(v.deadline_unix, Some(deadline));
        assert_eq!(v.details[0], line);
        assert_eq!(v.tone, "quiet");
        assert!(v.banner.is_none());
        assert!(v.buttons.iter().any(|b| b == "Update now"));

        s.auto = false;
        let v = render(&s);
        assert_eq!(v.banner.as_deref(), Some(line));
        assert_eq!(v.tone, "red");
        s.auto = true;
        s.version = "0.1.0-rc.12".into();
        let v = render(&s);
        assert_eq!(v.deadline_unix, None);
        assert!(v.banner.is_none());
        assert!(!v.details.iter().any(|d| d.contains("24 Nov 2026")));
    }

    #[test]
    fn reinstalling_rc12_by_hand_leaves_the_next_update_to_the_user() {
        let mut s = snap();
        s.version = "0.1.0-rc.12".into();
        let f = feed(&[("0.1.0-rc.13", "test"), ("0.1.0-rc.12", "test"), ("0.1.0-rc.11", "test")]);
        assert!(!ai_releases::may_go_back(&f, "0.1.0-rc.11", &s.version));
        s.file_name = Some(f.releases[0].files[0].name.clone());
        s.feed = Some(f);
        s.status = Some(UpdaterStatus {
            at_unix: s.now,
            refused: Some(ai_releases::records::Refused {
                version: s.version.clone(),
                sha256: None,
                outcome: Outcome::Reinstalled,
            }),
            ..Default::default()
        });
        let v = render(&s);
        assert!(v.buttons.iter().any(|b| b == "Update now"));
        assert_eq!(v.auto.unwrap().refused, Some(words::refused(Outcome::Reinstalled, "0.1.0-rc.13")));
    }

    #[test]
    fn a_refused_release_says_why() {
        let mut s = snap();
        newer(&mut s);
        s.status = Some(UpdaterStatus {
            at_unix: s.now,
            refused: Some(ai_releases::records::Refused {
                version: "0.1.0-rc.4".into(),
                sha256: Some("ab".repeat(32)),
                outcome: Outcome::RolledBack,
            }),
            ..Default::default()
        });
        let v = render(&s);
        assert_eq!(v.headline, "0.1.0-rc.4 is available.");
        let refused = v.auto.unwrap().refused.unwrap();
        assert!(refused.starts_with("6529 AI went back from 0.1.0-rc.4, so it doesn't install it by itself."));
        assert_eq!(v.buttons, ["Check now"]);
        // Another file of the same release is tried again.
        s.status.as_mut().unwrap().refused.as_mut().unwrap().sha256 = Some("cd".repeat(32));
        assert_eq!(render(&s).auto.unwrap().refused, None);
    }

    #[test]
    fn u10_u11_the_result_shows_until_closed_or_three_days() {
        let mut s = snap();
        s.result = Some(UpdaterResult {
            format: 1,
            outcome: Outcome::Updated,
            line: words::updated("0.1.0-rc.3"),
            from: "0.1.0-rc.2".into(),
            to: "0.1.0-rc.3".into(),
            at_unix: s.now - 60,
            list_sequence: 1,
        });
        s.models_starting = true;
        let r = render(&s).result.unwrap();
        assert_eq!((r.line.as_str(), r.models_starting), ("Updated to 0.1.0-rc.3.", true));
        s.seen.result_at = s.now - 60;
        assert_eq!(render(&s).result, None, "closed");
        s.seen.result_at = 0;
        s.now += 3 * 86_400;
        assert_eq!(render(&s).result, None, "three days on");
    }

    #[test]
    fn whats_new_shows_once_after_an_update() {
        let mut s = snap();
        s.seen.whats_new = Some("0.1.0-rc.3".into());
        let w = render(&s).whats_new.unwrap();
        assert_eq!((w.version.as_str(), w.notes.as_str(), w.full), ("0.1.0-rc.3", "0.1.0-rc.3 notes.", false));
        assert_eq!(w.url, "https://6529.io/ai/releases#0.1.0-rc.3");
        s.whats_new_notes = Some("# 0.1.0-rc.3\n".into());
        assert!(render(&s).whats_new.unwrap().full);
    }
}
