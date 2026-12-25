//! The files in a record's fields (ADR 0055 §§2, 5, 7 and 8). The engine
//! decides who may read, add, put back or erase one; the bytes are the
//! host's ([`FileKeeper`]), and a host without any answers
//! `files.unavailable`.
//!
//! What the page sends is never stored as it came. It may send a
//! signature's image, which the host makes again; a photo is only added by
//! the app itself.

use crate::handlers::{
    context, error_response, invalid_body, invalid_query, one_record_json, problem,
    respond_records, service,
};
use crate::{Caller, ObjectsHost, RequestId};
use async_trait::async_trait;
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use base64::Engine as _;
use platform_objects::file_fields::SIGNATURE_BYTES_MAX;
use platform_objects::record_files::{FileError, FileVariant, RecordFileError, FILES_UNAVAILABLE};
use platform_objects::{
    FieldType, FileTarget, MutationContext, ObjectError, ObjectService, RemovedFile,
    ValidationIssue,
};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

/// What the page sent for a signature. Untrusted.
pub struct SignatureUpload {
    /// The image as it came, at most [`SIGNATURE_BYTES_MAX`] bytes.
    pub image: Vec<u8>,
    pub signer: String,
    /// The signature the member was asked about replacing.
    pub replaces: Option<Uuid>,
}

/// Why a file was not added.
#[derive(Debug)]
pub enum NotAdded {
    /// This host takes no such file.
    Unavailable,
    /// The image is not one a field stores.
    Image,
    Refused(ObjectError),
    Failed(RecordFileError),
    /// Too many files wait to be saved already.
    TooManyWaiting,
    /// Not saved yet: the host keeps the image under this id and saves it
    /// itself once it can, so it must not be sent again.
    Kept {
        file: Uuid,
        error: RecordFileError,
    },
}

/// Where a host keeps the workspace's files. Every caller has asked the
/// engine first.
#[async_trait]
pub trait FileKeeper: Send + Sync {
    /// One variant of a file the engine let the member read.
    async fn read(&self, file: Uuid, variant: FileVariant) -> Result<Vec<u8>, RecordFileError>;

    /// Makes the image again and saves it with its record. The host owns it
    /// from here, whatever becomes of the request.
    async fn add_signature(
        &self,
        engine: &ObjectService,
        target: FileTarget,
        upload: SignatureUpload,
        context: MutationContext,
    ) -> Result<Uuid, NotAdded>;
}

fn unavailable() -> Response {
    problem(
        StatusCode::CONFLICT,
        FILES_UNAVAILABLE,
        "this workspace keeps no files here",
        Vec::new(),
    )
}

fn image_invalid() -> Response {
    problem(
        StatusCode::BAD_REQUEST,
        "validation.failed",
        "one or more values are invalid",
        vec![ValidationIssue::new(
            "image",
            "files.image_invalid",
            "the image is not one this field stores",
        )],
    )
}

/// Why the bytes could not be read or written.
fn file_problem(error: RecordFileError) -> Response {
    let error = match error {
        RecordFileError::Objects(error) => return error_response(error),
        RecordFileError::File(error) => error,
    };
    let (status, detail) = match &error {
        FileError::Missing | FileError::Damaged => {
            (StatusCode::NOT_FOUND, "the file is missing or damaged")
        }
        FileError::Locked => (
            StatusCode::CONFLICT,
            "the workspace is being locked or closed; ask again once it is open",
        ),
        FileError::TooLarge => (StatusCode::BAD_REQUEST, "the file is too large"),
        FileError::NoWorkspace
        | FileError::Unprotected
        | FileError::NotAFile
        | FileError::Exists
        | FileError::NoRandomness
        | FileError::Io(_) => {
            tracing::error!(code = error.code(), "a record's file failed");
            (
                StatusCode::SERVICE_UNAVAILABLE,
                "the file could not be read or saved",
            )
        }
    };
    problem(status, error.code(), detail, Vec::new())
}

/// An image, whose type is the engine's word and never sniffed.
fn image(kind: &'static str, bytes: Vec<u8>) -> Response {
    (
        [
            (header::CONTENT_TYPE, kind),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        bytes,
    )
        .into_response()
}

/// An id that is none names no file.
fn file_id(id: &str) -> Result<Uuid, ObjectError> {
    Uuid::try_parse(id).map_err(|_| ObjectError::NotFound)
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Size {
    Preview,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shown {
    #[serde(default)]
    size: Option<Size>,
}

/// Checked by `removed` or by what the record holds, then read.
async fn read<H: ObjectsHost>(
    state: H,
    caller: Caller,
    (object, record, field, file): (String, String, String, String),
    shown: Result<Query<Shown>, QueryRejection>,
    removed: bool,
) -> Result<Response, Response> {
    let Query(shown) = shown.map_err(|_| invalid_query())?;
    let engine = service(&state, &caller).await?;
    let file = file_id(&file).map_err(error_response)?;
    let kind = match removed {
        true => engine.removed_file(&object, &record, &field, file).await,
        false => engine.held_file(&object, &record, &field, file).await,
    }
    .map_err(error_response)?;
    // Only photos have a preview; a signature is small as it is.
    let variant = match shown.size {
        Some(Size::Preview) if kind == platform_objects::file_fields::PHOTO_TYPE => {
            FileVariant::Preview
        }
        _ => FileVariant::Original,
    };
    let bytes = state
        .files()
        .ok_or_else(unavailable)?
        .read(file, variant)
        .await
        .map_err(file_problem)?;
    Ok(image(kind, bytes))
}

type FilePath = Path<(Uuid, String, String, String, String)>;
type FieldPath = Path<(Uuid, String, String, String)>;

/// `GET .../records/{record}/files/{field}/{file}`: a file the record holds.
pub async fn get_file<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object, record, field, file)): FilePath,
    Extension(caller): Extension<Caller>,
    shown: Result<Query<Shown>, QueryRejection>,
) -> Response {
    read(state, caller, (object, record, field, file), shown, false)
        .await
        .unwrap_or_else(|response| response)
}

/// `GET .../files/{field}/removed/{file}`: one it held.
pub async fn get_removed_file<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object, record, field, file)): FilePath,
    Extension(caller): Extension<Caller>,
    shown: Result<Query<Shown>, QueryRejection>,
) -> Response {
    read(state, caller, (object, record, field, file), shown, true)
        .await
        .unwrap_or_else(|response| response)
}

fn removed_json(removed: &RemovedFile) -> Value {
    json!({
        "file": removed.reference,
        "removed_at": removed.removed_at,
        "erased_from": removed.erased_from,
    })
}

/// `GET .../files/{field}/removed`: the files the field held that wait to
/// be erased.
pub async fn list_removed_files<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object, record, field)): FieldPath,
    Extension(caller): Extension<Caller>,
) -> Response {
    let engine = match service(&state, &caller).await {
        Ok(engine) => engine,
        Err(response) => return response,
    };
    match engine.removed_files(&object, &record, &field).await {
        Ok(removed) => {
            let data: Vec<Value> = removed.iter().map(removed_json).collect();
            (
                [(header::CACHE_CONTROL, "no-store")],
                Json(json!({"data": data})),
            )
                .into_response()
        }
        Err(error) => error_response(error),
    }
}

/// `POST .../files/{field}/removed/{file}/restore`: puts a photo back.
pub async fn restore_file<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object, record, field, file)): FilePath,
    Extension(caller): Extension<Caller>,
    Extension(request_id): Extension<RequestId>,
) -> Response {
    let engine = match service(&state, &caller).await {
        Ok(engine) => engine,
        Err(response) => return response,
    };
    let file = match file_id(&file) {
        Ok(file) => file,
        Err(error) => return error_response(error),
    };
    let context = context(&request_id, &caller);
    match engine
        .restore_file(&object, &record, &field, file, context)
        .await
    {
        Ok(updated) => {
            let body = one_record_json(&engine, &object, &updated).await;
            respond_records(&state, &caller, StatusCode::OK, body).await
        }
        Err(error) => error_response(error),
    }
}

/// `DELETE .../files/{field}/removed/{file}`: erases a removed photo now.
pub async fn erase_removed_file<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object, record, field, file)): FilePath,
    Extension(caller): Extension<Caller>,
    Extension(request_id): Extension<RequestId>,
) -> Response {
    let engine = match service(&state, &caller).await {
        Ok(engine) => engine,
        Err(response) => return response,
    };
    let file = match file_id(&file) {
        Ok(file) => file,
        Err(error) => return error_response(error),
    };
    let context = context(&request_id, &caller);
    match engine
        .erase_removed_file(&object, &record, &field, file, context)
        .await
    {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => error_response(error),
    }
}

/// `GET .../files/{field}/changes`: what changed after the signature.
pub async fn changed_after_signing<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object, record, field)): FieldPath,
    Extension(caller): Extension<Caller>,
) -> Response {
    let engine = match service(&state, &caller).await {
        Ok(engine) => engine,
        Err(response) => return response,
    };
    match engine.changed_after_signing(&object, &record, &field).await {
        Ok(changed) => Json(json!({
            "signature": changed.signature,
            "tracked": changed.tracked,
            "fields": changed.fields,
            "unrecorded": changed.unrecorded,
        }))
        .into_response(),
        Err(error) => error_response(error),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewSignature {
    /// Base64.
    image: String,
    signer: String,
    #[serde(default)]
    replaces: Option<Uuid>,
    /// The version of the record the person signing was shown.
    #[serde(default)]
    shown_version: Option<i64>,
}

/// `POST .../records/{record}/files/{field}`: adds a signature.
pub async fn add_file<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object, record, field)): FieldPath,
    Extension(caller): Extension<Caller>,
    Extension(request_id): Extension<RequestId>,
    body: Result<Json<NewSignature>, JsonRejection>,
) -> Response {
    let engine = match service(&state, &caller).await {
        Ok(engine) => engine,
        Err(response) => return response,
    };
    // Who may, before anything is said of what was sent.
    let target = match engine.file_target(&object, &record, &field).await {
        Ok(target) => target,
        Err(error) => return error_response(error),
    };
    if target.kind() != FieldType::Signature {
        return problem(
            StatusCode::FORBIDDEN,
            "files.added_by_app_only",
            "photos are added by the app, not by a request",
            Vec::new(),
        );
    }
    let Some(keeper) = state.files() else {
        return unavailable();
    };
    let Ok(Json(body)) = body else {
        return invalid_body();
    };
    let target = match body.shown_version {
        Some(shown) => match target.shown_at(shown) {
            Ok(target) => target,
            Err(error) => return error_response(error),
        },
        None => target,
    };
    // Base64 takes four characters for each three bytes.
    if body.image.len() > SIGNATURE_BYTES_MAX.div_ceil(3) * 4 {
        return image_invalid();
    }
    let Ok(image) = base64::engine::general_purpose::STANDARD.decode(&body.image) else {
        return image_invalid();
    };
    let upload = SignatureUpload {
        image,
        signer: body.signer,
        replaces: body.replaces,
    };
    match keeper
        .add_signature(&engine, target, upload, context(&request_id, &caller))
        .await
    {
        Ok(file) => (StatusCode::CREATED, Json(json!({"id": file}))).into_response(),
        Err(error) => not_added(error),
    }
}

/// The problem a file that was not added is answered with, whoever brought
/// it: the page, or the app itself with a photo.
pub fn not_added(error: NotAdded) -> Response {
    match error {
        NotAdded::Unavailable => unavailable(),
        NotAdded::Image => image_invalid(),
        NotAdded::Refused(error) => error_response(error),
        NotAdded::Failed(error) => file_problem(error),
        NotAdded::TooManyWaiting => problem(
            StatusCode::CONFLICT,
            "files.too_many_waiting",
            "other files are still waiting to be saved",
            Vec::new(),
        ),
        NotAdded::Kept { file, error } => kept(file, error),
    }
}

/// The problem that stopped the save, and that the file is kept: the page
/// must not send it again.
fn kept(file: Uuid, error: RecordFileError) -> Response {
    let (status, code) = match &error {
        RecordFileError::File(FileError::Locked) => {
            (StatusCode::CONFLICT, FileError::Locked.code())
        }
        RecordFileError::File(error) => (StatusCode::SERVICE_UNAVAILABLE, error.code()),
        RecordFileError::Objects(ObjectError::Conflict(code)) => (StatusCode::CONFLICT, *code),
        RecordFileError::Objects(ObjectError::VersionConflict) => {
            (StatusCode::CONFLICT, "records.version_conflict")
        }
        RecordFileError::Objects(_) => (StatusCode::SERVICE_UNAVAILABLE, "platform.unavailable"),
    };
    (
        status,
        Json(json!({
            "type": "about:blank",
            "title": status.canonical_reason().unwrap_or("error"),
            "status": status.as_u16(),
            "code": code,
            "detail": "the image is kept and will be saved as soon as it can be; do not send it again",
            "kept": file,
        })),
    )
        .into_response()
}
