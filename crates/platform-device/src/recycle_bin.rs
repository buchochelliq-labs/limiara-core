//! The bridge's routes for when a local workspace's recycle bins start
//! being emptied (ADR 0055 §5).
//!
//! - `GET .../recycle-bin`: the removal date, and the bins and files to name.
//! - `POST .../recycle-bin/told`: the page showed the notice in front, or
//!   had none to show; `dismissed` when the member closed it.
//!
//! Only a local workspace serves them. A synced workspace's server empties
//! its bins, so a replica answers that there is no such route.

use crate::{offline, problem, DeviceHost, Mode};
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use platform_objects::{ObjectError, RemovalStatus};
use platform_objects_http::Caller;
use serde::Deserialize;

/// More bins than a workspace has objects.
const BINS_MAX: usize = 10_000;

/// What the page told the member.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Told {
    /// The API names of the objects whose bins the notice named.
    bins: Vec<String>,
    /// The API names of the objects whose files it named. A page that does
    /// not know of them leaves them out, and then sets no date while any wait.
    #[serde(default)]
    files: Vec<String>,
    #[serde(default)]
    dismissed: bool,
}

fn answer(status: Result<RemovalStatus, ObjectError>) -> Response {
    match status {
        Ok(status) => Json(status).into_response(),
        Err(ObjectError::Conflict(code)) => problem(
            StatusCode::CONFLICT,
            code,
            "the workspace cannot be read now",
        ),
        Err(_) => offline(),
    }
}

fn not_here() -> Response {
    problem(
        StatusCode::NOT_FOUND,
        "resource.unavailable",
        "the requested resource is unavailable",
    )
}

pub(crate) async fn status(
    State(host): State<DeviceHost>,
    Extension(caller): Extension<Caller>,
) -> Response {
    if host.mode() != Mode::Standalone {
        return not_here();
    }
    answer(host.speaking(&caller).removal_status().await)
}

pub(crate) async fn told(
    State(host): State<DeviceHost>,
    Extension(caller): Extension<Caller>,
    body: Result<Json<Told>, axum::extract::rejection::JsonRejection>,
) -> Response {
    if host.mode() != Mode::Standalone {
        return not_here();
    }
    let Ok(Json(told)) = body else {
        return invalid();
    };
    if told.bins.len() > BINS_MAX || told.files.len() > BINS_MAX {
        return invalid();
    }
    answer(
        host.speaking(&caller)
            .removal_told(&told.bins, &told.files, told.dismissed)
            .await,
    )
}

fn invalid() -> Response {
    problem(
        StatusCode::BAD_REQUEST,
        "recycle_bin.told_invalid",
        "bins and files list object names, and dismissed is true or false",
    )
}
