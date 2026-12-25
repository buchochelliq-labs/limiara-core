//! The bridge's record draft routes (ADR 0036 §10): the member's drafts,
//! kept in the workspace's encrypted file, so the offline lease locks them
//! and a wipe or sign-out deletes them with the file.
//!
//! - `GET .../drafts`: the member's drafts, newest first.
//! - `DELETE .../drafts`: discards them all.
//! - `GET|PUT|DELETE .../drafts/{draft}`: one draft.
//! - `POST .../drafts/sweep`: deletes the expired ones now.
//! - `GET .../drafts/notices`: the notice counts.
//! - `POST .../drafts/notices`: acknowledges the counts the shell showed.
//!
//! Every route runs as the signed-in member on the bridge's own workspace
//! (the boundary answers `404 workspace.not_found` for any other), and the
//! engine names that member in every query, so no route reaches another
//! member's drafts. A locked replica answers `409 sync.lease_expired`.
//! Draft writes are not record changes: they enter no change log, push
//! queue or change feed, and the assistant bridge has no operation that
//! reaches them.

use crate::{problem, DeviceHost};
use axum::extract::{Extension, Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use platform_objects::{LocalDraft, LocalDraftNotices, ObjectError, PutLocalDraft};
use platform_objects_http::Caller;
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

/// The `drafts` block of the bridge's UI contributions (ADR 0036 §3):
/// drafts live in this host, with the expiry the replica last took.
pub(crate) async fn contribution(host: &DeviceHost) -> Result<Value, Response> {
    let settings = host
        .engine()
        .draft_settings()
        .await
        .map_err(platform_objects_http::error_response)?;
    Ok(json!({
        "store": "host",
        "expiry_days": settings.expiry_days,
        "max_drafts": platform_objects::LOCAL_DRAFTS_MAX,
        "max_bytes": platform_objects::LOCAL_DRAFT_BYTES_MAX,
    }))
}

fn draft_json(draft: &LocalDraft) -> Value {
    json!({
        "id": draft.id,
        "key": draft.key,
        "kind": draft.kind,
        "object": draft.object,
        "changed_at": draft.changed_at,
        "revision": draft.revision,
        "writer": draft.writer,
        "size": draft.size,
        "document": draft.document,
    })
}

fn error(error: ObjectError) -> Response {
    match error {
        ObjectError::NotFound => {
            problem(StatusCode::NOT_FOUND, "drafts.not_found", "draft not found")
        }
        ObjectError::Conflict(code) => problem(StatusCode::CONFLICT, code, conflict_detail(code)),
        ObjectError::Validation(issues) => {
            let code = issues.first().map_or("drafts.invalid", |issue| issue.code);
            let status = if code == "drafts.too_large" {
                StatusCode::PAYLOAD_TOO_LARGE
            } else {
                StatusCode::UNPROCESSABLE_ENTITY
            };
            let detail = issues
                .first()
                .map_or_else(String::new, |issue| issue.detail.clone());
            problem(status, code, &detail)
        }
        _ => crate::offline(),
    }
}

/// The sentence for each refusal the draft routes can give.
fn conflict_detail(code: &str) -> &'static str {
    match code {
        "sync.lease_expired" => "this device must reach the server before drafts can be used again",
        "drafts.revision_conflict" => "the draft was changed in another tab or view",
        "drafts.kept_read_only" => {
            "unsent changes kept from a record can only be read or discarded"
        }
        "drafts.key_changed" => "a draft stays with the form it was started for",
        _ => "the draft could not be changed",
    }
}

/// The largest body a draft write takes: the document's limit and room
/// for the key, kind, object and writer around it.
pub(crate) const PUT_BODY_MAX: usize = platform_objects::LOCAL_DRAFT_BYTES_MAX + 16 * 1024;

fn too_large() -> Response {
    problem(
        StatusCode::PAYLOAD_TOO_LARGE,
        "drafts.too_large",
        "too large to keep as a draft",
    )
}

fn not_found() -> Response {
    problem(StatusCode::NOT_FOUND, "drafts.not_found", "draft not found")
}

/// A standalone workspace has no lease; a replica's locks drafts too.
async fn open(host: &DeviceHost) -> Result<(), Response> {
    if host.mode() == crate::Mode::Replica {
        host.unlocked().await?;
    }
    Ok(())
}

pub(crate) async fn list(
    State(host): State<DeviceHost>,
    Extension(caller): Extension<Caller>,
) -> Response {
    if let Err(response) = open(&host).await {
        return response;
    }
    match host.speaking(&caller).local_drafts().await {
        Ok(drafts) => Json(json!({
            "data": drafts.iter().map(draft_json).collect::<Vec<_>>(),
        }))
        .into_response(),
        Err(failure) => error(failure),
    }
}

pub(crate) async fn clear(State(host): State<DeviceHost>) -> Response {
    if let Err(response) = open(&host).await {
        return response;
    }
    match host.engine().clear_local_drafts().await {
        Ok(_) => StatusCode::NO_CONTENT.into_response(),
        Err(failure) => error(failure),
    }
}

pub(crate) async fn get_one(
    State(host): State<DeviceHost>,
    Extension(caller): Extension<Caller>,
    Path((_workspace, id)): Path<(Uuid, String)>,
) -> Response {
    // A draft id is a UUID; anything else names no draft.
    let Ok(id) = Uuid::parse_str(&id) else {
        return not_found();
    };
    if let Err(response) = open(&host).await {
        return response;
    }
    match host.speaking(&caller).local_draft(id).await {
        Ok(draft) => Json(draft_json(&draft)).into_response(),
        Err(failure) => error(failure),
    }
}

pub(crate) async fn put(
    State(host): State<DeviceHost>,
    Extension(caller): Extension<Caller>,
    Path((_workspace, id)): Path<(Uuid, String)>,
    body: Result<Json<PutLocalDraft>, axum::extract::rejection::JsonRejection>,
) -> Response {
    // A draft id is a UUID; anything else names no draft.
    let Ok(id) = Uuid::parse_str(&id) else {
        return not_found();
    };
    let input = match body {
        Ok(Json(input)) => input,
        // Past the body limit set on the route.
        Err(rejection) if rejection.status() == StatusCode::PAYLOAD_TOO_LARGE => {
            return too_large();
        }
        Err(_) => {
            return problem(
                StatusCode::UNPROCESSABLE_ENTITY,
                "drafts.invalid",
                "a draft names its key, kind, object, document, writer and expected revision",
            )
        }
    };
    if let Err(response) = open(&host).await {
        return response;
    }
    match host.speaking(&caller).put_local_draft(id, input).await {
        Ok(draft) => Json(draft_json(&draft)).into_response(),
        Err(failure) => error(failure),
    }
}

pub(crate) async fn delete(
    State(host): State<DeviceHost>,
    Path((_workspace, id)): Path<(Uuid, String)>,
) -> Response {
    // A draft id is a UUID; anything else names no draft.
    let Ok(id) = Uuid::parse_str(&id) else {
        return not_found();
    };
    if let Err(response) = open(&host).await {
        return response;
    }
    match host.engine().delete_local_draft(id).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(failure) => error(failure),
    }
}

/// Sweeps with the workspace's expiry, as the shell does when it starts,
/// changes workspace and every hour (ADR 0036 §9). Locked like the other
/// routes: while the lease is locked the device's clock is not trusted.
pub(crate) async fn sweep(State(host): State<DeviceHost>) -> Response {
    if let Err(response) = open(&host).await {
        return response;
    }
    match host.engine().sweep_local_drafts().await {
        Ok(expired) => Json(json!({"expired": expired})).into_response(),
        Err(failure) => error(failure),
    }
}

fn notices_json(notices: LocalDraftNotices) -> Value {
    json!({
        "expired": notices.expired,
        "dropped": notices.dropped,
        "kept": notices.kept,
        "returned": notices.returned,
        "unrestored": notices.unrestored,
    })
}

/// The member's notice counts, unchanged.
pub(crate) async fn notices(State(host): State<DeviceHost>) -> Response {
    if let Err(response) = open(&host).await {
        return response;
    }
    match host.engine().local_draft_notices().await {
        Ok(notices) => Json(notices_json(notices)).into_response(),
        Err(failure) => error(failure),
    }
}

/// The counts the shell showed; any it did not show are left out.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Seen {
    #[serde(default)]
    expired: i64,
    #[serde(default)]
    kept: i64,
    /// The member's unsent changes that went with a field that left the
    /// device (ADR 0036 §5.5). The shell's own count of drafts it could
    /// not read never comes here.
    #[serde(default)]
    dropped: i64,
    /// Records whose unsent changes were handed back to the member because
    /// they may no longer change those fields (ADR 0024 §3).
    #[serde(default)]
    returned: i64,
    /// Records restored here that left before the restore was sent (ADR
    /// 0056 §5).
    #[serde(default)]
    unrestored: i64,
}

/// Acknowledges what the shell showed: those counts are taken off, and
/// counts added since it read them stay for the next notice.
pub(crate) async fn acknowledge_notices(
    State(host): State<DeviceHost>,
    body: Result<Json<Seen>, axum::extract::rejection::JsonRejection>,
) -> Response {
    if let Err(response) = open(&host).await {
        return response;
    }
    let Ok(Json(seen)) = body else {
        return problem(
            StatusCode::UNPROCESSABLE_ENTITY,
            "drafts.invalid",
            "name the expired and kept counts shown",
        );
    };
    let counts = [
        seen.expired,
        seen.kept,
        seen.dropped,
        seen.returned,
        seen.unrestored,
    ];
    if counts.iter().any(|count| *count < 0) {
        return problem(
            StatusCode::UNPROCESSABLE_ENTITY,
            "drafts.invalid",
            "counts are 0 or more",
        );
    }
    let seen = LocalDraftNotices {
        expired: seen.expired,
        kept: seen.kept,
        dropped: seen.dropped,
        returned: seen.returned,
        unrestored: seen.unrestored,
    };
    match host.engine().acknowledge_local_draft_notices(seen).await {
        Ok(left) => Json(notices_json(left)).into_response(),
        Err(failure) => error(failure),
    }
}
