//! A map with numbered pins, which the phone draws over a rectangle of
//! the page (ADR 0041 §10). The plugin knows nothing of what a pin stands
//! for: it is handed a number, a label for VoiceOver, a look and
//! coordinates for each, and reports that one was tapped. It reads no
//! record, keeps nothing and sends nothing itself; the picture under the
//! pins comes from the OS's own maps.
//!
//! On iOS the Swift half draws it with MapKit, above the web view and
//! only in the rectangle it is given:
//! - [`Maps::draw`] makes the phone draw exactly what it is handed, or
//!   nothing: with nothing, the view, its pins and the member's position
//!   are gone.
//! - [`Maps::position`] shows the member where they are on the map, or
//!   hides it. The first time, the OS asks them. The answer says only
//!   whether it is shown: the position itself stays inside the map view
//!   and is never handed to the app.
//! - [`Maps::route`] has the OS's maps work out the way from where the
//!   phone is to a pin, by car, and draws it. The answer is how long and how
//!   far, or why there is none; where the phone is stays inside MapKit, and
//!   neither this plugin nor its Swift half reads it.
//! - [`Maps::next`] waits for a pin to be tapped, or for the picture to
//!   fail or load.
//!
//! Elsewhere the plugin registers nothing, and `Maps` does not exist: the
//! shell answers "not available".

use serde::{Deserialize, Serialize};
use tauri::plugin::{Builder, TauriPlugin};
use tauri::Runtime;

/// The plugin's name; Tauri derives the `links` key from it.
pub const NAME: &str = "device-maps";

/// Why a call to the phone's half failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MapsError {
    /// The platform refused the call or could not be reached; its own
    /// message, which may quote what it was handed and is never logged.
    Platform(String),
}

impl MapsError {
    /// The stable error code.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Platform(_) => "maps.platform_failed",
        }
    }
}

impl std::fmt::Display for MapsError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.code())
    }
}

impl std::error::Error for MapsError {}

/// What the platform reported.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Event {
    /// The member tapped the pin `number` of the map `map`, as drawn in
    /// `revision`.
    Tapped {
        map: u64,
        revision: u64,
        number: u32,
    },
    /// The picture under the pins could not be loaded, or now was.
    Picture { map: u64, missing: bool },
    /// The member is no longer shown on the map `map`, without the app
    /// asking for it: the permission was taken away or ran out.
    Position { map: u64, position: Shown },
    /// The app came to the front, or left it.
    Active { active: bool },
}

/// How a pin looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Look {
    /// Solid.
    Next,
    /// Grey, with a tick.
    Finished,
    /// Grey, with a dash.
    Stopped,
    /// Outlined.
    Other,
}

/// One pin, and everything the OS is given of it.
#[derive(Clone, PartialEq, Serialize)]
pub struct Pin {
    pub number: u32,
    /// What VoiceOver reads, in the member's language.
    pub label: String,
    pub look: Look,
    pub latitude: f64,
    pub longitude: f64,
    /// How many pins before it are at the same place: it is drawn that
    /// many steps to the side.
    pub beside: u32,
}

/// The words and the place stay out of every log.
impl std::fmt::Debug for Pin {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Pin")
    }
}

/// A rectangle of the page, in points from its top left.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Frame {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// One map. The same `map` handed again changes it in place; another one
/// starts by showing all its pins.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Drawing {
    pub map: u64,
    /// Changes with the pins: a tap says which it was on.
    pub revision: u64,
    pub pins: Vec<Pin>,
    pub frame: Frame,
    /// Something of the page is over the rectangle: the map is hidden.
    pub covered: bool,
    /// The number of the pin drawn larger.
    pub selected: Option<u32>,
}

/// What the phone is made to draw: exactly this, or nothing.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Draw {
    pub drawing: Option<Drawing>,
}

/// Whether the member sees where they are on the map.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Shown {
    /// It is shown.
    Shown,
    /// It is not: hidden, or the map is gone.
    Off,
    /// The member said no, or the phone does not allow it.
    Denied,
}

/// The answer to [`Maps::position`]: never where they are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Position {
    pub position: Shown,
}

/// Where the way leads, on which map.
#[derive(Clone, Copy, PartialEq, Serialize)]
pub struct RouteTo {
    pub map: u64,
    pub latitude: f64,
    pub longitude: f64,
}

/// The place stays out of every log.
impl std::fmt::Debug for RouteTo {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("RouteTo")
    }
}

/// What became of a request for the way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RouteOutcome {
    /// It is drawn on the map.
    Found,
    /// The member said no to the phone's position, or the phone does not
    /// allow it.
    Denied,
    /// The member gave no answer.
    Off,
    /// The phone may only say roughly where it is: no honest way from there.
    Imprecise,
    /// There is no way by car.
    NotFound,
    /// The maps did not answer, such as without a connection.
    Failed,
    /// The app left the front, or the map changed meanwhile.
    Later,
}

/// The answer to [`Maps::route`]: never where the way starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Route {
    pub outcome: RouteOutcome,
    /// How long it takes by car, as the maps expect.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seconds: Option<u32>,
    /// How far it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metres: Option<u32>,
}

impl Route {
    /// No way, and why.
    pub fn none(outcome: RouteOutcome) -> Self {
        Self {
            outcome,
            seconds: None,
            metres: None,
        }
    }

    /// What is told of it: a way found has both its numbers, and no other
    /// answer has any. They are no finer than what is shown, whole minutes
    /// and 100 metres, or whole kilometres from 100 on: an exact length by
    /// road says where the way starts.
    #[must_use]
    pub fn checked(self) -> Self {
        match self {
            Self {
                outcome: RouteOutcome::Found,
                seconds: Some(seconds),
                metres: Some(metres),
            } => Self {
                outcome: RouteOutcome::Found,
                seconds: Some(rounded(seconds, 60)),
                metres: Some(match rounded(metres, 100) {
                    near @ ..100_000 => near,
                    _ => rounded(metres, 1000),
                }),
            },
            Self {
                outcome: RouteOutcome::Found,
                ..
            } => Self::none(RouteOutcome::Failed),
            Self { outcome, .. } => Self::none(outcome),
        }
    }
}

/// `exact` to the nearest `step`, and never nothing.
fn rounded(exact: u32, step: u32) -> u32 {
    (exact / step + u32::from(exact % step >= step / 2))
        .max(1)
        .saturating_mul(step)
}

/// Whether the phone may find itself for a way, once the member answered
/// the OS: why not, when it may not. Never where it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Locatable {
    #[serde(default)]
    pub why_not: Option<RouteOutcome>,
}

/// Whether this device draws maps: only a phone does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct State {
    pub available: bool,
}

#[cfg(target_os = "ios")]
mod ios {
    use super::{Draw, Event, Locatable, MapsError, Position, Route, RouteTo, State};
    use tauri::Runtime;

    /// The plugin's handle. Calls block until the platform answers, so the
    /// app calls them from a thread of its own.
    pub struct Maps<R: Runtime>(pub(crate) tauri::plugin::PluginHandle<R>);

    impl<R: Runtime> std::fmt::Debug for Maps<R> {
        fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("Maps")
        }
    }

    impl<R: Runtime> Clone for Maps<R> {
        fn clone(&self) -> Self {
            Self(self.0.clone())
        }
    }

    fn failed(error: impl std::fmt::Display) -> MapsError {
        MapsError::Platform(error.to_string())
    }

    #[derive(serde::Serialize)]
    struct Ask {
        map: u64,
        shown: bool,
    }

    impl<R: Runtime> Maps<R> {
        /// Waits for the platform's next event.
        pub fn next(&self) -> Result<Event, MapsError> {
            self.0
                .run_mobile_plugin::<Event>("next", ())
                .map_err(failed)
        }

        /// Whether this device draws maps.
        pub fn state(&self) -> Result<State, MapsError> {
            self.0
                .run_mobile_plugin::<State>("state", ())
                .map_err(failed)
        }

        /// Makes the phone draw exactly `draw`. An error means it may
        /// still draw something else: hand it again.
        pub fn draw(&self, draw: &Draw) -> Result<(), MapsError> {
            self.0
                .run_mobile_plugin::<serde::de::IgnoredAny>("draw", draw)
                .map(|_| ())
                .map_err(failed)
        }

        /// Shows the member where they are on the map `map`, or hides it.
        /// The first time it waits for them to answer the OS.
        pub fn position(&self, map: u64, shown: bool) -> Result<Position, MapsError> {
            self.0
                .run_mobile_plugin::<Position>("position", Ask { map, shown })
                .map_err(failed)
        }

        /// Whether the phone may find itself for a way. The first time it
        /// waits for the member to answer the OS.
        pub fn locatable(&self) -> Result<Locatable, MapsError> {
            self.0
                .run_mobile_plugin::<Locatable>("locatable", ())
                .map_err(failed)
        }

        /// Draws the way from where the phone is to `to`, by car, when the
        /// phone may find itself and still shows that place. It asks the
        /// member nothing; another request ends the one before it.
        pub fn route(&self, to: RouteTo) -> Result<Route, MapsError> {
            self.0
                .run_mobile_plugin::<Route>("route", to)
                .map(Route::checked)
                .map_err(failed)
        }

        /// Gives up the way being worked out, if any: the member took back
        /// what allowed it.
        pub fn end_way(&self) -> Result<(), MapsError> {
            self.0
                .run_mobile_plugin::<serde::de::IgnoredAny>("endWay", ())
                .map(|_| ())
                .map_err(failed)
        }
    }
}

#[cfg(target_os = "ios")]
pub use ios::Maps;

/// The Swift entry point the iOS half exports. Tauri's binding declares it
/// through FFI, the crate's only `unsafe` (ADR 0030 §5).
#[cfg(target_os = "ios")]
#[allow(unsafe_code)]
mod ios_binding {
    tauri::ios_plugin_binding!(init_plugin_device_maps);

    /// The generated binding is private to this module; Tauri calls it.
    pub(super) fn entry_point() -> unsafe fn() -> *const std::ffi::c_void {
        init_plugin_device_maps
    }
}

/// The plugin. On iOS it registers the Swift half and manages a `Maps`;
/// elsewhere it does nothing.
pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new(NAME)
        .setup(|_app, _api| {
            #[cfg(target_os = "ios")]
            {
                use tauri::Manager;
                let handle = _api.register_ios_plugin(ios_binding::entry_point())?;
                _app.manage(ios::Maps(handle));
            }
            Ok(())
        })
        .build()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_os_is_handed_what_it_draws_and_nothing_else() {
        let draw = Draw {
            drawing: Some(Drawing {
                map: 7,
                revision: 3,
                pins: vec![Pin {
                    number: 2,
                    label: "2, Repair, 10:30".into(),
                    look: Look::Next,
                    latitude: 38.7,
                    longitude: -9.1,
                    beside: 0,
                }],
                frame: Frame {
                    x: 0.0,
                    y: 90.0,
                    width: 390.0,
                    height: 320.0,
                },
                covered: false,
                selected: Some(2),
            }),
        };
        assert_eq!(
            serde_json::to_value(&draw).expect("json"),
            serde_json::json!({"drawing": {
                "map": 7,
                "revision": 3,
                "pins": [{"number": 2, "label": "2, Repair, 10:30", "look": "next",
                          "latitude": 38.7, "longitude": -9.1, "beside": 0}],
                "frame": {"x": 0.0, "y": 90.0, "width": 390.0, "height": 320.0},
                "covered": false,
                "selected": 2,
            }})
        );
        assert_eq!(
            serde_json::to_value(Draw { drawing: None }).expect("json"),
            serde_json::json!({"drawing": null})
        );
        let logged = format!("{draw:?}");
        assert!(!logged.contains("Repair") && !logged.contains("38.7"));
    }

    #[test]
    fn events_and_answers_read_as_the_native_half_writes_them() {
        let tapped: Event =
            serde_json::from_str(r#"{"kind":"tapped","map":7,"revision":3,"number":2}"#)
                .expect("tapped");
        assert_eq!(
            tapped,
            Event::Tapped {
                map: 7,
                revision: 3,
                number: 2
            }
        );
        let picture: Event =
            serde_json::from_str(r#"{"kind":"picture","map":7,"missing":true}"#).expect("picture");
        assert_eq!(
            picture,
            Event::Picture {
                map: 7,
                missing: true
            }
        );
        let ended: Event =
            serde_json::from_str(r#"{"kind":"position","map":7,"position":"denied"}"#)
                .expect("position ended");
        assert_eq!(
            ended,
            Event::Position {
                map: 7,
                position: Shown::Denied
            }
        );
        let active: Event =
            serde_json::from_str(r#"{"kind":"active","active":false}"#).expect("active");
        assert_eq!(active, Event::Active { active: false });
        for (written, read) in [
            ("shown", Shown::Shown),
            ("off", Shown::Off),
            ("denied", Shown::Denied),
        ] {
            let answer: Position =
                serde_json::from_str(&format!(r#"{{"position":"{written}"}}"#)).expect("position");
            assert_eq!(answer, Position { position: read });
        }
        let state: State = serde_json::from_str(r#"{"available":true}"#).expect("state");
        assert!(state.available);
    }

    #[test]
    fn a_way_is_asked_with_a_place_and_answered_with_two_numbers() {
        let to = RouteTo {
            map: 7,
            latitude: 38.7,
            longitude: -9.1,
        };
        assert_eq!(
            serde_json::to_value(to).expect("json"),
            serde_json::json!({"map": 7, "latitude": 38.7, "longitude": -9.1})
        );
        assert!(!format!("{to:?}").contains("38.7"));
        let read = |text: &str| {
            serde_json::from_str::<Route>(text)
                .expect("route")
                .checked()
        };
        let found = read(r#"{"outcome":"found","seconds":1080,"metres":12000}"#);
        assert_eq!(
            serde_json::to_value(found).expect("json"),
            serde_json::json!({"outcome": "found", "seconds": 1080, "metres": 12000})
        );
        // No finer than what is shown.
        for (exact, told) in [
            ((1, 3), (60, 100)),
            ((89, 1249), (60, 1200)),
            ((90, 1250), (120, 1300)),
            ((1111, 99_949), (1140, 99_900)),
            ((7200, 99_950), (7200, 100_000)),
            ((7229, 123_456), (7200, 123_000)),
        ] {
            let route = Route {
                outcome: RouteOutcome::Found,
                seconds: Some(exact.0),
                metres: Some(exact.1),
            }
            .checked();
            assert_eq!((route.seconds, route.metres), (Some(told.0), Some(told.1)));
            assert_eq!(route.checked(), route);
        }
        // A way without its numbers is none, and no other answer has any.
        assert_eq!(
            read(r#"{"outcome":"found","seconds":1080}"#),
            Route::none(RouteOutcome::Failed)
        );
        assert_eq!(
            read(r#"{"outcome":"denied","seconds":1,"metres":1}"#),
            Route::none(RouteOutcome::Denied)
        );
        for (written, outcome) in [
            ("off", RouteOutcome::Off),
            ("imprecise", RouteOutcome::Imprecise),
            ("not_found", RouteOutcome::NotFound),
            ("failed", RouteOutcome::Failed),
            ("later", RouteOutcome::Later),
        ] {
            let answer = read(&format!(r#"{{"outcome":"{written}"}}"#));
            assert_eq!(answer, Route::none(outcome));
        }
    }

    #[test]
    fn the_phone_says_why_it_may_not_find_itself() {
        for (written, why_not) in [
            ("{}", None),
            (r#"{"why_not":"denied"}"#, Some(RouteOutcome::Denied)),
            (r#"{"why_not":"off"}"#, Some(RouteOutcome::Off)),
            (r#"{"why_not":"imprecise"}"#, Some(RouteOutcome::Imprecise)),
        ] {
            let answer: Locatable = serde_json::from_str(written).expect(written);
            assert_eq!(answer, Locatable { why_not });
        }
    }

    /// The platform's message may quote what it was handed.
    #[test]
    fn an_error_says_its_code_and_never_the_platforms_words() {
        let error = MapsError::Platform("bad pin Repair at 38.7".into());
        assert_eq!(error.to_string(), "maps.platform_failed");
    }
}
