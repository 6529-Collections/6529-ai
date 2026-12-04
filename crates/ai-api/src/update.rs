//! The update routes (`docs/updates.md`, sections 5 to 7): the release
//! check's view for the page and the command line, the two switches, Check
//! now, Update now, closing the updater's result, and the safe gap the
//! updater reads. The service implements [`UpdateDesk`]; without one, the
//! routes answer HTTP 503.

// Handlers return a response either way; see routes.rs.
#![allow(clippy::result_large_err)]

use std::future::Future;
use std::pin::Pin;

use hyper::body::Incoming;
use hyper::{Method, Request, StatusCode};
use serde::{Deserialize, Serialize};

use crate::reply::{bad_request, error, json, not_found, Reply};
use crate::routes::{read_body, Ctx};

/// A future the desk returns.
pub type DeskFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// What the service does for the update routes.
pub trait UpdateDesk: Send + Sync {
    /// The view in force.
    fn view(&self) -> UpdateView;
    /// Checks the list now, and answers once the check ends.
    fn check_now(&self) -> DeskFuture<'_, UpdateView>;
    /// Sets the switches; `None` leaves one as it is.
    ///
    /// # Errors
    ///
    /// Why the setting couldn't be kept.
    fn set(&self, check: Option<bool>, auto: Option<bool>) -> Result<UpdateView, String>;
    /// Update now: download the newest release at once, and have the
    /// updater install it at its next run, at once.
    ///
    /// # Errors
    ///
    /// Why it can't, in a sentence for the page.
    fn update_now(&self) -> Result<UpdateView, String>;
    /// Closes the updater's result shown at `at_unix`, and What's new.
    fn seen(&self, at_unix: u64) -> UpdateView;
    /// The safe gap, for the updater.
    fn gap(&self) -> ai_releases::records::Gap;
}

/// A file of a release.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct FileView {
    /// Its name.
    pub name: String,
    /// Bytes.
    pub size: u64,
    /// SHA-256, lowercase hex.
    pub sha256: String,
}

/// An automatic download under way.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ProgressView {
    /// Bytes on disk.
    pub done: u64,
    /// The file's size.
    pub size: u64,
    /// Bytes a second over about the last minute.
    pub rate: u64,
    /// When it should end, Unix seconds, once known.
    pub eta_unix: Option<u64>,
}

/// Automatic updates (`docs/updates.md`, section 6).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct AutoView {
    /// `OFF`, `IDLE`, `WAITING`, `DOWNLOADING`, `READY`, `INSTALLING` or
    /// `BLOCKED`.
    pub state: String,
    /// When the download starts, Unix seconds.
    pub download_at: Option<u64>,
    /// The download under way.
    pub progress: Option<ProgressView>,
    /// Why a newer release doesn't install by itself, for as long as the
    /// updater refuses it.
    pub refused: Option<String>,
    /// What stops automatic updates, and what to do.
    pub blocked: Option<String>,
    /// When the updater's probation of the release it installed ends, Unix
    /// seconds.
    pub probation_until: Option<u64>,
}

/// The updater's last result, until it is closed or 3 days pass.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ResultView {
    /// `UPDATED`, `ROLLED_BACK` or `FAILED`.
    pub outcome: String,
    /// The line to show.
    pub line: String,
    /// When, Unix seconds: what closing it sends back.
    pub at_unix: u64,
    /// The release before.
    pub from: String,
    /// The release it installed or tried.
    pub to: String,
    /// The models served before are still starting: "Models are
    /// starting." follows the line.
    pub models_starting: bool,
}

/// What's new after an update: shown once.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct WhatsNewView {
    /// The release that runs now.
    pub version: String,
    /// Its full notes, checked against the list, or else the summary.
    pub notes: String,
    /// Whether `notes` is the full `NOTES.md` (Markdown) or the summary.
    pub full: bool,
    /// Its notes on 6529.io.
    pub url: String,
}

/// `GET /ai/v1/update`: the release check, automatic updates and the
/// words the page shows.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct UpdateView {
    /// `CURRENT`, `AVAILABLE`, `URGENT` or `UNKNOWN` (no list held yet).
    pub state: String,
    /// This build's version.
    pub current: String,
    /// The channel this computer follows.
    pub channel: String,
    /// The newest release offered.
    pub latest: Option<String>,
    /// Whether it is above this build.
    pub newer: bool,
    /// The update is urgent: an urgent release above this build, or this
    /// build listed unsafe.
    pub urgent: bool,
    /// The newest urgent release's reason.
    pub reason: Option<String>,
    /// Why this build is listed unsafe.
    pub unsafe_reason: Option<String>,
    /// When this build stops being supported, Unix seconds.
    pub deadline_unix: Option<u64>,
    /// Why, as the list says.
    pub deadline_reason: Option<String>,
    /// The newest release's date.
    pub date: Option<String>,
    /// Its summary.
    pub notes: Option<String>,
    /// Its full notes, `NOTES.md`, checked against the list.
    pub notes_full: Option<String>,
    /// Its notes on 6529.io.
    pub notes_url: Option<String>,
    /// Where people download releases.
    pub download_page: String,
    /// This computer's file of the newest release.
    pub file: Option<FileView>,
    /// The held list's sequence.
    pub sequence: Option<u64>,
    /// When the held list was signed.
    pub published: Option<String>,
    /// When the last check succeeded, Unix seconds.
    pub checked_unix: Option<u64>,
    /// Why the last check failed.
    pub error: Option<String>,
    /// Check for new releases.
    pub check: bool,
    /// Install updates automatically.
    pub auto_on: bool,
    /// How the check connects: `tor` or `direct`.
    pub transport: String,
    /// `windows`, `mac` or `deb`; none for an install that updates by hand.
    pub install: Option<String>,
    /// This build trusts the end to end tests' key.
    pub test_feed: bool,
    /// The short label of the tab bar's indicator, or none.
    pub label: Option<String>,
    /// `quiet`, `warning` or `red`.
    pub tone: String,
    /// The state's sentence.
    pub headline: String,
    /// The lines under it.
    pub details: Vec<String>,
    /// The buttons to show, by name: `Check now`, `Update now`,
    /// `Install now`, `Try again`.
    pub buttons: Vec<String>,
    /// A red banner for every screen, while a red state lasts.
    pub banner: Option<String>,
    /// Automatic updates, where this install updates by itself.
    pub auto: Option<AutoView>,
    /// The updater's last result, until it is closed or 3 days pass.
    pub result: Option<ResultView>,
    /// What's new, once after an update.
    pub whats_new: Option<WhatsNewView>,
    /// What leaves this computer for updates, in a few sentences.
    pub leaves: String,
}

/// `POST /ai/v1/update/settings`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpdateSettingsBody {
    /// Check for new releases.
    #[serde(default)]
    pub check: Option<bool>,
    /// Install updates automatically.
    #[serde(default)]
    pub auto: Option<bool>,
}

/// `POST /ai/v1/update/seen`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpdateSeenBody {
    /// The result's `atUnix`.
    pub at_unix: u64,
}

fn desk(ctx: &Ctx) -> Result<std::sync::Arc<dyn UpdateDesk>, hyper::Response<crate::reply::Body>> {
    ctx.state.update_desk().ok_or_else(|| {
        error(StatusCode::SERVICE_UNAVAILABLE, "unavailable", "the release check isn't running in this service")
    })
}

/// The routes under `/ai/v1/update`.
pub(crate) async fn route(req: Request<Incoming>, ctx: &Ctx, rest: &str) -> Reply {
    let d = desk(ctx)?;
    match (req.method(), rest) {
        (&Method::GET, "") => Ok(json(StatusCode::OK, &d.view())),
        (&Method::GET, "/gap") => Ok(json(StatusCode::OK, &d.gap())),
        (&Method::POST, "/check") => Ok(json(StatusCode::OK, &d.check_now().await)),
        (&Method::POST, "/now") => match d.update_now() {
            Ok(v) => Ok(json(StatusCode::OK, &v)),
            Err(e) => Err(error(StatusCode::CONFLICT, "update_refused", e)),
        },
        (&Method::POST, "/settings") => {
            let body = read_body(req, 4096).await?;
            let b: UpdateSettingsBody =
                serde_json::from_slice(&body).map_err(|e| bad_request(format!("the body is not settings: {e}")))?;
            match d.set(b.check, b.auto) {
                Ok(v) => Ok(json(StatusCode::OK, &v)),
                Err(e) => Err(error(StatusCode::INTERNAL_SERVER_ERROR, "not_saved", e)),
            }
        }
        (&Method::POST, "/seen") => {
            let body = read_body(req, 4096).await?;
            let b: UpdateSeenBody =
                serde_json::from_slice(&body).map_err(|e| bad_request(format!("the body is not {{atUnix}}: {e}")))?;
            Ok(json(StatusCode::OK, &d.seen(b.at_unix)))
        }
        _ => Err(not_found()),
    }
}
