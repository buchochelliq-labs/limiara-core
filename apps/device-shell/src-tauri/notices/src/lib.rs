//! What the phone shows on its lock screen for the app (ADR 0054). The
//! plugin knows nothing of what is in progress: it is handed a label, the
//! time it started and an opaque token, and makes the OS show exactly
//! that, or nothing. It reads no record, keeps nothing between launches
//! and sends nothing anywhere.
//!
//! On iOS 16.1 and later the Swift half shows it as a Live Activity
//! (ActivityKit), which the app's widget extension draws on the lock
//! screen and in the Dynamic Island. The OS counts the time up from the
//! start it was given, so the activity needs no update while it runs. It
//! is started and changed on the device only: it is requested without a
//! push token, so nothing outside the phone can change it.
//!
//! - [`Notices::show`] makes the OS show what it is handed, or nothing.
//!   It can be called again with the same thing at any time: an activity
//!   the OS still shows is left alone, one it ended is started again when
//!   the app is in front.
//! - [`Notices::state`] says whether the OS can show an activity and
//!   whether the member lets this app.
//! - [`Notices::next`] waits for the app coming in front of the member.
//!
//! Until the app has called `show` once since launch, the Swift half
//! touches nothing the OS holds: a launch that does not yet know what is
//! true ends nothing.
//!
//! The plugin is named for both kinds of thing ADR 0054 lets the phone
//! show; only the activity in progress is here today.
//!
//! Elsewhere the plugin registers nothing, and `Notices` does not exist:
//! the shell answers "not available".

use serde::{Deserialize, Serialize};
use tauri::plugin::{Builder, TauriPlugin};
use tauri::Runtime;

/// The plugin's name; Tauri derives the `links` key from it.
pub const NAME: &str = "device-notices";

/// Why a call to the phone's half failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoticesError {
    /// The platform refused the call or could not be reached; its own
    /// message, for the log only.
    Platform(String),
}

impl NoticesError {
    /// The stable error code.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Platform(_) => "notices.platform_failed",
        }
    }
}

impl std::fmt::Display for NoticesError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Platform(message) => formatter.write_str(message),
        }
    }
}

impl std::error::Error for NoticesError {}

/// What the platform reported.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Event {
    /// The app came in front of the member, on an unlocked phone.
    Active,
}

/// Everything the OS is given to show: these four and nothing else.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Shown {
    /// The words, already in the member's language.
    pub label: String,
    /// When it started, in seconds since the Unix epoch: the OS counts up
    /// from it.
    pub since: i64,
    /// When what is shown stops being known to be true, in seconds since
    /// the Unix epoch: from then on the OS shows neither the words nor the
    /// time. None when it never does.
    #[serde(rename = "staleAt")]
    pub stale_at: Option<i64>,
    /// An opaque token, new for each thing shown. It says nothing of what
    /// is shown.
    pub token: String,
}

/// What the OS is made to show: exactly this, or nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Show {
    pub activity: Option<Shown>,
}

/// Whether the phone can show an activity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Activities {
    /// It can, and the member lets this app.
    Ready,
    /// The member turned this app's activities off in the phone's own
    /// settings.
    OffInSystem,
    /// This device has none: its OS is too old, or it is not a phone.
    Unavailable,
}

/// What the phone allows, as the OS reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct State {
    pub activities: Activities,
}

/// What `show` did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Outcome {
    /// Whether the OS shows what it was handed. `false` after "nothing",
    /// and when it could not start an activity now (the app is not in
    /// front, or the member turned activities off): handing it again
    /// later starts it.
    pub showing: bool,
}

#[cfg(target_os = "ios")]
mod ios {
    use super::{Event, NoticesError, Outcome, Show, State};
    use tauri::Runtime;

    /// The plugin's handle. Calls block until the platform answers, so the
    /// app calls them from a thread of its own.
    pub struct Notices<R: Runtime>(pub(crate) tauri::plugin::PluginHandle<R>);

    impl<R: Runtime> std::fmt::Debug for Notices<R> {
        fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("Notices")
        }
    }

    impl<R: Runtime> Clone for Notices<R> {
        fn clone(&self) -> Self {
            Self(self.0.clone())
        }
    }

    fn failed(error: impl std::fmt::Display) -> NoticesError {
        NoticesError::Platform(error.to_string())
    }

    impl<R: Runtime> Notices<R> {
        /// Waits for the platform's next event.
        pub fn next(&self) -> Result<Event, NoticesError> {
            self.0
                .run_mobile_plugin::<Event>("next", ())
                .map_err(failed)
        }

        /// Makes the OS show exactly `show`.
        pub fn show(&self, show: &Show) -> Result<Outcome, NoticesError> {
            self.0
                .run_mobile_plugin::<Outcome>("show", show)
                .map_err(failed)
        }

        /// What the phone allows, without asking.
        pub fn state(&self) -> Result<State, NoticesError> {
            self.0
                .run_mobile_plugin::<State>("state", ())
                .map_err(failed)
        }
    }
}

#[cfg(target_os = "ios")]
pub use ios::Notices;

/// The Swift entry point the iOS half exports. Tauri's binding declares it
/// through FFI, the crate's only `unsafe` (ADR 0030 §5).
#[cfg(target_os = "ios")]
#[allow(unsafe_code)]
mod ios_binding {
    tauri::ios_plugin_binding!(init_plugin_device_notices);

    /// The generated binding is private to this module; Tauri calls it.
    pub(super) fn entry_point() -> unsafe fn() -> *const std::ffi::c_void {
        init_plugin_device_notices
    }
}

/// The plugin. On iOS it registers the Swift half and manages a
/// `Notices`; elsewhere it does nothing.
pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new(NAME)
        .setup(|_app, _api| {
            #[cfg(target_os = "ios")]
            {
                use tauri::Manager;
                let handle = _api.register_ios_plugin(ios_binding::entry_point())?;
                _app.manage(ios::Notices(handle));
            }
            Ok(())
        })
        .build()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_os_is_handed_a_label_a_start_a_stale_time_and_a_token_and_nothing_else() {
        let show = Show {
            activity: Some(Shown {
                label: "In progress".into(),
                since: 1_800_000_000,
                stale_at: Some(1_800_003_600),
                token: "ab12".into(),
            }),
        };
        assert_eq!(
            serde_json::to_value(&show).expect("json"),
            serde_json::json!({
                "activity": {"label": "In progress", "since": 1_800_000_000_i64,
                    "staleAt": 1_800_003_600_i64, "token": "ab12"},
            })
        );
        assert_eq!(
            serde_json::to_value(Show { activity: None }).expect("json"),
            serde_json::json!({"activity": null})
        );
    }

    #[test]
    fn events_states_and_outcomes_read_as_the_native_half_writes_them() {
        let active: Event = serde_json::from_str(r#"{"kind":"active"}"#).expect("active");
        assert_eq!(active, Event::Active);
        for (written, read) in [
            ("ready", Activities::Ready),
            ("off_in_system", Activities::OffInSystem),
            ("unavailable", Activities::Unavailable),
        ] {
            let state: State =
                serde_json::from_str(&format!(r#"{{"activities":"{written}"}}"#)).expect("state");
            assert_eq!(state, State { activities: read });
        }
        let outcome: Outcome = serde_json::from_str(r#"{"showing":true}"#).expect("outcome");
        assert!(outcome.showing);
        assert_eq!(
            NoticesError::Platform("no".into()).code(),
            "notices.platform_failed"
        );
    }
}
