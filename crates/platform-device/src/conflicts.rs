//! Reviewing sync conflicts on the device (ADR 0036 slice 2, ADR 0041 §8):
//! the bridge's routes over the conflicts the replica holds for the
//! signed-in member.
//!
//! - `GET /api/v1/workspaces/{id}/sync/conflicts` lists them, each record
//!   field by field with where both sides started, the office's value and
//!   the member's, for fields the member may read only. A record no longer
//!   available to the member is listed with no values or name at all.
//! - `POST .../sync/conflicts/{object}/{record}/settle` settles one with
//!   `{"choice": "mine" | "office" | "fields", "fields": {...},
//!   "keep_deletion": bool}`. Settling is the replica's ordinary settle: the
//!   kept changes become the member's own edits and push with the next sync,
//!   where the server checks and audits them as any change.
//!   The answer names the member's changes that were not kept because they
//!   may no longer make them (`dropped`), and counts those to fields they
//!   may no longer read (`hidden`).
//! - `DELETE .../sync/conflicts/{object}/{record}` removes a conflict on a
//!   record that is no longer available. The member's changes to such a
//!   record were not sent; when the record left the device they were kept
//!   as the member's `kept` draft (ADR 0036 §10), whose id the list names
//!   as `kept_draft`, and only then. Removing the conflict leaves the
//!   draft as it is.
//!
//! The server answers none of these routes; only a replica's contributions
//! say `sync_conflicts`, so the web shell offers the review only there.

use crate::{offline, problem, DeviceHost};
use axum::extract::{Extension, Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use platform_objects::{
    kept_draft_key, ConflictChoice, DeleteConflict, HeldConflict, MutationContext, ObjectError,
    Side, CHOICE_INVALID, CONFLICT_NOT_HELD, KEPT_DRAFT_KIND,
};
use platform_objects_http::ObjectsHost;
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use tower_http::request_id::RequestId;
use uuid::Uuid;

/// The member's choice for one record.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SettleBody {
    choice: String,
    #[serde(default)]
    fields: BTreeMap<String, String>,
    #[serde(default)]
    keep_deletion: Option<bool>,
}

fn choice_invalid(detail: &str) -> Response {
    problem(StatusCode::BAD_REQUEST, "sync.choice_invalid", detail)
}

fn side(value: &str) -> Option<Side> {
    match value {
        "mine" => Some(Side::Local),
        "office" => Some(Side::Server),
        _ => None,
    }
}

impl SettleBody {
    /// The member's choice, or `None` when the body names none that holds.
    fn choice(&self) -> Option<ConflictChoice> {
        match (self.choice.as_str(), self.fields.is_empty()) {
            ("mine", true) => Some(ConflictChoice::Mine),
            ("office", true) => Some(ConflictChoice::Office),
            ("fields", _) => self
                .fields
                .iter()
                .map(|(field, chosen)| side(chosen).map(|side| (field.clone(), side)))
                .collect::<Option<BTreeMap<_, _>>>()
                .map(ConflictChoice::Fields),
            _ => None,
        }
    }
}

fn engine_error(error: ObjectError) -> Response {
    match error {
        ObjectError::Conflict(CONFLICT_NOT_HELD) => problem(
            StatusCode::NOT_FOUND,
            CONFLICT_NOT_HELD,
            "no conflict is waiting for that record",
        ),
        ObjectError::Conflict(code @ "sync.lease_expired") => problem(
            StatusCode::CONFLICT,
            code,
            "the device must reach the server before this workspace opens again",
        ),
        ObjectError::Validation(issues)
            if issues.iter().any(|issue| issue.code == CHOICE_INVALID) =>
        {
            choice_invalid("choose a side for every conflicting field, and only those")
        }
        ObjectError::Database(_) => offline(),
        other => platform_objects_http::error_response(other),
    }
}

fn deletion(deletion: Option<DeleteConflict>) -> Value {
    match deletion {
        None => Value::Null,
        Some(DeleteConflict::DeletedHere) => json!("deleted_here"),
        Some(DeleteConflict::DeletedOnServer) => json!("deleted_on_server"),
    }
}

/// The ids a value may hold: a string, or strings in a list.
fn ids_in(value: &Value) -> Vec<String> {
    match value {
        Value::String(id) => vec![id.clone()],
        Value::Array(items) => items
            .iter()
            .filter_map(|item| item.as_str().map(str::to_owned))
            .collect(),
        _ => Vec::new(),
    }
}

/// `GET .../sync/conflicts`.
pub(crate) async fn list(State(host): State<DeviceHost>) -> Response {
    if let Err(response) = host.unlocked().await {
        return response;
    }
    let held = match host.engine().held_conflicts().await {
        Ok(held) => held,
        Err(error) => return engine_error(error),
    };
    // Names for the members and records the values point at, as the record
    // page shows them: members from the offline directory, records only
    // where the member can read them on the device.
    let mut members = BTreeSet::new();
    let mut names = Map::new();
    for conflict in &held {
        let Some(review) = &conflict.review else {
            continue;
        };
        members.extend(review.office_updated_by);
        for field in &review.fields {
            let values = [
                &field.conflict.base,
                &field.conflict.server,
                &field.conflict.local,
            ];
            if field.conflict.field == "owner" {
                members.extend(
                    values
                        .iter()
                        .flat_map(|value| ids_in(value))
                        .filter_map(|id| Uuid::parse_str(&id).ok()),
                );
            } else if let Some(target) = &field.reference_object {
                for id in values.iter().flat_map(|value| ids_in(value)) {
                    if names.contains_key(&id) {
                        continue;
                    }
                    if let Ok(record) = host.engine().get_record(target, &id, true).await {
                        names.insert(id, Value::String(record.name));
                    }
                }
            }
        }
    }
    let members: Vec<Uuid> = members.into_iter().collect();
    for (id, name) in host.member_names(host.caller().tenant_id, &members).await {
        names.insert(id.to_string(), Value::String(name));
    }
    // The member's kept drafts, for records no longer available: the list
    // says their changes were kept only when a draft holds them.
    let mut kept = BTreeMap::new();
    if held.iter().any(|conflict| conflict.review.is_none()) {
        if let Ok(drafts) = host.engine().local_drafts().await {
            for draft in drafts {
                if draft.kind == KEPT_DRAFT_KIND {
                    kept.insert(draft.key, draft.id);
                }
            }
        }
    }
    let data: Vec<Value> = held.iter().map(|conflict| entry(conflict, &kept)).collect();
    let mut response = Json(json!({"data": data, "names": names})).into_response();
    response.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    response
}

fn entry(conflict: &HeldConflict, kept: &BTreeMap<String, Uuid>) -> Value {
    let Some(review) = &conflict.review else {
        // Nothing of a record the member may no longer read, only whether
        // their changes to it were kept, and where.
        let mut entry = json!({
            "object": conflict.object,
            "record_id": conflict.public_id,
            "held_at": conflict.held_at,
            "available": false,
        });
        if let Some(id) = kept.get(&kept_draft_key(&conflict.object, &conflict.public_id)) {
            entry["kept_draft"] = Value::String(id.to_string());
        }
        return entry;
    };
    json!({
        "object": conflict.object,
        "record_id": conflict.public_id,
        "held_at": conflict.held_at,
        "available": true,
        "object_label": review.object_label,
        "name_label": review.name_label,
        "name": review.name,
        "office": {
            "updated_at": review.office_updated_at,
            "updated_by": review.office_updated_by,
        },
        "deletion": deletion(review.deletion),
        "hidden": review.hidden,
        "fields": review.fields.iter().map(|field| json!({
            "field": field.conflict.field,
            "label": field.label,
            "type": field.field_type,
            "reference_object": field.reference_object,
            "editable": field.editable,
            "start": field.conflict.base,
            "office": field.conflict.server,
            "mine": field.conflict.local,
        })).collect::<Vec<_>>(),
    })
}

/// `POST .../sync/conflicts/{object}/{record}/settle`.
pub(crate) async fn settle(
    State(host): State<DeviceHost>,
    Path((_workspace, object, record)): Path<(String, String, String)>,
    Extension(request_id): Extension<RequestId>,
    body: Result<Json<SettleBody>, axum::extract::rejection::JsonRejection>,
) -> Response {
    if let Err(response) = host.unlocked().await {
        return response;
    }
    let Ok(Json(body)) = body else {
        return choice_invalid("a JSON body with a choice");
    };
    let Some(choice) = body.choice() else {
        return choice_invalid(
            "choose \"mine\", \"office\", or \"fields\" with \"mine\" or \"office\" per field",
        );
    };
    let context = MutationContext::new(platform_objects_http::correlation_id(&request_id));
    match host
        .engine()
        .settle_held(&object, &record, &choice, body.keep_deletion, context)
        .await
    {
        Ok(settled) => Json(json!({
            "object": object,
            "record_id": settled.record.public_id,
            "version": settled.record.version,
            "deleted": settled.record.deleted_at.is_some(),
            "dropped": settled.dropped.iter().map(|change| json!({
                "field": change.field,
                "label": change.label,
            })).collect::<Vec<_>>(),
            "hidden": settled.hidden,
        }))
        .into_response(),
        Err(error) => engine_error(error),
    }
}

/// `DELETE .../sync/conflicts/{object}/{record}`.
pub(crate) async fn dismiss(
    State(host): State<DeviceHost>,
    Path((_workspace, object, record)): Path<(String, String, String)>,
) -> Response {
    if let Err(response) = host.unlocked().await {
        return response;
    }
    match host.engine().dismiss_held(&object, &record).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => engine_error(error),
    }
}
