//! The PostgreSQL object store: kernel tables under forced row-level
//! security, written in the engine's own execution context.

use super::{BinEntry, BinMaster, BinRecord, ObjectStore, ObjectTx};
use crate::query::bin::{self, BinPlan, BinScope};
use crate::query::limits;
use crate::query::plan::{AggregatePlan, Cell, CellKind, Param, RecordPlan};
use crate::query::sql::{self, Dialect, Rendered};
use crate::translations::{LabelBook, MetadataTranslation, Spoken};
use crate::values::name_key;
use crate::{
    AccessFlags, ActivityKind, ChangeKind, DefinitionStatus, DeleteBehaviour, FieldDefinition,
    FieldType, GranteeKind, HistoryEntry, HistoryKind, IndexValue, ObjectDefinition, ObjectError,
    Origin, PicklistOption, Record, RecordActivity, RecordChange, RecordIndex, RecordQuery,
    RecordShare, RecordSort, RolePermission, Rollup, RollupFunction, RollupQuery, ShareAccess,
    SharingModel, SortDirection, ValidationRule, ENGINE_CONTEXT,
};
use crate::{
    MutationSource, RemoteVersion, ReplicaAppearance, ReplicaDirectory, ReplicaLease, SyncPositions,
};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use platform_audit::AuditEvent;
use platform_db::{begin_plugin_tx, DbError};
use platform_events::EventEnvelope;
use plugin_contract::languages::Language;
use serde_json::Value;
use sqlx::postgres::PgRow;
use sqlx::{PgPool, Postgres, QueryBuilder, Row, Transaction};
use std::collections::HashMap;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use uuid::Uuid;

/// [`ObjectTx::held_in_bin`] for workspace `$1`, by the function
/// `platform_due_recycle_bin_purges` leaves records out with (migration
/// 0081). Every step from a record to those it is tied to looks up one end
/// in an index: `record_references_record_idx` or
/// `record_references_target_idx`.
const HELD_IN_BIN: &str = "SELECT held FROM platform_records_held_in_bin($1) AS held";

/// [`ObjectTx::bin_ties`] for the ids `$2` (migration 0081).
const BIN_TIES: &str = "SELECT record_id, other_id, hidden FROM platform_recycle_bin_ties($1, $2)";
const BIN_DETAILS: &str =
    "SELECT detail_id, master_id, master_deleted_at FROM platform_recycle_bin_details($1, $2)";
/// [`ObjectTx::bin_contents`] of workspace `$1` before `$2`. What is held is
/// looked for only while something is out of service.
const BIN_CONTENTS: &str = "\
     WITH held (id) AS MATERIALIZED ( \
       SELECT h.id FROM platform_records_held_in_bin($1) AS h (id) \
       WHERE EXISTS (SELECT 1 FROM object_definitions WHERE tenant_id = $1 AND suspended)) \
       SELECT r.id, r.version, r.id IN (SELECT held.id FROM held), o.status = 'active', \
         r.deleted_with IS NOT NULL AND EXISTS (SELECT 1 FROM records m \
           JOIN object_definitions mo ON mo.tenant_id = $1 AND mo.id = m.object_id \
             AND mo.status = 'active' \
           WHERE m.tenant_id = $1 AND m.id = r.deleted_with AND m.deleted_at IS NOT NULL) \
       FROM records r JOIN object_definitions o ON o.tenant_id = $1 AND o.id = r.object_id \
       WHERE r.tenant_id = $1 AND r.deleted_at IS NOT NULL AND r.deleted_at < $2";

/// The reads of deleting for good, for the tests of how PostgreSQL runs
/// them.
#[doc(hidden)]
pub fn bin_removal_reads() -> [&'static str; 2] {
    [BIN_CONTENTS, BIN_DETAILS]
}

/// The recycle bin's reads that follow ties between records, for the tests
/// of how PostgreSQL runs them.
#[doc(hidden)]
pub fn recycle_bin_reads() -> [&'static str; 2] {
    [HELD_IN_BIN, BIN_TIES]
}

#[derive(Clone)]
pub struct PostgresObjectStore {
    pool: PgPool,
}

impl PostgresObjectStore {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl ObjectStore for PostgresObjectStore {
    async fn begin(&self, tenant_id: Uuid) -> Result<Box<dyn ObjectTx>, ObjectError> {
        let tx = begin_plugin_tx(&self.pool, tenant_id, ENGINE_CONTEXT)
            .await
            .map_err(|DbError::Sqlx(error)| ObjectError::Database(error))?;
        Ok(Box::new(PostgresObjectTx {
            tx,
            tenant_id,
            spoken: Spoken::Source,
        }))
    }
}

/// One active field of a workspace's object, read through the caller's own
/// transaction, which must already be in the workspace (`app.tenant_id`).
/// It only reads, so a plugin's consumer can call it in its own transaction
/// and execution context: it needs no connection of its own and never acts
/// as the engine.
pub async fn field_in_transaction(
    connection: &mut sqlx::PgConnection,
    tenant_id: Uuid,
    object: &str,
    field: &str,
) -> Result<Option<FieldDefinition>, ObjectError> {
    let row = sqlx::query(&format!(
        "SELECT {FIELD_COLUMNS} {FIELD_FROM} \
         JOIN object_definitions o ON o.tenant_id = f.tenant_id AND o.id = f.object_id \
         WHERE f.tenant_id = $1 AND o.api_name = $2 AND f.api_name = $3 \
           AND f.status = 'active' AND NOT f.suspended"
    ))
    .bind(tenant_id)
    .bind(object)
    .bind(field)
    .fetch_optional(connection)
    .await?;
    row.as_ref().map(field_from_row).transpose()
}

struct PostgresObjectTx {
    tx: Transaction<'static, Postgres>,
    tenant_id: Uuid,
    /// The language labels are given in.
    spoken: Spoken,
}

const TRANSLATION_COLUMNS: &str =
    "kind, target, key, language, plugin_id, plugin_version, source_text, text";

fn translation_from_row(row: &PgRow) -> Result<MetadataTranslation, ObjectError> {
    Ok(MetadataTranslation {
        kind: row.try_get("kind")?,
        target: row.try_get("target")?,
        key: row.try_get("key")?,
        language: row.try_get("language")?,
        plugin_id: row.try_get("plugin_id")?,
        plugin_version: row.try_get("plugin_version")?,
        source_text: row.try_get("source_text")?,
        text: row.try_get("text")?,
    })
}

impl PostgresObjectTx {
    /// The labels in the language this transaction speaks, read once; `None`
    /// while it gives them as they are stored.
    async fn labels(&mut self) -> Result<Option<Arc<LabelBook>>, ObjectError> {
        let language = match &self.spoken {
            Spoken::Source => return Ok(None),
            Spoken::Read(book) => return Ok(Some(book.clone())),
            Spoken::Language(language) => *language,
        };
        let mut rows = Vec::new();
        for tag in language.chain() {
            let found = sqlx::query(&format!(
                "SELECT {TRANSLATION_COLUMNS} FROM metadata_translations \
                 WHERE tenant_id = $1 AND language = $2 AND source = 'plugin'"
            ))
            .bind(self.tenant_id)
            .bind(*tag)
            .fetch_all(&mut *self.tx)
            .await?;
            for row in &found {
                rows.push(translation_from_row(row)?);
            }
        }
        let mut objects = HashMap::new();
        if !rows.is_empty() {
            for row in
                &sqlx::query("SELECT id, api_name FROM object_definitions WHERE tenant_id = $1")
                    .bind(self.tenant_id)
                    .fetch_all(&mut *self.tx)
                    .await?
            {
                objects.insert(row.try_get("id")?, row.try_get("api_name")?);
            }
        }
        let book = Arc::new(LabelBook::new(language, rows, objects));
        self.spoken = Spoken::Read(book.clone());
        Ok(Some(book))
    }

    /// `definitions` with their labels in the language spoken.
    async fn spoken<T>(
        &mut self,
        mut definitions: Vec<T>,
        say: fn(&LabelBook, &mut T),
    ) -> Result<Vec<T>, ObjectError> {
        if let Some(book) = Box::pin(self.labels()).await? {
            for definition in &mut definitions {
                say(&book, definition);
            }
        }
        Ok(definitions)
    }

    /// Replaces a related-to field's allowlist rows with its current list;
    /// other fields keep none.
    async fn write_reference_objects(
        &mut self,
        field: &FieldDefinition,
    ) -> Result<(), ObjectError> {
        if field.field_type != FieldType::RelatedTo {
            return Ok(());
        }
        sqlx::query("DELETE FROM field_reference_objects WHERE tenant_id = $1 AND field_id = $2")
            .bind(self.tenant_id)
            .bind(field.id)
            .execute(&mut *self.tx)
            .await?;
        for (position, object_id) in field.reference_object_ids.iter().enumerate() {
            sqlx::query(
                "INSERT INTO field_reference_objects (tenant_id, field_id, object_id, position) \
                 VALUES ($1, $2, $3, $4)",
            )
            .bind(self.tenant_id)
            .bind(field.id)
            .bind(object_id)
            .bind(i32::try_from(position).map_err(|_| ObjectError::Invariant)?)
            .execute(&mut *self.tx)
            .await?;
        }
        Ok(())
    }

    /// Runs a rendered query under the query statement timeout (ADR 0019
    /// §5), or the session's own timeout when that is shorter. It lasts for
    /// the rest of the transaction, which only reads once a query runs.
    async fn run_query(&mut self, rendered: &Rendered) -> Result<Vec<PgRow>, ObjectError> {
        sqlx::query(
            "SELECT set_config('statement_timeout', \
             LEAST(NULLIF(setting::bigint, 0), $1)::text, true) \
             FROM pg_settings WHERE name = 'statement_timeout'",
        )
        .bind(i64::from(limits::STATEMENT_TIMEOUT_MS))
        .execute(&mut *self.tx)
        .await?;
        let mut query = sqlx::query(&rendered.sql);
        for param in &rendered.params {
            query = match param {
                Param::Text(text) => query.bind(text.clone()),
                Param::Number(number) => query.bind(*number),
                Param::Int(number) => query.bind(*number),
                Param::Time(time) => query.bind(*time),
                Param::Uuid(id) => query.bind(*id),
            };
        }
        query.fetch_all(&mut *self.tx).await.map_err(|error| {
            let cancelled = error
                .as_database_error()
                .and_then(|error| error.code())
                .is_some_and(|code| code == "57014");
            if cancelled {
                ObjectError::Conflict("query.timeout")
            } else {
                ObjectError::Database(error)
            }
        })
    }
}

/// An object's composed name (ADR 0035 G17), stored as JSON.
fn shown_for(value: Option<Value>) -> Result<Option<crate::ShownFor>, ObjectError> {
    value
        .map(|value| serde_json::from_value(value).map_err(|_| ObjectError::Invariant))
        .transpose()
}

fn shown_for_json(field: &FieldDefinition) -> Option<Value> {
    field
        .shown_for
        .as_ref()
        .and_then(|shown_for| serde_json::to_value(shown_for).ok())
}

fn name_from(value: Option<Value>) -> Result<Option<crate::NameFrom>, ObjectError> {
    value
        .map(|value| serde_json::from_value(value).map_err(|_| ObjectError::Invariant))
        .transpose()
}

fn name_from_json(object: &ObjectDefinition) -> Option<Value> {
    object
        .name_from
        .as_ref()
        .and_then(|name_from| serde_json::to_value(name_from).ok())
}

/// An object's auto-numbered name (ADR 0045 E4), stored as JSON.
fn name_auto(value: Option<Value>) -> Result<Option<crate::NameAuto>, ObjectError> {
    value
        .map(|value| serde_json::from_value(value).map_err(|_| ObjectError::Invariant))
        .transpose()
}

/// An object's device pin (ADR 0041 §8), stored as JSON.
fn device_pin(value: Option<Value>) -> Result<Option<crate::DevicePin>, ObjectError> {
    value
        .map(|value| serde_json::from_value(value).map_err(|_| ObjectError::Invariant))
        .transpose()
}

fn device_pin_json(object: &ObjectDefinition) -> Option<Value> {
    object
        .device_pin
        .as_ref()
        .and_then(|pin| serde_json::to_value(pin).ok())
}

fn name_auto_json(object: &ObjectDefinition) -> Option<Value> {
    object
        .name_auto
        .as_ref()
        .and_then(|name_auto| serde_json::to_value(name_auto).ok())
}

const OBJECT_COLUMNS: &str =
    "id, api_name, label, plural_label, description, origin, owner_plugin, \
     key_prefix, name_label, sharing_model, searchable, in_navigation, status, version, \
     created_at, created_by, updated_at, updated_by, grant_hierarchy, track_history, suspended, \
     path_field, dormant, name_from, resource, name_auto, calendar_start, calendar_end, notes_enabled, device_pin";
const FIELD_COLUMNS: &str = "f.id, f.object_id, f.api_name, f.label, f.description, f.field_type, \
     f.origin, f.required, f.unique_value, f.indexed, f.searchable, f.max_length, f.scale, \
     f.options, f.default_value, f.reference_object_id, r.api_name AS reference_api, \
     f.delete_behaviour, f.hierarchy, f.shown_for, f.extensible, f.position, f.status, f.version, f.created_at, f.created_by, \
     f.updated_at, f.updated_by, f.track_history, f.formula, f.formula_type, f.lookup_filter, f.read_permission, f.write_permission, f.governance, f.read_only, f.plugin_settings, \
     f.rollup_function, f.rollup_relationship_id, f.rollup_field_id, \
     ro.api_name AS rollup_object, rr.api_name AS rollup_relationship, rf.api_name AS rollup_field, \
     (SELECT coalesce(jsonb_agg(jsonb_build_array(fa.object_id, oa.api_name) ORDER BY fa.position), \
        '[]'::jsonb) FROM field_reference_objects fa \
        JOIN object_definitions oa ON oa.tenant_id = fa.tenant_id AND oa.id = fa.object_id \
        WHERE fa.tenant_id = f.tenant_id AND fa.field_id = f.id) AS reference_objects";
const FIELD_FROM: &str = "FROM field_definitions f LEFT JOIN object_definitions r \
     ON r.tenant_id = f.tenant_id AND r.id = f.reference_object_id \
     LEFT JOIN field_definitions rr ON rr.tenant_id = f.tenant_id AND rr.id = f.rollup_relationship_id \
     LEFT JOIN object_definitions ro ON ro.tenant_id = rr.tenant_id AND ro.id = rr.object_id \
     LEFT JOIN field_definitions rf ON rf.tenant_id = f.tenant_id AND rf.id = f.rollup_field_id";
const RECORD_COLUMNS: &str =
    "r.id, r.object_id, r.public_id, r.name, r.owner_id, r.record_type_id, \
     r.data, r.version, r.created_at, r.created_by, r.updated_at, r.updated_by, r.touched_at, \
     r.archived_at, r.deleted_at, r.notes, r.deleted_by";

fn parse<T>(value: Option<T>) -> Result<T, ObjectError> {
    value.ok_or(ObjectError::Invariant)
}

fn object_from_row(row: &PgRow) -> Result<ObjectDefinition, ObjectError> {
    Ok(ObjectDefinition {
        id: row.try_get("id")?,
        api_name: row.try_get("api_name")?,
        label: row.try_get("label")?,
        plural_label: row.try_get("plural_label")?,
        description: row.try_get("description")?,
        origin: parse(Origin::parse(row.try_get("origin")?))?,
        owner_plugin: row.try_get("owner_plugin")?,
        key_prefix: row.try_get("key_prefix")?,
        name_label: row.try_get("name_label")?,
        sharing_model: parse(SharingModel::parse(row.try_get("sharing_model")?))?,
        grant_hierarchy: row.try_get("grant_hierarchy")?,
        track_history: row.try_get("track_history")?,
        searchable: row.try_get("searchable")?,
        in_navigation: row.try_get("in_navigation")?,
        path_field: row.try_get("path_field")?,
        calendar_start: row.try_get("calendar_start")?,
        calendar_end: row.try_get("calendar_end")?,
        notes_enabled: row.try_get("notes_enabled")?,
        name_from: name_from(row.try_get("name_from")?)?,
        name_auto: name_auto(row.try_get("name_auto")?)?,
        device_pin: device_pin(row.try_get("device_pin")?)?,
        dormant: row.try_get("dormant")?,
        resource: row.try_get("resource")?,
        suspended_fields: Default::default(),
        status: parse(DefinitionStatus::parse(row.try_get("status")?))?,
        suspended: row.try_get("suspended")?,
        version: row.try_get("version")?,
        created_at: row.try_get("created_at")?,
        created_by: row.try_get("created_by")?,
        updated_at: row.try_get("updated_at")?,
        updated_by: row.try_get("updated_by")?,
        fields: Vec::new(),
    })
}

const REPORT_COLUMNS: &str = "id, name, description, query, chart, label_column, value_column, \
     visibility, owner_id, version, created_at, created_by, updated_at, updated_by, \
     owner_plugin, plugin_report, plugin_version, suspended";

fn report_from_row(row: &PgRow) -> Result<crate::Report, ObjectError> {
    Ok(crate::Report {
        id: row.try_get("id")?,
        name: row.try_get("name")?,
        description: row.try_get("description")?,
        query: row.try_get("query")?,
        chart: parse(crate::ReportChart::parse(row.try_get("chart")?))?,
        label_column: row.try_get("label_column")?,
        value_column: row.try_get("value_column")?,
        visibility: parse(crate::ReportVisibility::parse(row.try_get("visibility")?))?,
        owner_id: row.try_get("owner_id")?,
        version: row.try_get("version")?,
        created_at: row.try_get("created_at")?,
        created_by: row.try_get("created_by")?,
        updated_at: row.try_get("updated_at")?,
        updated_by: row.try_get("updated_by")?,
        owner_plugin: row.try_get("owner_plugin")?,
        plugin_report: row.try_get("plugin_report")?,
        plugin_version: row.try_get("plugin_version")?,
        suspended: row.try_get("suspended")?,
    })
}

/// A field's governance declarations as stored: NULL when it has none.
fn governance_column(governance: &crate::FieldGovernance) -> Result<Option<Value>, ObjectError> {
    if governance.is_empty() {
        return Ok(None);
    }
    json(governance).map(Some)
}

fn field_from_row(row: &PgRow) -> Result<FieldDefinition, ObjectError> {
    let governance = match row.try_get::<Option<Value>, _>("governance")? {
        Some(stored) => serde_json::from_value(stored).map_err(|_| ObjectError::Invariant)?,
        None => crate::FieldGovernance::default(),
    };
    let options: Value = row.try_get("options")?;
    let options: Vec<PicklistOption> =
        serde_json::from_value(options).map_err(|_| ObjectError::Invariant)?;
    let delete_behaviour: Option<String> = row.try_get("delete_behaviour")?;
    let (reference_object_ids, reference_objects) =
        super::reference_objects(&row.try_get::<Value, _>("reference_objects")?)?;
    Ok(FieldDefinition {
        id: row.try_get("id")?,
        object_id: row.try_get("object_id")?,
        api_name: row.try_get("api_name")?,
        label: row.try_get("label")?,
        description: row.try_get("description")?,
        field_type: parse(FieldType::parse(row.try_get("field_type")?))?,
        origin: parse(Origin::parse(row.try_get("origin")?))?,
        required: row.try_get("required")?,
        unique: row.try_get("unique_value")?,
        indexed: row.try_get("indexed")?,
        searchable: row.try_get("searchable")?,
        track_history: row.try_get("track_history")?,
        max_length: row.try_get("max_length")?,
        scale: row.try_get("scale")?,
        options,
        default_value: row.try_get("default_value")?,
        reference_object_id: row.try_get("reference_object_id")?,
        reference_object: row.try_get("reference_api")?,
        reference_object_ids,
        reference_objects,
        delete_behaviour: delete_behaviour
            .map(|value| parse(DeleteBehaviour::parse(&value)))
            .transpose()?,
        hierarchy: row.try_get("hierarchy")?,
        shown_for: shown_for(row.try_get("shown_for")?)?,
        extensible: row.try_get("extensible")?,
        lookup_filter: row.try_get("lookup_filter")?,
        read_permission: row.try_get("read_permission")?,
        write_permission: row.try_get("write_permission")?,
        governance,
        read_only: row.try_get("read_only")?,
        formula: row.try_get("formula")?,
        formula_type: row
            .try_get::<Option<String>, _>("formula_type")?
            .map(|value| parse(FieldType::parse(&value)))
            .transpose()?,
        rollup: match row.try_get::<Option<String>, _>("rollup_function")? {
            Some(function) => Some(Rollup {
                function: parse(RollupFunction::parse(&function))?,
                relationship_id: parse(row.try_get::<Option<Uuid>, _>("rollup_relationship_id")?)?,
                field_id: row.try_get::<Option<Uuid>, _>("rollup_field_id")?,
                object: parse(row.try_get("rollup_object")?)?,
                relationship: parse(row.try_get("rollup_relationship")?)?,
                field: row.try_get("rollup_field")?,
            }),
            None => None,
        },
        position: row.try_get("position")?,
        status: parse(DefinitionStatus::parse(row.try_get("status")?))?,
        version: row.try_get("version")?,
        created_at: row.try_get("created_at")?,
        created_by: row.try_get("created_by")?,
        updated_at: row.try_get("updated_at")?,
        updated_by: row.try_get("updated_by")?,
        plugin_settings: row.try_get("plugin_settings")?,
    })
}

const RULE_COLUMNS: &str = "id, object_id, name, description, condition, message, error_field, \
     active, owner_plugin, version, created_at, created_by, updated_at, updated_by";

fn rule_from_row(row: &PgRow) -> Result<ValidationRule, ObjectError> {
    Ok(ValidationRule {
        id: row.try_get("id")?,
        object_id: row.try_get("object_id")?,
        name: row.try_get("name")?,
        description: row.try_get("description")?,
        condition: row.try_get("condition")?,
        message: row.try_get("message")?,
        error_field: row.try_get("error_field")?,
        active: row.try_get("active")?,
        owner_plugin: row.try_get("owner_plugin")?,
        version: row.try_get("version")?,
        created_at: row.try_get("created_at")?,
        created_by: row.try_get("created_by")?,
        updated_at: row.try_get("updated_at")?,
        updated_by: row.try_get("updated_by")?,
    })
}

const QUICK_ACTION_COLUMNS: &str = "q.id, q.object_id, q.name, q.label, q.kind, q.position, \
     q.target_object_id, t.api_name AS target_object, q.target_field, q.fields, q.presets, \
    q.offered_when, q.message, q.owner_plugin, q.confirm, q.version, q.created_at, q.created_by, q.updated_at, q.updated_by";
const QUICK_ACTION_FROM: &str = "FROM quick_actions q LEFT JOIN object_definitions t \
     ON t.tenant_id = q.tenant_id AND t.id = q.target_object_id";

fn quick_action_from_row(row: &PgRow) -> Result<crate::QuickAction, ObjectError> {
    let fields: Value = row.try_get("fields")?;
    let presets: Value = row.try_get("presets")?;
    let offered_when: Option<Value> = row.try_get("offered_when")?;
    let message: Option<Value> = row.try_get("message")?;
    Ok(crate::QuickAction {
        id: row.try_get("id")?,
        object_id: row.try_get("object_id")?,
        name: row.try_get("name")?,
        label: row.try_get("label")?,
        kind: crate::QuickActionKind::parse(&row.try_get::<String, _>("kind")?)
            .ok_or(ObjectError::Invariant)?,
        position: row.try_get("position")?,
        target_object_id: row.try_get("target_object_id")?,
        target_object: row.try_get("target_object")?,
        target_field: row.try_get("target_field")?,
        fields: serde_json::from_value(fields).map_err(|_| ObjectError::Invariant)?,
        presets: serde_json::from_value(presets).map_err(|_| ObjectError::Invariant)?,
        offered_when: offered_when
            .map(serde_json::from_value)
            .transpose()
            .map_err(|_| ObjectError::Invariant)?,
        message: message
            .map(serde_json::from_value)
            .transpose()
            .map_err(|_| ObjectError::Invariant)?,
        owner_plugin: row.try_get("owner_plugin")?,
        confirm: row.try_get("confirm")?,
        version: row.try_get("version")?,
        created_at: row.try_get("created_at")?,
        created_by: row.try_get("created_by")?,
        updated_at: row.try_get("updated_at")?,
        updated_by: row.try_get("updated_by")?,
    })
}

type QuickActionJson = (Value, Value, Option<Value>, Option<Value>);

fn quick_action_json(action: &crate::QuickAction) -> Result<QuickActionJson, ObjectError> {
    Ok((
        serde_json::to_value(&action.fields).map_err(|_| ObjectError::Invariant)?,
        serde_json::to_value(&action.presets).map_err(|_| ObjectError::Invariant)?,
        action
            .offered_when
            .as_ref()
            .map(serde_json::to_value)
            .transpose()
            .map_err(|_| ObjectError::Invariant)?,
        action
            .message
            .as_ref()
            .map(serde_json::to_value)
            .transpose()
            .map_err(|_| ObjectError::Invariant)?,
    ))
}

const RELATED_ACTION_COLUMNS: &str = "id, object_id, field_id, owner_plugin, name, label, \
     fields, presets, offered_to, created_at, updated_at";

fn related_action_from_row(row: &PgRow) -> Result<crate::RelatedAction, ObjectError> {
    let json = |column: &str| -> Result<Value, ObjectError> { Ok(row.try_get(column)?) };
    Ok(crate::RelatedAction {
        id: row.try_get("id")?,
        object_id: row.try_get("object_id")?,
        field_id: row.try_get("field_id")?,
        owner_plugin: row.try_get("owner_plugin")?,
        name: row.try_get("name")?,
        label: row.try_get("label")?,
        fields: serde_json::from_value(json("fields")?).map_err(|_| ObjectError::Invariant)?,
        presets: serde_json::from_value(json("presets")?).map_err(|_| ObjectError::Invariant)?,
        offered_to: serde_json::from_value(json("offered_to")?)
            .map_err(|_| ObjectError::Invariant)?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

const TIMELINE_COLUMNS: &str = "object_id, owner_plugin, through, date_field_id, open_kind, \
     open_field_id, open_value, created_at, updated_at";

fn timeline_from_row(row: &PgRow) -> Result<crate::TimelineSource, ObjectError> {
    let kind: Option<String> = row.try_get("open_kind")?;
    let open = match kind.as_deref() {
        None => None,
        Some("upcoming") => Some(crate::TimelineOpen::Upcoming),
        Some("field_equals") => Some(crate::TimelineOpen::FieldEquals {
            field_id: row
                .try_get::<Option<Uuid>, _>("open_field_id")?
                .ok_or(ObjectError::Invariant)?,
            value: row
                .try_get::<Option<String>, _>("open_value")?
                .ok_or(ObjectError::Invariant)?,
        }),
        Some(_) => return Err(ObjectError::Invariant),
    };
    Ok(crate::TimelineSource {
        object_id: row.try_get("object_id")?,
        owner_plugin: row.try_get("owner_plugin")?,
        through: serde_json::from_value(row.try_get::<Value, _>("through")?)
            .map_err(|_| ObjectError::Invariant)?,
        date_field_id: row.try_get("date_field_id")?,
        open,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

/// A timeline source's open rule as its three columns.
fn timeline_open_columns(
    open: Option<&crate::TimelineOpen>,
) -> (Option<&'static str>, Option<Uuid>, Option<String>) {
    match open {
        None => (None, None, None),
        Some(crate::TimelineOpen::Upcoming) => (Some("upcoming"), None, None),
        Some(crate::TimelineOpen::FieldEquals { field_id, value }) => {
            (Some("field_equals"), Some(*field_id), Some(value.clone()))
        }
    }
}

const AUTOMATION_COLUMNS: &str = "id, object_id, name, description, trigger, timing, condition, \
     actions, schedule, active, version, created_at, created_by, updated_at, updated_by";

fn automation_from_row(row: &PgRow) -> Result<crate::Automation, ObjectError> {
    let actions: Value = row.try_get("actions")?;
    Ok(crate::Automation {
        id: row.try_get("id")?,
        object_id: row.try_get("object_id")?,
        name: row.try_get("name")?,
        description: row.try_get("description")?,
        trigger: crate::AutomationTrigger::parse(&row.try_get::<String, _>("trigger")?)
            .ok_or(ObjectError::Invariant)?,
        timing: crate::AutomationTiming::parse(&row.try_get::<String, _>("timing")?)
            .ok_or(ObjectError::Invariant)?,
        condition: row.try_get("condition")?,
        actions: serde_json::from_value(actions).map_err(|_| ObjectError::Invariant)?,
        schedule: row
            .try_get::<Option<Value>, _>("schedule")?
            .map(serde_json::from_value)
            .transpose()
            .map_err(|_| ObjectError::Invariant)?,
        active: row.try_get("active")?,
        version: row.try_get("version")?,
        created_at: row.try_get("created_at")?,
        created_by: row.try_get("created_by")?,
        updated_at: row.try_get("updated_at")?,
        updated_by: row.try_get("updated_by")?,
    })
}

const RUN_COLUMNS: &str = "id, automation_id, object_id, record, event, outcome, detail, saves, \
     ran_at, ran_by, correlation_id";

fn run_from_row(row: &PgRow) -> Result<crate::AutomationRun, ObjectError> {
    Ok(crate::AutomationRun {
        id: row.try_get("id")?,
        automation_id: row.try_get("automation_id")?,
        object_id: row.try_get("object_id")?,
        record: row.try_get("record")?,
        event: crate::SaveEvent::parse(&row.try_get::<String, _>("event")?)
            .ok_or(ObjectError::Invariant)?,
        outcome: crate::RunOutcome::parse(&row.try_get::<String, _>("outcome")?)
            .ok_or(ObjectError::Invariant)?,
        detail: row.try_get("detail")?,
        saves: row.try_get("saves")?,
        ran_at: row.try_get("ran_at")?,
        ran_by: row.try_get("ran_by")?,
        correlation_id: row.try_get("correlation_id")?,
    })
}

fn schedule_json(automation: &crate::Automation) -> Result<Option<Value>, ObjectError> {
    automation
        .schedule
        .as_ref()
        .map(serde_json::to_value)
        .transpose()
        .map_err(|_| ObjectError::Invariant)
}

const JOB_COLUMNS: &str = "id, automation_id, object_id, record_id, record, event, scheduled, due_at, \
     status, attempts, locked_until, last_error, depth, actor_id, correlation_id, created_at, updated_at";

fn job_from_row(row: &PgRow) -> Result<crate::AutomationJob, ObjectError> {
    Ok(crate::AutomationJob {
        id: row.try_get("id")?,
        automation_id: row.try_get("automation_id")?,
        object_id: row.try_get("object_id")?,
        record_id: row.try_get("record_id")?,
        record: row.try_get("record")?,
        event: crate::SaveEvent::parse(&row.try_get::<String, _>("event")?)
            .ok_or(ObjectError::Invariant)?,
        scheduled: row.try_get("scheduled")?,
        due_at: row.try_get("due_at")?,
        status: crate::JobStatus::parse(&row.try_get::<String, _>("status")?)
            .ok_or(ObjectError::Invariant)?,
        attempts: row.try_get("attempts")?,
        locked_until: row.try_get("locked_until")?,
        last_error: row.try_get("last_error")?,
        depth: row.try_get("depth")?,
        actor_id: row.try_get("actor_id")?,
        correlation_id: row.try_get("correlation_id")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

const BULK_COLUMNS: &str = "id, object, operation, status, total, succeeded, failed, actor_id, \
     correlation_id, locked_until, created_at, updated_at, completed_at";

fn bulk_from_row(row: &PgRow) -> Result<crate::BulkJob, ObjectError> {
    Ok(crate::BulkJob {
        id: row.try_get("id")?,
        object: row.try_get("object")?,
        operation: crate::BulkOperation::parse(&row.try_get::<String, _>("operation")?)
            .ok_or(ObjectError::Invariant)?,
        status: crate::BulkStatus::parse(&row.try_get::<String, _>("status")?)
            .ok_or(ObjectError::Invariant)?,
        total: row.try_get("total")?,
        succeeded: row.try_get("succeeded")?,
        failed: row.try_get("failed")?,
        actor_id: row.try_get("actor_id")?,
        correlation_id: row.try_get("correlation_id")?,
        locked_until: row.try_get("locked_until")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
        completed_at: row.try_get("completed_at")?,
    })
}

fn bulk_row_from_row(row: &PgRow) -> Result<crate::BulkRow, ObjectError> {
    Ok(crate::BulkRow {
        job_id: row.try_get("job_id")?,
        index: row.try_get("row_index")?,
        input: row.try_get("input")?,
        status: crate::BulkRowStatus::parse(&row.try_get::<String, _>("status")?)
            .ok_or(ObjectError::Invariant)?,
        record: row.try_get("record")?,
        errors: row.try_get("errors")?,
    })
}

fn actions_json(automation: &crate::Automation) -> Result<Value, ObjectError> {
    serde_json::to_value(&automation.actions).map_err(|_| ObjectError::Invariant)
}

fn record_from_row(row: &PgRow) -> Result<Record, ObjectError> {
    let data: Value = row.try_get("data")?;
    let values: BTreeMap<String, Value> =
        serde_json::from_value(data).map_err(|_| ObjectError::Invariant)?;
    Ok(Record {
        id: row.try_get("id")?,
        object_id: row.try_get("object_id")?,
        public_id: row.try_get("public_id")?,
        name: row.try_get("name")?,
        owner_id: row.try_get("owner_id")?,
        record_type_id: row.try_get("record_type_id")?,
        values,
        version: row.try_get("version")?,
        created_at: row.try_get("created_at")?,
        created_by: row.try_get("created_by")?,
        updated_at: row.try_get("updated_at")?,
        updated_by: row.try_get("updated_by")?,
        touched_at: row.try_get("touched_at")?,
        archived_at: row.try_get("archived_at")?,
        deleted_at: row.try_get("deleted_at")?,
        deleted_by: row.try_get("deleted_by")?,
        notes: row.try_get("notes")?,
    })
}

fn json<T: serde::Serialize>(value: &T) -> Result<Value, ObjectError> {
    serde_json::to_value(value).map_err(|_| ObjectError::Invariant)
}

fn conflict_on_unique(error: sqlx::Error, code: &'static str) -> ObjectError {
    if ObjectError::is_unique_violation(&error) {
        ObjectError::Conflict(code)
    } else {
        ObjectError::Database(error)
    }
}

impl PostgresObjectTx {
    async fn fields_of(&mut self, object_id: Uuid) -> Result<Vec<FieldDefinition>, ObjectError> {
        let rows = sqlx::query(&format!(
            "SELECT {FIELD_COLUMNS} {FIELD_FROM} \
             WHERE f.tenant_id = $1 AND f.object_id = $2 AND f.status = 'active' AND NOT f.suspended \
             ORDER BY f.position, f.created_at, f.id"
        ))
        .bind(self.tenant_id)
        .bind(object_id)
        .fetch_all(&mut *self.tx)
        .await?;
        rows.iter().map(field_from_row).collect()
    }

    async fn object_where(
        &mut self,
        condition: &str,
        value: impl for<'q> sqlx::Encode<'q, Postgres> + sqlx::Type<Postgres> + Send,
    ) -> Result<Option<ObjectDefinition>, ObjectError> {
        let row = sqlx::query(&format!(
            "SELECT {OBJECT_COLUMNS} FROM object_definitions WHERE tenant_id = $1 AND {condition}"
        ))
        .bind(self.tenant_id)
        .bind(value)
        .fetch_optional(&mut *self.tx)
        .await?;
        let Some(row) = row else {
            return Ok(None);
        };
        let mut object = object_from_row(&row)?;
        object.fields = self.fields_of(object.id).await?;
        object.suspended_fields = sqlx::query_scalar::<_, String>(
            "SELECT api_name FROM field_definitions \
             WHERE tenant_id = $1 AND object_id = $2 AND status = 'active' AND suspended",
        )
        .bind(self.tenant_id)
        .bind(object.id)
        .fetch_all(&mut *self.tx)
        .await?
        .into_iter()
        .collect();
        if let Some(book) = Box::pin(self.labels()).await? {
            book.object(&mut object);
        }
        Ok(Some(object))
    }

    async fn record_where(
        &mut self,
        condition: &str,
        binds: (Option<Uuid>, Option<&str>),
    ) -> Result<Option<Record>, ObjectError> {
        let sql = format!(
            "SELECT {RECORD_COLUMNS} FROM records r WHERE r.tenant_id = $1 AND {condition}"
        );
        let mut query = sqlx::query(&sql).bind(self.tenant_id);
        if let Some(id) = binds.0 {
            query = query.bind(id);
        }
        if let Some(text) = binds.1 {
            query = query.bind(text);
        }
        let row = query.fetch_optional(&mut *self.tx).await?;
        row.as_ref().map(record_from_row).transpose()
    }
}

impl PostgresObjectTx {
    /// Inserts a job, or writes a claimed or finished job's state.
    async fn write_job(
        &mut self,
        job: &crate::AutomationJob,
        from: Option<crate::JobStatus>,
    ) -> Result<bool, ObjectError> {
        let result = if let Some(from) = from {
            self.update_job_from(job, from).await?
        } else {
            sqlx::query(
                "INSERT INTO automation_jobs (tenant_id, id, automation_id, object_id, record_id, record, \
                 event, scheduled, due_at, status, attempts, locked_until, last_error, depth, actor_id, \
                 correlation_id, created_at, updated_at) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, \
                 $11, $12, $13, $14, $15, $16, $17, $18)",
            )
            .bind(self.tenant_id)
            .bind(job.id)
            .bind(job.automation_id)
            .bind(job.object_id)
            .bind(job.record_id)
            .bind(&job.record)
            .bind(job.event.as_str())
            .bind(job.scheduled)
            .bind(job.due_at)
            .bind(job.status.as_str())
            .bind(job.attempts)
            .bind(job.locked_until)
            .bind(&job.last_error)
            .bind(job.depth)
            .bind(job.actor_id)
            .bind(job.correlation_id)
            .bind(job.created_at)
            .bind(job.updated_at)
            .execute(&mut *self.tx)
            .await?
        };
        Ok(result.rows_affected() == 1)
    }

    async fn update_job_from(
        &mut self,
        job: &crate::AutomationJob,
        from: crate::JobStatus,
    ) -> Result<sqlx::postgres::PgQueryResult, ObjectError> {
        Ok(sqlx::query(
            "UPDATE automation_jobs SET due_at = $1, status = $2, attempts = $3, locked_until = $4, \
             last_error = $5, updated_at = $6 WHERE tenant_id = $7 AND id = $8 AND status = $9 \
             AND (status <> 'running' OR attempts = $10)",
        )
        .bind(job.due_at)
        .bind(job.status.as_str())
        .bind(job.attempts)
        .bind(job.locked_until)
        .bind(&job.last_error)
        .bind(job.updated_at)
        .bind(self.tenant_id)
        .bind(job.id)
        .bind(from.as_str())
        .bind(job.attempts)
        .execute(&mut *self.tx)
        .await?)
    }
}

fn bin_record(row: &PgRow) -> Result<BinRecord, ObjectError> {
    Ok(BinRecord {
        id: row.try_get("id")?,
        object_id: row.try_get("object_id")?,
        public_id: row.try_get("public_id")?,
        name: row.try_get("name")?,
        name_key: row.try_get("name_key")?,
        version: row.try_get("version")?,
        owner_id: row.try_get("owner_id")?,
        deleted_at: row.try_get("deleted_at")?,
        deleted_by: row.try_get("deleted_by")?,
        matches: row.try_get("matches")?,
        more: row.try_get("more")?,
        place: row.try_get("place")?,
    })
}

fn bin_master(row: &PgRow) -> Result<BinMaster, ObjectError> {
    Ok(BinMaster {
        record_id: row.try_get("record_id")?,
        field_id: row.try_get("field_id")?,
        object_id: row.try_get("object_id")?,
        public_id: row.try_get("public_id")?,
        name: row.try_get("name")?,
        version: row.try_get("version")?,
        owner_id: row.try_get("owner_id")?,
        deleted_at: row.try_get("deleted_at")?,
        share: row
            .try_get::<Option<i64>, _>("share")?
            .map(|share| match share {
                2 => ShareAccess::Edit,
                _ => ShareAccess::Read,
            }),
    })
}

#[async_trait]
impl ObjectTx for PostgresObjectTx {
    fn speak(&mut self, language: Option<Language>) {
        self.spoken = Spoken::new(language);
    }

    async fn label_book(&mut self) -> Result<Option<Arc<LabelBook>>, ObjectError> {
        self.labels().await
    }

    async fn plugin_translations(
        &mut self,
        plugin_id: Option<&str>,
    ) -> Result<Vec<MetadataTranslation>, ObjectError> {
        sqlx::query(&format!(
            "SELECT {TRANSLATION_COLUMNS} FROM metadata_translations \
             WHERE tenant_id = $1 AND source = 'plugin' AND ($2 IS NULL OR plugin_id = $2)"
        ))
        .bind(self.tenant_id)
        .bind(plugin_id)
        .fetch_all(&mut *self.tx)
        .await?
        .iter()
        .map(translation_from_row)
        .collect()
    }

    async fn replace_plugin_translations(
        &mut self,
        plugin_id: Option<&str>,
        rows: &[MetadataTranslation],
    ) -> Result<(), ObjectError> {
        sqlx::query(
            "DELETE FROM metadata_translations \
             WHERE tenant_id = $1 AND source = 'plugin' AND ($2 IS NULL OR plugin_id = $2)",
        )
        .bind(self.tenant_id)
        .bind(plugin_id)
        .execute(&mut *self.tx)
        .await?;
        let now = Utc::now();
        for row in rows {
            sqlx::query(
                "INSERT INTO metadata_translations (tenant_id, kind, target, key, language, \
                   source, plugin_id, plugin_version, source_text, text, updated_at) \
                 VALUES ($1, $2, $3, $4, $5, 'plugin', $6, $7, $8, $9, $10)",
            )
            .bind(self.tenant_id)
            .bind(&row.kind)
            .bind(&row.target)
            .bind(&row.key)
            .bind(&row.language)
            .bind(&row.plugin_id)
            .bind(&row.plugin_version)
            .bind(&row.source_text)
            .bind(&row.text)
            .bind(now)
            .execute(&mut *self.tx)
            .await?;
        }
        // What was read of them no longer holds.
        if let Spoken::Read(_) = self.spoken {
            self.spoken = Spoken::Source;
        }
        Ok(())
    }

    async fn lock_metadata(&mut self) -> Result<(), ObjectError> {
        self.spoken = Spoken::Source;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
            .bind(format!("{ENGINE_CONTEXT}:metadata:{}", self.tenant_id))
            .execute(&mut *self.tx)
            .await?;
        Ok(())
    }

    async fn list_objects(&mut self) -> Result<Vec<ObjectDefinition>, ObjectError> {
        let rows = sqlx::query(&format!(
            "SELECT {OBJECT_COLUMNS} FROM object_definitions \
             WHERE tenant_id = $1 AND status = 'active' AND NOT suspended ORDER BY label, api_name"
        ))
        .bind(self.tenant_id)
        .fetch_all(&mut *self.tx)
        .await?;
        let definitions = rows
            .iter()
            .map(object_from_row)
            .collect::<Result<_, ObjectError>>()?;
        let mut objects = self.spoken(definitions, LabelBook::object).await?;
        if !matches!(self.spoken, Spoken::Source) {
            // The store ordered them by the labels it holds.
            objects.sort_by_cached_key(|object| {
                (
                    crate::values::name_key(&object.label),
                    object.api_name.clone(),
                )
            });
        }
        Ok(objects)
    }

    async fn object_by_api_name(
        &mut self,
        api_name: &str,
    ) -> Result<Option<ObjectDefinition>, ObjectError> {
        self.object_where("api_name = $2", api_name.to_owned())
            .await
    }

    async fn object_by_id(&mut self, id: Uuid) -> Result<Option<ObjectDefinition>, ObjectError> {
        self.object_where("id = $2", id).await
    }

    async fn key_prefixes(&mut self) -> Result<Vec<String>, ObjectError> {
        Ok(
            sqlx::query_scalar("SELECT key_prefix FROM object_definitions WHERE tenant_id = $1")
                .bind(self.tenant_id)
                .fetch_all(&mut *self.tx)
                .await?,
        )
    }

    async fn objects_owned_by(
        &mut self,
        plugin_id: &str,
    ) -> Result<Vec<ObjectDefinition>, ObjectError> {
        let rows = sqlx::query(&format!(
            "SELECT {OBJECT_COLUMNS} FROM object_definitions \
             WHERE tenant_id = $1 AND owner_plugin = $2 AND status = 'active' ORDER BY api_name"
        ))
        .bind(self.tenant_id)
        .bind(plugin_id)
        .fetch_all(&mut *self.tx)
        .await?;
        let definitions = rows
            .iter()
            .map(object_from_row)
            .collect::<Result<_, ObjectError>>()?;
        self.spoken(definitions, LabelBook::object).await
    }

    async fn fields_referencing_object(
        &mut self,
        object_id: Uuid,
    ) -> Result<Vec<FieldDefinition>, ObjectError> {
        let rows = sqlx::query(&format!(
            "SELECT {FIELD_COLUMNS} {FIELD_FROM} \
             WHERE f.tenant_id = $1 AND f.status = 'active' AND NOT f.suspended AND (f.reference_object_id = $2 \
               OR EXISTS (SELECT 1 FROM field_reference_objects fo WHERE fo.tenant_id = f.tenant_id \
                 AND fo.field_id = f.id AND fo.object_id = $2))"
        ))
        .bind(self.tenant_id)
        .bind(object_id)
        .fetch_all(&mut *self.tx)
        .await?;
        let definitions = rows
            .iter()
            .map(field_from_row)
            .collect::<Result<_, ObjectError>>()?;
        self.spoken(definitions, LabelBook::field).await
    }

    async fn related_to_fields_holding(
        &mut self,
        object_id: Uuid,
    ) -> Result<Vec<FieldDefinition>, ObjectError> {
        let rows = sqlx::query(&format!(
            "SELECT {FIELD_COLUMNS} {FIELD_FROM} \
             WHERE f.tenant_id = $1 AND f.status = 'active' AND NOT f.suspended AND f.field_type = 'related_to' \
               AND EXISTS (SELECT 1 FROM record_references rr JOIN records t \
                 ON t.tenant_id = rr.tenant_id AND t.id = rr.target_id \
                 WHERE rr.tenant_id = f.tenant_id AND rr.field_id = f.id AND t.object_id = $2)"
        ))
        .bind(self.tenant_id)
        .bind(object_id)
        .fetch_all(&mut *self.tx)
        .await?;
        let definitions = rows
            .iter()
            .map(field_from_row)
            .collect::<Result<_, ObjectError>>()?;
        self.spoken(definitions, LabelBook::field).await
    }

    async fn insert_object(&mut self, object: &ObjectDefinition) -> Result<(), ObjectError> {
        self.spoken.check_writes_source()?;
        sqlx::query(
            "INSERT INTO object_definitions (tenant_id, id, api_name, label, plural_label, description, \
               origin, owner_plugin, key_prefix, name_label, sharing_model, searchable, in_navigation, \
               status, version, created_at, created_by, updated_at, updated_by, grant_hierarchy, track_history, \
               suspended, path_field, dormant, name_from, resource, name_auto, calendar_start, calendar_end, notes_enabled, device_pin) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, $20, $21, $22, $23, $24, $25, $26, $27, $28, $29, $30, $31)",
        )
        .bind(self.tenant_id)
        .bind(object.id)
        .bind(&object.api_name)
        .bind(&object.label)
        .bind(&object.plural_label)
        .bind(&object.description)
        .bind(object.origin.as_str())
        .bind(&object.owner_plugin)
        .bind(&object.key_prefix)
        .bind(&object.name_label)
        .bind(object.sharing_model.as_str())
        .bind(object.searchable)
        .bind(object.in_navigation)
        .bind(object.status.as_str())
        .bind(object.version)
        .bind(object.created_at)
        .bind(object.created_by)
        .bind(object.updated_at)
        .bind(object.updated_by)
        .bind(object.grant_hierarchy)
        .bind(object.track_history)
        .bind(object.suspended)
        .bind(&object.path_field)
        .bind(object.dormant)
        .bind(name_from_json(object))
        .bind(&object.resource)
        .bind(name_auto_json(object))
        .bind(&object.calendar_start)
        .bind(&object.calendar_end)
        .bind(object.notes_enabled)
        .bind(device_pin_json(object))
        .execute(&mut *self.tx)
        .await
        .map_err(|error| conflict_on_unique(error, "objects.duplicate_api_name"))?;
        Ok(())
    }

    async fn update_object(
        &mut self,
        object: &ObjectDefinition,
        expected_version: i64,
    ) -> Result<bool, ObjectError> {
        self.spoken.check_writes_source()?;
        let updated = sqlx::query(
            "UPDATE object_definitions SET label = $4, plural_label = $5, description = $6, \
               name_label = $7, sharing_model = $8, searchable = $9, in_navigation = $10, \
               status = $11, version = $12, updated_at = $13, updated_by = $14, \
               grant_hierarchy = $15, track_history = $16, suspended = $17, path_field = $18, dormant = $19, name_from = $20, resource = $21, name_auto = $22, calendar_start = $23, calendar_end = $24, notes_enabled = $25, device_pin = $26, \
               deleted_at = CASE WHEN $11 = 'deleted' THEN coalesce(deleted_at, $13) END \
             WHERE tenant_id = $1 AND id = $2 AND version = $3",
        )
        .bind(self.tenant_id)
        .bind(object.id)
        .bind(expected_version)
        .bind(&object.label)
        .bind(&object.plural_label)
        .bind(&object.description)
        .bind(&object.name_label)
        .bind(object.sharing_model.as_str())
        .bind(object.searchable)
        .bind(object.in_navigation)
        .bind(object.status.as_str())
        .bind(object.version)
        .bind(object.updated_at)
        .bind(object.updated_by)
        .bind(object.grant_hierarchy)
        .bind(object.track_history)
        .bind(object.suspended)
        .bind(&object.path_field)
        .bind(object.dormant)
        .bind(name_from_json(object))
        .bind(&object.resource)
        .bind(name_auto_json(object))
        .bind(&object.calendar_start)
        .bind(&object.calendar_end)
        .bind(object.notes_enabled)
        .bind(device_pin_json(object))
        .execute(&mut *self.tx)
        .await?
        .rows_affected();
        Ok(updated == 1)
    }

    async fn insert_field(&mut self, field: &FieldDefinition) -> Result<(), ObjectError> {
        self.spoken.check_writes_source()?;
        // A server has no file store yet (ADR 0055 §11).
        if field.field_type.holds_files() {
            return Err(ObjectError::Conflict(
                crate::record_files::FILES_UNAVAILABLE,
            ));
        }
        sqlx::query(
            "INSERT INTO field_definitions (tenant_id, id, object_id, api_name, label, description, \
               field_type, origin, required, unique_value, indexed, searchable, max_length, scale, \
               options, default_value, reference_object_id, delete_behaviour, position, status, \
               version, created_at, created_by, updated_at, updated_by, track_history, formula, formula_type, \
               rollup_function, rollup_relationship_id, rollup_field_id, lookup_filter, \
               read_permission, write_permission, governance, read_only, plugin_settings, hierarchy, shown_for, extensible) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, \
               $18, $19, $20, $21, $22, $23, $24, $25, $26, $27, $28, $29, $30, $31, $32, $33, $34, $35, $36, \
               $37, $38, $39, $40)",
        )
        .bind(self.tenant_id)
        .bind(field.id)
        .bind(field.object_id)
        .bind(&field.api_name)
        .bind(&field.label)
        .bind(&field.description)
        .bind(field.field_type.as_str())
        .bind(field.origin.as_str())
        .bind(field.required)
        .bind(field.unique)
        .bind(field.indexed)
        .bind(field.searchable)
        .bind(field.max_length)
        .bind(field.scale)
        .bind(json(&field.options)?)
        .bind(&field.default_value)
        .bind(field.reference_object_id)
        .bind(field.delete_behaviour.map(DeleteBehaviour::as_str))
        .bind(field.position)
        .bind(field.status.as_str())
        .bind(field.version)
        .bind(field.created_at)
        .bind(field.created_by)
        .bind(field.updated_at)
        .bind(field.updated_by)
        .bind(field.track_history)
        .bind(&field.formula)
        .bind(field.formula_type.map(FieldType::as_str))
        .bind(field.rollup.as_ref().map(|rollup| rollup.function.as_str()))
        .bind(field.rollup.as_ref().map(|rollup| rollup.relationship_id))
        .bind(field.rollup.as_ref().and_then(|rollup| rollup.field_id))
        .bind(&field.lookup_filter)
        .bind(&field.read_permission)
        .bind(&field.write_permission)
        .bind(governance_column(&field.governance)?)
        .bind(field.read_only)
        .bind(&field.plugin_settings)
        .bind(field.hierarchy)
        .bind(shown_for_json(field))
        .bind(field.extensible)
        .execute(&mut *self.tx)
        .await
        .map_err(|error| conflict_on_unique(error, "objects.duplicate_api_name"))?;
        self.write_reference_objects(field).await
    }

    async fn update_field(
        &mut self,
        field: &FieldDefinition,
        expected_version: i64,
    ) -> Result<bool, ObjectError> {
        self.spoken.check_writes_source()?;
        let updated = sqlx::query(
            "UPDATE field_definitions SET label = $4, description = $5, required = $6, indexed = $7, \
               searchable = $8, max_length = $9, options = $10, default_value = $11, position = $12, \
               status = $13, version = $14, updated_at = $15, updated_by = $16, \
               track_history = $17, formula = $18, lookup_filter = $19, \
               read_permission = $20, write_permission = $21, governance = $22, \
               read_only = $23, unique_value = $24, plugin_settings = $25, shown_for = $26, extensible = $27, \
               deleted_at = CASE WHEN $13 = 'deleted' THEN coalesce(deleted_at, $15) END \
             WHERE tenant_id = $1 AND id = $2 AND version = $3",
        )
        .bind(self.tenant_id)
        .bind(field.id)
        .bind(expected_version)
        .bind(&field.label)
        .bind(&field.description)
        .bind(field.required)
        .bind(field.indexed)
        .bind(field.searchable)
        .bind(field.max_length)
        .bind(json(&field.options)?)
        .bind(&field.default_value)
        .bind(field.position)
        .bind(field.status.as_str())
        .bind(field.version)
        .bind(field.updated_at)
        .bind(field.updated_by)
        .bind(field.track_history)
        .bind(&field.formula)
        .bind(&field.lookup_filter)
        .bind(&field.read_permission)
        .bind(&field.write_permission)
        .bind(governance_column(&field.governance)?)
        .bind(field.read_only)
        .bind(field.unique)
        .bind(&field.plugin_settings)
        .bind(shown_for_json(field))
        .bind(field.extensible)
        .execute(&mut *self.tx)
        .await?
        .rows_affected();
        if updated == 1 {
            self.write_reference_objects(field).await?;
        }
        Ok(updated == 1)
    }

    async fn drop_field_index(&mut self, field_id: Uuid) -> Result<(), ObjectError> {
        for table in ["record_index", "record_unique", "record_references"] {
            sqlx::query(&format!(
                "DELETE FROM {table} WHERE tenant_id = $1 AND field_id = $2"
            ))
            .bind(self.tenant_id)
            .bind(field_id)
            .execute(&mut *self.tx)
            .await?;
        }
        Ok(())
    }

    async fn grants(
        &mut self,
        role_ids: &[Uuid],
    ) -> Result<BTreeMap<Uuid, AccessFlags>, ObjectError> {
        if role_ids.is_empty() {
            return Ok(BTreeMap::new());
        }
        let rows = sqlx::query(
            "SELECT object_id, bool_or(can_read) AS can_read, bool_or(can_create) AS can_create, \
               bool_or(can_edit) AS can_edit, bool_or(can_delete) AS can_delete, \
               bool_or(view_all) AS view_all, bool_or(modify_all) AS modify_all, \
               bool_or(customise) AS customise \
             FROM object_permissions WHERE tenant_id = $1 AND role_id = ANY($2) GROUP BY object_id",
        )
        .bind(self.tenant_id)
        .bind(role_ids)
        .fetch_all(&mut *self.tx)
        .await?;
        rows.iter()
            .map(|row| {
                Ok((
                    row.try_get("object_id")?,
                    AccessFlags {
                        read: row.try_get("can_read")?,
                        create: row.try_get("can_create")?,
                        edit: row.try_get("can_edit")?,
                        delete: row.try_get("can_delete")?,
                        view_all: row.try_get("view_all")?,
                        modify_all: row.try_get("modify_all")?,
                        customise: row.try_get("customise")?,
                    },
                ))
            })
            .collect()
    }

    async fn object_permissions(
        &mut self,
        object_id: Uuid,
    ) -> Result<Vec<RolePermission>, ObjectError> {
        let rows = sqlx::query(
            "SELECT role_id, can_read, can_create, can_edit, can_delete, view_all, modify_all, customise \
             FROM object_permissions WHERE tenant_id = $1 AND object_id = $2 ORDER BY role_id",
        )
        .bind(self.tenant_id)
        .bind(object_id)
        .fetch_all(&mut *self.tx)
        .await?;
        rows.iter()
            .map(|row| {
                Ok(RolePermission {
                    role_id: row.try_get("role_id")?,
                    access: AccessFlags {
                        read: row.try_get("can_read")?,
                        create: row.try_get("can_create")?,
                        edit: row.try_get("can_edit")?,
                        delete: row.try_get("can_delete")?,
                        view_all: row.try_get("view_all")?,
                        modify_all: row.try_get("modify_all")?,
                        customise: row.try_get("customise")?,
                    },
                })
            })
            .collect()
    }

    async fn set_object_permission(
        &mut self,
        object_id: Uuid,
        permission: &RolePermission,
        actor: Uuid,
    ) -> Result<(), ObjectError> {
        let access = permission.access;
        if access == AccessFlags::default() {
            sqlx::query(
                "DELETE FROM object_permissions WHERE tenant_id = $1 AND object_id = $2 AND role_id = $3",
            )
            .bind(self.tenant_id)
            .bind(object_id)
            .bind(permission.role_id)
            .execute(&mut *self.tx)
            .await?;
            return Ok(());
        }
        sqlx::query(
            "INSERT INTO object_permissions (tenant_id, object_id, role_id, can_read, can_create, \
               can_edit, can_delete, view_all, modify_all, customise, updated_at, updated_by) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, now(), $11) \
             ON CONFLICT (tenant_id, object_id, role_id) DO UPDATE SET \
               can_read = EXCLUDED.can_read, can_create = EXCLUDED.can_create, \
               can_edit = EXCLUDED.can_edit, can_delete = EXCLUDED.can_delete, \
               view_all = EXCLUDED.view_all, modify_all = EXCLUDED.modify_all, customise = EXCLUDED.customise, \
               updated_at = EXCLUDED.updated_at, updated_by = EXCLUDED.updated_by",
        )
        .bind(self.tenant_id)
        .bind(object_id)
        .bind(permission.role_id)
        .bind(access.read)
        .bind(access.create)
        .bind(access.edit)
        .bind(access.delete)
        .bind(access.view_all)
        .bind(access.modify_all)
        .bind(access.customise)
        .bind(actor)
        .execute(&mut *self.tx)
        .await?;
        Ok(())
    }

    async fn next_record_sequence(&mut self, object_id: Uuid) -> Result<u64, ObjectError> {
        let sequence: i64 = sqlx::query_scalar(
            "UPDATE object_definitions SET record_sequence = record_sequence + 1 \
             WHERE tenant_id = $1 AND id = $2 RETURNING record_sequence",
        )
        .bind(self.tenant_id)
        .bind(object_id)
        .fetch_one(&mut *self.tx)
        .await?;
        u64::try_from(sequence).map_err(|_| ObjectError::Invariant)
    }

    async fn next_name_sequence(&mut self, object_id: Uuid) -> Result<u64, ObjectError> {
        let sequence: i64 = sqlx::query_scalar(
            "UPDATE object_definitions SET name_sequence = name_sequence + 1 \
             WHERE tenant_id = $1 AND id = $2 RETURNING name_sequence",
        )
        .bind(self.tenant_id)
        .bind(object_id)
        .fetch_one(&mut *self.tx)
        .await?;
        u64::try_from(sequence).map_err(|_| ObjectError::Invariant)
    }

    async fn raise_name_sequence(
        &mut self,
        object_id: Uuid,
        at_least: u64,
    ) -> Result<(), ObjectError> {
        sqlx::query(
            "UPDATE object_definitions SET name_sequence = GREATEST(name_sequence, $3) \
             WHERE tenant_id = $1 AND id = $2",
        )
        .bind(self.tenant_id)
        .bind(object_id)
        .bind(i64::try_from(at_least).map_err(|_| ObjectError::Invariant)?)
        .execute(&mut *self.tx)
        .await?;
        Ok(())
    }

    async fn raise_record_sequence(
        &mut self,
        object_id: Uuid,
        at_least: u64,
    ) -> Result<u64, ObjectError> {
        let at_least = i64::try_from(at_least).map_err(|_| ObjectError::Invariant)?;
        let sequence: i64 = sqlx::query_scalar(
            "UPDATE object_definitions SET record_sequence = GREATEST(record_sequence, $3) \
             WHERE tenant_id = $1 AND id = $2 RETURNING record_sequence",
        )
        .bind(self.tenant_id)
        .bind(object_id)
        .bind(at_least)
        .fetch_one(&mut *self.tx)
        .await?;
        u64::try_from(sequence).map_err(|_| ObjectError::Invariant)
    }

    async fn insert_record(&mut self, record: &Record) -> Result<(), ObjectError> {
        sqlx::query(
            "INSERT INTO records (tenant_id, id, object_id, public_id, name, name_key, owner_id, \
               record_type_id, data, version, created_at, created_by, updated_at, updated_by, \
               touched_at, archived_at, deleted_at, notes, deleted_by) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19)",
        )
        .bind(self.tenant_id)
        .bind(record.id)
        .bind(record.object_id)
        .bind(&record.public_id)
        .bind(&record.name)
        .bind(name_key(&record.name))
        .bind(record.owner_id)
        .bind(record.record_type_id)
        .bind(json(&record.values)?)
        .bind(record.version)
        .bind(record.created_at)
        .bind(record.created_by)
        .bind(record.updated_at)
        .bind(record.updated_by)
        .bind(record.touched_at)
        .bind(record.archived_at)
        .bind(record.deleted_at)
        .bind(&record.notes)
        .bind(record.deleted_by)
        .execute(&mut *self.tx)
        .await?;
        Ok(())
    }

    async fn update_record(
        &mut self,
        record: &Record,
        expected_version: i64,
    ) -> Result<bool, ObjectError> {
        let updated = sqlx::query(
            "UPDATE records SET name = $4, name_key = $5, owner_id = $6, record_type_id = $7, \
               data = $8, version = $9, updated_at = $10, updated_by = $11, touched_at = $12, \
               archived_at = $13, deleted_at = $14, notes = $15, deleted_by = $16 \
             WHERE tenant_id = $1 AND id = $2 AND version = $3",
        )
        .bind(self.tenant_id)
        .bind(record.id)
        .bind(expected_version)
        .bind(&record.name)
        .bind(name_key(&record.name))
        .bind(record.owner_id)
        .bind(record.record_type_id)
        .bind(json(&record.values)?)
        .bind(record.version)
        .bind(record.updated_at)
        .bind(record.updated_by)
        .bind(record.touched_at)
        .bind(record.archived_at)
        .bind(record.deleted_at)
        .bind(&record.notes)
        .bind(record.deleted_by)
        .execute(&mut *self.tx)
        .await?
        .rows_affected();
        Ok(updated == 1)
    }

    async fn record(
        &mut self,
        object_id: Uuid,
        public_id: &str,
    ) -> Result<Option<Record>, ObjectError> {
        self.record_where(
            "r.object_id = $2 AND r.public_id = $3",
            (Some(object_id), Some(public_id)),
        )
        .await
    }

    async fn record_by_public_id(
        &mut self,
        public_id: &str,
    ) -> Result<Option<Record>, ObjectError> {
        self.record_where("r.public_id = $2", (None, Some(public_id)))
            .await
    }

    async fn record_by_id(&mut self, id: Uuid) -> Result<Option<Record>, ObjectError> {
        self.record_where("r.id = $2", (Some(id), None)).await
    }

    async fn replace_index(
        &mut self,
        record_id: Uuid,
        index: &RecordIndex,
    ) -> Result<(), ObjectError> {
        for table in [
            "record_index",
            "record_unique",
            "record_references",
            "record_search_terms",
        ] {
            sqlx::query(&format!(
                "DELETE FROM {table} WHERE tenant_id = $1 AND record_id = $2"
            ))
            .bind(self.tenant_id)
            .bind(record_id)
            .execute(&mut *self.tx)
            .await?;
        }
        if !index.search.is_empty() {
            sqlx::query(
                "INSERT INTO record_search_terms (tenant_id, term, record_id, weight) \
                 SELECT $1, term, $2, weight FROM UNNEST($3::text[], $4::smallint[]) AS t(term, weight)",
            )
            .bind(self.tenant_id)
            .bind(record_id)
            .bind(index.search.iter().map(|term| term.term.clone()).collect::<Vec<_>>())
            .bind(index.search.iter().map(|term| term.weight).collect::<Vec<_>>())
            .execute(&mut *self.tx)
            .await?;
        }
        for entry in &index.entries {
            let (text, number, time) = match &entry.value {
                IndexValue::Text(text) => (Some(text.as_str()), None, None),
                IndexValue::Number(number) => (None, Some(*number), None),
                IndexValue::Time(time) => (None, None, Some(*time)),
            };
            sqlx::query(
                "INSERT INTO record_index (tenant_id, field_id, record_id, text_value, number_value, time_value) \
                 VALUES ($1, $2, $3, $4, $5, $6)",
            )
            .bind(self.tenant_id)
            .bind(entry.field_id)
            .bind(record_id)
            .bind(text)
            .bind(number)
            .bind(time)
            .execute(&mut *self.tx)
            .await?;
        }
        for unique in &index.uniques {
            // DO NOTHING keeps the transaction usable; no row inserted means
            // another record already holds the value.
            let inserted = sqlx::query(
                "INSERT INTO record_unique (tenant_id, field_id, value_key, record_id) \
                 VALUES ($1, $2, $3, $4) ON CONFLICT DO NOTHING",
            )
            .bind(self.tenant_id)
            .bind(unique.field_id)
            .bind(&unique.value_key)
            .bind(record_id)
            .execute(&mut *self.tx)
            .await?
            .rows_affected();
            if inserted == 0 {
                return Err(ObjectError::Conflict("records.duplicate_value"));
            }
        }
        for reference in &index.references {
            sqlx::query(
                "INSERT INTO record_references (tenant_id, field_id, record_id, target_id) \
                 VALUES ($1, $2, $3, $4)",
            )
            .bind(self.tenant_id)
            .bind(reference.field_id)
            .bind(record_id)
            .bind(reference.target_id)
            .execute(&mut *self.tx)
            .await?;
        }
        Ok(())
    }

    async fn referencing(&mut self, target_id: Uuid) -> Result<Vec<(Uuid, Uuid)>, ObjectError> {
        Ok(sqlx::query_as(
            "SELECT rr.field_id, rr.record_id FROM record_references rr \
             JOIN records r ON r.tenant_id = rr.tenant_id AND r.id = rr.record_id \
             WHERE rr.tenant_id = $1 AND rr.target_id = $2 AND r.deleted_at IS NULL \
             ORDER BY rr.record_id",
        )
        .bind(self.tenant_id)
        .bind(target_id)
        .fetch_all(&mut *self.tx)
        .await?)
    }

    async fn referencing_through(
        &mut self,
        target_id: Uuid,
        field_id: Uuid,
        after: Option<Uuid>,
        limit: i64,
    ) -> Result<Vec<Record>, ObjectError> {
        let sql = format!(
            "SELECT {RECORD_COLUMNS} FROM record_references rr \
             JOIN records r ON r.tenant_id = rr.tenant_id AND r.id = rr.record_id \
             WHERE rr.tenant_id = $1 AND rr.target_id = $2 AND rr.field_id = $3 \
               AND r.deleted_at IS NULL AND ($4::uuid IS NULL OR rr.record_id > $4) \
             ORDER BY rr.record_id LIMIT $5"
        );
        let rows = sqlx::query(&sql)
            .bind(self.tenant_id)
            .bind(target_id)
            .bind(field_id)
            .bind(after)
            .bind(limit)
            .fetch_all(&mut *self.tx)
            .await?;
        rows.iter().map(record_from_row).collect()
    }

    async fn referencing_object_records(
        &mut self,
        field_id: Uuid,
        object_id: Uuid,
    ) -> Result<Vec<Uuid>, ObjectError> {
        Ok(sqlx::query_scalar(
            "SELECT rr.record_id FROM record_references rr \
             JOIN records r ON r.tenant_id = rr.tenant_id AND r.id = rr.record_id \
             JOIN records t ON t.tenant_id = rr.tenant_id AND t.id = rr.target_id \
             WHERE rr.tenant_id = $1 AND rr.field_id = $2 AND t.object_id = $3 \
               AND r.deleted_at IS NULL \
             ORDER BY rr.record_id",
        )
        .bind(self.tenant_id)
        .bind(field_id)
        .bind(object_id)
        .fetch_all(&mut *self.tx)
        .await?)
    }

    async fn list_records(
        &mut self,
        object_id: Uuid,
        query: &RecordQuery,
    ) -> Result<Vec<Record>, ObjectError> {
        let mut sql: QueryBuilder<Postgres> = QueryBuilder::new(format!(
            "SELECT {RECORD_COLUMNS} FROM records r WHERE r.tenant_id = "
        ));
        sql.push_bind(self.tenant_id)
            .push(" AND r.object_id = ")
            .push_bind(object_id);
        sql.push(query.status.condition());
        if let Some(owner) = query.owner {
            sql.push(" AND r.owner_id = ").push_bind(owner);
        }
        if let Some(after) = query.touched_after {
            sql.push(" AND r.touched_at > ").push_bind(after);
        }
        if let Some(visibility) = &query.visibility {
            // A detail is visible when its master is (ADR 0025).
            let target = if let Some(field_id) = visibility.master {
                sql.push(
                    " AND EXISTS (SELECT 1 FROM record_references mr JOIN records m \
                     ON m.tenant_id = mr.tenant_id AND m.id = mr.target_id \
                     WHERE mr.tenant_id = r.tenant_id AND mr.record_id = r.id AND mr.field_id = ",
                )
                .push_bind(field_id);
                "m"
            } else {
                "r"
            };
            sql.push(format!(" AND ({target}.owner_id = ANY("))
                .push_bind(visibility.owners.clone())
                .push(format!(
                    ") OR EXISTS (SELECT 1 FROM record_shares s WHERE s.tenant_id = {target}.tenant_id \
                       AND s.record_id = {target}.id AND ((s.grantee_kind = 'user' AND s.grantee_id = "
                ))
                .push_bind(visibility.user_id)
                .push(") OR (s.grantee_kind = 'role' AND s.grantee_id = ANY(")
                .push_bind(visibility.role_ids.clone())
                .push(")))))");
            if visibility.master.is_some() {
                sql.push(")");
            }
        }
        if let Some(term) = &query.name_contains {
            sql.push(" AND strpos(r.name_key, ")
                .push_bind(term.clone())
                .push(") > 0");
        }
        for filter in &query.filters {
            sql.push(
                " AND EXISTS (SELECT 1 FROM record_index i WHERE i.tenant_id = r.tenant_id \
                 AND i.record_id = r.id AND i.field_id = ",
            )
            .push_bind(filter.field_id);
            sql.push(" AND (");
            for (index, value) in filter.values.iter().enumerate() {
                if index > 0 {
                    sql.push(" OR ");
                }
                match value {
                    IndexValue::Text(text) => sql.push("i.text_value = ").push_bind(text.clone()),
                    IndexValue::Number(number) => sql.push("i.number_value = ").push_bind(*number),
                    IndexValue::Time(time) => sql.push("i.time_value = ").push_bind(*time),
                };
            }
            if filter.values.is_empty() {
                sql.push("1 = 0");
            }
            sql.push("))");
        }
        let column = match query.sort {
            RecordSort::Name => "r.name_key",
            RecordSort::CreatedAt => "r.created_at",
            RecordSort::UpdatedAt => "r.updated_at",
            RecordSort::TouchedAt => "r.touched_at",
        };
        let (comparison, direction) = match query.direction {
            SortDirection::Asc => (">", "ASC"),
            SortDirection::Desc => ("<", "DESC"),
        };
        if let Some(cursor) = &query.after {
            sql.push(format!(" AND ({column}, r.id) {comparison} ("));
            match query.sort {
                RecordSort::Name => {
                    sql.push_bind(cursor.sort_value.clone());
                }
                RecordSort::CreatedAt | RecordSort::UpdatedAt | RecordSort::TouchedAt => {
                    let time = DateTime::parse_from_rfc3339(&cursor.sort_value)
                        .map(|time| time.with_timezone(&Utc))
                        .map_err(|_| {
                            ObjectError::invalid(
                                "cursor",
                                "records.cursor_invalid",
                                "start the list again",
                            )
                        })?;
                    sql.push_bind(time);
                }
            }
            sql.push(", ").push_bind(cursor.id).push(")");
        }
        sql.push(format!(
            " ORDER BY {column} {direction}, r.id {direction} LIMIT "
        ))
        .push_bind(i64::from(query.limit) + 1);
        let rows = sql.build().fetch_all(&mut *self.tx).await?;
        rows.iter().map(record_from_row).collect()
    }

    async fn record_shares(&mut self, record_id: Uuid) -> Result<Vec<RecordShare>, ObjectError> {
        let rows: Vec<(String, Uuid, String, DateTime<Utc>, Option<Uuid>)> = sqlx::query_as(
            "SELECT grantee_kind, grantee_id, access, created_at, created_by FROM record_shares \
             WHERE tenant_id = $1 AND record_id = $2 ORDER BY grantee_kind, created_at, grantee_id",
        )
        .bind(self.tenant_id)
        .bind(record_id)
        .fetch_all(&mut *self.tx)
        .await?;
        rows.into_iter()
            .map(|(kind, grantee_id, access, created_at, created_by)| {
                Ok(RecordShare {
                    grantee_kind: parse(GranteeKind::parse(&kind))?,
                    grantee_id,
                    access: parse(ShareAccess::parse(&access))?,
                    created_at,
                    created_by,
                })
            })
            .collect()
    }

    async fn share_access(
        &mut self,
        record_id: Uuid,
        user_id: Uuid,
        role_ids: &[Uuid],
    ) -> Result<Option<ShareAccess>, ObjectError> {
        let access: Vec<String> = sqlx::query_scalar(
            "SELECT access FROM record_shares WHERE tenant_id = $1 AND record_id = $2 \
             AND ((grantee_kind = 'user' AND grantee_id = $3) \
                  OR (grantee_kind = 'role' AND grantee_id = ANY($4)))",
        )
        .bind(self.tenant_id)
        .bind(record_id)
        .bind(user_id)
        .bind(role_ids.to_vec())
        .fetch_all(&mut *self.tx)
        .await?;
        Ok(access
            .iter()
            .filter_map(|value| ShareAccess::parse(value))
            .max())
    }

    async fn put_share(&mut self, record_id: Uuid, share: &RecordShare) -> Result<(), ObjectError> {
        sqlx::query(
            "INSERT INTO record_shares (tenant_id, record_id, grantee_kind, grantee_id, access, created_at, created_by) \
             VALUES ($1, $2, $3, $4, $5, $6, $7) \
             ON CONFLICT (tenant_id, record_id, grantee_kind, grantee_id) DO UPDATE SET access = EXCLUDED.access",
        )
        .bind(self.tenant_id)
        .bind(record_id)
        .bind(share.grantee_kind.as_str())
        .bind(share.grantee_id)
        .bind(share.access.as_str())
        .bind(share.created_at)
        .bind(share.created_by)
        .execute(&mut *self.tx)
        .await?;
        Ok(())
    }

    async fn delete_share(
        &mut self,
        record_id: Uuid,
        grantee_kind: GranteeKind,
        grantee_id: Uuid,
    ) -> Result<bool, ObjectError> {
        let deleted = sqlx::query(
            "DELETE FROM record_shares WHERE tenant_id = $1 AND record_id = $2 \
             AND grantee_kind = $3 AND grantee_id = $4",
        )
        .bind(self.tenant_id)
        .bind(record_id)
        .bind(grantee_kind.as_str())
        .bind(grantee_id)
        .execute(&mut *self.tx)
        .await?
        .rows_affected();
        Ok(deleted == 1)
    }

    async fn delete_shares(&mut self, record_id: Uuid) -> Result<u64, ObjectError> {
        Ok(
            sqlx::query("DELETE FROM record_shares WHERE tenant_id = $1 AND record_id = $2")
                .bind(self.tenant_id)
                .bind(record_id)
                .execute(&mut *self.tx)
                .await?
                .rows_affected(),
        )
    }

    async fn append_history(&mut self, entries: &[HistoryEntry]) -> Result<(), ObjectError> {
        for entry in entries {
            sqlx::query(
                "INSERT INTO record_history (tenant_id, id, record_id, object_id, kind, field, \
                   old_value, new_value, changed_at, changed_by, correlation_id, source_kind, \
                   source_detail, version) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)",
            )
            .bind(self.tenant_id)
            .bind(entry.id)
            .bind(entry.record_id)
            .bind(entry.object_id)
            .bind(entry.kind.as_str())
            .bind(&entry.field)
            .bind(&entry.old_value)
            .bind(&entry.new_value)
            .bind(entry.changed_at)
            .bind(entry.changed_by)
            .bind(entry.correlation_id)
            .bind(entry.source.map(|source| source.kind.as_str()))
            .bind(entry.source.as_ref().and_then(MutationSource::detail_str))
            .bind(entry.version)
            .execute(&mut *self.tx)
            .await?;
        }
        Ok(())
    }

    async fn fields_changed_after(
        &mut self,
        record_id: Uuid,
        after: i64,
    ) -> Result<Vec<String>, ObjectError> {
        Ok(sqlx::query_scalar(
            "SELECT DISTINCT field FROM record_history \
             WHERE tenant_id = $1 AND record_id = $2 AND version > $3 \
               AND field IS NOT NULL ORDER BY field",
        )
        .bind(self.tenant_id)
        .bind(record_id)
        .bind(after)
        .fetch_all(&mut *self.tx)
        .await?)
    }

    async fn append_activity(
        &mut self,
        entries: &[RecordActivity],
        unrecorded: Option<&[String]>,
    ) -> Result<(), ObjectError> {
        for entry in entries {
            sqlx::query(
                "INSERT INTO record_activity (tenant_id, id, record_id, object_id, kind, version, \
                   changed_at, changed_by, correlation_id, source_kind, source_detail, \
                   unrecorded) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)",
            )
            .bind(self.tenant_id)
            .bind(entry.id)
            .bind(entry.record_id)
            .bind(entry.object_id)
            .bind(entry.kind.as_str())
            .bind(entry.version)
            .bind(entry.changed_at)
            .bind(entry.changed_by)
            .bind(entry.correlation_id)
            .bind(entry.source.map(|source| source.kind.as_str()))
            .bind(entry.source.as_ref().and_then(MutationSource::detail_str))
            .bind(unrecorded)
            .execute(&mut *self.tx)
            .await?;
        }
        Ok(())
    }

    async fn unrecorded_after(
        &mut self,
        record_id: Uuid,
        after: i64,
    ) -> Result<Option<BTreeSet<String>>, ObjectError> {
        let rows: Vec<Option<Vec<String>>> = sqlx::query_scalar(
            "SELECT unrecorded FROM record_activity \
             WHERE tenant_id = $1 AND record_id = $2 AND version > $3 \
               AND (unrecorded IS NULL OR unrecorded <> '{}')",
        )
        .bind(self.tenant_id)
        .bind(record_id)
        .bind(after)
        .fetch_all(&mut *self.tx)
        .await?;
        let mut fields = BTreeSet::new();
        for row in rows {
            let Some(row) = row else { return Ok(None) };
            fields.extend(row);
        }
        Ok(Some(fields))
    }

    async fn record_activity(
        &mut self,
        record_id: Uuid,
        before: Option<(i64, Uuid)>,
        limit: u16,
    ) -> Result<Vec<RecordActivity>, ObjectError> {
        let mut sql: QueryBuilder<Postgres> = QueryBuilder::new(
            "SELECT id, record_id, object_id, kind, version, changed_at, changed_by, \
             correlation_id, source_kind, source_detail FROM record_activity WHERE tenant_id = ",
        );
        sql.push_bind(self.tenant_id)
            .push(" AND record_id = ")
            .push_bind(record_id);
        if let Some((version, id)) = before {
            sql.push(" AND (version, id) < (")
                .push_bind(version)
                .push(", ")
                .push_bind(id)
                .push(")");
        }
        sql.push(" ORDER BY version DESC, id DESC LIMIT ")
            .push_bind(i64::from(limit) + 1);
        let rows = sql.build().fetch_all(&mut *self.tx).await?;
        rows.iter()
            .map(|row| {
                Ok(RecordActivity {
                    id: row.try_get("id")?,
                    record_id: row.try_get("record_id")?,
                    object_id: row.try_get("object_id")?,
                    kind: parse(ActivityKind::parse(row.try_get("kind")?))?,
                    version: row.try_get("version")?,
                    changed_at: row.try_get("changed_at")?,
                    changed_by: row.try_get("changed_by")?,
                    correlation_id: row.try_get("correlation_id")?,
                    source: MutationSource::from_parts(
                        row.try_get::<Option<&str>, _>("source_kind")?,
                        row.try_get::<Option<&str>, _>("source_detail")?,
                    ),
                })
            })
            .collect()
    }

    async fn record_history(
        &mut self,
        record_id: Uuid,
        before: Option<(DateTime<Utc>, Uuid)>,
        limit: u16,
    ) -> Result<Vec<HistoryEntry>, ObjectError> {
        let mut sql: QueryBuilder<Postgres> = QueryBuilder::new(
            "SELECT id, record_id, object_id, kind, field, old_value, new_value, changed_at, \
             changed_by, correlation_id, source_kind, source_detail, version FROM record_history \
             WHERE tenant_id = ",
        );
        sql.push_bind(self.tenant_id)
            .push(" AND record_id = ")
            .push_bind(record_id);
        if let Some((at, id)) = before {
            sql.push(" AND (changed_at, id) < (")
                .push_bind(at)
                .push(", ")
                .push_bind(id)
                .push(")");
        }
        sql.push(" ORDER BY changed_at DESC, id DESC LIMIT ")
            .push_bind(i64::from(limit) + 1);
        let rows = sql.build().fetch_all(&mut *self.tx).await?;
        rows.iter()
            .map(|row| {
                Ok(HistoryEntry {
                    id: row.try_get("id")?,
                    record_id: row.try_get("record_id")?,
                    object_id: row.try_get("object_id")?,
                    kind: parse(HistoryKind::parse(row.try_get("kind")?))?,
                    field: row.try_get("field")?,
                    old_value: row.try_get("old_value")?,
                    new_value: row.try_get("new_value")?,
                    changed_at: row.try_get("changed_at")?,
                    changed_by: row.try_get("changed_by")?,
                    correlation_id: row.try_get("correlation_id")?,
                    source: MutationSource::from_parts(
                        row.try_get::<Option<&str>, _>("source_kind")?,
                        row.try_get::<Option<&str>, _>("source_detail")?,
                    ),
                    version: row.try_get("version")?,
                })
            })
            .collect()
    }

    async fn append_change(&mut self, change: &RecordChange) -> Result<i64, ObjectError> {
        let position: i64 = sqlx::query_scalar(
            "INSERT INTO change_counters (tenant_id, last_position) VALUES ($1, 1) \
             ON CONFLICT (tenant_id) DO UPDATE SET last_position = change_counters.last_position + 1 \
             RETURNING last_position",
        )
        .bind(self.tenant_id)
        .fetch_one(&mut *self.tx)
        .await?;
        sqlx::query(
            "INSERT INTO record_changes (tenant_id, position, record_id, object_id, public_id, kind, \
               fields, changed_at, changed_by, correlation_id) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
        )
        .bind(self.tenant_id)
        .bind(position)
        .bind(change.record_id)
        .bind(change.object_id)
        .bind(&change.public_id)
        .bind(change.kind.as_str())
        .bind(json(&change.fields)?)
        .bind(change.changed_at)
        .bind(change.changed_by)
        .bind(change.correlation_id)
        .execute(&mut *self.tx)
        .await?;
        Ok(position)
    }

    async fn changes(&mut self, after: i64, limit: u16) -> Result<Vec<RecordChange>, ObjectError> {
        let rows = sqlx::query(
            "SELECT position, record_id, object_id, public_id, kind, fields, changed_at, changed_by, \
               correlation_id FROM record_changes WHERE tenant_id = $1 AND position > $2 \
             ORDER BY position LIMIT $3",
        )
        .bind(self.tenant_id)
        .bind(after)
        .bind(i64::from(limit))
        .fetch_all(&mut *self.tx)
        .await?;
        rows.iter()
            .map(|row| {
                Ok(RecordChange {
                    position: row.try_get("position")?,
                    record_id: row.try_get("record_id")?,
                    object_id: row.try_get("object_id")?,
                    public_id: row.try_get("public_id")?,
                    kind: parse(ChangeKind::parse(row.try_get("kind")?))?,
                    fields: serde_json::from_value(row.try_get("fields")?)
                        .map_err(|_| ObjectError::Invariant)?,
                    changed_at: row.try_get("changed_at")?,
                    changed_by: row.try_get("changed_by")?,
                    correlation_id: row.try_get("correlation_id")?,
                })
            })
            .collect()
    }

    async fn change_bounds(&mut self) -> Result<(i64, i64), ObjectError> {
        let bounds: Option<(i64, i64)> = sqlx::query_as(
            "SELECT last_position, expired_through FROM change_counters WHERE tenant_id = $1",
        )
        .bind(self.tenant_id)
        .fetch_optional(&mut *self.tx)
        .await?;
        Ok(bounds.unwrap_or((0, 0)))
    }

    async fn bump_metadata_version(&mut self) -> Result<i64, ObjectError> {
        Ok(sqlx::query_scalar(
            "INSERT INTO change_counters (tenant_id, metadata_version) VALUES ($1, 1) \
             ON CONFLICT (tenant_id) DO UPDATE \
             SET metadata_version = change_counters.metadata_version + 1 \
             RETURNING metadata_version",
        )
        .bind(self.tenant_id)
        .fetch_one(&mut *self.tx)
        .await?)
    }

    async fn metadata_version(&mut self) -> Result<i64, ObjectError> {
        let version: Option<i64> =
            sqlx::query_scalar("SELECT metadata_version FROM change_counters WHERE tenant_id = $1")
                .bind(self.tenant_id)
                .fetch_optional(&mut *self.tx)
                .await?;
        Ok(version.unwrap_or(0))
    }

    async fn expire_changes(&mut self, before: DateTime<Utc>) -> Result<u64, ObjectError> {
        let through: Option<i64> = sqlx::query_scalar(
            "SELECT max(position) FROM record_changes WHERE tenant_id = $1 AND changed_at < $2",
        )
        .bind(self.tenant_id)
        .bind(before)
        .fetch_one(&mut *self.tx)
        .await?;
        let Some(through) = through else {
            return Ok(0);
        };
        let removed =
            sqlx::query("DELETE FROM record_changes WHERE tenant_id = $1 AND position <= $2")
                .bind(self.tenant_id)
                .bind(through)
                .execute(&mut *self.tx)
                .await?
                .rows_affected();
        sqlx::query(
            "UPDATE change_counters SET expired_through = greatest(expired_through, $2) WHERE tenant_id = $1",
        )
        .bind(self.tenant_id)
        .bind(through)
        .execute(&mut *self.tx)
        .await?;
        Ok(removed)
    }

    async fn query_records(&mut self, plan: &RecordPlan) -> Result<Vec<Record>, ObjectError> {
        let rendered = sql::records(Dialect::Postgres, self.tenant_id, plan);
        let rows = self.run_query(&rendered).await?;
        rows.iter().map(record_from_row).collect()
    }

    async fn query_aggregate(
        &mut self,
        plan: &AggregatePlan,
    ) -> Result<Vec<Vec<Cell>>, ObjectError> {
        let rendered = sql::aggregate(Dialect::Postgres, self.tenant_id, plan);
        let kinds = plan.output_kinds();
        let rows = self.run_query(&rendered).await?;
        rows.iter()
            .map(|row| {
                kinds
                    .iter()
                    .enumerate()
                    .map(|(index, kind)| {
                        Ok(match kind {
                            CellKind::Text => row
                                .try_get::<Option<String>, _>(index)?
                                .map_or(Cell::Null, Cell::Text),
                            CellKind::Number => row
                                .try_get::<Option<f64>, _>(index)?
                                .map_or(Cell::Null, Cell::Number),
                            CellKind::Int => row
                                .try_get::<Option<i64>, _>(index)?
                                .map_or(Cell::Null, Cell::Int),
                            CellKind::Time => row
                                .try_get::<Option<DateTime<Utc>>, _>(index)?
                                .map_or(Cell::Null, Cell::Time),
                            CellKind::Uuid => row
                                .try_get::<Option<Uuid>, _>(index)?
                                .map_or(Cell::Null, Cell::Uuid),
                        })
                    })
                    .collect()
            })
            .collect()
    }

    async fn search(
        &mut self,
        plan: &crate::search::SearchPlan,
    ) -> Result<Vec<(Record, i64)>, ObjectError> {
        let rendered = sql::search(Dialect::Postgres, self.tenant_id, plan);
        let rows = self.run_query(&rendered).await?;
        rows.iter()
            .map(|row| Ok((record_from_row(row)?, row.try_get::<i64, _>("score")?)))
            .collect()
    }

    async fn validation_rules(
        &mut self,
        object_id: Uuid,
    ) -> Result<Vec<ValidationRule>, ObjectError> {
        let rows = sqlx::query(&format!(
            "SELECT {RULE_COLUMNS} FROM validation_rules WHERE tenant_id = $1 AND object_id = $2 ORDER BY name"
        ))
        .bind(self.tenant_id)
        .bind(object_id)
        .fetch_all(&mut *self.tx)
        .await?;
        let definitions = rows
            .iter()
            .map(rule_from_row)
            .collect::<Result<_, ObjectError>>()?;
        self.spoken(definitions, LabelBook::rule).await
    }

    async fn all_validation_rules(&mut self) -> Result<Vec<ValidationRule>, ObjectError> {
        let rows = sqlx::query(&format!(
            "SELECT {RULE_COLUMNS} FROM validation_rules WHERE tenant_id = $1 ORDER BY object_id, name"
        ))
        .bind(self.tenant_id)
        .fetch_all(&mut *self.tx)
        .await?;
        let definitions = rows
            .iter()
            .map(rule_from_row)
            .collect::<Result<_, ObjectError>>()?;
        self.spoken(definitions, LabelBook::rule).await
    }

    async fn insert_validation_rule(&mut self, rule: &ValidationRule) -> Result<(), ObjectError> {
        self.spoken.check_writes_source()?;
        sqlx::query(
            "INSERT INTO validation_rules (tenant_id, id, object_id, name, description, condition, message, \
             error_field, active, version, created_at, created_by, updated_at, updated_by, owner_plugin) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15)",
        )
        .bind(self.tenant_id)
        .bind(rule.id)
        .bind(rule.object_id)
        .bind(&rule.name)
        .bind(&rule.description)
        .bind(&rule.condition)
        .bind(&rule.message)
        .bind(&rule.error_field)
        .bind(rule.active)
        .bind(rule.version)
        .bind(rule.created_at)
        .bind(rule.created_by)
        .bind(rule.updated_at)
        .bind(rule.updated_by)
        .bind(&rule.owner_plugin)
        .execute(&mut *self.tx)
        .await
        .map_err(|error| {
            if ObjectError::is_unique_violation(&error) {
                ObjectError::Conflict("rules.duplicate_name")
            } else {
                ObjectError::Database(error)
            }
        })?;
        Ok(())
    }

    async fn update_validation_rule(
        &mut self,
        rule: &ValidationRule,
        expected_version: i64,
    ) -> Result<bool, ObjectError> {
        self.spoken.check_writes_source()?;
        let result = sqlx::query(
            "UPDATE validation_rules SET description = $1, condition = $2, message = $3, error_field = $4, \
             active = $5, version = $6, updated_at = $7, updated_by = $8 \
             WHERE tenant_id = $9 AND id = $10 AND version = $11",
        )
        .bind(&rule.description)
        .bind(&rule.condition)
        .bind(&rule.message)
        .bind(&rule.error_field)
        .bind(rule.active)
        .bind(rule.version)
        .bind(rule.updated_at)
        .bind(rule.updated_by)
        .bind(self.tenant_id)
        .bind(rule.id)
        .bind(expected_version)
        .execute(&mut *self.tx)
        .await?;
        Ok(result.rows_affected() == 1)
    }

    async fn delete_validation_rule(
        &mut self,
        rule_id: Uuid,
        expected_version: i64,
    ) -> Result<bool, ObjectError> {
        let result = sqlx::query(
            "DELETE FROM validation_rules WHERE tenant_id = $1 AND id = $2 AND version = $3",
        )
        .bind(self.tenant_id)
        .bind(rule_id)
        .bind(expected_version)
        .execute(&mut *self.tx)
        .await?;
        Ok(result.rows_affected() == 1)
    }

    async fn quick_actions(
        &mut self,
        object_id: Uuid,
    ) -> Result<Vec<crate::QuickAction>, ObjectError> {
        let rows = sqlx::query(&format!(
            "SELECT {QUICK_ACTION_COLUMNS} {QUICK_ACTION_FROM} \
             WHERE q.tenant_id = $1 AND q.object_id = $2 ORDER BY q.position, q.name"
        ))
        .bind(self.tenant_id)
        .bind(object_id)
        .fetch_all(&mut *self.tx)
        .await?;
        let definitions = rows
            .iter()
            .map(quick_action_from_row)
            .collect::<Result<_, ObjectError>>()?;
        self.spoken(definitions, LabelBook::quick_action).await
    }

    async fn quick_actions_targeting(
        &mut self,
        target_object_id: Uuid,
    ) -> Result<Vec<crate::QuickAction>, ObjectError> {
        let rows = sqlx::query(&format!(
            "SELECT {QUICK_ACTION_COLUMNS} {QUICK_ACTION_FROM} \
             WHERE q.tenant_id = $1 AND q.target_object_id = $2 \
             ORDER BY q.object_id, q.position, q.name"
        ))
        .bind(self.tenant_id)
        .bind(target_object_id)
        .fetch_all(&mut *self.tx)
        .await?;
        let definitions = rows
            .iter()
            .map(quick_action_from_row)
            .collect::<Result<_, ObjectError>>()?;
        self.spoken(definitions, LabelBook::quick_action).await
    }

    async fn insert_quick_action(
        &mut self,
        action: &crate::QuickAction,
    ) -> Result<(), ObjectError> {
        self.spoken.check_writes_source()?;
        let (fields, presets, offered_when, message) = quick_action_json(action)?;
        sqlx::query(
            "INSERT INTO quick_actions (tenant_id, id, object_id, name, label, kind, position, \
             target_object_id, target_field, fields, presets, version, created_at, created_by, \
             updated_at, updated_by, offered_when, owner_plugin, message, confirm) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, $20)",
        )
        .bind(self.tenant_id)
        .bind(action.id)
        .bind(action.object_id)
        .bind(&action.name)
        .bind(&action.label)
        .bind(action.kind.as_str())
        .bind(action.position)
        .bind(action.target_object_id)
        .bind(&action.target_field)
        .bind(fields)
        .bind(presets)
        .bind(action.version)
        .bind(action.created_at)
        .bind(action.created_by)
        .bind(action.updated_at)
        .bind(action.updated_by)
        .bind(offered_when)
        .bind(&action.owner_plugin)
        .bind(message)
        .bind(action.confirm)
        .execute(&mut *self.tx)
        .await
        .map_err(|error| {
            if ObjectError::is_unique_violation(&error) {
                ObjectError::Conflict("quick_actions.duplicate_name")
            } else {
                ObjectError::Database(error)
            }
        })?;
        Ok(())
    }

    async fn update_quick_action(
        &mut self,
        action: &crate::QuickAction,
        expected_version: i64,
    ) -> Result<bool, ObjectError> {
        self.spoken.check_writes_source()?;
        let (fields, presets, offered_when, message) = quick_action_json(action)?;
        let result = sqlx::query(
            "UPDATE quick_actions SET label = $1, position = $2, fields = $3, presets = $4, \
             version = $5, updated_at = $6, updated_by = $7, offered_when = $11, \
             message = $12, confirm = $13 \
             WHERE tenant_id = $8 AND id = $9 AND version = $10",
        )
        .bind(&action.label)
        .bind(action.position)
        .bind(fields)
        .bind(presets)
        .bind(action.version)
        .bind(action.updated_at)
        .bind(action.updated_by)
        .bind(self.tenant_id)
        .bind(action.id)
        .bind(expected_version)
        .bind(offered_when)
        .bind(message)
        .bind(action.confirm)
        .execute(&mut *self.tx)
        .await?;
        Ok(result.rows_affected() == 1)
    }

    async fn workspace_settings(
        &mut self,
    ) -> Result<Option<crate::WorkspaceSettings>, ObjectError> {
        type Row = (
            Option<String>,
            Option<String>,
            Option<bool>,
            Option<bool>,
            Option<bool>,
            Option<bool>,
            bool,
            i64,
            DateTime<Utc>,
            Option<Uuid>,
        );
        let row: Option<Row> = sqlx::query_as(
            "SELECT time_zone, default_theme, address_lookup_ios, address_lookup_android, \
             address_lookup_web, address_lookup_saved_ios, contacts_export_ios, version, \
             updated_at, updated_by \
             FROM workspace_settings WHERE tenant_id = $1",
        )
        .bind(self.tenant_id)
        .fetch_optional(&mut *self.tx)
        .await?;
        Ok(row.map(
            |(
                time_zone,
                default_theme,
                ios,
                android,
                web,
                saved_ios,
                contacts_export_ios,
                version,
                updated_at,
                updated_by,
            )| {
                crate::WorkspaceSettings {
                    time_zone,
                    default_theme,
                    address_lookup: crate::AddressLookup {
                        ios,
                        android,
                        web,
                        saved_ios,
                    },
                    contacts_export_ios,
                    version,
                    updated_at: Some(updated_at),
                    updated_by,
                }
            },
        ))
    }

    async fn put_workspace_settings(
        &mut self,
        settings: &crate::WorkspaceSettings,
        expected_version: i64,
    ) -> Result<bool, ObjectError> {
        let updated_at = settings.updated_at.ok_or(ObjectError::Invariant)?;
        let result = if expected_version == 0 {
            sqlx::query(
                "INSERT INTO workspace_settings \
                 (tenant_id, time_zone, default_theme, address_lookup_ios, \
                 address_lookup_android, address_lookup_web, address_lookup_saved_ios, \
                 contacts_export_ios, version, updated_at, updated_by) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11) ON CONFLICT (tenant_id) DO NOTHING",
            )
            .bind(self.tenant_id)
            .bind(settings.time_zone.as_deref())
            .bind(settings.default_theme.as_deref())
            .bind(settings.address_lookup.ios)
            .bind(settings.address_lookup.android)
            .bind(settings.address_lookup.web)
            .bind(settings.address_lookup.saved_ios)
            .bind(settings.contacts_export_ios)
            .bind(settings.version)
            .bind(updated_at)
            .bind(settings.updated_by)
            .execute(&mut *self.tx)
            .await?
        } else {
            sqlx::query(
                "UPDATE workspace_settings SET time_zone = $1, default_theme = $2, \
                 address_lookup_ios = $3, address_lookup_android = $4, \
                 address_lookup_web = $5, address_lookup_saved_ios = $6, \
                 contacts_export_ios = $7, version = $8, updated_at = $9, updated_by = $10 \
                 WHERE tenant_id = $11 AND version = $12",
            )
            .bind(settings.time_zone.as_deref())
            .bind(settings.default_theme.as_deref())
            .bind(settings.address_lookup.ios)
            .bind(settings.address_lookup.android)
            .bind(settings.address_lookup.web)
            .bind(settings.address_lookup.saved_ios)
            .bind(settings.contacts_export_ios)
            .bind(settings.version)
            .bind(updated_at)
            .bind(settings.updated_by)
            .bind(self.tenant_id)
            .bind(expected_version)
            .execute(&mut *self.tx)
            .await?
        };
        Ok(result.rows_affected() == 1)
    }

    async fn draft_settings(&mut self) -> Result<Option<crate::DraftSettings>, ObjectError> {
        let row: Option<(i32, i64, DateTime<Utc>, Option<Uuid>)> = sqlx::query_as(
            "SELECT expiry_days, version, updated_at, updated_by FROM record_draft_settings \
             WHERE tenant_id = $1",
        )
        .bind(self.tenant_id)
        .fetch_optional(&mut *self.tx)
        .await?;
        Ok(row.map(
            |(expiry_days, version, updated_at, updated_by)| crate::DraftSettings {
                expiry_days,
                version,
                updated_at: Some(updated_at),
                updated_by,
            },
        ))
    }

    async fn put_draft_settings(
        &mut self,
        settings: &crate::DraftSettings,
        expected_version: i64,
    ) -> Result<bool, ObjectError> {
        let updated_at = settings.updated_at.ok_or(ObjectError::Invariant)?;
        let result = if expected_version == 0 {
            sqlx::query(
                "INSERT INTO record_draft_settings (tenant_id, expiry_days, version, updated_at, updated_by) \
                 VALUES ($1, $2, $3, $4, $5) ON CONFLICT (tenant_id) DO NOTHING",
            )
            .bind(self.tenant_id)
            .bind(settings.expiry_days)
            .bind(settings.version)
            .bind(updated_at)
            .bind(settings.updated_by)
            .execute(&mut *self.tx)
            .await?
        } else {
            sqlx::query(
                "UPDATE record_draft_settings SET expiry_days = $1, version = $2, updated_at = $3, \
                 updated_by = $4 WHERE tenant_id = $5 AND version = $6",
            )
            .bind(settings.expiry_days)
            .bind(settings.version)
            .bind(updated_at)
            .bind(settings.updated_by)
            .bind(self.tenant_id)
            .bind(expected_version)
            .execute(&mut *self.tx)
            .await?
        };
        Ok(result.rows_affected() == 1)
    }

    async fn delete_quick_action(
        &mut self,
        action_id: Uuid,
        expected_version: i64,
    ) -> Result<bool, ObjectError> {
        let result = sqlx::query(
            "DELETE FROM quick_actions WHERE tenant_id = $1 AND id = $2 AND version = $3",
        )
        .bind(self.tenant_id)
        .bind(action_id)
        .bind(expected_version)
        .execute(&mut *self.tx)
        .await?;
        Ok(result.rows_affected() == 1)
    }

    async fn assistant_settings(
        &mut self,
    ) -> Result<Option<crate::AssistantSettings>, ObjectError> {
        let row = sqlx::query(
            "SELECT enabled, version, updated_at, updated_by FROM assistant_settings \
             WHERE tenant_id = $1",
        )
        .bind(self.tenant_id)
        .fetch_optional(&mut *self.tx)
        .await?;
        row.map(|row| {
            Ok(crate::AssistantSettings {
                enabled: row.try_get("enabled")?,
                version: row.try_get("version")?,
                updated_at: Some(row.try_get("updated_at")?),
                updated_by: row.try_get("updated_by")?,
            })
        })
        .transpose()
    }

    async fn put_assistant_settings(
        &mut self,
        settings: &crate::AssistantSettings,
        expected_version: i64,
    ) -> Result<bool, ObjectError> {
        let updated_at = settings.updated_at.unwrap_or_else(chrono::Utc::now);
        let result = if expected_version == 0 {
            sqlx::query(
                "INSERT INTO assistant_settings (tenant_id, enabled, version, updated_at, updated_by) \
                 VALUES ($1, $2, $3, $4, $5) ON CONFLICT (tenant_id) DO NOTHING",
            )
            .bind(self.tenant_id)
            .bind(settings.enabled)
            .bind(settings.version)
            .bind(updated_at)
            .bind(settings.updated_by)
            .execute(&mut *self.tx)
            .await?
        } else {
            sqlx::query(
                "UPDATE assistant_settings SET enabled = $1, version = $2, updated_at = $3, \
                 updated_by = $4 WHERE tenant_id = $5 AND version = $6",
            )
            .bind(settings.enabled)
            .bind(settings.version)
            .bind(updated_at)
            .bind(settings.updated_by)
            .bind(self.tenant_id)
            .bind(expected_version)
            .execute(&mut *self.tx)
            .await?
        };
        Ok(result.rows_affected() == 1)
    }

    async fn assistant_policies(
        &mut self,
    ) -> Result<Vec<crate::StoredAssistantPolicy>, ObjectError> {
        let rows = sqlx::query(
            "SELECT object_id, exposed, writable, indexable, exclude_name, excluded_field_ids, \
             offered_action_ids, version, updated_at, updated_by \
             FROM assistant_object_policies WHERE tenant_id = $1 ORDER BY object_id",
        )
        .bind(self.tenant_id)
        .fetch_all(&mut *self.tx)
        .await?;
        rows.iter()
            .map(|row| {
                let ids = |column: &str| -> Result<Vec<Uuid>, ObjectError> {
                    let value: Value = row.try_get(column)?;
                    serde_json::from_value(value).map_err(|_| ObjectError::Invariant)
                };
                Ok(crate::StoredAssistantPolicy {
                    object_id: row.try_get("object_id")?,
                    exposed: row.try_get("exposed")?,
                    writable: row.try_get("writable")?,
                    indexable: row.try_get("indexable")?,
                    exclude_name: row.try_get("exclude_name")?,
                    excluded_field_ids: ids("excluded_field_ids")?,
                    offered_action_ids: ids("offered_action_ids")?,
                    version: row.try_get("version")?,
                    updated_at: row.try_get("updated_at")?,
                    updated_by: row.try_get("updated_by")?,
                })
            })
            .collect()
    }

    async fn put_assistant_policy(
        &mut self,
        policy: &crate::StoredAssistantPolicy,
        expected_version: i64,
    ) -> Result<bool, ObjectError> {
        let excluded =
            serde_json::to_value(&policy.excluded_field_ids).map_err(|_| ObjectError::Invariant)?;
        let offered =
            serde_json::to_value(&policy.offered_action_ids).map_err(|_| ObjectError::Invariant)?;
        let result = if expected_version == 0 {
            sqlx::query(
                "INSERT INTO assistant_object_policies (tenant_id, object_id, exposed, writable, \
                 indexable, exclude_name, excluded_field_ids, offered_action_ids, version, \
                 updated_at, updated_by) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11) \
                 ON CONFLICT (tenant_id, object_id) DO NOTHING",
            )
            .bind(self.tenant_id)
            .bind(policy.object_id)
            .bind(policy.exposed)
            .bind(policy.writable)
            .bind(policy.indexable)
            .bind(policy.exclude_name)
            .bind(excluded)
            .bind(offered)
            .bind(policy.version)
            .bind(policy.updated_at)
            .bind(policy.updated_by)
            .execute(&mut *self.tx)
            .await?
        } else {
            sqlx::query(
                "UPDATE assistant_object_policies SET exposed = $1, writable = $2, indexable = $3, \
                 exclude_name = $4, excluded_field_ids = $5, offered_action_ids = $6, version = $7, \
                 updated_at = $8, updated_by = $9 \
                 WHERE tenant_id = $10 AND object_id = $11 AND version = $12",
            )
            .bind(policy.exposed)
            .bind(policy.writable)
            .bind(policy.indexable)
            .bind(policy.exclude_name)
            .bind(excluded)
            .bind(offered)
            .bind(policy.version)
            .bind(policy.updated_at)
            .bind(policy.updated_by)
            .bind(self.tenant_id)
            .bind(policy.object_id)
            .bind(expected_version)
            .execute(&mut *self.tx)
            .await?
        };
        Ok(result.rows_affected() == 1)
    }

    async fn related_actions(
        &mut self,
        object_id: Uuid,
    ) -> Result<Vec<crate::RelatedAction>, ObjectError> {
        let rows = sqlx::query(&format!(
            "SELECT {RELATED_ACTION_COLUMNS} FROM related_actions \
             WHERE tenant_id = $1 AND object_id = $2 ORDER BY field_id, name"
        ))
        .bind(self.tenant_id)
        .bind(object_id)
        .fetch_all(&mut *self.tx)
        .await?;
        let definitions = rows
            .iter()
            .map(related_action_from_row)
            .collect::<Result<_, ObjectError>>()?;
        self.spoken(definitions, LabelBook::related_action).await
    }

    async fn put_related_action(
        &mut self,
        action: &crate::RelatedAction,
    ) -> Result<(), ObjectError> {
        self.spoken.check_writes_source()?;
        let json =
            |value: Result<Value, serde_json::Error>| value.map_err(|_| ObjectError::Invariant);
        sqlx::query(
            "INSERT INTO related_actions (tenant_id, id, object_id, field_id, owner_plugin, name, \
             label, fields, presets, offered_to, created_at, updated_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12) \
             ON CONFLICT (tenant_id, id) DO UPDATE SET label = EXCLUDED.label, \
             fields = EXCLUDED.fields, presets = EXCLUDED.presets, \
             offered_to = EXCLUDED.offered_to, updated_at = EXCLUDED.updated_at",
        )
        .bind(self.tenant_id)
        .bind(action.id)
        .bind(action.object_id)
        .bind(action.field_id)
        .bind(&action.owner_plugin)
        .bind(&action.name)
        .bind(&action.label)
        .bind(json(serde_json::to_value(&action.fields))?)
        .bind(json(serde_json::to_value(&action.presets))?)
        .bind(json(serde_json::to_value(&action.offered_to))?)
        .bind(action.created_at)
        .bind(action.updated_at)
        .execute(&mut *self.tx)
        .await?;
        Ok(())
    }

    async fn delete_related_action(&mut self, id: Uuid) -> Result<(), ObjectError> {
        sqlx::query("DELETE FROM related_actions WHERE tenant_id = $1 AND id = $2")
            .bind(self.tenant_id)
            .bind(id)
            .execute(&mut *self.tx)
            .await?;
        Ok(())
    }

    async fn timeline_sources(&mut self) -> Result<Vec<crate::TimelineSource>, ObjectError> {
        let rows = sqlx::query(&format!(
            "SELECT {TIMELINE_COLUMNS} FROM timeline_sources WHERE tenant_id = $1 ORDER BY object_id"
        ))
        .bind(self.tenant_id)
        .fetch_all(&mut *self.tx)
        .await?;
        rows.iter().map(timeline_from_row).collect()
    }

    async fn put_timeline_source(
        &mut self,
        source: &crate::TimelineSource,
    ) -> Result<(), ObjectError> {
        let (kind, field, value) = timeline_open_columns(source.open.as_ref());
        sqlx::query(
            "INSERT INTO timeline_sources (tenant_id, object_id, owner_plugin, through, \
             date_field_id, open_kind, open_field_id, open_value, created_at, updated_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) \
             ON CONFLICT (tenant_id, object_id) DO UPDATE SET through = EXCLUDED.through, \
             date_field_id = EXCLUDED.date_field_id, open_kind = EXCLUDED.open_kind, \
             open_field_id = EXCLUDED.open_field_id, open_value = EXCLUDED.open_value, \
             updated_at = EXCLUDED.updated_at",
        )
        .bind(self.tenant_id)
        .bind(source.object_id)
        .bind(&source.owner_plugin)
        .bind(serde_json::to_value(&source.through).map_err(|_| ObjectError::Invariant)?)
        .bind(source.date_field_id)
        .bind(kind)
        .bind(field)
        .bind(value)
        .bind(source.created_at)
        .bind(source.updated_at)
        .execute(&mut *self.tx)
        .await?;
        Ok(())
    }

    async fn delete_timeline_source(&mut self, object_id: Uuid) -> Result<(), ObjectError> {
        sqlx::query("DELETE FROM timeline_sources WHERE tenant_id = $1 AND object_id = $2")
            .bind(self.tenant_id)
            .bind(object_id)
            .execute(&mut *self.tx)
            .await?;
        Ok(())
    }

    async fn automations(
        &mut self,
        object_id: Uuid,
    ) -> Result<Vec<crate::Automation>, ObjectError> {
        let rows = sqlx::query(&format!(
            "SELECT {AUTOMATION_COLUMNS} FROM automations WHERE tenant_id = $1 AND object_id = $2 ORDER BY name"
        ))
        .bind(self.tenant_id)
        .bind(object_id)
        .fetch_all(&mut *self.tx)
        .await?;
        rows.iter().map(automation_from_row).collect()
    }

    async fn all_automations(&mut self) -> Result<Vec<crate::Automation>, ObjectError> {
        let rows = sqlx::query(&format!(
            "SELECT {AUTOMATION_COLUMNS} FROM automations WHERE tenant_id = $1 ORDER BY object_id, name"
        ))
        .bind(self.tenant_id)
        .fetch_all(&mut *self.tx)
        .await?;
        rows.iter().map(automation_from_row).collect()
    }

    async fn insert_automation(
        &mut self,
        automation: &crate::Automation,
    ) -> Result<(), ObjectError> {
        sqlx::query(
            "INSERT INTO automations (tenant_id, id, object_id, name, description, trigger, timing, \
             condition, actions, schedule, active, version, created_at, created_by, updated_at, updated_by) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16)",
        )
        .bind(self.tenant_id)
        .bind(automation.id)
        .bind(automation.object_id)
        .bind(&automation.name)
        .bind(&automation.description)
        .bind(automation.trigger.as_str())
        .bind(automation.timing.as_str())
        .bind(&automation.condition)
        .bind(actions_json(automation)?)
        .bind(schedule_json(automation)?)
        .bind(automation.active)
        .bind(automation.version)
        .bind(automation.created_at)
        .bind(automation.created_by)
        .bind(automation.updated_at)
        .bind(automation.updated_by)
        .execute(&mut *self.tx)
        .await
        .map_err(|error| {
            if ObjectError::is_unique_violation(&error) {
                ObjectError::Conflict("automations.duplicate_name")
            } else {
                ObjectError::Database(error)
            }
        })?;
        Ok(())
    }

    async fn update_automation(
        &mut self,
        automation: &crate::Automation,
        expected_version: i64,
    ) -> Result<bool, ObjectError> {
        let result = sqlx::query(
            "UPDATE automations SET description = $1, trigger = $2, condition = $3, actions = $4, \
             schedule = $5, active = $6, version = $7, updated_at = $8, updated_by = $9 \
             WHERE tenant_id = $10 AND id = $11 AND version = $12",
        )
        .bind(&automation.description)
        .bind(automation.trigger.as_str())
        .bind(&automation.condition)
        .bind(actions_json(automation)?)
        .bind(schedule_json(automation)?)
        .bind(automation.active)
        .bind(automation.version)
        .bind(automation.updated_at)
        .bind(automation.updated_by)
        .bind(self.tenant_id)
        .bind(automation.id)
        .bind(expected_version)
        .execute(&mut *self.tx)
        .await?;
        Ok(result.rows_affected() == 1)
    }

    async fn delete_automation(
        &mut self,
        automation_id: Uuid,
        expected_version: i64,
    ) -> Result<bool, ObjectError> {
        let result = sqlx::query(
            "DELETE FROM automations WHERE tenant_id = $1 AND id = $2 AND version = $3",
        )
        .bind(self.tenant_id)
        .bind(automation_id)
        .bind(expected_version)
        .execute(&mut *self.tx)
        .await?;
        Ok(result.rows_affected() == 1)
    }

    async fn enqueue_job(&mut self, job: &crate::AutomationJob) -> Result<(), ObjectError> {
        if job.scheduled {
            let moved = sqlx::query(
                "UPDATE automation_jobs SET due_at = $1, event = $2, actor_id = $3, correlation_id = $4, \
                 depth = $5, updated_at = $6 WHERE tenant_id = $7 AND automation_id = $8 AND record_id = $9 \
                 AND scheduled AND status = 'pending'",
            )
            .bind(job.due_at)
            .bind(job.event.as_str())
            .bind(job.actor_id)
            .bind(job.correlation_id)
            .bind(job.depth)
            .bind(job.updated_at)
            .bind(self.tenant_id)
            .bind(job.automation_id)
            .bind(job.record_id)
            .execute(&mut *self.tx)
            .await?;
            if moved.rows_affected() > 0 {
                return Ok(());
            }
        }
        self.write_job(job, None).await.map(|_| ())
    }

    async fn cancel_scheduled_job(
        &mut self,
        automation_id: Uuid,
        record_id: Uuid,
        at: DateTime<Utc>,
    ) -> Result<u64, ObjectError> {
        let result = sqlx::query(
            "UPDATE automation_jobs SET status = 'cancelled', updated_at = $1 WHERE tenant_id = $2 \
             AND automation_id = $3 AND record_id = $4 AND scheduled AND status = 'pending'",
        )
        .bind(at)
        .bind(self.tenant_id)
        .bind(automation_id)
        .bind(record_id)
        .execute(&mut *self.tx)
        .await?;
        Ok(result.rows_affected())
    }

    async fn job(&mut self, job_id: Uuid) -> Result<Option<crate::AutomationJob>, ObjectError> {
        let row = sqlx::query(&format!(
            "SELECT {JOB_COLUMNS} FROM automation_jobs WHERE tenant_id = $1 AND id = $2"
        ))
        .bind(self.tenant_id)
        .bind(job_id)
        .fetch_optional(&mut *self.tx)
        .await?;
        row.as_ref().map(job_from_row).transpose()
    }

    async fn claim_job(
        &mut self,
        job_id: Uuid,
        now: DateTime<Utc>,
        locked_until: DateTime<Utc>,
    ) -> Result<Option<crate::AutomationJob>, ObjectError> {
        let row = sqlx::query(&format!(
            "UPDATE automation_jobs SET status = 'running', attempts = attempts + 1, locked_until = $1, \
             updated_at = $2 WHERE tenant_id = $3 AND id = $4 AND ((status = 'pending' AND due_at <= $2) \
             OR (status = 'running' AND locked_until < $2)) RETURNING {JOB_COLUMNS}"
        ))
        .bind(locked_until)
        .bind(now)
        .bind(self.tenant_id)
        .bind(job_id)
        .fetch_optional(&mut *self.tx)
        .await?;
        row.as_ref().map(job_from_row).transpose()
    }

    async fn update_job(
        &mut self,
        job: &crate::AutomationJob,
        from: crate::JobStatus,
    ) -> Result<bool, ObjectError> {
        self.write_job(job, Some(from)).await
    }

    async fn automation_jobs(
        &mut self,
        automation_id: Uuid,
        limit: u32,
    ) -> Result<Vec<crate::AutomationJob>, ObjectError> {
        let rows = sqlx::query(&format!(
            "SELECT {JOB_COLUMNS} FROM automation_jobs WHERE tenant_id = $1 AND automation_id = $2 \
             ORDER BY created_at DESC, id DESC LIMIT $3"
        ))
        .bind(self.tenant_id)
        .bind(automation_id)
        .bind(i64::from(limit))
        .fetch_all(&mut *self.tx)
        .await?;
        rows.iter().map(job_from_row).collect()
    }

    async fn due_jobs(&mut self, now: DateTime<Utc>, limit: u32) -> Result<Vec<Uuid>, ObjectError> {
        Ok(sqlx::query_scalar(
            "SELECT id FROM automation_jobs WHERE tenant_id = $1 AND ((status = 'pending' AND due_at <= $2) \
             OR (status = 'running' AND locked_until < $2)) ORDER BY due_at, id LIMIT $3",
        )
        .bind(self.tenant_id)
        .bind(now)
        .bind(i64::from(limit))
        .fetch_all(&mut *self.tx)
        .await?)
    }

    async fn insert_bulk_job(
        &mut self,
        job: &crate::BulkJob,
        rows: &[crate::BulkRow],
    ) -> Result<(), ObjectError> {
        sqlx::query(
            "INSERT INTO bulk_jobs (tenant_id, id, object, operation, status, total, succeeded, failed, \
             actor_id, correlation_id, locked_until, created_at, updated_at, completed_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)",
        )
        .bind(self.tenant_id)
        .bind(job.id)
        .bind(&job.object)
        .bind(job.operation.as_str())
        .bind(job.status.as_str())
        .bind(job.total)
        .bind(job.succeeded)
        .bind(job.failed)
        .bind(job.actor_id)
        .bind(job.correlation_id)
        .bind(job.locked_until)
        .bind(job.created_at)
        .bind(job.updated_at)
        .bind(job.completed_at)
        .execute(&mut *self.tx)
        .await?;
        for row in rows {
            sqlx::query(
                "INSERT INTO bulk_job_rows (tenant_id, job_id, row_index, input, status, record, errors) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7)",
            )
            .bind(self.tenant_id)
            .bind(row.job_id)
            .bind(row.index)
            .bind(&row.input)
            .bind(row.status.as_str())
            .bind(&row.record)
            .bind(&row.errors)
            .execute(&mut *self.tx)
            .await?;
        }
        Ok(())
    }

    async fn bulk_job(&mut self, job_id: Uuid) -> Result<Option<crate::BulkJob>, ObjectError> {
        let row = sqlx::query(&format!(
            "SELECT {BULK_COLUMNS} FROM bulk_jobs WHERE tenant_id = $1 AND id = $2"
        ))
        .bind(self.tenant_id)
        .bind(job_id)
        .fetch_optional(&mut *self.tx)
        .await?;
        row.as_ref().map(bulk_from_row).transpose()
    }

    async fn claim_bulk_job(
        &mut self,
        job_id: Uuid,
        now: DateTime<Utc>,
        locked_until: DateTime<Utc>,
    ) -> Result<Option<crate::BulkJob>, ObjectError> {
        let row = sqlx::query(&format!(
            "UPDATE bulk_jobs SET status = 'running', locked_until = $1, updated_at = $2 \
             WHERE tenant_id = $3 AND id = $4 AND (status = 'queued' OR (status = 'running' AND locked_until < $2)) \
             RETURNING {BULK_COLUMNS}"
        ))
        .bind(locked_until)
        .bind(now)
        .bind(self.tenant_id)
        .bind(job_id)
        .fetch_optional(&mut *self.tx)
        .await?;
        row.as_ref().map(bulk_from_row).transpose()
    }

    async fn update_bulk_job(&mut self, job: &crate::BulkJob) -> Result<bool, ObjectError> {
        let result = sqlx::query(
            "UPDATE bulk_jobs j SET status = $1, locked_until = $2, updated_at = $3, completed_at = $4, \
             succeeded = (SELECT count(*) FROM bulk_job_rows r WHERE r.tenant_id = j.tenant_id \
             AND r.job_id = j.id AND r.status = 'succeeded'), \
             failed = (SELECT count(*) FROM bulk_job_rows r WHERE r.tenant_id = j.tenant_id \
             AND r.job_id = j.id AND r.status = 'failed') \
             WHERE j.tenant_id = $5 AND j.id = $6 AND j.status IN ('queued', 'running') \
             AND ($1 = 'aborted' OR j.status = 'running')",
        )
        .bind(job.status.as_str())
        .bind(job.locked_until)
        .bind(job.updated_at)
        .bind(job.completed_at)
        .bind(self.tenant_id)
        .bind(job.id)
        .execute(&mut *self.tx)
        .await?;
        Ok(result.rows_affected() == 1)
    }

    async fn bulk_rows(
        &mut self,
        job_id: Uuid,
        status: Option<crate::BulkRowStatus>,
        after: Option<i32>,
        limit: u32,
    ) -> Result<Vec<crate::BulkRow>, ObjectError> {
        let rows = sqlx::query(
            "SELECT job_id, row_index, input, status, record, errors FROM bulk_job_rows \
             WHERE tenant_id = $1 AND job_id = $2 AND ($3::text IS NULL OR status = $3) \
             AND row_index > $4 ORDER BY row_index LIMIT $5",
        )
        .bind(self.tenant_id)
        .bind(job_id)
        .bind(status.map(crate::BulkRowStatus::as_str))
        .bind(after.unwrap_or(-1))
        .bind(i64::from(limit))
        .fetch_all(&mut *self.tx)
        .await?;
        rows.iter().map(bulk_row_from_row).collect()
    }

    async fn finish_bulk_row(&mut self, row: &crate::BulkRow) -> Result<bool, ObjectError> {
        let result = sqlx::query(
            "UPDATE bulk_job_rows SET status = $1, record = $2, errors = $3 \
             WHERE tenant_id = $4 AND job_id = $5 AND row_index = $6 AND status = 'pending'",
        )
        .bind(row.status.as_str())
        .bind(&row.record)
        .bind(&row.errors)
        .bind(self.tenant_id)
        .bind(row.job_id)
        .bind(row.index)
        .execute(&mut *self.tx)
        .await?;
        Ok(result.rows_affected() == 1)
    }

    async fn due_bulk_jobs(
        &mut self,
        now: DateTime<Utc>,
        limit: u32,
    ) -> Result<Vec<Uuid>, ObjectError> {
        Ok(sqlx::query_scalar(
            "SELECT id FROM bulk_jobs WHERE tenant_id = $1 AND (status = 'queued' \
             OR (status = 'running' AND locked_until < $2)) ORDER BY updated_at, id LIMIT $3",
        )
        .bind(self.tenant_id)
        .bind(now)
        .bind(i64::from(limit))
        .fetch_all(&mut *self.tx)
        .await?)
    }

    async fn insert_automation_runs(
        &mut self,
        runs: &[crate::AutomationRun],
    ) -> Result<(), ObjectError> {
        for run in runs {
            sqlx::query(
                "INSERT INTO automation_runs (tenant_id, id, automation_id, object_id, record, event, \
                 outcome, detail, saves, ran_at, ran_by, correlation_id) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)",
            )
            .bind(self.tenant_id)
            .bind(run.id)
            .bind(run.automation_id)
            .bind(run.object_id)
            .bind(&run.record)
            .bind(run.event.as_str())
            .bind(run.outcome.as_str())
            .bind(&run.detail)
            .bind(run.saves)
            .bind(run.ran_at)
            .bind(run.ran_by)
            .bind(run.correlation_id)
            .execute(&mut *self.tx)
            .await?;
        }
        Ok(())
    }

    async fn automation_runs(
        &mut self,
        automation_id: Uuid,
        before: Option<(DateTime<Utc>, Uuid)>,
        limit: u32,
    ) -> Result<Vec<crate::AutomationRun>, ObjectError> {
        let rows = match before {
            Some((ran_at, id)) => {
                sqlx::query(&format!(
                    "SELECT {RUN_COLUMNS} FROM automation_runs WHERE tenant_id = $1 AND automation_id = $2 \
                     AND (ran_at, id) < ($3, $4) ORDER BY ran_at DESC, id DESC LIMIT $5"
                ))
                .bind(self.tenant_id)
                .bind(automation_id)
                .bind(ran_at)
                .bind(id)
                .bind(i64::from(limit))
                .fetch_all(&mut *self.tx)
                .await?
            }
            None => {
                sqlx::query(&format!(
                    "SELECT {RUN_COLUMNS} FROM automation_runs WHERE tenant_id = $1 AND automation_id = $2 \
                     ORDER BY ran_at DESC, id DESC LIMIT $3"
                ))
                .bind(self.tenant_id)
                .bind(automation_id)
                .bind(i64::from(limit))
                .fetch_all(&mut *self.tx)
                .await?
            }
        };
        rows.iter().map(run_from_row).collect()
    }

    async fn expire_automation_runs(&mut self, before: DateTime<Utc>) -> Result<u64, ObjectError> {
        let result =
            sqlx::query("DELETE FROM automation_runs WHERE tenant_id = $1 AND ran_at < $2")
                .bind(self.tenant_id)
                .bind(before)
                .execute(&mut *self.tx)
                .await?;
        Ok(result.rows_affected())
    }

    async fn formulas_indexed(&mut self, object_id: Uuid) -> Result<bool, ObjectError> {
        Ok(sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM formula_index_marks WHERE tenant_id = $1 AND object_id = $2)",
        )
        .bind(self.tenant_id)
        .bind(object_id)
        .fetch_one(&mut *self.tx)
        .await?)
    }

    async fn mark_formulas_indexed(&mut self, object_id: Uuid) -> Result<(), ObjectError> {
        sqlx::query(
            "INSERT INTO formula_index_marks (tenant_id, object_id, indexed_at) VALUES ($1, $2, now()) \
             ON CONFLICT (tenant_id, object_id) DO UPDATE SET indexed_at = EXCLUDED.indexed_at",
        )
        .bind(self.tenant_id)
        .bind(object_id)
        .execute(&mut *self.tx)
        .await?;
        Ok(())
    }

    async fn record_ids(&mut self, object_id: Uuid) -> Result<Vec<Uuid>, ObjectError> {
        Ok(sqlx::query_scalar(
            "SELECT id FROM records WHERE tenant_id = $1 AND object_id = $2 ORDER BY id",
        )
        .bind(self.tenant_id)
        .bind(object_id)
        .fetch_all(&mut *self.tx)
        .await?)
    }

    async fn lock_object(&mut self, object_id: Uuid, exclusive: bool) -> Result<(), ObjectError> {
        let mode = if exclusive { "UPDATE" } else { "SHARE" };
        sqlx::query(&format!(
            "SELECT 1 FROM object_definitions WHERE tenant_id = $1 AND id = $2 FOR {mode}"
        ))
        .bind(self.tenant_id)
        .bind(object_id)
        .execute(&mut *self.tx)
        .await?;
        Ok(())
    }

    async fn lock_hierarchy(&mut self, field_id: Uuid) -> Result<(), ObjectError> {
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
            .bind(format!(
                "{ENGINE_CONTEXT}:hierarchy:{}:{field_id}",
                self.tenant_id
            ))
            .execute(&mut *self.tx)
            .await?;
        Ok(())
    }

    async fn hierarchy_height(
        &mut self,
        field_id: Uuid,
        record_id: Uuid,
        limit: usize,
    ) -> Result<usize, ObjectError> {
        let limit = i32::try_from(limit).map_err(|_| ObjectError::Invariant)?;
        // Bounded by `limit`, so a cycle stored before the field formed a
        // hierarchy still ends.
        let height: i32 = sqlx::query_scalar(
            "WITH RECURSIVE below (id, level) AS ( \
               SELECT record_id, 1 FROM record_references \
                WHERE tenant_id = $1 AND field_id = $2 AND target_id = $3 \
               UNION ALL \
               SELECT rr.record_id, below.level + 1 FROM record_references rr \
                 JOIN below ON rr.target_id = below.id \
                WHERE rr.tenant_id = $1 AND rr.field_id = $2 AND below.level < $4) \
             SELECT coalesce(max(level), 0) FROM below",
        )
        .bind(self.tenant_id)
        .bind(field_id)
        .bind(record_id)
        .bind(limit)
        .fetch_one(&mut *self.tx)
        .await?;
        usize::try_from(height).map_err(|_| ObjectError::Invariant)
    }

    async fn lock_record(&mut self, record_id: Uuid, exclusive: bool) -> Result<(), ObjectError> {
        let mode = if exclusive { "UPDATE" } else { "SHARE" };
        sqlx::query(&format!(
            "SELECT 1 FROM records WHERE tenant_id = $1 AND id = $2 FOR {mode}"
        ))
        .bind(self.tenant_id)
        .bind(record_id)
        .execute(&mut *self.tx)
        .await?;
        Ok(())
    }

    async fn guarded_field_count(&mut self, object_id: Uuid) -> Result<usize, ObjectError> {
        let count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM field_definitions WHERE tenant_id = $1 AND object_id = $2 \
             AND field_type IN ('master_detail', 'rollup') AND status = 'active'",
        )
        .bind(self.tenant_id)
        .bind(object_id)
        .fetch_one(&mut *self.tx)
        .await?;
        usize::try_from(count).map_err(|_| ObjectError::Invariant)
    }

    async fn rollup_value(
        &mut self,
        query: &RollupQuery,
    ) -> Result<Option<IndexValue>, ObjectError> {
        let details = "FROM record_references rr JOIN records d \
             ON d.tenant_id = rr.tenant_id AND d.id = rr.record_id";
        let filter = "rr.tenant_id = $1 AND rr.field_id = $2 AND rr.target_id = $3 \
             AND d.deleted_at IS NULL";
        let (function, field) = match (query.function, query.field) {
            (RollupFunction::Count, _) => {
                let count: i64 =
                    sqlx::query_scalar(&format!("SELECT count(*) {details} WHERE {filter}"))
                        .bind(self.tenant_id)
                        .bind(query.relationship_id)
                        .bind(query.master_id)
                        .fetch_one(&mut *self.tx)
                        .await?;
                return Ok(Some(IndexValue::Number(count as f64)));
            }
            (_, None) => return Err(ObjectError::Invariant),
            (RollupFunction::Sum, Some(field)) => ("sum", field),
            (RollupFunction::Min, Some(field)) => ("min", field),
            (RollupFunction::Max, Some(field)) => ("max", field),
        };
        let (field_id, time) = field;
        let column = if time { "time_value" } else { "number_value" };
        let sql = format!(
            "SELECT {function}(i.{column}) {details} JOIN record_index i \
             ON i.tenant_id = rr.tenant_id AND i.record_id = rr.record_id AND i.field_id = $4 \
             WHERE {filter}"
        );
        let value = if time {
            sqlx::query_scalar::<_, Option<DateTime<Utc>>>(&sql)
                .bind(self.tenant_id)
                .bind(query.relationship_id)
                .bind(query.master_id)
                .bind(field_id)
                .fetch_one(&mut *self.tx)
                .await?
                .map(IndexValue::Time)
        } else {
            sqlx::query_scalar::<_, Option<f64>>(&sql)
                .bind(self.tenant_id)
                .bind(query.relationship_id)
                .bind(query.master_id)
                .bind(field_id)
                .fetch_one(&mut *self.tx)
                .await?
                .map(IndexValue::Number)
        };
        Ok(value)
    }

    async fn reports(&mut self) -> Result<Vec<crate::Report>, ObjectError> {
        let rows = sqlx::query(&format!(
            "SELECT {REPORT_COLUMNS} FROM reports WHERE tenant_id = $1 ORDER BY id"
        ))
        .bind(self.tenant_id)
        .fetch_all(&mut *self.tx)
        .await?;
        let definitions = rows
            .iter()
            .map(report_from_row)
            .collect::<Result<_, ObjectError>>()?;
        self.spoken(definitions, LabelBook::report).await
    }

    async fn report(&mut self, id: Uuid) -> Result<Option<crate::Report>, ObjectError> {
        let mut report = sqlx::query(&format!(
            "SELECT {REPORT_COLUMNS} FROM reports WHERE tenant_id = $1 AND id = $2"
        ))
        .bind(self.tenant_id)
        .bind(id)
        .fetch_optional(&mut *self.tx)
        .await?
        .as_ref()
        .map(report_from_row)
        .transpose()?;
        if let (Some(report), Some(book)) = (&mut report, self.labels().await?) {
            book.report(report);
        }
        Ok(report)
    }

    async fn insert_report(&mut self, report: &crate::Report) -> Result<(), ObjectError> {
        self.spoken.check_writes_source()?;
        sqlx::query(
            "INSERT INTO reports (tenant_id, id, name, description, query, chart, label_column, \
               value_column, visibility, owner_id, version, created_at, created_by, updated_at, updated_by, \
               owner_plugin, plugin_report, plugin_version, suspended) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19)",
        )
        .bind(self.tenant_id)
        .bind(report.id)
        .bind(&report.name)
        .bind(&report.description)
        .bind(&report.query)
        .bind(report.chart.as_str())
        .bind(&report.label_column)
        .bind(&report.value_column)
        .bind(report.visibility.as_str())
        .bind(report.owner_id)
        .bind(report.version)
        .bind(report.created_at)
        .bind(report.created_by)
        .bind(report.updated_at)
        .bind(report.updated_by)
        .bind(&report.owner_plugin)
        .bind(&report.plugin_report)
        .bind(report.plugin_version)
        .bind(report.suspended)
        .execute(&mut *self.tx)
        .await?;
        Ok(())
    }

    async fn update_report(
        &mut self,
        report: &crate::Report,
        expected_version: i64,
    ) -> Result<bool, ObjectError> {
        self.spoken.check_writes_source()?;
        let updated = sqlx::query(
            "UPDATE reports SET name = $3, description = $4, query = $5, chart = $6, \
               label_column = $7, value_column = $8, visibility = $9, version = $10, \
               updated_at = $11, updated_by = $12, plugin_version = $14 \
             WHERE tenant_id = $1 AND id = $2 AND version = $13",
        )
        .bind(self.tenant_id)
        .bind(report.id)
        .bind(&report.name)
        .bind(&report.description)
        .bind(&report.query)
        .bind(report.chart.as_str())
        .bind(&report.label_column)
        .bind(&report.value_column)
        .bind(report.visibility.as_str())
        .bind(report.version)
        .bind(report.updated_at)
        .bind(report.updated_by)
        .bind(expected_version)
        .bind(report.plugin_version)
        .execute(&mut *self.tx)
        .await?
        .rows_affected();
        Ok(updated == 1)
    }

    async fn app_report_cards(&mut self) -> Result<Vec<crate::AppReportCard>, ObjectError> {
        let rows = sqlx::query(
            "SELECT app_id, report_id, position, added_at, added_by FROM app_report_cards \
             WHERE tenant_id = $1 ORDER BY app_id, position, report_id",
        )
        .bind(self.tenant_id)
        .fetch_all(&mut *self.tx)
        .await?;
        rows.iter()
            .map(|row| {
                Ok(crate::AppReportCard {
                    app_id: row.try_get("app_id")?,
                    report_id: row.try_get("report_id")?,
                    position: row.try_get("position")?,
                    added_at: row.try_get("added_at")?,
                    added_by: row.try_get("added_by")?,
                })
            })
            .collect()
    }

    async fn insert_app_report_card(
        &mut self,
        card: &crate::AppReportCard,
    ) -> Result<(), ObjectError> {
        sqlx::query(
            "INSERT INTO app_report_cards (tenant_id, app_id, report_id, position, added_at, added_by) \
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(self.tenant_id)
        .bind(&card.app_id)
        .bind(card.report_id)
        .bind(card.position)
        .bind(card.added_at)
        .bind(card.added_by)
        .execute(&mut *self.tx)
        .await
        .map_err(|error| conflict_on_unique(error, "apps.card_exists"))?;
        Ok(())
    }

    async fn delete_app_report_card(
        &mut self,
        app_id: &str,
        report_id: Uuid,
    ) -> Result<bool, ObjectError> {
        let deleted = sqlx::query(
            "DELETE FROM app_report_cards WHERE tenant_id = $1 AND app_id = $2 AND report_id = $3",
        )
        .bind(self.tenant_id)
        .bind(app_id)
        .bind(report_id)
        .execute(&mut *self.tx)
        .await?
        .rows_affected();
        Ok(deleted == 1)
    }

    async fn delete_report_cards(&mut self, report_id: Uuid) -> Result<(), ObjectError> {
        sqlx::query("DELETE FROM app_report_cards WHERE tenant_id = $1 AND report_id = $2")
            .bind(self.tenant_id)
            .bind(report_id)
            .execute(&mut *self.tx)
            .await?;
        Ok(())
    }

    async fn dashboard_layout(
        &mut self,
        user_id: Uuid,
        app_id: &str,
    ) -> Result<Option<crate::DashboardLayout>, ObjectError> {
        let row = sqlx::query(
            "SELECT widgets, hidden, updated_at FROM dashboard_layouts \
             WHERE tenant_id = $1 AND user_id = $2 AND app_id = $3",
        )
        .bind(self.tenant_id)
        .bind(user_id)
        .bind(app_id)
        .fetch_optional(&mut *self.tx)
        .await?;
        row.map(|row| {
            let widgets: Value = row.try_get("widgets")?;
            let hidden: Value = row.try_get("hidden")?;
            Ok(crate::DashboardLayout {
                app_id: app_id.to_owned(),
                widgets: serde_json::from_value(widgets).map_err(|_| ObjectError::Invariant)?,
                hidden: serde_json::from_value(hidden).map_err(|_| ObjectError::Invariant)?,
                updated_at: row.try_get("updated_at")?,
            })
        })
        .transpose()
    }

    async fn put_dashboard_layout(
        &mut self,
        user_id: Uuid,
        layout: &crate::DashboardLayout,
    ) -> Result<(), ObjectError> {
        let widgets = serde_json::to_value(&layout.widgets).map_err(|_| ObjectError::Invariant)?;
        let hidden = serde_json::to_value(&layout.hidden).map_err(|_| ObjectError::Invariant)?;
        sqlx::query(
            "INSERT INTO dashboard_layouts (tenant_id, user_id, app_id, widgets, hidden, updated_at) \
             VALUES ($1, $2, $3, $4, $5, $6) \
             ON CONFLICT (tenant_id, user_id, app_id) DO UPDATE SET \
             widgets = excluded.widgets, hidden = excluded.hidden, updated_at = excluded.updated_at",
        )
        .bind(self.tenant_id)
        .bind(user_id)
        .bind(&layout.app_id)
        .bind(widgets)
        .bind(hidden)
        .bind(layout.updated_at)
        .execute(&mut *self.tx)
        .await?;
        Ok(())
    }

    async fn delete_dashboard_layout(
        &mut self,
        user_id: Uuid,
        app_id: &str,
    ) -> Result<bool, ObjectError> {
        let deleted = sqlx::query(
            "DELETE FROM dashboard_layouts WHERE tenant_id = $1 AND user_id = $2 AND app_id = $3",
        )
        .bind(self.tenant_id)
        .bind(user_id)
        .bind(app_id)
        .execute(&mut *self.tx)
        .await?
        .rows_affected();
        Ok(deleted == 1)
    }

    async fn personal_widgets(
        &mut self,
        user_id: Uuid,
        app_id: Option<&str>,
    ) -> Result<Vec<crate::PersonalWidget>, ObjectError> {
        let rows = sqlx::query(
            "SELECT id, app_id, kind, label, query, fields, compare, created_at, updated_at \
             FROM personal_widgets WHERE tenant_id = $1 AND user_id = $2 \
             AND ($3::text IS NULL OR app_id = $3) ORDER BY created_at, id",
        )
        .bind(self.tenant_id)
        .bind(user_id)
        .bind(app_id)
        .fetch_all(&mut *self.tx)
        .await?;
        rows.iter().map(postgres_personal_widget).collect()
    }

    async fn personal_widget(
        &mut self,
        user_id: Uuid,
        id: Uuid,
    ) -> Result<Option<crate::PersonalWidget>, ObjectError> {
        let row = sqlx::query(
            "SELECT id, app_id, kind, label, query, fields, compare, created_at, updated_at \
             FROM personal_widgets WHERE tenant_id = $1 AND user_id = $2 AND id = $3",
        )
        .bind(self.tenant_id)
        .bind(user_id)
        .bind(id)
        .fetch_optional(&mut *self.tx)
        .await?;
        row.as_ref().map(postgres_personal_widget).transpose()
    }

    async fn insert_personal_widget(
        &mut self,
        user_id: Uuid,
        widget: &crate::PersonalWidget,
    ) -> Result<(), ObjectError> {
        let fields = serde_json::to_value(&widget.fields).map_err(|_| ObjectError::Invariant)?;
        let compare = widget
            .compare
            .as_ref()
            .map(|compare| serde_json::to_value(compare).map_err(|_| ObjectError::Invariant))
            .transpose()?;
        sqlx::query(
            "INSERT INTO personal_widgets \
             (tenant_id, id, user_id, app_id, kind, label, query, fields, compare, created_at, updated_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
        )
        .bind(self.tenant_id)
        .bind(widget.id)
        .bind(user_id)
        .bind(&widget.app_id)
        .bind(widget.kind.as_str())
        .bind(&widget.label)
        .bind(&widget.query)
        .bind(fields)
        .bind(compare)
        .bind(widget.created_at)
        .bind(widget.updated_at)
        .execute(&mut *self.tx)
        .await?;
        Ok(())
    }

    async fn update_personal_widget(
        &mut self,
        user_id: Uuid,
        widget: &crate::PersonalWidget,
    ) -> Result<bool, ObjectError> {
        let fields = serde_json::to_value(&widget.fields).map_err(|_| ObjectError::Invariant)?;
        let compare = widget
            .compare
            .as_ref()
            .map(|compare| serde_json::to_value(compare).map_err(|_| ObjectError::Invariant))
            .transpose()?;
        let updated = sqlx::query(
            "UPDATE personal_widgets SET kind = $4, label = $5, query = $6, fields = $7, \
             compare = $8, updated_at = $9 WHERE tenant_id = $1 AND user_id = $2 AND id = $3",
        )
        .bind(self.tenant_id)
        .bind(user_id)
        .bind(widget.id)
        .bind(widget.kind.as_str())
        .bind(&widget.label)
        .bind(&widget.query)
        .bind(fields)
        .bind(compare)
        .bind(widget.updated_at)
        .execute(&mut *self.tx)
        .await?
        .rows_affected();
        Ok(updated == 1)
    }

    async fn delete_personal_widget(
        &mut self,
        user_id: Uuid,
        id: Uuid,
    ) -> Result<bool, ObjectError> {
        let deleted = sqlx::query(
            "DELETE FROM personal_widgets WHERE tenant_id = $1 AND user_id = $2 AND id = $3",
        )
        .bind(self.tenant_id)
        .bind(user_id)
        .bind(id)
        .execute(&mut *self.tx)
        .await?
        .rows_affected();
        Ok(deleted == 1)
    }

    async fn delete_report(
        &mut self,
        id: Uuid,
        expected_version: i64,
    ) -> Result<bool, ObjectError> {
        let deleted =
            sqlx::query("DELETE FROM reports WHERE tenant_id = $1 AND id = $2 AND version = $3")
                .bind(self.tenant_id)
                .bind(id)
                .bind(expected_version)
                .execute(&mut *self.tx)
                .await?
                .rows_affected();
        Ok(deleted == 1)
    }

    async fn set_plugin_reports_suspended(
        &mut self,
        plugin_id: &str,
        suspended: bool,
    ) -> Result<(), ObjectError> {
        sqlx::query("UPDATE reports SET suspended = $3 WHERE tenant_id = $1 AND owner_plugin = $2")
            .bind(self.tenant_id)
            .bind(plugin_id)
            .bind(suspended)
            .execute(&mut *self.tx)
            .await?;
        Ok(())
    }

    async fn plugin_report_removed(
        &mut self,
        plugin_id: &str,
        report: &str,
    ) -> Result<bool, ObjectError> {
        Ok(sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM plugin_report_removals \
             WHERE tenant_id = $1 AND plugin_id = $2 AND report = $3)",
        )
        .bind(self.tenant_id)
        .bind(plugin_id)
        .bind(report)
        .fetch_one(&mut *self.tx)
        .await?)
    }

    async fn remove_plugin_report(
        &mut self,
        plugin_id: &str,
        report: &str,
        at: chrono::DateTime<chrono::Utc>,
    ) -> Result<(), ObjectError> {
        sqlx::query(
            "INSERT INTO plugin_report_removals (tenant_id, plugin_id, report, removed_at) \
             VALUES ($1, $2, $3, $4) ON CONFLICT DO NOTHING",
        )
        .bind(self.tenant_id)
        .bind(plugin_id)
        .bind(report)
        .bind(at)
        .execute(&mut *self.tx)
        .await?;
        Ok(())
    }

    async fn put_allowlist_offers(
        &mut self,
        field_id: Uuid,
        names: &[String],
    ) -> Result<(), ObjectError> {
        sqlx::query(
            "DELETE FROM field_allowlist_offers WHERE tenant_id = $1 AND field_id = $2 \
             AND offered_at IS NULL AND NOT (object_api_name = ANY($3))",
        )
        .bind(self.tenant_id)
        .bind(field_id)
        .bind(names)
        .execute(&mut *self.tx)
        .await?;
        for name in names {
            sqlx::query(
                "INSERT INTO field_allowlist_offers (tenant_id, field_id, object_api_name) \
                 VALUES ($1, $2, $3) ON CONFLICT DO NOTHING",
            )
            .bind(self.tenant_id)
            .bind(field_id)
            .bind(name)
            .execute(&mut *self.tx)
            .await?;
        }
        Ok(())
    }

    async fn object_by_resource(
        &mut self,
        resource: &str,
    ) -> Result<Option<ObjectDefinition>, ObjectError> {
        self.object_where("resource = $2 AND status = 'active'", resource.to_owned())
            .await
    }

    async fn suspended_field(
        &mut self,
        object_id: Uuid,
        api_name: &str,
    ) -> Result<Option<FieldDefinition>, ObjectError> {
        let row = sqlx::query(&format!(
            "SELECT {FIELD_COLUMNS} {FIELD_FROM} \
             WHERE f.tenant_id = $1 AND f.object_id = $2 AND f.api_name = $3 \
               AND f.status = 'active' AND f.suspended"
        ))
        .bind(self.tenant_id)
        .bind(object_id)
        .bind(api_name)
        .fetch_optional(&mut *self.tx)
        .await?;
        let mut field = row.as_ref().map(field_from_row).transpose()?;
        if let (Some(field), Some(book)) = (&mut field, self.labels().await?) {
            book.field(field);
        }
        Ok(field)
    }

    async fn retired_fields(&mut self, _: Uuid) -> Result<Vec<FieldDefinition>, ObjectError> {
        Err(ObjectError::Conflict("replica.unsupported"))
    }

    async fn scrub_field_values(
        &mut self,
        _: &ObjectDefinition,
        _: &FieldDefinition,
        _: Uuid,
    ) -> Result<(), ObjectError> {
        Err(ObjectError::Conflict("replica.unsupported"))
    }

    async fn unsent_edit_records(&mut self, _: Uuid) -> Result<Vec<Uuid>, ObjectError> {
        Err(ObjectError::Conflict("replica.unsupported"))
    }

    async fn forget_field_edit(&mut self, _: Uuid, _: &str) -> Result<(), ObjectError> {
        Err(ObjectError::Conflict("replica.unsupported"))
    }

    async fn retired_fields_scrubbed(&mut self) -> Result<bool, ObjectError> {
        Err(ObjectError::Conflict("replica.unsupported"))
    }

    async fn set_retired_fields_scrubbed(&mut self) -> Result<(), ObjectError> {
        Err(ObjectError::Conflict("replica.unsupported"))
    }

    async fn set_extension_fields_suspended(
        &mut self,
        plugin_id: &str,
        suspended: bool,
    ) -> Result<Vec<Uuid>, ObjectError> {
        let changed: Vec<Uuid> = sqlx::query_scalar(
            "UPDATE field_definitions f SET suspended = $3, version = f.version + 1, updated_at = now() \
             FROM object_definitions o \
             WHERE f.tenant_id = $1 AND o.tenant_id = f.tenant_id AND o.id = f.object_id \
               AND f.status = 'active' AND f.suspended <> $3 AND f.origin = 'plugin' \
               AND starts_with(f.api_name, $2 || ':') \
               AND o.owner_plugin IS DISTINCT FROM $2 \
             RETURNING f.object_id",
        )
        .bind(self.tenant_id)
        .bind(plugin_id)
        .bind(suspended)
        .fetch_all(&mut *self.tx)
        .await?;
        let mut objects = changed;
        objects.sort_unstable();
        objects.dedup();
        Ok(objects)
    }

    async fn put_plugin_extensions(
        &mut self,
        plugin_id: &str,
        declarations: &Value,
    ) -> Result<(), ObjectError> {
        sqlx::query(
            "INSERT INTO plugin_extensions (tenant_id, plugin_id, declarations) VALUES ($1, $2, $3) \
             ON CONFLICT (tenant_id, plugin_id) DO UPDATE SET \
               declarations = EXCLUDED.declarations, updated_at = now()",
        )
        .bind(self.tenant_id)
        .bind(plugin_id)
        .bind(declarations)
        .execute(&mut *self.tx)
        .await?;
        Ok(())
    }

    async fn set_plugin_extensions_suspended(
        &mut self,
        plugin_id: &str,
        suspended: bool,
    ) -> Result<(), ObjectError> {
        sqlx::query(
            "UPDATE plugin_extensions SET suspended = $3, updated_at = now() \
             WHERE tenant_id = $1 AND plugin_id = $2",
        )
        .bind(self.tenant_id)
        .bind(plugin_id)
        .bind(suspended)
        .execute(&mut *self.tx)
        .await?;
        Ok(())
    }

    async fn plugin_extensions(&mut self) -> Result<Vec<(String, Value, bool)>, ObjectError> {
        Ok(sqlx::query_as(
            "SELECT plugin_id, declarations, suspended FROM plugin_extensions \
             WHERE tenant_id = $1 ORDER BY plugin_id",
        )
        .bind(self.tenant_id)
        .fetch_all(&mut *self.tx)
        .await?)
    }

    async fn pending_allowlist_offers(&mut self) -> Result<Vec<(Uuid, Uuid, String)>, ObjectError> {
        let rows: Vec<(Uuid, Uuid, String)> = sqlx::query_as(
            "SELECT f.object_id, o.field_id, o.object_api_name \
             FROM field_allowlist_offers o \
             JOIN field_definitions f ON f.tenant_id = o.tenant_id AND f.id = o.field_id \
             WHERE o.tenant_id = $1 AND o.offered_at IS NULL \
             ORDER BY o.field_id, o.object_api_name",
        )
        .bind(self.tenant_id)
        .fetch_all(&mut *self.tx)
        .await?;
        Ok(rows)
    }

    async fn mark_allowlist_offered(
        &mut self,
        field_id: Uuid,
        object: &str,
        at: chrono::DateTime<chrono::Utc>,
    ) -> Result<(), ObjectError> {
        sqlx::query(
            "UPDATE field_allowlist_offers SET offered_at = $4 \
             WHERE tenant_id = $1 AND field_id = $2 AND object_api_name = $3",
        )
        .bind(self.tenant_id)
        .bind(field_id)
        .bind(object)
        .bind(at)
        .execute(&mut *self.tx)
        .await?;
        Ok(())
    }

    async fn has_records(&mut self, object_id: Uuid) -> Result<bool, ObjectError> {
        Ok(sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM records WHERE tenant_id = $1 AND object_id = $2)",
        )
        .bind(self.tenant_id)
        .bind(object_id)
        .fetch_one(&mut *self.tx)
        .await?)
    }

    async fn master_links(&mut self) -> Result<Vec<(Uuid, Uuid)>, ObjectError> {
        Ok(sqlx::query_as(
            "SELECT object_id, reference_object_id FROM field_definitions \
             WHERE tenant_id = $1 AND field_type = 'master_detail' AND status = 'active' \
             ORDER BY object_id, id",
        )
        .bind(self.tenant_id)
        .fetch_all(&mut *self.tx)
        .await?)
    }

    async fn set_deleted_with(
        &mut self,
        record_id: Uuid,
        root: Option<Uuid>,
    ) -> Result<(), ObjectError> {
        sqlx::query("UPDATE records SET deleted_with = $3 WHERE tenant_id = $1 AND id = $2")
            .bind(self.tenant_id)
            .bind(record_id)
            .bind(root)
            .execute(&mut *self.tx)
            .await?;
        Ok(())
    }

    async fn deleted_with(&mut self, root: Uuid) -> Result<Vec<Uuid>, ObjectError> {
        Ok(sqlx::query_scalar(
            "SELECT id FROM records WHERE tenant_id = $1 AND deleted_with = $2 \
             AND deleted_at IS NOT NULL ORDER BY id",
        )
        .bind(self.tenant_id)
        .bind(root)
        .fetch_all(&mut *self.tx)
        .await?)
    }

    async fn append_evidence(
        &mut self,
        audit: &AuditEvent,
        event: &EventEnvelope,
    ) -> Result<(), ObjectError> {
        platform_audit::append_in_transaction(&mut self.tx, audit).await?;
        platform_outbox::append_in_transaction(&mut self.tx, event).await?;
        Ok(())
    }

    async fn append_audit(&mut self, audit: &AuditEvent) -> Result<(), ObjectError> {
        platform_audit::append_in_transaction(&mut self.tx, audit).await?;
        Ok(())
    }

    async fn purge_candidates(
        &mut self,
        before: DateTime<Utc>,
        after: Option<(DateTime<Utc>, Uuid)>,
        limit: u32,
    ) -> Result<Vec<(Uuid, DateTime<Utc>)>, ObjectError> {
        let (deleted_at, id) = after.unzip();
        Ok(sqlx::query_as(
            "SELECT id, deleted_at FROM records WHERE tenant_id = $1 AND deleted_at IS NOT NULL \
             AND deleted_at < $2 AND (deleted_at, id) > (coalesce($3, '-infinity'::timestamptz), \
               coalesce($4, '00000000-0000-0000-0000-000000000000'::uuid)) \
             ORDER BY deleted_at, id LIMIT $5",
        )
        .bind(self.tenant_id)
        .bind(before)
        .bind(deleted_at)
        .bind(id)
        .bind(i64::from(limit))
        .fetch_all(&mut *self.tx)
        .await?)
    }

    async fn hides_objects(&mut self) -> Result<bool, ObjectError> {
        Ok(sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM object_definitions WHERE tenant_id = $1 AND suspended)",
        )
        .bind(self.tenant_id)
        .fetch_one(&mut *self.tx)
        .await?)
    }

    async fn held_in_bin(&mut self) -> Result<BTreeSet<Uuid>, ObjectError> {
        let ids: Vec<Uuid> = sqlx::query_scalar(HELD_IN_BIN)
            .bind(self.tenant_id)
            .fetch_all(&mut *self.tx)
            .await?;
        Ok(ids.into_iter().collect())
    }

    async fn bin_ties(&mut self, ids: &[Uuid]) -> Result<Vec<super::BinTie>, ObjectError> {
        let rows: Vec<(Uuid, Option<Uuid>, bool)> = sqlx::query_as(BIN_TIES)
            .bind(self.tenant_id)
            .bind(ids)
            .fetch_all(&mut *self.tx)
            .await?;
        Ok(rows
            .into_iter()
            .map(|(record, other, hidden)| super::BinTie {
                record,
                other,
                hidden,
            })
            .collect())
    }

    async fn bin_details(&mut self, ids: &[Uuid]) -> Result<Vec<super::BinDetail>, ObjectError> {
        let rows: Vec<(Uuid, Uuid, DateTime<Utc>)> = sqlx::query_as(BIN_DETAILS)
            .bind(self.tenant_id)
            .bind(ids)
            .fetch_all(&mut *self.tx)
            .await?;
        Ok(rows
            .into_iter()
            .map(|(detail, master, master_deleted_at)| super::BinDetail {
                detail,
                master,
                master_deleted_at,
            })
            .collect())
    }

    async fn bin_contents(&mut self, before: DateTime<Utc>) -> Result<Vec<BinEntry>, ObjectError> {
        let rows: Vec<(Uuid, i64, bool, bool, bool)> = sqlx::query_as(BIN_CONTENTS)
            .bind(self.tenant_id)
            .bind(before)
            .fetch_all(&mut *self.tx)
            .await?;
        Ok(rows
            .into_iter()
            .map(|(id, version, kept, active, linked)| BinEntry {
                id,
                version,
                kept,
                active,
                linked,
            })
            .collect())
    }

    async fn bin_page(&mut self, plan: &BinPlan) -> Result<Vec<BinRecord>, ObjectError> {
        let rendered = bin::page(Dialect::Postgres, self.tenant_id, plan);
        let rows = self.run_query(&rendered).await?;
        rows.iter().map(bin_record).collect()
    }

    async fn bin_types(&mut self, scope: &BinScope) -> Result<Vec<Uuid>, ObjectError> {
        let rendered = bin::types(Dialect::Postgres, self.tenant_id, scope);
        let rows = self.run_query(&rendered).await?;
        rows.iter()
            .map(|row| Ok(row.try_get("object_id")?))
            .collect()
    }

    async fn bin_linked(
        &mut self,
        scope: &BinScope,
        roots: &[Uuid],
    ) -> Result<BTreeMap<Uuid, i64>, ObjectError> {
        let rendered = bin::linked(Dialect::Postgres, self.tenant_id, scope, roots);
        let rows = self.run_query(&rendered).await?;
        rows.iter()
            .map(|row| Ok((row.try_get("root")?, row.try_get("records")?)))
            .collect()
    }

    async fn bin_masters(
        &mut self,
        scope: &BinScope,
        details: &[Uuid],
        fields: &[Uuid],
    ) -> Result<Vec<BinMaster>, ObjectError> {
        let rendered = bin::masters(Dialect::Postgres, self.tenant_id, scope, details, fields);
        let rows = self.run_query(&rendered).await?;
        rows.iter().map(bin_master).collect()
    }

    async fn claim_purge(
        &mut self,
        record_id: Uuid,
        before: Option<DateTime<Utc>>,
    ) -> Result<bool, ObjectError> {
        // The row lock this write takes is held until commit; under READ
        // COMMITTED the condition is checked again on the row as an undelete
        // that committed meanwhile left it.
        let claimed = sqlx::query(
            "UPDATE records SET version = version WHERE tenant_id = $1 AND id = $2 \
             AND deleted_at IS NOT NULL AND ($3::timestamptz IS NULL OR deleted_at < $3)",
        )
        .bind(self.tenant_id)
        .bind(record_id)
        .bind(before)
        .execute(&mut *self.tx)
        .await?
        .rows_affected();
        Ok(claimed == 1)
    }

    async fn referencing_all(&mut self, target_id: Uuid) -> Result<Vec<(Uuid, Uuid)>, ObjectError> {
        Ok(sqlx::query_as(
            "SELECT field_id, record_id FROM record_references \
             WHERE tenant_id = $1 AND target_id = $2 ORDER BY record_id, field_id",
        )
        .bind(self.tenant_id)
        .bind(target_id)
        .fetch_all(&mut *self.tx)
        .await?)
    }

    async fn purge_records(&mut self, ids: &[Uuid]) -> Result<u64, ObjectError> {
        if ids.is_empty() {
            return Ok(0);
        }
        // Other records' pivots first (the reference to a record has no
        // cascade), then the change log while the records are still in the
        // bin (its removal policy asks), then the records, which cascade to
        // pivots, search terms, shares, history and kept cleared lookups.
        sqlx::query("DELETE FROM record_references WHERE tenant_id = $1 AND target_id = ANY($2)")
            .bind(self.tenant_id)
            .bind(ids)
            .execute(&mut *self.tx)
            .await?;
        sqlx::query("DELETE FROM record_changes WHERE tenant_id = $1 AND record_id = ANY($2)")
            .bind(self.tenant_id)
            .bind(ids)
            .execute(&mut *self.tx)
            .await?;
        Ok(sqlx::query(
            "DELETE FROM records WHERE tenant_id = $1 AND id = ANY($2) AND deleted_at IS NOT NULL",
        )
        .bind(self.tenant_id)
        .bind(ids)
        .execute(&mut *self.tx)
        .await?
        .rows_affected())
    }

    async fn append_event(&mut self, event: &EventEnvelope) -> Result<(), ObjectError> {
        platform_outbox::append_in_transaction(&mut self.tx, event).await?;
        Ok(())
    }

    async fn note_purge(&mut self) -> Result<i64, ObjectError> {
        Ok(sqlx::query_scalar(
            "INSERT INTO change_counters (tenant_id, purges) VALUES ($1, 1) \
             ON CONFLICT (tenant_id) DO UPDATE SET purges = change_counters.purges + 1 \
             RETURNING purges",
        )
        .bind(self.tenant_id)
        .fetch_one(&mut *self.tx)
        .await?)
    }

    async fn purge_count(&mut self) -> Result<i64, ObjectError> {
        let count: Option<i64> =
            sqlx::query_scalar("SELECT purges FROM change_counters WHERE tenant_id = $1")
                .bind(self.tenant_id)
                .fetch_optional(&mut *self.tx)
                .await?;
        Ok(count.unwrap_or(0))
    }

    // A server's workspaces are purged by the worker, with no removal date.
    async fn removal_state(&mut self) -> Result<Option<crate::RemovalState>, ObjectError> {
        Ok(None)
    }

    async fn put_removal_state(&mut self, _: &crate::RemovalState) -> Result<(), ObjectError> {
        Err(ObjectError::Conflict("replica.unsupported"))
    }

    async fn removal_bins(
        &mut self,
        _: Option<DateTime<Utc>>,
    ) -> Result<Vec<crate::RemovalBin>, ObjectError> {
        Err(ObjectError::Conflict("replica.unsupported"))
    }

    async fn put_cleared_lookup(
        &mut self,
        lookup: &crate::recycle_bin::ClearedLookup,
    ) -> Result<(), ObjectError> {
        sqlx::query(
            "INSERT INTO record_cleared_lookups (tenant_id, deleted_record_id, record_id, field_id, \
               value, cleared_version, changed, cleared_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8) \
             ON CONFLICT (tenant_id, deleted_record_id, record_id, field_id) DO UPDATE \
             SET value = EXCLUDED.value, cleared_version = EXCLUDED.cleared_version, \
                 changed = EXCLUDED.changed, cleared_at = EXCLUDED.cleared_at",
        )
        .bind(self.tenant_id)
        .bind(lookup.deleted_record_id)
        .bind(lookup.record_id)
        .bind(lookup.field_id)
        .bind(&lookup.value)
        .bind(lookup.cleared_version)
        .bind(lookup.changed)
        .bind(lookup.cleared_at)
        .execute(&mut *self.tx)
        .await?;
        Ok(())
    }

    async fn cleared_lookups(
        &mut self,
        deleted_record_id: Uuid,
    ) -> Result<Vec<crate::recycle_bin::ClearedLookup>, ObjectError> {
        let rows = sqlx::query(
            "SELECT record_id, field_id, value, cleared_version, changed, cleared_at \
             FROM record_cleared_lookups WHERE tenant_id = $1 AND deleted_record_id = $2 \
             ORDER BY record_id, field_id",
        )
        .bind(self.tenant_id)
        .bind(deleted_record_id)
        .fetch_all(&mut *self.tx)
        .await?;
        rows.iter()
            .map(|row| {
                Ok(crate::recycle_bin::ClearedLookup {
                    deleted_record_id,
                    record_id: row.try_get("record_id")?,
                    field_id: row.try_get("field_id")?,
                    value: row.try_get("value")?,
                    cleared_version: row.try_get("cleared_version")?,
                    changed: row.try_get("changed")?,
                    cleared_at: row.try_get("cleared_at")?,
                })
            })
            .collect()
    }

    async fn forget_cleared_lookups(&mut self, deleted_record_id: Uuid) -> Result<(), ObjectError> {
        sqlx::query(
            "DELETE FROM record_cleared_lookups WHERE tenant_id = $1 AND deleted_record_id = $2",
        )
        .bind(self.tenant_id)
        .bind(deleted_record_id)
        .execute(&mut *self.tx)
        .await?;
        Ok(())
    }

    async fn mark_cleared_lookups_changed(
        &mut self,
        record_id: Uuid,
        field_ids: &[Uuid],
    ) -> Result<(), ObjectError> {
        sqlx::query(
            "UPDATE record_cleared_lookups SET changed = true WHERE tenant_id = $1 \
             AND record_id = $2 AND field_id = ANY($3) AND NOT changed",
        )
        .bind(self.tenant_id)
        .bind(record_id)
        .bind(field_ids)
        .execute(&mut *self.tx)
        .await?;
        Ok(())
    }

    // Replicas live on devices, which use SQLite (ADR 0024 §1).
    async fn remote_version(&mut self, _: Uuid) -> Result<Option<RemoteVersion>, ObjectError> {
        Err(ObjectError::Conflict("replica.unsupported"))
    }

    async fn set_remote_version(&mut self, _: Uuid, _: RemoteVersion) -> Result<(), ObjectError> {
        Err(ObjectError::Conflict("replica.unsupported"))
    }

    async fn remember_base(&mut self, _: Uuid, _: &str, _: &Value) -> Result<(), ObjectError> {
        Err(ObjectError::Conflict("replica.unsupported"))
    }

    async fn replica_bases(&mut self, _: Uuid) -> Result<BTreeMap<String, Value>, ObjectError> {
        Err(ObjectError::Conflict("replica.unsupported"))
    }

    async fn clear_replica_bases(&mut self, _: Uuid) -> Result<(), ObjectError> {
        Err(ObjectError::Conflict("replica.unsupported"))
    }

    // Drafts on the server are a later slice (ADR 0036 §12), with their own
    // review: the server keeps none.
    async fn local_drafts(&mut self, _: Uuid) -> Result<Vec<crate::LocalDraft>, ObjectError> {
        Err(ObjectError::Conflict("replica.unsupported"))
    }

    async fn local_draft(
        &mut self,
        _: Uuid,
        _: Uuid,
    ) -> Result<Option<crate::LocalDraft>, ObjectError> {
        Err(ObjectError::Conflict("replica.unsupported"))
    }

    async fn kept_local_draft(
        &mut self,
        _: Uuid,
        _: &str,
        _: Uuid,
    ) -> Result<Option<crate::LocalDraft>, ObjectError> {
        Err(ObjectError::Conflict("replica.unsupported"))
    }

    async fn count_local_form_drafts(&mut self, _: Uuid) -> Result<i64, ObjectError> {
        Err(ObjectError::Conflict("replica.unsupported"))
    }

    async fn put_local_draft(
        &mut self,
        _: Uuid,
        _: &crate::LocalDraft,
        _: i64,
    ) -> Result<bool, ObjectError> {
        Err(ObjectError::Conflict("replica.unsupported"))
    }

    async fn delete_local_drafts(
        &mut self,
        _: Uuid,
        _: crate::local_drafts::DraftScope<'_>,
    ) -> Result<u64, ObjectError> {
        Err(ObjectError::Conflict("replica.unsupported"))
    }

    async fn add_local_draft_notices(
        &mut self,
        _: Uuid,
        _: crate::LocalDraftNotices,
    ) -> Result<(), ObjectError> {
        Err(ObjectError::Conflict("replica.unsupported"))
    }

    async fn local_draft_notices(
        &mut self,
        _: Uuid,
    ) -> Result<crate::LocalDraftNotices, ObjectError> {
        Err(ObjectError::Conflict("replica.unsupported"))
    }

    async fn acknowledge_local_draft_notices(
        &mut self,
        _: Uuid,
        _: crate::LocalDraftNotices,
    ) -> Result<(), ObjectError> {
        Err(ObjectError::Conflict("replica.unsupported"))
    }

    async fn clamp_local_drafts(&mut self, _: Uuid, _: i64) -> Result<u64, ObjectError> {
        Err(ObjectError::Conflict("replica.unsupported"))
    }

    async fn sync_positions(&mut self) -> Result<SyncPositions, ObjectError> {
        Err(ObjectError::Conflict("replica.unsupported"))
    }

    async fn set_sync_positions(&mut self, _: SyncPositions) -> Result<(), ObjectError> {
        Err(ObjectError::Conflict("replica.unsupported"))
    }

    async fn definitions_access(&mut self) -> Result<crate::DefinitionsAccess, ObjectError> {
        Err(ObjectError::Conflict("replica.unsupported"))
    }

    async fn set_definitions_access(
        &mut self,
        _: &crate::DefinitionsAccess,
    ) -> Result<(), ObjectError> {
        Err(ObjectError::Conflict("replica.unsupported"))
    }

    async fn set_record_load(&mut self, _: Uuid, _: bool) -> Result<(), ObjectError> {
        Err(ObjectError::Conflict("replica.unsupported"))
    }

    async fn record_loads(&mut self) -> Result<Vec<Uuid>, ObjectError> {
        Err(ObjectError::Conflict("replica.unsupported"))
    }

    async fn replica_lease(&mut self) -> Result<ReplicaLease, ObjectError> {
        Err(ObjectError::Conflict("replica.unsupported"))
    }

    async fn set_replica_lease(&mut self, _: ReplicaLease) -> Result<(), ObjectError> {
        Err(ObjectError::Conflict("replica.unsupported"))
    }

    async fn replica_directory(&mut self) -> Result<ReplicaDirectory, ObjectError> {
        Err(ObjectError::Conflict("replica.unsupported"))
    }

    async fn replace_replica_directory(&mut self, _: &ReplicaDirectory) -> Result<(), ObjectError> {
        Err(ObjectError::Conflict("replica.unsupported"))
    }

    async fn replica_appearance(&mut self) -> Result<Option<ReplicaAppearance>, ObjectError> {
        Err(ObjectError::Conflict("replica.unsupported"))
    }

    async fn device_contacts_exports(
        &mut self,
        _: u16,
    ) -> Result<Vec<crate::device_exports::DeviceContactsExport>, ObjectError> {
        Err(ObjectError::Conflict("replica.unsupported"))
    }

    async fn queue_device_contacts_export(
        &mut self,
        _: &crate::device_exports::DeviceContactsExport,
    ) -> Result<(), ObjectError> {
        Err(ObjectError::Conflict("replica.unsupported"))
    }

    async fn forget_device_contacts_export(&mut self, _: Uuid) -> Result<(), ObjectError> {
        Err(ObjectError::Conflict("replica.unsupported"))
    }

    async fn device_contacts_exports_queued(&mut self) -> Result<u64, ObjectError> {
        Err(ObjectError::Conflict("replica.unsupported"))
    }

    async fn note_device_contacts_export(
        &mut self,
        user_id: Uuid,
        id: Uuid,
        received_at: DateTime<Utc>,
    ) -> Result<bool, ObjectError> {
        let noted = sqlx::query(
            "INSERT INTO device_contacts_exports (tenant_id, user_id, id, received_at) \
             VALUES ($1, $2, $3, $4) ON CONFLICT DO NOTHING",
        )
        .bind(self.tenant_id)
        .bind(user_id)
        .bind(id)
        .bind(received_at)
        .execute(&mut *self.tx)
        .await?;
        Ok(noted.rows_affected() == 1)
    }

    async fn device_contacts_exports_since(
        &mut self,
        user_id: Uuid,
        since: DateTime<Utc>,
    ) -> Result<u64, ObjectError> {
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM device_contacts_exports \
             WHERE tenant_id = $1 AND user_id = $2 AND received_at >= $3",
        )
        .bind(self.tenant_id)
        .bind(user_id)
        .bind(since)
        .fetch_one(&mut *self.tx)
        .await?;
        u64::try_from(count).map_err(|_| ObjectError::Invariant)
    }

    async fn put_replica_appearance(
        &mut self,
        _: Option<&ReplicaAppearance>,
    ) -> Result<(), ObjectError> {
        Err(ObjectError::Conflict("replica.unsupported"))
    }

    async fn replica_manifest(&mut self) -> Result<Vec<(String, String)>, ObjectError> {
        Err(ObjectError::Conflict("replica.unsupported"))
    }

    async fn hold_replica_conflict(
        &mut self,
        _: &crate::HeldConflictRow,
    ) -> Result<(), ObjectError> {
        Err(ObjectError::Conflict("replica.unsupported"))
    }

    async fn held_replica_conflicts(&mut self) -> Result<Vec<crate::HeldConflictRow>, ObjectError> {
        Err(ObjectError::Conflict("replica.unsupported"))
    }

    async fn release_replica_conflict(&mut self, _: Uuid) -> Result<bool, ObjectError> {
        Err(ObjectError::Conflict("replica.unsupported"))
    }

    async fn forget_record(&mut self, _: Uuid) -> Result<(), ObjectError> {
        Err(ObjectError::Conflict("replica.unsupported"))
    }

    async fn add_pending_reference(&mut self, _: Uuid, _: &str) -> Result<(), ObjectError> {
        Err(ObjectError::Conflict("replica.unsupported"))
    }

    async fn take_pending_references(&mut self, _: &str) -> Result<Vec<Uuid>, ObjectError> {
        Err(ObjectError::Conflict("replica.unsupported"))
    }

    async fn put_assistant_mark(
        &mut self,
        _: i64,
        _: Uuid,
        _: &crate::AssistantMarker,
    ) -> Result<(), ObjectError> {
        Err(ObjectError::Conflict("replica.unsupported"))
    }

    async fn assistant_mark(
        &mut self,
        _: Uuid,
        _: i64,
        _: Option<i64>,
    ) -> Result<Option<crate::AssistantMarker>, ObjectError> {
        Err(ObjectError::Conflict("replica.unsupported"))
    }

    async fn prune_assistant_marks(&mut self, _: i64) -> Result<(), ObjectError> {
        Err(ObjectError::Conflict("replica.unsupported"))
    }

    async fn put_change_values(
        &mut self,
        _: i64,
        _: Uuid,
        _: &crate::push::ChangeValues,
    ) -> Result<(), ObjectError> {
        Err(ObjectError::Conflict("replica.unsupported"))
    }

    async fn change_values(
        &mut self,
        _: Uuid,
        _: i64,
    ) -> Result<BTreeMap<i64, crate::push::ChangeValues>, ObjectError> {
        Err(ObjectError::Conflict("replica.unsupported"))
    }

    async fn prune_change_values(&mut self, _: i64) -> Result<(), ObjectError> {
        Err(ObjectError::Conflict("replica.unsupported"))
    }

    async fn drop_change_values(&mut self, _: Uuid) -> Result<(), ObjectError> {
        Err(ObjectError::Conflict("replica.unsupported"))
    }

    async fn savepoint(&mut self) -> Result<(), ObjectError> {
        sqlx::query("SAVEPOINT object_step")
            .execute(&mut *self.tx)
            .await?;
        Ok(())
    }

    async fn rollback_to_savepoint(&mut self) -> Result<(), ObjectError> {
        sqlx::query("ROLLBACK TO SAVEPOINT object_step")
            .execute(&mut *self.tx)
            .await?;
        Ok(())
    }

    async fn release_savepoint(&mut self) -> Result<(), ObjectError> {
        sqlx::query("RELEASE SAVEPOINT object_step")
            .execute(&mut *self.tx)
            .await?;
        Ok(())
    }

    async fn commit(self: Box<Self>) -> Result<(), ObjectError> {
        self.tx.commit().await?;
        Ok(())
    }
}

/// A member's widget as PostgreSQL keeps it.
fn postgres_personal_widget(
    row: &sqlx::postgres::PgRow,
) -> Result<crate::PersonalWidget, ObjectError> {
    let kind: String = row.try_get("kind")?;
    let fields: Value = row.try_get("fields")?;
    let compare: Option<Value> = row.try_get("compare")?;
    Ok(crate::PersonalWidget {
        id: row.try_get("id")?,
        app_id: row.try_get("app_id")?,
        kind: crate::WidgetKind::parse(&kind).ok_or(ObjectError::Invariant)?,
        label: row.try_get("label")?,
        query: row.try_get("query")?,
        fields: serde_json::from_value(fields).map_err(|_| ObjectError::Invariant)?,
        compare: compare
            .map(|compare| serde_json::from_value(compare).map_err(|_| ObjectError::Invariant))
            .transpose()?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}
