//! What the phone tells the app, and asks of it, for local workspaces and
//! the platform's settings (ADR 0024, "Standalone workspaces").
//!
//! On iOS the Swift half (`ios/`):
//! - asks for the owner check (Face ID, Touch ID or the passcode, through
//!   `LAContext`), which every local workspace delete passes first;
//! - gives a directory complete file protection, so its files cannot be
//!   read while the phone is locked;
//! - reports, through [`System::next`], whether the network is metered,
//!   whether the phone is charging, when protected files become unreadable
//!   and readable again, and when the app's settings change;
//! - reads the app's settings, which the Settings app shows from the
//!   app's Settings bundle;
//! - writes the diagnostics the Settings app shows: counts and times,
//!   never names, ids or anything from a workspace.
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

#[cfg(target_os = "ios")]
mod ios {
    use super::{Diagnostics, Event, OwnerCheck, Preferences, SystemError};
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

    #[derive(Deserialize)]
    struct Done {}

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

/// The Swift entry point the iOS half exports. Tauri's binding declares it
/// through FFI, the crate's only `unsafe`, as in the other plugins.
#[cfg(target_os = "ios")]
#[allow(unsafe_code)]
mod ios_binding {
    tauri::ios_plugin_binding!(init_plugin_device_system);

    /// The generated binding is private to this module; Tauri calls it.
    pub(super) fn entry_point() -> unsafe fn() -> *const std::ffi::c_void {
        init_plugin_device_system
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
