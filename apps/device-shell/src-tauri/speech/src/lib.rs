//! Speech recognised on the phone, and only there (ADR 0051 §2): the
//! Speech framework on iOS, with on-device recognition required. There is
//! no native half elsewhere, so other platforms have no handle.
//!
//! The native half is thin. It says whether the member's language can be
//! recognised on the device, listens once, and hands back what it heard
//! as plain text. The recording is never written anywhere: each buffer
//! goes to the recogniser and is dropped. It holds no business logic: the
//! shell (`src/speech.rs`) allows one listen at a time and cleans the
//! transcript. Only the shell calls it.

use serde::{Deserialize, Serialize};
use tauri::plugin::{Builder, TauriPlugin};
use tauri::Runtime;

/// The plugin's name; Tauri derives the `links` key from it.
pub const NAME: &str = "device-speech";

/// The platform's message when the native half could not be reached or
/// could not listen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpeechError(pub String);

impl std::fmt::Display for SpeechError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for SpeechError {}

/// How one listen ended, as the native half answers it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Heard {
    /// What it heard; empty when the member said nothing.
    Transcript(String),
    /// The member refused the microphone or speech recognition, now or
    /// before.
    Denied,
    /// The language cannot be recognised on this device.
    Unavailable,
}

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Answer {
    outcome: String,
    #[serde(default)]
    transcript: Option<String>,
}

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
impl Answer {
    fn heard(self) -> Result<Heard, SpeechError> {
        match self.outcome.as_str() {
            "heard" => Ok(Heard::Transcript(self.transcript.unwrap_or_default())),
            "denied" => Ok(Heard::Denied),
            "unavailable" => Ok(Heard::Unavailable),
            other => Err(SpeechError(format!("unknown outcome {other:?}"))),
        }
    }
}

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
#[derive(Deserialize)]
struct Available {
    available: bool,
}

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
#[derive(Serialize)]
struct Language<'a> {
    language: &'a str,
}

#[cfg(target_os = "ios")]
mod mobile {
    use super::{Answer, Available, Heard, Language, SpeechError};
    use tauri::Runtime;

    /// The plugin's handle. A listen blocks until the member stops, falls
    /// silent or reaches the minute.
    pub struct Speech<R: Runtime>(pub(crate) tauri::plugin::PluginHandle<R>);

    impl<R: Runtime> std::fmt::Debug for Speech<R> {
        fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("Speech")
        }
    }

    impl<R: Runtime> Clone for Speech<R> {
        fn clone(&self) -> Self {
            Self(self.0.clone())
        }
    }

    impl<R: Runtime> Speech<R> {
        /// Whether `language` can be recognised on this device. Asks the
        /// member nothing.
        pub fn available(&self, language: &str) -> Result<bool, SpeechError> {
            self.0
                .run_mobile_plugin::<Available>("available", Language { language })
                .map(|answer| answer.available)
                .map_err(|error| SpeechError(error.to_string()))
        }

        /// Listens once in `language`, asking for the microphone and speech
        /// recognition the first time.
        pub fn listen(&self, language: &str) -> Result<Heard, SpeechError> {
            self.0
                .run_mobile_plugin::<Answer>("listen", Language { language })
                .map_err(|error| SpeechError(error.to_string()))?
                .heard()
        }

        /// Stops the listen under way, which then answers what it heard.
        pub fn stop(&self) -> Result<(), SpeechError> {
            self.0
                .run_mobile_plugin::<serde_json::Value>("stop", ())
                .map(|_| ())
                .map_err(|error| SpeechError(error.to_string()))
        }
    }
}

#[cfg(target_os = "ios")]
pub use mobile::Speech;

/// The Swift entry point the iOS half exports. Tauri's binding declares it
/// through FFI, the crate's only `unsafe`, as in `device-contacts`.
#[cfg(target_os = "ios")]
#[allow(unsafe_code)]
mod ios_binding {
    tauri::ios_plugin_binding!(init_plugin_device_speech);

    /// The generated binding is private to this module; Tauri calls it.
    pub(super) fn entry_point() -> unsafe fn() -> *const std::ffi::c_void {
        init_plugin_device_speech
    }
}

/// The plugin. On iOS it registers the native half and manages a
/// [`Speech`]; elsewhere it manages nothing.
pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::<R>::new(NAME)
        .setup(|_app, _api| {
            #[cfg(target_os = "ios")]
            {
                use tauri::Manager;
                let handle = _api.register_ios_plugin(ios_binding::entry_point())?;
                _app.manage(mobile::Speech(handle));
            }
            Ok(())
        })
        .build()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn heard(value: serde_json::Value) -> Result<Heard, SpeechError> {
        serde_json::from_value::<Answer>(value)
            .expect("answer")
            .heard()
    }

    #[test]
    fn each_outcome_reads_as_its_own() {
        assert_eq!(
            heard(json!({"outcome": "heard", "transcript": "the boiler"})),
            Ok(Heard::Transcript("the boiler".to_owned()))
        );
        assert_eq!(
            heard(json!({"outcome": "heard"})),
            Ok(Heard::Transcript(String::new()))
        );
        assert_eq!(heard(json!({"outcome": "denied"})), Ok(Heard::Denied));
        assert_eq!(
            heard(json!({"outcome": "unavailable"})),
            Ok(Heard::Unavailable)
        );
        assert!(heard(json!({"outcome": "server"})).is_err());
        let available: Available =
            serde_json::from_value(json!({"available": true})).expect("available");
        assert!(available.available);
        assert_eq!(
            serde_json::to_value(Language { language: "pt-PT" }).expect("language"),
            json!({"language": "pt-PT"})
        );
    }
}
