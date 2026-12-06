//! What the phone tells the app, and asks of it, for local workspaces and
//! the platform's settings (ADR 0024, "Standalone workspaces").
//!
//! On iOS the Swift half (`ios/`):
//! - asks for the owner check (Face ID, Touch ID or the passcode, through
//!   `LAContext`), which every local workspace delete and export passes
//!   first;
//! - shows the export sheet and the file picker, for a local workspace's
//!   manual exports and restore (`FileSheets.swift`);
//! - gives a directory complete file protection, so its files cannot be
//!   read while the phone is locked;
//! - reports, through [`System::next`], whether the network is metered,
//!   whether the phone is charging, when protected files become unreadable
//!   and readable again, and when the app's settings change;
//! - reads the app's settings, which the Settings app shows from the
//!   app's Settings bundle;
//! - writes the diagnostics the Settings app shows: counts and times,
//!   never names, ids or anything from a workspace;
//! - marks the app's actions with MetricKit signposts ([`signpost`],
//!   called directly at each action's boundaries), and keeps the reports
//!   MetricKit delivers, at most once a day, for 30 days on the phone
//!   ([`EnergyReport`]; `docs/operations/battery.md`).
//!
//! Elsewhere the plugin does nothing, and `System` does not exist.

use serde::{Deserialize, Serialize};
use tauri::plugin::{Builder, TauriPlugin};
use tauri::Runtime;

/// The plugin's name; Tauri derives the `links` key from it.
pub const NAME: &str = "device-system";

/// The platform's message when the plugin could not be reached.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemError(pub String);

impl std::fmt::Display for SystemError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for SystemError {}

/// The app's settings, as the member set them in the Settings app. They
/// are preferences only: no secret and no security switch is among them.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Preferences {
    /// The workspace address the sign-in screen suggests.
    #[serde(default)]
    pub server_address: Option<String>,
    /// Sync on mobile data too, rather than waiting for another network.
    #[serde(default = "yes")]
    pub sync_on_mobile_data: bool,
    /// Open the local workspace used last when the app starts.
    #[serde(default)]
    pub start_in_local_workspace: bool,
    /// Sync only while the phone is charging.
    #[serde(default)]
    pub sync_only_while_charging: bool,
    /// Remind the member, each time a local workspace opens, that it has
    /// no backup.
    #[serde(default = "yes")]
    pub remind_no_backup: bool,
    /// The name the form for a new local workspace starts with.
    #[serde(default)]
    pub default_owner_name: Option<String>,
}

fn yes() -> bool {
    true
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            server_address: None,
            sync_on_mobile_data: true,
            start_in_local_workspace: false,
            sync_only_while_charging: false,
            remind_no_backup: true,
            default_owner_name: None,
        }
    }
}

/// What the phone reported.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Event {
    /// The network changed: `metered` is mobile data or a personal
    /// hotspot.
    Network { metered: bool },
    /// The phone started or stopped charging (charging or full).
    Power { charging: bool },
    /// Files under complete protection became unreadable (the phone is
    /// locking) or readable again.
    ProtectedData { available: bool },
    /// The member changed the app's settings.
    Preferences(Preferences),
}

/// What the owner check answered.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum OwnerCheck {
    Passed,
    /// Cancelled or failed.
    Declined,
    /// The phone has no passcode, or cannot ask now.
    Unavailable {
        message: String,
    },
}

/// What the export sheet answered.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum Shared {
    Shared,
    Cancelled,
    Unavailable { message: String },
}

/// What the file picker answered: `path` is the picker's copy in the
/// app's container.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum Picked {
    Picked { path: String },
    Cancelled,
    Unavailable { message: String },
}

/// The diagnostics the Settings app shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Diagnostics {
    /// How many local workspaces the device keeps.
    pub local_workspaces: usize,
    /// When a synced workspace last synced, in RFC 3339, if one is open.
    pub last_synced_at: Option<String>,
    /// The bytes the app's workspaces take on the phone, synced and local.
    pub storage_bytes: u64,
}

/// A report MetricKit delivered and the phone kept: measurements and the
/// app's version only, never anything from a workspace.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EnergyReport {
    /// A day's measurements, with each marked action's.
    Metrics(MetricsReport),
    /// A day's diagnostics: how many of each kind iOS recorded.
    Diagnostics(DiagnosticsReport),
}

/// A day's measurements (MetricKit's `MXMetricPayload`).
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct MetricsReport {
    /// When the period began and ended, in RFC 3339.
    pub begin: String,
    pub end: String,
    pub app_version: String,
    pub cpu_seconds: f64,
    pub gpu_seconds: f64,
    pub foreground_seconds: f64,
    pub background_seconds: f64,
    pub written_bytes: f64,
    pub wifi_up_bytes: f64,
    pub wifi_down_bytes: f64,
    pub cellular_up_bytes: f64,
    pub cellular_down_bytes: f64,
    /// Each marked action's totals over the period.
    pub actions: Vec<ActionReport>,
}

/// One marked action's totals over a period (MetricKit's signpost
/// metrics).
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct ActionReport {
    /// The action's name (`platform_device::marks::Action::name`).
    pub name: String,
    pub count: u64,
    pub cpu_seconds: f64,
    pub written_bytes: f64,
    pub average_memory_bytes: f64,
    /// The mean duration over every sample, from [`Self::durations`].
    pub average_seconds: f64,
    /// The duration histogram as MetricKit gives it. Read from the Swift
    /// half and averaged into `average_seconds`; not passed on.
    #[serde(skip_serializing)]
    pub durations: Vec<DurationBucket>,
}

/// One bucket of a duration histogram: the range it covers, in seconds,
/// and how many samples fell in it.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct DurationBucket {
    pub start_seconds: f64,
    pub end_seconds: f64,
    pub count: u64,
}

/// The mean of a duration histogram, from its buckets' midpoints weighted
/// by their samples; 0 without samples.
pub fn mean_seconds(buckets: &[DurationBucket]) -> f64 {
    let samples = buckets
        .iter()
        .fold(0u64, |samples, bucket| samples.saturating_add(bucket.count));
    if samples == 0 {
        return 0.0;
    }
    let total: f64 = buckets
        .iter()
        .map(|bucket| (bucket.start_seconds + bucket.end_seconds) / 2.0 * bucket.count as f64)
        .sum();
    let mean = total / samples as f64;
    if mean.is_finite() {
        mean
    } else {
        0.0
    }
}

/// A day's diagnostics (MetricKit's `MXDiagnosticPayload`, iOS 14 and
/// later): counts only.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub struct DiagnosticsReport {
    pub begin: String,
    pub end: String,
    pub cpu_exceptions: u64,
    pub disk_write_exceptions: u64,
    pub hangs: u64,
    pub crashes: u64,
}

/// The reports in what the Swift half answers, skipping any this version
/// does not know.
pub fn energy_reports_from(answer: &serde_json::Value) -> Vec<EnergyReport> {
    answer
        .get("reports")
        .and_then(serde_json::Value::as_array)
        .map(|reports| {
            reports
                .iter()
                .filter_map(|report| serde_json::from_value(report.clone()).ok())
                .map(|report| match report {
                    EnergyReport::Metrics(mut metrics) => {
                        for action in &mut metrics.actions {
                            if !action.durations.is_empty() {
                                action.average_seconds = mean_seconds(&action.durations);
                            }
                        }
                        EnergyReport::Metrics(metrics)
                    }
                    other => other,
                })
                .collect()
        })
        .unwrap_or_default()
}

/// What a call that answers nothing reads as. The native half's
/// `invoke.resolve()` with no value arrives as `null`, which an empty
/// struct refuses, so a call that succeeded would read as failed.
#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
type Done = serde::de::IgnoredAny;

#[cfg(target_os = "ios")]
mod ios {
    use super::{
        Diagnostics, Done, EnergyReport, Event, OwnerCheck, Picked, Preferences, Shared,
        SystemError,
    };
    use serde::{Deserialize, Serialize};
    use tauri::Runtime;

    #[derive(Serialize)]
    struct Reason<'a> {
        reason: &'a str,
    }

    #[derive(Serialize)]
    struct Path<'a> {
        path: &'a str,
    }

    #[derive(Deserialize)]
    struct Available {
        available: bool,
    }

    /// The plugin's handle. Calls block until the platform answers, so the
    /// app calls them from a thread of its own or a blocking task.
    pub struct System<R: Runtime>(pub(crate) tauri::plugin::PluginHandle<R>);

    impl<R: Runtime> std::fmt::Debug for System<R> {
        fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("System")
        }
    }

    impl<R: Runtime> Clone for System<R> {
        fn clone(&self) -> Self {
            Self(self.0.clone())
        }
    }

    fn failed(error: impl std::fmt::Display) -> SystemError {
        SystemError(error.to_string())
    }

    impl<R: Runtime> System<R> {
        /// Waits for the phone's next event.
        pub fn next(&self) -> Result<Event, SystemError> {
            self.0
                .run_mobile_plugin::<Event>("next", ())
                .map_err(failed)
        }

        /// The app's settings now.
        pub fn preferences(&self) -> Result<Preferences, SystemError> {
            self.0
                .run_mobile_plugin::<Preferences>("preferences", ())
                .map_err(failed)
        }

        /// Whether the phone can ask for the owner check.
        pub fn owner_check_available(&self) -> Result<bool, SystemError> {
            self.0
                .run_mobile_plugin::<Available>("ownerCheckAvailable", ())
                .map(|answer| answer.available)
                .map_err(failed)
        }

        /// Asks for the owner check, showing `reason`.
        pub fn verify_owner(&self, reason: &str) -> Result<OwnerCheck, SystemError> {
            self.0
                .run_mobile_plugin::<OwnerCheck>("verifyOwner", Reason { reason })
                .map_err(failed)
        }

        /// Makes `path` a directory under complete file protection, with
        /// everything already in it.
        pub fn protect(&self, path: &str) -> Result<(), SystemError> {
            self.0
                .run_mobile_plugin::<Done>("protect", Path { path })
                .map(|_| ())
                .map_err(failed)
        }

        /// Offers the file at `path` through the system's export sheet,
        /// and answers once the member closes it.
        pub fn share(&self, path: &str) -> Result<Shared, SystemError> {
            self.0
                .run_mobile_plugin::<Shared>("share", Path { path })
                .map_err(failed)
        }

        /// Asks the member to pick a file through the system's picker.
        pub fn pick_file(&self) -> Result<Picked, SystemError> {
            self.0
                .run_mobile_plugin::<Picked>("pickFile", ())
                .map_err(failed)
        }

        /// The MetricKit reports the phone keeps, newest first.
        pub fn energy_reports(&self) -> Result<Vec<EnergyReport>, SystemError> {
            self.0
                .run_mobile_plugin::<serde_json::Value>("energyReports", ())
                .map(|answer| super::energy_reports_from(&answer))
                .map_err(failed)
        }

        /// Writes the diagnostics the Settings app shows.
        pub fn report(&self, diagnostics: &Diagnostics) -> Result<(), SystemError> {
            self.0
                .run_mobile_plugin::<Done>("report", diagnostics)
                .map(|_| ())
                .map_err(failed)
        }
    }
}

#[cfg(target_os = "ios")]
pub use ios::System;

/// Begins or ends the MetricKit signpost for `action`, a name from the
/// platform's fixed list; `id` tells overlapping actions apart. It calls
/// the Swift half directly, on this thread and at once, since MetricKit
/// measures between the two calls: through the plugin's queue they would
/// land when it is delivered, not when the action begins or ends. It is
/// quick and never blocks.
#[cfg(target_os = "ios")]
pub fn signpost(action: &str, begin: bool, id: u64) {
    ios_binding::signpost(action, begin, id);
}

/// The Swift entry points the iOS half exports, declared through FFI: the
/// crate's only `unsafe`, as in the other plugins.
#[cfg(target_os = "ios")]
#[allow(unsafe_code)]
mod ios_binding {
    tauri::ios_plugin_binding!(init_plugin_device_system);

    extern "C" {
        /// `EnergyReports.swift`: reads `length` bytes from `name` during
        /// the call and keeps nothing.
        fn device_system_signpost(name: *const u8, length: usize, begin: bool, id: u64);
    }

    /// The generated binding is private to this module; Tauri calls it.
    pub(super) fn entry_point() -> unsafe fn() -> *const std::ffi::c_void {
        init_plugin_device_system
    }

    pub(super) fn signpost(action: &str, begin: bool, id: u64) {
        // SAFETY: the pointer and length describe `action`, which outlives
        // the call; the Swift half only reads that many bytes, during it.
        unsafe { device_system_signpost(action.as_ptr(), action.len(), begin, id) }
    }
}

/// The plugin. On iOS it registers the Swift half and manages a `System`;
/// elsewhere it does nothing.
pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new(NAME)
        .setup(|_app, _api| {
            #[cfg(target_os = "ios")]
            {
                use tauri::Manager;
                let handle = _api.register_ios_plugin(ios_binding::entry_point())?;
                _app.manage(ios::System(handle));
            }
            Ok(())
        })
        .build()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The native half answers a call that returns nothing with `null`
    /// (Swift's `invoke.resolve()`), or `{}`: both are success.
    #[test]
    fn an_empty_answer_reads_as_done() {
        assert!(serde_json::from_value::<Done>(serde_json::Value::Null).is_ok());
        assert!(serde_json::from_value::<Done>(serde_json::json!({})).is_ok());
    }

    #[test]
    fn the_file_sheets_answers_read_as_outcomes() {
        assert_eq!(
            serde_json::from_value::<Shared>(json!({"outcome": "shared"})).ok(),
            Some(Shared::Shared)
        );
        assert_eq!(
            serde_json::from_value::<Shared>(json!({"outcome": "unavailable", "message": "no"}))
                .ok(),
            Some(Shared::Unavailable {
                message: "no".into()
            })
        );
        assert_eq!(
            serde_json::from_value::<Picked>(json!({"outcome": "picked", "path": "/tmp/a"})).ok(),
            Some(Picked::Picked {
                path: "/tmp/a".into()
            })
        );
        assert_eq!(
            serde_json::from_value::<Picked>(json!({"outcome": "cancelled"})).ok(),
            Some(Picked::Cancelled)
        );
        // Anything else is not a pick.
        assert!(serde_json::from_value::<Picked>(json!({"outcome": "picked"})).is_err());
    }

    #[test]
    fn the_swift_halfs_events_read_as_events() {
        assert_eq!(
            serde_json::from_value::<Event>(json!({"kind": "network", "metered": true})).ok(),
            Some(Event::Network { metered: true })
        );
        assert_eq!(
            serde_json::from_value::<Event>(json!({"kind": "power", "charging": false})).ok(),
            Some(Event::Power { charging: false })
        );
        assert_eq!(
            serde_json::from_value::<Event>(json!({"kind": "protected_data", "available": false}))
                .ok(),
            Some(Event::ProtectedData { available: false })
        );
        assert_eq!(
            serde_json::from_value::<Event>(json!({
                "kind": "preferences",
                "server_address": "https://limiara.example/workspaces/1",
                "sync_on_mobile_data": false,
                "start_in_local_workspace": true,
                "sync_only_while_charging": true,
                "remind_no_backup": false,
                "default_owner_name": "Ada Lovelace",
            }))
            .ok(),
            Some(Event::Preferences(Preferences {
                server_address: Some("https://limiara.example/workspaces/1".into()),
                sync_on_mobile_data: false,
                start_in_local_workspace: true,
                sync_only_while_charging: true,
                remind_no_backup: false,
                default_owner_name: Some("Ada Lovelace".into()),
            }))
        );
    }

    #[test]
    fn the_swift_halfs_reports_read_as_reports() {
        let answer = json!({"reports": [
            {
                "kind": "metrics", "begin": "2026-12-04T00:00:00Z", "end": "2026-12-05T00:00:00Z",
                "app_version": "0.1.0", "cpu_seconds": 42.5, "cellular_down_bytes": 1048576.0,
                "actions": [{"name": "sync_push", "count": 12, "cpu_seconds": 0.8,
                             "written_bytes": 4096.0, "average_memory_bytes": 1.0e7,
                             "average_seconds": 0.2}],
            },
            {"kind": "diagnostics", "begin": "2026-12-04T00:00:00Z", "end": "2026-12-05T00:00:00Z", "hangs": 1},
            // A kind a later app version adds is skipped, not an error.
            {"kind": "thermal", "begin": "2026-12-04T00:00:00Z"},
        ]});
        let reports = energy_reports_from(&answer);
        assert_eq!(reports.len(), 2);
        let EnergyReport::Metrics(metrics) = &reports[0] else {
            panic!("{reports:?}");
        };
        assert_eq!(metrics.cpu_seconds, 42.5);
        assert_eq!(metrics.wifi_up_bytes, 0.0);
        assert_eq!(metrics.actions[0].name, "sync_push");
        assert_eq!(metrics.actions[0].count, 12);
        assert_eq!(
            reports[1],
            EnergyReport::Diagnostics(DiagnosticsReport {
                begin: "2026-12-04T00:00:00Z".into(),
                end: "2026-12-05T00:00:00Z".into(),
                hangs: 1,
                ..DiagnosticsReport::default()
            })
        );
        assert!(energy_reports_from(&json!({})).is_empty());
    }

    /// `totalBucketCount` is MetricKit's number of buckets, not of
    /// samples: the mean divides by the samples in them.
    #[test]
    fn a_duration_histogram_averages_over_its_samples() {
        let bucket = |start_seconds, end_seconds, count| DurationBucket {
            start_seconds,
            end_seconds,
            count,
        };
        // One bucket of 100 samples around 0.1 s averages 0.1 s, not 10 s.
        assert!((mean_seconds(&[bucket(0.05, 0.15, 100)]) - 0.1).abs() < 1e-9);
        // 3 samples around 0.1 s and 1 around 0.5 s: 0.2 s.
        assert!((mean_seconds(&[bucket(0.0, 0.2, 3), bucket(0.4, 0.6, 1)]) - 0.2).abs() < 1e-9);
        assert_eq!(mean_seconds(&[]), 0.0);
        assert_eq!(mean_seconds(&[bucket(0.0, 1.0, 0)]), 0.0);
        assert_eq!(mean_seconds(&[bucket(f64::MAX, f64::MAX, 2)]), 0.0);
        // A count no histogram holds does not overflow.
        assert!(mean_seconds(&[bucket(0.0, 0.2, u64::MAX), bucket(0.0, 0.2, 1)]).is_finite());

        // As the Swift half sends them: the buckets become the mean, and
        // only the mean is passed on.
        let reports = energy_reports_from(&json!({"reports": [{
            "kind": "metrics", "begin": "2026-12-04T00:00:00Z",
            "actions": [{"name": "record_read", "count": 100,
                         "durations": [{"start_seconds": 0.05, "end_seconds": 0.15, "count": 100}]}],
        }]}));
        let EnergyReport::Metrics(metrics) = &reports[0] else {
            panic!("{reports:?}");
        };
        assert!((metrics.actions[0].average_seconds - 0.1).abs() < 1e-9);
        let passed_on = serde_json::to_value(&metrics.actions[0]).expect("json");
        assert!(passed_on.get("durations").is_none(), "{passed_on}");
        assert!((passed_on["average_seconds"].as_f64().unwrap_or_default() - 0.1).abs() < 1e-9);
    }

    #[test]
    fn settings_never_set_read_as_the_defaults() {
        assert_eq!(
            serde_json::from_value::<Preferences>(json!({})).ok(),
            Some(Preferences::default())
        );
        assert!(Preferences::default().sync_on_mobile_data);
        assert!(Preferences::default().remind_no_backup);
        assert!(!Preferences::default().sync_only_while_charging);
    }

    #[test]
    fn the_owner_checks_answers_read_as_verdicts() {
        assert_eq!(
            serde_json::from_value::<OwnerCheck>(json!({"outcome": "passed"})).ok(),
            Some(OwnerCheck::Passed)
        );
        assert_eq!(
            serde_json::from_value::<OwnerCheck>(json!({"outcome": "declined"})).ok(),
            Some(OwnerCheck::Declined)
        );
        assert_eq!(
            serde_json::from_value::<OwnerCheck>(
                json!({"outcome": "unavailable", "message": "no passcode"})
            )
            .ok(),
            Some(OwnerCheck::Unavailable {
                message: "no passcode".into()
            })
        );
        // Anything else is not a pass.
        assert!(serde_json::from_value::<OwnerCheck>(json!({"outcome": "maybe"})).is_err());
    }
}
