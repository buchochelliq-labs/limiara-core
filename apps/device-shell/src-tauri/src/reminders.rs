//! The notices some minutes before the member's own records (ADR 0054
//! §5), for the web shell, and the shell's half of the `device.notices`
//! capability.
//!
//! - `GET /api/device/reminders` answers the state: whether this device
//!   has them (`available`: only the iPhone app), whether the member lets
//!   the app notify them (`system`: `ready`, `not_asked` or
//!   `off_in_system`), the lead time and those they may pick
//!   (`lead_minutes`, `lead_options`), and what the open workspace
//!   declares for this member (`reminders`, each with the member's switch
//!   `enabled` and the notice's own words). With `?language=<tag>` the
//!   words are in that language, whatever the notices' is.
//! - `PUT /api/device/reminders` with `{"reminder", "enabled"}` turns one
//!   declaration on or off for the member on this device, with
//!   `{"lead_minutes"}` changes how long before they are reminded, and
//!   with `{"language"}` says which language the notices are in. Turning
//!   one on has the phone ask the member first, if it never did; a refusal
//!   answers `403 reminders.off_in_system` and leaves it off.
//! - `GET /api/device/reminders/opened` waits up to 25 seconds for the
//!   member to tap a notice: `200` with the object whose list the page
//!   opens, or `204`.
//!
//! The phone is handed texts, times and opaque ids, nothing else
//! ([`handed`]). Which records they are for stays in the shell: the page
//! learns only an object's name after a tap.
//!
//! On a device without the native half the state says so
//! (`available: false`) and a change answers `503 reminders.unavailable`.

use crate::activity::failed_line;
use device_notices::{Allowed, NoticesError};
use http::{Method, Request, Response, StatusCode};
use platform_device::app::{Controller, Phase};
use platform_device::arrival::language_tag;
use platform_device::reminders::{
    Notices, ReminderHandle, ReminderSettings, ReminderSettingsError, LEAD_OPTIONS,
};
use serde::Deserialize;
use serde_json::json;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// The member's setting and the phone's state.
pub const REMINDERS_PATH: &str = "/api/device/reminders";
/// The member's next tap on a notice.
pub const REMINDERS_OPENED_PATH: &str = "/api/device/reminders/opened";

/// How long a request for the next tap waits.
const OPENED_WAIT: Duration = Duration::from_secs(25);
/// How often what the phone holds is read again while the app runs, so
/// later records take the places of those that are over.
const RENEW_EVERY: Duration = Duration::from_secs(5 * 60);
/// How long before a list the phone refused is handed to it again.
const RETRY_AFTER: Duration = Duration::from_secs(10);
/// The most bytes of a request.
const REQUEST_MAX: usize = 1024;
/// The longest a declaration's id is.
const REMINDER_ID_MAX: usize = 200;

/// The phone's native half: the notices the OS holds, and whether the
/// member lets the app notify them. An error is only logged.
pub trait NoticeCenter: Send + Sync {
    fn set(&self, list: &device_notices::NoticeList) -> Result<(), NoticesError>;
    fn state(&self) -> Result<device_notices::NoticeState, NoticesError>;
    /// Asks the member, if the phone never did, and waits for them.
    fn request(&self) -> Result<device_notices::NoticeState, NoticesError>;
}

/// What the native half is handed: a text, a time and an id for each
/// notice, and the ids of those already shown that stay.
pub fn handed(notices: &Notices) -> device_notices::NoticeList {
    device_notices::NoticeList {
        notices: notices
            .pending
            .iter()
            .map(|notice| device_notices::Notice {
                id: notice.id.clone(),
                text: notice.text.clone(),
                at: notice.at,
            })
            .collect(),
        keep: notices.shown.clone(),
    }
}

/// Hands the phone the notices it should hold, each time they change and
/// each time the app comes in front, until the app closes. A list the
/// phone refused is handed again, since an empty one must arrive: it is
/// what clears them. What to hold is read again every few minutes.
pub async fn follow(mut handle: ReminderHandle, center: Arc<dyn NoticeCenter>) {
    let mut refused = None;
    let mut renew = tokio::time::interval(RENEW_EVERY);
    // When the phone is tried again: kept across a renewal, which must not
    // push it back.
    let mut retry_at = tokio::time::Instant::now();
    loop {
        let (change, list) = tokio::select! {
            changed = handle.changed() => match changed {
                Ok(next) => (next.change, handed(&next.notices)),
                Err(_) => return,
            },
            _ = renew.tick() => {
                handle.renew();
                continue;
            }
            () = tokio::time::sleep_until(retry_at), if refused.is_some() => {
                match refused.take() {
                    Some(last) => last,
                    None => continue,
                }
            }
        };
        let native = center.clone();
        let given = list.clone();
        let failed = match tokio::task::spawn_blocking(move || native.set(&given)).await {
            Ok(Ok(())) => false,
            Ok(Err(error)) => {
                eprintln!("{}", failure_line(&error));
                true
            }
            Err(_) => true,
        };
        if failed {
            refused = Some((change, list));
            retry_at = tokio::time::Instant::now() + RETRY_AFTER;
        } else {
            refused = None;
            handle.holds(change);
        }
    }
}

/// What is logged when the phone's call fails: never a text or a time.
fn failure_line(error: &NoticesError) -> String {
    failed_line("the notices could not be changed", error)
}

/// What the web sends: any of these, and nothing else.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    reminder: Option<String>,
    enabled: Option<bool>,
    lead_minutes: Option<u16>,
    language: Option<String>,
}

/// The shell's reminder routes, and the phone's half when the device has
/// it.
pub struct Reminders {
    center: Option<Arc<dyn NoticeCenter>>,
    /// How many times the member turned one off: an answer to the phone's
    /// question asked before the last of them is too late.
    turned_off: AtomicU64,
}

fn system_name(allowed: Allowed) -> &'static str {
    match allowed {
        Allowed::Ready => "ready",
        Allowed::NotAsked => "not_asked",
        Allowed::OffInSystem => "off_in_system",
        Allowed::Unavailable => "unavailable",
    }
}

fn unavailable() -> Response<Vec<u8>> {
    crate::problem(
        StatusCode::SERVICE_UNAVAILABLE,
        "reminders.unavailable",
        "this device writes no reminders",
    )
}

fn refused(error: &ReminderSettingsError) -> Response<Vec<u8>> {
    let (status, detail) = match error {
        ReminderSettingsError::NoWorkspace => (StatusCode::CONFLICT, "open a workspace first"),
        ReminderSettingsError::NotOffered => (
            StatusCode::NOT_FOUND,
            "the workspace has no such reminder for you",
        ),
        ReminderSettingsError::Changed => (
            StatusCode::CONFLICT,
            "reminders were turned off after this was asked",
        ),
        ReminderSettingsError::NotSaved => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "the setting could not be saved",
        ),
        ReminderSettingsError::TooMany => {
            (StatusCode::CONFLICT, "too many reminders are turned on")
        }
    };
    crate::problem(status, error.code(), detail)
}

impl Reminders {
    /// The routes over the phone's half.
    pub fn new(center: Arc<dyn NoticeCenter>) -> Self {
        Self {
            center: Some(center),
            turned_off: AtomicU64::new(0),
        }
    }

    /// A device without the native half: it writes no notice.
    pub fn none() -> Self {
        Self {
            center: None,
            turned_off: AtomicU64::new(0),
        }
    }

    /// Answers one request to the routes.
    pub async fn respond(
        &self,
        controller: &Arc<Controller>,
        request: &Request<Vec<u8>>,
    ) -> Response<Vec<u8>> {
        let opened = request.uri().path() == REMINDERS_OPENED_PATH;
        match (request.method(), opened) {
            (&Method::GET, true) => self.opened(controller).await,
            (&Method::GET, false) => self.state(controller, request).await,
            (&Method::PUT, false) => self.change(controller, request).await,
            _ => crate::plain(StatusCode::METHOD_NOT_ALLOWED),
        }
    }

    async fn opened(&self, controller: &Arc<Controller>) -> Response<Vec<u8>> {
        if self.center.is_none() {
            return unavailable();
        }
        let reminders = controller.local_services().reminders().clone();
        match reminders.next_open(OPENED_WAIT).await {
            Some(object) => crate::json_response(StatusCode::OK, &json!({"object": object})),
            None => crate::plain(StatusCode::NO_CONTENT),
        }
    }

    /// What the member allows, asking them first when `ask`; `None` when
    /// the phone could not say.
    async fn allowed(center: &Arc<dyn NoticeCenter>, ask: bool) -> Option<Allowed> {
        let native = center.clone();
        let answered = tokio::task::spawn_blocking(move || {
            if ask {
                native.request()
            } else {
                native.state()
            }
        })
        .await;
        match answered {
            Ok(Ok(state)) => Some(state.notices),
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
                        "reminders.invalid",
                        "the only query is language, a short tag such as pt-PT",
                    );
                }
            },
        };
        let system = match &self.center {
            Some(center) => Self::allowed(center, false).await,
            None => None,
        };
        // What the workspace declares is read as the member, now.
        controller.local_services().reminders().refresh().await;
        crate::json_response(
            StatusCode::OK,
            &self.body(controller, system, language.as_deref()),
        )
    }

    fn body(
        &self,
        controller: &Arc<Controller>,
        system: Option<Allowed>,
        language: Option<&str>,
    ) -> serde_json::Value {
        let available = self.center.is_some() && system != Some(Allowed::Unavailable);
        let settings = controller.reminder_settings();
        json!({
            "available": available,
            "system": system.filter(|_| available).map(system_name),
            "language": settings.language,
            "lead_minutes": settings.lead(),
            "lead_options": LEAD_OPTIONS,
            "reminders": controller.local_services().reminders().offered(language),
        })
    }

    async fn change(
        &self,
        controller: &Arc<Controller>,
        request: &Request<Vec<u8>>,
    ) -> Response<Vec<u8>> {
        let Some(center) = &self.center else {
            return unavailable();
        };
        let invalid =
            |detail: &str| crate::problem(StatusCode::BAD_REQUEST, "reminders.invalid", detail);
        if request.body().len() > REQUEST_MAX {
            return invalid("the request is too long");
        }
        let Ok(change) = serde_json::from_slice::<Change>(request.body()) else {
            return invalid("send reminder and enabled, lead_minutes, or language");
        };
        let turn = match (&change.reminder, change.enabled) {
            (Some(reminder), Some(enabled)) => {
                let fits = !reminder.is_empty()
                    && reminder.len() <= REMINDER_ID_MAX
                    && reminder
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | ':' | '_' | '-'));
                if !fits {
                    return invalid("the reminder is one the state lists");
                }
                Some((reminder.as_str(), enabled))
            }
            (None, None) => None,
            _ => return invalid("reminder and enabled go together"),
        };
        if change
            .lead_minutes
            .is_some_and(|minutes| !LEAD_OPTIONS.contains(&minutes))
        {
            return invalid("lead_minutes is one the state lists");
        }
        let mut language = None;
        if let Some(tag) = &change.language {
            language = language_tag(tag);
            if language.is_none() {
                return invalid("the language is a short tag such as pt-PT");
            }
        }
        if turn.is_none() && change.lead_minutes.is_none() && language.is_none() {
            return invalid("send reminder and enabled, lead_minutes, or language");
        }
        if !matches!(controller.status().await.phase, Phase::Ready | Phase::Local) {
            return refused(&ReminderSettingsError::NoWorkspace);
        }
        if matches!(turn, Some((_, false))) {
            self.turned_off.fetch_add(1, Ordering::SeqCst);
        }
        // What was open, and wanted, when the member asked for this.
        let reminders = controller.local_services().reminders().clone();
        let whose = reminders.whose();
        let turned_off = self.turned_off.load(Ordering::SeqCst);
        let mut system = None;
        if let Some((reminder, true)) = turn {
            // Only what the open workspace declares for this member can be
            // turned on; anything can be turned off.
            if !reminders.offers(reminder) {
                reminders.refresh().await;
                if !reminders.offers(reminder) {
                    return refused(&ReminderSettingsError::NotOffered);
                }
            }
            // The phone asks the member now, after the page explained.
            system = Self::allowed(center, true).await;
            match system {
                Some(Allowed::Ready) => {}
                Some(Allowed::OffInSystem | Allowed::NotAsked) => {
                    return crate::problem(
                        StatusCode::FORBIDDEN,
                        "reminders.off_in_system",
                        "the phone does not let this app notify you",
                    );
                }
                Some(Allowed::Unavailable) | None => return unavailable(),
            }
        }
        // Changed from what is kept when it is saved, not from what it was
        // before the phone asked: another change may have come meanwhile.
        // The phone's question can wait on screen for long: its answer
        // counts only in the same workspace, and not once the member turned
        // a reminder off after it was asked.
        let apply = |kept: &ReminderSettings| {
            if reminders.whose() != whose {
                return Err(ReminderSettingsError::NoWorkspace);
            }
            let mut settings = kept.clone();
            if let Some((reminder, on)) = turn {
                if on && self.turned_off.load(Ordering::SeqCst) != turned_off {
                    return Err(ReminderSettingsError::Changed);
                }
                if on && !settings.is_on(reminder) && !settings.holds_more() {
                    return Err(ReminderSettingsError::TooMany);
                }
                settings = settings.turned(reminder, on);
                if settings.is_on(reminder) != on {
                    return Err(ReminderSettingsError::NotSaved);
                }
            }
            if let Some(minutes) = change.lead_minutes {
                settings = settings.leading(minutes);
            }
            if language.is_some() {
                settings.language = language;
            }
            Ok(settings)
        };
        if let Err(error) = controller.change_reminder_settings(apply).await {
            return refused(&error);
        }
        if system.is_none() {
            system = Self::allowed(center, false).await;
        }
        crate::json_response(StatusCode::OK, &self.body(controller, system, None))
    }
}
