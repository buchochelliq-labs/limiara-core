//! Photos for a record's field, from the camera or the library (ADR 0055
//! §7). The page asks; the shell takes, makes safe and saves. No photo's
//! bytes pass through the page, and the native half never learns which
//! record they are for.
//!
//! - `GET /api/device/photos` answers what this device offers:
//!   `{"camera": bool, "library": bool}`. It asks the member nothing.
//! - `POST /api/device/photos` with `{"object", "record", "field", "from"}`,
//!   where `from` is `camera` or `library`, opens it and answers once the
//!   member is done:
//!   `{"cancelled": bool, "added": [id], "kept": [id],
//!   "not_added": [{"code", "file"}]}`. One in `kept` is the app's and is
//!   saved later, as after the phone was locked; one in `not_added` is gone,
//!   and its code says why.
//! - `GET /api/device/files` answers the open workspace's images that wait to
//!   be saved, and those that are lost and that the member may not have heard
//!   of: `{"waiting": [...], "refused": [...]}`. Every photo in a `not_added`
//!   is among them, since the page that asked may be gone.
//! - `DELETE /api/device/files/refused/{id}` is the member having seen one,
//!   here or in the answer above, by the same id. `204`.
//!
//! The shell guards it, whatever the page asks:
//!
//! - **The member's rights come first**: the engine says whether they may add
//!   to this field of this record, and how many more it takes, before
//!   anything opens; the save asks again.
//! - **One at a time**: a second request while one is open is refused, and
//!   photos are taken over, made safe and saved one after another, so only
//!   one is held at a time.
//! - **What the phone hands over is untrusted**: see [`crate::images`].
//! - **It goes on without the page**: a page that is gone loses no photo, nor
//!   the word that one was lost.

use crate::backup::remove_scratch;
use crate::images::clean_photo;
use device_photos::{Available, Chosen, Taken, Unusable, CHOSEN_MAX};
use http::{Method, Request, Response, StatusCode};
use platform_device::app::Controller;
use platform_device::photos::{FileProblem, PhotoPlace};
use platform_objects::PhotoSource;
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use uuid::Uuid;

/// The shell route for taking and choosing photos.
pub const PHOTOS_PATH: &str = "/api/device/photos";
/// The shell route for the images on their way to a record.
pub const FILES_PATH: &str = "/api/device/files";
/// What a refused image's id is under.
const REFUSED_PREFIX: &str = "/api/device/files/refused/";

/// The folder in the app's temporary directory where the plugin reads a
/// chosen photo (`PhotosPlugin.swift` has the same name).
const OWN_COPIES: &str = "device-photos";
/// How the folders begin where iOS writes the picker's copy before that:
/// one for each, in the temporary directory or in `TemporaryItems` there.
/// The `ios` workflow checks that they still do.
const PICKER_COPIES: &str = ".com.apple.Foundation.NSItemProvider.";
const TEMPORARY_ITEMS: &str = "TemporaryItems";

/// The most bytes of a request: four short names.
const REQUEST_BYTES_MAX: usize = 4 * 1024;

/// The phone's camera and photo picker. `take` and `choose` block until the
/// member is done, `next` while a photo is fetched and made smaller.
pub trait Camera: Send + Sync {
    fn available(&self) -> Result<Available, String>;
    fn take(&self) -> Result<Taken, String>;
    fn choose(&self, limit: usize) -> Result<Chosen, String>;
    fn next(&self) -> Result<Taken, String>;
    fn finish(&self) -> Result<(), String>;
}

/// The shell's photos: the camera and the picker, when the device has them,
/// and whether one is open.
pub struct Photos {
    camera: Option<Arc<dyn Camera>>,
    picks: Arc<Picks>,
}

/// Whether the camera or the picker is open, and where the picker's copies
/// are: they are deleted only while neither is.
#[derive(Default)]
struct Picks {
    open: Mutex<bool>,
    temporary: Option<PathBuf>,
}

impl Picks {
    /// A panic elsewhere leaves nothing half done in a yes or no.
    fn state(&self) -> MutexGuard<'_, bool> {
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Deletes the copies of chosen photos that were left. They are the
    /// originals, with their places, and one stays when the app ends between
    /// the picker's writing it and the plugin's reading it. Nothing else in
    /// the temporary directory is touched.
    fn clear(&self) {
        let Some(temporary) = &self.temporary else {
            return;
        };
        remove_scratch(&temporary.join(OWN_COPIES));
        for folder in [temporary.clone(), temporary.join(TEMPORARY_ITEMS)] {
            let Ok(entries) = std::fs::read_dir(folder) else {
                continue;
            };
            for entry in entries.flatten() {
                if entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(PICKER_COPIES)
                {
                    remove_scratch(&entry.path());
                }
            }
        }
    }
}

/// Lets the next request open something once this one is over, however it
/// ends, and deletes what it left first.
struct Open(Arc<Picks>);

impl Drop for Open {
    fn drop(&mut self) {
        let mut open = self.0.state();
        self.0.clear();
        *open = false;
    }
}

/// Lets go of the photos chosen and not asked for, however the loop ends.
struct Selection(Arc<dyn Camera>);

impl Drop for Selection {
    fn drop(&mut self) {
        if let Err(error) = self.0.finish() {
            eprintln!("letting go of the chosen photos failed: {error}");
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Asked {
    object: String,
    record: String,
    field: String,
    from: From,
}

#[derive(Deserialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "lowercase")]
enum From {
    Camera,
    Library,
}

/// What became of each photo.
#[derive(Default)]
struct Outcome {
    added: Vec<Uuid>,
    kept: Vec<Value>,
    not_added: Vec<Value>,
}

impl Photos {
    /// Photos through `camera`, when the device has one.
    pub fn new(camera: Option<Arc<dyn Camera>>) -> Self {
        Self {
            camera,
            picks: Arc::default(),
        }
    }

    /// Where the phone puts the picker's copies: what an earlier run left
    /// there is deleted now, and whenever [`Self::clear_copies`] is called.
    pub fn clearing(mut self, temporary: PathBuf) -> Self {
        self.picks = Arc::new(Picks {
            temporary: Some(temporary),
            ..Picks::default()
        });
        self.clear_copies();
        self
    }

    /// Deletes what the picker left. While it is open that waits: its end
    /// does the same, so that no photo goes that is being read.
    pub fn clear_copies(&self) {
        let open = self.picks.state();
        if !*open {
            self.picks.clear();
        }
    }

    /// A device with neither: the page offers nothing.
    pub fn none() -> Self {
        Self::new(None)
    }

    pub fn answers(path: &str) -> bool {
        path == PHOTOS_PATH || path == FILES_PATH || path.starts_with(REFUSED_PREFIX)
    }

    /// Answers one request to the routes above. `saved` is called after each
    /// photo that is in its record.
    pub async fn respond(
        &self,
        controller: &Arc<Controller>,
        request: &Request<Vec<u8>>,
        saved: impl Fn() + Send + Sync + 'static,
    ) -> Response<Vec<u8>> {
        let path = request.uri().path();
        match (path, request.method()) {
            (FILES_PATH, &Method::GET) => match controller.files_on_their_way().await {
                Ok(files) => crate::json_response(
                    StatusCode::OK,
                    &serde_json::to_value(files).unwrap_or_default(),
                ),
                Err(refused) => crate::json_response(refused.status, &refused.body),
            },
            (PHOTOS_PATH, &Method::GET) => self.available().await,
            (PHOTOS_PATH, &Method::POST) => self.add(controller, request, saved).await,
            (PHOTOS_PATH | FILES_PATH, _) => crate::plain(StatusCode::METHOD_NOT_ALLOWED),
            (path, method) => {
                let file = path
                    .strip_prefix(REFUSED_PREFIX)
                    .and_then(|file| Uuid::parse_str(file).ok());
                match file {
                    Some(file) if method == Method::DELETE => {
                        match controller.refused_file_seen(file).await {
                            Ok(()) => crate::plain(StatusCode::NO_CONTENT),
                            Err(refused) => crate::json_response(refused.status, &refused.body),
                        }
                    }
                    Some(_) => crate::plain(StatusCode::METHOD_NOT_ALLOWED),
                    None => crate::plain(StatusCode::NOT_FOUND),
                }
            }
        }
    }

    async fn available(&self) -> Response<Vec<u8>> {
        let offered = match self.camera.clone() {
            Some(camera) => blocking(move || camera.available()).await,
            None => Ok(Available::default()),
        };
        let offered = offered.unwrap_or_else(|error| {
            eprintln!("asking for the camera failed: {error}");
            Available::default()
        });
        crate::json_response(
            StatusCode::OK,
            &json!({"camera": offered.camera, "library": offered.library}),
        )
    }

    async fn add(
        &self,
        controller: &Arc<Controller>,
        request: &Request<Vec<u8>>,
        saved: impl Fn() + Send + Sync + 'static,
    ) -> Response<Vec<u8>> {
        let asked = (request.body().len() <= REQUEST_BYTES_MAX)
            .then(|| serde_json::from_slice::<Asked>(request.body()).ok())
            .flatten();
        let Some(asked) = asked else {
            return crate::problem(
                StatusCode::BAD_REQUEST,
                "request.invalid",
                "name an object, a record and a field, and the camera or the library",
            );
        };
        let Some(camera) = self.camera.clone() else {
            return unavailable();
        };
        if std::mem::replace(&mut *self.picks.state(), true) {
            return crate::problem(
                StatusCode::CONFLICT,
                "photos.busy",
                "the camera or the photo library is already open; finish there first",
            );
        }
        let open = Open(self.picks.clone());
        let place = controller
            .photo_place(&asked.object, &asked.record, &asked.field)
            .await;
        let place = match place {
            Ok(place) => place,
            Err(refused) => return crate::json_response(refused.status, &refused.body),
        };
        let controller = controller.clone();
        // On its own: the member's photo is saved even if the page is gone.
        let adding = tokio::spawn(async move {
            let _open = open;
            match asked.from {
                From::Camera => take(&controller, camera, &place, &saved).await,
                From::Library => choose(&controller, camera, &place, &saved).await,
            }
        });
        match adding.await {
            Ok(response) => response,
            Err(error) => failed(&error.to_string()),
        }
    }
}

async fn take(
    controller: &Controller,
    camera: Arc<dyn Camera>,
    place: &PhotoPlace,
    saved: &(impl Fn() + Send + Sync),
) -> Response<Vec<u8>> {
    let mut outcome = Outcome::default();
    match blocking(move || camera.take()).await {
        Ok(Taken::Cancelled | Taken::Done) => return outcome.answer(true),
        Ok(Taken::Denied) => {
            return crate::problem(
                StatusCode::FORBIDDEN,
                "photos.denied",
                "the camera is turned off for this app in Settings",
            )
        }
        Ok(Taken::Restricted) => {
            return crate::problem(
                StatusCode::FORBIDDEN,
                "photos.restricted",
                "a rule on this device keeps the camera off",
            )
        }
        Ok(Taken::Unavailable) => return unavailable(),
        Ok(taken) => {
            outcome
                .save(controller, place, taken, PhotoSource::Camera, saved)
                .await;
        }
        Err(error) => return failed(&error),
    }
    outcome.answer(false)
}

async fn choose(
    controller: &Controller,
    camera: Arc<dyn Camera>,
    place: &PhotoPlace,
    saved: &(impl Fn() + Send + Sync),
) -> Response<Vec<u8>> {
    let limit = place.room().min(CHOSEN_MAX);
    let picker = camera.clone();
    let mut outcome = Outcome::default();
    let count = match blocking(move || picker.choose(limit)).await {
        Ok(Chosen::Photos(count)) => count.min(limit),
        Ok(Chosen::Cancelled) => return outcome.answer(true),
        Ok(Chosen::Unavailable) => return unavailable(),
        Err(error) => return failed(&error),
    };
    let _selection = Selection(camera.clone());
    for _ in 0..count {
        let next = camera.clone();
        match blocking(move || next.next()).await {
            Ok(Taken::Done) => break,
            Ok(taken) => {
                outcome
                    .save(controller, place, taken, PhotoSource::Library, saved)
                    .await;
            }
            // This one failed, and those after it may not.
            Err(error) => {
                eprintln!("reading a chosen photo failed: {error}");
                outcome.not_added(controller, place, "photos.failed");
            }
        }
    }
    outcome.answer(false)
}

impl Outcome {
    /// The photo is lost. The notice tells of it until a page that showed
    /// this answer says so, by its id: the page may be gone.
    fn not_added(&mut self, controller: &Controller, place: &PhotoPlace, code: &str) {
        let file = controller.photo_lost(place, code);
        self.not_added.push(json!({"code": code, "file": file}));
    }

    async fn save(
        &mut self,
        controller: &Controller,
        place: &PhotoPlace,
        taken: Taken,
        source: PhotoSource,
        saved: &(impl Fn() + Send + Sync),
    ) {
        let copy = match taken {
            Taken::Photo(copy) => Ok(copy),
            Taken::Unusable(Unusable::NotFetched) => Err("photos.not_fetched"),
            Taken::Unusable(Unusable::TooLarge) => Err("photos.too_large"),
            Taken::Unusable(Unusable::NotAnImage) => Err("photos.not_an_image"),
            Taken::Cancelled
            | Taken::Denied
            | Taken::Restricted
            | Taken::Unavailable
            | Taken::Done => Err("photos.failed"),
        };
        let clean = match copy {
            Ok(copy) => blocking(move || {
                clean_photo(&copy.jpeg, &copy.preview, (copy.width, copy.height))
                    .map_err(|error| error.to_string())
            })
            .await
            .map_err(|_| "photos.not_an_image"),
            Err(code) => Err(code),
        };
        let clean = match clean {
            Ok(clean) => clean,
            Err(code) => return self.not_added(controller, place, code),
        };
        match controller.add_photo(place, clean, source).await {
            Ok(file) => {
                self.added.push(file);
                saved();
            }
            Err(refused) => self.refused(controller, place, &refused),
        }
    }

    fn refused(&mut self, controller: &Controller, place: &PhotoPlace, refused: &FileProblem) {
        if refused.body["kept"].is_string() {
            self.kept.push(refused.body["kept"].clone());
            return;
        }
        self.not_added(controller, place, refused.telling_code());
    }

    fn answer(self, cancelled: bool) -> Response<Vec<u8>> {
        crate::json_response(
            StatusCode::OK,
            &json!({
                "cancelled": cancelled,
                "added": self.added,
                "kept": self.kept,
                "not_added": self.not_added,
            }),
        )
    }
}

/// Runs what blocks off the runtime's threads.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(work)
        .await
        .unwrap_or_else(|error| Err(error.to_string()))
}

fn unavailable() -> Response<Vec<u8>> {
    crate::problem(
        StatusCode::SERVICE_UNAVAILABLE,
        "photos.unavailable",
        "this device cannot take or choose photos",
    )
}

/// The platform's message names no photo and no record: only it is logged.
fn failed(error: &str) -> Response<Vec<u8>> {
    eprintln!("taking a photo failed: {error}");
    crate::problem(
        StatusCode::BAD_GATEWAY,
        "photos.failed",
        "the camera or the photo library could not be opened; try again",
    )
}
