//! Deleting for good and emptying the workspace's one recycle bin (ADR 0056
//! §5). The engine decides who may and what goes; these routes only carry
//! what the member was shown, and what became of it.

use crate::handlers::{context, error_response, invalid_body, service};
use crate::{Caller, ObjectsHost, RequestId};
use axum::extract::rejection::JsonRejection;
use axum::extract::State;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use chrono::{DateTime, Utc};
use platform_objects::{BinBatch, BinChoice, BinDeletion, BinStays};
use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shown {
    object: String,
    id: String,
    version: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Question {
    records: Vec<Shown>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Confirmed {
    object: String,
    id: String,
    version: i64,
    /// Linked records the question said go with it.
    linked: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Deletion {
    records: Vec<Confirmed>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Batch {
    cutoff: DateTime<Utc>,
    count: i64,
    /// As the question gave it; the first batch is refused without it.
    #[serde(default)]
    fingerprint: Option<String>,
    #[serde(default)]
    cursor: Option<String>,
}

fn choice(object: String, public_id: String, version: i64) -> BinChoice {
    BinChoice {
        object,
        public_id,
        version,
    }
}

fn stays(record: &BinChoice, why: BinStays) -> Value {
    json!({
        "object": record.object,
        "id": record.public_id,
        "error": {"code": why.code()},
    })
}

/// What deleting the chosen records for good would take.
pub async fn preview<H: ObjectsHost>(
    State(state): State<H>,
    Extension(caller): Extension<Caller>,
    body: Result<Json<Question>, JsonRejection>,
) -> Response {
    let Ok(Json(question)) = body else {
        return invalid_body();
    };
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    let records: Vec<BinChoice> = question
        .records
        .into_iter()
        .map(|shown| choice(shown.object, shown.id, shown.version))
        .collect();
    match service.ask_to_delete_from_bin(&records).await {
        Ok(answer) => {
            let data: Vec<Value> = records
                .iter()
                .zip(answer.records)
                .map(|(record, found)| match found {
                    Ok(linked) => json!({
                        "object": record.object,
                        "id": record.public_id,
                        "linked": linked,
                    }),
                    Err(why) => stays(record, why),
                })
                .collect();
            Json(json!({"data": data, "linked": answer.linked})).into_response()
        }
        Err(error) => error_response(error),
    }
}

/// Deletes the chosen records for good, and says what became of each.
pub async fn delete<H: ObjectsHost>(
    State(state): State<H>,
    Extension(caller): Extension<Caller>,
    Extension(request_id): Extension<RequestId>,
    body: Result<Json<Deletion>, JsonRejection>,
) -> Response {
    let Ok(Json(deletion)) = body else {
        return invalid_body();
    };
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    let records: Vec<BinDeletion> = deletion
        .records
        .into_iter()
        .map(|confirmed| BinDeletion {
            record: choice(confirmed.object, confirmed.id, confirmed.version),
            linked: confirmed.linked,
        })
        .collect();
    match service
        .delete_from_bin(&records, context(&request_id, &caller))
        .await
    {
        Ok(done) => {
            let data: Vec<Value> = records
                .iter()
                .zip(done.records)
                .map(|(BinDeletion { record, .. }, outcome)| match outcome {
                    Ok(linked) => json!({
                        "object": record.object,
                        "id": record.public_id,
                        "deleted": true,
                        "linked": linked,
                    }),
                    Err(why) => {
                        let mut value = stays(record, why);
                        value["deleted"] = json!(false);
                        value
                    }
                })
                .collect();
            Json(json!({"data": data, "deleted": done.deleted})).into_response()
        }
        Err(error) => error_response(error),
    }
}

/// The cut-off and the counts for the question before emptying the bin.
pub async fn contents<H: ObjectsHost>(
    State(state): State<H>,
    Extension(caller): Extension<Caller>,
) -> Response {
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service.ask_to_empty_bin().await {
        Ok(asked) => Json(json!({
            "cutoff": asked.cutoff,
            "count": asked.counts.going,
            "linked": asked.counts.linked,
            "unrestorable": asked.counts.unrestorable,
            "staying": asked.counts.staying,
            "fingerprint": asked.fingerprint,
        }))
        .into_response(),
        Err(error) => error_response(error),
    }
}

/// Empties the next batch.
pub async fn empty<H: ObjectsHost>(
    State(state): State<H>,
    Extension(caller): Extension<Caller>,
    Extension(request_id): Extension<RequestId>,
    body: Result<Json<Batch>, JsonRejection>,
) -> Response {
    let Ok(Json(batch)) = body else {
        return invalid_body();
    };
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    let batch = BinBatch {
        cutoff: batch.cutoff,
        count: batch.count,
        fingerprint: batch.fingerprint,
        cursor: batch.cursor,
    };
    match service
        .empty_bin(&batch, context(&request_id, &caller))
        .await
    {
        Ok(done) => Json(json!({
            "deleted": done.deleted,
            "feature_off": done.feature_off,
            "remaining": done.remaining,
            "next_cursor": done.next_cursor,
        }))
        .into_response(),
        Err(error) => error_response(error),
    }
}
