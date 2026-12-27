//! The handlers for metadata-driven objects (ADR 0015): object and field
//! definitions, object permissions, and records of every object.
//!
//! The host verifies the caller and supplies the engine; the engine decides
//! everything else. Responses keep stable problem codes.

use crate::{Caller, ObjectsHost};
use axum::{
    extract::{rejection::QueryRejection, Path, Query, RawQuery, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    Extension, Json,
};
use platform_objects::composite::{CompositeOperation, CompositeOutcome, CompositeRequest};
use platform_objects::query::bin::BinSort;
use platform_objects::service::ListRecords;
use platform_objects::{
    AccessFlags, AssistantPolicy, AssistantSettings, Automation, BelongsTo, BinRequest, BinRow,
    CreateAutomation, CreateField, CreateObject, CreateQuickAction, CreateValidationRule,
    FieldDefinition, FieldType, GranteeKind, Kept, MutationContext, ObjectDefinition, ObjectError,
    ObjectService, QuickAction, Record, RecordSort, RecordStatus, RunQuickAction, ShareAccess,
    SortDirection, UpdateAssistantPolicy, UpdateAssistantSettings, UpdateAutomation, UpdateField,
    UpdateObject, UpdateQuickAction, UpdateValidationRule, ValidationIssue, ValidationRule,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use tower_http::request_id::RequestId;
use uuid::Uuid;

#[derive(Serialize)]
struct Problem {
    #[serde(rename = "type")]
    kind: &'static str,
    title: &'static str,
    status: u16,
    code: &'static str,
    detail: &'static str,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    errors: Vec<ValidationIssue>,
}

pub(crate) fn problem(
    status: StatusCode,
    code: &'static str,
    detail: &'static str,
    errors: Vec<ValidationIssue>,
) -> Response {
    (
        status,
        Json(Problem {
            kind: "about:blank",
            title: status.canonical_reason().unwrap_or("error"),
            status: status.as_u16(),
            code,
            detail,
            errors,
        }),
    )
        .into_response()
}

/// The status and problem an engine error maps to.
fn error_problem(
    error: ObjectError,
) -> (StatusCode, &'static str, &'static str, Vec<ValidationIssue>) {
    match error {
        ObjectError::NotFound => (
            StatusCode::NOT_FOUND,
            "resource.unavailable",
            "the requested resource is unavailable",
            Vec::new(),
        ),
        ObjectError::PermissionDenied => (
            StatusCode::FORBIDDEN,
            "auth.permission_denied",
            "permission denied",
            Vec::new(),
        ),
        ObjectError::Validation(errors) => (
            StatusCode::BAD_REQUEST,
            "validation.failed",
            "one or more values are invalid",
            errors,
        ),
        ObjectError::VersionConflict => (
            StatusCode::CONFLICT,
            "records.version_conflict",
            "the item changed since it was read",
            Vec::new(),
        ),
        ObjectError::Conflict("changes.position_expired") => (
            StatusCode::GONE,
            "changes.position_expired",
            "the change log no longer holds that position; resynchronise with touched_after",
            Vec::new(),
        ),
        ObjectError::Conflict(code @ platform_objects::device_exports::EXPORTS_OFF) => (
            StatusCode::FORBIDDEN,
            code,
            "this workspace does not allow Add to Contacts",
            Vec::new(),
        ),
        ObjectError::Conflict(code @ platform_objects::device_exports::EXPORTS_RATE_LIMITED) => (
            StatusCode::TOO_MANY_REQUESTS,
            code,
            "too many saves to Contacts at once; the rest are sent later",
            Vec::new(),
        ),
        ObjectError::Conflict("query.timeout") => (
            StatusCode::SERVICE_UNAVAILABLE,
            "query.timeout",
            "the query took too long; filter on more selective indexed fields",
            Vec::new(),
        ),
        ObjectError::Conflict(code @ platform_objects::assistant_policy::ASSISTANT_NOT_ALLOWED) => {
            (
                StatusCode::FORBIDDEN,
                code,
                "the workspace's assistant policy does not allow this change",
                Vec::new(),
            )
        }
        ObjectError::Conflict(code @ platform_objects::bin_removal::BIN_IN_PERSON_ONLY) => (
            StatusCode::FORBIDDEN,
            code,
            "deleting for good is only for a member who is signed in themselves",
            Vec::new(),
        ),
        ObjectError::Conflict(code @ "sync.server_only") => (
            StatusCode::FORBIDDEN,
            code,
            "this change is made on the server; it is not available on a synced device",
            Vec::new(),
        ),
        ObjectError::Conflict(code) => (
            StatusCode::CONFLICT,
            code,
            "the change conflicts with the current state",
            Vec::new(),
        ),
        ObjectError::Refused(code, errors) => (
            StatusCode::FORBIDDEN,
            code,
            "you may not change one or more of these fields",
            errors,
        ),
        ObjectError::Database(error) => {
            tracing::error!(
                error_type = %std::any::type_name_of_val(&error),
                "object engine storage failed"
            );
            (
                StatusCode::SERVICE_UNAVAILABLE,
                "platform.unavailable",
                "the service is temporarily unavailable",
                Vec::new(),
            )
        }
        ObjectError::Invariant => {
            tracing::error!("object engine invariant violated");
            (
                StatusCode::SERVICE_UNAVAILABLE,
                "platform.unavailable",
                "the service is temporarily unavailable",
                Vec::new(),
            )
        }
    }
}

pub fn error_response(error: ObjectError) -> Response {
    let (status, code, detail, errors) = error_problem(error);
    problem(status, code, detail, errors)
}

/// A problem body without the response around it, for multi-part results.
fn problem_value(error: ObjectError) -> (StatusCode, Value) {
    let (status, code, detail, errors) = error_problem(error);
    let body = serde_json::to_value(Problem {
        kind: "about:blank",
        title: status.canonical_reason().unwrap_or("error"),
        status: status.as_u16(),
        code,
        detail,
        errors,
    })
    .unwrap_or(Value::Null);
    (status, body)
}

pub(crate) fn invalid_query() -> Response {
    problem(
        StatusCode::BAD_REQUEST,
        "validation.failed",
        "one or more values are invalid",
        vec![ValidationIssue::new(
            "query",
            "query.invalid",
            "one or more query parameters are invalid",
        )],
    )
}

/// The request's context, with the source its host verified (#233).
pub(crate) fn context(request_id: &RequestId, caller: &Caller) -> MutationContext {
    MutationContext::new(crate::correlation_id(request_id)).with_source(caller.source)
}

/// The engine service for this request's verified member.
pub(crate) async fn service<H: ObjectsHost>(
    state: &H,
    caller: &Caller,
) -> Result<ObjectService, Response> {
    Ok(state.engine(caller).await?.speaking(caller.language))
}

/// Navigation contributions for engine objects the caller can read and an
/// administrator placed in navigation, plus the engine's system permissions
/// the caller holds. The shell discovers both from the UI contribution
/// endpoint like any feature's (ADR 0015). When the engine cannot be read
/// this and the other contributions below are its refusal, as on every
/// other route: an empty list would read as access taken away.
pub async fn ui_contributions<H: ObjectsHost>(
    state: &H,
    caller: &Caller,
) -> Result<(Vec<Value>, Vec<String>), Response> {
    let permissions = [
        platform_objects::OBJECTS_MANAGE_PERMISSION,
        platform_objects::RECORDS_VIEW_ALL_PERMISSION,
        platform_objects::RECORDS_MODIFY_ALL_PERMISSION,
        platform_objects::RECORDS_TRANSFER_PERMISSION,
        platform_objects::REPORTS_MANAGE_PERMISSION,
        platform_objects::WORKSPACE_SETTINGS_MANAGE_PERMISSION,
        platform_objects::MAPS_SETTINGS_MANAGE_PERMISSION,
        platform_objects::CONTACTS_EXPORT_MANAGE_PERMISSION,
    ]
    .into_iter()
    .filter(|permission| caller.permissions.contains(*permission))
    .map(str::to_owned)
    .collect();
    let service = service(state, caller).await?;
    let objects = service.list_objects().await.map_err(|error| {
        tracing::warn!("object navigation unavailable");
        error_response(error)
    })?;
    // Reports run over the objects the caller can read (ADR 0027).
    let reports = json!({
        "id": "reports",
        "label": "Reports",
        "route": "/reports",
        "icon": "reports",
        "order": REPORTS_NAVIGATION_ORDER,
    });
    let navigation = objects
        .iter()
        .filter(|(object, access)| object.in_navigation && access.read)
        .enumerate()
        .map(|(position, (object, _))| {
            json!({
                "id": format!("objects.{}", object.api_name),
                "label": object.plural_label,
                "route": format!("/o/{}", object.api_name),
                "icon": "cube",
                "order": OBJECT_NAVIGATION_ORDER + i32::try_from(position).unwrap_or(0),
            })
        })
        .chain(std::iter::once(reports))
        .collect();
    Ok((navigation, permissions))
}

/// The apps the workspace's plugins declare (ADR 0041 §6), resolved for
/// the caller by the engine: only items they can read, and no app without
/// one. `plugins` are the manifests of the plugins the workspace has;
/// `reports` says whether the host serves reports.
pub async fn app_contributions<H: ObjectsHost>(
    state: &H,
    caller: &Caller,
    plugins: &[&plugin_contract::Manifest],
    reports: bool,
) -> Result<Vec<Value>, Response> {
    if plugins.iter().all(|manifest| manifest.apps.is_empty()) {
        return Ok(Vec::new());
    }
    let service = service(state, caller).await?;
    match service.resolve_apps(plugins, reports).await {
        Ok(apps) => Ok(apps
            .iter()
            .filter_map(|app| serde_json::to_value(app).ok())
            .collect()),
        Err(error) => {
            tracing::warn!("apps unavailable");
            Err(error_response(error))
        }
    }
}

/// The guided creates the workspace's plugins declare (ADR 0046 §8),
/// resolved for the caller by the engine: only for objects they may
/// create, with only the steps they may use.
pub async fn guided_create_contributions<H: ObjectsHost>(
    state: &H,
    caller: &Caller,
    plugins: &[&plugin_contract::Manifest],
) -> Result<Vec<Value>, Response> {
    if plugins
        .iter()
        .all(|manifest| manifest.guided_creates.is_empty())
    {
        return Ok(Vec::new());
    }
    let service = service(state, caller).await?;
    match service.resolve_guided_creates(plugins).await {
        Ok(guided) => Ok(guided
            .iter()
            .filter_map(|guided| serde_json::to_value(guided).ok())
            .collect()),
        Err(error) => {
            tracing::warn!("guided creates unavailable");
            Err(error_response(error))
        }
    }
}

/// `GET .../dashboard-cards/{card_id}`: one dashboard card the
/// workspace's plugins declare (ADR 0041 §5), answered by the engine as
/// the caller. `plugins` are the manifests of the plugins the workspace
/// has; `reports` says whether the host serves reports, and `on_map`
/// whether a page of its may show a card's records on a map. A card that does
/// not exist and one the caller may not use are both `404
/// resource.unavailable`, so the answer never says which.
pub async fn dashboard_card<H: ObjectsHost>(
    state: &H,
    caller: &Caller,
    plugins: &[&plugin_contract::Manifest],
    card_id: &str,
    reports: bool,
    on_map: bool,
) -> Response {
    let service = match service(state, caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    let answer = if on_map {
        service
            .answer_dashboard_card_with_map(plugins, card_id, reports)
            .await
    } else {
        service
            .answer_dashboard_card(plugins, card_id, reports)
            .await
    };
    match answer {
        Ok(answer) => (
            [(axum::http::header::CACHE_CONTROL, "private, no-store")],
            Json(answer),
        )
            .into_response(),
        Err(error) => error_response(error),
    }
}

/// `GET .../records/{id}/call`: who the record's Call button dials (ADR
/// 0041 §8), by what one of `plugins`, those the workspace has, declares
/// for its object. `declared` says whether one does; `call` is `null` when
/// the caller can read none of the numbers, without saying why. A record
/// they cannot read is `404 resource.unavailable`.
pub async fn record_call<H: ObjectsHost>(
    state: &H,
    caller: &Caller,
    plugins: &[&plugin_contract::Manifest],
    object: &str,
    record: &str,
) -> Response {
    let numbers = platform_objects::record_calls::declared_numbers(plugins, object);
    let call = match numbers {
        Some(numbers) => {
            let service = match service(state, caller).await {
                Ok(service) => service,
                Err(response) => return response,
            };
            match service.record_call(numbers, object, record).await {
                Ok(call) => call,
                Err(error) => return error_response(error),
            }
        }
        None => None,
    };
    (
        [(axum::http::header::CACHE_CONTROL, "private, no-store")],
        Json(json!({ "declared": numbers.is_some(), "call": call })),
    )
        .into_response()
}

/// The body of `POST .../apps/{app_id}/cards`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AddAppCard {
    pub report_id: Uuid,
}

fn app_card_json(card: &platform_objects::AppReportCard) -> Value {
    json!({
        "id": card.card_id(),
        "app": card.app_id,
        "report_id": card.report_id,
        "position": card.position,
        "added_at": card.added_at,
        "added_by": crate::user_reference(card.added_by),
    })
}

/// `POST .../apps/{app_id}/cards`: adds a saved report shared with the
/// workspace to the end of an app's Today (ADR 0041 §5). Needs
/// `reports.manage`. `plugins` are the manifests of the plugins the
/// workspace has; an app none of them declares is `404`.
pub async fn add_app_card<H: ObjectsHost>(
    state: &H,
    caller: &Caller,
    request_id: &RequestId,
    plugins: &[&plugin_contract::Manifest],
    app_id: &str,
    body: Result<Json<AddAppCard>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Ok(Json(input)) = body else {
        return invalid_body();
    };
    let service = match service(state, caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service
        .add_app_card(
            plugins,
            app_id,
            input.report_id,
            context(request_id, caller),
        )
        .await
    {
        Ok(card) => {
            let mut value = app_card_json(&card);
            state.name_users(caller.tenant_id, &mut value).await;
            (StatusCode::CREATED, Json(value)).into_response()
        }
        Err(error) => error_response(error),
    }
}

/// `DELETE .../apps/{app_id}/cards/{report_id}`: takes a report off an
/// app's Today; the report is kept. Needs `reports.manage`.
pub async fn remove_app_card<H: ObjectsHost>(
    state: &H,
    caller: &Caller,
    request_id: &RequestId,
    app_id: &str,
    report_id: Uuid,
) -> Response {
    let service = match service(state, caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service
        .remove_app_card(app_id, report_id, context(request_id, caller))
        .await
    {
        Ok(_) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => error_response(error),
    }
}

fn dashboard_layout_json(
    app_id: &str,
    layout: Option<&platform_objects::DashboardLayout>,
) -> Value {
    match layout {
        Some(layout) => json!({
            "app": layout.app_id,
            "arranged": true,
            "widgets": layout.widgets,
            "hidden": layout.hidden,
            "updated_at": layout.updated_at,
        }),
        None => json!({
            "app": app_id,
            "arranged": false,
            "widgets": [],
            "hidden": [],
            "updated_at": Value::Null,
        }),
    }
}

fn private_json(value: Value) -> Response {
    (
        [(axum::http::header::CACHE_CONTROL, "private, no-store")],
        Json(value),
    )
        .into_response()
}

/// `GET .../apps/{app_id}/layout`: the caller's own arrangement of an
/// app's Today (ADR 0048 §5), or `arranged: false` when they keep the
/// app's. `plugins` are the manifests of the plugins the workspace has;
/// an app none of them declares is `404`.
pub async fn dashboard_layout<H: ObjectsHost>(
    state: &H,
    caller: &Caller,
    plugins: &[&plugin_contract::Manifest],
    app_id: &str,
) -> Response {
    let service = match service(state, caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service.dashboard_layout(plugins, app_id).await {
        Ok(layout) => private_json(dashboard_layout_json(app_id, layout.as_ref())),
        Err(error) => error_response(error),
    }
}

/// `PUT .../apps/{app_id}/layout`: keeps the caller's arrangement of an
/// app's Today, replacing theirs. Any member may; it is always their own.
pub async fn put_dashboard_layout<H: ObjectsHost>(
    state: &H,
    caller: &Caller,
    request_id: &RequestId,
    plugins: &[&plugin_contract::Manifest],
    app_id: &str,
    body: Result<
        Json<platform_objects::PutDashboardLayout>,
        axum::extract::rejection::JsonRejection,
    >,
) -> Response {
    let Ok(Json(input)) = body else {
        return invalid_body();
    };
    let service = match service(state, caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service
        .put_dashboard_layout(plugins, app_id, input, context(request_id, caller))
        .await
    {
        Ok(layout) => private_json(dashboard_layout_json(app_id, Some(&layout))),
        Err(error) => error_response(error),
    }
}

/// `DELETE .../apps/{app_id}/layout`: back to the app's own arrangement
/// (**Reset**). Answers `204` whether or not the caller kept one.
pub async fn reset_dashboard_layout<H: ObjectsHost>(
    state: &H,
    caller: &Caller,
    request_id: &RequestId,
    plugins: &[&plugin_contract::Manifest],
    app_id: &str,
) -> Response {
    let service = match service(state, caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service
        .reset_dashboard_layout(plugins, app_id, context(request_id, caller))
        .await
    {
        Ok(_) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => error_response(error),
    }
}

/// `GET .../apps/{app_id}/widgets`: the caller's own widgets on an app's
/// Today (ADR 0048 §5), oldest first, with their queries, for the builder.
pub async fn personal_widgets<H: ObjectsHost>(
    state: &H,
    caller: &Caller,
    plugins: &[&plugin_contract::Manifest],
    app_id: &str,
) -> Response {
    let service = match service(state, caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service.personal_widgets(plugins, app_id).await {
        Ok(widgets) => private_json(json!({ "widgets": widgets })),
        Err(error) => error_response(error),
    }
}

/// `POST .../apps/{app_id}/widgets`: makes a widget of the caller's. Any
/// member may; it is always their own, and kept only when its query plans
/// for them.
pub async fn create_personal_widget<H: ObjectsHost>(
    state: &H,
    caller: &Caller,
    request_id: &RequestId,
    plugins: &[&plugin_contract::Manifest],
    app_id: &str,
    body: Result<
        Json<platform_objects::PutPersonalWidget>,
        axum::extract::rejection::JsonRejection,
    >,
) -> Response {
    let Ok(Json(input)) = body else {
        return invalid_body();
    };
    let service = match service(state, caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service
        .create_personal_widget(plugins, app_id, input, context(request_id, caller))
        .await
    {
        Ok(widget) => (
            StatusCode::CREATED,
            [(axum::http::header::CACHE_CONTROL, "private, no-store")],
            Json(json!(widget)),
        )
            .into_response(),
        Err(error) => error_response(error),
    }
}

/// `PUT .../apps/{app_id}/widgets/{widget_id}`: changes one of the
/// caller's widgets, whole.
pub async fn update_personal_widget<H: ObjectsHost>(
    state: &H,
    caller: &Caller,
    request_id: &RequestId,
    plugins: &[&plugin_contract::Manifest],
    app_id: &str,
    widget_id: Uuid,
    body: Result<
        Json<platform_objects::PutPersonalWidget>,
        axum::extract::rejection::JsonRejection,
    >,
) -> Response {
    let Ok(Json(input)) = body else {
        return invalid_body();
    };
    let service = match service(state, caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service
        .update_personal_widget(
            plugins,
            app_id,
            widget_id,
            input,
            context(request_id, caller),
        )
        .await
    {
        Ok(widget) => private_json(json!(widget)),
        Err(error) => error_response(error),
    }
}

/// `DELETE .../apps/{app_id}/widgets/{widget_id}`: deletes one of the
/// caller's widgets.
pub async fn delete_personal_widget<H: ObjectsHost>(
    state: &H,
    caller: &Caller,
    request_id: &RequestId,
    plugins: &[&plugin_contract::Manifest],
    app_id: &str,
    widget_id: Uuid,
) -> Response {
    let service = match service(state, caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service
        .delete_personal_widget(plugins, app_id, widget_id, context(request_id, caller))
        .await
    {
        Ok(_) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => error_response(error),
    }
}

/// Engine objects follow feature navigation.
const OBJECT_NAVIGATION_ORDER: i32 = 1000;
/// Reports follow the objects they report on.
const REPORTS_NAVIGATION_ORDER: i32 = 5000;

// --- Serialisation -------------------------------------------------------

fn field_json(field: &FieldDefinition) -> Value {
    json!({
        "api_name": field.api_name,
        "label": field.label,
        "description": field.description,
        "field_type": field.field_type,
        "origin": field.origin,
        "required": field.required,
        "unique": field.unique,
        "indexed": field.is_indexed(),
        "searchable": field.searchable,
        "track_history": field.track_history,
        "max_length": field.max_length,
        "scale": field.scale,
        "options": field.options,
        "default_value": field.default_value,
        "reference_object": field.reference_object,
        // A related-to field's allowlist (ADR 0033 §1); null otherwise.
        "reference_objects": (field.field_type == FieldType::RelatedTo)
            .then_some(&field.reference_objects),
        "delete_behaviour": field.delete_behaviour,
        // A lookup to its own object that forms a hierarchy (ADR 0045 E3).
        "hierarchy": field.hierarchy,
        // When forms show the field (ADR 0045 E5); presentation only.
        "shown_for": field.shown_for,
        "extensible": field.extensible,
        "lookup_filter": field.lookup_filter,
        "read_permission": field.read_permission,
        "write_permission": field.write_permission,
        // Shown but never changed (ADR 0035 slice 3).
        "read_only": field.read_only,
        // Governance declarations (ADR 0035 G9).
        "governance": field.governance,
        "formula": field.formula,
        "formula_type": field.formula_type,
        "rollup": field.rollup,
        "position": field.position,
        "version": field.version,
    })
}

fn object_json(object: &ObjectDefinition, access: Option<AccessFlags>, with_fields: bool) -> Value {
    let mut value = json!({
        "api_name": object.api_name,
        "label": object.label,
        "plural_label": object.plural_label,
        "description": object.description,
        "origin": object.origin,
        "owner_plugin": object.owner_plugin,
        "key_prefix": object.key_prefix,
        "name_label": object.name_label,
        "sharing_model": object.sharing_model,
        "grant_hierarchy": object.grant_hierarchy,
        "track_history": object.track_history,
        "searchable": object.searchable,
        "in_navigation": object.in_navigation,
        "notes_enabled": object.notes_enabled,
        "path_field": object.path_field,
        "calendar_start": object.calendar_start,
        "calendar_end": object.calendar_end,
        "name_from": object.name_from,
        "name_auto": object.name_auto,
        "device_pin": object.device_pin,
        "version": object.version,
        "created_at": object.created_at,
        "updated_at": object.updated_at,
    });
    if let (Some(access), Some(map)) = (access, value.as_object_mut()) {
        map.insert("access".into(), json!(access));
    }
    if let (true, Some(map)) = (with_fields, value.as_object_mut()) {
        map.insert(
            "fields".into(),
            Value::Array(object.fields.iter().map(field_json).collect()),
        );
    }
    value
}

/// Records as callers see them: the standard fields of ADR 0014 followed by
/// custom values keyed by field API name, with the reference targets the
/// caller can read named under `related` (target id to name) and their
/// objects under `related_objects` (target id to object API name).
async fn records_json(service: &ObjectService, object: &str, records: &[Record]) -> Vec<Value> {
    let names = match service.related_targets(object, records).await {
        Ok(names) => names,
        Err(_) => {
            tracing::warn!("lookup names unavailable");
            BTreeMap::new()
        }
    };
    records
        .iter()
        .map(|record| record_json(object, record, &names))
        .collect()
}

pub(crate) async fn one_record_json(
    service: &ObjectService,
    object: &str,
    record: &Record,
) -> Value {
    records_json(service, object, std::slice::from_ref(record))
        .await
        .pop()
        .unwrap_or(Value::Null)
}

fn record_json(
    object: &str,
    record: &Record,
    names: &BTreeMap<String, platform_objects::RelatedTarget>,
) -> Value {
    let mut value = json!({
        "id": record.public_id,
        "object": object,
        "name": record.name,
        "owner": crate::user_reference(record.owner_id),
        "created_at": record.created_at,
        "created_by": crate::user_reference(record.created_by),
        "updated_at": record.updated_at,
        "updated_by": crate::user_reference(record.updated_by),
        "touched_at": record.touched_at,
        "version": record.version,
        "archived_at": record.archived_at,
        "is_deleted": record.deleted_at.is_some(),
        "deleted_at": record.deleted_at,
        "deleted_by": crate::user_reference(record.deleted_by),
    });
    if let Some(map) = value.as_object_mut() {
        // Notes the record has, only while its object has them turned on:
        // the engine hides them otherwise (ADR 0051 §4).
        if let Some(notes) = &record.notes {
            map.insert("notes".into(), json!(notes));
        }
        let mut related = Map::new();
        let mut related_objects = Map::new();
        for (key, field_value) in &record.values {
            if let Some((id, target)) = field_value.as_str().and_then(|id| names.get_key_value(id))
            {
                related.insert(id.clone(), json!(target.name));
                related_objects.insert(id.clone(), json!(target.object));
            }
            map.insert(key.clone(), field_value.clone());
        }
        map.insert("related".into(), Value::Object(related));
        map.insert("related_objects".into(), Value::Object(related_objects));
    }
    value
}

pub(crate) async fn respond_records<H: ObjectsHost>(
    state: &H,
    caller: &Caller,
    status: StatusCode,
    mut value: Value,
) -> Response {
    state.name_users(caller.tenant_id, &mut value).await;
    (status, Json(value)).into_response()
}

// --- Metadata routes -------------------------------------------------------

pub async fn list_objects<H: ObjectsHost>(
    State(state): State<H>,
    Path(_workspace): Path<Uuid>,
    Extension(caller): Extension<Caller>,
) -> Response {
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service.list_objects().await {
        Ok(objects) => Json(json!({
            "data": objects
                .iter()
                .map(|(object, access)| object_json(object, Some(*access), false))
                .collect::<Vec<_>>(),
            "can_manage": service.caller().can_manage(),
        }))
        .into_response(),
        Err(error) => error_response(error),
    }
}

pub async fn create_object<H: ObjectsHost>(
    State(state): State<H>,
    Path(_workspace): Path<Uuid>,
    Extension(caller): Extension<Caller>,
    Extension(request_id): Extension<RequestId>,
    body: Result<Json<CreateObject>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Ok(Json(input)) = body else {
        return invalid_body();
    };
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service
        .create_object(input, context(&request_id, &caller))
        .await
    {
        Ok(object) => (StatusCode::CREATED, Json(object_json(&object, None, true))).into_response(),
        Err(error) => error_response(error),
    }
}

/// A changed definition, given back in the language its request asks.
fn answer<T>(changed: Result<T, ObjectError>, json: impl FnOnce(&T) -> Value) -> Response {
    match changed {
        Ok(definition) => Json(json(&definition)).into_response(),
        Err(error) => error_response(error),
    }
}

pub(crate) fn invalid_body() -> Response {
    problem(
        StatusCode::BAD_REQUEST,
        "validation.failed",
        "one or more values are invalid",
        vec![ValidationIssue::new(
            "body",
            "request.invalid",
            "the request body is invalid",
        )],
    )
}

pub async fn describe_object<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object)): Path<(Uuid, String)>,
    Extension(caller): Extension<Caller>,
) -> Response {
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service.describe_with_field_access(&object).await {
        Ok((object, access, fields)) => {
            let mut value = object_json(&object, Some(access), true);
            // What the caller may do with each field (G5).
            if let Some(listed) = value.get_mut("fields").and_then(Value::as_array_mut) {
                for field in listed {
                    let found = field
                        .get("api_name")
                        .and_then(Value::as_str)
                        .and_then(|name| fields.get(name))
                        .copied();
                    if let (Some(found), Some(map)) = (found, field.as_object_mut()) {
                        map.insert("access".into(), json!(found));
                    }
                }
            }
            Json(value).into_response()
        }
        Err(error) => error_response(error),
    }
}

pub async fn update_object<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object)): Path<(Uuid, String)>,
    Extension(caller): Extension<Caller>,
    Extension(request_id): Extension<RequestId>,
    body: Result<Json<UpdateObject>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Ok(Json(input)) = body else {
        return invalid_body();
    };
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service
        .update_object(&object, input, context(&request_id, &caller))
        .await
    {
        Ok(object) => answer(service.spoken_object(object).await, |object| {
            object_json(object, None, true)
        }),
        Err(error) => error_response(error),
    }
}

#[derive(Deserialize)]
pub(crate) struct ExpectedVersion {
    expected_version: i64,
}

pub async fn delete_object<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object)): Path<(Uuid, String)>,
    Extension(caller): Extension<Caller>,
    Extension(request_id): Extension<RequestId>,
    version: Result<Query<ExpectedVersion>, QueryRejection>,
) -> Response {
    let Ok(Query(version)) = version else {
        return invalid_query();
    };
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service
        .delete_object(
            &object,
            version.expected_version,
            context(&request_id, &caller),
        )
        .await
    {
        Ok(object) => answer(service.spoken_object(object).await, |object| {
            object_json(object, None, false)
        }),
        Err(error) => error_response(error),
    }
}

/// Refuses field permissions the host's permission catalog does not hold
/// (G5), so an administrator cannot hide a field behind a permission no
/// role could ever be given. Malformed ids are left to the engine, and a
/// host without a catalog checks nothing. Only administrators who manage
/// objects reach the catalog: anyone else is refused by the engine.
async fn known_permissions<H: ObjectsHost>(
    state: &H,
    caller: &Caller,
    named: [(&'static str, Option<&str>); 2],
) -> Result<(), Response> {
    let named: Vec<(&'static str, &str)> = named
        .into_iter()
        .filter_map(|(key, value)| Some((key, value.map(str::trim).filter(|v| !v.is_empty())?)))
        .collect();
    if named.is_empty()
        || !caller
            .permissions
            .contains(platform_objects::OBJECTS_MANAGE_PERMISSION)
    {
        return Ok(());
    }
    let Some(catalog) = state.permission_catalog(caller.tenant_id).await? else {
        return Ok(());
    };
    let unknown: Vec<ValidationIssue> = named
        .into_iter()
        .filter(|(_, value)| {
            platform_objects::field_security::permission_id("permission", Some(value)).is_ok()
                && !catalog.contains_key(*value)
        })
        .map(|(key, _)| {
            ValidationIssue::new(
                key,
                platform_objects::field_security::FIELD_PERMISSION_UNKNOWN,
                "choose a permission the workspace's roles can be given",
            )
        })
        .collect();
    if unknown.is_empty() {
        Ok(())
    } else {
        Err(error_response(ObjectError::Validation(unknown)))
    }
}

/// `GET /field-permissions`: the permissions a field may name, for the
/// Object Manager's pickers (G5). Needs `objects.manage`.
pub async fn field_permissions<H: ObjectsHost>(
    State(state): State<H>,
    Path(_workspace): Path<Uuid>,
    Extension(caller): Extension<Caller>,
) -> Response {
    if !caller
        .permissions
        .contains(platform_objects::OBJECTS_MANAGE_PERMISSION)
    {
        return error_response(ObjectError::PermissionDenied);
    }
    match state.permission_catalog(caller.tenant_id).await {
        Ok(catalog) => Json(json!({
            "data": catalog
                .unwrap_or_default()
                .into_iter()
                .map(|(id, description)| json!({"id": id, "description": description}))
                .collect::<Vec<_>>(),
        }))
        .into_response(),
        Err(response) => response,
    }
}

pub async fn create_field<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object)): Path<(Uuid, String)>,
    Extension(caller): Extension<Caller>,
    Extension(request_id): Extension<RequestId>,
    body: Result<Json<CreateField>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Ok(Json(input)) = body else {
        return invalid_body();
    };
    if let Err(response) = known_permissions(
        &state,
        &caller,
        [
            ("read_permission", input.read_permission.as_deref()),
            ("write_permission", input.write_permission.as_deref()),
        ],
    )
    .await
    {
        return response;
    }
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service
        .create_field(&object, input, context(&request_id, &caller))
        .await
    {
        Ok(field) => (StatusCode::CREATED, Json(field_json(&field))).into_response(),
        Err(error) => error_response(error),
    }
}

pub async fn update_field<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object, field)): Path<(Uuid, String, String)>,
    Extension(caller): Extension<Caller>,
    Extension(request_id): Extension<RequestId>,
    body: Result<Json<UpdateField>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Ok(Json(input)) = body else {
        return invalid_body();
    };
    if let Err(response) = known_permissions(
        &state,
        &caller,
        [
            (
                "read_permission",
                input.read_permission.as_ref().and_then(Option::as_deref),
            ),
            (
                "write_permission",
                input.write_permission.as_ref().and_then(Option::as_deref),
            ),
        ],
    )
    .await
    {
        return response;
    }
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service
        .update_field(&object, &field, input, context(&request_id, &caller))
        .await
    {
        Ok(field) => answer(service.spoken_field(field).await, field_json),
        Err(error) => error_response(error),
    }
}

pub async fn delete_field<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object, field)): Path<(Uuid, String, String)>,
    Extension(caller): Extension<Caller>,
    Extension(request_id): Extension<RequestId>,
    version: Result<Query<ExpectedVersion>, QueryRejection>,
) -> Response {
    let Ok(Query(version)) = version else {
        return invalid_query();
    };
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service
        .delete_field(
            &object,
            &field,
            version.expected_version,
            context(&request_id, &caller),
        )
        .await
    {
        Ok(field) => answer(service.spoken_field(field).await, field_json),
        Err(error) => error_response(error),
    }
}

/// What the member is told before a field is deleted: how many files that
/// would newly leave to be erased (ADR 0055 §5), and how many quick actions
/// it would delete (ADR 0032 §4). It decides nothing, and the deletion makes
/// its own checks.
pub async fn preview_field_deletion<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object, field)): Path<(Uuid, String, String)>,
    Extension(caller): Extension<Caller>,
) -> Response {
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service.field_deletion_preview(&object, &field).await {
        Ok(told) => Json(json!({
            "files": told.files,
            "quick_actions": told.quick_actions,
        }))
        .into_response(),
        Err(error) => error_response(error),
    }
}

// --- Validation rules (ADR 0021) --------------------------------------------

fn rule_json(rule: &ValidationRule) -> Value {
    json!({
        "name": rule.name,
        "description": rule.description,
        "condition": rule.condition,
        "message": rule.message,
        "error_field": rule.error_field,
        "active": rule.active,
        "plugin": rule.owner_plugin,
        "version": rule.version,
        "created_at": rule.created_at,
        "created_by": crate::user_reference(rule.created_by),
        "updated_at": rule.updated_at,
        "updated_by": crate::user_reference(rule.updated_by),
    })
}

pub async fn list_validation_rules<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object)): Path<(Uuid, String)>,
    Extension(caller): Extension<Caller>,
) -> Response {
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service.validation_rules(&object).await {
        Ok(rules) => {
            Json(json!({"data": rules.iter().map(rule_json).collect::<Vec<_>>()})).into_response()
        }
        Err(error) => error_response(error),
    }
}

/// `GET /objects/{object}/before-save-automations`: the object's active
/// before-save automations that set only its own fields, which a synced
/// device runs too (ADR 0024 §3). Every member who can read the object may
/// read them, as they may its validation rules.
pub async fn list_replica_automations<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object)): Path<(Uuid, String)>,
    Extension(caller): Extension<Caller>,
) -> Response {
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service.replica_automations(&object).await {
        Ok(automations) => Json(json!({
            "data": automations
                .iter()
                .map(|automation| json!({
                    "name": automation.name,
                    "description": automation.description,
                    "trigger": automation.trigger,
                    "condition": automation.condition,
                    "actions": automation.actions,
                    "version": automation.version,
                }))
                .collect::<Vec<_>>()
        }))
        .into_response(),
        Err(error) => error_response(error),
    }
}

pub async fn create_validation_rule<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object)): Path<(Uuid, String)>,
    Extension(caller): Extension<Caller>,
    Extension(request_id): Extension<RequestId>,
    body: Result<Json<CreateValidationRule>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Ok(Json(input)) = body else {
        return invalid_body();
    };
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service
        .create_validation_rule(&object, input, context(&request_id, &caller))
        .await
    {
        Ok(rule) => (StatusCode::CREATED, Json(rule_json(&rule))).into_response(),
        Err(error) => error_response(error),
    }
}

pub async fn update_validation_rule<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object, rule)): Path<(Uuid, String, String)>,
    Extension(caller): Extension<Caller>,
    Extension(request_id): Extension<RequestId>,
    body: Result<Json<UpdateValidationRule>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Ok(Json(input)) = body else {
        return invalid_body();
    };
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service
        .update_validation_rule(&object, &rule, input, context(&request_id, &caller))
        .await
    {
        Ok(rule) => answer(service.spoken_rule(rule).await, rule_json),
        Err(error) => error_response(error),
    }
}

pub async fn delete_validation_rule<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object, rule)): Path<(Uuid, String, String)>,
    Extension(caller): Extension<Caller>,
    Extension(request_id): Extension<RequestId>,
    version: Result<Query<ExpectedVersion>, QueryRejection>,
) -> Response {
    let Ok(Query(version)) = version else {
        return invalid_query();
    };
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service
        .delete_validation_rule(
            &object,
            &rule,
            version.expected_version,
            context(&request_id, &caller),
        )
        .await
    {
        Ok(rule) => answer(service.spoken_rule(rule).await, rule_json),
        Err(error) => error_response(error),
    }
}

// --- Assistant policy (ADR 0034 §4) ------------------------------------------

fn assistant_settings_json(settings: &AssistantSettings) -> Value {
    json!({
        "enabled": settings.enabled,
        "version": settings.version,
        "updated_at": settings.updated_at,
        "updated_by": crate::user_reference(settings.updated_by),
    })
}

fn assistant_policy_json(policy: &AssistantPolicy) -> Value {
    json!({
        "object": policy.object,
        "exposed": policy.exposed,
        "writable": policy.writable,
        "indexable": policy.indexable,
        "excluded_fields": policy.excluded_fields,
        "offered_actions": policy.offered_actions,
        "version": policy.version,
        "updated_at": policy.updated_at,
        "updated_by": crate::user_reference(policy.updated_by),
    })
}

/// The workspace switch with every readable object's policy.
pub async fn workspace_assistant_policy<H: ObjectsHost>(
    State(state): State<H>,
    Extension(caller): Extension<Caller>,
) -> Response {
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service.assistant_policy().await {
        Ok(policy) => {
            let mut body = assistant_settings_json(&policy.settings);
            if let Some(map) = body.as_object_mut() {
                map.insert(
                    "objects".into(),
                    Value::Array(policy.objects.iter().map(assistant_policy_json).collect()),
                );
            }
            Json(body).into_response()
        }
        Err(error) => error_response(error),
    }
}

pub async fn update_assistant_settings<H: ObjectsHost>(
    State(state): State<H>,
    Extension(caller): Extension<Caller>,
    Extension(request_id): Extension<RequestId>,
    body: Result<Json<UpdateAssistantSettings>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Ok(Json(input)) = body else {
        return invalid_body();
    };
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service
        .update_assistant_settings(input, context(&request_id, &caller))
        .await
    {
        Ok(settings) => Json(assistant_settings_json(&settings)).into_response(),
        Err(error) => error_response(error),
    }
}

pub async fn object_assistant_policy<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object)): Path<(Uuid, String)>,
    Extension(caller): Extension<Caller>,
) -> Response {
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service.object_assistant_policy(&object).await {
        Ok(policy) => Json(assistant_policy_json(&policy)).into_response(),
        Err(error) => error_response(error),
    }
}

pub async fn update_object_assistant_policy<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object)): Path<(Uuid, String)>,
    Extension(caller): Extension<Caller>,
    Extension(request_id): Extension<RequestId>,
    body: Result<Json<UpdateAssistantPolicy>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Ok(Json(input)) = body else {
        return invalid_body();
    };
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service
        .update_object_assistant_policy(&object, input, context(&request_id, &caller))
        .await
    {
        Ok(policy) => Json(assistant_policy_json(&policy)).into_response(),
        Err(error) => error_response(error),
    }
}

// --- Quick actions (ADR 0032) -------------------------------------------------

fn quick_action_json(action: &QuickAction) -> Value {
    json!({
        "name": action.name,
        "label": action.label,
        "kind": action.kind,
        "position": action.position,
        "target_object": action.target_object,
        "target_field": action.target_field,
        "fields": action.fields,
        "presets": action.presets,
        "offered_when": action.offered_when,
        "message": action.message,
        "plugin": action.owner_plugin,
        "confirm": action.confirm,
        "version": action.version,
        "created_at": action.created_at,
        "created_by": crate::user_reference(action.created_by),
        "updated_at": action.updated_at,
        "updated_by": crate::user_reference(action.updated_by),
    })
}

pub async fn list_quick_actions<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object)): Path<(Uuid, String)>,
    Extension(caller): Extension<Caller>,
) -> Response {
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service.quick_actions(&object).await {
        Ok(actions) => Json(json!({
            "data": actions.iter().map(quick_action_json).collect::<Vec<_>>()
        }))
        .into_response(),
        Err(error) => error_response(error),
    }
}

pub async fn create_quick_action<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object)): Path<(Uuid, String)>,
    Extension(caller): Extension<Caller>,
    Extension(request_id): Extension<RequestId>,
    body: Result<Json<CreateQuickAction>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Ok(Json(input)) = body else {
        return invalid_body();
    };
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service
        .create_quick_action(&object, input, context(&request_id, &caller))
        .await
    {
        Ok(action) => (StatusCode::CREATED, Json(quick_action_json(&action))).into_response(),
        Err(error) => error_response(error),
    }
}

pub async fn update_quick_action<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object, action)): Path<(Uuid, String, String)>,
    Extension(caller): Extension<Caller>,
    Extension(request_id): Extension<RequestId>,
    body: Result<Json<UpdateQuickAction>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Ok(Json(input)) = body else {
        return invalid_body();
    };
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service
        .update_quick_action(&object, &action, input, context(&request_id, &caller))
        .await
    {
        Ok(action) => answer(service.spoken_quick_action(action).await, quick_action_json),
        Err(error) => error_response(error),
    }
}

pub async fn delete_quick_action<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object, action)): Path<(Uuid, String, String)>,
    Extension(caller): Extension<Caller>,
    Extension(request_id): Extension<RequestId>,
    version: Result<Query<ExpectedVersion>, QueryRejection>,
) -> Response {
    let Ok(Query(version)) = version else {
        return invalid_query();
    };
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service
        .delete_quick_action(
            &object,
            &action,
            version.expected_version,
            context(&request_id, &caller),
        )
        .await
    {
        Ok(action) => answer(service.spoken_quick_action(action).await, quick_action_json),
        Err(error) => error_response(error),
    }
}

/// `POST .../records/{id}/quick-actions/{action}`: runs an update action on
/// a record as the member (ADR 0032, ADR 0041 §7), answering the record as
/// an update does.
pub async fn run_quick_action<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object, record, action)): Path<(Uuid, String, String, String)>,
    Extension(caller): Extension<Caller>,
    Extension(request_id): Extension<RequestId>,
    body: Result<Json<RunQuickAction>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Ok(Json(input)) = body else {
        return invalid_body();
    };
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service
        .run_quick_action(
            &object,
            &record,
            &action,
            input,
            context(&request_id, &caller),
        )
        .await
    {
        Ok(updated) => {
            respond_records(
                &state,
                &caller,
                StatusCode::OK,
                one_record_json(&service, &object, &updated).await,
            )
            .await
        }
        Err(error) => error_response(error),
    }
}

// --- Messages a quick action prepares (ADR 0041 §9) --------------------------

fn action_message_json(
    template: &platform_objects::ActionMessageTemplate,
    served_here: bool,
) -> Value {
    json!({
        "action": quick_action_json(&template.action),
        // Only who manages objects changes the text, and only where the
        // workspace's definitions are kept.
        "can_edit": template.can_edit && served_here,
        "stale": template.stale,
        "merge_fields": template.merge_fields,
        "merge_fields_truncated": template.merge_fields_truncated,
        "max_template_length": plugin_contract::messages::MAX_MESSAGE_TEMPLATE_CHARS,
        "max_length": plugin_contract::messages::MAX_MESSAGE_CHARS,
    })
}

/// `GET .../objects/{object}/action-messages`: the messages the object's
/// actions prepare, with the merge fields their templates may use, for
/// whoever may customise the object.
pub async fn list_action_messages<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object)): Path<(Uuid, String)>,
    Extension(caller): Extension<Caller>,
) -> Response {
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service.action_message_templates(&object).await {
        Ok(templates) => {
            let mut body = json!({
                "data": templates
                    .iter()
                    .map(|template| action_message_json(template, !state.holds_part_of_the_workspace()))
                    .collect::<Vec<_>>()
            });
            state.name_users(caller.tenant_id, &mut body).await;
            Json(body).into_response()
        }
        Err(error) => error_response(error),
    }
}

/// `PUT .../objects/{object}/action-messages/{action}`: the workspace's own template,
/// or `null` to go back to the plugin's.
pub async fn update_action_message<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object, action)): Path<(Uuid, String, String)>,
    Extension(caller): Extension<Caller>,
    Extension(request_id): Extension<RequestId>,
    body: Result<
        Json<platform_objects::UpdateActionMessage>,
        axum::extract::rejection::JsonRejection,
    >,
) -> Response {
    let Ok(Json(input)) = body else {
        return invalid_body();
    };
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    if let Err(error) = service
        .update_action_message(&object, &action, input, context(&request_id, &caller))
        .await
    {
        return error_response(error);
    }
    match service.action_message_template(&object, &action).await {
        Ok(template) => Json(action_message_json(
            &template,
            !state.holds_part_of_the_workspace(),
        ))
        .into_response(),
        Err(error) => error_response(error),
    }
}

/// A text to preview as an action's message.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreviewActionMessage {
    body: String,
}

/// `POST .../objects/{object}/action-messages/{action}/preview`: what a
/// text would write, with sample details, for whoever may change it:
/// `ready` and the text, or `unprepared` when it comes out empty. It is
/// refused as a save of that text would be, and saves nothing.
pub async fn preview_action_message<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object, action)): Path<(Uuid, String, String)>,
    Extension(caller): Extension<Caller>,
    body: Result<Json<PreviewActionMessage>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Ok(Json(input)) = body else {
        return invalid_body();
    };
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    let sender = platform_objects::MessageSender {
        member_name: state
            .message_sender_name(caller.tenant_id, caller.user_id)
            .await,
        workspace_name: state.workspace_name(caller.tenant_id).await,
    };
    match service
        .preview_action_message(&object, &action, &input.body, &sender)
        .await
    {
        Ok(written) => (
            [(axum::http::header::CACHE_CONTROL, "private, no-store")],
            Json(match written {
                Some(text) => json!({"status": "ready", "text": text}),
                // The text comes out empty: no message would be prepared.
                None => json!({"status": "unprepared"}),
            }),
        )
            .into_response(),
        Err(error) => error_response(error),
    }
}

/// The language the message is wanted in: a short tag, used only to choose
/// among the plugin's starting templates.
#[derive(Debug, Deserialize)]
pub struct MessageQuery {
    #[serde(default)]
    locale: Option<String>,
}

/// `GET .../records/{id}/quick-actions/{action}/message`: the message the
/// action prepares for this record, written as the member: the number of a
/// phone field they can read and the merged text, or that there is no
/// number. The link is the caller's to build from those two.
pub async fn prepare_action_message<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object, record, action)): Path<(Uuid, String, String, String)>,
    Extension(caller): Extension<Caller>,
    query: Result<Query<MessageQuery>, QueryRejection>,
) -> Response {
    let Ok(Query(query)) = query else {
        return invalid_query();
    };
    let locale = query
        .locale
        .filter(|locale| plugin_contract::messages::valid_message_locale(locale));
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    let sender = platform_objects::MessageSender {
        member_name: state
            .message_sender_name(caller.tenant_id, caller.user_id)
            .await,
        workspace_name: state.workspace_name(caller.tenant_id).await,
    };
    let prepared = match service
        .prepare_action_message(&object, &record, &action, locale.as_deref(), &sender)
        .await
    {
        Ok(prepared) => prepared,
        Err(error) => return error_response(error),
    };
    // A recipient's number and a text written for them: never cached.
    (
        [(axum::http::header::CACHE_CONTROL, "private, no-store")],
        Json(prepared_message_json(
            prepared,
            state.holds_part_of_the_workspace(),
        )),
    )
        .into_response()
}

/// What the compose route answers. A record the member cannot read is
/// `no_number` where the whole workspace is held, as a hidden number is;
/// where only part of it is, the record may simply not be here.
fn prepared_message_json(prepared: platform_objects::PreparedMessage, partial: bool) -> Value {
    use platform_objects::PreparedMessage;
    match prepared {
        PreparedMessage::Ready { to, body } => json!({"status": "ready", "to": to, "body": body}),
        PreparedMessage::Unread if partial => json!({"status": "not_here"}),
        PreparedMessage::NoNumber | PreparedMessage::Unread => json!({"status": "no_number"}),
        PreparedMessage::Unprepared => json!({"status": "unprepared"}),
    }
}

// --- Record draft settings (ADR 0036 §9) ------------------------------------

fn draft_settings_json(settings: &platform_objects::DraftSettings) -> Value {
    json!({
        "expiry_days": settings.expiry_days,
        "default_expiry_days": platform_objects::DRAFT_EXPIRY_DAYS_DEFAULT,
        "min_expiry_days": platform_objects::DRAFT_EXPIRY_DAYS_MIN,
        "max_expiry_days": platform_objects::DRAFT_EXPIRY_DAYS_MAX,
        "version": settings.version,
        "updated_at": settings.updated_at,
        "updated_by": crate::user_reference(settings.updated_by),
    })
}

/// The workspace's draft expiry in days, for the `drafts` block of a
/// host's UI contributions; the engine's refusal when it cannot answer.
pub async fn draft_expiry_days<H: ObjectsHost>(
    state: &H,
    caller: &Caller,
) -> Result<i32, Response> {
    let service = service(state, caller).await?;
    match service.draft_settings().await {
        Ok(settings) => Ok(settings.expiry_days),
        Err(error) => {
            tracing::warn!("record draft settings unavailable");
            Err(error_response(error))
        }
    }
}

/// `GET .../objects/draft-settings`: any member reads them.
pub async fn get_draft_settings<H: ObjectsHost>(
    State(state): State<H>,
    Path(_workspace): Path<Uuid>,
    Extension(caller): Extension<Caller>,
) -> Response {
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service.draft_settings().await {
        Ok(settings) => {
            let mut value = draft_settings_json(&settings);
            state.name_users(caller.tenant_id, &mut value).await;
            Json(value).into_response()
        }
        Err(error) => error_response(error),
    }
}

/// `PUT .../objects/draft-settings`: needs `objects.manage`.
pub async fn update_draft_settings<H: ObjectsHost>(
    State(state): State<H>,
    Path(_workspace): Path<Uuid>,
    Extension(caller): Extension<Caller>,
    Extension(request_id): Extension<RequestId>,
    body: Result<
        Json<platform_objects::UpdateDraftSettings>,
        axum::extract::rejection::JsonRejection,
    >,
) -> Response {
    let Ok(Json(input)) = body else {
        return invalid_body();
    };
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service
        .update_draft_settings(input, context(&request_id, &caller))
        .await
    {
        Ok(settings) => {
            let mut value = draft_settings_json(&settings);
            state.name_users(caller.tenant_id, &mut value).await;
            Json(value).into_response()
        }
        Err(error) => error_response(error),
    }
}

// --- Workspace settings (ADR 0045 E2) ----------------------------------------

/// The default theme the workspace's administrators chose, for the
/// `themes` block of a host's UI contributions (ADR 0047 §8); `None` when
/// they chose none, which gives the built-in theme.
pub async fn workspace_default_theme<H: ObjectsHost>(
    state: &H,
    caller: &Caller,
) -> Result<Option<String>, Response> {
    let service = service(state, caller).await?;
    match service.workspace_settings().await {
        Ok(settings) => Ok(settings.default_theme),
        Err(error) => {
            tracing::warn!("workspace settings unavailable");
            Err(error_response(error))
        }
    }
}

fn workspace_settings_json(settings: &platform_objects::WorkspaceSettings) -> Value {
    json!({
        "time_zone": settings.time_zone,
        // The theme members see until they choose one; null is the
        // built-in theme (ADR 0047 §8).
        "default_theme": settings.default_theme,
        // Address lookup per platform (ADR 0046 §4.3): a platform left out
        // is undecided, which keeps lookup off.
        "address_lookup": settings.address_lookup,
        // Allow Add to Contacts on the iPhone (ADR 0052 §2); off by
        // default.
        "contacts_export_ios": settings.contacts_export_ios,
        // What TODAY is read in: the chosen zone, or the system's.
        "effective_time_zone": settings.zone().name(),
        "version": settings.version,
        "updated_at": settings.updated_at,
        "updated_by": crate::user_reference(settings.updated_by),
    })
}

/// `GET .../objects/workspace-settings`: any member reads them. The
/// answer's `ETag` is the settings' version; a request whose
/// `If-None-Match` names it is answered `304 Not Modified` with no body,
/// so a synced device asks every sync and is sent them only when they
/// changed.
pub async fn get_workspace_settings<H: ObjectsHost>(
    State(state): State<H>,
    Path(_workspace): Path<Uuid>,
    Extension(caller): Extension<Caller>,
    headers: axum::http::HeaderMap,
) -> Response {
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service.workspace_settings().await {
        Ok(settings) => {
            let tag = settings_tag(settings.version);
            let etag = [(axum::http::header::ETAG, tag.clone())];
            if names_tag(&headers, &tag) {
                return (StatusCode::NOT_MODIFIED, etag).into_response();
            }
            let mut value = workspace_settings_json(&settings);
            state.name_users(caller.tenant_id, &mut value).await;
            (etag, Json(value)).into_response()
        }
        Err(error) => error_response(error),
    }
}

/// The entity tag of the workspace settings at `version`: weak, since the
/// names of the members it refers to can change under it.
fn settings_tag(version: i64) -> String {
    format!("W/\"{version}\"")
}

/// Whether the request's `If-None-Match` names `tag`, or `*`, compared
/// weakly as RFC 9110 §13.1.2 does for a `GET`.
fn names_tag(headers: &axum::http::HeaderMap, tag: &str) -> bool {
    let opaque = |tag: &str| tag.trim().trim_start_matches("W/").to_owned();
    let wanted = opaque(tag);
    headers
        .get_all(axum::http::header::IF_NONE_MATCH)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .any(|named| named.trim() == "*" || opaque(named) == wanted)
}

/// `PUT .../objects/workspace-settings`: the time zone needs
/// `objects.manage`, the default theme `workspace.settings.manage`,
/// address lookup `maps.settings.manage` and Allow Add to Contacts
/// `contacts.export.manage`.
pub async fn update_workspace_settings<H: ObjectsHost>(
    State(state): State<H>,
    Path(_workspace): Path<Uuid>,
    Extension(caller): Extension<Caller>,
    Extension(request_id): Extension<RequestId>,
    body: Result<
        Json<platform_objects::UpdateWorkspaceSettings>,
        axum::extract::rejection::JsonRejection,
    >,
) -> Response {
    let Ok(Json(input)) = body else {
        return invalid_body();
    };
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service
        .update_workspace_settings(input, context(&request_id, &caller))
        .await
    {
        Ok(settings) => {
            let mut value = workspace_settings_json(&settings);
            state.name_users(caller.tenant_id, &mut value).await;
            Json(value).into_response()
        }
        Err(error) => error_response(error),
    }
}

// --- Reports (ADR 0027) ------------------------------------------------------

fn report_json(report: &platform_objects::Report, can_edit: bool) -> Value {
    json!({
        "id": report.id,
        "name": report.name,
        "description": report.description,
        "query": report.query,
        "chart": report.chart,
        "label_column": report.label_column,
        "value_column": report.value_column,
        "visibility": report.visibility,
        "owner": crate::user_reference(Some(report.owner_id)),
        "version": report.version,
        "created_at": report.created_at,
        "created_by": crate::user_reference(report.created_by),
        "updated_at": report.updated_at,
        "updated_by": crate::user_reference(report.updated_by),
        "owner_plugin": report.owner_plugin,
        "can_edit": can_edit,
    })
}

/// `GET /reports`: the reports the caller sees.
pub async fn list_reports<H: ObjectsHost>(
    State(state): State<H>,
    Path(_workspace): Path<Uuid>,
    Extension(caller): Extension<Caller>,
) -> Response {
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service.list_reports().await {
        Ok(reports) => {
            let mut value = json!({
                "data": reports
                    .iter()
                    .map(|report| report_json(report, service.can_edit_report(report)))
                    .collect::<Vec<_>>(),
                "can_manage": caller
                    .permissions
                    .contains(platform_objects::REPORTS_MANAGE_PERMISSION),
            });
            state.name_users(caller.tenant_id, &mut value).await;
            Json(value).into_response()
        }
        Err(error) => error_response(error),
    }
}

pub async fn create_report<H: ObjectsHost>(
    State(state): State<H>,
    Path(_workspace): Path<Uuid>,
    Extension(caller): Extension<Caller>,
    Extension(request_id): Extension<RequestId>,
    body: Result<Json<platform_objects::CreateReport>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Ok(Json(input)) = body else {
        return invalid_body();
    };
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service
        .create_report(input, context(&request_id, &caller))
        .await
    {
        Ok(report) => {
            let mut value = report_json(&report, true);
            state.name_users(caller.tenant_id, &mut value).await;
            (StatusCode::CREATED, Json(value)).into_response()
        }
        Err(error) => error_response(error),
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ReportRunParams {
    #[serde(default)]
    cursor: Option<String>,
    #[serde(default)]
    page_size: Option<u16>,
}

/// `GET /reports/{id}`: the report and its rows, run as the caller.
pub async fn run_report<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, id)): Path<(Uuid, Uuid)>,
    Extension(caller): Extension<Caller>,
    params: Result<Query<ReportRunParams>, QueryRejection>,
) -> Response {
    let Ok(Query(params)) = params else {
        return invalid_query();
    };
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service
        .run_report(id, params.cursor, params.page_size)
        .await
    {
        Ok((report, result)) => {
            let mut value = report_json(&report, service.can_edit_report(&report));
            value["result"] = json!({
                "object": result.object,
                "columns": result.columns,
                "data": result.rows,
                "next_cursor": result.next_cursor,
            });
            state.name_users(caller.tenant_id, &mut value).await;
            Json(value).into_response()
        }
        Err(error) => error_response(error),
    }
}

pub async fn update_report<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, id)): Path<(Uuid, Uuid)>,
    Extension(caller): Extension<Caller>,
    Extension(request_id): Extension<RequestId>,
    body: Result<Json<platform_objects::UpdateReport>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Ok(Json(input)) = body else {
        return invalid_body();
    };
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service
        .update_report(id, input, context(&request_id, &caller))
        .await
    {
        Ok(report) => {
            let report = match service.spoken_report(report).await {
                Ok(report) => report,
                Err(error) => return error_response(error),
            };
            let mut value = report_json(&report, true);
            state.name_users(caller.tenant_id, &mut value).await;
            Json(value).into_response()
        }
        Err(error) => error_response(error),
    }
}

pub async fn delete_report<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, id)): Path<(Uuid, Uuid)>,
    Extension(caller): Extension<Caller>,
    Extension(request_id): Extension<RequestId>,
    version: Result<Query<ExpectedVersion>, QueryRejection>,
) -> Response {
    let Ok(Query(version)) = version else {
        return invalid_query();
    };
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service
        .delete_report(id, version.expected_version, context(&request_id, &caller))
        .await
    {
        Ok(report) => Json(report_json(&report, true)).into_response(),
        Err(error) => error_response(error),
    }
}

// --- Automations (ADR 0022) ------------------------------------------------

fn automation_json(automation: &Automation) -> Value {
    json!({
        "name": automation.name,
        "description": automation.description,
        "trigger": automation.trigger,
        "timing": automation.timing,
        "condition": automation.condition,
        "actions": automation.actions,
        "schedule": automation.schedule,
        "active": automation.active,
        "version": automation.version,
        "created_at": automation.created_at,
        "created_by": crate::user_reference(automation.created_by),
        "updated_at": automation.updated_at,
        "updated_by": crate::user_reference(automation.updated_by),
    })
}

pub async fn list_automations<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object)): Path<(Uuid, String)>,
    Extension(caller): Extension<Caller>,
) -> Response {
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service.automations(&object).await {
        Ok(automations) => Json(json!({
            "data": automations.iter().map(automation_json).collect::<Vec<_>>()
        }))
        .into_response(),
        Err(error) => error_response(error),
    }
}

pub async fn create_automation<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object)): Path<(Uuid, String)>,
    Extension(caller): Extension<Caller>,
    Extension(request_id): Extension<RequestId>,
    body: Result<Json<CreateAutomation>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Ok(Json(input)) = body else {
        return invalid_body();
    };
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service
        .create_automation(&object, input, context(&request_id, &caller))
        .await
    {
        Ok(automation) => (StatusCode::CREATED, Json(automation_json(&automation))).into_response(),
        Err(error) => error_response(error),
    }
}

pub async fn update_automation<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object, automation)): Path<(Uuid, String, String)>,
    Extension(caller): Extension<Caller>,
    Extension(request_id): Extension<RequestId>,
    body: Result<Json<UpdateAutomation>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Ok(Json(input)) = body else {
        return invalid_body();
    };
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service
        .update_automation(&object, &automation, input, context(&request_id, &caller))
        .await
    {
        Ok(automation) => Json(automation_json(&automation)).into_response(),
        Err(error) => error_response(error),
    }
}

pub async fn delete_automation<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object, automation)): Path<(Uuid, String, String)>,
    Extension(caller): Extension<Caller>,
    Extension(request_id): Extension<RequestId>,
    version: Result<Query<ExpectedVersion>, QueryRejection>,
) -> Response {
    let Ok(Query(version)) = version else {
        return invalid_query();
    };
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service
        .delete_automation(
            &object,
            &automation,
            version.expected_version,
            context(&request_id, &caller),
        )
        .await
    {
        Ok(automation) => Json(automation_json(&automation)).into_response(),
        Err(error) => error_response(error),
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RunsQuery {
    #[serde(default)]
    cursor: Option<String>,
    #[serde(default)]
    limit: Option<u32>,
}

fn run_json(run: &platform_objects::AutomationRun) -> Value {
    json!({
        "id": run.id,
        "record": run.record,
        "event": run.event,
        "outcome": run.outcome,
        "detail": run.detail,
        "saves": run.saves,
        "ran_at": run.ran_at,
        "ran_by": crate::user_reference(run.ran_by),
        "correlation_id": run.correlation_id,
    })
}

/// An automation's runs, newest first (ADR 0022 §5).
pub async fn list_automation_runs<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object, automation)): Path<(Uuid, String, String)>,
    Extension(caller): Extension<Caller>,
    query: Result<Query<RunsQuery>, QueryRejection>,
) -> Response {
    let Ok(Query(query)) = query else {
        return invalid_query();
    };
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service
        .automation_runs(
            &object,
            &automation,
            query.cursor.as_deref(),
            query.limit.unwrap_or(50),
        )
        .await
    {
        Ok((runs, next)) => Json(json!({
            "data": runs.iter().map(run_json).collect::<Vec<_>>(),
            "next_cursor": next,
        }))
        .into_response(),
        Err(error) => error_response(error),
    }
}

fn job_json(job: &platform_objects::AutomationJob) -> Value {
    json!({
        "id": job.id,
        "record": job.record,
        "event": job.event,
        "scheduled": job.scheduled,
        "due_at": job.due_at,
        "status": job.status,
        "attempts": job.attempts,
        "last_error": job.last_error,
        "created_at": job.created_at,
        "updated_at": job.updated_at,
    })
}

/// An automation's queued jobs, newest first (ADR 0022 §6).
pub async fn list_automation_jobs<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object, automation)): Path<(Uuid, String, String)>,
    Extension(caller): Extension<Caller>,
    query: Result<Query<RunsQuery>, QueryRejection>,
) -> Response {
    let Ok(Query(query)) = query else {
        return invalid_query();
    };
    if query.cursor.is_some() {
        return invalid_query();
    }
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service
        .automation_jobs(&object, &automation, query.limit.unwrap_or(50))
        .await
    {
        Ok(jobs) => {
            Json(json!({"data": jobs.iter().map(job_json).collect::<Vec<_>>()})).into_response()
        }
        Err(error) => error_response(error),
    }
}

async fn change_job<H: ObjectsHost>(
    state: H,
    (object, automation, job): (String, String, Uuid),
    caller: Caller,
    request_id: RequestId,
    retry: bool,
) -> Response {
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service
        .change_automation_job(
            &object,
            &automation,
            job,
            retry,
            context(&request_id, &caller),
        )
        .await
    {
        Ok(job) => Json(job_json(&job)).into_response(),
        Err(error) => error_response(error),
    }
}

/// Retries a failed job now (ADR 0022 §6).
pub async fn retry_automation_job<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object, automation, job)): Path<(Uuid, String, String, Uuid)>,
    Extension(caller): Extension<Caller>,
    Extension(request_id): Extension<RequestId>,
) -> Response {
    change_job(state, (object, automation, job), caller, request_id, true).await
}

/// Cancels a pending job (ADR 0022 §6).
pub async fn cancel_automation_job<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object, automation, job)): Path<(Uuid, String, String, Uuid)>,
    Extension(caller): Extension<Caller>,
    Extension(request_id): Extension<RequestId>,
) -> Response {
    change_job(state, (object, automation, job), caller, request_id, false).await
}

// --- Composite requests (ADR 0023) ------------------------------------------

/// Several record changes in one call, optionally all or none.
pub async fn composite<H: ObjectsHost>(
    State(state): State<H>,
    Extension(caller): Extension<Caller>,
    Extension(request_id): Extension<RequestId>,
    body: Result<Json<CompositeRequest>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Ok(Json(request)) = body else {
        return invalid_body();
    };
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    // A record goes only to a member of the workspace, as on the owner
    // route.
    for (index, operation) in request.operations.iter().enumerate() {
        let CompositeOperation::ChangeOwner { owner_id, .. } = operation else {
            continue;
        };
        match grantee_exists(&state, caller.tenant_id, GranteeKind::User, *owner_id).await {
            Ok(true) => {}
            Ok(false) => {
                return error_response(ObjectError::invalid(
                    format!("operations[{index}].owner_id"),
                    "records.owner_unknown",
                    "choose a member of this workspace",
                ))
            }
            Err(response) => return response,
        }
    }
    let outcomes = match service
        .composite(&request, context(&request_id, &caller))
        .await
    {
        Ok(outcomes) => outcomes,
        Err(error) => return error_response(error),
    };
    let mut results = Vec::with_capacity(outcomes.len());
    for (operation, (reference, outcome)) in request.operations.iter().zip(outcomes) {
        let object = operation.object();
        results.push(match outcome {
            CompositeOutcome::Done { record, created } => json!({
                "reference": reference,
                "status": if created { 201 } else { 200 },
                "body": one_record_json(&service, object, &record).await,
            }),
            CompositeOutcome::Failed(error) => {
                let (status, body) = problem_value(error);
                json!({"reference": reference, "status": status.as_u16(), "body": body})
            }
            CompositeOutcome::RolledBack => {
                json!({"reference": reference, "status": 409, "body": {"code": "composite.rolled_back"}})
            }
            CompositeOutcome::NotRun => {
                json!({"reference": reference, "status": 424, "body": {"code": "composite.not_run"}})
            }
        });
    }
    respond_records(
        &state,
        &caller,
        StatusCode::OK,
        json!({"all_or_none": request.all_or_none, "results": results}),
    )
    .await
}

// --- Device sync (ADR 0024 §4) ----------------------------------------------

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RevocationsRequest {
    /// Public record IDs the device holds, by object API name.
    records: BTreeMap<String, Vec<String>>,
}

/// `POST /sync/revocations`: of the records a device holds, those the
/// member can no longer read. The device deletes them from its replica.
pub async fn revocations<H: ObjectsHost>(
    State(state): State<H>,
    Extension(caller): Extension<Caller>,
    body: Result<Json<RevocationsRequest>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Ok(Json(request)) = body else {
        return invalid_body();
    };
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service.revocations(&request.records).await {
        Ok(revoked) => Json(json!({"revoked": revoked})).into_response(),
        Err(error) => error_response(error),
    }
}

/// `GET /sync/pins`: the records the member's device pins keep (ADR 0041
/// §8), by object API name, read as the member. The device fetches any it
/// does not hold, so they are on the phone before it goes offline.
pub async fn pinned_records<H: ObjectsHost>(
    State(state): State<H>,
    Extension(caller): Extension<Caller>,
) -> Response {
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service.pinned_records().await {
        Ok(pinned) => Json(json!({"pinned": pinned})).into_response(),
        Err(error) => error_response(error),
    }
}

// --- Bulk jobs (ADR 0023 §2) ------------------------------------------------

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BulkRequest {
    object: String,
    operation: platform_objects::BulkOperation,
    rows: Vec<Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BulkRowsQuery {
    status: Option<platform_objects::BulkRowStatus>,
    after: Option<i32>,
    limit: Option<u32>,
}

fn bulk_json(job: &platform_objects::BulkJob) -> Value {
    json!({
        "id": job.id,
        "object": job.object,
        "operation": job.operation,
        "status": job.status,
        "total": job.total,
        "succeeded": job.succeeded,
        "failed": job.failed,
        "created_by": crate::user_reference(Some(job.actor_id)),
        "correlation_id": job.correlation_id,
        "created_at": job.created_at,
        "updated_at": job.updated_at,
        "completed_at": job.completed_at,
    })
}

async fn respond_bulk<H: ObjectsHost>(
    state: &H,
    caller: &Caller,
    status: StatusCode,
    job: &platform_objects::BulkJob,
) -> Response {
    respond_records(state, caller, status, bulk_json(job)).await
}

/// Queues a bulk job; the worker applies its rows in the background.
pub async fn submit_bulk_job<H: ObjectsHost>(
    State(state): State<H>,
    Extension(caller): Extension<Caller>,
    Extension(request_id): Extension<RequestId>,
    body: Result<Json<BulkRequest>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Ok(Json(request)) = body else {
        return invalid_body();
    };
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service
        .submit_bulk_job(
            &request.object,
            request.operation,
            &request.rows,
            context(&request_id, &caller),
        )
        .await
    {
        Ok(job) => respond_bulk(&state, &caller, StatusCode::ACCEPTED, &job).await,
        Err(error) => error_response(error),
    }
}

/// A bulk job's progress.
pub async fn bulk_job<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, job)): Path<(Uuid, Uuid)>,
    Extension(caller): Extension<Caller>,
) -> Response {
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service.bulk_job(job).await {
        Ok(job) => respond_bulk(&state, &caller, StatusCode::OK, &job).await,
        Err(error) => error_response(error),
    }
}

/// A bulk job's row results in order, a page at a time.
pub async fn bulk_job_results<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, job)): Path<(Uuid, Uuid)>,
    Extension(caller): Extension<Caller>,
    query: Result<Query<BulkRowsQuery>, QueryRejection>,
) -> Response {
    let Ok(Query(query)) = query else {
        return invalid_query();
    };
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    let limit = query.limit.unwrap_or(200);
    match service
        .bulk_job_rows(job, query.status, query.after, limit)
        .await
    {
        Ok(rows) => {
            let next = (rows.len() == usize::try_from(limit).unwrap_or(usize::MAX))
                .then(|| rows.last().map(|row| row.index))
                .flatten();
            Json(json!({
                "data": rows
                    .iter()
                    .map(|row| json!({
                        "index": row.index,
                        "status": row.status,
                        "record": row.record,
                        "errors": row.errors,
                    }))
                    .collect::<Vec<_>>(),
                "next_after": next,
            }))
            .into_response()
        }
        Err(error) => error_response(error),
    }
}

/// Stops a queued or running bulk job.
pub async fn abort_bulk_job<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, job)): Path<(Uuid, Uuid)>,
    Extension(caller): Extension<Caller>,
    Extension(request_id): Extension<RequestId>,
) -> Response {
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service
        .abort_bulk_job(job, context(&request_id, &caller))
        .await
    {
        Ok(job) => respond_bulk(&state, &caller, StatusCode::OK, &job).await,
        Err(error) => error_response(error),
    }
}

pub async fn object_permissions<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object)): Path<(Uuid, String)>,
    Extension(caller): Extension<Caller>,
) -> Response {
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    let granted = match service.object_permissions(&object).await {
        Ok(granted) => granted,
        Err(error) => return error_response(error),
    };
    let roles = match state.workspace_roles(caller.tenant_id).await {
        Ok(roles) => roles,
        Err(response) => return response,
    };
    // Every workspace role, with its grant or no access.
    let data: Vec<Value> = roles
        .iter()
        .map(|(role_id, name)| {
            let access = granted
                .iter()
                .find(|permission| permission.role_id == *role_id)
                .map(|permission| permission.access)
                .unwrap_or_default();
            json!({"role_id": role_id, "role_name": name, "access": access})
        })
        .collect();
    Json(json!({"data": data})).into_response()
}

pub async fn set_object_permission<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object, role_id)): Path<(Uuid, String, Uuid)>,
    Extension(caller): Extension<Caller>,
    Extension(request_id): Extension<RequestId>,
    body: Result<Json<AccessFlags>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Ok(Json(access)) = body else {
        return invalid_body();
    };
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    if !service.caller().can_manage() {
        return error_response(ObjectError::PermissionDenied);
    }
    match state.workspace_roles(caller.tenant_id).await {
        Ok(roles) if roles.contains_key(&role_id) => {}
        Ok(_) => return error_response(ObjectError::NotFound),
        Err(response) => return response,
    }
    match service
        .set_object_permission(&object, role_id, access, context(&request_id, &caller))
        .await
    {
        Ok(permission) => Json(json!({"role_id": permission.role_id, "access": permission.access}))
            .into_response(),
        Err(error) => error_response(error),
    }
}

// --- Record routes ---------------------------------------------------------

/// Parses `status`, `sort`, `direction`, `limit`, `cursor`, `search`,
/// `owner=me` and `filter[<field>]=<value>` from the raw query string;
/// `None` means the query is invalid.
fn list_request(raw: Option<&str>, me: Uuid) -> Option<ListRecords> {
    let mut request = ListRecords::default();
    let pairs: Vec<(String, String)> = match raw {
        Some(raw) => serde_urlencoded_pairs(raw)?,
        None => Vec::new(),
    };
    for (key, value) in pairs {
        match key.as_str() {
            "status" => {
                request.status = match value.as_str() {
                    "active" => RecordStatus::Active,
                    "archived" => RecordStatus::Archived,
                    "all" => RecordStatus::All,
                    "deleted" => RecordStatus::Deleted,
                    "any" => RecordStatus::Any,
                    _ => return None,
                }
            }
            "sort" => {
                request.sort = match value.as_str() {
                    "name" => RecordSort::Name,
                    "created_at" => RecordSort::CreatedAt,
                    "updated_at" => RecordSort::UpdatedAt,
                    "touched_at" => RecordSort::TouchedAt,
                    _ => return None,
                }
            }
            "direction" => {
                request.direction = match value.as_str() {
                    "asc" => SortDirection::Asc,
                    "desc" => SortDirection::Desc,
                    _ => return None,
                }
            }
            "limit" => request.limit = Some(value.parse().ok()?),
            "cursor" => request.cursor = Some(value),
            "search" => request.search = Some(value),
            "touched_after" => {
                request.touched_after = Some(
                    chrono::DateTime::parse_from_rfc3339(&value)
                        .ok()?
                        .with_timezone(&chrono::Utc),
                )
            }
            "owner" if value == "me" => request.owner = Some(me),
            other => match other
                .strip_prefix("filter[")
                .and_then(|rest| rest.strip_suffix(']'))
            {
                Some(field) if request.filters.len() < 10 => {
                    request.filters.push((field.to_owned(), value));
                }
                _ => return None,
            },
        }
    }
    Some(request)
}

/// Decodes `application/x-www-form-urlencoded` pairs without a new
/// dependency: `+` is a space and `%XX` an escaped byte.
fn serde_urlencoded_pairs(raw: &str) -> Option<Vec<(String, String)>> {
    fn decode(part: &str) -> Option<String> {
        let mut bytes = Vec::with_capacity(part.len());
        let mut input = part.bytes();
        while let Some(byte) = input.next() {
            match byte {
                b'+' => bytes.push(b' '),
                b'%' => {
                    let high = (input.next()? as char).to_digit(16)?;
                    let low = (input.next()? as char).to_digit(16)?;
                    bytes.push(u8::try_from(high * 16 + low).ok()?);
                }
                other => bytes.push(other),
            }
        }
        String::from_utf8(bytes).ok()
    }
    raw.split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            Some((decode(key)?, decode(value)?))
        })
        .collect()
}

/// `type`, `search`, `deleted_by=me`, `sort`, `cursor` and `limit`; `None`
/// for anything else.
fn bin_request(raw: Option<&str>) -> Option<BinRequest> {
    let mut request = BinRequest::default();
    for (key, value) in serde_urlencoded_pairs(raw.unwrap_or_default())? {
        match key.as_str() {
            "type" => request.object = Some(value),
            "search" => request.search = Some(value),
            "deleted_by" if value == "me" => request.deleted_by_me = true,
            "sort" => {
                request.sort = match value.as_str() {
                    "-deleted_at" => BinSort::Latest,
                    "deleted_at" => BinSort::Oldest,
                    "name" => BinSort::Name,
                    _ => return None,
                }
            }
            "cursor" => request.cursor = Some(value),
            "limit" => request.limit = Some(value.parse().ok()?),
            _ => return None,
        }
    }
    Some(request)
}

fn bin_row_json(row: &BinRow) -> Value {
    let (kept_until, kept_reason) = match row.kept {
        Kept::Until(date) => (json!(date), Value::Null),
        Kept::NoDateYet => (Value::Null, json!("no_removal_date")),
        Kept::FeatureOff { told: true } => (Value::Null, json!("feature_off")),
        Kept::FeatureOff { told: false } => (Value::Null, Value::Null),
    };
    json!({
        "id": row.public_id,
        "object": row.object,
        "label": row.label,
        "name": row.name,
        "version": row.version,
        "deleted_at": row.deleted_at,
        "deleted_by": crate::user_reference(row.deleted_by),
        "kept_until": kept_until,
        "kept_reason": kept_reason,
        "can_restore": row.can_restore,
        "linked": row.linked,
        "belongs_to": match &row.belongs_to {
            None => Value::Null,
            Some(BelongsTo::Unnamed) => json!({"can_restore": false}),
            Some(BelongsTo::Restorable { public_id, object, label, name, version }) => json!({
                "can_restore": true,
                "id": public_id,
                "object": object,
                "label": label,
                "name": name,
                "version": version,
            }),
        },
    })
}

/// A page of the workspace's one recycle bin (ADR 0056 §3).
pub async fn bin_records<H: ObjectsHost>(
    State(state): State<H>,
    Path(_workspace): Path<Uuid>,
    Extension(caller): Extension<Caller>,
    RawQuery(raw): RawQuery,
) -> Response {
    let Some(request) = bin_request(raw.as_deref()) else {
        return invalid_query();
    };
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service.bin_records(request).await {
        Ok(page) => {
            let value = json!({
                "data": page.rows.iter().map(bin_row_json).collect::<Vec<_>>(),
                "next_cursor": page.next_cursor,
            });
            respond_records(&state, &caller, StatusCode::OK, value).await
        }
        Err(error) => error_response(error),
    }
}

/// The types with a row in the bin that the member sees.
pub async fn bin_types<H: ObjectsHost>(
    State(state): State<H>,
    Path(_workspace): Path<Uuid>,
    Extension(caller): Extension<Caller>,
) -> Response {
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service.bin_types().await {
        Ok(types) => Json(json!({"data": types})).into_response(),
        Err(error) => error_response(error),
    }
}

pub async fn list_records<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object)): Path<(Uuid, String)>,
    Extension(caller): Extension<Caller>,
    RawQuery(raw): RawQuery,
) -> Response {
    let Some(request) = list_request(raw.as_deref(), caller.user_id) else {
        return invalid_query();
    };
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service.list_records(&object, request).await {
        Ok(page) => {
            let value = json!({
                "data": records_json(&service, &object, &page.records).await,
                "next_cursor": page.next_cursor,
            });
            respond_records(&state, &caller, StatusCode::OK, value).await
        }
        Err(error) => error_response(error),
    }
}

fn record_body(
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Option<Map<String, Value>> {
    match body {
        Ok(Json(Value::Object(map))) => Some(map),
        _ => None,
    }
}

pub async fn create_record<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object)): Path<(Uuid, String)>,
    Extension(caller): Extension<Caller>,
    Extension(request_id): Extension<RequestId>,
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Some(body) = record_body(body) else {
        return invalid_body();
    };
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service
        .create_record(&object, &body, context(&request_id, &caller))
        .await
    {
        Ok(record) => {
            respond_records(
                &state,
                &caller,
                StatusCode::CREATED,
                one_record_json(&service, &object, &record).await,
            )
            .await
        }
        Err(error) => error_response(error),
    }
}

#[derive(Deserialize, Default)]
pub(crate) struct ReadQuery {
    #[serde(default)]
    include_deleted: bool,
}

pub async fn get_record<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object, record)): Path<(Uuid, String, String)>,
    Extension(caller): Extension<Caller>,
    read: Result<Query<ReadQuery>, QueryRejection>,
) -> Response {
    let Ok(Query(read)) = read else {
        return invalid_query();
    };
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service
        .get_record_with_rights(&object, &record, read.include_deleted)
        .await
    {
        Ok((found, rights)) => {
            let mut value = one_record_json(&service, &object, &found).await;
            // What the caller may do with this record (ADR 0016), so pages
            // offer only the actions that will succeed.
            if let Some(map) = value.as_object_mut() {
                map.insert("access".into(), json!(rights));
            }
            respond_records(&state, &caller, StatusCode::OK, value).await
        }
        Err(error) => error_response(error),
    }
}

// --- Change data capture (ADR 0018) ---------------------------------------

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SearchParams {
    q: String,
    #[serde(default)]
    object: Option<String>,
    #[serde(default)]
    limit: Option<u16>,
}

/// `GET /search`: global search across searchable objects (ADR 0020).
pub async fn search<H: ObjectsHost>(
    State(state): State<H>,
    Path(_workspace): Path<Uuid>,
    Extension(caller): Extension<Caller>,
    params: Result<Query<SearchParams>, QueryRejection>,
) -> Response {
    let Ok(Query(params)) = params else {
        return invalid_query();
    };
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    let request = platform_objects::SearchRequest {
        q: params.q,
        object: params.object,
        limit: params.limit,
    };
    match service.search(request).await {
        Ok(groups) => Json(json!({
            "data": groups
                .iter()
                .map(|group| json!({
                    "object": group.object,
                    "label": group.label,
                    "plural_label": group.plural_label,
                    "records": group
                        .records
                        .iter()
                        .map(|record| json!({
                            "id": record.public_id,
                            "name": record.name,
                            "fields": record.fields,
                        }))
                        .collect::<Vec<_>>(),
                    "has_more": group.has_more,
                }))
                .collect::<Vec<_>>(),
        }))
        .into_response(),
        Err(error) => error_response(error),
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct QueryParams {
    q: String,
    #[serde(default)]
    cursor: Option<String>,
    #[serde(default)]
    page_size: Option<u16>,
    #[serde(default)]
    include_deleted: bool,
    #[serde(default)]
    include_archived: bool,
}

/// `GET /query`: runs a record query as the caller (ADR 0019).
pub async fn run_query<H: ObjectsHost>(
    State(state): State<H>,
    Path(_workspace): Path<Uuid>,
    Extension(caller): Extension<Caller>,
    params: Result<Query<QueryParams>, QueryRejection>,
) -> Response {
    let Ok(Query(params)) = params else {
        return invalid_query();
    };
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    let request = platform_objects::QueryRequest {
        q: params.q,
        cursor: params.cursor,
        page_size: params.page_size,
        include_deleted: params.include_deleted,
        include_archived: params.include_archived,
    };
    match service.query(request).await {
        Ok(result) => Json(json!({
            "object": result.object,
            "columns": result.columns,
            "data": result.rows,
            "next_cursor": result.next_cursor,
        }))
        .into_response(),
        Err(error) => error_response(error),
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ChangesQuery {
    #[serde(default)]
    after: Option<i64>,
    #[serde(default)]
    limit: Option<u16>,
    #[serde(default)]
    object: Option<String>,
}

fn change_json(object: &str, change: &platform_objects::RecordChange) -> Value {
    json!({
        "position": change.position,
        "object": object,
        "record": change.public_id,
        "kind": change.kind,
        "fields": change.fields,
        "changed_at": change.changed_at,
        "changed_by": change.changed_by,
        "correlation_id": change.correlation_id,
    })
}

/// `GET /objects/changes`: one page of the workspace's change log after a
/// position, with only changes to records the caller can see.
pub async fn list_changes<H: ObjectsHost>(
    State(state): State<H>,
    Path(_workspace): Path<Uuid>,
    Extension(caller): Extension<Caller>,
    query: Result<Query<ChangesQuery>, QueryRejection>,
) -> Response {
    let Ok(Query(query)) = query else {
        return invalid_query();
    };
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service
        .list_changes(query.after, query.limit, query.object.as_deref())
        .await
    {
        Ok(page) => {
            let mut body = json!({
                "data": page.changes.iter().map(|(object, change)| change_json(object, change)).collect::<Vec<_>>(),
                "next_after": page.next_after,
                "head": page.head,
                "metadata_version": page.metadata_version,
                "purges": page.purges,
            });
            if let Some(access) = access_version(&state, &service) {
                body["access_version"] = json!(access);
            }
            Json(body).into_response()
        }
        Err(error) => error_response(error),
    }
}

/// The caller's access version for the change feed (ADR 0024, "Access that
/// changes without a definition"): a digest of the caller the host built
/// for this request, so it costs no query, and of nothing the member's own
/// profile does not already tell them.
fn access_version<H: ObjectsHost>(state: &H, service: &ObjectService) -> Option<String> {
    state
        .sends_access_version()
        .then(|| service.caller().access_version())
}

/// How often an idle stream looks for new changes.
const STREAM_POLL: std::time::Duration = std::time::Duration::from_secs(1);
/// A stream ends after this long; the client reconnects with
/// `Last-Event-ID`, so its session and membership are checked again.
const STREAM_LIFETIME: std::time::Duration = std::time::Duration::from_secs(15 * 60);

/// `GET /objects/changes/stream`: server-sent events for the change log,
/// resuming after `after` or the `Last-Event-ID` header. Each event's id is
/// its position; a position that has expired ends the stream with an
/// `expired` event. Visibility is checked per change with the caller's
/// current access, which the stream re-resolves on every poll. A `metadata`
/// event carries the workspace metadata version and the caller's access
/// version, and is sent again whenever either differs from the last sent.
pub async fn stream_changes<H: ObjectsHost>(
    State(state): State<H>,
    Path(_workspace): Path<Uuid>,
    Extension(caller): Extension<Caller>,
    headers: axum::http::HeaderMap,
    query: Result<Query<ChangesQuery>, QueryRejection>,
) -> Response {
    use axum::response::sse::{Event, KeepAlive, Sse};
    let Ok(Query(query)) = query else {
        return invalid_query();
    };
    let resume = headers
        .get("last-event-id")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<i64>().ok());
    let after = resume.or(query.after);
    // Validate the starting point before committing to a stream.
    let first = match service(&state, &caller).await {
        Ok(service) => match service
            .list_changes(after, Some(1), query.object.as_deref())
            .await
        {
            Ok(_) => service,
            Err(error) => return error_response(error),
        },
        Err(response) => return response,
    };
    drop(first);
    struct Cursor<H> {
        state: H,
        caller: Caller,
        object: Option<String>,
        after: Option<i64>,
        /// The metadata version last sent; a `metadata` event announces
        /// each move, starting with the first page (ADR 0024 §3).
        metadata: Option<i64>,
        /// The caller's access version last sent, announced with it.
        access: Option<String>,
        pending: std::collections::VecDeque<Event>,
        done: bool,
        deadline: tokio::time::Instant,
    }
    let cursor = Cursor {
        state,
        caller,
        object: query.object,
        after,
        metadata: None,
        access: None,
        pending: std::collections::VecDeque::new(),
        done: false,
        deadline: tokio::time::Instant::now() + STREAM_LIFETIME,
    };
    let events = futures_util::stream::unfold(cursor, |mut cursor| async move {
        loop {
            if let Some(event) = cursor.pending.pop_front() {
                return Some((Ok::<Event, std::convert::Infallible>(event), cursor));
            }
            if cursor.done || tokio::time::Instant::now() >= cursor.deadline {
                return None;
            }
            let (page, access) = match service(&cursor.state, &cursor.caller).await {
                Ok(service) => (
                    service
                        .list_changes(cursor.after, Some(200), cursor.object.as_deref())
                        .await,
                    access_version(&cursor.state, &service),
                ),
                Err(_) => {
                    tokio::time::sleep(STREAM_POLL).await;
                    continue;
                }
            };
            match page {
                Ok(page) => {
                    let moved = Some(page.next_after) != cursor.after;
                    // Definitions first: a device refreshes them before it
                    // applies records made under them. The member's access
                    // version goes with them, since what they are described
                    // follows it too.
                    if cursor.metadata != Some(page.metadata_version) || cursor.access != access {
                        cursor.metadata = Some(page.metadata_version);
                        let mut data = json!({"metadata_version": page.metadata_version});
                        if let Some(access) = &access {
                            data["access_version"] = json!(access);
                        }
                        cursor.access = access;
                        cursor
                            .pending
                            .push_back(Event::default().event("metadata").data(data.to_string()));
                    }
                    for (object, change) in &page.changes {
                        cursor.pending.push_back(
                            Event::default()
                                .id(change.position.to_string())
                                .event("change")
                                .data(change_json(object, change).to_string()),
                        );
                    }
                    cursor.after = Some(page.next_after);
                    if !moved {
                        tokio::time::sleep(STREAM_POLL).await;
                    }
                }
                Err(ObjectError::Conflict("changes.position_expired")) => {
                    cursor.done = true;
                    cursor.pending.push_back(
                        Event::default()
                            .event("expired")
                            .data(json!({"code": "changes.position_expired"}).to_string()),
                    );
                }
                Err(ObjectError::NotFound | ObjectError::PermissionDenied) => {
                    // Access was withdrawn while streaming.
                    cursor.done = true;
                }
                Err(_) => tokio::time::sleep(STREAM_POLL).await,
            }
        }
    });
    Sse::new(events)
        .keep_alive(KeepAlive::default())
        .into_response()
}

// --- History (ADR 0017) ---------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct HistoryQuery {
    #[serde(default)]
    cursor: Option<String>,
    #[serde(default)]
    limit: Option<u16>,
}

fn history_json(entry: &platform_objects::HistoryEntry) -> Value {
    let mut value = json!({
        "id": entry.id,
        "kind": entry.kind,
        "field": entry.field,
        "old_value": entry.old_value,
        "new_value": entry.new_value,
        // The version the change made of the record; null for entries
        // written before versions were recorded.
        "version": entry.version,
        "changed_at": entry.changed_at,
        "changed_by": crate::user_reference(entry.changed_by),
        // Where the change came from (#233); null for entries written
        // before sources were recorded.
        "source": entry.source,
    });
    // Owner changes also carry member references, named like `owner`.
    if entry.field.as_deref() == Some("owner") {
        let member = |value: &Option<Value>| {
            crate::user_reference(
                value
                    .as_ref()
                    .and_then(Value::as_str)
                    .and_then(|id| Uuid::parse_str(id).ok()),
            )
        };
        if let Some(map) = value.as_object_mut() {
            map.insert("old_user".into(), member(&entry.old_value));
            map.insert("new_user".into(), member(&entry.new_value));
        }
    }
    value
}

/// `GET .../records/{id}/history`: tracked changes, newest first.
pub async fn record_history<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object, record)): Path<(Uuid, String, String)>,
    Extension(caller): Extension<Caller>,
    query: Result<Query<HistoryQuery>, QueryRejection>,
) -> Response {
    let Ok(Query(query)) = query else {
        return invalid_query();
    };
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service
        .record_history(&object, &record, query.cursor.as_deref(), query.limit)
        .await
    {
        Ok((page, names)) => {
            let value = json!({
                "data": page.entries.iter().map(history_json).collect::<Vec<_>>(),
                "related": names,
                "next_cursor": page.next_cursor,
            });
            respond_records(&state, &caller, StatusCode::OK, value).await
        }
        Err(error) => error_response(error),
    }
}

fn activity_json(entry: &platform_objects::RecordActivity) -> Value {
    json!({
        "id": entry.id,
        "kind": entry.kind,
        "version": entry.version,
        "changed_at": entry.changed_at,
        "changed_by": crate::user_reference(entry.changed_by),
        "source": entry.source,
    })
}

/// `GET .../records/{id}/activity`: one entry per write, newest version
/// first (ADR 0017, "Record activity").
pub async fn record_activity<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object, record)): Path<(Uuid, String, String)>,
    Extension(caller): Extension<Caller>,
    query: Result<Query<HistoryQuery>, QueryRejection>,
) -> Response {
    let Ok(Query(query)) = query else {
        return invalid_query();
    };
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service
        .record_activity(&object, &record, query.cursor.as_deref(), query.limit)
        .await
    {
        Ok(page) => {
            let value = json!({
                "data": page.entries.iter().map(activity_json).collect::<Vec<_>>(),
                "next_cursor": page.next_cursor,
            });
            respond_records(&state, &caller, StatusCode::OK, value).await
        }
        Err(error) => error_response(error),
    }
}

// --- Related lists and lookup candidates (ADR 0028) -------------------------

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PageQuery {
    #[serde(default)]
    cursor: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CandidatesQuery {
    /// The object to list, for a related-to field.
    #[serde(default)]
    object: Option<String>,
    /// The record being edited, which the field's filter names as
    /// `$record.id` (ADR 0045 E1); left out for a new record.
    #[serde(default)]
    record: Option<String>,
    #[serde(default)]
    search: Option<String>,
    #[serde(default)]
    cursor: Option<String>,
}

fn related_json(list: &platform_objects::RelatedList) -> Value {
    json!({
        "object": list.relationship.object,
        "object_label": list.relationship.object_label,
        "object_plural_label": list.relationship.object_plural_label,
        "field": list.relationship.field,
        "field_label": list.relationship.field_label,
        "master_detail": list.relationship.master_detail,
        "field_type": list.relationship.field_type,
        "data": list.records.rows,
        "next_cursor": list.records.next_cursor,
    })
}

/// `GET .../records/{id}/related`: the first records of each related list.
pub async fn related_lists<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object, record)): Path<(Uuid, String, String)>,
    Extension(caller): Extension<Caller>,
) -> Response {
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service.related_lists(&object, &record).await {
        Ok(lists) => Json(json!({
            "data": lists.iter().map(related_json).collect::<Vec<_>>(),
        }))
        .into_response(),
        Err(error) => error_response(error),
    }
}

/// `GET .../records/{id}/related/{object}/{field}`: one page of one list.
pub async fn related_records<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object, record, child, field)): Path<(Uuid, String, String, String, String)>,
    Extension(caller): Extension<Caller>,
    query: Result<Query<PageQuery>, QueryRejection>,
) -> Response {
    let Ok(Query(query)) = query else {
        return invalid_query();
    };
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service
        .related_records(&object, &record, &child, &field, query.cursor)
        .await
    {
        Ok(list) => Json(related_json(&list)).into_response(),
        Err(error) => error_response(error),
    }
}

/// `GET .../records/{id}/timeline`: the record's Activity timeline
/// (ADR 0033 §4), read as the caller.
pub async fn record_timeline<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object, record)): Path<(Uuid, String, String)>,
    Extension(caller): Extension<Caller>,
    query: Result<Query<PageQuery>, QueryRejection>,
) -> Response {
    let Ok(Query(query)) = query else {
        return invalid_query();
    };
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service
        .timeline(&object, &record, query.cursor.as_deref())
        .await
    {
        Ok(timeline) => Json(json!(timeline)).into_response(),
        Err(error) => error_response(error),
    }
}

/// `GET .../fields/{field}/candidates`: the records a lookup may point at,
/// within its lookup filter.
pub async fn lookup_candidates<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object, field)): Path<(Uuid, String, String)>,
    Extension(caller): Extension<Caller>,
    query: Result<Query<CandidatesQuery>, QueryRejection>,
) -> Response {
    let Ok(Query(query)) = query else {
        return invalid_query();
    };
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service
        .reference_candidates_for(
            &object,
            &field,
            query.object.as_deref(),
            query.record.as_deref(),
            query.search.as_deref(),
            query.cursor,
        )
        .await
    {
        Ok(result) => Json(json!({
            "data": result.rows,
            "next_cursor": result.next_cursor,
        }))
        .into_response(),
        Err(error) => error_response(error),
    }
}

// --- Checking a typed value ------------------------------------------------

/// The body of a value check: the value as a form holds it.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CheckValueBody {
    value: Value,
}

/// `POST .../fields/{field}/check`: whether a value typed into a field the
/// caller may set is one the field takes, answered as a save would store it
/// (a phone number with its kind and country), or the issue a save would
/// raise. Nothing is saved.
pub async fn check_value<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object, field)): Path<(Uuid, String, String)>,
    Extension(caller): Extension<Caller>,
    body: Result<Json<CheckValueBody>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Ok(Json(input)) = body else {
        return invalid_body();
    };
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service.check_value(&object, &field, &input.value).await {
        Ok(checked) => Json(json!(checked)).into_response(),
        Err(error) => error_response(error),
    }
}

// --- Sharing and ownership (ADR 0016) -------------------------------------

fn share_json(share: &platform_objects::RecordShare, names: &BTreeMap<Uuid, String>) -> Value {
    json!({
        "grantee_kind": share.grantee_kind,
        "grantee_id": share.grantee_id,
        "grantee_name": names.get(&share.grantee_id),
        "access": share.access,
        "created_at": share.created_at,
        "created_by": crate::user_reference(share.created_by),
    })
}

/// The record's owner, the caller's rights and its manual shares, with
/// member and role names.
pub async fn record_sharing<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object, record)): Path<(Uuid, String, String)>,
    Extension(caller): Extension<Caller>,
) -> Response {
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    let (found, rights, shares) = match service.record_sharing(&object, &record).await {
        Ok(result) => result,
        Err(error) => return error_response(error),
    };
    let tenant_id = caller.tenant_id;
    let users: Vec<Uuid> = shares
        .iter()
        .filter(|share| share.grantee_kind == GranteeKind::User)
        .map(|share| share.grantee_id)
        .collect();
    let mut names = state.member_names(tenant_id, &users).await;
    if let Ok(roles) = state.workspace_roles(tenant_id).await {
        names.extend(roles);
    }
    let value = json!({
        "record": found.public_id,
        "owner": crate::user_reference(found.owner_id),
        "version": found.version,
        "access": rights,
        "shares": shares.iter().map(|share| share_json(share, &names)).collect::<Vec<_>>(),
    });
    respond_records(&state, &caller, StatusCode::OK, value).await
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ShareBody {
    access: ShareAccess,
}

/// Whether a grantee exists in the caller's workspace; unknown ones are
/// indistinguishable from foreign ones.
async fn grantee_exists<H: ObjectsHost>(
    state: &H,
    tenant_id: Uuid,
    kind: GranteeKind,
    grantee: Uuid,
) -> Result<bool, Response> {
    match kind {
        GranteeKind::User => state.is_member(tenant_id, grantee).await,
        GranteeKind::Role => state
            .workspace_roles(tenant_id)
            .await
            .map(|roles| roles.contains_key(&grantee)),
    }
}

fn grantee_path(kind: &str, grantee: &str) -> Option<(GranteeKind, Uuid)> {
    Some((GranteeKind::parse(kind)?, Uuid::parse_str(grantee).ok()?))
}

/// `PUT .../sharing/{user|role}/{id}` with `{"access": "read"|"edit"}`.
pub async fn put_share<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object, record, kind, grantee)): Path<(Uuid, String, String, String, String)>,
    Extension(caller): Extension<Caller>,
    Extension(request_id): Extension<RequestId>,
    body: Result<Json<ShareBody>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Some((kind, grantee)) = grantee_path(&kind, &grantee) else {
        return error_response(ObjectError::NotFound);
    };
    let Ok(Json(body)) = body else {
        return invalid_body();
    };
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match grantee_exists(&state, caller.tenant_id, kind, grantee).await {
        Ok(true) => {}
        Ok(false) => {
            return error_response(ObjectError::invalid(
                "grantee_id",
                "records.grantee_unknown",
                "choose a member or role of this workspace",
            ))
        }
        Err(response) => return response,
    }
    match service
        .share_record(
            &object,
            &record,
            kind,
            grantee,
            body.access,
            context(&request_id, &caller),
        )
        .await
    {
        Ok(share) => Json(share_json(&share, &BTreeMap::new())).into_response(),
        Err(error) => error_response(error),
    }
}

pub async fn delete_share<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object, record, kind, grantee)): Path<(Uuid, String, String, String, String)>,
    Extension(caller): Extension<Caller>,
    Extension(request_id): Extension<RequestId>,
) -> Response {
    let Some((kind, grantee)) = grantee_path(&kind, &grantee) else {
        return error_response(ObjectError::NotFound);
    };
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service
        .unshare_record(
            &object,
            &record,
            kind,
            grantee,
            context(&request_id, &caller),
        )
        .await
    {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => error_response(error),
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DeviceContactsExportBody {
    /// The save's own id, the same each time the device sends it, so a
    /// save sent again after a lost answer is recorded once.
    #[serde(default)]
    id: Option<Uuid>,
    #[serde(default)]
    exported_at: Option<chrono::DateTime<chrono::Utc>>,
}

/// `POST .../records/{id}/device-contacts-exports` (ADR 0052 §4): the
/// member saved this record's person to the phone's own Contacts, at
/// `exported_at`, as save `id`. Audited as
/// `records.record.exported_to_device_contacts`, with no values, once per `id`; a
/// device's bridge keeps it for the next sync. `204` once kept; `403
/// device_exports.off` while the workspace does not allow it; `429
/// device_exports.rate_limited` past a member's limit.
pub async fn record_device_contacts_export<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object, record)): Path<(Uuid, String, String)>,
    Extension(caller): Extension<Caller>,
    Extension(request_id): Extension<RequestId>,
    body: Result<Json<DeviceContactsExportBody>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Ok(Json(body)) = body else {
        return invalid_body();
    };
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service
        .record_device_contacts_export(
            &object,
            &record,
            body.id,
            body.exported_at,
            context(&request_id, &caller),
        )
        .await
    {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => error_response(error),
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct OwnerChange {
    owner_id: Uuid,
    expected_version: i64,
}

/// `POST .../records/{id}/owner`: transfers the record to another member.
pub async fn change_owner<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object, record)): Path<(Uuid, String, String)>,
    Extension(caller): Extension<Caller>,
    Extension(request_id): Extension<RequestId>,
    body: Result<Json<OwnerChange>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Ok(Json(change)) = body else {
        return invalid_body();
    };
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match grantee_exists(&state, caller.tenant_id, GranteeKind::User, change.owner_id).await {
        Ok(true) => {}
        Ok(false) => {
            return error_response(ObjectError::invalid(
                "owner_id",
                "records.owner_unknown",
                "choose a member of this workspace",
            ))
        }
        Err(response) => return response,
    }
    match service
        .change_owner(
            &object,
            &record,
            change.owner_id,
            change.expected_version,
            context(&request_id, &caller),
        )
        .await
    {
        Ok(moved) => {
            let value = one_record_json(&service, &object, &moved).await;
            respond_records(&state, &caller, StatusCode::OK, value).await
        }
        Err(error) => error_response(error),
    }
}

/// `PATCH`: `expected_version` plus the values to change; `null` clears.
pub async fn update_record<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object, record)): Path<(Uuid, String, String)>,
    Extension(caller): Extension<Caller>,
    Extension(request_id): Extension<RequestId>,
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Some(mut body) = record_body(body) else {
        return invalid_body();
    };
    let Some(expected_version) = body
        .remove("expected_version")
        .and_then(|value| value.as_i64())
    else {
        return problem(
            StatusCode::BAD_REQUEST,
            "validation.failed",
            "one or more values are invalid",
            vec![ValidationIssue::new(
                "expected_version",
                "records.expected_version_required",
                "send the version you read",
            )],
        );
    };
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service
        .update_record(
            &object,
            &record,
            expected_version,
            &body,
            context(&request_id, &caller),
        )
        .await
    {
        Ok(updated) => {
            respond_records(
                &state,
                &caller,
                StatusCode::OK,
                one_record_json(&service, &object, &updated).await,
            )
            .await
        }
        Err(error) => error_response(error),
    }
}

pub async fn delete_record<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object, record)): Path<(Uuid, String, String)>,
    Extension(caller): Extension<Caller>,
    Extension(request_id): Extension<RequestId>,
    version: Result<Query<ExpectedVersion>, QueryRejection>,
) -> Response {
    let Ok(Query(version)) = version else {
        return invalid_query();
    };
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service
        .delete_record(
            &object,
            &record,
            version.expected_version,
            context(&request_id, &caller),
        )
        .await
    {
        Ok(deleted) => {
            respond_records(
                &state,
                &caller,
                StatusCode::OK,
                one_record_json(&service, &object, &deleted).await,
            )
            .await
        }
        Err(error) => error_response(error),
    }
}

pub async fn undelete_record<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object, record)): Path<(Uuid, String, String)>,
    Extension(caller): Extension<Caller>,
    Extension(request_id): Extension<RequestId>,
    version: Result<Query<ExpectedVersion>, QueryRejection>,
) -> Response {
    let Ok(Query(version)) = version else {
        return invalid_query();
    };
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service
        .undelete_record_with_lookups(
            &object,
            &record,
            version.expected_version,
            context(&request_id, &caller),
        )
        .await
    {
        Ok((restored, lookups)) => {
            let mut body = one_record_json(&service, &object, &restored).await;
            // What became of the lookups the deletion cleared on other
            // records (ADR 0035 G3), as counts only: the member may not be
            // able to read those records.
            if let Some(map) = body.as_object_mut() {
                map.insert(
                    "lookups_restored".into(),
                    json!({
                        "restored": lookups.restored,
                        "skipped": lookups.skipped_total(),
                        "skipped_by_reason": lookups.skipped,
                    }),
                );
            }
            respond_records(&state, &caller, StatusCode::OK, body).await
        }
        Err(error) => error_response(error),
    }
}

/// `POST .../records/{id}/archive?expected_version=`: archives a record
/// (ADR 0035 G1), an edit that needs edit access to it.
pub async fn archive_record<H: ObjectsHost>(
    state: State<H>,
    path: Path<(Uuid, String, String)>,
    caller: Extension<Caller>,
    request_id: Extension<RequestId>,
    version: Result<Query<ExpectedVersion>, QueryRejection>,
) -> Response {
    set_archived(state, path, caller, request_id, version, true).await
}

/// `POST .../records/{id}/unarchive?expected_version=`: brings an archived
/// record back to default lists.
pub async fn unarchive_record<H: ObjectsHost>(
    state: State<H>,
    path: Path<(Uuid, String, String)>,
    caller: Extension<Caller>,
    request_id: Extension<RequestId>,
    version: Result<Query<ExpectedVersion>, QueryRejection>,
) -> Response {
    set_archived(state, path, caller, request_id, version, false).await
}

async fn set_archived<H: ObjectsHost>(
    State(state): State<H>,
    Path((_workspace, object, record)): Path<(Uuid, String, String)>,
    Extension(caller): Extension<Caller>,
    Extension(request_id): Extension<RequestId>,
    version: Result<Query<ExpectedVersion>, QueryRejection>,
    archive: bool,
) -> Response {
    let Ok(Query(version)) = version else {
        return invalid_query();
    };
    let service = match service(&state, &caller).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    let context = context(&request_id, &caller);
    let result = if archive {
        service
            .archive_record(&object, &record, version.expected_version, context)
            .await
    } else {
        service
            .unarchive_record(&object, &record, version.expected_version, context)
            .await
    };
    match result {
        Ok(changed) => {
            respond_records(
                &state,
                &caller,
                StatusCode::OK,
                one_record_json(&service, &object, &changed).await,
            )
            .await
        }
        Err(error) => error_response(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every member reads the workspace settings, and synced devices are
    /// sent them: the answer holds the settings and nothing else, so a
    /// value only administrators may read cannot ride along.
    #[test]
    fn the_workspace_settings_answer_holds_only_the_settings() {
        let keys = |value: Value| -> std::collections::BTreeSet<String> {
            value
                .as_object()
                .map(|map| map.keys().cloned().collect())
                .unwrap_or_default()
        };
        let settings = platform_objects::WorkspaceSettings::default();
        let mut expected = keys(serde_json::to_value(&settings).expect("settings"));
        expected.insert("effective_time_zone".to_owned());
        assert_eq!(keys(workspace_settings_json(&settings)), expected);
    }

    #[test]
    fn the_settings_tag_is_their_version_compared_weakly() {
        let tag = settings_tag(3);
        assert_eq!(tag, "W/\"3\"");
        let asking = |values: &[&str]| {
            let mut headers = axum::http::HeaderMap::new();
            for value in values {
                headers.append(
                    axum::http::header::IF_NONE_MATCH,
                    value.parse().expect("header"),
                );
            }
            names_tag(&headers, &tag)
        };
        assert!(!asking(&[]), "a plain request is answered in full");
        assert!(asking(&["W/\"3\""]));
        assert!(asking(&["\"3\""]), "weak comparison");
        assert!(asking(&["W/\"1\", W/\"3\""]));
        assert!(asking(&["W/\"1\"", "W/\"3\""]));
        assert!(asking(&["*"]));
        assert!(!asking(&["W/\"2\""]));
        assert!(!asking(&["W/\"33\""]));
        assert!(!asking(&["3"]), "a tag is quoted");
    }

    #[test]
    fn list_queries_parse_filters_and_reject_unknown_keys() {
        let me = Uuid::from_u128(9);
        let request = list_request(
            Some("status=deleted&sort=updated_at&direction=desc&limit=5&search=apollo+one&owner=me&filter%5Bcustom%3Astatus%5D=Won"),
            me,
        )
        .expect("valid");
        assert_eq!(request.status, RecordStatus::Deleted);
        assert_eq!(request.sort, RecordSort::UpdatedAt);
        assert_eq!(request.direction, SortDirection::Desc);
        assert_eq!(request.limit, Some(5));
        assert_eq!(request.search.as_deref(), Some("apollo one"));
        assert_eq!(request.owner, Some(me));
        assert_eq!(
            request.filters,
            vec![("custom:status".to_owned(), "Won".to_owned())]
        );
        let sync = list_request(
            Some("status=any&sort=touched_at&touched_after=2026-10-11T20%3A04%3A19.26Z"),
            me,
        )
        .expect("sync query");
        assert_eq!(sync.status, RecordStatus::Any);
        assert_eq!(sync.sort, RecordSort::TouchedAt);
        assert_eq!(
            sync.touched_after.map(|time| time.to_rfc3339()),
            Some("2026-10-11T20:04:19.260+00:00".to_owned())
        );
        for (raw, status) in [
            ("status=active", RecordStatus::Active),
            ("status=archived", RecordStatus::Archived),
            ("status=all", RecordStatus::All),
            ("status=deleted", RecordStatus::Deleted),
            ("status=any", RecordStatus::Any),
        ] {
            assert_eq!(list_request(Some(raw), me).expect(raw).status, status);
        }
        for bad in [
            "touched_after=yesterday",
            "nope=1",
            "status=archive",
            "limit=x",
            "owner=someone",
            "filter[x",
        ] {
            assert!(list_request(Some(bad), me).is_none(), "{bad}");
        }
    }

    #[test]
    fn quick_actions_serialise_snake_case_with_the_target_by_api_name() {
        let now = chrono::Utc::now();
        let action = QuickAction {
            id: Uuid::nil(),
            object_id: Uuid::nil(),
            name: "add_contact".into(),
            label: "Add contact".into(),
            kind: platform_objects::QuickActionKind::Create,
            position: 2,
            target_object_id: Some(Uuid::from_u128(7)),
            target_object: Some("custom:contact".into()),
            target_field: Some("custom:account".into()),
            fields: vec!["name".into(), "custom:email".into()],
            presets: [("custom:role".to_owned(), json!("buyer"))]
                .into_iter()
                .collect(),
            offered_when: None,
            message: None,
            owner_plugin: None,
            confirm: false,
            version: 1,
            created_at: now,
            created_by: Some(Uuid::from_u128(1)),
            updated_at: now,
            updated_by: None,
        };
        let value = quick_action_json(&action);
        assert_eq!(value["kind"], "create");
        assert_eq!(value["target_object"], "custom:contact");
        assert_eq!(value["target_field"], "custom:account");
        assert_eq!(value["fields"], json!(["name", "custom:email"]));
        assert_eq!(value["presets"], json!({"custom:role": "buyer"}));
        assert_eq!(value["created_by"]["id"], json!(Uuid::from_u128(1)));
        assert!(value.get("id").is_none() && value.get("target_object_id").is_none());

        let body: CreateQuickAction = serde_json::from_value(json!({
            "name": "close", "label": "Close", "kind": "update",
            "fields": ["custom:close_date"], "presets": {"custom:stage": "closed"}
        }))
        .expect("create body");
        assert_eq!(body.kind, platform_objects::QuickActionKind::Update);
        assert_eq!(body.position, None);
        for bad in [
            json!({"name": "x", "label": "X", "kind": "delete", "fields": ["name"]}),
            json!({"name": "x", "label": "X", "kind": "update"}),
            json!({"name": "x", "label": "X", "kind": "update", "fields": ["name"], "extra": 1}),
        ] {
            assert!(
                serde_json::from_value::<CreateQuickAction>(bad.clone()).is_err(),
                "{bad}"
            );
        }
        for fixed in ["kind", "target_object", "target_field", "name"] {
            let mut change = json!({"expected_version": 1});
            change[fixed] = json!("x");
            assert!(
                serde_json::from_value::<UpdateQuickAction>(change).is_err(),
                "{fixed} cannot change"
            );
        }
    }

    #[test]
    fn records_serialise_standard_fields_then_custom_values() {
        let now = chrono::Utc::now();
        let record = Record {
            id: Uuid::nil(),
            object_id: Uuid::nil(),
            public_id: "000000000000001abc".into(),
            name: "Apollo".into(),
            notes: Some("Call back on Monday".into()),
            owner_id: Some(Uuid::from_u128(1)),
            record_type_id: None,
            values: [("custom:status".to_owned(), json!("Won"))]
                .into_iter()
                .collect(),
            version: 2,
            created_at: now,
            created_by: Some(Uuid::from_u128(1)),
            updated_at: now,
            updated_by: Some(Uuid::from_u128(2)),
            touched_at: now,
            archived_at: None,
            deleted_at: None,
            deleted_by: None,
        };
        let value = record_json("custom:project", &record, &BTreeMap::new());
        assert_eq!(value["object"], "custom:project");
        assert_eq!(value["owner"]["id"], json!(Uuid::from_u128(1)));
        assert_eq!(value["custom:status"], "Won");
        assert_eq!(value["is_deleted"], false);
        assert_eq!(value["notes"], "Call back on Monday");
        assert!(
            value.get("data").is_none(),
            "custom values are flat, not nested"
        );
        // Notes the engine hides, or a record without any, leave no key.
        let without = Record {
            notes: None,
            ..record
        };
        let value = record_json("custom:project", &without, &BTreeMap::new());
        assert!(value.get("notes").is_none());
    }

    #[test]
    fn value_checks_take_one_value_and_answer_phone_details() {
        let body: CheckValueBody =
            serde_json::from_value(json!({"value": "912 345 678"})).expect("body");
        assert_eq!(body.value, json!("912 345 678"));
        for bad in [json!({}), json!({"value": "1", "field": "x"}), json!("1")] {
            assert!(
                serde_json::from_value::<CheckValueBody>(bad.clone()).is_err(),
                "{bad}"
            );
        }
        let checked = platform_objects::CheckedValue {
            value: json!("+351 912 345 678"),
            phone: Some(platform_objects::CheckedPhone {
                kind: "mobile",
                country: Some("PT".into()),
            }),
        };
        assert_eq!(
            json!(checked),
            json!({"value": "+351 912 345 678", "phone": {"kind": "mobile", "country": "PT"}})
        );
        let plain = platform_objects::CheckedValue {
            value: json!("name@example.com"),
            phone: None,
        };
        assert_eq!(json!(plain), json!({"value": "name@example.com"}));
    }
}
