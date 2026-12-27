//! The activity in progress on the phone's lock screen (ADR 0054), for the
//! web shell, and the shell's half of the `device.activity` capability.
//!
//! - `GET /api/device/activity` answers the state: whether this device
//!   can show an activity (`available`: only the iPhone app, on a version
//!   of its OS that has them), whether the member lets the app in the
//!   phone's own settings (`system`), what the open workspace declares
//!   for this member (`activities`, each with the member's switch
//!   `enabled`, and with the object, the picklist values and the start
//!   field a record's page needs to show the same time, and the same of
//!   the state before it, `earlier`, or `null`), and whether the
//!   phone is asked to show one now (`showing`). With `?language=<tag>`
//!   the words are in that language, whatever the lock screen's is.
//! - `PUT /api/device/activity` with `{"activity", "enabled"}` turns one
//!   declaration on or off for the member on this device, and with
//!   `{"language"}` says which language its words are in. Turning one on
//!   where the member turned the app's activities off in the phone's
//!   settings answers `403 activity.off_in_system` and leaves it off.
//! - `GET /api/device/activity/opened` waits up to 25 seconds for the
//!   member to tap the activity: `200` with the object whose list the page
//!   opens, or `204`.
//!
//! The phone is handed a label, a start time, about when the member arrives
//! while that is known, and a token, nothing else
//! ([`shown`]). Which record is in progress stays in the shell: the page
//! learns only an object's name after a tap, and reads records through
//! the bridge as the member, as ever.
//!
//! On a device without the native half the state says so
//! (`available: false`) and a change answers `503 activity.unavailable`;
//! nothing is shown.

use device_notices::NoticesError;
use http::{Method, Request, Response, StatusCode};
use platform_device::activity::{ActivityHandle, ActivitySettingsError, Showing};
use platform_device::app::{Controller, Phase};
use platform_device::arrival::language_tag;
use platform_device::capabilities::{CapabilityError, PluginDeclaration};
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;

/// The member's setting and the phone's state.
pub const ACTIVITY_PATH: &str = "/api/device/activity";
/// The member's next tap on the activity.
pub const ACTIVITY_OPENED_PATH: &str = "/api/device/activity/opened";
/// What a tap on the activity opens the app with. It names no record and
/// no workspace, and the app registers no scheme for it: only the app's
/// own activity can open the app with it.
pub const TAP_URL: &str = "device-activity://open";

/// How long a request for the next tap waits.
const OPENED_WAIT: Duration = Duration::from_secs(25);
/// How long before something the phone refused is handed to it again.
const RETRY_AFTER: Duration = Duration::from_secs(10);
/// The most bytes of a request.
const REQUEST_MAX: usize = 1024;
/// The longest a declaration's id is.
const ACTIVITY_ID_MAX: usize = 200;

/// The phone's native half: what the OS shows, and whether it can. An
/// error is only logged.
pub trait LockScreen: Send + Sync {
    fn show(&self, show: &device_notices::Show) -> Result<device_notices::Outcome, NoticesError>;
    fn state(&self) -> Result<device_notices::State, NoticesError>;
}

/// What the plugin declares: the two things it shows, the activity here
/// and the notices of [`crate::reminders`], and nothing else.
pub fn declaration() -> Result<PluginDeclaration, CapabilityError> {
    PluginDeclaration::new(device_notices::NAME, &["device.activity", "device.notices"])
}

/// What the native half is handed: a label, a start time, about when the
/// member arrives if known, the time it goes stale and a token, or nothing.
pub fn shown(showing: Option<&Showing>) -> device_notices::Show {
    device_notices::Show {
        activity: showing.map(|showing| device_notices::Shown {
            label: showing.label.clone(),
            since: showing.since,
            arrival: showing
                .arrival
                .as_ref()
                .map(|arrival| device_notices::Arriving {
                    text: arrival.text.clone(),
                    at: arrival.at,
                }),
            stale_at: showing.stale_at,
            token: showing.token.clone(),
        }),
    }
}

/// Whether the app was opened by a tap on its activity.
pub fn is_tap(url: &str) -> bool {
    url.trim_end_matches('/') == TAP_URL
}

/// Hands the phone what to show, each time it changes and each time the
/// app comes in front, until the app closes. What the phone refused is
/// handed again, since "nothing" must arrive: it is what ends the
/// activity.
pub async fn follow(mut handle: ActivityHandle, screen: Arc<dyn LockScreen>) {
    let mut refused: Option<Option<Showing>> = None;
    loop {
        let showing = tokio::select! {
            changed = handle.changed() => match changed {
                Ok(showing) => showing,
                Err(_) => return,
            },
            () = tokio::time::sleep(RETRY_AFTER), if refused.is_some() => {
                match refused.take() {
                    Some(showing) => showing,
                    None => continue,
                }
            }
        };
        let native = screen.clone();
        let show = shown(showing.as_ref());
        match tokio::task::spawn_blocking(move || native.show(&show)).await {
            // An activity the phone could not start now is handed again
            // when the app next comes in front.
            Ok(Ok(_)) => refused = None,
            Ok(Err(error)) => {
                eprintln!("{}", failure_line(&error));
                refused = Some(showing.clone());
            }
            Err(_) => refused = Some(showing.clone()),
        }
        handle.handed(showing);
    }
}

/// What is logged when the phone's call fails: its code, and the
/// platform's reason when it is plain words, never a label or a time.
pub fn failure_line(error: &NoticesError) -> String {
    failed_line("the lock screen could not be changed", error)
}

/// `what` failed, with the error's code and plain reason.
pub(crate) fn failed_line(what: &str, error: &NoticesError) -> String {
    let code = error.code();
    let reason = error.to_string();
    let plain = reason.len() <= 80
        && reason
            .chars()
            .all(|c| c.is_ascii_alphabetic() || matches!(c, '_' | '-' | '.' | ' '));
    if plain {
        format!("{what} ({code}): {reason}")
    } else {
        format!("{what} ({code})")
    }
}

/// What the web sends: any of these, and nothing else.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    activity: Option<String>,
    enabled: Option<bool>,
    language: Option<String>,
}

/// The shell's activity routes, and the phone's half when the device has
/// it.
pub struct Activities {
    screen: Option<Arc<dyn LockScreen>>,
    handle: Option<ActivityHandle>,
}

fn system_name(activities: device_notices::Activities) -> &'static str {
    match activities {
        device_notices::Activities::Ready => "ready",
        device_notices::Activities::OffInSystem => "off_in_system",
        device_notices::Activities::Unavailable => "unavailable",
    }
}

fn unavailable() -> Response<Vec<u8>> {
    crate::problem(
        StatusCode::SERVICE_UNAVAILABLE,
        "activity.unavailable",
        "this device shows nothing on its lock screen",
    )
}

impl Activities {
    /// The routes over the phone's half, which holds `handle`.
    pub fn new(screen: Arc<dyn LockScreen>, handle: ActivityHandle) -> Self {
        Self {
            screen: Some(screen),
            handle: Some(handle),
        }
    }

    /// A device without the native half: nothing is shown.
    pub fn none() -> Self {
        Self {
            screen: None,
            handle: None,
        }
    }

    /// The app is about to open another app over itself: the phone is
    /// handed what is true now while it still starts an activity. Bounded,
    /// and nothing on a device without the phone's half.
    pub async fn before_leaving(&self, controller: &Controller) {
        if self.handle.is_some() {
            controller
                .local_services()
                .activity()
                .before_leaving()
                .await;
        }
    }

    /// The app was opened by a tap on its activity.
    pub fn tapped(&self) {
        if let Some(handle) = &self.handle {
            handle.tapped();
        }
    }

    /// Answers one request to the routes.
    pub async fn respond(
        &self,
        controller: &Arc<Controller>,
        request: &Request<Vec<u8>>,
    ) -> Response<Vec<u8>> {
        let opened = request.uri().path() == ACTIVITY_OPENED_PATH;
        match (request.method(), opened) {
            (&Method::GET, true) => self.opened(controller).await,
            (&Method::GET, false) => self.state(controller, request).await,
            (&Method::PUT, false) => self.change(controller, request).await,
            _ => crate::plain(StatusCode::METHOD_NOT_ALLOWED),
        }
    }

    async fn opened(&self, controller: &Arc<Controller>) -> Response<Vec<u8>> {
        if self.screen.is_none() {
            return unavailable();
        }
        let activity = controller.local_services().activity().clone();
        match activity.next_open(OPENED_WAIT).await {
            Some(object) => crate::json_response(StatusCode::OK, &json!({"object": object})),
            None => crate::plain(StatusCode::NO_CONTENT),
        }
    }

    /// What the phone allows; `None` when it could not say.
    async fn system(screen: &Arc<dyn LockScreen>) -> Option<device_notices::Activities> {
        let native = screen.clone();
        match tokio::task::spawn_blocking(move || native.state()).await {
            Ok(Ok(state)) => Some(state.activities),
            Ok(Err(error)) => {
                eprintln!("{}", failure_line(&error));
                None
            }
            Err(_) => None,
        }
    }

    async fn state(
        &self,
        controller: &Arc<Controller>,
        request: &Request<Vec<u8>>,
    ) -> Response<Vec<u8>> {
        // The page's own language, for the words it shows itself.
        let language = match request.uri().query() {
            None | Some("") => None,
            Some(query) => match query.strip_prefix("language=").and_then(language_tag) {
                Some(language) => Some(language),
                None => {
                    return crate::problem(
                        StatusCode::BAD_REQUEST,
                        "activity.invalid",
                        "the only query is language, a short tag such as pt-PT",
                    );
                }
            },
        };
        let system = match &self.screen {
            Some(screen) => Self::system(screen).await,
            None => None,
        };
        // What the workspace declares is read as the member, now.
        controller.local_services().activity().refresh().await;
        crate::json_response(
            StatusCode::OK,
            &self.body(controller, system, language.as_deref()),
        )
    }

    fn body(
        &self,
        controller: &Arc<Controller>,
        system: Option<device_notices::Activities>,
        language: Option<&str>,
    ) -> serde_json::Value {
        let status = controller.local_services().activity().status(language);
        let available = self.screen.is_some()
            && !matches!(system, Some(device_notices::Activities::Unavailable));
        json!({
            "available": available,
            "system": system.filter(|_| available).map(system_name),
            "language": controller.activity_settings().language,
            "activities": status.activities,
            "showing": available && status.showing,
        })
    }

    async fn change(
        &self,
        controller: &Arc<Controller>,
        request: &Request<Vec<u8>>,
    ) -> Response<Vec<u8>> {
        let Some(screen) = &self.screen else {
            return unavailable();
        };
        let invalid =
            |detail: &str| crate::problem(StatusCode::BAD_REQUEST, "activity.invalid", detail);
        if request.body().len() > REQUEST_MAX {
            return invalid("the request is too long");
        }
        let Ok(change) = serde_json::from_slice::<Change>(request.body()) else {
            return invalid("send activity and enabled, or language");
        };
        let turn = match (&change.activity, change.enabled) {
            (Some(activity), Some(enabled)) => {
                let fits = !activity.is_empty()
                    && activity.len() <= ACTIVITY_ID_MAX
                    && activity
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | ':' | '_' | '-'));
                if !fits {
                    return invalid("the activity is one the state lists");
                }
                Some((activity.as_str(), enabled))
            }
            (None, None) => None,
            _ => return invalid("activity and enabled go together"),
        };
        let language = match &change.language {
            Some(language) => match language_tag(language) {
                Some(language) => Some(language),
                None => return invalid("the language is a short tag such as pt-PT"),
            },
            None => None,
        };
        if !matches!(controller.status().await.phase, Phase::Ready | Phase::Local) {
            return crate::problem(
                StatusCode::CONFLICT,
                "activity.no_workspace",
                "open a workspace first",
            );
        }
        let mut system = None;
        if let Some((_, true)) = turn {
            system = Self::system(screen).await;
            match system {
                Some(device_notices::Activities::Ready) => {}
                Some(device_notices::Activities::OffInSystem) => {
                    return crate::problem(
                        StatusCode::FORBIDDEN,
                        "activity.off_in_system",
                        "the phone's settings do not let this app show activities",
                    );
                }
                Some(device_notices::Activities::Unavailable) | None => return unavailable(),
            }
        }
        if let Err(error) = controller.set_activity(turn, language).await {
            let (status, detail) = match error {
                ActivitySettingsError::NoWorkspace => {
                    (StatusCode::CONFLICT, "open a workspace first")
                }
                ActivitySettingsError::NotOffered => (
                    StatusCode::NOT_FOUND,
                    "the workspace has no such activity for you",
                ),
                ActivitySettingsError::NotSaved => (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "the setting could not be saved",
                ),
                ActivitySettingsError::TooMany => {
                    (StatusCode::CONFLICT, "too many activities are turned on")
                }
            };
            return crate::problem(status, error.code(), detail);
        }
        if system.is_none() {
            system = Self::system(screen).await;
        }
        crate::json_response(StatusCode::OK, &self.body(controller, system, None))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use platform_device::activity::Arriving;

    #[test]
    fn the_phone_is_handed_a_label_a_start_a_stale_time_and_a_token() {
        let showing = Showing {
            label: "In progress".into(),
            since: 1_800_000_000,
            arrival: Some(Arriving {
                text: "There about {time}".into(),
                at: 1_800_003_600,
            }),
            stale_at: Some(1_800_003_600),
            token: "00112233445566778899aabbccddeeff".into(),
        };
        assert_eq!(
            serde_json::to_value(shown(Some(&showing))).expect("json"),
            json!({"activity": {
                "label": "In progress",
                "since": 1_800_000_000_i64,
                "arrival": {"text": "There about {time}", "at": 1_800_003_600_i64},
                "staleAt": 1_800_003_600_i64,
                "token": "00112233445566778899aabbccddeeff",
            }})
        );
        // A workspace on the phone only has no lease: no stale time.
        assert_eq!(
            serde_json::to_value(shown(Some(&Showing {
                arrival: None,
                stale_at: None,
                ..showing
            })))
            .expect("json"),
            json!({"activity": {
                "label": "In progress",
                "since": 1_800_000_000_i64,
                "arrival": null,
                "staleAt": null,
                "token": "00112233445566778899aabbccddeeff",
            }})
        );
        assert_eq!(shown(None), device_notices::Show { activity: None });
    }

    #[test]
    fn only_the_activitys_own_url_is_a_tap() {
        assert!(is_tap("device-activity://open"));
        assert!(is_tap("device-activity://open/"));
        for other in [
            "device-activity://open/record/1",
            "device-activity://open?record=1",
            "https://example.test/",
            "",
        ] {
            assert!(!is_tap(other), "{other}");
        }
    }

    /// The notices' Swift half is compiled only by Xcode, so what must
    /// hold of it is checked from its source: a notice is a text and an id
    /// and nothing more, and no other plugin's notifications are touched.
    #[test]
    fn the_native_half_writes_a_text_and_touches_only_its_own_notices() {
        let plugin = include_str!("../notices/ios/Sources/NoticesPlugin.swift");
        let arrival = include_str!("../arrival/ios/Sources/ArrivalPlugin.swift");
        assert!(plugin.contains("private let noticePrefix = \"device.notices.\""));
        assert!(arrival.contains("private let prefix = \"device.arrival.\""));
        for source in [plugin, arrival] {
            assert!(!source.contains("removeAllPending"));
            assert!(!source.contains("removeAllDelivered"));
        }
        for extra in [
            "content.title",
            "content.subtitle",
            "content.badge",
            "content.categoryIdentifier",
            "content.threadIdentifier",
            "content.attachments",
            "setNotificationCategories",
        ] {
            assert!(!plugin.contains(extra), "{extra}");
        }
        // Everything read from the OS is narrowed to this plugin's own.
        assert_eq!(
            plugin.matches("getPendingNotificationRequests {").count(),
            1
        );
        assert_eq!(plugin.matches("getDeliveredNotifications {").count(), 1);
        assert_eq!(plugin.matches("hasPrefix(noticePrefix)").count(), 4);
        // Both halves read the same words for the commands.
        for command in ["setNotices", "noticesState", "askNotices"] {
            assert!(plugin.contains(&format!("@objc public func {command}(_ invoke: Invoke)")));
            assert!(include_str!("../notices/src/lib.rs").contains(&format!("\"{command}\"")));
        }
    }

    /// The widget extension is compiled only by Xcode, so what it and the
    /// native half share with this module is checked from their source:
    /// the tap's URL, the only way the extension reaches the app, and
    /// that neither ever asks for a push token or shared storage.
    #[test]
    fn the_extension_opens_the_app_with_the_same_url_and_shares_nothing() {
        let extension = include_str!("../activity-extension/ActivityWidget.swift");
        assert!(extension.contains(&format!("URL(string: \"{TAP_URL}\")")));
        let attributes = include_str!("../notices/ios/Sources/ProgressActivityAttributes.swift");
        let plugin = include_str!("../notices/ios/Sources/NoticesPlugin.swift");
        for source in [extension, attributes, plugin] {
            for shared in [
                "UserDefaults",
                "FileManager",
                "appGroup",
                "suiteName",
                "userInfo",
                "pushToken",
                "URLSession",
            ] {
                assert!(!source.contains(shared), "{shared}");
            }
        }
        // An arrival is drawn only until it has passed, by the stale date and
        // by the clock, and nothing else reads it to draw it.
        let coming = extension
            .split("private func comingArrival(")
            .nth(1)
            .and_then(|rest| rest.split("\n}\n").next())
            .expect("the one place that says so");
        for needed in ["!pastStaleDate(context)", "arrival.at > Date()"] {
            assert!(coming.contains(needed), "{needed}");
        }
        assert_eq!(coming.matches("context.state.arrival").count(), 1);
        assert_eq!(extension.matches("context.state.arrival").count(), 2);
        assert!(extension.contains("context.state.arrival == nil && pastStaleDate(context)"));
        // Every request for an activity is made without a push type.
        assert_eq!(
            plugin.matches(".request(").count(),
            plugin.matches("pushType: nil)").count()
        );
        assert!(plugin.matches(".request(").count() >= 1);
        // An activity an older version of the app started has no arrival, so
        // it is optional. The content state is these fields, and the attributes hold
        // nothing.
        let fields: Vec<&str> = attributes
            .lines()
            .map(str::trim)
            .filter(|line| line.starts_with("public var "))
            .collect();
        assert_eq!(
            fields,
            [
                "public var text: String",
                "public var at: Date",
                "public var label: String",
                "public var since: Date",
                "public var arrival: Arrival?",
                "public var token: String"
            ]
        );
    }

    #[test]
    fn a_failure_is_logged_without_what_it_might_hold() {
        assert_eq!(
            failure_line(&NoticesError::Platform("activities unavailable".into())),
            "the lock screen could not be changed (notices.platform_failed): activities unavailable"
        );
        assert_eq!(
            failure_line(&NoticesError::Platform("label 12:30 failed".into())),
            "the lock screen could not be changed (notices.platform_failed)"
        );
    }
}
