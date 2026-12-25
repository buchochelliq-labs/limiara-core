//! The object engine service: authorisation, validation and evidence for
//! every metadata and record change, independent of the storage backend.

use crate::automation::Run;
use crate::events::{Change, EvidenceContext};
use crate::naming::{custom_api_name, next_workspace_prefix};
use crate::sharing::{self, GranteeKind, RecordRights, RecordShare, ShareAccess};
use crate::values::{
    self, apply_values, filter_values, record_index, FIELDS_PER_OBJECT_MAX, LABEL_MAX,
    MASTERS_PER_OBJECT_MAX, ROLLUPS_PER_OBJECT_MAX,
};
use crate::SaveEvent;
use crate::{
    AccessFlags, ActivityKind, ActivityPage, ChangePage, CreateField, CreateObject,
    CreateValidationRule, DefinitionStatus, FieldDefinition, FieldType, HistoryEntry, HistoryKind,
    HistoryPage, ObjectAccess, ObjectCaller, ObjectDefinition, ObjectError, ObjectStore, ObjectTx,
    Origin, PicklistOption, Record, RecordActivity, RecordChange, RecordCursor, RecordFilter,
    RecordIndex, RecordPage, RecordQuery, RecordSort, RecordStatus, RelatedTarget, RolePermission,
    ShownFor, SortDirection, UpdateField, UpdateObject, ValidationIssue,
};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use chrono::{SecondsFormat, Utc};
use plugin_contract::languages::Language;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use uuid::Uuid;

/// Upper bound on objects per workspace.
pub const OBJECTS_PER_WORKSPACE_MAX: usize = 2000;
/// A workspace administrator tried to change or delete a definition a
/// plugin owns: only the plugin's installation may (ADR 0033 §2).
pub const PLUGIN_OWNED: &str = "objects.plugin_owned";
pub const LIST_LIMIT_DEFAULT: u16 = 50;
pub const LIST_LIMIT_MAX: u16 = 200;

/// What deleting a field takes with it
/// ([`ObjectService::field_deletion_preview`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FieldDeletionPreview {
    /// Files the deletion would newly leave to be erased.
    pub files: u64,
    /// Quick actions the deletion would delete.
    pub quick_actions: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MutationContext {
    pub correlation_id: Uuid,
    pub causation_id: Option<Uuid>,
    /// The automation making the change, when one is (ADR 0022 §5).
    pub automation_id: Option<Uuid>,
    /// Where the change came from (#233), as the entry point verified it;
    /// `None` when it did not say. Provenance only: it never changes what
    /// the caller may do.
    pub source: Option<crate::MutationSource>,
    /// The verified device that pushed an assistant's change (ADR 0034
    /// §6), when `source` is the assistant: the audit entry keeps it beside
    /// the source, so the trail still names the device.
    pub assistant_device: Option<crate::SourceDetail>,
}

impl MutationContext {
    pub fn new(correlation_id: Uuid) -> Self {
        Self {
            correlation_id,
            causation_id: None,
            automation_id: None,
            source: None,
            assistant_device: None,
        }
    }

    /// The same context, recording `source` as where the change came from.
    pub fn with_source(self, source: crate::MutationSource) -> Self {
        Self {
            source: Some(source),
            ..self
        }
    }
}

/// Archiving a record in the recycle bin, or unarchiving one (ADR 0035 G1).
pub const ARCHIVE_DELETED: &str = "records.deleted";
/// This engine or this store takes no field that holds files (ADR 0055).
pub const FILE_FIELDS_UNAVAILABLE: &str = "objects.field_type_unavailable";
/// Archiving a record that is already archived.
pub const ALREADY_ARCHIVED: &str = "records.already_archived";
/// Unarchiving a record that is not archived.
pub const NOT_ARCHIVED: &str = "records.not_archived";

/// How long the change log keeps changes (ADR 0018); Salesforce keeps
/// change events for three days too.
pub const CHANGE_RETENTION: chrono::TimeDelta = chrono::TimeDelta::hours(72);
/// The log is expired every this many appends.
/// The largest plugin settings document a field keeps, serialised.
const PLUGIN_SETTINGS_MAX: usize = 16 * 1024;
const CHANGE_EXPIRY_EVERY: i64 = 256;

/// A list request as callers express it, before field names are resolved.
#[derive(Debug, Clone, Default)]
pub struct ListRecords {
    pub status: RecordStatus,
    pub sort: RecordSort,
    pub direction: SortDirection,
    pub limit: Option<u16>,
    pub cursor: Option<String>,
    /// Equality filters by field API name.
    pub filters: Vec<(String, String)>,
    /// Only records this user owns.
    pub owner: Option<Uuid>,
    pub search: Option<String>,
    /// Only records touched strictly after this moment, for sync (#287).
    pub touched_after: Option<chrono::DateTime<Utc>>,
}

/// Opaque position in a record's history: the last entry's time and id.
#[derive(Serialize, Deserialize)]
struct HistoryCursor {
    t: chrono::DateTime<Utc>,
    i: Uuid,
}

#[derive(Serialize, Deserialize)]
struct ActivityCursor {
    v: i64,
    i: Uuid,
}

#[derive(Serialize, Deserialize)]
struct CursorToken {
    s: String,
    d: String,
    v: String,
    i: Uuid,
}

fn sort_code(sort: RecordSort, direction: SortDirection) -> (&'static str, &'static str) {
    (
        match sort {
            RecordSort::Name => "name",
            RecordSort::CreatedAt => "created_at",
            RecordSort::UpdatedAt => "updated_at",
            RecordSort::TouchedAt => "touched_at",
        },
        match direction {
            SortDirection::Asc => "asc",
            SortDirection::Desc => "desc",
        },
    )
}

fn invalid_cursor() -> ObjectError {
    ObjectError::invalid("cursor", "records.cursor_invalid", "start the list again")
}

fn time_key(value: chrono::DateTime<Utc>) -> String {
    value.to_rfc3339_opts(SecondsFormat::Micros, true)
}

/// The value a record sorts by, as the cursor stores it.
pub fn sort_value(record: &Record, sort: RecordSort) -> String {
    match sort {
        RecordSort::Name => values::name_key(&record.name),
        RecordSort::CreatedAt => time_key(record.created_at),
        RecordSort::UpdatedAt => time_key(record.updated_at),
        RecordSort::TouchedAt => time_key(record.touched_at),
    }
}

/// The validation rules guarding one field, changed with it (see
/// [`ObjectService::update_field_guarded`]).
#[derive(Debug, Clone, Default)]
pub struct FieldRules {
    /// Rules to add or bring in line, each naming the field as its
    /// `error_field`.
    pub set: Vec<CreateValidationRule>,
    /// Names of rules to remove, when they guard the field.
    pub remove: Vec<String>,
}

#[derive(Clone)]
pub struct ObjectService {
    store: Arc<dyn ObjectStore>,
    caller: ObjectCaller,
    replica: bool,
    client_ids: bool,
    trusted_clock: Option<Arc<dyn crate::TrustedClock>>,
    /// Set for a workspace kept only on this device, which purges its own
    /// recycle bins (ADR 0055 §5): the wall clock it reads.
    pub(crate) own_bin: Option<Arc<dyn crate::WallClock>>,
    observer: Option<Arc<dyn crate::ReplicaObserver>>,
    /// Set on the engine a device's assistant bridge writes through (ADR
    /// 0034 §6): every record change it makes is marked as the assistant's
    /// for the push.
    assistant_marker: Option<Arc<crate::AssistantMarker>>,
    /// Set on the server for one operation of a device's push that says
    /// which of its date-time values the device's clock set (ADR 0041 §8):
    /// that record's change notes it in its audit entry.
    device_clock: Option<Arc<crate::device_clock::DeviceClockStamp>>,
    /// The language its member's request asks labels in (ADR 0042 §1);
    /// `None` gives them in the definitions' source language.
    language: Option<Language>,
    /// Whether a field that holds files may be created
    /// ([`Self::with_file_fields`]).
    file_fields: bool,
}

impl ObjectService {
    pub fn new(store: Arc<dyn ObjectStore>, caller: ObjectCaller) -> Self {
        Self {
            store,
            caller,
            replica: false,
            client_ids: false,
            trusted_clock: None,
            own_bin: None,
            observer: None,
            assistant_marker: None,
            device_clock: None,
            language: None,
            file_fields: false,
        }
    }

    /// An engine that creates `photos` and `signature` fields, which no
    /// released app may until their backups, screens and the plugin that
    /// uses them are built (ADR 0055, slices 3 to 5). It exists only with the
    /// `file-fields` feature, which only tests turn on.
    #[cfg(feature = "file-fields")]
    pub fn with_file_fields(mut self) -> Self {
        self.file_fields = true;
        self
    }

    /// This engine, giving labels in `language` where the workspace has
    /// them (ADR 0042 §4). Only what is shown changes: API names, records
    /// and what is written are the same in every language.
    pub fn speaking(mut self, language: Option<Language>) -> Self {
        self.language = language;
        self
    }

    /// The language this engine gives labels in.
    pub fn language(&self) -> Option<Language> {
        self.language
    }

    /// This engine for one operation of a device's push carrying
    /// `device_clock`: the record's change records the times as asserted
    /// by the device. Only a synced device's push may say so, and only to a
    /// server's engine.
    pub(crate) fn with_device_clock(
        &self,
        record: &str,
        clock: Option<&crate::DeviceClock>,
        submitted: &serde_json::Map<String, serde_json::Value>,
        context: MutationContext,
    ) -> Result<Self, ObjectError> {
        let Some(clock) = clock else {
            return Ok(self.clone());
        };
        let device = context
            .source
            .is_some_and(|source| source.kind == crate::SourceKind::Device);
        if !device || self.replica {
            return Err(ObjectError::invalid(
                "device_clock",
                crate::device_clock::DEVICE_CLOCK_NOT_ACCEPTED,
                "only a synced device's push may say a time came from its clock",
            ));
        }
        clock.check()?;
        let mut engine = self.clone();
        engine.device_clock = Some(Arc::new(crate::device_clock::DeviceClockStamp {
            record: record.to_owned(),
            clock: clock.clone(),
            submitted: submitted.clone(),
            received_at: Utc::now(),
        }));
        Ok(engine)
    }

    /// The engine a device's assistant bridge writes through (ADR 0034
    /// §6): each record it creates or changes is remembered as the
    /// assistant's, in the write's transaction, so the push that sends it
    /// carries `marker` and the server re-checks it against its assistant
    /// policy. The marker can only add checks. It applies to a replica's
    /// engine only (`with_replica`); the server ignores it, since only a
    /// device's push may claim an assistant's write.
    pub fn with_assistant_marker(mut self, marker: crate::AssistantMarker) -> Self {
        self.assistant_marker = Some(Arc::new(marker));
        self
    }

    /// Whether a device's assistant writes through this engine.
    pub(crate) fn marks_an_assistant(&self) -> bool {
        self.assistant_marker.is_some()
    }

    pub(crate) fn set_observer(&mut self, observer: Arc<dyn crate::ReplicaObserver>) {
        self.observer = Some(observer);
    }

    pub(crate) fn observer(&self) -> Option<&Arc<dyn crate::ReplicaObserver>> {
        self.observer.as_ref()
    }

    /// Measures the offline lease by the device's monotonic clock as well
    /// as the wall clock (ADR 0024, "Trusted elapsed time").
    pub fn with_trusted_clock(mut self, clock: Arc<dyn crate::TrustedClock>) -> Self {
        self.trusted_clock = Some(clock);
        self
    }

    pub(crate) fn trusted_now(&self) -> Option<crate::TrustedInstant> {
        self.trusted_clock.as_ref().and_then(|clock| clock.now())
    }

    /// The engine of a synced device's replica (ADR 0024 §3), which may
    /// store records as the server sends them (`apply_remote`). Never set on
    /// the server.
    pub fn with_replica(mut self) -> Self {
        self.replica = true;
        self
    }

    pub(crate) fn is_replica(&self) -> bool {
        self.replica
    }

    /// New records get ids from the device range instead of the
    /// workspace's sequence (ADR 0031), as a synced replica's engine does,
    /// so the server can keep them when the device pushes.
    pub fn with_client_ids(mut self) -> Self {
        self.client_ids = true;
        self
    }

    pub fn caller(&self) -> &ObjectCaller {
        &self.caller
    }

    /// This engine, for the member through the routes `plugin_id` serves
    /// in the kernel's own process ([`ObjectCaller::through_plugin`]).
    /// Built by the kernel code serving those routes, never from request
    /// input.
    pub fn through_plugin(mut self, plugin_id: impl Into<String>) -> Self {
        self.caller = self.caller.through_plugin(plugin_id);
        self
    }

    pub(crate) async fn begin(&self) -> Result<Box<dyn ObjectTx>, ObjectError> {
        if self.replica {
            self.note_clock().await?;
        }
        let mut tx = self.store.begin(self.caller.tenant_id()).await?;
        tx.speak(self.language);
        Ok(tx)
    }

    /// A transaction that changes definitions without the metadata lock,
    /// so reads them as they are stored, whatever language is spoken.
    pub(crate) async fn begin_source(&self) -> Result<Box<dyn ObjectTx>, ObjectError> {
        let mut tx = self.begin().await?;
        tx.speak(None);
        Ok(tx)
    }

    /// A transaction that only reads the store as it is.
    pub(crate) async fn begin_read(&self) -> Result<Box<dyn ObjectTx>, ObjectError> {
        let mut tx = self.store.begin_read(self.caller.tenant_id()).await?;
        tx.speak(self.language);
        Ok(tx)
    }

    /// A replica writes down the latest device time it has seen, in a
    /// transaction of its own so it is kept even when the work that follows
    /// is refused, which stops a clock turned back from reopening a lease
    /// that has run out (ADR 0024 §4).
    async fn note_clock(&self) -> Result<(), ObjectError> {
        let now = Utc::now();
        let mut tx = self.store.begin(self.caller.tenant_id()).await?;
        let mut lease = tx.replica_lease().await?;
        if crate::replica::Lease::should_note(&lease, now) {
            lease.clock_seen_at = Some(lease.clock_seen_at.map_or(now, |seen| seen.max(now)));
            tx.set_replica_lease(lease).await?;
        }
        tx.commit().await
    }

    /// What the caller may do with each object. In a replica whose offline
    /// lease has run out, the member may do nothing until the device reaches
    /// the server again (ADR 0024 §4); syncing does not go through here, so
    /// a sync can still unlock it.
    pub(crate) async fn access(&self, tx: &mut dyn ObjectTx) -> Result<ObjectAccess, ObjectError> {
        if self.is_replica()
            && crate::replica::Lease::at(
                &tx.replica_lease().await?,
                Utc::now(),
                self.trusted_now().as_ref(),
            )
            .locked
        {
            return Err(ObjectError::Conflict("sync.lease_expired"));
        }
        let grants = tx.grants(self.caller.role_ids()).await?;
        let masters = tx.master_links().await?;
        Ok(ObjectAccess::resolve(&self.caller, grants).with_masters(masters))
    }

    pub(crate) fn evidence(&self, context: MutationContext) -> EvidenceContext {
        EvidenceContext {
            tenant_id: self.caller.tenant_id(),
            actor_id: self.caller.actor(),
            correlation_id: context.correlation_id,
            causation_id: context.causation_id,
            automation_id: context.automation_id,
            source: self.source(context),
            assistant_device: context.assistant_device,
        }
    }

    /// Where a change came from (#233): what the entry point said, or on a
    /// device's replica, where every change is the device's own, `device`.
    pub(crate) fn source(&self, context: MutationContext) -> Option<crate::MutationSource> {
        context
            .source
            .or_else(|| self.replica.then(|| crate::MutationSource::device(None)))
    }

    pub(crate) async fn record_change(
        &self,
        tx: &mut dyn ObjectTx,
        context: MutationContext,
        change: Change<'_>,
    ) -> Result<(), ObjectError> {
        self.record_change_with(tx, context, change, None).await
    }

    /// [`Self::record_change`], where `files` are the ids of the files the
    /// change added and removed. Only the audit entry names them (ADR 0055
    /// §8).
    async fn record_change_with(
        &self,
        tx: &mut dyn ObjectTx,
        context: MutationContext,
        change: Change<'_>,
        files: Option<Value>,
    ) -> Result<(), ObjectError> {
        let (mut audit, mut event) = change.evidence(self.evidence(context));
        if let (Some(files), Some(map)) = (files, audit.metadata.as_object_mut()) {
            map.insert("files".into(), files);
        }
        // Times a device's clock set (ADR 0041 §8), on the marked record's
        // own change only: the audit entry says the device asserted them.
        if let (false, Some(stamp), Some((object, record, kind, fields))) = (
            self.replica,
            self.device_clock.as_deref(),
            change.record_change(),
        ) {
            if record.public_id == stamp.record {
                let access = self.access(tx).await?;
                let hidden = self.hidden_fields(tx, &access, object).await?;
                stamp.check_fields(object, &hidden)?;
                let written: Vec<String> = match kind {
                    crate::ChangeKind::Created => record.values.keys().cloned().collect(),
                    _ => fields,
                };
                let clock_fields = crate::device_clock::clock_fields(tx, object).await?;
                if let (Some(entry), Some(map)) = (
                    stamp.audit_entry(&record.values, &written, &clock_fields),
                    audit.metadata.as_object_mut(),
                ) {
                    map.insert("device_clock".into(), entry);
                }
            }
        }
        // A plugin's installation names the plugin in its evidence, next to
        // the member who changed the plugin's state (ADR 0033 §2).
        if let Some(plugin) = self.caller.installer() {
            for value in [&mut audit.metadata, &mut event.payload] {
                if let Some(map) = value.as_object_mut() {
                    map.insert("plugin".into(), Value::String(plugin.to_owned()));
                }
            }
        }
        tx.append_evidence(&audit, &event).await?;
        if change.is_metadata() {
            tx.bump_metadata_version().await?;
        }
        if let Some((object, record, kind, fields)) = change.record_change() {
            if kind == crate::ChangeKind::Updated {
                self.note_reference_writes(tx, object, record, &fields)
                    .await?;
            }
            let written_fields = fields.clone();
            let position = tx
                .append_change(&RecordChange {
                    position: 0,
                    record_id: record.id,
                    object_id: object.id,
                    public_id: record.public_id.clone(),
                    kind,
                    fields,
                    changed_at: record.touched_at,
                    changed_by: self.caller.actor(),
                    correlation_id: Some(context.correlation_id),
                })
                .await?;
            if let (true, Some(marker)) = (self.replica, self.assistant_marker.as_deref()) {
                if matches!(
                    kind,
                    crate::ChangeKind::Created | crate::ChangeKind::Updated
                ) {
                    tx.put_assistant_mark(position, record.id, marker).await?;
                }
            }
            // What the member's change wrote, and the device's trusted
            // elapsed time as it made it (ADR 0041 §8): a record's changes
            // to the same field push one by one, each with its own.
            if self.replica
                && matches!(
                    kind,
                    crate::ChangeKind::Created | crate::ChangeKind::Updated
                )
            {
                let change = crate::push::ChangeValues::of(
                    record,
                    &written_fields,
                    self.trusted_now().as_ref(),
                );
                tx.put_change_values(position, record.id, &change).await?;
            }
            // Expire the log as it grows rather than on a schedule.
            if position % CHANGE_EXPIRY_EVERY == 0 {
                tx.expire_changes(Utc::now() - CHANGE_RETENTION).await?;
            }
        }
        Ok(())
    }

    pub(crate) async fn active_object(
        &self,
        tx: &mut dyn ObjectTx,
        api_name: &str,
    ) -> Result<ObjectDefinition, ObjectError> {
        tx.object_by_api_name(api_name)
            .await?
            .filter(ObjectDefinition::is_active)
            .ok_or(ObjectError::NotFound)
    }

    /// The active object, for a caller who may customise it (ADR 0035
    /// G10): one with `objects.manage`, or one a role grants `customise` on
    /// that object. A caller who may customise nothing is refused before the
    /// object is looked up, so the answer says nothing about which exist.
    pub(crate) async fn customisable_object(
        &self,
        tx: &mut dyn ObjectTx,
        api_name: &str,
    ) -> Result<ObjectDefinition, ObjectError> {
        if self.caller.can_manage() {
            return self.active_object(tx, api_name).await;
        }
        let access = self.access(tx).await?;
        if !access.customises_any() {
            return Err(ObjectError::PermissionDenied);
        }
        let object = self.active_object(tx, api_name).await?;
        if !access.customises(object.id) {
            return Err(ObjectError::PermissionDenied);
        }
        Ok(object)
    }

    // --- Metadata -------------------------------------------------------

    /// Objects the caller can read records of, or every object for
    /// administrators who manage objects.
    pub async fn list_objects(&self) -> Result<Vec<(ObjectDefinition, AccessFlags)>, ObjectError> {
        let mut tx = self.begin().await?;
        let access = self.access(tx.as_mut()).await?;
        let objects = tx.list_objects().await?;
        tx.commit().await?;
        Ok(objects
            .into_iter()
            .map(|object| {
                let flags = access.for_object(object.id);
                (object, flags)
            })
            .filter(|(_, flags)| flags.read || self.caller.can_manage())
            .collect())
    }

    /// One object with its fields. Unknown and unreadable objects are
    /// indistinguishable. Fields the caller cannot read are left out (G5),
    /// unless they manage objects.
    pub async fn describe(
        &self,
        api_name: &str,
    ) -> Result<(ObjectDefinition, AccessFlags), ObjectError> {
        let (object, flags, _) = self.describe_with_field_access(api_name).await?;
        Ok((object, flags))
    }

    /// [`Self::describe`] with what the caller may do with each field it
    /// lists, by API name. Administrators who manage objects see every
    /// field, marked unreadable where they lack its permission.
    pub async fn describe_with_field_access(
        &self,
        api_name: &str,
    ) -> Result<
        (
            ObjectDefinition,
            AccessFlags,
            BTreeMap<String, crate::FieldAccess>,
        ),
        ObjectError,
    > {
        let mut tx = self.begin().await?;
        let access = self.access(tx.as_mut()).await?;
        let object = self.active_object(tx.as_mut(), api_name).await?;
        let flags = access.for_object(object.id);
        if !flags.read && !self.caller.can_manage() {
            return Err(ObjectError::NotFound);
        }
        let hidden = self.hidden_fields(tx.as_mut(), &access, &object).await?;
        tx.commit().await?;
        let fields = object
            .fields
            .iter()
            .map(|field| {
                let mut found = access.field(field);
                if hidden.contains(&field.api_name) {
                    found = crate::FieldAccess {
                        read: false,
                        edit: false,
                    };
                }
                (field.api_name.clone(), found)
            })
            .collect();
        let object = if self.caller.can_manage() {
            object
        } else {
            crate::field_security::visible(&object, &hidden)
        };
        Ok((object, flags, fields))
    }

    pub async fn create_object(
        &self,
        input: CreateObject,
        context: MutationContext,
    ) -> Result<ObjectDefinition, ObjectError> {
        self.caller.require_manage()?;
        let mut issues = Vec::new();
        let api_name = custom_api_name("name", &input.name).map_err(|error| match error {
            ObjectError::Validation(found) => {
                issues.extend(found);
                ObjectError::Invariant
            }
            other => other,
        });
        let label =
            values::label("label", &input.label, LABEL_MAX).map_err(|issue| issues.push(issue));
        let plural_label = values::label("plural_label", &input.plural_label, LABEL_MAX)
            .map_err(|issue| issues.push(issue));
        let name_label = values::label(
            "name_label",
            input.name_label.as_deref().unwrap_or("Name"),
            LABEL_MAX,
        )
        .map_err(|issue| issues.push(issue));
        let description =
            values::description(input.description.as_deref()).map_err(|issue| issues.push(issue));
        if !issues.is_empty() {
            return Err(ObjectError::Validation(issues));
        }
        let (Ok(api_name), Ok(label), Ok(plural_label), Ok(name_label), Ok(description)) =
            (api_name, label, plural_label, name_label, description)
        else {
            return Err(ObjectError::Invariant);
        };

        let mut tx = self.begin().await?;
        tx.lock_metadata().await?;
        let prefixes = tx.key_prefixes().await?;
        if prefixes.len() >= OBJECTS_PER_WORKSPACE_MAX {
            return Err(ObjectError::Conflict("objects.limit_reached"));
        }
        let key_prefix = next_workspace_prefix(prefixes.iter().map(String::as_str))
            .ok_or(ObjectError::Conflict("objects.limit_reached"))?;
        let now = Utc::now();
        let object = ObjectDefinition {
            id: Uuid::now_v7(),
            api_name,
            label,
            plural_label,
            description,
            origin: Origin::Workspace,
            owner_plugin: None,
            key_prefix,
            name_label,
            sharing_model: input.sharing_model.unwrap_or_default(),
            grant_hierarchy: input.grant_hierarchy.unwrap_or(true),
            track_history: input.track_history.unwrap_or(false),
            searchable: input.searchable.unwrap_or(true),
            in_navigation: input.in_navigation.unwrap_or(true),
            notes_enabled: input.notes_enabled.unwrap_or(true),
            // A new object has no fields yet; its path field is chosen later.
            path_field: None,
            calendar_start: None,
            calendar_end: None,
            name_from: None,
            name_auto: None,
            device_pin: None,
            status: DefinitionStatus::Active,
            suspended: false,
            dormant: false,
            resource: None,
            suspended_fields: Default::default(),
            version: 1,
            created_at: now,
            created_by: Some(self.caller.user_id()),
            updated_at: now,
            updated_by: Some(self.caller.user_id()),
            fields: Vec::new(),
        };
        tx.insert_object(&object).await?;
        self.record_change(tx.as_mut(), context, Change::ObjectCreated(&object))
            .await?;
        tx.commit().await?;
        Ok(object)
    }

    pub async fn update_object(
        &self,
        api_name: &str,
        input: UpdateObject,
        context: MutationContext,
    ) -> Result<ObjectDefinition, ObjectError> {
        self.caller.require_manage()?;
        let mut tx = self.begin().await?;
        // Serialised with field changes: choosing a path field and deleting
        // that field at once would otherwise both pass (ADR 0037 §2).
        tx.lock_metadata().await?;
        let mut object = self.active_object(tx.as_mut(), api_name).await?;
        // A plugin object's labels and flags are the plugin's; only its
        // sharing settings and whether it has notes (ADR 0051 §4) are the
        // workspace's to choose (ADR 0033 §2).
        if object.is_plugin_owned()
            && (input.label.is_some()
                || input.plural_label.is_some()
                || input.description.is_some()
                || input.name_label.is_some()
                || input.track_history.is_some()
                || input.searchable.is_some()
                || input.in_navigation.is_some()
                || input.path_field.is_some()
                || input.name_from.is_some()
                || input.name_auto.is_some()
                || input.calendar_start.is_some()
                || input.calendar_end.is_some())
        {
            return Err(ObjectError::Conflict(PLUGIN_OWNED));
        }
        let mut issues = Vec::new();
        if let Some(label) = input.label.as_deref() {
            match values::label("label", label, LABEL_MAX) {
                Ok(label) => object.label = label,
                Err(issue) => issues.push(issue),
            }
        }
        if let Some(label) = input.plural_label.as_deref() {
            match values::label("plural_label", label, LABEL_MAX) {
                Ok(label) => object.plural_label = label,
                Err(issue) => issues.push(issue),
            }
        }
        if let Some(label) = input.name_label.as_deref() {
            match values::label("name_label", label, LABEL_MAX) {
                Ok(label) => object.name_label = label,
                Err(issue) => issues.push(issue),
            }
        }
        if let Some(description) = input.description {
            match values::description(description.as_deref()) {
                Ok(description) => object.description = description,
                Err(issue) => issues.push(issue),
            }
        }
        if let Some(path_field) = input.path_field {
            match path_field {
                None => object.path_field = None,
                Some(name) => match object.field(&name) {
                    Some(field) if field.field_type == FieldType::Picklist => {
                        object.path_field = Some(field.api_name.clone());
                    }
                    _ => issues.push(ValidationIssue::new(
                        "path_field",
                        "objects.path_field_invalid",
                        "the path field must be one of the object's active single-value picklist fields",
                    )),
                },
            }
        }
        if input.calendar_start.is_some() || input.calendar_end.is_some() {
            if let Err(issue) =
                calendar_fields(&mut object, input.calendar_start, input.calendar_end)
            {
                issues.push(issue);
            }
        }
        let renaming = match input.name_from {
            Some(name_from) if name_from != object.name_from => {
                if let Some(name_from) = &name_from {
                    if let Err(issue) = values::check_name_from(&object, name_from) {
                        issues.push(issue);
                    }
                }
                object.name_from = name_from;
                true
            }
            _ => false,
        };
        // Records made before keep their names; new ones are numbered from
        // where the object's numbers stand (ADR 0045 E4).
        if let Some(name_auto) = input.name_auto {
            object.name_auto = name_auto;
        }
        if let Some(name_auto) = &object.name_auto {
            if let Err(issue) = values::check_name_auto(&object, name_auto) {
                issues.push(issue);
            }
        }
        if !issues.is_empty() {
            return Err(ObjectError::Validation(issues));
        }
        if let Some(model) = input.sharing_model {
            object.sharing_model = model;
        }
        if let Some(grant) = input.grant_hierarchy {
            object.grant_hierarchy = grant;
        }
        if let Some(track) = input.track_history {
            object.track_history = track;
        }
        if let Some(searchable) = input.searchable {
            object.searchable = searchable;
        }
        if let Some(navigation) = input.in_navigation {
            object.in_navigation = navigation;
        }
        // Turning notes off keeps what records hold, unseen, for when they
        // are turned on again (ADR 0051 §4).
        let notes_switched = input
            .notes_enabled
            .is_some_and(|enabled| enabled != object.notes_enabled);
        if let Some(enabled) = input.notes_enabled {
            object.notes_enabled = enabled;
        }
        self.write_object(tx.as_mut(), &mut object, input.expected_version)
            .await?;
        self.record_change(tx.as_mut(), context, Change::ObjectUpdated(&object))
            .await?;
        // Search finds words in notes only while they are on.
        if notes_switched {
            reindex(tx.as_mut(), &object).await?;
        }
        if renaming {
            self.rename_records(tx.as_mut(), &object, context).await?;
        }
        tx.commit().await?;
        Ok(object)
    }

    /// Brings every record's name in line with the object's `name_from`
    /// (ADR 0035 G17), in the transaction that changed it, as the engine
    /// reindexes after a field change. Each renamed record is a system
    /// update: the next version, fresh pivots and search terms, a change-log
    /// entry and `record-updated` event, and history. A record whose name
    /// fields are all empty keeps its name. Records in the recycle bin are
    /// renamed too, so they come back consistent.
    pub(crate) async fn rename_records(
        &self,
        tx: &mut dyn ObjectTx,
        object: &ObjectDefinition,
        context: MutationContext,
    ) -> Result<usize, ObjectError> {
        let Some(name_from) = &object.name_from else {
            return Ok(0);
        };
        let system = context.with_source(crate::MutationSource::system());
        let formulas = crate::formula_fields::stored_formulas(object);
        let mut renamed = 0;
        for id in tx.record_ids(object.id).await? {
            let Some(mut record) = tx.record_by_id(id).await? else {
                continue;
            };
            let Some(name) = name_from.compose(&record.values) else {
                continue;
            };
            if name == record.name {
                continue;
            }
            let before = record.clone();
            let version = record.version;
            record.name = name;
            self.stamp(&mut record);
            if !tx.update_record(&record, version).await? {
                return Err(ObjectError::VersionConflict);
            }
            let references = current_references(tx, object, &record).await?;
            tx.replace_index(
                record.id,
                &stored_index(object, &record, &references, &formulas),
            )
            .await?;
            let changed = ["name".to_owned()];
            self.record_change(tx, system, Change::RecordUpdated(object, &record, &changed))
                .await?;
            self.track(
                tx,
                object,
                Some(&before),
                &record,
                crate::HistoryKind::Changed,
                system,
            )
            .await?;
            renamed += 1;
        }
        Ok(renamed)
    }

    async fn write_object(
        &self,
        tx: &mut dyn ObjectTx,
        object: &mut ObjectDefinition,
        expected_version: i64,
    ) -> Result<(), ObjectError> {
        if object.version != expected_version {
            return Err(ObjectError::VersionConflict);
        }
        object.version += 1;
        object.updated_at = self.stamp_time();
        object.updated_by = Some(self.caller.user_id());
        if tx.update_object(object, expected_version).await? {
            Ok(())
        } else {
            Err(ObjectError::VersionConflict)
        }
    }

    /// Deletes an object definition. Its records leave every list and read;
    /// lookups from other objects must be removed first. Related-to fields
    /// of other objects stop allowing it and lose their values that point
    /// to its records.
    pub async fn delete_object(
        &self,
        api_name: &str,
        expected_version: i64,
        context: MutationContext,
    ) -> Result<ObjectDefinition, ObjectError> {
        self.caller.require_manage()?;
        let mut tx = self.begin().await?;
        // Serialised with metadata that could start to depend on it.
        tx.lock_metadata().await?;
        let mut object = self.active_object(tx.as_mut(), api_name).await?;
        if object.is_plugin_owned() {
            return Err(ObjectError::Conflict(PLUGIN_OWNED));
        }
        let referencing = tx.fields_referencing_object(object.id).await?;
        // A lookup from another object keeps it, and so does a related-to
        // field that allows nothing else; other related-to fields let go
        // of it below (ADR 0033 §1).
        if referencing.iter().any(|field| {
            field.object_id != object.id
                && (field.field_type.is_reference() || field.reference_object_ids == [object.id])
        }) {
            return Err(ObjectError::Conflict("objects.object_referenced"));
        }
        // A master's roll-up summary of its records keeps it (ADR 0026).
        if rollup_uses(tx.as_mut(), &object, None).await? {
            return Err(ObjectError::Conflict("objects.object_in_use"));
        }
        // What belongs to the object goes with it; anything else that needs
        // it, such as an automation creating its records, keeps it.
        let mut before = crate::rules::compiling_dependents(tx.as_mut()).await?;
        before.retain(|_, owner| *owner != object.id);
        object.status = DefinitionStatus::Deleted;
        self.write_object(tx.as_mut(), &mut object, expected_version)
            .await?;
        // The files of its records wait from now (ADR 0055 §5).
        self.note_removal_clock(tx.as_mut(), object.updated_at)
            .await?;
        if !still_working(&before, tx.as_mut()).await? {
            return Err(ObjectError::Conflict("objects.object_in_use"));
        }
        self.record_change(tx.as_mut(), context, Change::ObjectDeleted(&object))
            .await?;
        // Related-to fields let go of it: those that allow it, and those
        // still holding values from before it left their allowlist.
        let mut releasing: Vec<FieldDefinition> = referencing
            .into_iter()
            .filter(|field| field.field_type == FieldType::RelatedTo)
            .collect();
        for field in tx.related_to_fields_holding(object.id).await? {
            if !releasing.iter().any(|known| known.id == field.id) {
                releasing.push(field);
            }
        }
        for field in releasing
            .iter()
            .filter(|field| field.object_id != object.id)
        {
            self.release_allowlist(tx.as_mut(), field, &object, context)
                .await?;
        }
        // Its quick actions, and the create actions making its records, go
        // with it (ADR 0032 §4).
        self.quick_actions_after_object_deleted(tx.as_mut(), &object, context)
            .await?;
        tx.commit().await?;
        Ok(object)
    }

    pub async fn create_field(
        &self,
        api_name: &str,
        input: CreateField,
        context: MutationContext,
    ) -> Result<FieldDefinition, ObjectError> {
        self.create_field_guarded(api_name, input, Vec::new(), context)
            .await
    }

    /// Adds a field with the validation rules that guard it, in one
    /// transaction: either all of them are added or none is. Each rule must
    /// name the new field as its `error_field`. The checks are those of
    /// [`ObjectService::create_field`] and
    /// [`ObjectService::create_validation_rule`].
    pub async fn create_field_guarded(
        &self,
        api_name: &str,
        input: CreateField,
        rules: Vec<CreateValidationRule>,
        context: MutationContext,
    ) -> Result<FieldDefinition, ObjectError> {
        let mut issues = Vec::new();
        let field_api = match custom_api_name("name", &input.name) {
            Ok(name) => Some(name),
            Err(ObjectError::Validation(found)) => {
                issues.extend(found);
                None
            }
            Err(other) => return Err(other),
        };
        let mut tx = self.begin().await?;
        tx.lock_metadata().await?;
        let object = self.customisable_object(tx.as_mut(), api_name).await?;
        // Field permissions decide who reads what: they stay with
        // administrators, not with those who customise one object (G10).
        let sets_permissions = input.read_permission.is_some() || input.write_permission.is_some();
        if sets_permissions && !self.caller.can_manage() {
            return Err(ObjectError::PermissionDenied);
        }
        // Boxed: the field checks hold a large future.
        let field = Box::pin(self.insert_field_in(
            tx.as_mut(),
            &object,
            field_api,
            Origin::Workspace,
            input,
            issues,
            context,
            Uuid::now_v7(),
        ))
        .await?;
        if !rules.is_empty() {
            let guarded = FieldRules {
                set: rules,
                remove: Vec::new(),
            };
            Box::pin(self.guard_field_in(tx.as_mut(), object.id, &field, guarded, context)).await?;
        }
        tx.commit().await?;
        Ok(field)
    }

    /// Sets and removes the validation rules guarding `field` in the
    /// caller's transaction. Every rule set must name the field as its
    /// `error_field`, and only rules that do are removed, so the change
    /// stays within the field.
    async fn guard_field_in(
        &self,
        tx: &mut dyn ObjectTx,
        object_id: Uuid,
        field: &FieldDefinition,
        rules: FieldRules,
        context: MutationContext,
    ) -> Result<(), ObjectError> {
        let guards = |error_field: Option<&str>| error_field == Some(field.api_name.as_str());
        if let Some(index) = rules
            .set
            .iter()
            .position(|rule| !guards(rule.error_field.as_deref()))
        {
            return Err(ObjectError::invalid(
                format!("rules/{index}/error_field"),
                "rules.error_field_invalid",
                "a field's rules name that field as their error field",
            ));
        }
        // The object as it is now, holding the field as changed.
        let object = tx
            .object_by_id(object_id)
            .await?
            .ok_or(ObjectError::Invariant)?;
        let existing = tx.validation_rules(object.id).await?;
        // A name another rule holds stays that rule's: the field's change
        // never takes over a rule that guards something else. Names are
        // compared as they are kept, trimmed.
        if rules.set.iter().any(|rule| {
            existing
                .iter()
                .any(|held| held.name == rule.name.trim() && !guards(held.error_field.as_deref()))
        }) {
            return Err(ObjectError::Conflict("rules.name_taken"));
        }
        for name in &rules.remove {
            let ours = existing
                .iter()
                .any(|rule| &rule.name == name && guards(rule.error_field.as_deref()));
            if ours {
                self.drop_rule_in(tx, &object, name, context).await?;
            }
        }
        for rule in rules.set {
            self.set_rule_in(tx, &object, rule, context).await?;
        }
        Ok(())
    }

    /// Validates and adds a field to `object` in the caller's transaction,
    /// with its evidence. `issues` holds what the caller already found wrong
    /// with the name; `field_api` is `None` when the name was refused.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn insert_field_in(
        &self,
        tx: &mut dyn ObjectTx,
        object: &ObjectDefinition,
        field_api: Option<String>,
        origin: Origin,
        input: CreateField,
        mut issues: Vec<ValidationIssue>,
        context: MutationContext,
        id: Uuid,
    ) -> Result<FieldDefinition, ObjectError> {
        let label = values::label("label", &input.label, LABEL_MAX)
            .map_err(|issue| issues.push(issue))
            .ok();
        let description = values::description(input.description.as_deref())
            .map_err(|issue| issues.push(issue))
            .ok()
            .flatten();
        let shape = values::field_shape_for(&input, origin == Origin::Plugin)
            .map_err(|found| issues.extend(found))
            .ok();
        let lookup_filter =
            crate::related::lookup_filter(input.field_type, input.lookup_filter.as_deref())
                .map_err(|issue| issues.push(issue))
                .ok()
                .flatten();
        // Only where the store keeps files, and never in a copy of a
        // server's workspace, whose files have nowhere to go (ADR 0055 §11).
        if input.field_type.holds_files()
            && !(self.file_fields && tx.keeps_files() && !self.is_replica())
        {
            issues.push(ValidationIssue::new(
                "field_type",
                FILE_FIELDS_UNAVAILABLE,
                "photos and signature fields are not available here",
            ));
        }
        issues.extend(values::check_governance(&input.governance));
        let governance = values::normalise_governance(input.governance.clone());
        let read_permission = crate::field_security::permission_id(
            "read_permission",
            input.read_permission.as_deref(),
        )
        .map_err(|issue| issues.push(issue))
        .ok()
        .flatten();
        let write_permission = crate::field_security::permission_id(
            "write_permission",
            input.write_permission.as_deref(),
        )
        .map_err(|issue| issues.push(issue))
        .ok()
        .flatten();

        if object.fields.len() >= FIELDS_PER_OBJECT_MAX {
            return Err(ObjectError::Conflict("objects.field_limit_reached"));
        }
        let reference = match input.reference_object.as_deref() {
            Some(target) => match tx.object_by_api_name(target).await? {
                Some(target) if usable_target(&target, self.caller.installer()) => Some(target),
                _ => {
                    issues.push(ValidationIssue::new(
                        "reference_object",
                        "objects.reference_object_unknown",
                        "choose an existing object",
                    ));
                    None
                }
            },
            None => None,
        };
        if input.hierarchy
            && input.field_type == FieldType::Lookup
            && reference
                .as_ref()
                .is_some_and(|target| target.id != object.id)
        {
            issues.push(ValidationIssue::new(
                "hierarchy",
                "objects.hierarchy_not_allowed",
                "only a lookup to its own object forms a hierarchy",
            ));
        }
        let allowed = match &shape {
            Some(shape) => {
                match allowed_objects(tx, &shape.reference_objects, self.caller.installer()).await?
                {
                    Ok(allowed) => allowed,
                    Err(issue) => {
                        issues.push(issue);
                        Vec::new()
                    }
                }
            }
            None => Vec::new(),
        };
        let (Some(field_api), Some(label), Some(shape)) = (field_api, label, shape) else {
            return Err(ObjectError::Validation(issues));
        };
        if !issues.is_empty() {
            return Err(ObjectError::Validation(issues));
        }
        if input.field_type == FieldType::MasterDetail {
            check_master_detail(tx, object, reference.as_ref()).await?;
        }
        if let (Some(filter), Some(target)) = (&lookup_filter, &reference) {
            self.check_lookup_filter(tx, target, filter).await?;
        }
        let rollup = match (input.field_type, input.rollup.as_ref()) {
            (FieldType::Rollup, Some(rollup)) => {
                // Holds back new masters until the field commits, so each
                // one is either backfilled here or starts with the field.
                tx.lock_object(object.id, true).await?;
                Some(resolve_rollup(tx, object, rollup).await?)
            }
            _ => None,
        };
        let now = Utc::now();
        if let Some(settings) = input.plugin_settings.as_ref() {
            self.check_plugin_settings(object, Some(settings))?;
        }
        let mut field = FieldDefinition {
            id,
            object_id: object.id,
            api_name: field_api,
            label,
            description,
            field_type: input.field_type,
            origin,
            // A detail always has a master.
            required: input.required || input.field_type == FieldType::MasterDetail,
            unique: shape.unique,
            indexed: input.indexed || shape.unique,
            searchable: input.searchable && input.field_type.may_be_searchable(),
            track_history: input.track_history || input.field_type == FieldType::Signature,
            max_length: shape.max_length,
            scale: rollup.as_ref().map_or(shape.scale, |found| found.scale),
            options: shape.options,
            default_value: None,
            reference_object_id: reference.as_ref().map(|target| target.id),
            reference_object: reference.map(|target| target.api_name),
            reference_object_ids: allowed.iter().map(|target| target.id).collect(),
            reference_objects: allowed.into_iter().map(|target| target.api_name).collect(),
            delete_behaviour: shape.delete_behaviour,
            hierarchy: input.hierarchy,
            shown_for: None,
            // Only a plugin's picklist takes workspace values (ADR 0045 E7).
            extensible: input.extensible
                && origin == Origin::Plugin
                && matches!(
                    input.field_type,
                    FieldType::Picklist | FieldType::MultiPicklist
                ),
            lookup_filter,
            read_permission,
            write_permission,
            governance,
            read_only: input.read_only,
            formula: shape.formula,
            formula_type: rollup
                .as_ref()
                .map_or(shape.formula_type, |found| Some(found.result_type)),
            rollup: rollup.as_ref().map(|found| found.rollup.clone()),
            position: object
                .fields
                .iter()
                .map(|field| field.position)
                .max()
                .map_or(0, |max| max + 1),
            status: DefinitionStatus::Active,
            version: 1,
            created_at: now,
            created_by: Some(self.caller.user_id()),
            updated_at: now,
            updated_by: Some(self.caller.user_id()),
            plugin_settings: input.plugin_settings.clone(),
        };
        // The engine marks the workspace's values, never the caller (ADR 0045 E7).
        for option in &mut field.options {
            option.workspace = false;
        }
        let country = crate::workspace_settings::workspace_country(tx).await?;
        field.default_value = default_value(&field, input.default_value.as_ref(), country)?;
        if let Some(shown_for) = &input.shown_for {
            field.shown_for = Some(
                check_shown_for(object, &field.api_name, field.field_type, shown_for)
                    .map_err(|issue| ObjectError::Validation(vec![issue]))?,
            );
        }
        crate::field_security::check_permissions(&field)
            .map_err(|issue| ObjectError::Validation(vec![issue]))?;
        if let (Some(formula), Some(formula_type)) = (&field.formula, field.formula_type) {
            crate::formula_fields::check_formula(self, tx, object, formula, formula_type, None)
                .await?;
        }
        tx.insert_field(&field).await?;
        if field.field_type == FieldType::Formula {
            // Existing records get the new field's stored value (ADR 0021 §6).
            let updated = tx
                .object_by_id(object.id)
                .await?
                .ok_or(ObjectError::Invariant)?;
            reindex(tx, &updated).await?;
        }
        if let Some(found) = rollup {
            if let Some(mut summarised) = found.index {
                // Roll-ups read the summarised field's index rows.
                let version = summarised.version;
                summarised.indexed = true;
                summarised.version += 1;
                summarised.updated_at = now;
                summarised.updated_by = Some(self.caller.user_id());
                if !tx.update_field(&summarised, version).await? {
                    return Err(ObjectError::VersionConflict);
                }
                let detail = tx
                    .object_by_id(summarised.object_id)
                    .await?
                    .ok_or(ObjectError::Invariant)?;
                reindex(tx, &detail).await?;
            }
            let master = tx
                .object_by_id(object.id)
                .await?
                .ok_or(ObjectError::Invariant)?;
            let created = master
                .field(&field.api_name)
                .ok_or(ObjectError::Invariant)?;
            // Existing masters get their value now.
            for id in tx.record_ids(master.id).await? {
                self.recompute_rollups(tx, &master, id, &[created], context)
                    .await?;
            }
        }
        self.record_change(tx, context, Change::FieldCreated(object, &field))
            .await?;
        Ok(field)
    }

    pub async fn update_field(
        &self,
        api_name: &str,
        field_api_name: &str,
        input: UpdateField,
        context: MutationContext,
    ) -> Result<FieldDefinition, ObjectError> {
        self.update_field_guarded(
            api_name,
            field_api_name,
            input,
            FieldRules::default(),
            context,
        )
        .await
    }

    /// Changes a field and the validation rules that guard it, in one
    /// transaction: rules in `rules.set` are added or brought in line, and
    /// rules named in `rules.remove` that guard the field are removed. The
    /// checks are those of [`ObjectService::update_field`] and of the rule
    /// routes.
    pub async fn update_field_guarded(
        &self,
        api_name: &str,
        field_api_name: &str,
        input: UpdateField,
        rules: FieldRules,
        context: MutationContext,
    ) -> Result<FieldDefinition, ObjectError> {
        let guarded = !rules.set.is_empty() || !rules.remove.is_empty();
        let mut tx = self.begin().await?;
        let book = tx.label_book().await?;
        // Serialised with field deletion when the formula changes (ADR 0021).
        tx.lock_metadata().await?;
        let object = self.customisable_object(tx.as_mut(), api_name).await?;
        let field = object
            .field(field_api_name)
            .cloned()
            .ok_or(ObjectError::NotFound)?;
        // A plugin's own fields change only with the plugin, except the
        // allowlist of a related-to field, whose targets are the
        // workspace's to choose (ADR 0033 §2), and the values of an
        // extensible picklist (ADR 0045 E7).
        let values = field.origin == Origin::Plugin && only_values(&field, &input);
        if field.origin == Origin::Plugin && !only_allowlist(&field, &input) && !values {
            return Err(ObjectError::Conflict(PLUGIN_OWNED));
        }
        // A plugin field's allowlist and every field's permissions are the
        // administrators' (G10); an extensible picklist's values are also
        // theirs who may customise the object, as a workspace field's are.
        let administrative = (field.origin == Origin::Plugin && !values)
            || input.read_permission.is_some()
            || input.write_permission.is_some();
        if administrative && !self.caller.can_manage() {
            return Err(ObjectError::PermissionDenied);
        }
        let mut input = input;
        if let Some(book) = &book {
            let mut shown = field.clone();
            book.field(&mut shown);
            for option in input.options.iter_mut().flatten() {
                let of = |field: &FieldDefinition| {
                    field
                        .options
                        .iter()
                        .find(|own| own.value == option.value.trim())
                        .map(|own| own.label.clone())
                };
                if let (Some(shown), Some(own)) = (of(&shown), of(&field)) {
                    crate::translations::unspoken(&mut option.label, &shown, &own);
                }
            }
        }
        if values {
            if let Some(proposed) = input.options.take() {
                input.options = Some(workspace_values(&field, &proposed)?);
            }
        }
        // Boxed: the field checks hold a large future.
        let mut field =
            Box::pin(self.change_field_in(tx.as_mut(), &object, field, input, context)).await?;
        // A smaller allowlist may make room for an optional dependency's
        // object that was waiting (ADR 0035 G18).
        if field.field_type == FieldType::RelatedTo {
            Box::pin(self.offer_waiting_allowlists(tx.as_mut(), context)).await?;
            if let Some(current) = tx
                .object_by_id(object.id)
                .await?
                .and_then(|object| object.fields.into_iter().find(|f| f.id == field.id))
            {
                field = current;
            }
        }
        if guarded {
            // A plugin's own fields are guarded by the plugin.
            if field.origin == Origin::Plugin {
                return Err(ObjectError::Conflict(PLUGIN_OWNED));
            }
            Box::pin(self.guard_field_in(tx.as_mut(), object.id, &field, rules, context)).await?;
        }
        tx.commit().await?;
        Ok(field)
    }

    /// Validates and applies a change to one of `object`'s fields in the
    /// caller's transaction, with its evidence.
    pub(crate) async fn change_field_in(
        &self,
        tx: &mut dyn ObjectTx,
        object: &ObjectDefinition,
        mut field: FieldDefinition,
        input: UpdateField,
        context: MutationContext,
    ) -> Result<FieldDefinition, ObjectError> {
        if field.version != input.expected_version {
            return Err(ObjectError::VersionConflict);
        }
        // Search terms leave out fields with a read permission (G5).
        let reindex_before = (
            field.is_indexed(),
            field.searchable,
            field.options.clone(),
            field.read_permission.is_some(),
        );
        let allowlist_before = field.reference_object_ids.clone();
        let mut issues = Vec::new();
        if let Some(label) = input.label.as_deref() {
            match values::label("label", label, LABEL_MAX) {
                Ok(label) => field.label = label,
                Err(issue) => issues.push(issue),
            }
        }
        if let Some(description) = input.description {
            match values::description(description.as_deref()) {
                Ok(description) => field.description = description,
                Err(issue) => issues.push(issue),
            }
        }
        if let Some(required) = input.required {
            if !required && field.field_type == FieldType::MasterDetail {
                issues.push(ValidationIssue::new(
                    "required",
                    "objects.master_detail_settings_invalid",
                    "a master-detail field is always required",
                ));
            }
            field.required = required;
        }
        if let Some(filter) = input.lookup_filter {
            match crate::related::lookup_filter(field.field_type, filter.as_deref()) {
                Ok(Some(filter)) => {
                    let target = tx
                        .object_by_id(field.reference_object_id.ok_or(ObjectError::Invariant)?)
                        .await?
                        .ok_or(ObjectError::Invariant)?;
                    match self.check_lookup_filter(tx, &target, &filter).await {
                        Ok(()) => field.lookup_filter = Some(filter),
                        Err(ObjectError::Validation(found)) => issues.extend(found),
                        Err(other) => return Err(other),
                    }
                }
                Ok(None) => field.lookup_filter = None,
                Err(issue) => issues.push(issue),
            }
        }
        if let Some(shown_for) = input.shown_for {
            match shown_for {
                None => field.shown_for = None,
                Some(shown_for) => {
                    match check_shown_for(object, &field.api_name, field.field_type, &shown_for) {
                        Ok(checked) => field.shown_for = Some(checked),
                        Err(issue) => issues.push(issue),
                    }
                }
            }
        }
        if let Some(names) = input.reference_objects.as_deref() {
            match values::reference_objects(
                field.field_type,
                Some(names),
                field.origin == Origin::Plugin,
            ) {
                Ok(names) => match allowed_objects(tx, &names, self.caller.installer()).await? {
                    Ok(allowed) => {
                        field.reference_object_ids =
                            allowed.iter().map(|target| target.id).collect();
                        field.reference_objects =
                            allowed.into_iter().map(|target| target.api_name).collect();
                    }
                    Err(issue) => issues.push(issue),
                },
                Err(issue) => issues.push(issue),
            }
        }
        if let Some(indexed) = input.indexed {
            // Roll-up summaries read the fields they summarise from the
            // index (ADR 0026).
            if !indexed && rollup_uses(tx, object, Some(field.id)).await? {
                issues.push(ValidationIssue::new(
                    "indexed",
                    "objects.rollup_needs_index",
                    "a roll-up summary summarises this field, so it stays indexed",
                ));
            }
            field.indexed = indexed || field.unique;
        }
        if let Some(searchable) = input.searchable {
            field.searchable = searchable && field.field_type.may_be_searchable();
        }
        if let Some(permission) = input.read_permission {
            match crate::field_security::permission_id("read_permission", permission.as_deref()) {
                Ok(permission) => field.read_permission = permission,
                Err(issue) => issues.push(issue),
            }
            // A field that makes the record's name is read with the name.
            let names = object
                .name_from
                .as_ref()
                .is_some_and(|name_from| name_from.fields.contains(&field.api_name));
            if field.read_permission.is_some() && names {
                issues.push(ValidationIssue::new(
                    "read_permission",
                    "objects.name_from_invalid",
                    "this field makes the record's name, which every reader of the record sees"
                        .to_owned(),
                ));
            }
        }
        if let Some(permission) = input.write_permission {
            match crate::field_security::permission_id("write_permission", permission.as_deref()) {
                Ok(permission) => field.write_permission = permission,
                Err(issue) => issues.push(issue),
            }
        }
        if let Err(issue) = crate::field_security::check_permissions(&field) {
            issues.push(issue);
        }
        if let Some(governance) = input.governance {
            issues.extend(values::check_governance(&governance));
            field.governance = values::normalise_governance(governance);
        }
        // A field becoming read-only must not break an automation that sets
        // it: checked as formula changes are, below.
        if let Some(settings) = input.plugin_settings {
            self.check_plugin_settings(object, settings.as_ref())?;
            field.plugin_settings = settings;
        }
        let becoming_read_only = input.read_only == Some(true) && !field.read_only;
        if let Some(read_only) = input.read_only {
            field.read_only = read_only;
        }
        if let Some(track) = input.track_history {
            field.track_history = track;
            // Who replaced or removed a signature is always on record while
            // the object keeps history (ADR 0055 §8).
            if !track && field.field_type == FieldType::Signature {
                issues.push(ValidationIssue::new(
                    "track_history",
                    "objects.signature_history_required",
                    "a signature field always records its history",
                ));
            }
        }
        if field.field_type.holds_files()
            && (field.required || field.indexed || input.default_value.is_some())
        {
            issues.push(ValidationIssue::new(
                "field_type",
                "objects.file_field_settings_invalid",
                "photos and signature fields cannot be required, indexed or defaulted",
            ));
        }
        if let Some(position) = input.position {
            field.position = position.clamp(0, 10_000);
        }
        if let Some(max_length) = input.max_length {
            let limit = match field.field_type {
                FieldType::Text => values::TEXT_LIMIT,
                FieldType::LongText => values::LONG_TEXT_LIMIT,
                FieldType::Email => values::EMAIL_LIMIT,
                FieldType::Photos => crate::file_values::PHOTOS_LIMIT,
                _ => {
                    issues.push(ValidationIssue::new(
                        "max_length",
                        "objects.max_length_not_allowed",
                        "only text, email and photos fields have a maximum length",
                    ));
                    0
                }
            };
            if limit > 0 && !(1..=limit).contains(&max_length) {
                issues.push(ValidationIssue::new(
                    "max_length",
                    "objects.max_length_invalid",
                    format!("use 1 to {limit}"),
                ));
            } else if limit > 0 {
                field.max_length = Some(max_length);
            }
        }
        if let Some(options) = input.options.as_deref() {
            match values::picklist_options(field.field_type, options) {
                // Only a plugin's picklist has values of the workspace's
                // beside its own, and the engine marks them (ADR 0045 E7).
                Ok(options) if field.origin == Origin::Workspace => {
                    field.options = options
                        .into_iter()
                        .map(|option| PicklistOption {
                            workspace: false,
                            ..option
                        })
                        .collect();
                }
                Ok(options) => field.options = options,
                Err(issue) => issues.push(issue),
            }
        }
        if field.field_type == FieldType::Formula
            && (field.required
                || field.indexed
                || field.searchable
                || field.track_history
                || input.default_value.is_some())
        {
            issues.push(ValidationIssue::new(
                "field_type",
                "objects.formula_settings_invalid",
                "formula fields cannot be required, indexed, searchable, tracked or defaulted",
            ));
        }
        if field.field_type == FieldType::Rollup
            && (field.required || field.track_history || input.default_value.is_some())
        {
            issues.push(ValidationIssue::new(
                "field_type",
                "objects.rollup_settings_invalid",
                "roll-up summary fields cannot be required, tracked or defaulted",
            ));
        }
        // Formulas that use this one must keep working (ADR 0021), and so
        // must automations that set it when it becomes read-only.
        let dependents_before = if input.formula.is_some() || becoming_read_only {
            let mut before = crate::rules::compiling_dependents(tx).await?;
            before.remove(&field.id);
            Some(before)
        } else {
            None
        };
        let input_formula_changed = input.formula.is_some();
        match (input.formula, field.field_type) {
            (Some(formula), FieldType::Formula) => {
                let formula = formula.trim().to_owned();
                let formula_type = field.formula_type.ok_or(ObjectError::Invariant)?;
                crate::formula_fields::check_formula(
                    self,
                    tx,
                    object,
                    &formula,
                    formula_type,
                    Some(field.id),
                )
                .await?;
                field.formula = Some(formula);
            }
            (Some(_), _) => issues.push(ValidationIssue::new(
                "formula",
                "objects.formula_not_allowed",
                "only formula fields have a formula",
            )),
            (None, _) => {}
        }
        if !issues.is_empty() {
            return Err(ObjectError::Validation(issues));
        }
        if let Some(default) = input.default_value {
            let country = crate::workspace_settings::workspace_country(tx).await?;
            field.default_value = default_value(&field, default.as_ref(), country)?;
        }
        field.version += 1;
        field.updated_at = Utc::now();
        field.updated_by = Some(self.caller.user_id());
        if !tx.update_field(&field, input.expected_version).await? {
            return Err(ObjectError::VersionConflict);
        }
        let formula_changed = input_formula_changed;
        if let Some(before) = dependents_before {
            if !still_working(&before, tx).await? {
                return Err(ObjectError::Conflict("objects.field_in_use"));
            }
        }
        if formula_changed
            || reindex_before
                != (
                    field.is_indexed(),
                    field.searchable,
                    field.options.clone(),
                    field.read_permission.is_some(),
                )
        {
            let updated = tx
                .object_by_id(object.id)
                .await?
                .ok_or(ObjectError::Invariant)?;
            reindex(tx, &updated).await?;
        }
        self.record_change(tx, context, Change::FieldUpdated(object, &field))
            .await?;
        if allowlist_before != field.reference_object_ids {
            // Create actions of an object taken out can no longer fill the
            // field (ADR 0032 §4).
            self.quick_actions_after_allowlist_changed(tx, object, &field, context)
                .await?;
            // Objects that entered it are offered the related actions the
            // plugin declares on the field (ADR 0033 §3).
            if field.origin == Origin::Plugin {
                let updated = tx
                    .object_by_id(object.id)
                    .await?
                    .ok_or(ObjectError::Invariant)?;
                self.offer_related_actions(tx, &updated, Some(field.id), context)
                    .await?;
            }
        }
        Ok(field)
    }

    /// How many files deleting one field, or the object, would newly leave
    /// to be erased (ADR 0055 §5), which the member should be told before:
    /// those its records hold, in the recycle bin too. Not those that wait
    /// already, because a record stopped holding them or their field was
    /// deleted, nor those a turned-off plugin keeps from being erased. Only
    /// for those who may delete it. A member who may not read the field, or
    /// some field of the object, must not learn that it has files, so they
    /// are refused (§8); a field out of service is never counted.
    pub async fn files_going_with(
        &self,
        api_name: &str,
        field_api_name: Option<&str>,
    ) -> Result<u64, ObjectError> {
        let mut tx = self.begin_read().await?;
        self.files_going_with_in(tx.as_mut(), api_name, field_api_name)
            .await
            .map(|(files, _)| files)
    }

    /// What deleting a field takes with it, for the member to be told before:
    /// [`files_going_with`](Self::files_going_with), under its rules, and the
    /// quick actions the deletion would delete (ADR 0032 §4). Those on
    /// objects the caller may not customise are not among them.
    pub async fn field_deletion_preview(
        &self,
        api_name: &str,
        field_api_name: &str,
    ) -> Result<FieldDeletionPreview, ObjectError> {
        let mut tx = self.begin_read().await?;
        let (files, object) = self
            .files_going_with_in(tx.as_mut(), api_name, Some(field_api_name))
            .await?;
        let field = object.field(field_api_name).ok_or(ObjectError::NotFound)?;
        let quick_actions = self
            .quick_actions_going_with(tx.as_mut(), &object, field)
            .await?;
        Ok(FieldDeletionPreview {
            files,
            quick_actions,
        })
    }

    async fn files_going_with_in(
        &self,
        tx: &mut dyn ObjectTx,
        api_name: &str,
        field_api_name: Option<&str>,
    ) -> Result<(u64, ObjectDefinition), ObjectError> {
        let object = match field_api_name {
            Some(_) => self.customisable_object(tx, api_name).await?,
            None => {
                self.caller.require_manage()?;
                self.active_object(tx, api_name).await?
            }
        };
        let field = field_api_name
            .map(|name| object.field(name).ok_or(ObjectError::NotFound))
            .transpose()?;
        let access = self.access(tx).await?;
        let hidden = self.hidden_fields(tx, &access, &object).await?;
        if field.map_or(!hidden.is_empty(), |field| hidden.contains(&field.api_name)) {
            return Err(ObjectError::PermissionDenied);
        }
        let files = tx
            .count_field_files(object.id, field.map(|field| field.id))
            .await?;
        Ok((files, object))
    }

    pub async fn delete_field(
        &self,
        api_name: &str,
        field_api_name: &str,
        expected_version: i64,
        context: MutationContext,
    ) -> Result<FieldDefinition, ObjectError> {
        let mut tx = self.begin().await?;
        // Serialised with metadata changes, so no rule or formula field can
        // start depending on a field while it is being deleted (ADR 0021).
        tx.lock_metadata().await?;
        let object = self.customisable_object(tx.as_mut(), api_name).await?;
        let mut field = object
            .field(field_api_name)
            .cloned()
            .ok_or(ObjectError::NotFound)?;
        if field.origin == Origin::Plugin {
            return Err(ObjectError::Conflict(PLUGIN_OWNED));
        }
        if field.version != expected_version {
            return Err(ObjectError::VersionConflict);
        }
        // A roll-up summary that reads the field keeps it (ADR 0026), and
        // so do the object's path (ADR 0037 §2), its calendar fields
        // (ADR 0041 §4) and a field shown for some of its values (ADR 0045
        // E5).
        let named = |name: &Option<String>| name.as_deref() == Some(field.api_name.as_str());
        if rollup_uses(tx.as_mut(), &object, Some(field.id)).await?
            || named(&object.path_field)
            || named(&object.calendar_start)
            || named(&object.calendar_end)
            // A field shown only for some of its values (ADR 0045 E5).
            || object.fields.iter().any(|other| {
                other.is_active()
                    && other
                        .shown_for
                        .as_ref()
                        .is_some_and(|shown_for| shown_for.field == field.api_name)
            })
            || object
                .name_from
                .as_ref()
                .is_some_and(|name_from| name_from.fields.contains(&field.api_name))
        {
            return Err(ObjectError::Conflict("objects.field_in_use"));
        }
        let mut rules_before = crate::rules::compiling_dependents(tx.as_mut()).await?;
        rules_before.remove(&field.id);
        field.status = DefinitionStatus::Deleted;
        field.version += 1;
        field.updated_at = self.stamp_time();
        // The files it held wait from now (ADR 0055 §5).
        self.note_removal_clock(tx.as_mut(), field.updated_at)
            .await?;
        field.updated_by = Some(self.caller.user_id());
        if !tx.update_field(&field, expected_version).await? {
            return Err(ObjectError::VersionConflict);
        }
        // A rule, formula field or automation that needs the field keeps it
        // (ADR 0021, ADR 0022).
        if !still_working(&rules_before, tx.as_mut()).await? {
            return Err(ObjectError::Conflict("objects.field_in_use"));
        }
        tx.drop_field_index(field.id).await?;
        if field.searchable {
            // Its values must stop finding records (ADR 0020).
            let remaining = self.active_object(tx.as_mut(), api_name).await?;
            reindex(tx.as_mut(), &remaining).await?;
        }
        self.record_change(tx.as_mut(), context, Change::FieldDeleted(&object, &field))
            .await?;
        // Quick actions stop using the field; those that depend on it go
        // (ADR 0032 §4).
        self.quick_actions_after_field_deleted(tx.as_mut(), &object, &field, context)
            .await?;
        tx.commit().await?;
        Ok(field)
    }

    pub async fn object_permissions(
        &self,
        api_name: &str,
    ) -> Result<Vec<RolePermission>, ObjectError> {
        self.caller.require_manage()?;
        let mut tx = self.begin().await?;
        let object = self.active_object(tx.as_mut(), api_name).await?;
        let permissions = tx.object_permissions(object.id).await?;
        tx.commit().await?;
        Ok(permissions)
    }

    /// Replaces one role's object permissions. The kernel verifies the role
    /// belongs to the workspace before calling.
    pub async fn set_object_permission(
        &self,
        api_name: &str,
        role_id: Uuid,
        access: AccessFlags,
        context: MutationContext,
    ) -> Result<RolePermission, ObjectError> {
        self.caller.require_manage()?;
        let mut tx = self.begin().await?;
        // Serialises with the migrator's grants, which read before writing.
        tx.lock_metadata().await?;
        let object = self.active_object(tx.as_mut(), api_name).await?;
        let permission = RolePermission {
            role_id,
            access: access.normalised(),
        };
        tx.set_object_permission(object.id, &permission, self.caller.user_id())
            .await?;
        self.record_change(
            tx.as_mut(),
            context,
            Change::PermissionsChanged(&object, role_id),
        )
        .await?;
        tx.commit().await?;
        Ok(permission)
    }

    // --- Records ----------------------------------------------------------

    /// The record's values restricted to the object's active fields.
    pub(crate) fn project(object: &ObjectDefinition, mut record: Record) -> Record {
        record.values.retain(|key, _| object.field(key).is_some());
        // Notes turned off are hidden, not cleared (ADR 0051 §4).
        if !object.notes_enabled {
            record.notes = None;
        }
        record
    }

    /// The visibility predicate for lists of `object`, or `None` when every
    /// record the caller's object access allows is visible. A detail
    /// object's records follow their primary master (ADR 0025).
    pub(crate) async fn visibility_of(
        &self,
        tx: &mut dyn ObjectTx,
        access: &ObjectAccess,
        object: &ObjectDefinition,
    ) -> Result<Option<sharing::Visibility>, ObjectError> {
        let flags = access.for_object(object.id);
        let Some(field) = object.primary_master() else {
            return Ok(sharing::visibility(&self.caller, flags, object));
        };
        let master = tx
            .object_by_id(field.reference_object_id.ok_or(ObjectError::Invariant)?)
            .await?
            .ok_or(ObjectError::Invariant)?;
        Ok(sharing::detail_visibility(
            &self.caller,
            flags,
            field.id,
            access.for_object(master.id),
            &master,
        ))
    }

    /// What the caller may do with one record (ADR 0016); a detail record
    /// follows its primary master (ADR 0025).
    pub(crate) async fn rights_on(
        &self,
        tx: &mut dyn ObjectTx,
        access: &ObjectAccess,
        object: &ObjectDefinition,
        record: &Record,
    ) -> Result<RecordRights, ObjectError> {
        let Some(field) = object.primary_master() else {
            return self.own_rights(tx, access, object, record).await;
        };
        let flags = access.for_object(object.id);
        if !flags.read {
            return Ok(RecordRights::default());
        }
        let master = match record.values.get(&field.api_name).and_then(Value::as_str) {
            Some(public_id) => tx.record_by_public_id(public_id).await?,
            None => None,
        };
        let master_rights = match master.filter(|master| master.deleted_at.is_none()) {
            Some(master) => match tx.object_by_id(master.object_id).await? {
                Some(master_object) => self.own_rights(tx, access, &master_object, &master).await?,
                None => RecordRights::default(),
            },
            None => RecordRights::default(),
        };
        Ok(sharing::detail_rights(flags, master_rights))
    }

    /// What the caller may do with one record from its owner, the object's
    /// default and manual shares (ADR 0016).
    async fn own_rights(
        &self,
        tx: &mut dyn ObjectTx,
        access: &ObjectAccess,
        object: &ObjectDefinition,
        record: &Record,
    ) -> Result<RecordRights, ObjectError> {
        let flags = access.for_object(object.id);
        if !flags.read {
            return Ok(RecordRights::default());
        }
        let share = if flags.modify_all || sharing::owns(&self.caller, object, record.owner_id) {
            None
        } else {
            tx.share_access(record.id, self.caller.user_id(), self.caller.role_ids())
                .await?
        };
        Ok(sharing::rights(
            &self.caller,
            flags,
            object,
            record.owner_id,
            share,
        ))
    }

    /// Whether the caller can see a record of any object, for lookups and
    /// their names. `objects` caches definitions within one request.
    pub(crate) async fn can_see(
        &self,
        tx: &mut dyn ObjectTx,
        access: &ObjectAccess,
        objects: &mut BTreeMap<Uuid, Option<ObjectDefinition>>,
        record: &Record,
    ) -> Result<bool, ObjectError> {
        if record.deleted_at.is_some() || !access.for_object(record.object_id).read {
            return Ok(false);
        }
        let cached = match objects.get(&record.object_id) {
            Some(cached) => cached.clone(),
            None => {
                let loaded = tx
                    .object_by_id(record.object_id)
                    .await?
                    .filter(ObjectDefinition::is_active);
                objects.insert(record.object_id, loaded.clone());
                loaded
            }
        };
        let Some(object) = cached else {
            return Ok(false);
        };
        Ok(self.rights_on(tx, access, &object, record).await?.read)
    }

    /// Resolves the record's lookups to record ids. A lookup the member set
    /// must point to a record they can see; one set by an automation
    /// (`trusted`), or any lookup when an automation writes (`access` is
    /// `None`), only to an existing record.
    #[allow(clippy::too_many_arguments)]
    async fn resolve_references(
        &self,
        tx: &mut dyn ObjectTx,
        access: Option<&ObjectAccess>,
        object: &ObjectDefinition,
        record_id: Uuid,
        saved: Option<&str>,
        values: &BTreeMap<String, Value>,
        previous: &BTreeMap<String, Value>,
        trusted: &BTreeSet<String>,
    ) -> Result<BTreeMap<Uuid, Uuid>, ObjectError> {
        // What `$record.id` stands for in lookup filters (ADR 0045 E1): a
        // record not yet saved has none.
        let record_param = match saved {
            Some(public_id) => crate::query::plan::RecordParam::Saved(public_id.to_owned()),
            None => crate::query::plan::RecordParam::Unsaved,
        };
        let mut resolved = BTreeMap::new();
        let mut issues = Vec::new();
        let mut objects = BTreeMap::new();
        for field in object
            .fields
            .iter()
            .filter(|field| field.is_active() && field.field_type.holds_reference())
        {
            let master = field.field_type == FieldType::MasterDetail;
            let before = previous.get(&field.api_name).and_then(Value::as_str);
            let Some(public_id) = values.get(&field.api_name).and_then(Value::as_str) else {
                continue;
            };
            // A detail stays with the master it was created under.
            if master && before.is_some_and(|before| before != public_id) {
                issues.push(ValidationIssue::new(
                    field.api_name.clone(),
                    "records.master_locked",
                    "a detail cannot move to another master",
                ));
                continue;
            }
            let mut target = tx.record_by_public_id(public_id).await?;
            // A new detail holds its master until it commits, so a
            // concurrent delete either sees it and cascades or is seen
            // here as deleted (ADR 0025).
            // Exclusive, because saving a detail also updates its master's
            // roll-up summaries (ADR 0026); masters are locked before their
            // details, as a cascade from a master does.
            if let (true, Some(found)) = (master, &target) {
                let id = found.id;
                tx.lock_record(id, true).await?;
                target = tx.record_by_id(id).await?;
            }
            // A lookup the change leaves alone is kept as it is: an editor
            // who cannot read its target may still change other fields.
            if before == Some(public_id) {
                if let Some(target) = target {
                    resolved.insert(field.id, target.id);
                }
                continue;
            }
            // A target the caller cannot see is reported exactly like a
            // missing one.
            let related_to = field.field_type == FieldType::RelatedTo;
            let visible = match (&target, access) {
                (Some(target), _)
                    if !related_to && Some(target.object_id) != field.reference_object_id =>
                {
                    false
                }
                (Some(target), Some(access)) if !trusted.contains(&field.api_name) => {
                    self.can_see(tx, access, &mut objects, target).await?
                }
                // Automations skip member visibility, but never point at a
                // record of a suspended plugin object (ADR 0033 §2).
                (Some(target), _) => {
                    target.deleted_at.is_none()
                        && tx
                            .object_by_id(target.object_id)
                            .await?
                            .is_some_and(|object| object.is_active())
                }
                (None, _) => false,
            };
            // New values meet the field's lookup filter (ADR 0028). Like
            // visibility, the filter binds members, not automations.
            let filtered = match (&target, access, &field.lookup_filter) {
                (Some(target), Some(access), Some(filter))
                    if visible && !trusted.contains(&field.api_name) =>
                {
                    self.meets_lookup_filter(
                        tx,
                        access,
                        field,
                        filter,
                        &target.public_id,
                        &record_param,
                    )
                    .await?
                }
                _ => true,
            };
            // Adding a detail is editing its master (ADR 0025).
            let editable = match (&target, access) {
                (Some(target), Some(access))
                    if visible && master && !trusted.contains(&field.api_name) =>
                {
                    match tx.object_by_id(target.object_id).await? {
                        Some(target_object) => {
                            self.own_rights(tx, access, &target_object, target)
                                .await?
                                .edit
                        }
                        None => false,
                    }
                }
                _ => true,
            };
            // A related-to value must point to an object its allowlist
            // names now; one taken out keeps the values it had (ADR 0033).
            // Only a target the writer sees is told apart from a missing one.
            let allowed = match &target {
                Some(target) if related_to => {
                    field.reference_object_ids.contains(&target.object_id)
                }
                _ => true,
            };
            // A hierarchy binds automations too: no writer may make a cycle
            // or a chain deeper than the limit (ADR 0045 E3).
            let hierarchy = match &target {
                Some(target) if visible && field.hierarchy => {
                    Self::hierarchy_problem(tx, object, field, record_id, target.id).await?
                }
                _ => None,
            };
            match target {
                Some(_) if visible && !allowed => issues.push(ValidationIssue::new(
                    field.api_name.clone(),
                    "records.reference_object_not_allowed",
                    "choose a record of one of the objects this field allows",
                )),
                Some(_) if visible && !filtered => issues.push(ValidationIssue::new(
                    field.api_name.clone(),
                    "records.lookup_filter_mismatch",
                    "choose a record that meets this field's filter",
                )),
                Some(_) if visible && !editable => issues.push(ValidationIssue::new(
                    field.api_name.clone(),
                    "records.master_read_only",
                    "you can add details only to a record you can edit",
                )),
                Some(_) if visible && hierarchy.is_some() => {
                    if let Some((code, detail)) = hierarchy {
                        issues.push(ValidationIssue::new(field.api_name.clone(), code, detail));
                    }
                }
                Some(target) if visible => {
                    resolved.insert(field.id, target.id);
                }
                _ => issues.push(ValidationIssue::new(
                    field.api_name.clone(),
                    "records.reference_not_found",
                    "choose an existing record",
                )),
            }
        }
        if issues.is_empty() {
            Ok(resolved)
        } else {
            Err(ObjectError::Validation(issues))
        }
    }

    /// Whether pointing `record_id`'s hierarchy lookup `field` at `target_id`
    /// would make a cycle or a chain deeper than [`HIERARCHY_MAX_DEPTH`](crate::model::HIERARCHY_MAX_DEPTH)
    /// levels, counting the records already below `record_id` (ADR 0045
    /// E3). Runs as the system: the chain is checked whole, whoever can
    /// read it. The recycle bin counts, so restoring a record cannot make
    /// a cycle either.
    pub(crate) async fn hierarchy_problem(
        tx: &mut dyn ObjectTx,
        object: &ObjectDefinition,
        field: &FieldDefinition,
        record_id: Uuid,
        target_id: Uuid,
    ) -> Result<Option<(&'static str, &'static str)>, ObjectError> {
        const CYCLE: (&str, &str) = (
            "records.hierarchy_cycle",
            "choose a record that is not this one or below it",
        );
        const TOO_DEEP: (&str, &str) = (
            "records.hierarchy_too_deep",
            "a hierarchy has at most 10 levels",
        );
        tx.lock_hierarchy(field.id).await?;
        // Read again under the lock, so a change committed meanwhile is seen.
        let mut current = tx.record_by_id(target_id).await?;
        let mut above = 0;
        while let Some(record) = current {
            if record.id == record_id {
                return Ok(Some(CYCLE));
            }
            above += 1;
            if above >= crate::model::HIERARCHY_MAX_DEPTH {
                return Ok(Some(TOO_DEEP));
            }
            current = match record.values.get(&field.api_name).and_then(Value::as_str) {
                Some(parent) => tx
                    .record_by_public_id(parent)
                    .await?
                    .filter(|parent| parent.object_id == object.id),
                None => None,
            };
        }
        let below = tx
            .hierarchy_height(
                field.id,
                record_id,
                crate::model::HIERARCHY_MAX_DEPTH - above,
            )
            .await?;
        Ok((above + 1 + below > crate::model::HIERARCHY_MAX_DEPTH).then_some(TOO_DEEP))
    }

    pub async fn create_record(
        &self,
        api_name: &str,
        body: &Map<String, Value>,
        context: MutationContext,
    ) -> Result<Record, ObjectError> {
        self.create_record_marked(api_name, body, context, None)
            .await
    }

    /// A create, re-checked against the assistant policy when `marker` says
    /// a device's assistant made it (ADR 0034 §6).
    pub(crate) async fn create_record_marked(
        &self,
        api_name: &str,
        body: &Map<String, Value>,
        context: MutationContext,
        marker: Option<&crate::AssistantMarker>,
    ) -> Result<Record, ObjectError> {
        let mut run = Run::default();
        let result = self
            .create_record_in(api_name, body, context, marker, &mut run)
            .await;
        self.keep_failed_runs(run, result).await
    }

    async fn create_record_in(
        &self,
        api_name: &str,
        body: &Map<String, Value>,
        context: MutationContext,
        marker: Option<&crate::AssistantMarker>,
        run: &mut Run,
    ) -> Result<Record, ObjectError> {
        let mut tx = self.begin().await?;
        let access = self.access(tx.as_mut()).await?;
        let (object, record) = self
            .create_record_tx(tx.as_mut(), &access, api_name, body, context, run)
            .await?;
        if let Some(marker) = marker {
            self.check_assistant_write(
                tx.as_mut(),
                &object,
                crate::assistant_policy::AssistantWrite::Create,
                marker,
            )
            .await?;
        }
        tx.commit().await?;
        self.with_formula(&object, record).await
    }

    /// The create record step inside a caller's transaction, for
    /// requests that make several changes at once.
    pub(crate) async fn create_record_tx(
        &self,
        tx: &mut dyn ObjectTx,
        access: &ObjectAccess,
        api_name: &str,
        body: &Map<String, Value>,
        context: MutationContext,
        run: &mut Run,
    ) -> Result<(ObjectDefinition, Record), ObjectError> {
        let object = self.active_object(tx, api_name).await?;
        let flags = access.for_object(object.id);
        if !flags.read {
            return Err(ObjectError::NotFound);
        }
        if !flags.create {
            return Err(ObjectError::PermissionDenied);
        }
        let Some(id) = body.get("id") else {
            let record = self
                .insert_new(tx, Some(access), &object, body, context, run, None)
                .await?;
            return Ok((object, record));
        };
        // A device assigned the id (ADR 0031).
        let id = id
            .as_str()
            .and_then(|id| platform_id::PublicId::parse(id).ok())
            .filter(|id| id.prefix() == object.key_prefix && id.is_client_assigned())
            .ok_or_else(|| {
                ObjectError::invalid(
                    "id",
                    "records.id_invalid",
                    "an assigned id must be in the device range for this object",
                )
            })?;
        // A create and its retry may overlap: the second waits here until the
        // first commits, then finds its record.
        tx.lock_object(object.id, true).await?;
        if let Some(existing) = tx.record_by_public_id(id.as_str()).await? {
            // A device that retries a create it already pushed gets the
            // record back; anyone else's record keeps the id.
            if existing.object_id == object.id && existing.created_by == Some(self.caller.user_id())
            {
                let rights = self.rights_on(tx, access, &object, &existing).await?;
                if rights.read {
                    return Ok((object, existing));
                }
            }
            return Err(ObjectError::Conflict("records.id_taken"));
        }
        let mut values = body.clone();
        values.remove("id");
        let record = self
            .insert_new(
                tx,
                Some(access),
                &object,
                &values,
                context,
                run,
                Some(id.as_str().to_owned()),
            )
            .await?;
        Ok((object, record))
    }

    /// Writes a new record with everything a save does: before-save
    /// automations, lookups, validation rules, indexes, evidence, history
    /// and after-save automations (ADR 0022). `access` is the member's, or
    /// `None` when an automation writes in system context.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn insert_new(
        &self,
        tx: &mut dyn ObjectTx,
        access: Option<&ObjectAccess>,
        object: &ObjectDefinition,
        body: &Map<String, Value>,
        context: MutationContext,
        run: &mut Run,
        public_id: Option<String>,
    ) -> Result<Record, ObjectError> {
        // A master-detail field committed since `object` was read would
        // leave this record without a master (ADR 0025), and a roll-up
        // summary without its starting value (ADR 0026).
        tx.lock_object(object.id, false).await?;
        let guarded = object
            .fields
            .iter()
            .filter(|field| {
                field.is_active()
                    && matches!(
                        field.field_type,
                        FieldType::MasterDetail | FieldType::Rollup
                    )
            })
            .count();
        if tx.guarded_field_count(object.id).await? != guarded {
            return Err(ObjectError::Conflict("records.definition_changed"));
        }
        // Field-level security applies to the member's own values; an
        // automation writes in system context (G5).
        if let Some(access) = access {
            Self::check_readable_input(access, object, body)?;
        }
        let country = crate::workspace_settings::workspace_country(tx).await?;
        let change = apply_values(object, &BTreeMap::new(), body, true, country)
            .map_err(ObjectError::Validation)?;
        if let Some(access) = access {
            Self::check_writable_input(access, object, body, &change.changed, true)?;
        } else {
            // Not even the platform changes a read-only field.
            Self::check_read_only_input(object, body, &change.changed, true)?;
        }
        let public_id = match public_id {
            Some(public_id) => public_id,
            None if self.client_ids => {
                // The random tail of a version 7 UUID.
                let random = Uuid::now_v7().as_u128() as u64;
                platform_id::PublicId::new_client(&object.key_prefix, random)
                    .map_err(|_| ObjectError::Invariant)?
                    .as_str()
                    .to_owned()
            }
            None => {
                let sequence = tx.next_record_sequence(object.id).await?;
                platform_id::PublicId::new(&object.key_prefix, sequence)
                    .map_err(|_| ObjectError::Invariant)?
                    .as_str()
                    .to_owned()
            }
        };
        // An auto-numbered name (ADR 0045 E4). A device's is provisional,
        // from its own count: the server numbers the record on sync.
        let name = match (&object.name_auto, change.name) {
            (Some(name_auto), None) => {
                let number = tx.next_name_sequence(object.id).await?;
                if self.client_ids {
                    name_auto.provisional(number)
                } else {
                    name_auto.name(number)
                }
            }
            (_, name) => name.ok_or(ObjectError::Invariant)?,
        };
        let now = Utc::now();
        let actor = Some(self.caller.user_id());
        let mut record = Record {
            id: Uuid::now_v7(),
            object_id: object.id,
            public_id,
            name,
            notes: change.notes.flatten(),
            owner_id: actor,
            record_type_id: None,
            values: change.values,
            version: 1,
            created_at: now,
            created_by: actor,
            updated_at: now,
            updated_by: actor,
            touched_at: now,
            archived_at: None,
            deleted_at: None,
            deleted_by: None,
        };
        // A new master has no details yet: its counts and sums are zero.
        for field in rollup_fields(object) {
            if let Some(value) = rollup_json(field, None) {
                record.values.insert(field.api_name.clone(), value);
            }
        }
        let mut changed = change.changed;
        if record.notes.is_some() {
            changed.push(crate::values::NOTES.into());
        }
        let trusted = self
            .before_save(tx, object, None, &mut record, &mut changed, context, run)
            .await?;
        let references = self
            .resolve_references(
                tx,
                access,
                object,
                record.id,
                None,
                &record.values,
                &BTreeMap::new(),
                &trusted,
            )
            .await?;
        self.enforce_rules(tx, object, None, &record).await?;
        tx.insert_record(&record).await?;
        tx.replace_index(
            record.id,
            &stored_index(
                object,
                &record,
                &references,
                &crate::formula_fields::stored_formulas(object),
            ),
        )
        .await?;
        changed.retain(|field| field != "name");
        changed.sort();
        changed.dedup();
        changed.insert(0, "name".into());
        self.record_change(
            tx,
            context,
            Change::RecordCreated(object, &record, &changed),
        )
        .await?;
        self.note_automatic(tx, &record, access.map(|_| &trusted))
            .await?;
        self.track(tx, object, None, &record, HistoryKind::Created, context)
            .await?;
        self.refresh_rollups(tx, object, &record, None, context)
            .await?;
        self.after_save(tx, object, SaveEvent::Create, None, &record, context, run)
            .await?;
        Ok(record)
    }

    /// Names of the records the given records' lookups point to, keyed by the
    /// target's public id, so callers can show a name instead of an id. A
    /// target the caller cannot read, or one in the recycle bin, is left
    /// out, exactly as if it were missing.
    pub async fn related_names(
        &self,
        api_name: &str,
        records: &[Record],
    ) -> Result<BTreeMap<String, String>, ObjectError> {
        Ok(self
            .related_targets(api_name, records)
            .await?
            .into_iter()
            .map(|(id, target)| (id, target.name))
            .collect())
    }

    /// The records the given records' lookup, master-detail and related-to
    /// fields point to, keyed by the target's public id: each one's name and
    /// object, so callers can show and link to it. A target the caller
    /// cannot read, or one in the recycle bin, is left out, exactly as if it
    /// were missing.
    pub async fn related_targets(
        &self,
        api_name: &str,
        records: &[Record],
    ) -> Result<BTreeMap<String, RelatedTarget>, ObjectError> {
        let mut tx = self.begin().await?;
        let access = self.access(tx.as_mut()).await?;
        let object = self.active_object(tx.as_mut(), api_name).await?;
        let lookups: Vec<&FieldDefinition> = object
            .fields
            .iter()
            .filter(|field| field.is_active() && field.field_type.holds_reference())
            .collect();
        let mut names = BTreeMap::new();
        let mut objects = BTreeMap::new();
        for record in records {
            for field in &lookups {
                let Some(public_id) = record.values.get(&field.api_name).and_then(Value::as_str)
                else {
                    continue;
                };
                if names.contains_key(public_id) {
                    continue;
                }
                let Some(target) = tx.record_by_public_id(public_id).await? else {
                    continue;
                };
                if !self
                    .can_see(tx.as_mut(), &access, &mut objects, &target)
                    .await?
                {
                    continue;
                }
                // `can_see` cached the target's active object.
                let Some(Some(target_object)) = objects.get(&target.object_id) else {
                    continue;
                };
                names.insert(
                    public_id.to_owned(),
                    RelatedTarget {
                        name: target.name,
                        object: target_object.api_name.clone(),
                    },
                );
            }
        }
        tx.commit().await?;
        Ok(names)
    }

    pub async fn get_record(
        &self,
        api_name: &str,
        public_id: &str,
        include_deleted: bool,
    ) -> Result<Record, ObjectError> {
        Ok(self
            .get_record_with_rights(api_name, public_id, include_deleted)
            .await?
            .0)
    }

    /// A record and what the caller may do with it. A record the caller
    /// cannot see is missing.
    pub async fn get_record_with_rights(
        &self,
        api_name: &str,
        public_id: &str,
        include_deleted: bool,
    ) -> Result<(Record, RecordRights), ObjectError> {
        let mut tx = self.begin().await?;
        let access = self.access(tx.as_mut()).await?;
        let object = self.active_object(tx.as_mut(), api_name).await?;
        if !access.for_object(object.id).read {
            return Err(ObjectError::NotFound);
        }
        let record = tx
            .record(object.id, public_id)
            .await?
            .filter(|record| include_deleted || record.deleted_at.is_none())
            .ok_or(ObjectError::NotFound)?;
        let rights = self
            .rights_on(tx.as_mut(), &access, &object, &record)
            .await?;
        if !rights.read {
            return Err(ObjectError::NotFound);
        }
        tx.commit().await?;
        Ok((
            self.with_formula(&object, Self::project(&object, record))
                .await?,
            rights,
        ))
    }

    /// Applies a partial change: `name` and field API names, `null` clears.
    pub async fn update_record(
        &self,
        api_name: &str,
        public_id: &str,
        expected_version: i64,
        body: &Map<String, Value>,
        context: MutationContext,
    ) -> Result<Record, ObjectError> {
        self.update_record_marked(api_name, public_id, expected_version, body, context, None)
            .await
    }

    /// An update, re-checked against the assistant policy when `marker`
    /// says a device's assistant made it (ADR 0034 §6).
    pub(crate) async fn update_record_marked(
        &self,
        api_name: &str,
        public_id: &str,
        expected_version: i64,
        body: &Map<String, Value>,
        context: MutationContext,
        marker: Option<&crate::AssistantMarker>,
    ) -> Result<Record, ObjectError> {
        let mut run = Run::default();
        let result = self
            .update_record_in(
                (api_name, public_id, expected_version),
                body,
                context,
                marker,
                &mut run,
            )
            .await;
        self.keep_failed_runs(run, result).await
    }

    async fn update_record_in(
        &self,
        (api_name, public_id, expected_version): (&str, &str, i64),
        body: &Map<String, Value>,
        context: MutationContext,
        marker: Option<&crate::AssistantMarker>,
        run: &mut Run,
    ) -> Result<Record, ObjectError> {
        let mut tx = self.begin().await?;
        let access = self.access(tx.as_mut()).await?;
        let (object, record) = self
            .update_record_tx(
                tx.as_mut(),
                &access,
                api_name,
                public_id,
                expected_version,
                body,
                context,
                run,
            )
            .await?;
        if let Some(marker) = marker {
            self.check_assistant_write(
                tx.as_mut(),
                &object,
                crate::assistant_policy::AssistantWrite::Update,
                marker,
            )
            .await?;
        }
        tx.commit().await?;
        self.with_formula(&object, Self::project(&object, record))
            .await
    }

    /// The update record step inside a caller's transaction, for
    /// requests that make several changes at once.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn update_record_tx(
        &self,
        tx: &mut dyn ObjectTx,
        access: &ObjectAccess,
        api_name: &str,
        public_id: &str,
        expected_version: i64,
        body: &Map<String, Value>,
        context: MutationContext,
        run: &mut Run,
    ) -> Result<(ObjectDefinition, Record), ObjectError> {
        let object = self.active_object(tx, api_name).await?;
        let flags = access.for_object(object.id);
        if !flags.read {
            return Err(ObjectError::NotFound);
        }
        if !flags.edit {
            return Err(ObjectError::PermissionDenied);
        }
        let current = tx
            .record(object.id, public_id)
            .await?
            .filter(|record| record.deleted_at.is_none())
            .ok_or(ObjectError::NotFound)?;
        let rights = self.rights_on(tx, access, &object, &current).await?;
        if !rights.read {
            return Err(ObjectError::NotFound);
        }
        if !rights.edit {
            return Err(ObjectError::PermissionDenied);
        }
        if current.version != expected_version {
            return Err(ObjectError::VersionConflict);
        }
        let record = self
            .update_existing(tx, Some(access), &object, current, body, context, run)
            .await?;
        Ok((object, record))
    }

    /// Writes a change to a stored record with everything a save does, like
    /// [`Self::insert_new`]. An automation's change that changes nothing is
    /// not written, which also ends automations that update each other.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn update_existing(
        &self,
        tx: &mut dyn ObjectTx,
        access: Option<&ObjectAccess>,
        object: &ObjectDefinition,
        current: Record,
        body: &Map<String, Value>,
        context: MutationContext,
        run: &mut Run,
    ) -> Result<Record, ObjectError> {
        self.update_existing_with(tx, access, object, current, body, None, context, run)
            .await
    }

    /// [`Self::update_existing`], where `files` is a field that holds files
    /// and its new references, which only the engine writes (ADR 0055 §2).
    /// The caller has checked that the member may change that field.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn update_existing_with(
        &self,
        tx: &mut dyn ObjectTx,
        access: Option<&ObjectAccess>,
        object: &ObjectDefinition,
        current: Record,
        body: &Map<String, Value>,
        files: Option<(String, Value)>,
        context: MutationContext,
        run: &mut Run,
    ) -> Result<Record, ObjectError> {
        if let Some(access) = access {
            Self::check_readable_input(access, object, body)?;
        }
        let country = crate::workspace_settings::workspace_country(tx).await?;
        let change = apply_values(object, &current.values, body, false, country)
            .map_err(ObjectError::Validation)?;
        if let Some(access) = access {
            Self::check_writable_input(access, object, body, &change.changed, false)?;
        } else {
            Self::check_read_only_input(object, body, &change.changed, false)?;
        }
        let mut changed = change.changed;
        let mut record = current.clone();
        if let Some(name) = change.name {
            if name != record.name {
                changed.push("name".into());
            }
            record.name = name;
        }
        if let Some(notes) = change.notes {
            if notes != record.notes {
                changed.push(crate::values::NOTES.into());
            }
            record.notes = notes;
        }
        record.values = change.values;
        if let Some((field, value)) = files {
            record.values.insert(field.clone(), value);
            changed.push(field);
        }
        if access.is_none() && changed.is_empty() {
            return Ok(current);
        }
        self.stamp(&mut record);
        let trusted = self
            .before_save(
                tx,
                object,
                Some(&current),
                &mut record,
                &mut changed,
                context,
                run,
            )
            .await?;
        let references = self
            .resolve_references(
                tx,
                access,
                object,
                record.id,
                Some(&current.public_id),
                &record.values,
                &current.values,
                &trusted,
            )
            .await?;
        self.enforce_rules(tx, object, Some(&current), &record)
            .await?;
        if !tx.update_record(&record, current.version).await? {
            return Err(ObjectError::VersionConflict);
        }
        tx.replace_index(
            record.id,
            &stored_index(
                object,
                &record,
                &references,
                &crate::formula_fields::stored_formulas(object),
            ),
        )
        .await?;
        let named = changed.iter().any(|field| field == "name");
        changed.retain(|field| field != "name");
        changed.sort();
        changed.dedup();
        if named {
            changed.insert(0, "name".into());
        }
        let files = self
            .settle_files(
                tx,
                object,
                &current.values,
                &record.values,
                record.updated_at,
            )
            .await?;
        self.record_change_with(
            tx,
            context,
            Change::RecordUpdated(object, &record, &changed),
            files,
        )
        .await?;
        self.note_automatic(tx, &record, access.map(|_| &trusted))
            .await?;
        self.track(
            tx,
            object,
            Some(&current),
            &record,
            HistoryKind::Changed,
            context,
        )
        .await?;
        self.refresh_rollups(tx, object, &record, None, context)
            .await?;
        self.after_save(
            tx,
            object,
            SaveEvent::Update,
            Some(&current),
            &record,
            context,
            run,
        )
        .await?;
        Ok(record)
    }

    /// Deleting and undeleting need ownership, the hierarchy above the
    /// owner, or modify all; an invisible record is missing.
    async fn require_delete(
        &self,
        tx: &mut dyn ObjectTx,
        access: &ObjectAccess,
        object: &ObjectDefinition,
        record: &Record,
    ) -> Result<(), ObjectError> {
        let rights = self.rights_on(tx, access, object, record).await?;
        if !rights.read {
            Err(ObjectError::NotFound)
        } else if !rights.delete {
            Err(ObjectError::PermissionDenied)
        } else {
            Ok(())
        }
    }

    /// Writes the history a change leaves (ADR 0017). Nothing is kept unless
    /// the object tracks history; then the lifecycle, name and owner are
    /// kept, and the values of fields that track history.
    /// In a replica, marks the fields the change just recorded for `record`
    /// wrote without the member writing them: those in `trusted`, which
    /// before-save automations set, or every field when `trusted` is `None`
    /// because an automation made the whole change. An edit handed back to
    /// the member holds only what they wrote themselves (ADR 0024 §3).
    async fn note_automatic(
        &self,
        tx: &mut dyn ObjectTx,
        record: &Record,
        trusted: Option<&BTreeSet<String>>,
    ) -> Result<(), ObjectError> {
        if !self.is_replica() || trusted.is_some_and(BTreeSet::is_empty) {
            return Ok(());
        }
        let (through, _) = tx.change_bounds().await?;
        // A stored change that cannot be read stops no save.
        let written = match tx.change_values(record.id, 0).await {
            Ok(written) => written,
            Err(ObjectError::Invariant) => return Ok(()),
            Err(error) => return Err(error),
        };
        let Some((position, mut change)) = written
            .into_iter()
            .next_back()
            .filter(|(position, _)| *position == through)
        else {
            return Ok(());
        };
        let automatic: BTreeSet<String> = change
            .values
            .keys()
            .filter(|field| trusted.is_none_or(|trusted| trusted.contains(*field)))
            .cloned()
            .collect();
        if automatic.is_empty() {
            return Ok(());
        }
        change.automatic = automatic;
        tx.put_change_values(position, record.id, &change).await
    }

    /// In a replica, remembers the server's value of each field the member
    /// changes for the first time since the replica took the server's copy
    /// (ADR 0024 §3), so a later conflict can merge three ways. Records made
    /// on the device have no server copy and need none.
    async fn remember_bases(
        &self,
        tx: &mut dyn ObjectTx,
        before: &Record,
        after: &Record,
    ) -> Result<(), ObjectError> {
        if !self.is_replica() || tx.remote_version(before.id).await?.is_none() {
            return Ok(());
        }
        for (field, value) in crate::replica::changed_fields(before, after) {
            tx.remember_base(before.id, &field, &value).await?;
        }
        Ok(())
    }

    pub(crate) async fn track(
        &self,
        tx: &mut dyn ObjectTx,
        object: &ObjectDefinition,
        before: Option<&Record>,
        after: &Record,
        kind: HistoryKind,
        context: MutationContext,
    ) -> Result<(), ObjectError> {
        if let Some(before) = before {
            self.remember_bases(tx, before, after).await?;
        }
        let entry = |field: Option<String>,
                     old_value: Option<Value>,
                     new_value: Option<Value>,
                     kind| HistoryEntry {
            id: Uuid::now_v7(),
            record_id: after.id,
            object_id: object.id,
            kind,
            field,
            old_value,
            new_value,
            changed_at: after.updated_at,
            changed_by: self.caller.actor(),
            correlation_id: Some(context.correlation_id),
            source: self.source(context),
            version: Some(after.version),
        };
        let mut entries = Vec::new();
        // What changed and no entry tells, so that a signature never looks
        // untouched because history was off (ADR 0055 §8).
        let mut unrecorded = Vec::new();
        match (kind, before) {
            (HistoryKind::Changed, Some(before)) => {
                if before.name != after.name {
                    entries.push(entry(
                        Some("name".into()),
                        Some(Value::String(before.name.clone())),
                        Some(Value::String(after.name.clone())),
                        HistoryKind::Changed,
                    ));
                }
                // Notes are standard, kept like the name (ADR 0051 §4).
                if before.notes != after.notes {
                    let text = |notes: &Option<String>| notes.clone().map(Value::String);
                    entries.push(entry(
                        Some(crate::values::NOTES.into()),
                        text(&before.notes),
                        text(&after.notes),
                        HistoryKind::Changed,
                    ));
                }
                if before.owner_id != after.owner_id {
                    let id =
                        |owner: Option<Uuid>| owner.map(|owner| Value::String(owner.to_string()));
                    entries.push(entry(
                        Some("owner".into()),
                        id(before.owner_id),
                        id(after.owner_id),
                        HistoryKind::Changed,
                    ));
                }
                if !object.track_history {
                    unrecorded.extend(
                        entries
                            .drain(..)
                            .filter_map(|entry: HistoryEntry| entry.field),
                    );
                }
                for field in object.fields.iter().filter(|field| field.is_active()) {
                    let old_value = before.values.get(&field.api_name);
                    let new_value = after.values.get(&field.api_name);
                    if old_value == new_value {
                        continue;
                    }
                    // A signature is never set, replaced or taken away
                    // without a trace, whatever the object keeps.
                    if field.field_type != FieldType::Signature
                        && !(object.track_history && field.track_history)
                    {
                        unrecorded.push(field.api_name.clone());
                        continue;
                    }
                    // The whole list before and after would repeat it at
                    // each photo (ADR 0055 §8).
                    let (old_value, new_value) = match field.field_type {
                        FieldType::Photos => (
                            None,
                            Some(crate::file_values::difference(old_value, new_value)),
                        ),
                        _ => (old_value.cloned(), new_value.cloned()),
                    };
                    entries.push(entry(
                        Some(field.api_name.clone()),
                        old_value,
                        new_value,
                        HistoryKind::Changed,
                    ));
                }
            }
            (HistoryKind::Changed, None) => return Err(ObjectError::Invariant),
            (kind, _) if object.track_history => entries.push(entry(None, None, None, kind)),
            _ => {}
        }
        self.log_activity(
            tx,
            object,
            after,
            ActivityKind::of(kind),
            &unrecorded,
            context,
        )
        .await?;
        tx.append_history(&entries).await
    }

    /// Whether the caller may set `settings` as plugin settings on a field
    /// of `object`, or remove them with `None` ("Plugin settings" in
    /// docs/api/objects.md): only through the routes of the plugin that
    /// declared the object, or as the migrator. Settings are a JSON object
    /// of at most 16 KiB.
    fn check_plugin_settings(
        &self,
        object: &ObjectDefinition,
        settings: Option<&Value>,
    ) -> Result<(), ObjectError> {
        self.may_write_plugin_settings(object)?;
        let Some(settings) = settings else {
            return Ok(());
        };
        let size = serde_json::to_vec(settings).map_or(usize::MAX, |bytes| bytes.len());
        if !settings.is_object() || size > PLUGIN_SETTINGS_MAX {
            return Err(ObjectError::invalid(
                "plugin_settings",
                "objects.plugin_settings_invalid",
                "a JSON object of at most 16 KiB",
            ));
        }
        Ok(())
    }

    /// Whether the caller may write or remove plugin settings on a field of
    /// `object`: through the declaring plugin's routes, or as the migrator.
    fn may_write_plugin_settings(&self, object: &ObjectDefinition) -> Result<(), ObjectError> {
        let declaring = object.owner_plugin.as_deref();
        let allowed = self.caller.is_migrator()
            || (declaring.is_some() && self.caller.plugin_routes() == declaring);
        if allowed {
            Ok(())
        } else {
            Err(ObjectError::PermissionDenied)
        }
    }

    /// Keeps the write's activity entry (ADR 0017, "Record activity"):
    /// every write, whatever the object and its fields track, with the
    /// version it left the record at. `unrecorded` names the fields it
    /// changed that no history entry tells of.
    pub(crate) async fn log_activity(
        &self,
        tx: &mut dyn ObjectTx,
        object: &ObjectDefinition,
        record: &Record,
        kind: ActivityKind,
        unrecorded: &[String],
        context: MutationContext,
    ) -> Result<(), ObjectError> {
        let entry = RecordActivity {
            id: Uuid::now_v7(),
            record_id: record.id,
            object_id: object.id,
            kind,
            version: record.version,
            changed_at: record.updated_at,
            changed_by: self.caller.actor(),
            correlation_id: Some(context.correlation_id),
            source: self.source(context),
        };
        tx.append_activity(&[entry], Some(unrecorded)).await
    }

    /// A member's edit: the next version and every stamp (ADR 0014).
    pub(crate) fn stamp(&self, record: &mut Record) {
        let now = self.stamp_time();
        record.version += 1;
        record.updated_at = now;
        record.updated_by = self.caller.actor();
        record.touched_at = now;
    }

    /// Moves a record to the recycle bin. Lookups that restrict deletion
    /// block it; lookups that clear lose their value on the referencing
    /// records, each as a member's edit with its own event.
    pub async fn delete_record(
        &self,
        api_name: &str,
        public_id: &str,
        expected_version: i64,
        context: MutationContext,
    ) -> Result<Record, ObjectError> {
        let mut run = Run::default();
        let result = self
            .delete_record_in(api_name, public_id, expected_version, context, &mut run)
            .await;
        self.keep_failed_runs(run, result).await
    }

    async fn delete_record_in(
        &self,
        api_name: &str,
        public_id: &str,
        expected_version: i64,
        context: MutationContext,
        run: &mut Run,
    ) -> Result<Record, ObjectError> {
        let mut tx = self.begin().await?;
        let access = self.access(tx.as_mut()).await?;
        let (object, record) = self
            .delete_record_tx(
                tx.as_mut(),
                &access,
                api_name,
                public_id,
                expected_version,
                context,
                run,
            )
            .await?;
        tx.commit().await?;
        self.with_formula(&object, Self::project(&object, record))
            .await
    }

    /// The delete record step inside a caller's transaction, for
    /// requests that make several changes at once.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn delete_record_tx(
        &self,
        tx: &mut dyn ObjectTx,
        access: &ObjectAccess,
        api_name: &str,
        public_id: &str,
        expected_version: i64,
        context: MutationContext,
        run: &mut Run,
    ) -> Result<(ObjectDefinition, Record), ObjectError> {
        let object = self.active_object(tx, api_name).await?;
        let flags = access.for_object(object.id);
        if !flags.read {
            return Err(ObjectError::NotFound);
        }
        if !flags.delete {
            return Err(ObjectError::PermissionDenied);
        }
        let record = tx
            .record(object.id, public_id)
            .await?
            .filter(|record| record.deleted_at.is_none())
            .ok_or(ObjectError::NotFound)?;
        self.require_delete(tx, access, &object, &record).await?;
        if record.version != expected_version {
            return Err(ObjectError::VersionConflict);
        }
        // Masters first, then the record, as every save of a detail does.
        lock_masters(tx, &object, &record).await?;
        // Holds back new details until this delete commits (ADR 0025).
        tx.lock_record(record.id, true).await?;
        let details = self.release_references(tx, &record, context).await?;
        for (detail_object, detail) in details {
            self.trash_detail(tx, &detail_object, detail, record.id, context)
                .await?;
        }
        // Releasing a detail clears the record's own lookups to it, as an
        // edit of the record, so it is read again (the lock above holds it).
        let mut record = tx
            .record_by_id(record.id)
            .await?
            .ok_or(ObjectError::Invariant)?;
        let current_version = record.version;
        let before_delete = record.clone();
        self.stamp(&mut record);
        record.deleted_at = Some(record.updated_at);
        record.deleted_by = self.caller.actor();
        self.note_removal_clock(tx, record.updated_at).await?;
        if !tx.update_record(&record, current_version).await? {
            return Err(ObjectError::VersionConflict);
        }
        // A record in the recycle bin releases its unique values.
        let references = current_references(tx, &object, &record).await?;
        tx.replace_index(
            record.id,
            &stored_index(
                &object,
                &record,
                &references,
                &crate::formula_fields::stored_formulas(&object),
            ),
        )
        .await?;
        self.record_change(tx, context, Change::RecordDeleted(&object, &record))
            .await?;
        self.track(tx, &object, None, &record, HistoryKind::Deleted, context)
            .await?;
        self.refresh_rollups(tx, &object, &record, None, context)
            .await?;
        self.after_save(
            tx,
            &object,
            SaveEvent::Delete,
            Some(&before_delete),
            &record,
            context,
            run,
        )
        .await?;
        Ok((object, record))
    }

    /// Recomputes the roll-up summaries of the masters `record` points to
    /// through master-detail fields, except `skip` (ADR 0026). Each master
    /// is locked and read again first, so concurrent details all count.
    pub(crate) async fn refresh_rollups(
        &self,
        tx: &mut dyn ObjectTx,
        detail: &ObjectDefinition,
        record: &Record,
        skip: Option<Uuid>,
        context: MutationContext,
    ) -> Result<(), ObjectError> {
        for relationship in detail.masters() {
            let Some(master_object) = (match relationship.reference_object_id {
                Some(id) => tx.object_by_id(id).await?,
                None => None,
            }) else {
                continue;
            };
            let fields: Vec<&FieldDefinition> = rollup_fields(&master_object)
                .into_iter()
                .filter(|field| {
                    field
                        .rollup
                        .as_ref()
                        .is_some_and(|rollup| rollup.relationship_id == relationship.id)
                })
                .collect();
            if fields.is_empty() {
                continue;
            }
            let Some(public_id) = record
                .values
                .get(&relationship.api_name)
                .and_then(Value::as_str)
            else {
                continue;
            };
            let Some(master) = tx.record_by_public_id(public_id).await? else {
                continue;
            };
            if Some(master.id) == skip {
                continue;
            }
            self.recompute_rollups(tx, &master_object, master.id, &fields, context)
                .await?;
        }
        Ok(())
    }

    /// Writes the current values of `fields`, roll-up summaries of
    /// `object`, on one of its records: a system update of the master with
    /// the next version, its own change event and fresh index rows. A
    /// record whose values are already current, or in the recycle bin, is
    /// left alone.
    async fn recompute_rollups(
        &self,
        tx: &mut dyn ObjectTx,
        object: &ObjectDefinition,
        record_id: Uuid,
        fields: &[&FieldDefinition],
        context: MutationContext,
    ) -> Result<(), ObjectError> {
        tx.lock_record(record_id, true).await?;
        let Some(current) = tx.record_by_id(record_id).await? else {
            return Ok(());
        };
        if current.deleted_at.is_some() {
            return Ok(());
        }
        let mut record = current.clone();
        let mut changed = Vec::new();
        for field in fields {
            let Some(rollup) = &field.rollup else {
                continue;
            };
            let time = matches!(field.value_type(), FieldType::Date | FieldType::DateTime);
            let value = tx
                .rollup_value(&crate::RollupQuery {
                    relationship_id: rollup.relationship_id,
                    master_id: record.id,
                    function: rollup.function,
                    field: rollup.field_id.map(|id| (id, time)),
                })
                .await?;
            let value = rollup_json(field, value);
            if record.values.get(&field.api_name) != value.as_ref() {
                match value {
                    Some(value) => record.values.insert(field.api_name.clone(), value),
                    None => record.values.remove(&field.api_name),
                };
                changed.push(field.api_name.clone());
            }
        }
        if changed.is_empty() {
            return Ok(());
        }
        self.stamp(&mut record);
        if !tx.update_record(&record, current.version).await? {
            return Err(ObjectError::VersionConflict);
        }
        let references = current_references(tx, object, &record).await?;
        tx.replace_index(
            record.id,
            &stored_index(
                object,
                &record,
                &references,
                &crate::formula_fields::stored_formulas(object),
            ),
        )
        .await?;
        changed.sort();
        self.log_activity(
            tx,
            object,
            &record,
            ActivityKind::Updated,
            &changed,
            context,
        )
        .await?;
        self.record_change(
            tx,
            context,
            Change::RecordUpdated(object, &record, &changed),
        )
        .await
    }

    /// Lets go of the records that point to `record` before it goes to the
    /// recycle bin: lookups that restrict deletion block it, lookups that
    /// clear lose their value, each as a member's edit with its own event.
    /// Returns the details whose master `record` is, to delete with it
    /// (ADR 0025).
    async fn release_references(
        &self,
        tx: &mut dyn ObjectTx,
        record: &Record,
        context: MutationContext,
    ) -> Result<Vec<(ObjectDefinition, Record)>, ObjectError> {
        let referencing = tx.referencing(record.id).await?;
        let mut owners: BTreeMap<Uuid, ObjectDefinition> = BTreeMap::new();
        let mut clears = Vec::new();
        let mut details = Vec::new();
        for (field_id, child_id) in referencing {
            let Some(child) = tx.record_by_id(child_id).await? else {
                continue;
            };
            if !owners.contains_key(&child.object_id) {
                if let Some(owner) = tx.object_by_id(child.object_id).await? {
                    owners.insert(owner.id, owner);
                }
            }
            let Some(owner) = owners.get(&child.object_id) else {
                continue;
            };
            let Some(field) = owner.fields.iter().find(|field| field.id == field_id) else {
                continue;
            };
            if field.field_type == FieldType::MasterDetail {
                details.push(child);
                continue;
            }
            if field.delete_behaviour == Some(crate::DeleteBehaviour::Restrict) {
                return Err(ObjectError::Conflict("records.delete_restricted"));
            }
            clears.push((child, field.id, field.api_name.clone()));
        }
        for (child, field_id, field_api) in clears {
            let owner = owners.get(&child.object_id).ok_or(ObjectError::Invariant)?;
            // Read again: an earlier clear may have moved the record when
            // two of its fields point to `record`.
            let child = tx
                .record_by_id(child.id)
                .await?
                .ok_or(ObjectError::Invariant)?;
            let cleared = self
                .clear_reference(tx, owner, child, field_api, context)
                .await?;
            // Kept so undeleting `record` can put it back (ADR 0035 G3).
            self.keep_cleared_lookup(tx, record, &cleared, field_id)
                .await?;
        }
        let mut found = Vec::new();
        for detail in details {
            // A junction record reached through both masters is deleted once.
            if found
                .iter()
                .any(|(_, seen): &(ObjectDefinition, Record)| seen.id == detail.id)
            {
                continue;
            }
            let owner = owners
                .get(&detail.object_id)
                .ok_or(ObjectError::Invariant)?
                .clone();
            found.push((owner, detail));
        }
        Ok(found)
    }

    /// Clears one reference field of `child` whose target is going, as a
    /// member's edit with its own event and history.
    async fn clear_reference(
        &self,
        tx: &mut dyn ObjectTx,
        owner: &ObjectDefinition,
        child: Record,
        field_api: String,
        context: MutationContext,
    ) -> Result<Record, ObjectError> {
        self.write_reference(tx, owner, child, &field_api, None, context)
            .await
    }

    /// Takes a deleted object out of a related-to field's allowlist, and
    /// clears the field's values that point to the object's records, as
    /// deleting each target would (ADR 0033 §1).
    async fn release_allowlist(
        &self,
        tx: &mut dyn ObjectTx,
        field: &FieldDefinition,
        deleted: &ObjectDefinition,
        context: MutationContext,
    ) -> Result<(), ObjectError> {
        let mut owner = tx
            .object_by_id(field.object_id)
            .await?
            .ok_or(ObjectError::Invariant)?;
        if field.reference_object_ids.contains(&deleted.id) {
            self.drop_from_allowlist(tx, &owner, field, deleted, context)
                .await?;
            owner = tx
                .object_by_id(owner.id)
                .await?
                .ok_or(ObjectError::Invariant)?;
        }
        for id in tx.referencing_object_records(field.id, deleted.id).await? {
            let Some(child) = tx.record_by_id(id).await? else {
                continue;
            };
            self.clear_reference(tx, &owner, child, field.api_name.clone(), context)
                .await?;
        }
        Ok(())
    }

    /// Takes a deleted object out of a related-to field's allowlist, as a
    /// field update with its own event.
    async fn drop_from_allowlist(
        &self,
        tx: &mut dyn ObjectTx,
        owner: &ObjectDefinition,
        field: &FieldDefinition,
        deleted: &ObjectDefinition,
        context: MutationContext,
    ) -> Result<(), ObjectError> {
        let mut changed = field.clone();
        let expected_version = changed.version;
        let kept: Vec<(Uuid, String)> = field
            .reference_object_ids
            .iter()
            .copied()
            .zip(field.reference_objects.iter().cloned())
            .filter(|(id, _)| *id != deleted.id)
            .collect();
        changed.reference_object_ids = kept.iter().map(|(id, _)| *id).collect();
        changed.reference_objects = kept.into_iter().map(|(_, name)| name).collect();
        changed.version += 1;
        changed.updated_at = Utc::now();
        changed.updated_by = Some(self.caller.user_id());
        if !tx.update_field(&changed, expected_version).await? {
            return Err(ObjectError::VersionConflict);
        }
        self.record_change(tx, context, Change::FieldUpdated(owner, &changed))
            .await?;
        Ok(())
    }

    /// Takes a detail to the recycle bin with its master `root`: no
    /// automations run, as for any cascade, but the detail leaves its own
    /// event and history, and restoring `root` brings it back.
    async fn trash_detail(
        &self,
        tx: &mut dyn ObjectTx,
        object: &ObjectDefinition,
        record: Record,
        root: Uuid,
        context: MutationContext,
    ) -> Result<(), ObjectError> {
        // Masters are never details, so a detail has no details of its own.
        if !self
            .release_references(tx, &record, context)
            .await?
            .is_empty()
        {
            return Err(ObjectError::Invariant);
        }
        // Releasing may have cleared one of the detail's own lookups.
        let mut record = tx
            .record_by_id(record.id)
            .await?
            .ok_or(ObjectError::Invariant)?;
        let version = record.version;
        self.stamp(&mut record);
        record.deleted_at = Some(record.updated_at);
        record.deleted_by = self.caller.actor();
        self.note_removal_clock(tx, record.updated_at).await?;
        if !tx.update_record(&record, version).await? {
            return Err(ObjectError::VersionConflict);
        }
        tx.set_deleted_with(record.id, Some(root)).await?;
        let references = current_references(tx, object, &record).await?;
        tx.replace_index(
            record.id,
            &stored_index(
                object,
                &record,
                &references,
                &crate::formula_fields::stored_formulas(object),
            ),
        )
        .await?;
        self.record_change(tx, context, Change::RecordDeleted(object, &record))
            .await?;
        self.track(tx, object, None, &record, HistoryKind::Deleted, context)
            .await?;
        // A junction record's other master loses it; `root` is going too.
        self.refresh_rollups(tx, object, &record, Some(root), context)
            .await
    }

    /// Restores a record from the recycle bin. Undeleting needs the same
    /// permission as deleting, as in Salesforce.
    pub async fn undelete_record(
        &self,
        api_name: &str,
        public_id: &str,
        expected_version: i64,
        context: MutationContext,
    ) -> Result<Record, ObjectError> {
        Ok(self
            .undelete_record_with_lookups(api_name, public_id, expected_version, context)
            .await?
            .0)
    }

    /// Undeletes a record and says what became of the lookups its deletion
    /// cleared on other records (ADR 0035 G3): how many were put back, and
    /// how many were left because the referencing record changed the field
    /// or is in the recycle bin itself.
    pub async fn undelete_record_with_lookups(
        &self,
        api_name: &str,
        public_id: &str,
        expected_version: i64,
        context: MutationContext,
    ) -> Result<(Record, crate::recycle_bin::LookupRestore), ObjectError> {
        let mut run = Run::default();
        let result = self
            .undelete_record_in(api_name, public_id, expected_version, context, &mut run)
            .await;
        self.keep_failed_runs(run, result).await
    }

    async fn undelete_record_in(
        &self,
        api_name: &str,
        public_id: &str,
        expected_version: i64,
        context: MutationContext,
        run: &mut Run,
    ) -> Result<(Record, crate::recycle_bin::LookupRestore), ObjectError> {
        let mut tx = self.begin().await?;
        let access = self.access(tx.as_mut()).await?;
        let (object, record, lookups) = self
            .undelete_record_tx(
                tx.as_mut(),
                &access,
                api_name,
                public_id,
                expected_version,
                context,
                run,
            )
            .await?;
        tx.commit().await?;
        let record = self
            .with_formula(&object, Self::project(&object, record))
            .await?;
        Ok((record, lookups))
    }

    /// The undelete record step inside a caller's transaction, for
    /// requests that make several changes at once.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn undelete_record_tx(
        &self,
        tx: &mut dyn ObjectTx,
        access: &ObjectAccess,
        api_name: &str,
        public_id: &str,
        expected_version: i64,
        context: MutationContext,
        run: &mut Run,
    ) -> Result<(ObjectDefinition, Record, crate::recycle_bin::LookupRestore), ObjectError> {
        let object = self.active_object(tx, api_name).await?;
        let flags = access.for_object(object.id);
        if !flags.read {
            return Err(ObjectError::NotFound);
        }
        if !flags.delete {
            return Err(ObjectError::PermissionDenied);
        }
        let mut record = tx
            .record(object.id, public_id)
            .await?
            .filter(|record| record.deleted_at.is_some())
            .ok_or(ObjectError::NotFound)?;
        self.require_delete(tx, access, &object, &record).await?;
        if record.version != expected_version {
            return Err(ObjectError::VersionConflict);
        }
        lock_masters(tx, &object, &record).await?;
        if !masters_live(tx, &object, &record).await? {
            return Err(ObjectError::Conflict("records.master_deleted"));
        }
        tx.set_deleted_with(record.id, None).await?;
        let before_restore = record.clone();
        self.stamp(&mut record);
        record.deleted_at = None;
        record.deleted_by = None;
        if !tx.update_record(&record, expected_version).await? {
            return Err(ObjectError::VersionConflict);
        }
        // Reclaiming unique values fails with `records.duplicate_value` when
        // another record took one while this one was in the bin.
        let references = current_references(tx, &object, &record).await?;
        tx.replace_index(
            record.id,
            &stored_index(
                &object,
                &record,
                &references,
                &crate::formula_fields::stored_formulas(&object),
            ),
        )
        .await?;
        self.record_change(tx, context, Change::RecordUndeleted(&object, &record))
            .await?;
        self.track(tx, &object, None, &record, HistoryKind::Undeleted, context)
            .await?;
        // Every record coming back is restored before any cleared lookup is
        // put back (ADR 0035 G3), so links between the master and its
        // details, and between details, find their records live; a record
        // that stays in the bin is skipped as deleted.
        let details = self.restore_details(tx, record.id, context).await?;
        let mut lookups = self.restore_cleared_lookups(tx, &record, context).await?;
        for detail in &details {
            lookups.add(self.restore_cleared_lookups(tx, detail, context).await?);
        }
        if lookups.restored > 0 {
            // A restore may have been an edit of the master itself.
            record = tx
                .record_by_id(record.id)
                .await?
                .ok_or(ObjectError::Invariant)?;
        }
        self.refresh_rollups(tx, &object, &record, None, context)
            .await?;
        // Its own roll-ups count what came back with it.
        let own: Vec<&FieldDefinition> = rollup_fields(&object);
        if !own.is_empty() {
            self.recompute_rollups(tx, &object, record.id, &own, context)
                .await?;
            record = tx
                .record_by_id(record.id)
                .await?
                .ok_or(ObjectError::Invariant)?;
        }
        self.after_save(
            tx,
            &object,
            SaveEvent::Undelete,
            Some(&before_restore),
            &record,
            context,
            run,
        )
        .await?;
        Ok((object, record, lookups))
    }

    /// Archives a record (ADR 0035 G1): it leaves default lists, queries,
    /// global search, lookup pickers and related lists, and stays readable
    /// by id. Archiving is an edit, so it needs edit access to the record,
    /// as an update does; it moves the version and the update stamps and
    /// sets `archived_at`. It changes no values, so validation rules and
    /// automations do not run. A record already archived is refused with
    /// `records.already_archived`, and one in the recycle bin with
    /// `records.deleted`.
    pub async fn archive_record(
        &self,
        api_name: &str,
        public_id: &str,
        expected_version: i64,
        context: MutationContext,
    ) -> Result<Record, ObjectError> {
        self.set_archived(api_name, public_id, expected_version, true, context)
            .await
    }

    /// Brings an archived record back to default lists. It needs edit
    /// access, as archiving does; a record that is not archived is refused
    /// with `records.not_archived`, and one in the recycle bin with
    /// `records.deleted`.
    pub async fn unarchive_record(
        &self,
        api_name: &str,
        public_id: &str,
        expected_version: i64,
        context: MutationContext,
    ) -> Result<Record, ObjectError> {
        self.set_archived(api_name, public_id, expected_version, false, context)
            .await
    }

    async fn set_archived(
        &self,
        api_name: &str,
        public_id: &str,
        expected_version: i64,
        archive: bool,
        context: MutationContext,
    ) -> Result<Record, ObjectError> {
        // A replica takes archive state from the server; its push queue
        // carries no archive, so a local one would never reach the server.
        if self.is_replica() {
            return Err(ObjectError::PermissionDenied);
        }
        let mut tx = self.begin().await?;
        let access = self.access(tx.as_mut()).await?;
        let object = self.active_object(tx.as_mut(), api_name).await?;
        let flags = access.for_object(object.id);
        if !flags.read {
            return Err(ObjectError::NotFound);
        }
        if !flags.edit {
            return Err(ObjectError::PermissionDenied);
        }
        let mut record = tx
            .record(object.id, public_id)
            .await?
            .ok_or(ObjectError::NotFound)?;
        let rights = self
            .rights_on(tx.as_mut(), &access, &object, &record)
            .await?;
        if !rights.read {
            return Err(ObjectError::NotFound);
        }
        if !rights.edit {
            return Err(ObjectError::PermissionDenied);
        }
        // The record's state decides before its version, so a member who
        // missed someone else's archive learns what happened.
        if record.deleted_at.is_some() {
            return Err(ObjectError::Conflict(ARCHIVE_DELETED));
        }
        match (archive, record.archived_at.is_some()) {
            (true, true) => return Err(ObjectError::Conflict(ALREADY_ARCHIVED)),
            (false, false) => return Err(ObjectError::Conflict(NOT_ARCHIVED)),
            _ => {}
        }
        if record.version != expected_version {
            return Err(ObjectError::VersionConflict);
        }
        self.stamp(&mut record);
        record.archived_at = archive.then_some(record.updated_at);
        if !tx.update_record(&record, expected_version).await? {
            return Err(ObjectError::VersionConflict);
        }
        let (change, kind) = if archive {
            (
                Change::RecordArchived(&object, &record),
                HistoryKind::Archived,
            )
        } else {
            (
                Change::RecordUnarchived(&object, &record),
                HistoryKind::Unarchived,
            )
        };
        self.record_change(tx.as_mut(), context, change).await?;
        self.track(tx.as_mut(), &object, None, &record, kind, context)
            .await?;
        tx.commit().await?;
        self.with_formula(&object, Self::project(&object, record))
            .await
    }

    /// Brings back the details deleted with `root` (ADR 0025) and returns
    /// them; their cleared lookups are put back by the caller once every
    /// record is back. A junction record whose other master is still in the
    /// recycle bin stays there, and comes back when that master does.
    async fn restore_details(
        &self,
        tx: &mut dyn ObjectTx,
        root: Uuid,
        context: MutationContext,
    ) -> Result<Vec<Record>, ObjectError> {
        let mut restored = Vec::new();
        let mut objects: BTreeMap<Uuid, ObjectDefinition> = BTreeMap::new();
        for id in tx.deleted_with(root).await? {
            let Some(mut record) = tx.record_by_id(id).await? else {
                continue;
            };
            if !objects.contains_key(&record.object_id) {
                let object = tx
                    .object_by_id(record.object_id)
                    .await?
                    .ok_or(ObjectError::Invariant)?;
                objects.insert(object.id, object);
            }
            let object = objects
                .get(&record.object_id)
                .ok_or(ObjectError::Invariant)?;
            if !object.is_active() {
                continue;
            }
            // A junction record waits for its other master instead.
            if let Some(waiting_on) = deleted_master(tx, object, &record).await? {
                tx.set_deleted_with(record.id, Some(waiting_on)).await?;
                continue;
            }
            if !masters_live(tx, object, &record).await? {
                continue;
            }
            let version = record.version;
            self.stamp(&mut record);
            record.deleted_at = None;
            record.deleted_by = None;
            if !tx.update_record(&record, version).await? {
                return Err(ObjectError::VersionConflict);
            }
            tx.set_deleted_with(record.id, None).await?;
            let references = current_references(tx, object, &record).await?;
            tx.replace_index(
                record.id,
                &stored_index(
                    object,
                    &record,
                    &references,
                    &crate::formula_fields::stored_formulas(object),
                ),
            )
            .await?;
            self.record_change(tx, context, Change::RecordUndeleted(object, &record))
                .await?;
            self.track(tx, object, None, &record, HistoryKind::Undeleted, context)
                .await?;
            // A junction record's other master counts it again; `root`
            // counts it once it is back itself.
            let object = object.clone();
            self.refresh_rollups(tx, &object, &record, Some(root), context)
                .await?;
            restored.push(record);
        }
        Ok(restored)
    }

    /// The record's manual shares and what the caller may do with it.
    /// Seeing the shares needs the right to share (ADR 0016).
    pub async fn record_sharing(
        &self,
        api_name: &str,
        public_id: &str,
    ) -> Result<(Record, RecordRights, Vec<RecordShare>), ObjectError> {
        let mut tx = self.begin().await?;
        let (object, record, rights) = self
            .visible_record(tx.as_mut(), api_name, public_id)
            .await?;
        if !rights.share {
            return Err(ObjectError::PermissionDenied);
        }
        let shares = tx.record_shares(record.id).await?;
        tx.commit().await?;
        Ok((
            self.with_formula(&object, Self::project(&object, record))
                .await?,
            rights,
            shares,
        ))
    }

    /// Grants `access` on one record to a member or a role, or changes an
    /// existing share. The kernel checks that the grantee exists in the
    /// workspace before calling.
    pub async fn share_record(
        &self,
        api_name: &str,
        public_id: &str,
        grantee_kind: GranteeKind,
        grantee_id: Uuid,
        access: ShareAccess,
        context: MutationContext,
    ) -> Result<RecordShare, ObjectError> {
        let mut tx = self.begin().await?;
        let (object, record, rights) = self
            .visible_record(tx.as_mut(), api_name, public_id)
            .await?;
        if !rights.share {
            return Err(ObjectError::PermissionDenied);
        }
        if grantee_kind == GranteeKind::User && record.owner_id == Some(grantee_id) {
            return Err(ObjectError::invalid(
                "grantee_id",
                "records.share_owner",
                "the owner already has full access",
            ));
        }
        let share = RecordShare {
            grantee_kind,
            grantee_id,
            access,
            created_at: Utc::now(),
            created_by: Some(self.caller.user_id()),
        };
        tx.put_share(record.id, &share).await?;
        self.record_change(
            tx.as_mut(),
            context,
            Change::SharingChanged(&object, &record, grantee_kind, grantee_id, Some(access)),
        )
        .await?;
        tx.commit().await?;
        Ok(share)
    }

    /// Revokes one manual share.
    pub async fn unshare_record(
        &self,
        api_name: &str,
        public_id: &str,
        grantee_kind: GranteeKind,
        grantee_id: Uuid,
        context: MutationContext,
    ) -> Result<(), ObjectError> {
        let mut tx = self.begin().await?;
        let (object, record, rights) = self
            .visible_record(tx.as_mut(), api_name, public_id)
            .await?;
        if !rights.share {
            return Err(ObjectError::PermissionDenied);
        }
        if !tx.delete_share(record.id, grantee_kind, grantee_id).await? {
            return Err(ObjectError::NotFound);
        }
        self.record_change(
            tx.as_mut(),
            context,
            Change::SharingChanged(&object, &record, grantee_kind, grantee_id, None),
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Transfers a record to another member. Manual shares go with the
    /// previous owner, as in Salesforce. The kernel checks that the new
    /// owner is a member of the workspace before calling.
    pub async fn change_owner(
        &self,
        api_name: &str,
        public_id: &str,
        owner_id: Uuid,
        expected_version: i64,
        context: MutationContext,
    ) -> Result<Record, ObjectError> {
        let mut run = Run::default();
        let result = self
            .change_owner_in(
                api_name,
                public_id,
                owner_id,
                expected_version,
                context,
                &mut run,
            )
            .await;
        self.keep_failed_runs(run, result).await
    }

    async fn change_owner_in(
        &self,
        api_name: &str,
        public_id: &str,
        owner_id: Uuid,
        expected_version: i64,
        context: MutationContext,
        run: &mut Run,
    ) -> Result<Record, ObjectError> {
        let mut tx = self.begin().await?;
        let (object, record) = self
            .change_owner_tx(
                tx.as_mut(),
                api_name,
                public_id,
                owner_id,
                expected_version,
                context,
                run,
            )
            .await?;
        tx.commit().await?;
        self.with_formula(&object, Self::project(&object, record))
            .await
    }

    /// The owner change step inside a caller's transaction, for requests
    /// that make several changes at once.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn change_owner_tx(
        &self,
        tx: &mut dyn ObjectTx,
        api_name: &str,
        public_id: &str,
        owner_id: Uuid,
        expected_version: i64,
        context: MutationContext,
        run: &mut Run,
    ) -> Result<(ObjectDefinition, Record), ObjectError> {
        let (object, mut record, rights) = self.visible_record(tx, api_name, public_id).await?;
        if !rights.transfer {
            return Err(ObjectError::PermissionDenied);
        }
        if record.version != expected_version {
            return Err(ObjectError::VersionConflict);
        }
        let previous = record.owner_id;
        if previous == Some(owner_id) {
            return Ok((object, record));
        }
        let before = record.clone();
        record.owner_id = Some(owner_id);
        self.stamp(&mut record);
        // An owner change is an update for automations (ADR 0022 §5).
        let mut changed = Vec::new();
        let trusted = self
            .before_save(
                tx,
                &object,
                Some(&before),
                &mut record,
                &mut changed,
                context,
                run,
            )
            .await?;
        self.enforce_rules(tx, &object, Some(&before), &record)
            .await?;
        if !tx.update_record(&record, expected_version).await? {
            return Err(ObjectError::VersionConflict);
        }
        if !changed.is_empty() {
            let references = self
                .resolve_references(
                    tx,
                    None,
                    &object,
                    record.id,
                    Some(&before.public_id),
                    &record.values,
                    &before.values,
                    &trusted,
                )
                .await?;
            tx.replace_index(
                record.id,
                &stored_index(
                    &object,
                    &record,
                    &references,
                    &crate::formula_fields::stored_formulas(&object),
                ),
            )
            .await?;
        }
        let removed = tx.delete_shares(record.id).await?;
        self.record_change(
            tx,
            context,
            Change::OwnerChanged(&object, &record, previous, removed),
        )
        .await?;
        if !changed.is_empty() {
            changed.sort();
            changed.dedup();
            self.record_change(
                tx,
                context,
                Change::RecordUpdated(&object, &record, &changed),
            )
            .await?;
            // Only automations wrote fields here.
            self.note_automatic(tx, &record, None).await?;
        }
        self.track(
            tx,
            &object,
            Some(&before),
            &record,
            HistoryKind::Changed,
            context,
        )
        .await?;
        self.after_save(
            tx,
            &object,
            SaveEvent::Update,
            Some(&before),
            &record,
            context,
            run,
        )
        .await?;
        Ok((object, record))
    }

    /// A record's activity, newest version first (ADR 0017, "Record
    /// activity"): one entry per write. Whoever reads the record reads all
    /// of it, since it names no field; a record the caller cannot see has
    /// none. Records in the recycle bin keep their activity.
    pub async fn record_activity(
        &self,
        api_name: &str,
        public_id: &str,
        cursor: Option<&str>,
        limit: Option<u16>,
    ) -> Result<ActivityPage, ObjectError> {
        let limit = limit.unwrap_or(LIST_LIMIT_DEFAULT);
        if !(1..=LIST_LIMIT_MAX).contains(&limit) {
            return Err(ObjectError::invalid(
                "limit",
                "records.limit_invalid",
                "ask for between 1 and 200 entries",
            ));
        }
        let before = match cursor {
            None => None,
            Some(token) => {
                let bytes = URL_SAFE_NO_PAD
                    .decode(token)
                    .map_err(|_| invalid_cursor())?;
                let token: ActivityCursor =
                    serde_json::from_slice(&bytes).map_err(|_| invalid_cursor())?;
                Some((token.v, token.i))
            }
        };
        let mut tx = self.begin().await?;
        let access = self.access(tx.as_mut()).await?;
        let object = self.active_object(tx.as_mut(), api_name).await?;
        if !access.for_object(object.id).read {
            return Err(ObjectError::NotFound);
        }
        let record = tx
            .record(object.id, public_id)
            .await?
            .ok_or(ObjectError::NotFound)?;
        if !self
            .rights_on(tx.as_mut(), &access, &object, &record)
            .await?
            .read
        {
            return Err(ObjectError::NotFound);
        }
        let mut entries = tx.record_activity(record.id, before, limit).await?;
        tx.commit().await?;
        let next_cursor = if entries.len() > usize::from(limit) {
            entries.truncate(usize::from(limit));
            entries.last().map(|last| {
                let token = ActivityCursor {
                    v: last.version,
                    i: last.id,
                };
                URL_SAFE_NO_PAD.encode(serde_json::to_vec(&token).unwrap_or_default())
            })
        } else {
            None
        };
        Ok(ActivityPage {
            entries,
            next_cursor,
        })
    }

    /// A record's history, newest first (ADR 0017), with the names of
    /// lookup targets in it that the caller can see. A record the caller
    /// cannot see has no visible history; entries for retired fields are
    /// left out. Records in the recycle bin keep their history.
    pub async fn record_history(
        &self,
        api_name: &str,
        public_id: &str,
        cursor: Option<&str>,
        limit: Option<u16>,
    ) -> Result<(HistoryPage, BTreeMap<String, String>), ObjectError> {
        let limit = limit.unwrap_or(LIST_LIMIT_DEFAULT);
        if !(1..=LIST_LIMIT_MAX).contains(&limit) {
            return Err(ObjectError::invalid(
                "limit",
                "records.limit_invalid",
                "ask for between 1 and 200 entries",
            ));
        }
        let before = match cursor {
            None => None,
            Some(token) => {
                let bytes = URL_SAFE_NO_PAD
                    .decode(token)
                    .map_err(|_| invalid_cursor())?;
                let token: HistoryCursor =
                    serde_json::from_slice(&bytes).map_err(|_| invalid_cursor())?;
                Some((token.t, token.i))
            }
        };
        let mut tx = self.begin().await?;
        let access = self.access(tx.as_mut()).await?;
        let object = self.active_object(tx.as_mut(), api_name).await?;
        if !access.for_object(object.id).read {
            return Err(ObjectError::NotFound);
        }
        let record = tx
            .record(object.id, public_id)
            .await?
            .ok_or(ObjectError::NotFound)?;
        if !self
            .rights_on(tx.as_mut(), &access, &object, &record)
            .await?
            .read
        {
            return Err(ObjectError::NotFound);
        }
        let mut entries = tx.record_history(record.id, before, limit).await?;
        let next_cursor = if entries.len() > usize::from(limit) {
            entries.truncate(usize::from(limit));
            entries.last().map(|last| {
                let token = HistoryCursor {
                    t: last.changed_at,
                    i: last.id,
                };
                URL_SAFE_NO_PAD.encode(serde_json::to_vec(&token).unwrap_or_default())
            })
        } else {
            None
        };
        // Entries of fields the caller cannot read are hidden (G5).
        let hidden = self.hidden_fields(tx.as_mut(), &access, &object).await?;
        entries.retain(|entry| match entry.field.as_deref() {
            None | Some("name") | Some("owner") => true,
            // Notes turned off are hidden in history too (ADR 0051 §4).
            Some(crate::values::NOTES) => object.notes_enabled,
            Some(field) => object.field(field).is_some() && !hidden.contains(field),
        });
        let mut names = BTreeMap::new();
        let mut objects = BTreeMap::new();
        for entry in &entries {
            let Some(field) = entry.field.as_deref().and_then(|field| object.field(field)) else {
                continue;
            };
            if !field.field_type.holds_reference() {
                continue;
            }
            for id in [&entry.old_value, &entry.new_value]
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                if names.contains_key(id) {
                    continue;
                }
                if let Some(target) = tx.record_by_public_id(id).await? {
                    if self
                        .can_see(tx.as_mut(), &access, &mut objects, &target)
                        .await?
                    {
                        names.insert(id.to_owned(), target.name);
                    }
                }
            }
        }
        tx.commit().await?;
        Ok((
            HistoryPage {
                entries,
                next_cursor,
            },
            names,
        ))
    }

    /// The workspace's change log after `after` (ADR 0018), oldest first,
    /// with only the changes to records the caller can see now, and
    /// optionally only one object's. Without `after` it starts at the oldest
    /// change still kept; a position that has expired is
    /// `Conflict("changes.position_expired")`, and the client must
    /// resynchronise with `touched_after` lists.
    pub async fn list_changes(
        &self,
        after: Option<i64>,
        limit: Option<u16>,
        object: Option<&str>,
    ) -> Result<ChangePage, ObjectError> {
        let limit = limit.unwrap_or(LIST_LIMIT_DEFAULT);
        if !(1..=LIST_LIMIT_MAX).contains(&limit) {
            return Err(ObjectError::invalid(
                "limit",
                "records.limit_invalid",
                "ask for between 1 and 200 changes",
            ));
        }
        let mut tx = self.begin().await?;
        let access = self.access(tx.as_mut()).await?;
        let only = match object {
            Some(api_name) => {
                let object = self.active_object(tx.as_mut(), api_name).await?;
                if !access.for_object(object.id).read {
                    return Err(ObjectError::NotFound);
                }
                Some(object.id)
            }
            None => None,
        };
        let (head, expired_through) = tx.change_bounds().await?;
        let after = after.unwrap_or(expired_through);
        if after < 0 || after > head {
            return Err(ObjectError::invalid(
                "after",
                "changes.position_invalid",
                "resume from a position the log has issued",
            ));
        }
        if after < expired_through {
            return Err(ObjectError::Conflict("changes.position_expired"));
        }
        let scanned = tx.changes(after, limit).await?;
        let next_after = scanned.last().map_or(after, |change| change.position);
        let mut objects: BTreeMap<Uuid, Option<ObjectDefinition>> = BTreeMap::new();
        let mut hidden: BTreeMap<Uuid, BTreeSet<String>> = BTreeMap::new();
        let mut changes = Vec::new();
        for mut change in scanned {
            if only.is_some_and(|only| only != change.object_id) {
                continue;
            }
            let Some(record) = tx.record_by_id(change.record_id).await? else {
                continue;
            };
            let cached = match objects.get(&change.object_id) {
                Some(cached) => cached.clone(),
                None => {
                    let loaded = tx
                        .object_by_id(change.object_id)
                        .await?
                        .filter(ObjectDefinition::is_active);
                    objects.insert(change.object_id, loaded.clone());
                    loaded
                }
            };
            let Some(definition) = cached else {
                continue;
            };
            if self
                .rights_on(tx.as_mut(), &access, &definition, &record)
                .await?
                .read
            {
                // The change stays, since the record's version moved, but
                // never names a field the caller cannot read (G5).
                let fields = match hidden.entry(definition.id) {
                    std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
                    std::collections::btree_map::Entry::Vacant(entry) => entry.insert(
                        self.hidden_fields(tx.as_mut(), &access, &definition)
                            .await?,
                    ),
                };
                change.fields.retain(|field| !fields.contains(field));
                changes.push((definition.api_name.clone(), change));
            }
        }
        // Read after the changes, so it is never older than the definitions
        // any change on this page was made under.
        let metadata_version = tx.metadata_version().await?;
        let purges = tx.purge_count().await?;
        tx.commit().await?;
        Ok(ChangePage {
            changes,
            next_after,
            head,
            metadata_version,
            purges,
        })
    }

    /// An active record the caller can see, with their rights on it.
    async fn visible_record(
        &self,
        tx: &mut dyn ObjectTx,
        api_name: &str,
        public_id: &str,
    ) -> Result<(ObjectDefinition, Record, RecordRights), ObjectError> {
        let access = self.access(tx).await?;
        let object = self.active_object(tx, api_name).await?;
        if !access.for_object(object.id).read {
            return Err(ObjectError::NotFound);
        }
        let record = tx
            .record(object.id, public_id)
            .await?
            .filter(|record| record.deleted_at.is_none())
            .ok_or(ObjectError::NotFound)?;
        let rights = self.rights_on(tx, &access, &object, &record).await?;
        if !rights.read {
            return Err(ObjectError::NotFound);
        }
        Ok((object, record, rights))
    }

    pub async fn list_records(
        &self,
        api_name: &str,
        request: ListRecords,
    ) -> Result<RecordPage, ObjectError> {
        let limit = request.limit.unwrap_or(LIST_LIMIT_DEFAULT);
        if !(1..=LIST_LIMIT_MAX).contains(&limit) {
            return Err(ObjectError::invalid(
                "limit",
                "records.limit_invalid",
                format!("use 1 to {LIST_LIMIT_MAX}"),
            ));
        }
        let (sort, direction) = sort_code(request.sort, request.direction);
        let after = match request.cursor.as_deref() {
            None | Some("") => None,
            Some(token) => {
                let bytes = URL_SAFE_NO_PAD
                    .decode(token)
                    .map_err(|_| invalid_cursor())?;
                let token: CursorToken =
                    serde_json::from_slice(&bytes).map_err(|_| invalid_cursor())?;
                if token.s != sort || token.d != direction {
                    return Err(invalid_cursor());
                }
                Some(RecordCursor {
                    sort_value: token.v,
                    id: token.i,
                })
            }
        };
        let mut tx = self.begin().await?;
        let access = self.access(tx.as_mut()).await?;
        let object = self.active_object(tx.as_mut(), api_name).await?;
        let flags = access.for_object(object.id);
        if !flags.read {
            return Err(ObjectError::NotFound);
        }
        let hidden = self.hidden_fields(tx.as_mut(), &access, &object).await?;
        let country = crate::workspace_settings::workspace_country(tx.as_mut()).await?;
        let mut issues = Vec::new();
        let mut filters = Vec::new();
        for (key, raw) in &request.filters {
            // A field the caller cannot read is filtered on as one the
            // object does not have (G5).
            match object.field(key).filter(|_| !hidden.contains(key)) {
                Some(field) if field.is_indexed() => match filter_values(field, raw, country) {
                    Ok(values) => filters.push(RecordFilter {
                        field_id: field.id,
                        values,
                    }),
                    Err(issue) => issues.push(issue),
                },
                Some(_) => issues.push(ValidationIssue::new(
                    key.clone(),
                    "records.filter_not_indexed",
                    "this field is not indexed, so it cannot be filtered",
                )),
                None => issues.push(ValidationIssue::new(
                    key.clone(),
                    "records.field_unknown",
                    "this object has no such field",
                )),
            }
        }
        if !issues.is_empty() {
            return Err(ObjectError::Validation(issues));
        }
        let search = request
            .search
            .as_deref()
            .map(values::name_key)
            .filter(|term| !term.is_empty());
        if search
            .as_ref()
            .is_some_and(|term| term.chars().count() > 100)
        {
            return Err(ObjectError::invalid(
                "search",
                "records.search_too_long",
                "search with at most 100 characters",
            ));
        }
        let query = RecordQuery {
            status: request.status,
            sort: request.sort,
            direction: request.direction,
            limit,
            after,
            filters,
            owner: request.owner,
            name_contains: search,
            visibility: self.visibility_of(tx.as_mut(), &access, &object).await?,
            touched_after: request.touched_after,
        };
        let mut records = tx.list_records(object.id, &query).await?;
        tx.commit().await?;
        let next_cursor = if records.len() > usize::from(limit) {
            records.truncate(usize::from(limit));
            records.last().map(|last| {
                let token = CursorToken {
                    s: sort.into(),
                    d: direction.into(),
                    v: sort_value(last, request.sort),
                    i: last.id,
                };
                URL_SAFE_NO_PAD.encode(serde_json::to_vec(&token).unwrap_or_default())
            })
        } else {
            None
        };
        let records = records
            .into_iter()
            .map(|record| Self::project(&object, record))
            .collect();
        Ok(RecordPage {
            records: self.with_formulas(&object, records).await?,
            next_cursor,
        })
    }
}

/// The active roll-up summary fields of an object.
fn rollup_fields(object: &ObjectDefinition) -> Vec<&FieldDefinition> {
    object
        .fields
        .iter()
        .filter(|field| field.is_active() && field.field_type == FieldType::Rollup)
        .collect()
}

/// A roll-up's value as the master stores it: a count or sum is zero
/// without details, a minimum or maximum is empty.
fn rollup_json(field: &FieldDefinition, value: Option<crate::IndexValue>) -> Option<Value> {
    let function = field.rollup.as_ref()?.function;
    match (value, field.value_type()) {
        (Some(crate::IndexValue::Number(number)), _) => {
            let factor = 10f64.powi(field.scale.unwrap_or(0));
            let rounded = (number * factor).round() / factor;
            // Whole results are stored as integers, as entered values are.
            if rounded.fract() == 0.0 && rounded.abs() < 9.0e15 {
                Some(Value::from(rounded as i64))
            } else {
                serde_json::Number::from_f64(rounded).map(Value::Number)
            }
        }
        (Some(crate::IndexValue::Time(time)), FieldType::Date) => {
            Some(Value::String(time.format("%Y-%m-%d").to_string()))
        }
        (Some(crate::IndexValue::Time(time)), _) => Some(Value::String(
            time.to_rfc3339_opts(chrono::SecondsFormat::Micros, true),
        )),
        (Some(crate::IndexValue::Text(_)), _) => None,
        (None, _)
            if matches!(
                function,
                crate::RollupFunction::Sum | crate::RollupFunction::Count
            ) =>
        {
            Some(Value::from(0))
        }
        (None, _) => None,
    }
}

/// Locks the masters of a detail record, before the record itself: every
/// path that writes a detail takes its master first (ADR 0026).
async fn lock_masters(
    tx: &mut dyn ObjectTx,
    object: &ObjectDefinition,
    record: &Record,
) -> Result<(), ObjectError> {
    for field in object.masters() {
        let Some(public_id) = record.values.get(&field.api_name).and_then(Value::as_str) else {
            continue;
        };
        if let Some(master) = tx.record_by_public_id(public_id).await? {
            tx.lock_record(master.id, true).await?;
        }
    }
    Ok(())
}

/// A resolved roll-up summary for a new field.
struct ResolvedRollup {
    rollup: crate::Rollup,
    result_type: FieldType,
    scale: Option<i32>,
    /// The summarised field, when it has to be indexed first.
    index: Option<FieldDefinition>,
}

/// Checks a new roll-up summary on `master` against the detail object it
/// summarises (ADR 0026).
async fn resolve_rollup(
    tx: &mut dyn ObjectTx,
    master: &ObjectDefinition,
    input: &crate::CreateRollup,
) -> Result<ResolvedRollup, ObjectError> {
    use crate::RollupFunction;
    if rollup_fields(master).len() >= ROLLUPS_PER_OBJECT_MAX {
        return Err(ObjectError::Conflict("objects.rollup_limit_reached"));
    }
    let detail = tx
        .object_by_api_name(&input.object)
        .await?
        .filter(ObjectDefinition::is_active)
        .ok_or_else(|| {
            ObjectError::invalid(
                "rollup.object",
                "objects.rollup_object_unknown",
                "choose an existing object",
            )
        })?;
    let relationship = detail
        .field(&input.relationship)
        .filter(|field| {
            field.field_type == FieldType::MasterDetail
                && field.reference_object_id == Some(master.id)
        })
        .ok_or_else(|| {
            ObjectError::invalid(
                "rollup.relationship",
                "objects.rollup_relationship_invalid",
                format!(
                    "choose a master-detail field of {} that points to this object",
                    detail.api_name
                ),
            )
        })?;
    let summarised = match (input.function, input.field.as_deref()) {
        (RollupFunction::Count, None) => None,
        (RollupFunction::Count, Some(_)) => {
            return Err(ObjectError::invalid(
                "rollup.field",
                "objects.rollup_field_not_allowed",
                "a count needs no field",
            ))
        }
        (_, None) => {
            return Err(ObjectError::invalid(
                "rollup.field",
                "objects.rollup_field_required",
                "choose the field to summarise",
            ))
        }
        (function, Some(api_name)) => {
            let field = detail.field(api_name).cloned().ok_or_else(|| {
                ObjectError::invalid(
                    "rollup.field",
                    "objects.rollup_field_invalid",
                    format!("{} has no field {api_name}", detail.api_name),
                )
            })?;
            let allowed = field.field_type.is_numeric()
                || (function != RollupFunction::Sum
                    && matches!(field.field_type, FieldType::Date | FieldType::DateTime));
            if !allowed {
                return Err(ObjectError::invalid(
                    "rollup.field",
                    "objects.rollup_field_invalid",
                    "sum a number, currency or percent field; take the minimum or maximum of one of those or of a date",
                ));
            }
            Some(field)
        }
    };
    let (result_type, scale) = match &summarised {
        None => (FieldType::Number, Some(0)),
        Some(field) => (field.field_type, field.scale),
    };
    Ok(ResolvedRollup {
        rollup: crate::Rollup {
            function: input.function,
            relationship_id: relationship.id,
            field_id: summarised.as_ref().map(|field| field.id),
            object: detail.api_name.clone(),
            relationship: relationship.api_name.clone(),
            field: summarised.as_ref().map(|field| field.api_name.clone()),
        },
        result_type,
        scale,
        index: summarised.filter(|field| !field.is_indexed()),
    })
}

/// Whether a roll-up summary on a master of `object` uses its master-detail
/// field `relationship` (or any of them), or summarises `field`.
async fn rollup_uses(
    tx: &mut dyn ObjectTx,
    object: &ObjectDefinition,
    field: Option<Uuid>,
) -> Result<bool, ObjectError> {
    for relationship in object.masters() {
        let Some(master) = (match relationship.reference_object_id {
            Some(id) => tx.object_by_id(id).await?,
            None => None,
        }) else {
            continue;
        };
        let used = rollup_fields(&master).into_iter().any(|rollup| {
            rollup.rollup.as_ref().is_some_and(|rollup| {
                rollup.relationship_id == relationship.id
                    && match field {
                        None => true,
                        Some(field) => field == relationship.id || rollup.field_id == Some(field),
                    }
            })
        });
        if used {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The first master of a detail record that is in the recycle bin.
async fn deleted_master(
    tx: &mut dyn ObjectTx,
    object: &ObjectDefinition,
    record: &Record,
) -> Result<Option<Uuid>, ObjectError> {
    for field in object.masters() {
        let Some(public_id) = record.values.get(&field.api_name).and_then(Value::as_str) else {
            continue;
        };
        if let Some(master) = tx.record_by_public_id(public_id).await? {
            if master.deleted_at.is_some() {
                return Ok(Some(master.id));
            }
        }
    }
    Ok(None)
}

/// Whether every master of a detail record is outside the recycle bin, so
/// the detail may be restored (ADR 0025). Records of other objects pass.
async fn masters_live(
    tx: &mut dyn ObjectTx,
    object: &ObjectDefinition,
    record: &Record,
) -> Result<bool, ObjectError> {
    for field in object.masters() {
        let Some(public_id) = record.values.get(&field.api_name).and_then(Value::as_str) else {
            return Ok(false);
        };
        match tx.record_by_public_id(public_id).await? {
            Some(master) if master.deleted_at.is_none() => {}
            _ => return Ok(false),
        }
    }
    Ok(true)
}

/// Whether `input` changes nothing but a related-to field's allowlist: one
/// property of a plugin's field administrators may change.
fn only_allowlist(field: &FieldDefinition, input: &UpdateField) -> bool {
    field.field_type == FieldType::RelatedTo
        && input.reference_objects.is_some()
        && changes_nothing(&UpdateField {
            reference_objects: None,
            ..input.clone()
        })
}

/// Whether `input` changes nothing but an extensible picklist's values:
/// the other property of a plugin's field the workspace may change (ADR
/// 0045 E7).
fn only_values(field: &FieldDefinition, input: &UpdateField) -> bool {
    field.extensible
        && input.options.is_some()
        && changes_nothing(&UpdateField {
            options: None,
            ..input.clone()
        })
}

/// Whether `input` changes nothing at all.
fn changes_nothing(input: &UpdateField) -> bool {
    let UpdateField {
        expected_version: _,
        label,
        description,
        required,
        indexed,
        searchable,
        track_history,
        max_length,
        options,
        default_value,
        position,
        formula,
        lookup_filter,
        shown_for,
        reference_objects,
        read_permission,
        write_permission,
        governance,
        read_only,
        plugin_settings,
    } = input;
    label.is_none()
        && description.is_none()
        && required.is_none()
        && indexed.is_none()
        && searchable.is_none()
        && track_history.is_none()
        && max_length.is_none()
        && options.is_none()
        && default_value.is_none()
        && position.is_none()
        && formula.is_none()
        && lookup_filter.is_none()
        && shown_for.is_none()
        && reference_objects.is_none()
        && read_permission.is_none()
        && write_permission.is_none()
        && governance.is_none()
        && read_only.is_none()
        && plugin_settings.is_none()
}

/// The values an administrator proposes for a plugin's extensible picklist
/// (ADR 0045 E7), as the field keeps them: the plugin's values first, in
/// the plugin's order and as the plugin declared them, except that each may
/// be deactivated; then the workspace's own, which it may add, relabel,
/// reorder, deactivate and remove, and which are never the default. Its
/// values start with `custom:`, which a plugin's never do, so an upgrade
/// never meets one of them.
fn workspace_values(
    field: &FieldDefinition,
    proposed: &[PicklistOption],
) -> Result<Vec<PicklistOption>, ObjectError> {
    let invalid = |detail: &str| {
        ObjectError::Validation(vec![ValidationIssue::new(
            "options",
            "objects.options_invalid",
            detail,
        )])
    };
    let plugin: Vec<&PicklistOption> = field
        .options
        .iter()
        .filter(|option| !option.workspace)
        .collect();
    let Some(own) = proposed.get(plugin.len()..) else {
        return Err(invalid(
            "keep every one of the plugin's values, in its order, before the workspace's own",
        ));
    };
    let mut options = Vec::with_capacity(proposed.len());
    for (installed, option) in plugin.iter().zip(proposed) {
        let kept = option.value.trim() == installed.value
            && option.label.trim() == installed.label
            && option.outcome == installed.outcome
            && option.weight == installed.weight
            && (option.default == installed.default || !option.active);
        if !kept {
            return Err(invalid(
                "the plugin's values keep their order, labels and settings; only whether each is active may change",
            ));
        }
        options.push(PicklistOption {
            active: option.active,
            default: installed.default && option.active,
            workspace: false,
            ..(*installed).clone()
        });
    }
    let prefix = format!("{}:", crate::naming::CUSTOM_NAMESPACE);
    for option in own {
        if option.default {
            return Err(invalid("the workspace's own values cannot be the default"));
        }
        let value = option.value.trim();
        if !value.starts_with(&prefix) || value.len() == prefix.len() {
            return Err(invalid(
                "the workspace's own values start with custom: and a name",
            ));
        }
        options.push(PicklistOption {
            workspace: true,
            ..option.clone()
        });
    }
    Ok(options)
}

/// Checks a field's `shown_for` (ADR 0045 E5) against its object and gives
/// it back with the values in the picklist's order. It must name another
/// active picklist of the same object and some of its values, and must not
/// lead back to the field through the picklists' own `shown_for`. A
/// master-detail field is shown always: a detail always has its master.
pub(crate) fn check_shown_for(
    object: &ObjectDefinition,
    field_api: &str,
    field_type: FieldType,
    shown_for: &ShownFor,
) -> Result<ShownFor, ValidationIssue> {
    let invalid = |message: &str| {
        ValidationIssue::new("shown_for", "objects.shown_for_invalid", message.to_owned())
    };
    if field_type == FieldType::MasterDetail {
        return Err(invalid(
            "a master-detail field is always shown, as a detail always has its master",
        ));
    }
    let picklist = object
        .field(&shown_for.field)
        .filter(|picklist| {
            picklist.is_active()
                && picklist.field_type == FieldType::Picklist
                && picklist.api_name != field_api
        })
        .ok_or_else(|| invalid("name another picklist field of the same object"))?;
    if shown_for.values.is_empty() || shown_for.values.len() > crate::SHOWN_FOR_VALUES_MAX {
        return Err(invalid("name at least one of the picklist's values"));
    }
    let unique: BTreeSet<&str> = shown_for.values.iter().map(String::as_str).collect();
    if unique.len() != shown_for.values.len()
        || unique
            .iter()
            .any(|value| !picklist.options.iter().any(|option| option.value == *value))
    {
        return Err(invalid("name each of the picklist's values once"));
    }
    // A picklist shown for this field, directly or through others, would
    // never show either.
    let mut next = picklist.shown_for.as_ref();
    for _ in 0..object.fields.len() {
        let Some(step) = next else { break };
        if step.field == field_api {
            return Err(invalid(
                "a picklist cannot be shown only for a field it controls",
            ));
        }
        next = object
            .field(&step.field)
            .and_then(|found| found.shown_for.as_ref());
    }
    Ok(ShownFor {
        field: picklist.api_name.clone(),
        values: picklist
            .options
            .iter()
            .filter(|option| unique.contains(option.value.as_str()))
            .map(|option| option.value.clone())
            .collect(),
    })
}

/// The active objects a related-to field's allowlist names, in its order,
/// or the issue naming the first that is unknown or deleted.
async fn allowed_objects(
    tx: &mut dyn ObjectTx,
    names: &[String],
    installer: Option<&str>,
) -> Result<Result<Vec<ObjectDefinition>, ValidationIssue>, ObjectError> {
    let mut allowed = Vec::with_capacity(names.len());
    for name in names {
        match tx.object_by_api_name(name).await? {
            Some(target) if usable_target(&target, installer) => allowed.push(target),
            _ => {
                return Ok(Err(ValidationIssue::new(
                    "reference_objects",
                    "objects.reference_object_unknown",
                    format!("{name} is not an existing object"),
                )))
            }
        }
    }
    Ok(Ok(allowed))
}

/// Whether a field may point to `target`: an object in service, or, while
/// a plugin installs its objects, one of that plugin's own objects that is
/// still suspended until the installation finishes (ADR 0033 §2).
pub(crate) fn usable_target(target: &ObjectDefinition, installer: Option<&str>) -> bool {
    target.is_active()
        || (target.status == DefinitionStatus::Active
            && target.suspended
            && installer.is_some()
            && target.owner_plugin.as_deref() == installer)
}

/// Whether `object` may gain a master-detail field to `master` (ADR 0025):
/// one level only, at most two masters, and no records yet, since every
/// existing record would need a master.
async fn check_master_detail(
    tx: &mut dyn ObjectTx,
    object: &ObjectDefinition,
    master: Option<&ObjectDefinition>,
) -> Result<(), ObjectError> {
    let Some(master) = master else {
        return Err(ObjectError::Invariant);
    };
    if master.id == object.id {
        return Err(ObjectError::invalid(
            "reference_object",
            "objects.master_detail_invalid",
            "an object cannot be its own master",
        ));
    }
    if master.primary_master().is_some()
        || tx
            .fields_referencing_object(object.id)
            .await?
            .iter()
            .any(|field| field.field_type == FieldType::MasterDetail)
    {
        return Err(ObjectError::invalid(
            "reference_object",
            "objects.master_detail_invalid",
            "a master cannot itself be a detail; use a lookup",
        ));
    }
    // Waits for record inserts in flight, and holds new ones back until
    // this field commits; they then see it and need a master.
    tx.lock_object(object.id, true).await?;
    if object.masters().len() >= MASTERS_PER_OBJECT_MAX {
        return Err(ObjectError::Conflict("objects.master_detail_limit_reached"));
    }
    if tx.has_records(object.id).await? {
        return Err(ObjectError::Conflict("objects.master_detail_has_records"));
    }
    Ok(())
}

/// A field's default value, normalised as a record value typed in the
/// workspace's `country` is.
fn default_value(
    field: &FieldDefinition,
    value: Option<&Value>,
    country: Option<&str>,
) -> Result<Option<Value>, ObjectError> {
    let Some(value) = value else {
        return Ok(None);
    };
    if field.field_type.holds_reference() {
        return Err(ObjectError::invalid(
            "default_value",
            "objects.default_not_allowed",
            "lookup and related-to fields have no default value",
        ));
    }
    values::normalise(field, value, country).map_err(|issue| {
        ObjectError::Validation(vec![ValidationIssue::new(
            "default_value",
            issue.code,
            issue.detail,
        )])
    })
}

/// The lookup targets a record's stored values resolve to now.
pub(crate) async fn current_references(
    tx: &mut dyn ObjectTx,
    object: &ObjectDefinition,
    record: &Record,
) -> Result<BTreeMap<Uuid, Uuid>, ObjectError> {
    let mut resolved = BTreeMap::new();
    for field in object
        .fields
        .iter()
        .filter(|field| field.is_active() && field.field_type.holds_reference())
    {
        if let Some(public_id) = record.values.get(&field.api_name).and_then(Value::as_str) {
            if let Some(target) = tx.record_by_public_id(public_id).await? {
                resolved.insert(field.id, target.id);
            }
        }
    }
    Ok(resolved)
}

/// Recomputes every record's pivot rows after a field's indexing changed.
/// Whether everything in `before` still compiles after a metadata change.
async fn still_working(
    before: &BTreeMap<Uuid, Uuid>,
    tx: &mut dyn ObjectTx,
) -> Result<bool, ObjectError> {
    let after = crate::rules::compiling_dependents(tx).await?;
    Ok(before.keys().all(|id| after.contains_key(id)))
}

/// Rebuilds every record's index rows, stored formula values included, and
/// marks the object as having them (ADR 0021 §6).
pub(crate) async fn reindex(
    tx: &mut dyn ObjectTx,
    object: &ObjectDefinition,
) -> Result<(), ObjectError> {
    let formulas = crate::formula_fields::stored_formulas(object);
    for id in tx.record_ids(object.id).await? {
        let Some(record) = tx.record_by_id(id).await? else {
            continue;
        };
        let references = current_references(tx, object, &record).await?;
        tx.replace_index(
            record.id,
            &stored_index(object, &record, &references, &formulas),
        )
        .await?;
    }
    tx.mark_formulas_indexed(object.id).await
}

/// The pivot rows a record keeps: everything for a live record, including
/// stored formula values (ADR 0021 §6), and no unique values while it is in
/// the recycle bin, as in Salesforce.
pub(crate) fn stored_index(
    object: &ObjectDefinition,
    record: &Record,
    references: &BTreeMap<Uuid, Uuid>,
    formulas: &[crate::formula_fields::StoredFormula],
) -> RecordIndex {
    let mut index = record_index(
        object,
        &record.name,
        record.notes.as_deref(),
        &record.values,
        references,
    );
    crate::formula_fields::index_formulas(formulas, record, &mut index);
    if record.deleted_at.is_some() {
        index.uniques.clear();
    }
    index
}

/// Sets the fields an object's records start and end on, as a manifest's
/// `calendar_start` and `calendar_end` are checked (ADR 0041 §4): the start
/// is one of the object's active date or date-time fields, and the end,
/// when there is one, another of the start's type. Clearing the start
/// clears the end.
fn calendar_fields(
    object: &mut ObjectDefinition,
    start: Option<Option<String>>,
    end: Option<Option<String>>,
) -> Result<(), ValidationIssue> {
    let start = match start {
        Some(start) => start,
        None => object.calendar_start.clone(),
    };
    let end = match (&start, end) {
        // An end asked for without a start is refused below; otherwise
        // clearing the start clears the end.
        (None, Some(Some(end))) => Some(end),
        (None, _) => None,
        (Some(_), Some(end)) => end,
        (Some(_), None) => object.calendar_end.clone(),
    };
    let start_type = match &start {
        None => None,
        Some(name) => match object.field(name) {
            Some(field)
                if field.is_active()
                    && matches!(field.field_type, FieldType::Date | FieldType::DateTime) =>
            {
                Some((field.api_name.clone(), field.field_type))
            }
            _ => return Err(ValidationIssue::new(
                "calendar_start",
                "objects.calendar_field_invalid",
                "the calendar start must be one of the object's active date or date-time fields",
            )),
        },
    };
    let end = match (&start_type, end) {
        (_, None) => None,
        (None, Some(_)) => {
            return Err(ValidationIssue::new(
                "calendar_end",
                "objects.calendar_field_invalid",
                "the calendar end needs a calendar start",
            ))
        }
        (Some((start_name, start_type)), Some(name)) => match object.field(&name) {
            Some(field)
                if field.is_active()
                    && field.field_type == *start_type
                    && field.api_name != *start_name =>
            {
                Some(field.api_name.clone())
            }
            _ => {
                return Err(ValidationIssue::new(
                    "calendar_end",
                    "objects.calendar_field_invalid",
                    "the calendar end must be another of the object's active fields of the start's type",
                ))
            }
        },
    };
    object.calendar_start = start_type.map(|(name, _)| name);
    object.calendar_end = end;
    Ok(())
}
