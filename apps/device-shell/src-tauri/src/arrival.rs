//! The arrival prompt's settings and questions (ADR 0041 §13), for the web
//! shell, and the shell's half of the `device.arrival` plugin.
//!
//! - `GET /api/device/arrival` answers the state: whether this device has
//!   the prompt (`available`: only the iPhone app), whether the open
//!   workspace has something to ask about (`offered`), the member's
//!   setting (`enabled`, `radius_m`), what the phone allows (`location`,
//!   `notifications`) and how many circles it watches (`watched`).
//! - `PUT /api/device/arrival` with any of `{"enabled", "radius_m",
//!   "language"}` changes the member's setting on this device. Turning it
//!   on asks the phone for the position permission first; a refusal
//!   answers `403 arrival.location_denied` and leaves it off.
//! - `GET /api/device/arrival/prompt` waits up to 25 seconds for a
//!   question to put to the member: `200` with the words and the records
//!   due at the place, or `204`.
//!
//! The shell never learns where the phone is, and neither does the page:
//! the native half reports only a circle's opaque token. A question names
//! records only here, to the page in front of the unlocked member, read
//! as that member at that moment. Saying yes is the page's ordinary quick
//! action through the bridge; nothing here writes a record.
//!
//! On a device without the native half every route says so
//! (`available: false`, `503 arrival.unavailable`), and nothing is watched.

use device_arrival::ArrivalError;
use http::{Method, Request, Response, StatusCode};
use platform_device::app::{Controller, Phase};
use platform_device::arrival::{
    language_tag, ArrivalHandle, Watch, RADIUS_DEFAULT_M, RADIUS_MAX_M, RADIUS_MIN_M,
};
use platform_device::arrival::{ArrivalSettings, ArrivalSettingsError};
use platform_device::capabilities::{CapabilityError, PluginDeclaration};
use serde::Deserialize;
use serde_json::json;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// The member's setting and the phone's state.
pub const ARRIVAL_PATH: &str = "/api/device/arrival";
/// The next question for the member.
pub const ARRIVAL_PROMPT_PATH: &str = "/api/device/arrival/prompt";

/// How long a request for the next question waits.
const PROMPT_WAIT: Duration = Duration::from_secs(25);
/// How often what is watched is read again while the app runs, so the
/// day's later records take the places of those that are over.
const RENEW_EVERY: Duration = Duration::from_secs(5 * 60);
/// How long before a list the phone refused is handed to it again.
const RETRY_AFTER: Duration = Duration::from_secs(10);
/// The most bytes of a request.
const REQUEST_MAX: usize = 1024;

/// The phone's native half: the circles the OS watches and what the
/// member allowed. An error is only logged.
pub trait Circles: Send + Sync {
    fn watch(&self, watching: &device_arrival::Watching) -> Result<(), ArrivalError>;
    fn permission(&self) -> Result<device_arrival::Permission, ArrivalError>;
    fn request(&self) -> Result<device_arrival::Permission, ArrivalError>;
}

/// What the plugin declares: the arrival capability and nothing else.
pub fn declaration() -> Result<PluginDeclaration, CapabilityError> {
    PluginDeclaration::new(device_arrival::NAME, &["device.arrival"])
}

/// What the native half is handed for `watch`: ids, centres, radii and the
/// questions' words.
pub fn watching(watch: &Watch) -> device_arrival::Watching {
    device_arrival::Watching {
        circles: watch
            .circles
            .iter()
            .map(|circle| device_arrival::Circle {
                id: device_arrival::Circle::id_of(
                    &circle.token,
                    circle.not_before,
                    circle.not_after,
                    circle.prompt,
                    circle.starts,
                ),
                latitude: circle.latitude,
                longitude: circle.longitude,
                radius: f64::from(circle.radius_m),
            })
            .collect(),
        questions: watch
            .prompts
            .iter()
            .map(|prompt| device_arrival::Question {
                text: prompt.question.clone(),
                accept: prompt.accept.clone(),
                decline: prompt.decline.clone(),
            })
            .collect(),
    }
}

/// Hands each watch list to the phone, until the app closes. A list the
/// phone refused is handed again, since an empty one must arrive: it is
/// what removes the circles. What is watched is read again every few
/// minutes.
pub async fn follow(
    mut handle: ArrivalHandle,
    circles: Arc<dyn Circles>,
    controller: Arc<Controller>,
) {
    let mut refused: Option<device_arrival::Watching> = None;
    let mut renew = tokio::time::interval(RENEW_EVERY);
    loop {
        let list = tokio::select! {
            changed = handle.changed() => match changed {
                Ok(watch) => watching(&watch),
                Err(_) => return,
            },
            _ = renew.tick() => {
                controller.local_services().arrival().ask();
                continue;
            }
            () = tokio::time::sleep(RETRY_AFTER), if refused.is_some() => {
                match refused.take() {
                    Some(list) => list,
                    None => continue,
                }
            }
        };
        let native = circles.clone();
        let handed = list.clone();
        match tokio::task::spawn_blocking(move || native.watch(&handed)).await {
            Ok(Ok(())) => refused = None,
            Ok(Err(error)) => {
                eprintln!("{}", failure_line(&error));
                refused = Some(list);
            }
            Err(_) => refused = Some(list),
        }
    }
}

/// What is logged when the phone's call fails: its code, and the
/// platform's reason when it is plain words, never anything that could
/// hold a place.
fn failure_line(error: &ArrivalError) -> String {
    let code = error.code();
    let reason = error.to_string();
    let plain = reason.len() <= 80
        && reason
            .chars()
            .all(|c| c.is_ascii_alphabetic() || matches!(c, '_' | '-' | '.' | ' '));
    if plain {
        format!("the arrival circles could not be changed ({code}): {reason}")
    } else {
        format!("the arrival circles could not be changed ({code})")
    }
}

/// What the web sends: any of these, and nothing else.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    enabled: Option<bool>,
    radius_m: Option<i64>,
    language: Option<String>,
}

/// The shell's arrival routes, when the device has the native half.
pub struct Arrivals {
    circles: Option<Arc<dyn Circles>>,
    /// How many times the member turned the prompt off: an answer to a
    /// permission question asked before the last of them is too late.
    turned_off: AtomicU64,
}

fn location_name(location: device_arrival::Location) -> &'static str {
    match location {
        device_arrival::Location::NotDetermined => "not_determined",
        device_arrival::Location::Denied => "denied",
        device_arrival::Location::WhenInUse => "when_in_use",
        device_arrival::Location::Always => "always",
    }
}

fn unavailable() -> Response<Vec<u8>> {
    crate::problem(
        StatusCode::SERVICE_UNAVAILABLE,
        "arrival.unavailable",
        "this device does not ask on arriving",
    )
}

impl Arrivals {
    pub fn new(circles: Option<Arc<dyn Circles>>) -> Self {
        Self {
            circles,
            turned_off: AtomicU64::new(0),
        }
    }

    /// A device without the native half: nothing is watched or asked.
    pub fn none() -> Self {
        Self::new(None)
    }

    /// Answers one request to the routes.
    pub async fn respond(
        &self,
        controller: &Arc<Controller>,
        request: &Request<Vec<u8>>,
    ) -> Response<Vec<u8>> {
        let prompt = request.uri().path() == ARRIVAL_PROMPT_PATH;
        match (request.method(), prompt) {
            (&Method::GET, true) => self.prompt(controller).await,
            (&Method::GET, false) => self.state(controller).await,
            (&Method::PUT, false) => self.change(controller, request).await,
            _ => crate::plain(StatusCode::METHOD_NOT_ALLOWED),
        }
    }

    async fn prompt(&self, controller: &Arc<Controller>) -> Response<Vec<u8>> {
        if self.circles.is_none() {
            return unavailable();
        }
        let arrival = controller.local_services().arrival().clone();
        match arrival.next_prompt(PROMPT_WAIT).await {
            Some(prompt) => crate::json_response(StatusCode::OK, &json!(prompt)),
            None => crate::plain(StatusCode::NO_CONTENT),
        }
    }

    async fn permission(
        circles: &Arc<dyn Circles>,
        ask: bool,
    ) -> Option<device_arrival::Permission> {
        let native = circles.clone();
        let answered = tokio::task::spawn_blocking(move || {
            if ask {
                native.request()
            } else {
                native.permission()
            }
        })
        .await;
        match answered {
            Ok(Ok(permission)) => Some(permission),
            Ok(Err(error)) => {
                eprintln!("{}", failure_line(&error));
                None
            }
            Err(_) => None,
        }
    }

    async fn state(&self, controller: &Arc<Controller>) -> Response<Vec<u8>> {
        let Some(circles) = &self.circles else {
            return crate::json_response(StatusCode::OK, &json!({"available": false}));
        };
        let permission = Self::permission(circles, false).await;
        crate::json_response(StatusCode::OK, &Self::body(controller, permission))
    }

    fn body(
        controller: &Arc<Controller>,
        permission: Option<device_arrival::Permission>,
    ) -> serde_json::Value {
        let status = controller.local_services().arrival().status();
        let settings = controller.arrival_settings();
        json!({
            "available": true,
            "offered": status.offered,
            "enabled": status.enabled,
            "radius_m": status.radius_m,
            "radius_min_m": RADIUS_MIN_M,
            "radius_max_m": RADIUS_MAX_M,
            "radius_default_m": RADIUS_DEFAULT_M,
            "language": settings.language,
            "location": permission.map(|permission| location_name(permission.location)),
            "notifications": permission.map(|permission| permission.notifications),
            "watched": status.watched,
        })
    }

    async fn change(
        &self,
        controller: &Arc<Controller>,
        request: &Request<Vec<u8>>,
    ) -> Response<Vec<u8>> {
        let Some(circles) = &self.circles else {
            return unavailable();
        };
        let invalid =
            |detail: &str| crate::problem(StatusCode::BAD_REQUEST, "arrival.invalid", detail);
        if request.body().len() > REQUEST_MAX {
            return invalid("the request is too long");
        }
        let Ok(change) = serde_json::from_slice::<Change>(request.body()) else {
            return invalid("send enabled, radius_m or language");
        };
        if !matches!(controller.status().await.phase, Phase::Ready | Phase::Local) {
            return crate::problem(
                StatusCode::CONFLICT,
                "arrival.no_workspace",
                "open a workspace first",
            );
        }
        if let Some(radius) = change.radius_m {
            let allowed = i64::from(RADIUS_MIN_M)..=i64::from(RADIUS_MAX_M);
            if !allowed.contains(&radius) {
                return crate::problem(
                    StatusCode::BAD_REQUEST,
                    "arrival.radius_invalid",
                    "the radius is between 50 and 500 metres",
                );
            }
        }
        let mut language = None;
        if let Some(tag) = &change.language {
            language = language_tag(tag);
            if language.is_none() {
                return invalid("the language is a short tag such as pt-PT");
            }
        }
        if change.enabled == Some(false) {
            self.turned_off.fetch_add(1, Ordering::SeqCst);
        }
        // What was open, and wanted, when the member asked for this.
        let arrival = controller.local_services().arrival().clone();
        let whose = arrival.whose();
        let turned_off = self.turned_off.load(Ordering::SeqCst);
        let mut permission = None;
        if change.enabled == Some(true) {
            // The phone asks the member now, after the page explained.
            permission = Self::permission(circles, true).await;
            let allowed = permission.is_some_and(|permission| {
                matches!(
                    permission.location,
                    device_arrival::Location::WhenInUse | device_arrival::Location::Always
                )
            });
            if !allowed {
                return crate::problem(
                    StatusCode::FORBIDDEN,
                    "arrival.location_denied",
                    "the phone does not let this app use its position",
                );
            }
        }
        // Changed from what is kept when it is saved, not from what it was
        // before the phone asked: another change may have come meanwhile.
        // The phone's question can wait on screen for long: its answer
        // counts only in the same workspace, and not once the member turned
        // the prompt off after it was asked.
        let apply = |kept: &ArrivalSettings| {
            let late = change.enabled == Some(true)
                && self.turned_off.load(Ordering::SeqCst) != turned_off;
            if late || arrival.whose() != whose {
                return None;
            }
            let mut settings = kept.clone();
            if let Some(radius) = change.radius_m {
                settings.radius_m = platform_device::arrival::clamp_radius(radius);
            }
            if language.is_some() {
                settings.language = language;
            }
            Some(match change.enabled {
                Some(on) => settings.turned(on),
                None => settings,
            })
        };
        if let Err(error) = controller.change_arrival_settings(apply).await {
            let status = match error {
                ArrivalSettingsError::NoWorkspace => StatusCode::CONFLICT,
                ArrivalSettingsError::NotSaved => StatusCode::INTERNAL_SERVER_ERROR,
            };
            let detail = match error {
                ArrivalSettingsError::NoWorkspace => "open a workspace first",
                ArrivalSettingsError::NotSaved => "the setting could not be saved",
            };
            return crate::problem(status, error.code(), detail);
        }
        if permission.is_none() {
            permission = Self::permission(circles, false).await;
        }
        crate::json_response(StatusCode::OK, &Self::body(controller, permission))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use platform_device::arrival::{Circle, PromptText};

    #[test]
    fn the_phone_is_handed_ids_centres_radii_and_the_words() {
        let handed = watching(&Watch {
            circles: vec![Circle {
                token: "00112233445566778899aabbccddeeff".into(),
                latitude: 38.7101,
                longitude: -9.1427,
                radius_m: 150,
                not_before: 1_800_000_000,
                not_after: 1_800_007_200,
                starts: 1_800_003_600,
                prompt: 0,
            }],
            prompts: vec![PromptText {
                question: "Now?".into(),
                accept: "Yes".into(),
                decline: "No".into(),
            }],
        });
        assert_eq!(
            serde_json::to_value(&handed).expect("json"),
            json!({
                "circles": [{
                    "id": "00112233445566778899aabbccddeeff.1800000000.1800007200.0.1800003600",
                    "latitude": 38.7101, "longitude": -9.1427, "radius": 150.0,
                }],
                "questions": [{"text": "Now?", "accept": "Yes", "decline": "No"}],
            })
        );
        assert_eq!(
            watching(&Watch::default()),
            device_arrival::Watching {
                circles: Vec::new(),
                questions: Vec::new()
            }
        );
    }

    #[test]
    fn a_failure_is_logged_without_what_it_might_hold() {
        assert_eq!(
            failure_line(&ArrivalError::Platform("monitoring unavailable".into())),
            "the arrival circles could not be changed (arrival.platform_failed): monitoring unavailable"
        );
        assert_eq!(
            failure_line(&ArrivalError::Platform(
                "region 38.7101,-9.1427 failed".into()
            )),
            "the arrival circles could not be changed (arrival.platform_failed)"
        );
    }
}
