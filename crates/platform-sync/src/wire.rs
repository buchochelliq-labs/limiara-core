//! The workspace API's JSON as engine types. The shapes are those of
//! `crates/platform-objects-http/src/handlers.rs` (`record_json`, `object_json`, `field_json`,
//! `rule_json`, `quick_action_json`) and docs/api/objects.md.

use crate::transport::{ChangeEntry, ChangesPage};
use crate::SyncError;
use chrono::{DateTime, Utc};
use platform_objects::{
    AccessFlags, DeleteBehaviour, FieldType, Origin, PicklistOption, QuickActionKind,
    RemoteAssistantPolicy, RemoteAssistantSettings, RemoteField, RemoteObject, RemoteQuickAction,
    RemoteRecord, RemoteRollup, RemoteRule, RollupFunction, SharingModel, WorkspaceSettings,
};
use serde::Deserialize;
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use uuid::Uuid;

/// Keys of a record that are not field values: the standard fields of ADR
/// 0014, reference names and objects, and the caller's rights.
const RECORD_KEYS: [&str; 18] = [
    "id",
    "object",
    "name",
    "notes",
    "owner",
    "created_at",
    "created_by",
    "updated_at",
    "updated_by",
    "touched_at",
    "version",
    "archived_at",
    "is_deleted",
    "deleted_at",
    "deleted_by",
    "related",
    "related_objects",
    "access",
];

/// A record as the record API returns it.
pub fn remote_record(value: &Value) -> Result<RemoteRecord, SyncError> {
    let map = value
        .as_object()
        .ok_or_else(|| SyncError::protocol("a record is an object"))?;
    let values: Map<String, Value> = map
        .iter()
        .filter(|(key, _)| !RECORD_KEYS.contains(&key.as_str()))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    Ok(RemoteRecord {
        public_id: text(map, "id")?,
        name: text(map, "name")?,
        // Sent only while the object has notes turned on (ADR 0051 §4).
        notes: match map.get("notes") {
            None | Some(Value::Null) => None,
            Some(Value::String(notes)) => Some(notes.clone()),
            Some(_) => return Err(SyncError::protocol("`notes` is text")),
        },
        owner_id: user(map, "owner")?,
        values,
        version: map
            .get("version")
            .and_then(Value::as_i64)
            .ok_or_else(|| SyncError::protocol("a record has a version"))?,
        created_at: time(map, "created_at")?,
        created_by: user(map, "created_by")?,
        updated_at: time(map, "updated_at")?,
        updated_by: user(map, "updated_by")?,
        touched_at: time(map, "touched_at")?,
        archived_at: match map.get("archived_at") {
            None | Some(Value::Null) => None,
            Some(_) => Some(time(map, "archived_at")?),
        },
        deleted_at: match map.get("deleted_at") {
            None | Some(Value::Null) => None,
            Some(_) => Some(time(map, "deleted_at")?),
        },
        // An older server does not say who deleted a record (ADR 0056 §3).
        deleted_by: user(map, "deleted_by")?,
    })
}

fn text(map: &Map<String, Value>, key: &str) -> Result<String, SyncError> {
    map.get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| SyncError::protocol(format!("a record has `{key}`")))
}

fn time(map: &Map<String, Value>, key: &str) -> Result<DateTime<Utc>, SyncError> {
    map.get(key)
        .and_then(Value::as_str)
        .and_then(|value| DateTime::parse_from_rfc3339(value).ok())
        .map(|value| value.with_timezone(&Utc))
        .ok_or_else(|| SyncError::protocol(format!("`{key}` is an RFC 3339 time")))
}

/// A user reference, `{"id": …, "name": …}`, or null.
fn user(map: &Map<String, Value>, key: &str) -> Result<Option<Uuid>, SyncError> {
    match map.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(reference) => reference
            .get("id")
            .and_then(Value::as_str)
            .and_then(|id| Uuid::parse_str(id).ok())
            .map(Some)
            .ok_or_else(|| SyncError::protocol(format!("`{key}` is a user reference"))),
    }
}

fn notes_on() -> bool {
    true
}

#[derive(Deserialize)]
struct ObjectBody {
    api_name: String,
    label: String,
    plural_label: String,
    #[serde(default)]
    description: Option<String>,
    origin: Origin,
    #[serde(default)]
    owner_plugin: Option<String>,
    key_prefix: String,
    name_label: String,
    sharing_model: SharingModel,
    grant_hierarchy: bool,
    track_history: bool,
    searchable: bool,
    in_navigation: bool,
    /// Servers before ADR 0051 §4 send none: every object had no notes to
    /// hide.
    #[serde(default = "notes_on")]
    notes_enabled: bool,
    /// Servers before ADR 0037 send none.
    #[serde(default)]
    path_field: Option<String>,
    /// Servers before ADR 0041 §4's calendar fields send none.
    #[serde(default)]
    calendar_start: Option<String>,
    #[serde(default)]
    calendar_end: Option<String>,
    /// Servers before ADR 0035 G17 send none.
    #[serde(default)]
    name_from: Option<platform_objects::NameFrom>,
    /// Servers before ADR 0045 E4 send none.
    #[serde(default)]
    name_auto: Option<platform_objects::NameAuto>,
    /// Servers before ADR 0041 §8's device pins send none. Read leniently:
    /// a pin this device cannot read keeps nothing more, and never stops a
    /// sync.
    #[serde(default)]
    device_pin: Option<Value>,
    version: i64,
    #[serde(default)]
    access: Option<AccessFlags>,
    #[serde(default)]
    fields: Vec<FieldBody>,
}

#[derive(Deserialize)]
struct FieldBody {
    api_name: String,
    label: String,
    #[serde(default)]
    description: Option<String>,
    field_type: FieldType,
    origin: Origin,
    required: bool,
    unique: bool,
    indexed: bool,
    searchable: bool,
    track_history: bool,
    #[serde(default)]
    max_length: Option<i32>,
    #[serde(default)]
    scale: Option<i32>,
    #[serde(default)]
    options: Vec<PicklistOption>,
    #[serde(default)]
    default_value: Option<Value>,
    #[serde(default)]
    reference_object: Option<String>,
    #[serde(default)]
    reference_objects: Option<Vec<String>>,
    #[serde(default)]
    delete_behaviour: Option<DeleteBehaviour>,
    #[serde(default)]
    hierarchy: bool,
    #[serde(default)]
    shown_for: Option<platform_objects::ShownFor>,
    #[serde(default)]
    lookup_filter: Option<String>,
    #[serde(default)]
    read_permission: Option<String>,
    #[serde(default)]
    write_permission: Option<String>,
    /// Absent from servers before read-only fields (ADR 0035 slice 3).
    #[serde(default)]
    read_only: bool,
    #[serde(default)]
    formula: Option<String>,
    #[serde(default)]
    formula_type: Option<FieldType>,
    #[serde(default)]
    rollup: Option<RollupBody>,
    position: i32,
    version: i64,
}

#[derive(Deserialize)]
struct RollupBody {
    function: RollupFunction,
    object: String,
    relationship: String,
    #[serde(default)]
    field: Option<String>,
}

#[derive(Deserialize)]
struct RuleBody {
    name: String,
    #[serde(default)]
    description: Option<String>,
    condition: String,
    message: String,
    #[serde(default)]
    error_field: Option<String>,
    active: bool,
    version: i64,
}

#[derive(Deserialize)]
struct QuickActionBody {
    name: String,
    label: String,
    kind: QuickActionKind,
    position: i32,
    #[serde(default)]
    target_object: Option<String>,
    #[serde(default)]
    target_field: Option<String>,
    fields: Vec<String>,
    #[serde(default)]
    presets: BTreeMap<String, Value>,
    #[serde(default)]
    offered_when: Option<platform_objects::OfferedWhen>,
    #[serde(default)]
    plugin: Option<String>,
    #[serde(default)]
    confirm: bool,
    #[serde(default)]
    message: Option<platform_objects::ActionMessage>,
    version: i64,
}

/// A before-save automation as `GET /objects/{api_name}/before-save-automations`
/// lists it.
#[derive(Deserialize)]
struct AutomationBody {
    name: String,
    #[serde(default)]
    description: Option<String>,
    trigger: platform_objects::AutomationTrigger,
    #[serde(default)]
    condition: Option<String>,
    actions: Vec<platform_objects::AutomationAction>,
    version: i64,
}

/// The before-save automations the server lists for an object. One whose
/// shape this device cannot read is left to the server, which runs it on
/// push anyway.
pub fn remote_automations(
    listed: &[Value],
) -> Vec<platform_objects::replica_definitions::RemoteAutomation> {
    listed
        .iter()
        .filter_map(|automation| serde_json::from_value::<AutomationBody>(automation.clone()).ok())
        .map(
            |body| platform_objects::replica_definitions::RemoteAutomation {
                name: body.name,
                description: body.description,
                trigger: body.trigger,
                condition: body.condition,
                actions: body.actions,
                version: body.version,
            },
        )
        .collect()
}

/// An object as `GET /objects/{api_name}` describes it, with its rules
/// and quick actions when the server shows them.
pub fn remote_object(
    described: &Value,
    rules: Option<&[Value]>,
    quick_actions: Option<&[Value]>,
) -> Result<RemoteObject, SyncError> {
    let body: ObjectBody = serde_json::from_value(described.clone())
        .map_err(|error| SyncError::protocol(format!("an object description: {error}")))?;
    let rules = match rules {
        Some(rules) => Some(
            rules
                .iter()
                .map(|rule| {
                    serde_json::from_value::<RuleBody>(rule.clone())
                        .map(|rule| RemoteRule {
                            name: rule.name,
                            description: rule.description,
                            condition: rule.condition,
                            message: rule.message,
                            error_field: rule.error_field,
                            active: rule.active,
                            version: rule.version,
                        })
                        .map_err(|error| SyncError::protocol(format!("a validation rule: {error}")))
                })
                .collect::<Result<Vec<_>, _>>()?,
        ),
        None => None,
    };
    let quick_actions = match quick_actions {
        Some(actions) => Some(
            actions
                .iter()
                .map(|action| {
                    serde_json::from_value::<QuickActionBody>(action.clone())
                        .map(|action| RemoteQuickAction {
                            name: action.name,
                            label: action.label,
                            kind: action.kind,
                            position: action.position,
                            target_object: action.target_object,
                            target_field: action.target_field,
                            fields: action.fields,
                            presets: action.presets,
                            offered_when: action.offered_when,
                            owner_plugin: action.plugin,
                            confirm: action.confirm,
                            message: action.message,
                            version: action.version,
                        })
                        .map_err(|error| SyncError::protocol(format!("a quick action: {error}")))
                })
                .collect::<Result<Vec<_>, _>>()?,
        ),
        None => None,
    };
    Ok(RemoteObject {
        api_name: body.api_name,
        label: body.label,
        plural_label: body.plural_label,
        description: body.description,
        origin: body.origin,
        owner_plugin: body.owner_plugin,
        key_prefix: body.key_prefix,
        name_label: body.name_label,
        sharing_model: body.sharing_model,
        grant_hierarchy: body.grant_hierarchy,
        track_history: body.track_history,
        searchable: body.searchable,
        in_navigation: body.in_navigation,
        notes_enabled: body.notes_enabled,
        path_field: body.path_field,
        calendar_start: body.calendar_start,
        calendar_end: body.calendar_end,
        name_from: body.name_from,
        name_auto: body.name_auto,
        device_pin: body
            .device_pin
            .and_then(|pin| serde_json::from_value(pin).ok()),
        version: body.version,
        access: body.access.unwrap_or_default(),
        fields: body
            .fields
            .into_iter()
            .map(|field| RemoteField {
                api_name: field.api_name,
                label: field.label,
                description: field.description,
                field_type: field.field_type,
                origin: field.origin,
                required: field.required,
                unique: field.unique,
                indexed: field.indexed,
                searchable: field.searchable,
                track_history: field.track_history,
                max_length: field.max_length,
                scale: field.scale,
                options: field.options,
                default_value: field.default_value,
                reference_object: field.reference_object,
                reference_objects: field.reference_objects.unwrap_or_default(),
                delete_behaviour: field.delete_behaviour,
                hierarchy: field.hierarchy,
                shown_for: field.shown_for,
                lookup_filter: field.lookup_filter,
                read_permission: field.read_permission,
                write_permission: field.write_permission,
                read_only: field.read_only,
                formula: field.formula,
                formula_type: field.formula_type,
                rollup: field.rollup.map(|rollup| RemoteRollup {
                    function: rollup.function,
                    object: rollup.object,
                    relationship: rollup.relationship,
                    field: rollup.field,
                }),
                position: field.position,
                version: field.version,
            })
            .collect(),
        rules,
        quick_actions,
        automations: None,
        assistant: None,
    })
}

#[derive(Deserialize)]
struct AssistantPolicyBody {
    object: String,
    #[serde(default)]
    exposed: bool,
    #[serde(default)]
    writable: bool,
    #[serde(default)]
    indexable: bool,
    #[serde(default)]
    excluded_fields: Vec<String>,
    #[serde(default)]
    offered_actions: Vec<String>,
    #[serde(default)]
    version: i64,
}

#[derive(Deserialize)]
struct WorkspaceAssistantPolicyBody {
    #[serde(default)]
    enabled: bool,
    #[serde(default)]
    version: i64,
    #[serde(default)]
    objects: Vec<AssistantPolicyBody>,
}

/// The workspace's assistant policy as `GET /objects/assistant-policy`
/// lists it (ADR 0034 §4): the switch, and each object's policy by API name.
pub fn assistant_policy(
    body: &Value,
) -> Result<
    (
        RemoteAssistantSettings,
        BTreeMap<String, RemoteAssistantPolicy>,
    ),
    SyncError,
> {
    let body: WorkspaceAssistantPolicyBody = serde_json::from_value(body.clone())
        .map_err(|error| SyncError::protocol(format!("an assistant policy: {error}")))?;
    let objects = body
        .objects
        .into_iter()
        .map(|policy| {
            (
                policy.object,
                RemoteAssistantPolicy {
                    exposed: policy.exposed,
                    writable: policy.writable,
                    indexable: policy.indexable,
                    excluded_fields: policy.excluded_fields,
                    offered_actions: policy.offered_actions,
                    version: policy.version,
                },
            )
        })
        .collect();
    Ok((
        RemoteAssistantSettings {
            enabled: body.enabled,
            version: body.version,
        },
        objects,
    ))
}

/// The workspace's settings as `GET /objects/workspace-settings` renders
/// them, each by its own name: a setting the server leaves out, as an
/// older one does, keeps its default. `updated_by` is a user reference.
pub fn workspace_settings(body: &Value) -> Result<WorkspaceSettings, SyncError> {
    let mut map = body
        .as_object()
        .cloned()
        .ok_or_else(|| SyncError::protocol("workspace settings are an object"))?;
    let updated_by = user(&map, "updated_by")?;
    map.remove("updated_by");
    let mut settings: WorkspaceSettings = serde_json::from_value(Value::Object(map))
        .map_err(|error| SyncError::protocol(format!("workspace settings: {error}")))?;
    settings.updated_by = updated_by;
    Ok(settings)
}

#[derive(Deserialize)]
struct ChangesBody {
    data: Vec<EntryBody>,
    next_after: i64,
    head: i64,
    metadata_version: i64,
    #[serde(default)]
    purges: i64,
    #[serde(default)]
    access_version: Option<Value>,
}

/// The longest access version a device keeps.
const ACCESS_VERSION_MAX: usize = 128;

/// The member's access version as a change page or a `metadata` event
/// carries it. It is opaque to the device, which only compares it with the
/// one before. One that is missing, empty, over-long or not text counts as
/// not sent, as from a server older than the field, so it stops no sync.
pub fn access_version(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty() && text.len() <= ACCESS_VERSION_MAX)
        .map(str::to_owned)
}

#[derive(Deserialize)]
struct EntryBody {
    position: i64,
    object: String,
    record: String,
    kind: String,
}

/// One change entry, as a page or a stream event carries it.
pub fn change_entry(value: &Value) -> Result<ChangeEntry, SyncError> {
    let entry: EntryBody = serde_json::from_value(value.clone())
        .map_err(|error| SyncError::protocol(format!("a change: {error}")))?;
    Ok(ChangeEntry {
        position: entry.position,
        object: entry.object,
        record: entry.record,
        kind: entry.kind,
    })
}

/// A page of `GET /objects/changes`.
pub fn changes_page(value: &Value) -> Result<ChangesPage, SyncError> {
    let body: ChangesBody = serde_json::from_value(value.clone())
        .map_err(|error| SyncError::protocol(format!("a change page: {error}")))?;
    Ok(ChangesPage {
        entries: body
            .data
            .into_iter()
            .map(|entry| ChangeEntry {
                position: entry.position,
                object: entry.object,
                record: entry.record,
                kind: entry.kind,
            })
            .collect(),
        next_after: body.next_after,
        head: body.head,
        metadata_version: body.metadata_version,
        purges: body.purges,
        access_version: access_version(body.access_version.as_ref()),
    })
}

/// The stable `code` of a problem body, or the HTTP reason when it has none.
pub fn problem_code(body: &Value) -> String {
    body.get("code")
        .and_then(Value::as_str)
        .unwrap_or("platform.unexpected")
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn records_split_standard_fields_from_values() {
        let record = remote_record(&json!({
            "id": "a0B000000000001AAA",
            "object": "custom:account",
            "name": "Acme",
            "notes": "Gate code 4512.\nAsk for Rita.",
            "owner": {"id": "0190a6f2-27f8-7c55-a2a9-8e6a1e0f4b10", "name": null},
            "created_at": "2026-11-01T10:00:00Z",
            "created_by": null,
            "updated_at": "2026-11-01T10:00:00Z",
            "updated_by": {"id": "0190a6f2-27f8-7c55-a2a9-8e6a1e0f4b10", "name": null},
            "touched_at": "2026-11-01T10:00:00Z",
            "version": 3,
            "archived_at": null,
            "is_deleted": true,
            "deleted_at": "2026-11-01T11:00:00Z",
            "deleted_by": {"id": "0190a6f2-27f8-7c55-a2a9-8e6a1e0f4b11", "name": "Ben"},
            "custom:tier": "gold",
            "custom:parent": "a0B000000000002AAA",
            "related": {"a0B000000000002AAA": "Parent"},
            "access": {"read": true}
        }))
        .expect("record");
        assert_eq!(record.public_id, "a0B000000000001AAA");
        assert_eq!(record.version, 3);
        assert!(record.owner_id.is_some() && record.created_by.is_none());
        assert!(record.deleted_at.is_some());
        assert_eq!(
            record.deleted_by.map(|id| id.to_string()).as_deref(),
            Some("0190a6f2-27f8-7c55-a2a9-8e6a1e0f4b11")
        );
        assert!(record.archived_at.is_none());
        assert_eq!(
            record.notes.as_deref(),
            Some("Gate code 4512.\nAsk for Rita.")
        );
        let archived = remote_record(&json!({
            "id": "a0B000000000003AAA", "name": "Old", "owner": null,
            "created_at": "2026-11-01T10:00:00Z", "created_by": null,
            "updated_at": "2026-11-02T10:00:00Z", "updated_by": null,
            "touched_at": "2026-11-02T10:00:00Z", "version": 2,
            "archived_at": "2026-11-02T10:00:00Z", "is_deleted": false, "deleted_at": null
        }))
        .expect("archived record");
        assert_eq!(
            archived.archived_at.map(|at| at.to_rfc3339()),
            Some("2026-11-02T10:00:00+00:00".to_owned())
        );
        // An older server does not say who deleted a record.
        assert_eq!(archived.deleted_by, None);
        // A record of an object with notes turned off comes without them.
        assert_eq!(archived.notes, None);
        assert_eq!(
            record.values.keys().collect::<Vec<_>>(),
            vec!["custom:parent", "custom:tier"]
        );
        let mut bad = json!({
            "id": "a0B000000000003AAA", "name": "Old", "notes": 3, "owner": null,
            "created_at": "2026-11-01T10:00:00Z", "created_by": null,
            "updated_at": "2026-11-02T10:00:00Z", "updated_by": null,
            "touched_at": "2026-11-02T10:00:00Z", "version": 2
        });
        assert!(remote_record(&bad).is_err(), "notes are text");
        bad["notes"] = json!(null);
        assert_eq!(remote_record(&bad).expect("null notes").notes, None);
    }

    #[test]
    fn quick_actions_travel_with_their_object() {
        let described = json!({
            "api_name": "custom:account",
            "label": "Account",
            "plural_label": "Accounts",
            "origin": "workspace",
            "key_prefix": "a0B",
            "name_label": "Account name",
            "sharing_model": "read_write",
            "grant_hierarchy": true,
            "track_history": false,
            "searchable": true,
            "in_navigation": true,
            "version": 1,
            "fields": []
        });
        let action = json!({
            "name": "add_contact",
            "label": "Add contact",
            "kind": "create",
            "position": 0,
            "target_object": "custom:contact",
            "target_field": "custom:employer",
            "fields": ["name"],
            "presets": {"custom:tier": "gold"},
            "version": 2,
            "created_at": "2026-11-01T10:00:00Z",
            "created_by": null,
            "updated_at": "2026-11-01T10:00:00Z",
            "updated_by": null
        });
        let object =
            remote_object(&described, None, Some(std::slice::from_ref(&action))).expect("object");
        let actions = object.quick_actions.expect("actions");
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].kind, QuickActionKind::Create);
        assert_eq!(actions[0].target_field.as_deref(), Some("custom:employer"));
        assert_eq!(actions[0].presets.get("custom:tier"), Some(&json!("gold")));
        assert!(remote_object(&described, None, None)
            .expect("object")
            .quick_actions
            .is_none());
        assert!(matches!(
            remote_object(&described, None, Some(&[json!({"name": "x"})])),
            Err(SyncError::Protocol(_))
        ));
    }

    #[test]
    fn an_action_that_confirms_and_prepares_a_message_reaches_the_device_whole() {
        let described = json!({
            "api_name": "platform.fieldservice:visit",
            "label": "Visit",
            "plural_label": "Visits",
            "origin": "plugin",
            "key_prefix": "vis",
            "name_label": "Title",
            "sharing_model": "private",
            "grant_hierarchy": true,
            "track_history": true,
            "searchable": true,
            "in_navigation": true,
            "version": 1,
            "fields": []
        });
        // Presets only, with a message, a declaring plugin and confirm.
        let both = json!({
            "name": "on_my_way",
            "label": "On my way",
            "kind": "update",
            "position": 0,
            "fields": [],
            "presets": {"platform.fieldservice:status": "on_the_way"},
            "plugin": "platform.fieldservice",
            "confirm": true,
            "message": {
                "to": ["platform.fieldservice:job.platform.fieldservice:client_phone"],
                "defaults": {"en": "On the way"},
                "body": "Coming"
            },
            "version": 3
        });
        // As a server from before either answers: none of the three.
        let neither = json!({
            "name": "start",
            "label": "Start",
            "kind": "update",
            "position": 1,
            "fields": [],
            "presets": {"platform.fieldservice:status": "in_progress"},
            "version": 1
        });
        let object = remote_object(&described, None, Some(&[both, neither])).expect("object");
        let actions = object.quick_actions.expect("actions");
        assert!(actions[0].confirm);
        assert_eq!(
            actions[0].owner_plugin.as_deref(),
            Some("platform.fieldservice")
        );
        let message = actions[0].message.as_ref().expect("the message");
        assert_eq!(message.body.as_deref(), Some("Coming"));
        assert_eq!(
            message.defaults.get("en").map(String::as_str),
            Some("On the way")
        );
        assert!(actions[0].fields.is_empty());
        assert!(!actions[1].confirm);
        assert_eq!(actions[1].owner_plugin, None);
        assert!(actions[1].message.is_none());
    }

    #[test]
    fn paths_and_option_outcomes_reach_the_device() {
        let mut described = json!({
            "api_name": "custom:deal",
            "label": "Deal",
            "plural_label": "Deals",
            "origin": "workspace",
            "key_prefix": "a0D",
            "name_label": "Deal name",
            "sharing_model": "read_write",
            "grant_hierarchy": true,
            "track_history": false,
            "searchable": true,
            "in_navigation": true,
            "path_field": "custom:stage",
            "calendar_start": "custom:starts",
            "calendar_end": "custom:ends",
            "notes_enabled": false,
            "version": 1,
            "fields": [{
                "api_name": "custom:stage",
                "label": "Stage",
                "field_type": "picklist",
                "origin": "workspace",
                "required": false,
                "unique": false,
                "indexed": true,
                "searchable": false,
                "track_history": false,
                "options": [
                    {"value": "open", "label": "Open", "weight": 20},
                    {"value": "won", "label": "Won", "outcome": "positive", "weight": 100}
                ],
                "position": 0,
                "version": 1
            }]
        });
        let object = remote_object(&described, None, None).expect("object");
        assert_eq!(object.path_field.as_deref(), Some("custom:stage"));
        assert_eq!(object.calendar_start.as_deref(), Some("custom:starts"));
        assert_eq!(object.calendar_end.as_deref(), Some("custom:ends"));
        assert!(!object.notes_enabled);
        let options = &object.fields[0].options;
        assert_eq!(options[0].outcome, platform_objects::OptionOutcome::Open);
        assert_eq!(options[0].weight, Some(20));
        assert_eq!(
            options[1].outcome,
            platform_objects::OptionOutcome::Positive
        );
        // A server from before ADR 0037 sends neither, one from before the
        // calendar fields sends no schedule, and one from before notes
        // means them on.
        if let Some(map) = described.as_object_mut() {
            map.remove("path_field");
            map.remove("calendar_start");
            map.remove("calendar_end");
            map.remove("notes_enabled");
        }
        let older = remote_object(&described, None, None).expect("object");
        assert_eq!(older.path_field, None);
        assert_eq!((older.calendar_start, older.calendar_end), (None, None));
        assert!(older.notes_enabled);
    }

    #[test]
    fn composed_names_reach_the_device() {
        let mut described = json!({
            "api_name": "custom:person",
            "label": "Person",
            "plural_label": "People",
            "origin": "workspace",
            "key_prefix": "a0P",
            "name_label": "Name",
            "sharing_model": "read_write",
            "grant_hierarchy": true,
            "track_history": false,
            "searchable": true,
            "in_navigation": true,
            "name_from": {"fields": ["custom:first", "custom:last"], "separator": " "},
            "version": 1,
            "fields": []
        });
        let object = remote_object(&described, None, None).expect("object");
        assert_eq!(
            object.name_from,
            Some(platform_objects::NameFrom {
                fields: vec!["custom:first".into(), "custom:last".into()],
                separator: " ".into(),
            })
        );
        // A server from before ADR 0035 G17 sends none.
        if let Some(map) = described.as_object_mut() {
            map.remove("name_from");
        }
        assert_eq!(
            remote_object(&described, None, None)
                .expect("object")
                .name_from,
            None
        );
    }

    #[test]
    fn an_access_version_is_kept_as_sent_or_counts_as_not_sent() {
        let page = |extra: Value| {
            let mut body = json!({"data": [], "next_after": 0, "head": 0, "metadata_version": 1});
            if let Some(extra) = extra.as_object() {
                for (key, value) in extra {
                    body[key] = value.clone();
                }
            }
            changes_page(&body).expect("page").access_version
        };
        assert_eq!(
            page(json!({"access_version": "0f3a"})).as_deref(),
            Some("0f3a")
        );
        // A server older than the field, and values no device keeps.
        assert_eq!(page(json!({})), None);
        assert_eq!(page(json!({"access_version": null})), None);
        assert_eq!(page(json!({"access_version": ""})), None);
        assert_eq!(page(json!({"access_version": 7})), None);
        assert_eq!(page(json!({"access_version": "x".repeat(129)})), None);
        assert!(page(json!({"access_version": "x".repeat(128)})).is_some());
    }

    #[test]
    fn malformed_records_are_protocol_errors() {
        assert!(matches!(
            remote_record(&json!({"id": "x", "name": "y"})),
            Err(SyncError::Protocol(_))
        ));
        assert!(matches!(
            remote_record(&json!([])),
            Err(SyncError::Protocol(_))
        ));
    }

    #[test]
    fn workspace_settings_are_read_by_name_and_missing_ones_keep_their_default() {
        let settings = workspace_settings(&json!({
            "time_zone": "Europe/Lisbon",
            "default_theme": "platform.themes:tuga",
            "address_lookup": {"ios": false, "web": true},
            "effective_time_zone": "Europe/Lisbon",
            "version": 4,
            "updated_at": "2026-11-01T10:00:00Z",
            "updated_by": {"id": "0190a6f2-27f8-7c55-a2a9-8e6a1e0f4b10", "name": "Ada"},
            "a_setting_this_device_does_not_know": true
        }))
        .expect("settings");
        assert_eq!(settings.time_zone.as_deref(), Some("Europe/Lisbon"));
        assert_eq!(
            settings.default_theme.as_deref(),
            Some("platform.themes:tuga")
        );
        assert_eq!(settings.address_lookup.ios, Some(false));
        assert_eq!(settings.address_lookup.android, None);
        assert!(!settings.address_lookup.on("ios"));
        assert!(settings.address_lookup.on("android"));
        assert_eq!(settings.version, 4);
        assert_eq!(
            settings.updated_by.map(|id| id.to_string()).as_deref(),
            Some("0190a6f2-27f8-7c55-a2a9-8e6a1e0f4b10")
        );

        // An older server that sends fewer settings: the rest keep their
        // defaults.
        let older = workspace_settings(&json!({
            "time_zone": null, "version": 0, "updated_at": null, "updated_by": null
        }))
        .expect("older settings");
        assert_eq!(older, WorkspaceSettings::default());
        assert!(matches!(
            workspace_settings(&json!(["Europe/Lisbon"])),
            Err(SyncError::Protocol(_))
        ));
        assert!(matches!(
            workspace_settings(&json!({"version": "four"})),
            Err(SyncError::Protocol(_))
        ));
    }
}
