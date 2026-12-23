//! Circles the phone watches, and the question it asks on entering one
//! (ADR 0041 §13). The plugin knows nothing of what a circle is for: it is
//! handed circles (an opaque id, a centre, a radius) and the words of a
//! question, and reports that a circle was entered or that the member
//! answered the question. It reads no record, stores no position and sends
//! nothing anywhere.
//!
//! On iOS the Swift half asks the OS to watch the circles (Core Location
//! region monitoring), shows the question as a local notification when the
//! app is not in front, and turns each thing that happens into an event
//! the app reads with [`Arrival::next`]:
//! - [`Event::Entered`]: the phone entered a circle with the app in front,
//!   or the member opened the question's notification;
//! - [`Event::Accepted`]: the member answered the question with its first
//!   action, on an unlocked phone;
//! - [`Event::Left`]: the phone left a circle;
//! - [`Event::Active`]: the app came in front of the member, unlocked.
//!
//! A place asked about once is not asked about again until the phone has
//! left it and come back after the start its circle carries. The Swift
//! half owns what was asked and keeps it itself, in a file of the app's
//! own that is left out of backups: for each place asked about and still
//! watched, the circle's token, whether the phone has left since, and the
//! end of the circle's window. It outlasts the app, which iOS ends and
//! starts again for each entry and leave; [`Arrival::watch`] makes it hold
//! only what is watched, so an empty list forgets everything, and fails
//! when the Swift half could not make it, so the list is handed again.
//! The rule is `platform_device::arrival::AskedPlaces`; the Swift half
//! does not call it, and has the same rule written again
//! (`AskedPlaces.swift`). What is written holds no time; the file's own
//! times are set to a fixed date where an app can set them.
//!
//! Elsewhere the plugin registers nothing, and `Arrival` does not exist:
//! the shell answers "not available".

use serde::{Deserialize, Serialize};
use tauri::plugin::{Builder, TauriPlugin};
use tauri::Runtime;

/// The plugin's name; Tauri derives the `links` key from it.
pub const NAME: &str = "device-arrival";

/// Why a call to the phone's half failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArrivalError {
    /// The platform refused the call or could not be reached; its own
    /// message, for the log only.
    Platform(String),
}

impl ArrivalError {
    /// The stable error code.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Platform(_) => "arrival.platform_failed",
        }
    }
}

impl std::fmt::Display for ArrivalError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Platform(message) => formatter.write_str(message),
        }
    }
}

impl std::error::Error for ArrivalError {}

/// What the platform reported. A token is the circle's opaque id.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Event {
    Entered { token: String },
    Accepted { token: String },
    Left { token: String },
    Active,
}

/// One circle for the OS to watch.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Circle {
    /// `<token>.<not before>.<not after>.<question>.<starts>`: the opaque
    /// token, the window in seconds since the Unix epoch outside which an
    /// entry is ignored, which of the questions is asked, and the time
    /// after which a place already asked about may be asked about again.
    pub id: String,
    pub latitude: f64,
    pub longitude: f64,
    /// Metres.
    pub radius: f64,
}

impl Circle {
    /// The id the native half reads the window and the question from.
    pub fn id_of(
        token: &str,
        not_before: i64,
        not_after: i64,
        question: usize,
        starts: i64,
    ) -> String {
        format!("{token}.{not_before}.{not_after}.{question}.{starts}")
    }
}

/// The words of one question, already in the member's language.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Question {
    pub text: String,
    pub accept: String,
    pub decline: String,
}

/// Everything the phone watches: the OS is made to hold exactly these
/// circles. An empty list removes every circle, the stored questions and
/// any question still on the lock screen.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Watching {
    pub circles: Vec<Circle>,
    pub questions: Vec<Question>,
}

/// What the member allowed the app, as the OS reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Location {
    /// Not asked yet.
    NotDetermined,
    /// Refused, or restricted on this phone.
    Denied,
    /// Only while the app is open.
    WhenInUse,
    /// With the app closed too.
    Always,
}

/// The permissions the prompt needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Permission {
    pub location: Location,
    /// Whether the phone may show the question as a notification.
    pub notifications: bool,
}

/// What a call that answers nothing reads as. The native half's
/// `invoke.resolve()` with no value arrives as `null`, which an empty
/// struct refuses, so a call that succeeded would read as failed.
#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
type Done = serde::de::IgnoredAny;

#[cfg(target_os = "ios")]
mod ios {
    use super::{ArrivalError, Done, Event, Permission, Watching};
    use tauri::Runtime;

    /// The plugin's handle. Calls block until the platform answers, so the
    /// app calls them from a thread of its own.
    pub struct Arrival<R: Runtime>(pub(crate) tauri::plugin::PluginHandle<R>);

    impl<R: Runtime> std::fmt::Debug for Arrival<R> {
        fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("Arrival")
        }
    }

    impl<R: Runtime> Clone for Arrival<R> {
        fn clone(&self) -> Self {
            Self(self.0.clone())
        }
    }

    fn failed(error: impl std::fmt::Display) -> ArrivalError {
        ArrivalError::Platform(error.to_string())
    }

    impl<R: Runtime> Arrival<R> {
        /// Waits for the platform's next event.
        pub fn next(&self) -> Result<Event, ArrivalError> {
            self.0
                .run_mobile_plugin::<Event>("next", ())
                .map_err(failed)
        }

        /// Makes the OS watch exactly `watching`.
        pub fn watch(&self, watching: &Watching) -> Result<(), ArrivalError> {
            self.0
                .run_mobile_plugin::<Done>("watch", watching)
                .map(|_| ())
                .map_err(failed)
        }

        /// What the member allowed, without asking.
        pub fn permission(&self) -> Result<Permission, ArrivalError> {
            self.0
                .run_mobile_plugin::<Permission>("permission", ())
                .map_err(failed)
        }

        /// Asks the member for what the prompt needs, and answers what
        /// they allowed.
        pub fn request(&self) -> Result<Permission, ArrivalError> {
            self.0
                .run_mobile_plugin::<Permission>("request", ())
                .map_err(failed)
        }
    }
}

#[cfg(target_os = "ios")]
pub use ios::Arrival;

/// The Swift entry point the iOS half exports. Tauri's binding declares it
/// through FFI, the crate's only `unsafe` (ADR 0030 §5).
#[cfg(target_os = "ios")]
#[allow(unsafe_code)]
mod ios_binding {
    tauri::ios_plugin_binding!(init_plugin_device_arrival);

    /// The generated binding is private to this module; Tauri calls it.
    pub(super) fn entry_point() -> unsafe fn() -> *const std::ffi::c_void {
        init_plugin_device_arrival
    }
}

/// The plugin. On iOS it registers the Swift half and manages an
/// `Arrival`; elsewhere it does nothing.
pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new(NAME)
        .setup(|_app, _api| {
            #[cfg(target_os = "ios")]
            {
                use tauri::Manager;
                let handle = _api.register_ios_plugin(ios_binding::entry_point())?;
                _app.manage(ios::Arrival(handle));
            }
            Ok(())
        })
        .build()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_and_permissions_read_as_the_native_half_writes_them() {
        let entered: Event =
            serde_json::from_str(r#"{"kind":"entered","token":"ab12"}"#).expect("entered");
        assert_eq!(
            entered,
            Event::Entered {
                token: "ab12".into()
            }
        );
        let accepted: Event =
            serde_json::from_str(r#"{"kind":"accepted","token":"ab12"}"#).expect("accepted");
        assert_eq!(
            accepted,
            Event::Accepted {
                token: "ab12".into()
            }
        );
        let active: Event = serde_json::from_str(r#"{"kind":"active"}"#).expect("active");
        assert_eq!(active, Event::Active);
        let left: Event = serde_json::from_str(r#"{"kind":"left","token":"ab12"}"#).expect("left");
        assert_eq!(
            left,
            Event::Left {
                token: "ab12".into()
            }
        );
        assert_eq!(
            ArrivalError::Platform("no".into()).code(),
            "arrival.platform_failed"
        );
        let permission: Permission =
            serde_json::from_str(r#"{"location":"when_in_use","notifications":true}"#)
                .expect("permission");
        assert_eq!(
            permission,
            Permission {
                location: Location::WhenInUse,
                notifications: true
            }
        );
    }

    #[test]
    fn a_circle_carries_an_id_a_centre_and_a_radius_and_nothing_else() {
        let watching = Watching {
            circles: vec![Circle {
                id: Circle::id_of("ab12", 100, 200, 0, 160),
                latitude: 38.7,
                longitude: -9.1,
                radius: 150.0,
            }],
            questions: vec![Question {
                text: "Now?".into(),
                accept: "Yes".into(),
                decline: "No".into(),
            }],
        };
        assert_eq!(
            serde_json::to_value(&watching).expect("json"),
            serde_json::json!({
                "circles": [
                    {"id": "ab12.100.200.0.160", "latitude": 38.7, "longitude": -9.1, "radius": 150.0}
                ],
                "questions": [{"text": "Now?", "accept": "Yes", "decline": "No"}],
            })
        );
    }

    /// The native half answers a call that returns nothing with `null`
    /// (Swift's `invoke.resolve()`), or `{}`: both are success.
    #[test]
    fn an_empty_answer_reads_as_done() {
        assert!(serde_json::from_str::<Done>("null").is_ok());
        assert!(serde_json::from_str::<Done>("{}").is_ok());
    }
}
