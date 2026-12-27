//! Address suggestions and lookups from the platform's own maps, for the
//! shell's guided create (ADR 0046 §4.2): MapKit on iOS. There is no
//! native half elsewhere yet, so other platforms have no handle.
//!
//! The native half is thin. It hands back what MapKit answers, as plain
//! parts, and holds no business logic: the shell (`src/address.rs`) paces
//! and caps lookups, checks every part and composes the address lines.
//! It is not a capability plugins can declare or be granted: only the
//! shell calls it.

use serde::{Deserialize, Serialize};
use tauri::plugin::{Builder, TauriPlugin};
use tauri::Runtime;

/// The plugin's name; Tauri derives the `links` key from it.
pub const NAME: &str = "device-places";

/// What stood in the way of a lookup, as far as it says something about
/// the next one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trouble {
    /// Nothing was looked up: there is no connection, or requests are held
    /// back or refused for a while because there were too many.
    NotSent,
    /// The maps did not answer, or not in time.
    NoAnswer,
    /// Anything else, which another lookup need not meet.
    Other,
}

impl Trouble {
    /// From the code the native half rejects a call with.
    #[cfg_attr(not(target_os = "ios"), allow(dead_code))]
    fn from_code(code: Option<&str>) -> Self {
        match code {
            Some("not_sent") => Self::NotSent,
            Some("no_answer") => Self::NoAnswer,
            _ => Self::Other,
        }
    }
}

/// Why a lookup failed, with the platform's message, also when the native
/// half could not be reached.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlacesError {
    pub trouble: Trouble,
    pub message: String,
}

impl std::fmt::Display for PlacesError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for PlacesError {}

/// One suggestion for what the member typed, as the platform words it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Suggestion {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub subtitle: String,
    /// What the provider knows it by, given back when it is picked. MapKit
    /// has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

/// A broad region to suggest addresses in first, in degrees: its centre and
/// how far it spans. The shell decides it, from a country and never from
/// where a member is; the native half only hands the numbers on.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Region {
    pub latitude: f64,
    pub longitude: f64,
    pub latitude_span: f64,
    pub longitude_span: f64,
}

/// One address as the platform found it, part by part. Every part is
/// untrusted and may be missing.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Place {
    pub street: Option<String>,
    pub number: Option<String>,
    pub postcode: Option<String>,
    pub locality: Option<String>,
    pub region: Option<String>,
    /// ISO 3166-1 alpha-2, as the platform gives it.
    pub country: Option<String>,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
    /// The result is a business or other point of interest.
    pub business: bool,
}

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
#[derive(Serialize)]
struct Text<'a> {
    text: &'a str,
}

/// What `suggest` takes. `find` takes no region: with one, MapKit answers a
/// house number that does not exist as if it did (ADR 0046 §4.3).
#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
#[derive(Serialize)]
struct Fragment<'a> {
    text: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    region: Option<Region>,
}

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
#[derive(Deserialize)]
struct Suggestions {
    #[serde(default)]
    suggestions: Vec<Suggestion>,
}

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
#[derive(Deserialize)]
struct Found {
    #[serde(default)]
    place: Option<Place>,
}

#[cfg(target_os = "ios")]
mod mobile {
    use super::{
        Found, Fragment, Place, PlacesError, Region, Suggestion, Suggestions, Text, Trouble,
    };
    use tauri::plugin::mobile::PluginInvokeError;
    use tauri::Runtime;

    fn failed(error: PluginInvokeError) -> PlacesError {
        let trouble = match &error {
            PluginInvokeError::InvokeRejected(answer) => Trouble::from_code(answer.code.as_deref()),
            _ => Trouble::Other,
        };
        PlacesError {
            trouble,
            message: error.to_string(),
        }
    }

    /// The plugin's handle. Calls block until MapKit answers.
    pub struct Places<R: Runtime>(pub(crate) tauri::plugin::PluginHandle<R>);

    impl<R: Runtime> std::fmt::Debug for Places<R> {
        fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("Places")
        }
    }

    impl<R: Runtime> Clone for Places<R> {
        fn clone(&self) -> Self {
            Self(self.0.clone())
        }
    }

    impl<R: Runtime> Places<R> {
        /// Addresses that complete `text`, as MapKit's completer suggests,
        /// those in `region` first when there is one.
        pub fn suggest(
            &self,
            text: &str,
            region: Option<Region>,
        ) -> Result<Vec<Suggestion>, PlacesError> {
            self.0
                .run_mobile_plugin::<Suggestions>("suggest", Fragment { text, region })
                .map(|found| found.suggestions)
                .map_err(failed)
        }

        /// The address `text` names, with its parts, or `None` when MapKit
        /// finds none.
        pub fn find(&self, text: &str) -> Result<Option<Place>, PlacesError> {
            self.0
                .run_mobile_plugin::<Found>("find", Text { text })
                .map(|found| found.place)
                .map_err(failed)
        }
    }
}

#[cfg(target_os = "ios")]
pub use mobile::Places;

/// The Swift entry point the iOS half exports. Tauri's binding declares it
/// through FFI, the crate's only `unsafe`, as in `device-push`.
#[cfg(target_os = "ios")]
#[allow(unsafe_code)]
mod ios_binding {
    tauri::ios_plugin_binding!(init_plugin_device_places);

    /// The generated binding is private to this module; Tauri calls it.
    pub(super) fn entry_point() -> unsafe fn() -> *const std::ffi::c_void {
        init_plugin_device_places
    }
}

/// The plugin. On iOS it registers the native half and manages a
/// [`Places`]; elsewhere it manages nothing.
///
/// Its configuration (`plugins.device-places` in `tauri.conf.json`) holds
/// the lookup limits, which the shell reads and checks: the plugin takes
/// it as any JSON so a value the shell would refuse never stops the app.
pub fn init<R: Runtime>() -> TauriPlugin<R, serde_json::Value> {
    Builder::<R, serde_json::Value>::new(NAME)
        .setup(|_app, _api| {
            #[cfg(target_os = "ios")]
            {
                use tauri::Manager;
                let handle = _api.register_ios_plugin(ios_binding::entry_point())?;
                _app.manage(mobile::Places(handle));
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
    fn the_native_half_says_what_stood_in_the_way() {
        assert_eq!(Trouble::from_code(Some("not_sent")), Trouble::NotSent);
        assert_eq!(Trouble::from_code(Some("no_answer")), Trouble::NoAnswer);
        assert_eq!(Trouble::from_code(Some("odd")), Trouble::Other);
        assert_eq!(Trouble::from_code(None), Trouble::Other);
    }

    #[test]
    fn suggestions_arrive_as_title_and_subtitle() {
        let found: Suggestions = serde_json::from_value(json!({
            "suggestions": [{"title": "Rua das Flores 12", "subtitle": "1200-195 Lisboa, Portugal"}]
        }))
        .expect("suggestions");
        assert_eq!(
            found.suggestions,
            [Suggestion {
                title: "Rua das Flores 12".into(),
                subtitle: "1200-195 Lisboa, Portugal".into(),
                id: None,
            }]
        );
        // A missing list or part reads as empty, not as a failure.
        let empty: Suggestions = serde_json::from_value(json!({})).expect("none");
        assert!(empty.suggestions.is_empty());
        let partial: Suggestion = serde_json::from_value(json!({"title": "Lisboa"})).expect("part");
        assert_eq!(partial.subtitle, "");
    }

    /// The names `PlacesPlugin.swift` decodes.
    #[test]
    fn a_region_goes_as_four_numbers_or_not_at_all() {
        let region = Region {
            latitude: 39.5,
            longitude: -8.0,
            latitude_span: 7.0,
            longitude_span: 4.0,
        };
        let sent = |region| {
            let text = "Rua Garrett 73";
            serde_json::to_value(Fragment { text, region }).expect("json")
        };
        assert_eq!(
            sent(Some(region)),
            json!({"text": "Rua Garrett 73", "region": {
                "latitude": 39.5, "longitude": -8.0, "latitudeSpan": 7.0, "longitudeSpan": 4.0
            }})
        );
        assert_eq!(sent(None), json!({"text": "Rua Garrett 73"}));
        let find = serde_json::to_value(Text { text: "Rua" }).expect("json");
        assert_eq!(find, json!({"text": "Rua"}));
    }

    #[test]
    fn a_place_arrives_part_by_part() {
        let found: Found = serde_json::from_value(json!({"place": {
            "street": "Rua das Flores", "number": "12", "postcode": "1200-195",
            "locality": "Lisboa", "region": "Lisboa", "country": "PT",
            "latitude": 38.7101, "longitude": -9.1427, "business": false
        }}))
        .expect("place");
        let place = found.place.expect("a place");
        assert_eq!(place.street.as_deref(), Some("Rua das Flores"));
        assert_eq!(place.country.as_deref(), Some("PT"));
        assert_eq!(place.latitude, Some(38.7101));
        // Nothing found is `null`, and parts may be missing.
        let none: Found = serde_json::from_value(json!({"place": null})).expect("none");
        assert!(none.place.is_none());
        let bare: Place = serde_json::from_value(json!({"locality": "Porto"})).expect("bare");
        assert_eq!(bare.locality.as_deref(), Some("Porto"));
        assert!(!bare.business);
    }
}
