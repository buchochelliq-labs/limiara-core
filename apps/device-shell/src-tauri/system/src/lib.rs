//! What the phone tells the app, and asks of it, for local workspaces and
//! the platform's settings (ADR 0024, "Standalone workspaces").
//!
//! On iOS the Swift half (`ios/`):
//! - asks for the owner check (Face ID, Touch ID or the passcode, through
//!   `LAContext`), which every local workspace delete and export passes
//!   first;
//! - shows the export sheet and the file picker, for a local workspace's
//!   manual exports and restore (`FileSheets.swift`);
//! - shows the folder picker, keeps nothing of the folder but the bookmark
//!   it hands back, and writes and deletes backups in that folder under
//!   file coordination, for automatic backups (`BackupFolder.swift`);
//! - gives a directory complete file protection, so its files cannot be
//!   read while the phone is locked;
//! - reports, through [`System::next`], whether the network is metered,
//!   whether the phone is charging, when protected files become unreadable
//!   and readable again, when the app goes to the background (holding a
//!   little background time until the app says it is done), and when the
//!   app's settings change;
//! - reads the app's settings, which the Settings app shows from the
//!   app's Settings bundle;
//! - reads the country chosen as Region in the phone's settings;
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
    /// The app went to the background. The phone holds a little time
    /// until `System::background_done` is called with this `id`, or until
    /// iOS takes it back.
    Background { id: u64 },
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

/// What the folder picker answered.
#[derive(Clone, PartialEq, Eq)]
pub enum FolderPick {
    /// The member chose a folder: the platform's bookmark to it, which
    /// only the platform reads, and its name for display.
    Chosen {
        bookmark: Vec<u8>,
        name: String,
    },
    Cancelled,
    Unavailable {
        message: String,
    },
}

/// Why the phone could not use a chosen folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FolderProblem {
    /// The bookmark no longer resolves, or the folder is gone.
    Gone,
    /// The folder refused the write.
    Refused,
    /// Anything else, with the platform's reason.
    Failed(String),
}

/// What a write left in the folder.
#[derive(Clone, PartialEq, Eq)]
pub struct FolderWritten {
    /// The names of the files in the folder after the write.
    pub names: Vec<String>,
    /// A new bookmark, when the old one resolved but was stale.
    pub refreshed: Option<Vec<u8>>,
}

/// A bookmark as printed: its length only.
struct Redacted(usize);

impl std::fmt::Debug for Redacted {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "<{} bytes>", self.0)
    }
}

impl std::fmt::Debug for FolderPick {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Chosen { bookmark, name } => formatter
                .debug_struct("Chosen")
                .field("bookmark", &Redacted(bookmark.len()))
                .field("name", name)
                .finish(),
            Self::Cancelled => formatter.write_str("Cancelled"),
            Self::Unavailable { message } => formatter
                .debug_struct("Unavailable")
                .field("message", message)
                .finish(),
        }
    }
}

impl std::fmt::Debug for FolderWritten {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("FolderWritten")
            .field("names", &self.names)
            .field(
                "refreshed",
                &self
                    .refreshed
                    .as_ref()
                    .map(|bookmark| Redacted(bookmark.len())),
            )
            .finish()
    }
}

fn decoded(text: &str) -> Option<Vec<u8>> {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.decode(text).ok()
}

fn problem_from(answer: &serde_json::Value) -> FolderProblem {
    match answer.get("outcome").and_then(serde_json::Value::as_str) {
        Some("gone") => FolderProblem::Gone,
        Some("refused") => FolderProblem::Refused,
        _ => FolderProblem::Failed(
            answer
                .get("message")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("the phone answered something else")
                .to_owned(),
        ),
    }
}

/// The folder picker's answer, as the Swift half sends it: `chosen` with
/// the bookmark in base64 and the folder's name. A choice without both is
/// not a choice.
pub fn folder_pick_from(answer: &serde_json::Value) -> FolderPick {
    let text = |key: &str| answer.get(key).and_then(serde_json::Value::as_str);
    match text("outcome") {
        Some("chosen") => match (text("bookmark").and_then(decoded), text("name")) {
            (Some(bookmark), Some(name)) if !bookmark.is_empty() && !name.is_empty() => {
                FolderPick::Chosen {
                    bookmark,
                    name: name.to_owned(),
                }
            }
            _ => FolderPick::Unavailable {
                message: "the phone did not answer a folder".into(),
            },
        },
        Some("cancelled") => FolderPick::Cancelled,
        _ => FolderPick::Unavailable {
            message: text("message")
                .unwrap_or("the folder picker could not be shown")
                .to_owned(),
        },
    }
}

/// A write's answer: `written` with the folder's file names, and a
/// refreshed bookmark if the old one was stale; or why it failed.
pub fn folder_write_from(answer: &serde_json::Value) -> Result<FolderWritten, FolderProblem> {
    if answer.get("outcome").and_then(serde_json::Value::as_str) != Some("written") {
        return Err(problem_from(answer));
    }
    let names = answer
        .get("names")
        .and_then(serde_json::Value::as_array)
        .map(|names| {
            names
                .iter()
                .filter_map(serde_json::Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let refreshed = answer
        .get("refreshed")
        .and_then(serde_json::Value::as_str)
        .and_then(decoded)
        .filter(|bookmark| !bookmark.is_empty());
    Ok(FolderWritten { names, refreshed })
}

/// A delete's answer: `deleted`, or why it failed.
pub fn folder_delete_from(answer: &serde_json::Value) -> Result<(), FolderProblem> {
    if answer.get("outcome").and_then(serde_json::Value::as_str) == Some("deleted") {
        Ok(())
    } else {
        Err(problem_from(answer))
    }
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
    /// The day the period began in the phone's calendar, `yyyy-MM-dd`;
    /// empty in a report kept before summaries carried it.
    pub day: String,
    pub app_version: String,
    /// The iOS version the period was measured on, as MetricKit names it.
    pub os_version: String,
    /// The phone's model identifier, such as `iPhone16,1` (`hw.machine`),
    /// never the name its owner gave it.
    pub model: String,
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

/// How many reports the Swift half wrote to an export file; `None` when
/// its answer does not say.
pub fn energy_export_from(answer: &serde_json::Value) -> Option<usize> {
    answer
        .get("written")
        .and_then(serde_json::Value::as_u64)
        .and_then(|written| usize::try_from(written).ok())
}

/// The reports in what the Swift half answers, skipping any this version
/// does not know. A report kept before summaries named the phone's model
/// and iOS version gets the phone's own, from the answer's `device`.
pub fn energy_reports_from(answer: &serde_json::Value) -> Vec<EnergyReport> {
    let device = |key: &str| {
        answer["device"][key]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    };
    let (model, os_version) = (device("model"), device("os_version"));
    answer
        .get("reports")
        .and_then(serde_json::Value::as_array)
        .map(|reports| {
            reports
                .iter()
                .filter_map(|report| serde_json::from_value(report.clone()).ok())
                .map(|report| match report {
                    EnergyReport::Metrics(mut metrics) => {
                        if metrics.model.is_empty() {
                            metrics.model.clone_from(&model);
                        }
                        if metrics.os_version.is_empty() {
                            metrics.os_version.clone_from(&os_version);
                        }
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

/// Whether `text` is only unreserved characters and whole
/// percent-escapes, so nothing in it can add to a link.
fn encoded_in_full(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'%' => {
                let whole = bytes
                    .get(at + 1..at + 3)
                    .is_some_and(|escape| escape.iter().all(u8::is_ascii_hexdigit));
                if !whole {
                    return false;
                }
                at += 3;
            }
            byte if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') => {
                at += 1;
            }
            _ => return false,
        }
    }
    true
}

/// `text` percent-encoded in full.
fn encode(text: &str) -> String {
    let mut encoded = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            encoded.push(char::from(byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

/// An app that leads the member to a place, turn by turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DirectionsApp {
    /// Apple Maps, which iOS comes with.
    Apple,
    /// Google Maps.
    Google,
    /// Waze.
    Waze,
}

impl DirectionsApp {
    /// Its own name, the same in every language.
    pub fn name(self) -> &'static str {
        match self {
            Self::Apple => "Apple Maps",
            Self::Google => "Google Maps",
            Self::Waze => "Waze",
        }
    }
}

/// Where to: a place on the map, or an address in words. Nothing else of a
/// record can be given.
#[derive(Clone, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum Destination {
    Place(Place),
    Address(Address),
}

/// Coordinates.
#[derive(Clone, Copy, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Place {
    pub latitude: f64,
    pub longitude: f64,
}

/// An address on one line.
#[derive(Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Address {
    pub address: String,
}

/// The place stays out of every log.
impl std::fmt::Debug for Destination {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Destination")
    }
}

/// The most characters of an address in a link.
pub const ADDRESS_MAX: usize = 200;
/// The most bytes of a directions link: what Google Maps documents.
pub const DIRECTIONS_LINK_MAX: usize = 2_048;

/// The links each app documents for driving directions to one place from
/// where the member is, as what stands before and after the place.
const DIRECTIONS_LINKS: [(&str, &str); 4] = [
    ("https://maps.apple.com/?daddr=", "&dirflg=d"),
    (
        "https://www.google.com/maps/dir/?api=1&destination=",
        "&travelmode=driving&dir_action=navigate",
    ),
    ("https://waze.com/ul?ll=", "&navigate=yes"),
    ("https://waze.com/ul?q=", "&navigate=yes"),
];

/// A link that opens directions in one of the [`DirectionsApp`]s, built
/// here from where to and nothing else. It is the only thing
/// [`System::open_directions`] takes, and the phone checks the same shapes
/// again.
#[derive(Clone, PartialEq, Eq)]
pub struct DirectionsLink(String);

/// The place stays out of every log.
impl std::fmt::Debug for DirectionsLink {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("DirectionsLink")
    }
}

/// Where to is neither coordinates on the map nor a short plain address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DestinationError;

impl DirectionsLink {
    /// The link that leads to `to` in `app`.
    pub fn new(app: DirectionsApp, to: &Destination) -> Result<Self, DestinationError> {
        let (text, placed) = match to {
            Destination::Place(Place {
                latitude,
                longitude,
            }) => {
                let on_the_map = latitude.abs() <= 90.0 && longitude.abs() <= 180.0;
                if !on_the_map {
                    return Err(DestinationError);
                }
                (format!("{latitude:.6},{longitude:.6}"), true)
            }
            Destination::Address(Address { address }) => {
                let text = address.trim();
                if text.is_empty()
                    || text.chars().count() > ADDRESS_MAX
                    || text.chars().any(char::is_control)
                {
                    return Err(DestinationError);
                }
                (text.to_owned(), false)
            }
        };
        let (before, after) = match (app, placed) {
            (DirectionsApp::Apple, _) => DIRECTIONS_LINKS[0],
            (DirectionsApp::Google, _) => DIRECTIONS_LINKS[1],
            (DirectionsApp::Waze, true) => DIRECTIONS_LINKS[2],
            (DirectionsApp::Waze, false) => DIRECTIONS_LINKS[3],
        };
        Self::checked(&format!("{before}{}{after}", encode(&text)))
    }

    /// `link`, when it is one of the documented links and nothing else.
    pub fn checked(link: &str) -> Result<Self, DestinationError> {
        let good = link.len() <= DIRECTIONS_LINK_MAX
            && DIRECTIONS_LINKS.iter().any(|(before, after)| {
                link.strip_prefix(before)
                    .and_then(|rest| rest.strip_suffix(after))
                    .is_some_and(|to| !to.is_empty() && encoded_in_full(to))
            });
        good.then(|| Self(link.to_owned())).ok_or(DestinationError)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The most bytes of a message link: a number and 300 characters, each of
/// at most four bytes, percent-encoded.
pub const MESSAGE_LINK_MAX: usize = 4 * 1024;

/// A link that opens Messages with a text written, of the one shape the
/// shell builds: `sms:`, an optional `+` and 7 to 15 digits, `&body=`,
/// and a text of unreserved characters and whole percent-escapes. It is
/// the only thing [`System::open_message`] takes, and the phone checks the
/// same shape again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageLink(String);

/// Why a text is no [`MessageLink`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageLinkError {
    /// Not `sms:<number>&body=<text>`.
    Shape,
    /// Not an optional `+` and 7 to 15 digits.
    Number,
    /// Empty, too long, or not percent-encoded in full.
    Body,
}

impl MessageLink {
    /// `link`, when it is a message link and nothing else.
    pub fn checked(link: &str) -> Result<Self, MessageLinkError> {
        let rest = link.strip_prefix("sms:").ok_or(MessageLinkError::Shape)?;
        let (to, body) = rest.split_once("&body=").ok_or(MessageLinkError::Shape)?;
        let digits = to.strip_prefix('+').unwrap_or(to);
        if !(7..=15).contains(&digits.len()) || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(MessageLinkError::Number);
        }
        if body.is_empty() || link.len() > MESSAGE_LINK_MAX {
            return Err(MessageLinkError::Body);
        }
        if !encoded_in_full(body) {
            return Err(MessageLinkError::Body);
        }
        Ok(Self(link.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// What a call that answers nothing reads as. The native half's
/// `invoke.resolve()` with no value arrives as `null`, which an empty
/// struct refuses, so a call that succeeded would read as failed.
#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
type Done = serde::de::IgnoredAny;

#[cfg(target_os = "ios")]
mod ios {
    use super::{
        Diagnostics, Done, EnergyReport, Event, FolderPick, FolderProblem, FolderWritten,
        OwnerCheck, Picked, Preferences, Shared, SystemError,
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

    fn encoded(bytes: &[u8]) -> String {
        use base64::Engine as _;
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }

    #[derive(Serialize)]
    struct Link<'a> {
        link: &'a str,
    }

    #[derive(Deserialize)]
    struct DirectionsApps {
        apps: Vec<super::DirectionsApp>,
    }

    #[derive(Deserialize)]
    struct Opened {
        opened: bool,
    }

    #[derive(Serialize)]
    struct Background {
        id: u64,
    }

    #[derive(Serialize)]
    struct FolderWrite<'a> {
        bookmark: String,
        path: &'a str,
        name: &'a str,
    }

    #[derive(Serialize)]
    struct FolderDelete<'a> {
        bookmark: String,
        names: &'a [String],
    }

    #[derive(Deserialize)]
    struct Available {
        available: bool,
    }

    #[derive(Deserialize)]
    struct RegionAnswer {
        #[serde(default)]
        region: Option<String>,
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

        /// Opens the phone's Messages with `link`: whether the phone took
        /// it. Only a checked message link can be given.
        pub fn open_message(&self, link: &super::MessageLink) -> Result<bool, SystemError> {
            self.0
                .run_mobile_plugin::<Opened>(
                    "openMessage",
                    Link {
                        link: link.as_str(),
                    },
                )
                .map(|answer| answer.opened)
                .map_err(failed)
        }

        /// The directions apps on this phone, Apple Maps first.
        pub fn directions_apps(&self) -> Result<Vec<super::DirectionsApp>, SystemError> {
            self.0
                .run_mobile_plugin::<DirectionsApps>("directionsApps", ())
                .map(|answer| answer.apps)
                .map_err(failed)
        }

        /// Opens directions with `link`: whether the phone took it. Only a
        /// checked directions link can be given.
        pub fn open_directions(&self, link: &super::DirectionsLink) -> Result<bool, SystemError> {
            self.0
                .run_mobile_plugin::<Opened>(
                    "openDirections",
                    Link {
                        link: link.as_str(),
                    },
                )
                .map(|answer| answer.opened)
                .map_err(failed)
        }

        /// The app's settings now.
        pub fn preferences(&self) -> Result<Preferences, SystemError> {
            self.0
                .run_mobile_plugin::<Preferences>("preferences", ())
                .map_err(failed)
        }

        /// The country chosen as Region in the phone's settings, as iOS
        /// names it, unchecked; `None` when none is. Not where the phone
        /// is, nor its language.
        pub fn region(&self) -> Result<Option<String>, SystemError> {
            self.0
                .run_mobile_plugin::<RegionAnswer>("region", ())
                .map(|answer| answer.region)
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
        /// everything already in it but the contents of folders named
        /// `*.files`, each of which is protected by a call of its own.
        pub fn protect(&self, path: &str) -> Result<(), SystemError> {
            self.0
                .run_mobile_plugin::<Done>("protect", Path { path })
                .map(|_| ())
                .map_err(failed)
        }

        /// Makes `path` a directory whose new files the app can make while
        /// the phone is locked, once it was unlocked since it started. For
        /// files that hold nothing.
        pub fn writable_while_locked(&self, path: &str) -> Result<(), SystemError> {
            self.0
                .run_mobile_plugin::<Done>("writableWhileLocked", Path { path })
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

        /// Asks the member to choose a folder through the system's
        /// picker, and answers a bookmark to it.
        pub fn choose_folder(&self) -> Result<FolderPick, SystemError> {
            self.0
                .run_mobile_plugin::<serde_json::Value>("chooseFolder", ())
                .map(|answer| super::folder_pick_from(&answer))
                .map_err(failed)
        }

        /// Copies the file at `path` into the folder `bookmark` names, as
        /// `<name>.partial` renamed to `name` once complete.
        pub fn write_to_folder(
            &self,
            bookmark: &[u8],
            path: &str,
            name: &str,
        ) -> Result<Result<FolderWritten, FolderProblem>, SystemError> {
            self.0
                .run_mobile_plugin::<serde_json::Value>(
                    "writeToFolder",
                    FolderWrite {
                        bookmark: encoded(bookmark),
                        path,
                        name,
                    },
                )
                .map(|answer| super::folder_write_from(&answer))
                .map_err(failed)
        }

        /// Deletes the files `names` from the folder `bookmark` names.
        pub fn delete_from_folder(
            &self,
            bookmark: &[u8],
            names: &[String],
        ) -> Result<Result<(), FolderProblem>, SystemError> {
            self.0
                .run_mobile_plugin::<serde_json::Value>(
                    "deleteFromFolder",
                    FolderDelete {
                        bookmark: encoded(bookmark),
                        names,
                    },
                )
                .map(|answer| super::folder_delete_from(&answer))
                .map_err(failed)
        }

        /// Gives back the background time the phone held when the app
        /// went to the background.
        pub fn background_done(&self, id: u64) -> Result<(), SystemError> {
            self.0
                .run_mobile_plugin::<Done>("backgroundDone", Background { id })
                .map(|_| ())
                .map_err(failed)
        }

        /// Writes the reports the phone keeps, with MetricKit's own
        /// payloads, to `path`, and answers how many it holds.
        pub fn energy_export(&self, path: &str) -> Result<usize, SystemError> {
            self.0
                .run_mobile_plugin::<serde_json::Value>("energyExport", Path { path })
                .map_err(failed)
                .and_then(|answer| {
                    super::energy_export_from(&answer)
                        .ok_or_else(|| SystemError("the export's answer was not understood".into()))
                })
        }

        /// The MetricKit reports the phone keeps, newest first.
        pub fn energy_reports(&self) -> Result<Vec<EnergyReport>, SystemError> {
            self.0
                .run_mobile_plugin::<serde_json::Value>("energyReports", ())
                .map(|answer| super::energy_reports_from(&answer))
                .map_err(failed)
        }

        /// Applies the member's appearance to the app's windows (ADR 0047
        /// §7): the mode and four `#rrggbb` colours the shell checked.
        pub fn appearance(&self, appearance: &impl Serialize) -> Result<(), SystemError> {
            self.0
                .run_mobile_plugin::<Done>("appearance", appearance)
                .map(|_| ())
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

    #[test]
    fn a_message_link_is_one_number_and_an_encoded_text() {
        for link in [
            "sms:+351912345678&body=Hi%20Maria%2C%20on%20my%20way.",
            "sms:9123456&body=a",
            "sms:912345678&body=%C3%A1%e2%80%8d~_-.",
        ] {
            assert_eq!(
                MessageLink::checked(link).map(|l| l.as_str().to_owned()),
                Ok(link.to_owned())
            );
        }
        for (link, why) in [
            ("tel:+351912345678&body=x", MessageLinkError::Shape),
            ("SMS:912345678&body=x", MessageLinkError::Shape),
            (" sms:912345678&body=x", MessageLinkError::Shape),
            ("sms:912345678", MessageLinkError::Shape),
            ("sms:912345678?body=x", MessageLinkError::Shape),
            (
                "https://example.test/?sms:912345678&body=x",
                MessageLinkError::Shape,
            ),
            ("sms://912345678&body=x", MessageLinkError::Number),
            ("sms:12&body=x", MessageLinkError::Number),
            ("sms:912345678,913000000&body=x", MessageLinkError::Number),
            ("sms:+351 912345678&body=x", MessageLinkError::Number),
            ("sms:1234567890123456&body=x", MessageLinkError::Number),
            ("sms:912345678&body=", MessageLinkError::Body),
            ("sms:912345678&body=a b", MessageLinkError::Body),
            ("sms:912345678&body=a&to=1", MessageLinkError::Body),
            ("sms:912345678&body=a&body=b", MessageLinkError::Body),
            // A lone or a broken escape.
            ("sms:912345678&body=100%", MessageLinkError::Body),
            ("sms:912345678&body=%2", MessageLinkError::Body),
            ("sms:912345678&body=%zz", MessageLinkError::Body),
            ("sms:912345678&body=%2G", MessageLinkError::Body),
            ("sms:912345678&body=\u{e1}", MessageLinkError::Body),
        ] {
            assert_eq!(MessageLink::checked(link), Err(why), "{link}");
        }
        let long = format!("sms:912345678&body={}", "a".repeat(MESSAGE_LINK_MAX));
        assert_eq!(MessageLink::checked(&long), Err(MessageLinkError::Body));
    }

    fn to(text: &str) -> Result<Destination, serde_json::Error> {
        serde_json::from_str(text)
    }

    #[test]
    fn directions_open_in_each_app_through_its_documented_link() {
        let place = to(r#"{"latitude":38.7106,"longitude":-9.14234567}"#).expect("a place");
        let address = to(r#"{"address":"Rua São João 5, Lisboa & Co"}"#).expect("an address");
        for (app, by_place, by_address) in [
            (
                DirectionsApp::Apple,
                "https://maps.apple.com/?daddr=38.710600%2C-9.142346&dirflg=d",
                "https://maps.apple.com/?daddr=Rua%20S%C3%A3o%20Jo%C3%A3o%205%2C%20Lisboa%20%26%20Co&dirflg=d",
            ),
            (
                DirectionsApp::Google,
                "https://www.google.com/maps/dir/?api=1&destination=38.710600%2C-9.142346&travelmode=driving&dir_action=navigate",
                "https://www.google.com/maps/dir/?api=1&destination=Rua%20S%C3%A3o%20Jo%C3%A3o%205%2C%20Lisboa%20%26%20Co&travelmode=driving&dir_action=navigate",
            ),
            (
                DirectionsApp::Waze,
                "https://waze.com/ul?ll=38.710600%2C-9.142346&navigate=yes",
                "https://waze.com/ul?q=Rua%20S%C3%A3o%20Jo%C3%A3o%205%2C%20Lisboa%20%26%20Co&navigate=yes",
            ),
        ] {
            for (destination, link) in [(&place, by_place), (&address, by_address)] {
                let built = DirectionsLink::new(app, destination).expect("a link");
                assert_eq!(built.as_str(), link);
                assert_eq!(DirectionsLink::checked(link), Ok(built.clone()));
                assert!(!format!("{built:?} {destination:?}").contains("38"));
            }
        }
    }

    #[test]
    fn only_a_place_or_a_short_address_makes_directions() {
        // Nothing else of a record can be handed over with either.
        for text in [
            r#"{"address":"Rua 1","name":"Maria"}"#,
            r#"{"latitude":1,"longitude":2,"label":"Maria"}"#,
            r#"{"latitude":1}"#,
            r#"{"link":"https://example.test"}"#,
        ] {
            assert!(to(text).is_err(), "{text}");
        }
        let long = "a".repeat(ADDRESS_MAX + 1);
        for destination in [
            Destination::Place(Place {
                latitude: 91.0,
                longitude: 0.0,
            }),
            Destination::Place(Place {
                latitude: f64::NAN,
                longitude: 0.0,
            }),
            Destination::Address(Address {
                address: "  ".into(),
            }),
            Destination::Address(Address {
                address: "Rua\n1".into(),
            }),
            Destination::Address(Address { address: long }),
        ] {
            let refused = DirectionsLink::new(DirectionsApp::Apple, &destination);
            assert_eq!(refused, Err(DestinationError));
        }
        for link in [
            "https://maps.apple.com/?daddr=&dirflg=d",
            "https://maps.apple.com/?daddr=a",
            "https://maps.apple.com/?daddr=a&q=Maria&dirflg=d",
            "https://maps.apple.com.example.test/?daddr=a&dirflg=d",
            "http://maps.apple.com/?daddr=a&dirflg=d",
            "https://waze.com/ul?ll=1,2&navigate=yes",
            "https://waze.com/ul?q=a%2&navigate=yes",
            "waze://?q=a&navigate=yes",
            "sms:912345678&body=x",
        ] {
            assert_eq!(
                DirectionsLink::checked(link),
                Err(DestinationError),
                "{link}"
            );
        }
    }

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
    fn a_bookmark_is_never_printed() {
        let pick = FolderPick::Chosen {
            bookmark: b"secret-bookmark".to_vec(),
            name: "Backups".into(),
        };
        let written = FolderWritten {
            names: vec!["a".into()],
            refreshed: Some(b"secret-bookmark".to_vec()),
        };
        for printed in [format!("{pick:?}"), format!("{written:?}")] {
            assert!(!printed.contains("secret"), "{printed}");
            assert!(printed.contains("<15 bytes>"), "{printed}");
        }
    }

    #[test]
    fn the_folder_calls_answers_read_as_outcomes() {
        // "bookmark" in base64 is "Ym9va21hcms=".
        assert_eq!(
            folder_pick_from(
                &json!({"outcome": "chosen", "bookmark": "Ym9va21hcms=", "name": "Backups"})
            ),
            FolderPick::Chosen {
                bookmark: b"bookmark".to_vec(),
                name: "Backups".into()
            }
        );
        assert_eq!(
            folder_pick_from(&json!({"outcome": "cancelled"})),
            FolderPick::Cancelled
        );
        // A choice without a readable bookmark or a name is not a choice.
        for answer in [
            json!({"outcome": "chosen", "bookmark": "not base64!", "name": "Backups"}),
            json!({"outcome": "chosen", "bookmark": "", "name": "Backups"}),
            json!({"outcome": "chosen", "bookmark": "Ym9va21hcms="}),
            json!({"outcome": "chosen", "bookmark": "Ym9va21hcms=", "name": ""}),
            json!({"outcome": "maybe"}),
        ] {
            assert!(
                matches!(folder_pick_from(&answer), FolderPick::Unavailable { .. }),
                "{answer}"
            );
        }

        assert_eq!(
            folder_write_from(
                &json!({"outcome": "written", "names": ["a", "b"], "refreshed": "Ym9va21hcms="})
            ),
            Ok(FolderWritten {
                names: vec!["a".into(), "b".into()],
                refreshed: Some(b"bookmark".to_vec())
            })
        );
        assert_eq!(
            folder_write_from(&json!({"outcome": "written", "names": []})),
            Ok(FolderWritten {
                names: vec![],
                refreshed: None
            })
        );
        assert_eq!(
            folder_write_from(&json!({"outcome": "gone"})),
            Err(FolderProblem::Gone)
        );
        assert_eq!(
            folder_write_from(&json!({"outcome": "refused"})),
            Err(FolderProblem::Refused)
        );
        assert_eq!(
            folder_write_from(&json!({"outcome": "failed", "message": "full"})),
            Err(FolderProblem::Failed("full".into()))
        );
        assert_eq!(folder_delete_from(&json!({"outcome": "deleted"})), Ok(()));
        assert_eq!(
            folder_delete_from(&json!({"outcome": "gone"})),
            Err(FolderProblem::Gone)
        );
        assert!(matches!(
            folder_delete_from(&serde_json::Value::Null),
            Err(FolderProblem::Failed(_))
        ));
    }

    #[test]
    fn the_swift_halfs_events_read_as_events() {
        assert_eq!(
            serde_json::from_value::<Event>(json!({"kind": "background", "id": 3})).ok(),
            Some(Event::Background { id: 3 })
        );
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

    #[test]
    fn a_report_names_the_phone_it_was_measured_on() {
        let answer = json!({
            "reports": [
                {"kind": "metrics", "begin": "2026-12-04T23:00:00Z", "day": "2026-12-05",
                 "os_version": "iPhone OS 18.2 (22C152)", "model": "iPhone16,1"},
                // Kept before summaries named the phone.
                {"kind": "metrics", "begin": "2026-12-03T23:00:00Z"},
            ],
            "device": {"model": "iPhone17,3", "os_version": "18.3.0"},
        });
        let reports = energy_reports_from(&answer);
        let named: Vec<_> = reports
            .iter()
            .map(|report| match report {
                EnergyReport::Metrics(metrics) => (
                    metrics.day.as_str(),
                    metrics.model.as_str(),
                    metrics.os_version.as_str(),
                ),
                EnergyReport::Diagnostics(_) => ("", "", ""),
            })
            .collect();
        assert_eq!(
            named,
            [
                ("2026-12-05", "iPhone16,1", "iPhone OS 18.2 (22C152)"),
                ("", "iPhone17,3", "18.3.0"),
            ]
        );
    }

    #[test]
    fn the_swift_halfs_export_answers_how_many_it_wrote() {
        assert_eq!(energy_export_from(&json!({"written": 3})), Some(3));
        assert_eq!(energy_export_from(&json!({"written": 0})), Some(0));
        assert_eq!(energy_export_from(&json!({"written": -1})), None);
        assert_eq!(energy_export_from(&json!({})), None);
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
