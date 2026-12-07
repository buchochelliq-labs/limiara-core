//! The app's battery reports (ADR 0024; `docs/operations/battery.md`).
//!
//! - [`Signposts`] hands the controller's and the bridge's action marks to
//!   the platform (MetricKit signposts on iOS) on the action's own thread,
//!   at the moment it begins and ends: MetricKit measures what the process
//!   does between the two, so a mark that waited in a queue would measure
//!   the wrong interval. The platform's call is quick and never blocks.
//! - `GET /api/device/energy` answers the reports the phone keeps: daily
//!   measurements and diagnostic counts from MetricKit, with each marked
//!   action's totals. They hold measurements and the app's version only,
//!   and never leave the phone from here. They are the device's, not a
//!   member's: like the list of local workspaces, the route answers
//!   whoever uses the app, signed in or not.
//! - `POST /api/device/energy/export` writes them, with MetricKit's own
//!   payloads, to one JSON file in the app's scratch directory, offers it
//!   through the export sheet, and deletes the app's copy whatever the
//!   sheet answered. Only the member's choice in the sheet sends it on.
//! - `GET /api/device/energy/sharing` and `PUT` with `{"on": bool}` read
//!   and change the member's choice to share each day's summary with the
//!   signed-in workspace's server, which the controller keeps with the
//!   stored session and acts on (`platform_device::energy_share`). Only a
//!   summary goes: [`ShareableDays`] builds it from the reports, with the
//!   measurements, the phone's model and iOS version and the app's
//!   version, never iOS's payload.

use crate::backup::{remove_scratch, FileState, Shared};
use chrono::{DateTime, NaiveDate, Utc};
use device_system::{EnergyReport, MetricsReport};
use http::{Method, Request, Response, StatusCode};
use platform_device::app::Controller;
use platform_device::energy_share::{
    EnergyAction, EnergyDay, EnergyDays, EnergySharingError, EnergyTotals,
};
use platform_device::marks::{Action, ActionMarks};
use serde_json::json;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

/// The shell route for the reports.
pub const ENERGY_PATH: &str = "/api/device/energy";
/// The shell route for sharing their daily summaries with the workspace.
pub const SHARING_PATH: &str = "/api/device/energy/sharing";
/// The shell route that exports them through the export sheet.
pub const EXPORT_PATH: &str = "/api/device/energy/export";
/// The export file's name, as the sheet shows it.
pub const EXPORT_NAME: &str = "battery-reports.json";
/// How long the phone keeps them.
pub const KEEP_DAYS: u32 = 30;

/// Where the reports come from: the phone's system plugin on iOS.
pub trait EnergySource: Send + Sync {
    fn reports(&self) -> Result<Vec<EnergyReport>, String>;
    /// Writes every report kept, with the platform's own payloads, to
    /// `path`, and answers how many it holds. Blocks.
    fn export(&self, path: &std::path::Path) -> Result<usize, String>;
}

/// Marks handed to `signpost` as each action begins and ends.
pub struct Signposts {
    next: AtomicU64,
    signpost: Box<dyn Fn(&'static str, bool, u64) + Send + Sync>,
}

impl Signposts {
    /// `signpost` gets each mark's action name, whether it begins, and its
    /// id, on the action's own thread; it must be quick and must not
    /// block. Marks are best effort: an unmarked action is only missing
    /// from the reports.
    pub fn new(signpost: impl Fn(&'static str, bool, u64) + Send + Sync + 'static) -> Arc<Self> {
        Arc::new(Self {
            next: AtomicU64::new(1),
            signpost: Box::new(signpost),
        })
    }
}

impl ActionMarks for Signposts {
    fn begin(&self, action: Action) -> u64 {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        (self.signpost)(action.name(), true, id);
        id
    }

    fn end(&self, action: Action, mark: u64) {
        (self.signpost)(action.name(), false, mark);
    }
}

/// Answers `GET /api/device/energy`.
pub fn respond(method: &Method, source: Option<&dyn EnergySource>) -> Response<Vec<u8>> {
    if *method != Method::GET {
        return status(StatusCode::METHOD_NOT_ALLOWED);
    }
    let body = match source {
        // Only the phone keeps reports.
        None => json!({"available": false, "keep_days": KEEP_DAYS, "reports": []}),
        Some(source) => match source.reports() {
            Ok(reports) => json!({"available": true, "keep_days": KEEP_DAYS, "reports": reports}),
            Err(error) => {
                eprintln!("the battery reports could not be read: {error}");
                return crate::problem(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "device.energy_unavailable",
                    "the phone's battery reports could not be read; try again",
                );
            }
        },
    };
    let Ok(bytes) = serde_json::to_vec(&body) else {
        return crate::problem(
            StatusCode::SERVICE_UNAVAILABLE,
            "device.energy_unavailable",
            "the phone's battery reports could not be read; try again",
        );
    };
    let mut response = Response::new(bytes);
    response.headers_mut().insert(
        http::header::CONTENT_TYPE,
        http::HeaderValue::from_static("application/json"),
    );
    response
}

/// Answers `POST /api/device/energy/export`.
pub async fn export(
    method: &Method,
    source: Option<std::sync::Arc<dyn EnergySource>>,
    files: &FileState,
) -> Response<Vec<u8>> {
    if *method != Method::POST {
        return status(StatusCode::METHOD_NOT_ALLOWED);
    }
    let Some(source) = source else {
        return crate::problem(
            StatusCode::NOT_FOUND,
            "device.energy_not_kept",
            "only the phone keeps battery reports",
        );
    };
    if !files.ports.available() {
        return crate::problem(
            StatusCode::SERVICE_UNAVAILABLE,
            "device.files_unavailable",
            "this device cannot save or open files from the app",
        );
    }
    let directory = match files.scratch_directory() {
        Ok(directory) => directory,
        Err(error) => {
            eprintln!(
                "the battery reports' export directory could not be made: {}",
                error.kind()
            );
            return unavailable();
        }
    };
    let path = directory.join(EXPORT_NAME);
    // The platform answers on its own thread: off the runtime's.
    let written = {
        let path = path.clone();
        tokio::task::spawn_blocking(move || source.export(&path)).await
    };
    let written = match written {
        Ok(Ok(written)) => written,
        Ok(Err(error)) => {
            remove_scratch(&directory);
            eprintln!("the battery reports could not be exported: {error}");
            return unavailable();
        }
        Err(_) => {
            remove_scratch(&directory);
            return unavailable();
        }
    };
    if written == 0 {
        remove_scratch(&directory);
        return crate::problem(
            StatusCode::CONFLICT,
            "device.energy_none_yet",
            "the phone has no battery reports yet: iOS sends them about once a day",
        );
    }
    let shared = files.ports.share(&path).await;
    // The app keeps no copy, whatever the sheet answered.
    remove_scratch(&directory);
    let (outcome, detail) = match shared {
        Shared::Shared => ("shared", None),
        Shared::Cancelled => ("cancelled", None),
        Shared::Unavailable(detail) => ("unavailable", Some(detail)),
    };
    crate::json_response(
        StatusCode::OK,
        &json!({"outcome": outcome, "detail": detail, "reports": written}),
    )
}

/// The day a report is filed under: the phone's calendar day it began,
/// or, for a report kept before summaries carried it, the day in UTC.
fn report_day(metrics: &MetricsReport) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(&metrics.day, "%Y-%m-%d")
        .ok()
        .or_else(|| {
            DateTime::parse_from_rfc3339(&metrics.begin)
                .ok()
                .map(|begin| begin.with_timezone(&Utc).date_naive())
        })
}

/// The version number in what the phone says of its system, written one
/// way: `18.2` from `iPhone OS 18.2 (22C152)`, from `18.2.0` and from
/// `18.2`; `18.2.1` stays. So the administrators' page never splits one
/// version in two. Text with no version number is kept as it is.
pub fn os_version_number(text: &str) -> String {
    for word in text.split_whitespace() {
        let parts: Vec<&str> = word.split('.').collect();
        if parts.len() < 2
            || !parts
                .iter()
                .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
        {
            continue;
        }
        let kept = if parts.len() == 3 && parts[2] == "0" {
            2
        } else {
            parts.len().min(3)
        };
        return parts[..kept].join(".");
    }
    text.trim().to_owned()
}

/// One report's summary, before the day's reports are added up.
fn summary(day: NaiveDate, metrics: &MetricsReport) -> EnergyDay {
    EnergyDay {
        day,
        app_version: metrics.app_version.clone(),
        os_version: os_version_number(&metrics.os_version),
        model: metrics.model.clone(),
        totals: EnergyTotals {
            cpu_seconds: metrics.cpu_seconds,
            gpu_seconds: metrics.gpu_seconds,
            foreground_seconds: metrics.foreground_seconds,
            background_seconds: metrics.background_seconds,
            written_bytes: metrics.written_bytes,
            wifi_up_bytes: metrics.wifi_up_bytes,
            wifi_down_bytes: metrics.wifi_down_bytes,
            cellular_up_bytes: metrics.cellular_up_bytes,
            cellular_down_bytes: metrics.cellular_down_bytes,
        },
        actions: metrics
            .actions
            .iter()
            .map(|action| EnergyAction {
                name: action.name.clone(),
                count: action.count,
                cpu_seconds: action.cpu_seconds,
                written_bytes: action.written_bytes,
                average_memory_bytes: action.average_memory_bytes,
                average_seconds: action.average_seconds,
            })
            .collect(),
    }
}

/// Adds `later`, a report on the same day that ended after the ones in
/// `day`, to `day`: totals and each action's runs, time and writes are
/// summed, averages weighted by runs; the app version, iOS version and
/// model are the later report's.
fn add(day: &mut EnergyDay, later: EnergyDay) {
    let totals = &mut day.totals;
    let more = &later.totals;
    totals.cpu_seconds += more.cpu_seconds;
    totals.gpu_seconds += more.gpu_seconds;
    totals.foreground_seconds += more.foreground_seconds;
    totals.background_seconds += more.background_seconds;
    totals.written_bytes += more.written_bytes;
    totals.wifi_up_bytes += more.wifi_up_bytes;
    totals.wifi_down_bytes += more.wifi_down_bytes;
    totals.cellular_up_bytes += more.cellular_up_bytes;
    totals.cellular_down_bytes += more.cellular_down_bytes;
    for action in later.actions {
        let Some(kept) = day.actions.iter_mut().find(|kept| kept.name == action.name) else {
            day.actions.push(action);
            continue;
        };
        let runs = kept.count.saturating_add(action.count);
        let weighted = |kept_value: f64, value: f64| {
            if runs == 0 {
                value
            } else {
                (kept_value * kept.count as f64 + value * action.count as f64) / runs as f64
            }
        };
        let average_seconds = weighted(kept.average_seconds, action.average_seconds);
        let average_memory_bytes = weighted(kept.average_memory_bytes, action.average_memory_bytes);
        kept.average_seconds = average_seconds;
        kept.average_memory_bytes = average_memory_bytes;
        kept.count = runs;
        kept.cpu_seconds += action.cpu_seconds;
        kept.written_bytes += action.written_bytes;
    }
    day.app_version = later.app_version;
    day.os_version = later.os_version;
    day.model = later.model;
}

/// The summaries the member may share, from the reports the phone keeps:
/// one for each day whose reports have all ended as of `now`, with the
/// day's totals, each marked action's, and which app version, iOS version
/// and phone model made them. Nothing else: no diagnostics, no
/// histograms, no payload.
///
/// A report belongs to the day its period began on in the phone's
/// calendar, as the phone wrote it (`day`). When iOS sent more than one
/// for a day, as after a change of time zone, they are added up; the same
/// period kept twice counts once. Reports kept before they carried their
/// day are filed by the UTC date their period began on, and added up with
/// any other report filed on that date, like any other: a choice that
/// touches only the days kept before the update, at most `keep_days`.
pub fn shareable_days(reports: &[EnergyReport], now: DateTime<Utc>) -> Vec<EnergyDay> {
    let mut by_day: std::collections::BTreeMap<
        NaiveDate,
        std::collections::BTreeMap<(DateTime<Utc>, String), &MetricsReport>,
    > = std::collections::BTreeMap::new();
    let mut open = std::collections::BTreeSet::new();
    for report in reports {
        let EnergyReport::Metrics(metrics) = report else {
            continue;
        };
        let Some(end) = DateTime::parse_from_rfc3339(&metrics.end)
            .ok()
            .map(|end| end.with_timezone(&Utc))
        else {
            continue;
        };
        let Some(day) = report_day(metrics) else {
            continue;
        };
        if end > now {
            open.insert(day);
            continue;
        }
        // Ordered by end, so the later report's versions are kept; the
        // same period kept twice is one entry, the one kept last.
        by_day
            .entry(day)
            .or_default()
            .insert((end, metrics.begin.clone()), metrics);
    }
    by_day
        .into_iter()
        .filter(|(day, _)| !open.contains(day))
        .filter_map(|(day, kept)| {
            let mut reports = kept.into_values();
            let mut summed = summary(day, reports.next()?);
            for later in reports {
                add(&mut summed, summary(day, later));
            }
            Some(summed)
        })
        .collect()
}

/// The daily summaries from an [`EnergySource`], for the controller.
pub struct ShareableDays(pub Arc<dyn EnergySource>);

impl EnergyDays for ShareableDays {
    fn days(&self) -> Result<Vec<EnergyDay>, String> {
        Ok(shareable_days(&self.0.reports()?, Utc::now()))
    }
}

/// Answers `GET` and `PUT {"on": bool}` on `/api/device/energy/sharing`.
pub async fn sharing(
    request: &Request<Vec<u8>>,
    controller: &Arc<Controller>,
) -> Response<Vec<u8>> {
    let status = match *request.method() {
        Method::GET => controller.energy_sharing().await,
        Method::PUT => {
            let body: serde_json::Value =
                serde_json::from_slice(request.body()).unwrap_or(serde_json::Value::Null);
            let Some(on) = body["on"].as_bool() else {
                return crate::problem(
                    StatusCode::BAD_REQUEST,
                    "device.energy_sharing_invalid",
                    "send {\"on\": true} or {\"on\": false}",
                );
            };
            match controller.set_energy_sharing(on).await {
                Ok(status) => status,
                Err(error) => {
                    let code = match error {
                        EnergySharingError::SignedOut => StatusCode::UNAUTHORIZED,
                        EnergySharingError::NotKept => StatusCode::NOT_FOUND,
                        EnergySharingError::Storage => StatusCode::SERVICE_UNAVAILABLE,
                    };
                    return crate::problem(code, error.code(), &error.to_string());
                }
            }
        }
        _ => return status(StatusCode::METHOD_NOT_ALLOWED),
    };
    crate::json_response(StatusCode::OK, &json!(status))
}

fn unavailable() -> Response<Vec<u8>> {
    crate::problem(
        StatusCode::SERVICE_UNAVAILABLE,
        "device.energy_unavailable",
        "the phone's battery reports could not be exported; try again",
    )
}

fn status(code: StatusCode) -> Response<Vec<u8>> {
    let mut response = Response::new(Vec::new());
    *response.status_mut() = code;
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use device_system::{ActionReport, MetricsReport};
    use std::sync::Mutex;

    /// MetricKit measures between the two signposts, so each must reach
    /// the platform as the action begins and ends, on its own thread, not
    /// later from a queue.
    #[test]
    fn marks_reach_the_platform_at_the_actions_boundaries() {
        let delivered = Arc::new(Mutex::new(Vec::new()));
        let seen = delivered.clone();
        let marks = Signposts::new(move |action, begin, id| {
            seen.lock()
                .expect("marks")
                .push((action, begin, id, std::thread::current().id()));
        });
        let here = std::thread::current().id();
        let first = marks.begin(Action::RecordSave);
        assert_eq!(
            *delivered.lock().expect("marks"),
            vec![("record_save", true, first, here)],
            "the begin mark reached the platform before the action went on"
        );
        let second = marks.begin(Action::Search);
        marks.end(Action::Search, second);
        assert_eq!(delivered.lock().expect("marks").len(), 3);
        marks.end(Action::RecordSave, first);
        assert_ne!(first, second);
        assert_ne!(first, 0, "0 is the platform's null signpost id");
        assert_eq!(
            *delivered.lock().expect("marks"),
            vec![
                ("record_save", true, first, here),
                ("search", true, second, here),
                ("search", false, second, here),
                ("record_save", false, first, here),
            ]
        );
    }

    struct Reports(Result<Vec<EnergyReport>, String>);

    impl EnergySource for Reports {
        fn reports(&self) -> Result<Vec<EnergyReport>, String> {
            self.0.clone()
        }

        fn export(&self, _path: &std::path::Path) -> Result<usize, String> {
            Err("not kept".into())
        }
    }

    fn body(response: &Response<Vec<u8>>) -> serde_json::Value {
        serde_json::from_slice(response.body()).expect("json")
    }

    #[test]
    fn the_route_answers_the_reports_the_phone_keeps() {
        let source = Reports(Ok(vec![EnergyReport::Metrics(MetricsReport {
            begin: "2026-12-04T00:00:00Z".into(),
            cpu_seconds: 12.0,
            actions: vec![ActionReport {
                name: "sync_push".into(),
                count: 3,
                ..ActionReport::default()
            }],
            ..MetricsReport::default()
        })]));
        let response = respond(&Method::GET, Some(&source));
        assert_eq!(response.status(), StatusCode::OK);
        let body = body(&response);
        assert_eq!(body["available"], true);
        assert_eq!(body["keep_days"], 30);
        assert_eq!(body["reports"][0]["kind"], "metrics");
        assert_eq!(body["reports"][0]["actions"][0]["name"], "sync_push");

        let elsewhere = respond(&Method::GET, None);
        assert_eq!(body_of(&elsewhere)["available"], false);
        assert_eq!(body_of(&elsewhere)["reports"], json!([]));

        let failed = respond(&Method::GET, Some(&Reports(Err("disk".into()))));
        assert_eq!(failed.status(), StatusCode::SERVICE_UNAVAILABLE);
        // The platform's error stays in the log.
        assert!(!String::from_utf8_lossy(failed.body()).contains("disk"));

        assert_eq!(
            respond(&Method::POST, Some(&source)).status(),
            StatusCode::METHOD_NOT_ALLOWED
        );
    }

    fn body_of(response: &Response<Vec<u8>>) -> serde_json::Value {
        body(response)
    }

    fn metrics(begin: &str, end: &str, day: &str, cpu: f64) -> EnergyReport {
        EnergyReport::Metrics(MetricsReport {
            begin: begin.into(),
            end: end.into(),
            day: day.into(),
            app_version: "0.4.0".into(),
            os_version: "iPhone OS 18.2 (22C152)".into(),
            model: "iPhone16,1".into(),
            cpu_seconds: cpu,
            actions: vec![ActionReport {
                name: "sync_push".into(),
                count: 3,
                cpu_seconds: 0.5,
                durations: vec![device_system::DurationBucket {
                    start_seconds: 0.0,
                    end_seconds: 1.0,
                    count: 3,
                }],
                ..ActionReport::default()
            }],
            ..MetricsReport::default()
        })
    }

    #[test]
    fn one_ios_version_is_written_one_way() {
        assert_eq!(os_version_number("iPhone OS 18.2 (22C152)"), "18.2");
        assert_eq!(os_version_number("18.2.0"), "18.2");
        assert_eq!(os_version_number("18.2"), "18.2");
        assert_eq!(os_version_number("iPhone OS 18.2.1 (22C161)"), "18.2.1");
        assert_eq!(os_version_number("18.2.1"), "18.2.1");
        assert_eq!(os_version_number(" unknown "), "unknown");
    }

    #[test]
    fn a_day_ios_reported_twice_is_added_up() {
        let mut first = metrics(
            "2026-12-05T00:00:00Z",
            "2026-12-05T12:00:00Z",
            "2026-12-05",
            1.0,
        );
        let mut second = metrics(
            "2026-12-05T12:00:00Z",
            "2026-12-05T23:00:00Z",
            "2026-12-05",
            2.0,
        );
        for (report, (count, average, version)) in [
            (&mut first, (1, 0.4, "18.2")),
            (&mut second, (3, 0.8, "18.2.1")),
        ] {
            let EnergyReport::Metrics(metrics) = report else {
                unreachable!()
            };
            metrics.actions[0].count = count;
            metrics.actions[0].average_seconds = average;
            metrics.os_version = version.into();
        }
        let now = "2026-12-07T12:00:00Z".parse().expect("now");
        let days = shareable_days(&[second, first], now);
        assert_eq!(days.len(), 1);
        let action = &days[0].actions[0];
        assert_eq!(action.count, 4);
        assert!((action.cpu_seconds - 1.0).abs() < 1e-9);
        assert!((action.average_seconds - 0.7).abs() < 1e-9);
        assert_eq!(days[0].os_version, "18.2.1", "the later report's");
    }

    #[test]
    fn a_shared_summary_holds_each_completed_day_once() {
        let now = "2026-12-07T12:00:00Z".parse().expect("now");
        let reports = vec![
            metrics(
                "2026-12-04T23:00:00Z",
                "2026-12-05T23:00:00Z",
                "2026-12-05",
                1.0,
            ),
            // A second report for the same day, as after a change of time
            // zone: added up, its versions kept.
            metrics(
                "2026-12-05T23:00:00Z",
                "2026-12-05T23:30:00Z",
                "2026-12-05",
                2.0,
            ),
            // The same period kept twice counts once.
            metrics(
                "2026-12-05T23:00:00Z",
                "2026-12-05T23:30:00Z",
                "2026-12-05",
                2.0,
            ),
            // Kept before summaries carried their day: filed in UTC.
            metrics("2026-12-03T10:00:00Z", "2026-12-04T10:00:00Z", "", 3.0),
            // Not over yet.
            metrics(
                "2026-12-07T00:00:00Z",
                "2026-12-08T00:00:00Z",
                "2026-12-07",
                4.0,
            ),
            EnergyReport::Diagnostics(device_system::DiagnosticsReport {
                begin: "2026-12-05T00:00:00Z".into(),
                end: "2026-12-06T00:00:00Z".into(),
                hangs: 3,
                ..device_system::DiagnosticsReport::default()
            }),
        ];
        let days = shareable_days(&reports, now);
        assert_eq!(
            days.iter()
                .map(|day| (day.day.to_string(), day.totals.cpu_seconds))
                .collect::<Vec<_>>(),
            [
                ("2026-12-03".to_owned(), 3.0),
                ("2026-12-05".to_owned(), 3.0)
            ]
        );
        let day = &days[1];
        assert_eq!(day.model, "iPhone16,1");
        assert_eq!(day.os_version, "18.2");
        assert_eq!(day.app_version, "0.4.0");
        assert_eq!(day.actions[0].name, "sync_push");
        assert_eq!(day.actions[0].count, 6);
        // What goes is the server's schema, nothing more: no histogram,
        // no diagnostics, no payload.
        let sent = serde_json::to_value(day).expect("json");
        let mut keys: Vec<&str> = sent
            .as_object()
            .expect("object")
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "actions",
                "app_version",
                "day",
                "model",
                "os_version",
                "totals"
            ]
        );
        assert!(sent["actions"][0].get("durations").is_none());
    }

    /// The Swift half can only signpost the names it lists, since
    /// `os_signpost` takes a static string: every action must be there.
    #[test]
    fn every_action_has_a_signpost_name_in_the_swift_half() {
        let swift = include_str!("../system/ios/Sources/EnergyReports.swift");
        for action in Action::all() {
            let name = action.name();
            assert!(
                swift.contains(&format!("case \"{name}\": return \"{name}\"")),
                "the Swift half does not signpost {name}"
            );
        }
    }
}
