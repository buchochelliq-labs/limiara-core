//! The phone's camera and photo picker for the shell (ADR 0055 §§6 and 7),
//! through UIKit, PhotosUI and ImageIO on iOS. There is no native half
//! elsewhere yet, so other platforms have no handle.
//!
//! - **Camera:** the system's camera screen, for one photo. iOS asks for the
//!   camera the first time, with the app's purpose text.
//! - **Library:** the system's photo picker, which runs apart from the app
//!   and needs no permission. The app sees only what the member chose, one
//!   photo at a time.
//!
//! The native half decodes each photo with the system's own decoder, under
//! limits read from its header, and hands back only a smaller copy made
//! again, with a preview: never the original, and never written to the
//! phone's library. Those bytes are untrusted here too: the shell
//! (`src/images.rs`) rewrites them before anything is stored. The native half
//! names no record, holds no business logic and has no messages of its own.
//! It is not a capability plugins can declare or be granted.

use base64::Engine as _;
use serde::Deserialize;
use tauri::plugin::{Builder, TauriPlugin};
use tauri::Runtime;

/// The plugin's name; Tauri derives the `links` key from it.
pub const NAME: &str = "device-photos";

/// The most photos chosen at a time.
pub const CHOSEN_MAX: usize = 10;

/// The most bytes of a copy and of its preview (ADR 0055 §§3 and 10), looked
/// at before either is decoded from text.
pub const COPY_BYTES_MAX: usize = 2 * 1024 * 1024;
pub const PREVIEW_BYTES_MAX: usize = 64 * 1024;

/// The platform's message when the native half could not be reached or
/// showed nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhotosError(pub String);

impl std::fmt::Display for PhotosError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for PhotosError {}

/// What this device can offer.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
pub struct Available {
    #[serde(default)]
    pub camera: bool,
    #[serde(default)]
    pub library: bool,
}

/// The smaller copy of a photo, as the native half made it. Untrusted.
#[derive(Clone, PartialEq, Eq)]
pub struct Copy {
    pub jpeg: Vec<u8>,
    pub preview: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

impl std::fmt::Debug for Copy {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Copy")
            .field("bytes", &self.jpeg.len())
            .field("size", &(self.width, self.height))
            .finish_non_exhaustive()
    }
}

/// Why there is no copy of a photo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unusable {
    /// It is not on the phone and could not be fetched, as while offline.
    NotFetched,
    /// Over the limits, before it was decoded or after.
    TooLarge,
    /// Not an image the system reads, or not of a kind that is taken.
    NotAnImage,
}

/// What came of the camera, or of the next photo that was chosen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Taken {
    Photo(Copy),
    Unusable(Unusable),
    /// The member left the camera without a photo.
    Cancelled,
    /// The member turned the camera off for this app.
    Denied,
    /// A rule on this phone keeps the camera off, which the member may not
    /// be able to change: Screen Time, or an organisation's.
    Restricted,
    /// This device has none.
    Unavailable,
    /// Every photo chosen was handed over.
    Done,
}

/// What came of the photo picker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Chosen {
    /// This many, to be asked for one after another.
    Photos(usize),
    Cancelled,
    Unavailable,
}

/// An answer of the native half. What it does not say, or says wrongly, is
/// an error, never a guess.
#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
#[derive(Deserialize)]
struct Answer {
    outcome: String,
    #[serde(default)]
    jpeg: String,
    #[serde(default)]
    preview: String,
    #[serde(default)]
    width: u32,
    #[serde(default)]
    height: u32,
    #[serde(default)]
    count: usize,
}

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
impl Answer {
    fn taken(self) -> Result<Taken, PhotosError> {
        Ok(match self.outcome.as_str() {
            "photo" => {
                let bytes = |text: &str, most: usize| {
                    // Base64 takes four characters for each three bytes.
                    if text.is_empty() || text.len() > most.div_ceil(3) * 4 {
                        return None;
                    }
                    base64::engine::general_purpose::STANDARD.decode(text).ok()
                };
                match (
                    bytes(&self.jpeg, COPY_BYTES_MAX),
                    bytes(&self.preview, PREVIEW_BYTES_MAX),
                ) {
                    (Some(jpeg), Some(preview)) => Taken::Photo(Copy {
                        jpeg,
                        preview,
                        width: self.width,
                        height: self.height,
                    }),
                    _ => Taken::Unusable(Unusable::TooLarge),
                }
            }
            "not_fetched" => Taken::Unusable(Unusable::NotFetched),
            "too_large" => Taken::Unusable(Unusable::TooLarge),
            "not_an_image" => Taken::Unusable(Unusable::NotAnImage),
            "cancelled" => Taken::Cancelled,
            "denied" => Taken::Denied,
            "restricted" => Taken::Restricted,
            "unavailable" => Taken::Unavailable,
            "done" => Taken::Done,
            _ => return Err(unknown()),
        })
    }

    fn chosen(self) -> Result<Chosen, PhotosError> {
        Ok(match self.outcome.as_str() {
            "chosen" if self.count > 0 => Chosen::Photos(self.count.min(CHOSEN_MAX)),
            "chosen" | "cancelled" => Chosen::Cancelled,
            "unavailable" => Chosen::Unavailable,
            _ => return Err(unknown()),
        })
    }
}

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
fn unknown() -> PhotosError {
    PhotosError("the native half gave an answer this app does not know".into())
}

#[cfg(target_os = "ios")]
mod mobile {
    use super::{Answer, Available, Chosen, PhotosError, Taken, CHOSEN_MAX};
    use serde::de::DeserializeOwned;
    use tauri::Runtime;

    /// The plugin's handle. The camera and the picker block until the member
    /// is done with them.
    pub struct Photos<R: Runtime>(pub(crate) tauri::plugin::PluginHandle<R>);

    impl<R: Runtime> std::fmt::Debug for Photos<R> {
        fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("Photos")
        }
    }

    impl<R: Runtime> Clone for Photos<R> {
        fn clone(&self) -> Self {
            Self(self.0.clone())
        }
    }

    impl<R: Runtime> Photos<R> {
        fn ask<T: DeserializeOwned>(
            &self,
            command: &str,
            payload: impl serde::Serialize,
        ) -> Result<T, PhotosError> {
            self.0
                .run_mobile_plugin::<T>(command, payload)
                .map_err(|error| PhotosError(error.to_string()))
        }

        /// What the phone offers. Asks the member nothing.
        pub fn available(&self) -> Result<Available, PhotosError> {
            self.ask("available", ())
        }

        /// Shows the camera for one photo, and asks for it the first time.
        /// A simulator has no camera: debug builds make a photo up there,
        /// with a place, a camera and a turn in its metadata, and reduce it
        /// as any other.
        pub fn take(&self) -> Result<Taken, PhotosError> {
            self.ask::<Answer>("take", ())?.taken()
        }

        /// Shows the photo picker, for `limit` photos at most.
        pub fn choose(&self, limit: usize) -> Result<Chosen, PhotosError> {
            let limit = limit.clamp(1, CHOSEN_MAX);
            self.ask::<Answer>("choose", serde_json::json!({"limit": limit}))?
                .chosen()
        }

        /// The next photo that was chosen, or [`Taken::Done`].
        pub fn next(&self) -> Result<Taken, PhotosError> {
            self.ask::<Answer>("next", ())?.taken()
        }

        /// Lets go of the photos chosen and not asked for.
        pub fn finish(&self) -> Result<(), PhotosError> {
            self.ask::<serde_json::Value>("finish", ()).map(|_| ())
        }
    }
}

#[cfg(target_os = "ios")]
pub use mobile::Photos;

/// The Swift entry point the iOS half exports. Tauri's binding declares it
/// through FFI, the crate's only `unsafe`, as in `device-places`.
#[cfg(target_os = "ios")]
#[allow(unsafe_code)]
mod ios_binding {
    tauri::ios_plugin_binding!(init_plugin_device_photos);

    /// The generated binding is private to this module; Tauri calls it.
    pub(super) fn entry_point() -> unsafe fn() -> *const std::ffi::c_void {
        init_plugin_device_photos
    }
}

/// The plugin. On iOS it registers the native half and manages a
/// [`Photos`]; elsewhere it manages nothing.
pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::<R>::new(NAME)
        .setup(|_app, _api| {
            #[cfg(target_os = "ios")]
            {
                use tauri::Manager;
                let handle = _api.register_ios_plugin(ios_binding::entry_point())?;
                _app.manage(mobile::Photos(handle));
            }
            Ok(())
        })
        .build()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn answer(value: Value) -> Answer {
        serde_json::from_value(value).expect("answer")
    }

    #[test]
    fn a_photo_arrives_as_bytes_within_the_limits() {
        let photo = json!({
            "outcome": "photo", "jpeg": "/9j/", "preview": "/9g=", "width": 4, "height": 3
        });
        assert_eq!(
            answer(photo.clone()).taken().expect("photo"),
            Taken::Photo(Copy {
                jpeg: vec![0xFF, 0xD8, 0xFF],
                preview: vec![0xFF, 0xD8],
                width: 4,
                height: 3,
            })
        );
        for (key, value) in [
            ("jpeg", "A".repeat(COPY_BYTES_MAX.div_ceil(3) * 4 + 4)),
            ("preview", "A".repeat(PREVIEW_BYTES_MAX.div_ceil(3) * 4 + 4)),
            ("jpeg", String::new()),
            ("jpeg", "not base64".into()),
        ] {
            let mut photo = photo.clone();
            photo[key] = json!(value);
            assert_eq!(
                answer(photo).taken().expect("refused"),
                Taken::Unusable(Unusable::TooLarge)
            );
        }
        for wrong in [json!({"width": 4}), json!({"outcome": 7})] {
            assert!(serde_json::from_value::<Answer>(wrong).is_err());
        }
        assert!(
            serde_json::from_value::<Answer>(json!({"outcome": "photo", "width": -1})).is_err()
        );
    }

    #[test]
    fn every_other_outcome_is_known_or_an_error() {
        let taken = |outcome: &str| answer(json!({"outcome": outcome})).taken();
        for (outcome, expected) in [
            ("not_fetched", Taken::Unusable(Unusable::NotFetched)),
            ("too_large", Taken::Unusable(Unusable::TooLarge)),
            ("not_an_image", Taken::Unusable(Unusable::NotAnImage)),
            ("cancelled", Taken::Cancelled),
            ("denied", Taken::Denied),
            ("restricted", Taken::Restricted),
            ("unavailable", Taken::Unavailable),
            ("done", Taken::Done),
        ] {
            assert_eq!(taken(outcome), Ok(expected));
        }
        assert!(taken("else").is_err());
        let chosen = |value: Value| answer(value).chosen();
        assert_eq!(
            chosen(json!({"outcome": "chosen", "count": 3})),
            Ok(Chosen::Photos(3))
        );
        assert_eq!(
            chosen(json!({"outcome": "chosen", "count": 900})),
            Ok(Chosen::Photos(CHOSEN_MAX))
        );
        assert_eq!(
            chosen(json!({"outcome": "chosen", "count": 0})),
            Ok(Chosen::Cancelled)
        );
        assert_eq!(
            chosen(json!({"outcome": "cancelled"})),
            Ok(Chosen::Cancelled)
        );
        assert!(chosen(json!({"outcome": "photo"})).is_err());
    }
}
