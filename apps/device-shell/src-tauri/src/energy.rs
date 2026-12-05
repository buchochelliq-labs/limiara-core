//! The app's battery reports (ADR 0024; `docs/operations/battery.md`).
//!
//! - [`QueuedMarks`] hands the controller's and the bridge's action marks
//!   to the platform (MetricKit signposts on iOS) from a thread of its own,
//!   so marking never blocks or slows an action. When the queue is full a
//!   mark is dropped rather than waited for.
//! - `GET /api/device/energy` answers the reports the phone keeps: daily
//!   measurements and diagnostic counts from MetricKit, with each marked
//!   action's totals. They hold measurements and the app's version only,
//!   and never leave the phone from here. They are the device's, not a
//!   member's: like the list of local workspaces, the route answers
//!   whoever uses the app, signed in or not.

use device_system::EnergyReport;
use http::{Method, Response, StatusCode};
use platform_device::marks::{Action, ActionMarks};
use serde_json::json;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, SyncSender, TrySendError};
use std::sync::Arc;

/// The shell route for the reports.
pub const ENERGY_PATH: &str = "/api/device/energy";
/// How long the phone keeps them.
pub const KEEP_DAYS: u32 = 30;
/// Marks waiting for the platform before new ones are dropped.
const QUEUE: usize = 1024;

/// Where the reports come from: the phone's system plugin on iOS.
pub trait EnergySource: Send + Sync {
    fn reports(&self) -> Result<Vec<EnergyReport>, String>;
}

/// Marks handed to `deliver` on a thread of its own.
pub struct QueuedMarks {
    next: AtomicU64,
    queue: SyncSender<(&'static str, bool, u64)>,
}

impl QueuedMarks {
    /// `deliver` gets each mark's action name, whether it begins, and its
    /// id. Its errors are the platform's to log; marks are best effort.
    pub fn new(deliver: impl Fn(&'static str, bool, u64) + Send + 'static) -> Arc<Self> {
        let (queue, marks) = sync_channel::<(&'static str, bool, u64)>(QUEUE);
        let _ = std::thread::Builder::new()
            .name("marks".into())
            .spawn(move || {
                for (action, begin, id) in marks {
                    deliver(action, begin, id);
                }
            });
        Arc::new(Self {
            next: AtomicU64::new(1),
            queue,
        })
    }

    fn send(&self, action: Action, begin: bool, id: u64) {
        match self.queue.try_send((action.name(), begin, id)) {
            Ok(()) | Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => {}
        }
    }
}

impl ActionMarks for QueuedMarks {
    fn begin(&self, action: Action) -> u64 {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        self.send(action, true, id);
        id
    }

    fn end(&self, action: Action, mark: u64) {
        self.send(action, false, mark);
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
    use std::time::Duration;

    #[test]
    fn marks_reach_the_platform_in_order_with_their_ids() {
        let delivered = Arc::new(Mutex::new(Vec::new()));
        let seen = delivered.clone();
        let marks = QueuedMarks::new(move |action, begin, id| {
            seen.lock().expect("marks").push((action, begin, id));
        });
        let first = marks.begin(Action::RecordSave);
        let second = marks.begin(Action::Search);
        marks.end(Action::Search, second);
        marks.end(Action::RecordSave, first);
        assert_ne!(first, second);
        assert_ne!(first, 0, "0 is the platform's null signpost id");
        for _ in 0..100 {
            if delivered.lock().expect("marks").len() == 4 {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            *delivered.lock().expect("marks"),
            vec![
                ("record_save", true, first),
                ("search", true, second),
                ("search", false, second),
                ("record_save", false, first),
            ]
        );
    }

    #[test]
    fn a_full_queue_drops_marks_rather_than_waiting() {
        let (release, wait) = std::sync::mpsc::channel::<()>();
        let wait = Mutex::new(wait);
        let marks = QueuedMarks::new(move |_, _, _| {
            // The platform is stuck on the first mark.
            let _ = wait.lock().map(|wait| wait.recv());
        });
        let started = std::time::Instant::now();
        for _ in 0..(QUEUE * 3) {
            let id = marks.begin(Action::RecordRead);
            marks.end(Action::RecordRead, id);
        }
        assert!(started.elapsed() < Duration::from_secs(2));
        let _ = release.send(());
    }

    struct Reports(Result<Vec<EnergyReport>, String>);

    impl EnergySource for Reports {
        fn reports(&self) -> Result<Vec<EnergyReport>, String> {
            self.0.clone()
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
