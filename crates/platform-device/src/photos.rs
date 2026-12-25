//! Photos the app itself adds to a record's field (ADR 0055 §§4, 6 and 7).
//!
//! The page asks for the camera or the library and never sends a photo's
//! bytes. The shell takes the image, makes it safe and hands it over here,
//! where it goes to the same keeper as a signature: it is the open
//! workspace's from then on, whatever becomes of the request.
//!
//! Whether the member may add one is asked before the camera opens, by the
//! code an ordinary save goes through, and once more by the save itself.

use crate::app::Controller;
use crate::file_saves::{FileOnItsWay, FileSaves, FilesOnTheirWay, RefusedFile};
use chrono::Utc;
use http::StatusCode;
use platform_objects::{
    CleanImage, FieldType, FileDetails, FileTarget, MutationContext, ObjectError, ObjectService,
    PhotoSource,
};
use platform_objects_http::{not_added, NotAdded};
use serde_json::Value;
use uuid::Uuid;

/// A refusal of a file, as the file routes answer it.
#[derive(Debug, Clone, PartialEq)]
pub struct FileProblem {
    pub status: StatusCode,
    /// The problem: its `code`, `errors`, and `kept` when the app holds the
    /// image and saves it later.
    pub body: Value,
}

/// More than a problem ever takes.
const PROBLEM_BYTES_MAX: usize = 64 * 1024;

impl FileProblem {
    pub(crate) async fn of(error: NotAdded) -> Self {
        let (parts, body) = not_added(error).into_parts();
        let body = axum::body::to_bytes(body, PROBLEM_BYTES_MAX).await;
        Self {
            status: parts.status,
            body: body
                .ok()
                .and_then(|body| serde_json::from_slice(&body).ok())
                .unwrap_or_default(),
        }
    }

    /// The problem's stable code.
    pub fn code(&self) -> &str {
        self.body["code"].as_str().unwrap_or_default()
    }
}

/// A field the member may add photos to, as it was when they began.
#[derive(Clone)]
pub struct PhotoPlace {
    engine: ObjectService,
    target: FileTarget,
    room: usize,
}

impl std::fmt::Debug for PhotoPlace {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("PhotoPlace").finish_non_exhaustive()
    }
}

impl PhotoPlace {
    /// How many more photos the field takes, at least one.
    pub fn room(&self) -> usize {
        self.room
    }
}

impl Controller {
    /// Whether the member may add a photo to this field of this record now,
    /// to be asked before the camera or the library opens.
    pub async fn photo_place(
        &self,
        object: &str,
        record: &str,
        field: &str,
    ) -> Result<PhotoPlace, FileProblem> {
        match self.find_photo_place(object, record, field).await {
            Ok(place) => Ok(place),
            Err(error) => Err(FileProblem::of(error).await),
        }
    }

    async fn find_photo_place(
        &self,
        object: &str,
        record: &str,
        field: &str,
    ) -> Result<PhotoPlace, NotAdded> {
        let bridge = self.bridge().ok_or(NotAdded::Unavailable)?;
        let host = bridge.host();
        if !host.keeps_files() {
            return Err(NotAdded::Unavailable);
        }
        let engine = host.engine().clone();
        let target = engine
            .file_target(object, record, field)
            .await
            .map_err(NotAdded::Refused)?;
        if target.kind() != FieldType::Photos {
            return Err(NotAdded::Refused(ObjectError::NotFound));
        }
        if let Some(full) = target.full() {
            return Err(NotAdded::Refused(full));
        }
        // Those that wait take their places too.
        let waiting = self
            .files_on_their_way()
            .waiting
            .iter()
            .filter(|one| {
                target.place() == (one.object.as_str(), one.record.as_str(), one.field.as_str())
            })
            .count();
        let room = target.room().saturating_sub(waiting);
        if room == 0 {
            return Err(NotAdded::TooManyWaiting);
        }
        Ok(PhotoPlace {
            engine,
            target,
            room,
        })
    }

    /// Saves a photo the shell took and made safe. It belongs to the app from
    /// here: a refusal that has `kept` says that it is saved later.
    pub async fn add_photo(
        &self,
        place: &PhotoPlace,
        image: CleanImage,
        source: PhotoSource,
    ) -> Result<Uuid, FileProblem> {
        let details = FileDetails::Photo {
            source,
            caption: None,
        };
        let context = MutationContext::new(Uuid::now_v7());
        let saves: &std::sync::Arc<FileSaves> = self.file_saves();
        match saves
            .add(&place.engine, place.target.clone(), image, details, context)
            .await
        {
            Ok(file) => Ok(file),
            Err(error) => Err(FileProblem::of(error).await),
        }
    }

    /// Keeps that a photo for this place is lost, for the member to be told
    /// of until [`Self::refused_file_seen`] says that they were. Whoever
    /// asked for it may be gone, and the shell cannot know: a page that shows
    /// the answer says so by the id this gives.
    pub fn photo_lost(&self, place: &PhotoPlace, code: &str, errors: Value) -> Uuid {
        let file = Uuid::now_v7();
        let (object, record, field) = place.target.place();
        let refused = RefusedFile {
            file: FileOnItsWay {
                file,
                object: object.to_owned(),
                record: record.to_owned(),
                field: field.to_owned(),
                kind: "photo",
                at: Utc::now(),
            },
            code: code.to_owned(),
            errors,
        };
        self.file_saves()
            .tell(place.engine.caller().tenant_id(), refused);
        file
    }

    /// The open workspace's images that wait to be saved, and those refused
    /// when nobody waited for the answer.
    pub fn files_on_their_way(&self) -> FilesOnTheirWay {
        self.file_saves().on_their_way()
    }

    /// The member saw that this image was refused.
    pub fn refused_file_seen(&self, file: Uuid) {
        self.file_saves().refusal_seen(file);
    }
}
