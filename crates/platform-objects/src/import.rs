//! Importing records with the identity they had elsewhere (ADR 0035 G4).
//!
//! The kernel moves a plugin's records into the engine without renumbering
//! or restamping them: each keeps its internal and public id, its stamps,
//! version, owner and archive and recycle-bin state, and its history. Only
//! the kernel's migrator caller ([`ObjectCaller::migrator`]) may import,
//! one workspace at a time, and only into objects that exist there,
//! suspended or not, since a plugin's objects stay out of service until
//! its workspace cuts over.
//!
//! An import checks each value as a member's write would, but runs no
//! validation rules and no automations, which judge new edits rather than
//! records that already exist. Each record goes into the change log, so
//! replicas and change-feed clients pick it up, but publishes no event of
//! its own: the batch leaves one audit entry naming every record. The
//! object's record sequence is raised past every imported id, so the next
//! record the engine numbers cannot take one.

use crate::service::{stored_index, MutationContext, ObjectService};
use crate::values::apply_imported_values;
use crate::{
    ActivityKind, ChangeKind, CreateField, FieldDefinition, FieldType, HistoryEntry, HistoryKind,
    ObjectDefinition, ObjectError, ObjectTx, Record, RecordActivity, RecordChange, ValidationIssue,
};
use chrono::{DateTime, Utc};
use platform_audit::AuditEvent;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

/// The most records one import call writes.
pub const IMPORT_BATCH_MAX: usize = 500;
/// The audit action each import batch leaves.
pub const RECORDS_IMPORTED_ACTION: &str = "objects.records.imported";
/// The audit action each catch-up batch leaves.
pub const RECORDS_REIMPORTED_ACTION: &str = "objects.records.reimported";
/// The audit action removing records whose source was purged leaves.
pub const IMPORTED_REMOVED_ACTION: &str = "objects.records.import_removed";
/// The record to replace or remove is not one of the object's, or has
/// another public id.
pub const IMPORT_MISSING: &str = "records.import_missing";
/// A record outside the removal still points to one being removed.
pub const IMPORT_REFERENCED: &str = "records.import_referenced";
/// A record with this internal or public id already exists.
pub const IMPORT_EXISTS: &str = "records.import_exists";
/// The object is a detail or summarises details: importing into it would
/// leave master roll-ups unmaintained, so it is not supported yet.
pub const IMPORT_UNSUPPORTED: &str = "records.import_unsupported";

/// One record as it was elsewhere.
#[derive(Debug, Clone, PartialEq)]
pub struct ImportedRecord {
    pub id: Uuid,
    /// A server-range public id with the object's key prefix.
    pub public_id: String,
    /// The record's values, keyed by field API name, with the standard
    /// `name` unless the object composes it (ADR 0035 G17).
    pub values: Map<String, Value>,
    pub owner_id: Option<Uuid>,
    pub version: i64,
    pub created_at: DateTime<Utc>,
    pub created_by: Option<Uuid>,
    pub updated_at: DateTime<Utc>,
    pub updated_by: Option<Uuid>,
    pub archived_at: Option<DateTime<Utc>>,
    pub deleted_at: Option<DateTime<Utc>>,
    /// Entries for the record's history, at the times they happened.
    pub history: Vec<ImportedHistory>,
}

/// One history entry as it was elsewhere; the engine marks it `system`.
#[derive(Debug, Clone, PartialEq)]
pub struct ImportedHistory {
    /// The entry's id at the source, kept as the engine's, so a catch-up
    /// knows which entries it already holds; a fresh one when `None`.
    pub id: Option<Uuid>,
    pub kind: HistoryKind,
    pub field: Option<String>,
    pub old_value: Option<Value>,
    pub new_value: Option<Value>,
    pub changed_at: DateTime<Utc>,
    pub changed_by: Option<Uuid>,
    /// The record's version after the write, when the source kept it. An
    /// entry that names no field and carries one is also the write's
    /// activity entry (ADR 0017, "Record activity"), under the same id.
    pub version: Option<i64>,
}

/// What one import call wrote.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportReport {
    pub imported: usize,
    /// The object's record sequence afterwards.
    pub record_sequence: u64,
}

impl ObjectService {
    /// Writes `records` into the object with their identity (ADR 0035 G4),
    /// all or none. `source_sequence` is the source's own counter for the
    /// object: the record sequence is raised to at least it and past every
    /// imported public id. Only the kernel's migrator may call it.
    pub async fn import_records(
        &self,
        api_name: &str,
        records: Vec<ImportedRecord>,
        source_sequence: u64,
        context: MutationContext,
    ) -> Result<ImportReport, ObjectError> {
        self.import_batch(api_name, records, source_sequence, context, Mode::Insert)
            .await
    }

    /// Replaces records an earlier import wrote with how they are now at
    /// the source (a migration's catch-up), all or none: values, owner,
    /// stamps, version and archive and recycle-bin state are the source's,
    /// and `history` holds only entries the source added since. Each
    /// record must already be one of the object's, with the same public
    /// id; as with an import, no rules or automations run and the batch
    /// leaves one audit entry. Only the kernel's migrator may call it.
    pub async fn replace_imported_records(
        &self,
        api_name: &str,
        records: Vec<ImportedRecord>,
        source_sequence: u64,
        context: MutationContext,
    ) -> Result<ImportReport, ObjectError> {
        self.import_batch(api_name, records, source_sequence, context, Mode::Replace)
            .await
    }

    /// Removes for good records an earlier import wrote whose source has
    /// since purged them (a migration's catch-up), all or none, in any
    /// state, with what a purge removes alongside a record. A record
    /// outside the removal that still points to one of them is refused
    /// (`records.import_referenced`): the catch-up replaces it first with
    /// the source's cleared value. Replicas learn of it as of a purge. Only
    /// the kernel's migrator may call it.
    pub async fn remove_imported_records(
        &self,
        api_name: &str,
        ids: &[Uuid],
        context: MutationContext,
    ) -> Result<u64, ObjectError> {
        if !self.caller().is_migrator() {
            return Err(ObjectError::PermissionDenied);
        }
        if ids.len() > IMPORT_BATCH_MAX {
            return Err(ObjectError::invalid(
                "ids",
                "records.import_batch_too_large",
                format!("remove at most {IMPORT_BATCH_MAX} records at a time"),
            ));
        }
        let going: BTreeSet<Uuid> = ids.iter().copied().collect();
        let mut tx = self.begin().await?;
        tx.lock_metadata().await?;
        let object = tx
            .object_by_api_name(api_name)
            .await?
            .filter(|object| object.status == crate::DefinitionStatus::Active)
            .ok_or(ObjectError::NotFound)?;
        tx.lock_object(object.id, true).await?;
        let mut public_ids = Vec::with_capacity(going.len());
        for id in &going {
            tx.lock_record(*id, true).await?;
            let record = tx
                .record_by_id(*id)
                .await?
                .filter(|record| record.object_id == object.id)
                .ok_or(ObjectError::Conflict(IMPORT_MISSING))?;
            // A purge takes only records in the recycle bin; one the source
            // deleted and purged between passes passes through it here, in
            // the same transaction, so nothing ever sees it there.
            if record.deleted_at.is_none() {
                let binned = Record {
                    deleted_at: Some(Utc::now()),
                    ..record.clone()
                };
                if !tx.update_record(&binned, record.version).await? {
                    return Err(ObjectError::VersionConflict);
                }
            }
            public_ids.push(record.public_id);
        }
        for id in &going {
            let outside = tx
                .referencing_all(*id)
                .await?
                .into_iter()
                .any(|(_, referencing)| !going.contains(&referencing));
            if outside {
                return Err(ObjectError::Conflict(IMPORT_REFERENCED));
            }
        }
        let ordered: Vec<Uuid> = going.into_iter().collect();
        let removed = tx.purge_records(&ordered).await?;
        if removed != ordered.len() as u64 {
            return Err(ObjectError::Invariant);
        }
        if removed > 0 {
            tx.note_purge().await?;
        }
        let evidence = self.evidence(context);
        let mut audit = AuditEvent::with_context(
            Some(evidence.tenant_id),
            evidence.actor_id,
            evidence.correlation_id,
            evidence.causation_id,
            IMPORTED_REMOVED_ACTION,
            format!("object:{}", object.api_name),
            json!({
                "object": object.api_name,
                "removed": removed,
                "records": public_ids,
                "source": crate::MutationSource::system(),
            }),
        );
        audit.occurred_at = Utc::now();
        tx.append_audit(&audit).await?;
        tx.commit().await?;
        Ok(removed)
    }

    /// Every record id of the object, in any state, in id order, so a
    /// migration can find what the source no longer holds and verify the
    /// rest. Only the kernel's migrator may ask.
    pub async fn imported_record_ids(&self, api_name: &str) -> Result<Vec<Uuid>, ObjectError> {
        if !self.caller().is_migrator() {
            return Err(ObjectError::PermissionDenied);
        }
        let mut tx = self.begin().await?;
        let object = tx
            .object_by_api_name(api_name)
            .await?
            .ok_or(ObjectError::NotFound)?;
        let mut ids = tx.record_ids(object.id).await?;
        tx.commit().await?;
        ids.sort_unstable();
        Ok(ids)
    }

    /// The ids of each record's history entries, so a migration sends
    /// only the entries a source added that the engine does not hold,
    /// whenever and in whatever order the source wrote them. Ids that are
    /// not records are left out. Only the kernel's migrator may ask.
    pub async fn imported_history_ids(
        &self,
        ids: &[Uuid],
    ) -> Result<BTreeMap<Uuid, BTreeSet<Uuid>>, ObjectError> {
        if !self.caller().is_migrator() {
            return Err(ObjectError::PermissionDenied);
        }
        if ids.len() > IMPORT_BATCH_MAX {
            return Err(ObjectError::invalid(
                "ids",
                "records.import_batch_too_large",
                format!("ask about at most {IMPORT_BATCH_MAX} records at a time"),
            ));
        }
        const PAGE: u16 = 500;
        let mut tx = self.begin().await?;
        let mut found = BTreeMap::new();
        for id in ids {
            if tx.record_by_id(*id).await?.is_none() {
                continue;
            }
            let mut entries = BTreeSet::new();
            let mut before = None;
            loop {
                let mut page = tx.record_history(*id, before, PAGE).await?;
                let more = page.len() > usize::from(PAGE);
                page.truncate(usize::from(PAGE));
                entries.extend(page.iter().map(|entry| entry.id));
                match page.last() {
                    Some(last) if more => before = Some((last.changed_at, last.id)),
                    _ => break,
                }
            }
            found.insert(*id, entries);
        }
        tx.commit().await?;
        Ok(found)
    }

    /// The object's definition as stored, fields included, in any status,
    /// so a migration can compare the fields it imported with the source's
    /// definitions. Only the kernel's migrator may read it.
    pub async fn imported_object(&self, api_name: &str) -> Result<ObjectDefinition, ObjectError> {
        if !self.caller().is_migrator() {
            return Err(ObjectError::PermissionDenied);
        }
        let mut tx = self.begin().await?;
        let object = tx
            .object_by_api_name(api_name)
            .await?
            .ok_or(ObjectError::NotFound)?;
        tx.commit().await?;
        Ok(object)
    }

    /// The object's record sequence: the last public-id sequence the
    /// engine issued or an import raised it to, purged records' included,
    /// so a migration handing the object back never issues one again. Only
    /// the kernel's migrator may read it.
    pub async fn imported_record_sequence(&self, api_name: &str) -> Result<u64, ObjectError> {
        if !self.caller().is_migrator() {
            return Err(ObjectError::PermissionDenied);
        }
        let mut tx = self.begin().await?;
        let object = tx
            .object_by_api_name(api_name)
            .await?
            .ok_or(ObjectError::NotFound)?;
        // Raising to zero changes nothing and answers the sequence.
        let sequence = tx.raise_record_sequence(object.id, 0).await?;
        tx.commit().await?;
        Ok(sequence)
    }

    /// The records among `ids`, in any state and as stored, for a
    /// migration to compare with the source; ids that are not records are
    /// left out. Only the kernel's migrator may read them.
    pub async fn imported_records(&self, ids: &[Uuid]) -> Result<Vec<Record>, ObjectError> {
        if !self.caller().is_migrator() {
            return Err(ObjectError::PermissionDenied);
        }
        if ids.len() > IMPORT_BATCH_MAX {
            return Err(ObjectError::invalid(
                "ids",
                "records.import_batch_too_large",
                format!("read at most {IMPORT_BATCH_MAX} records at a time"),
            ));
        }
        let mut tx = self.begin().await?;
        let mut records = Vec::with_capacity(ids.len());
        for id in ids {
            if let Some(record) = tx.record_by_id(*id).await? {
                records.push(record);
            }
        }
        tx.commit().await?;
        Ok(records)
    }

    async fn import_batch(
        &self,
        api_name: &str,
        records: Vec<ImportedRecord>,
        source_sequence: u64,
        context: MutationContext,
        mode: Mode,
    ) -> Result<ImportReport, ObjectError> {
        if !self.caller().is_migrator() {
            return Err(ObjectError::PermissionDenied);
        }
        if records.len() > IMPORT_BATCH_MAX {
            return Err(ObjectError::invalid(
                "records",
                "records.import_batch_too_large",
                format!("import at most {IMPORT_BATCH_MAX} records at a time"),
            ));
        }
        let mut tx = self.begin().await?;
        let object = import_target(tx.as_mut(), api_name).await?;
        let mut highest = source_sequence;
        let mut ids = Vec::with_capacity(records.len());
        for (position, imported) in records.into_iter().enumerate() {
            let sequence = self
                .import_one(
                    tx.as_mut(),
                    &object,
                    position,
                    imported,
                    context,
                    mode,
                    &mut ids,
                )
                .await?;
            highest = highest.max(sequence);
        }
        let highest = tx.raise_record_sequence(object.id, highest).await?;
        let evidence = self.evidence(context);
        let mut audit = AuditEvent::with_context(
            Some(evidence.tenant_id),
            evidence.actor_id,
            evidence.correlation_id,
            evidence.causation_id,
            match mode {
                Mode::Insert => RECORDS_IMPORTED_ACTION,
                Mode::Replace => RECORDS_REIMPORTED_ACTION,
            },
            format!("object:{}", object.api_name),
            json!({
                "object": object.api_name,
                "imported": ids.len(),
                "records": ids,
                "record_sequence": highest,
                "source": crate::MutationSource::system(),
            }),
        );
        audit.occurred_at = Utc::now();
        tx.append_audit(&audit).await?;
        tx.commit().await?;
        Ok(ImportReport {
            imported: ids.len(),
            record_sequence: highest,
        })
    }

    /// The ids among `ids` that are already records, in any state, so a
    /// restarted import knows what an interrupted batch wrote. Only the
    /// kernel's migrator may ask.
    pub async fn imported_ids(&self, ids: &[Uuid]) -> Result<BTreeSet<Uuid>, ObjectError> {
        if !self.caller().is_migrator() {
            return Err(ObjectError::PermissionDenied);
        }
        let mut tx = self.begin().await?;
        let mut found = BTreeSet::new();
        for id in ids {
            if tx.record_by_id(*id).await?.is_some() {
                found.insert(*id);
            }
        }
        tx.commit().await?;
        Ok(found)
    }

    /// Adds a workspace field to an object with the id it had elsewhere
    /// (ADR 0035 §2: a Contacts custom field keeps its definition id), as
    /// [`ObjectService::create_field`] would, but on any active object,
    /// suspended and dormant ones included: that is when a plugin's fields
    /// move in. Asked again with the same id, it answers the field already
    /// there and changes nothing, so a restarted migration repeats it
    /// safely. Only the kernel's migrator may call it.
    pub async fn import_field(
        &self,
        api_name: &str,
        id: Uuid,
        input: CreateField,
        context: MutationContext,
    ) -> Result<FieldDefinition, ObjectError> {
        if !self.caller().is_migrator() {
            return Err(ObjectError::PermissionDenied);
        }
        let mut tx = self.begin().await?;
        let field = self
            .import_field_in(tx.as_mut(), api_name, id, input, context)
            .await?;
        tx.commit().await?;
        Ok(field)
    }

    pub(crate) async fn import_field_in(
        &self,
        tx: &mut dyn ObjectTx,
        api_name: &str,
        id: Uuid,
        input: CreateField,
        context: MutationContext,
    ) -> Result<FieldDefinition, ObjectError> {
        let mut issues = Vec::new();
        let field_api = match crate::naming::custom_api_name("name", &input.name) {
            Ok(name) => Some(name),
            Err(ObjectError::Validation(found)) => {
                issues.extend(found);
                None
            }
            Err(other) => return Err(other),
        };
        tx.lock_metadata().await?;
        let object = tx
            .object_by_api_name(api_name)
            .await?
            .filter(|object| object.status == crate::DefinitionStatus::Active)
            .ok_or(ObjectError::NotFound)?;
        if let Some(existing) = object.fields.iter().find(|field| field.id == id) {
            return Ok(existing.clone());
        }
        Box::pin(self.insert_field_in(
            tx,
            &object,
            field_api,
            crate::Origin::Workspace,
            input,
            issues,
            context,
            id,
        ))
        .await
    }

    /// Brings a field an earlier import added (ADR 0035 §2: a Contacts
    /// custom field) in line with its definition as the source now has it:
    /// label, description, required, unique, indexed, maximum length,
    /// options, read permission, governance, read-only and plugin settings,
    /// on any active
    /// object, suspended and dormant ones included. The type and scale stay as imported: a
    /// value they no longer hold is refused when it is imported, for the
    /// source to fix. Unlike a member's edit, uniqueness may change: the
    /// object is reindexed, so values that are no longer unique are refused
    /// (`records.duplicate_value`) and nothing changes. Answers the field
    /// unchanged when nothing differs. Only the kernel's migrator may call
    /// it.
    pub async fn reconcile_imported_field(
        &self,
        api_name: &str,
        id: Uuid,
        desired: CreateField,
        context: MutationContext,
    ) -> Result<FieldDefinition, ObjectError> {
        if !self.caller().is_migrator() {
            return Err(ObjectError::PermissionDenied);
        }
        let mut tx = self.begin().await?;
        tx.lock_metadata().await?;
        let object = tx
            .object_by_api_name(api_name)
            .await?
            .filter(|object| object.status == crate::DefinitionStatus::Active)
            .ok_or(ObjectError::NotFound)?;
        let field = object
            .fields
            .iter()
            .find(|field| field.id == id && field.origin == crate::Origin::Workspace)
            .cloned()
            .ok_or(ObjectError::NotFound)?;
        let differs = |a: bool, b: bool| (a != b).then_some(b);
        let max_length = match field.field_type {
            FieldType::Text | FieldType::LongText | FieldType::Email => {
                crate::values::stored_max_length(field.field_type, desired.max_length)
            }
            _ => None,
        };
        let options = matches!(
            field.field_type,
            FieldType::Picklist | FieldType::MultiPicklist
        )
        .then(|| desired.options.clone())
        .filter(|options| {
            let key = |options: &[crate::PicklistOption]| -> Vec<(String, String, bool)> {
                options
                    .iter()
                    .map(|option| (option.value.clone(), option.label.clone(), option.active))
                    .collect()
            };
            key(options) != key(&field.options)
        });
        let change = crate::UpdateField {
            expected_version: field.version,
            label: (field.label != desired.label).then(|| desired.label.clone()),
            description: (field.description != desired.description)
                .then(|| desired.description.clone()),
            required: differs(field.required, desired.required),
            indexed: differs(field.indexed, desired.indexed || desired.unique),
            searchable: None,
            track_history: None,
            max_length: max_length.filter(|max| field.max_length != Some(*max)),
            options,
            default_value: None,
            position: None,
            formula: None,
            lookup_filter: None,
            shown_for: None,
            reference_objects: None,
            read_permission: (field.read_permission != desired.read_permission)
                .then(|| desired.read_permission.clone()),
            write_permission: None,
            governance: (field.governance != desired.governance)
                .then(|| desired.governance.clone()),
            read_only: differs(field.read_only, desired.read_only),
            plugin_settings: (field.plugin_settings != desired.plugin_settings)
                .then(|| desired.plugin_settings.clone()),
        };
        let unchanged = change.label.is_none()
            && change.description.is_none()
            && change.required.is_none()
            && change.indexed.is_none()
            && change.max_length.is_none()
            && change.options.is_none()
            && change.read_permission.is_none()
            && change.governance.is_none()
            && change.read_only.is_none()
            && change.plugin_settings.is_none();
        let mut field = if unchanged {
            field
        } else {
            Box::pin(self.change_field_in(tx.as_mut(), &object, field, change, context)).await?
        };
        // What a member's edit cannot change: a limit taken away, and
        // uniqueness, which reindexes the object's records.
        let clear_length = max_length.is_none() && field.max_length.is_some();
        let unique_changed = field.unique != desired.unique;
        if clear_length || unique_changed {
            let expected = field.version;
            if clear_length {
                field.max_length = None;
            }
            if unique_changed {
                // A unique field is always indexed; one that stops being
                // unique keeps the index only if its definition asks.
                field.unique = desired.unique;
                field.indexed = desired.indexed || desired.unique;
            }
            field.version += 1;
            field.updated_at = Utc::now();
            field.updated_by = Some(self.caller().user_id());
            if !tx.update_field(&field, expected).await? {
                return Err(ObjectError::VersionConflict);
            }
            let updated = tx
                .object_by_id(object.id)
                .await?
                .ok_or(ObjectError::Invariant)?;
            if unique_changed {
                crate::service::reindex(tx.as_mut(), &updated).await?;
            }
            self.record_change(
                tx.as_mut(),
                context,
                crate::events::Change::FieldUpdated(&updated, &field),
            )
            .await?;
        }
        tx.commit().await?;
        Ok(field)
    }

    /// Adds to a role's access on an object an earlier import filled, as
    /// [`ObjectService::set_object_permission`] would, but on any active
    /// object, suspended and dormant ones included, so the access a role
    /// had in the source is in place before the object enters service
    /// (ADR 0035 §4). Grants are only added: what the role already holds on
    /// the object stays, so asking again, or after an administrator's own
    /// grant, takes nothing away. Answers the role's access as it now is;
    /// when nothing changes it writes nothing. The kernel verifies the role
    /// belongs to the workspace, and decides which grants a role gets,
    /// before calling. Only the kernel's migrator may call it.
    pub async fn grant_imported_object_permission(
        &self,
        api_name: &str,
        role_id: Uuid,
        access: crate::AccessFlags,
        context: MutationContext,
    ) -> Result<crate::RolePermission, ObjectError> {
        if !self.caller().is_migrator() {
            return Err(ObjectError::PermissionDenied);
        }
        let mut tx = self.begin().await?;
        // Held until commit, as an administrator's change takes it, so a
        // revoke cannot land between reading the role's access and adding
        // to it.
        tx.lock_metadata().await?;
        let object = tx
            .object_by_api_name(api_name)
            .await?
            .filter(|object| object.status == crate::DefinitionStatus::Active)
            .ok_or(ObjectError::NotFound)?;
        let held = tx
            .object_permissions(object.id)
            .await?
            .into_iter()
            .find(|permission| permission.role_id == role_id)
            .map(|permission| permission.access)
            .unwrap_or_default();
        let permission = crate::RolePermission {
            role_id,
            access: held.union(access).normalised(),
        };
        if permission.access != held {
            tx.set_object_permission(object.id, &permission, self.caller().user_id())
                .await?;
            self.record_change(
                tx.as_mut(),
                context,
                crate::events::Change::PermissionsChanged(&object, role_id),
            )
            .await?;
        }
        tx.commit().await?;
        Ok(permission)
    }

    /// Starts checking an import without writing it (a migration's dry
    /// run): batches given to [`ImportCheck::check`] are imported in one
    /// transaction, so later batches may point at earlier ones, and that
    /// transaction is rolled back when the check is dropped. Only the
    /// kernel's migrator may check.
    pub async fn check_import(&self) -> Result<ImportCheck<'_>, ObjectError> {
        if !self.caller().is_migrator() {
            return Err(ObjectError::PermissionDenied);
        }
        Ok(ImportCheck {
            service: self,
            tx: self.begin().await?,
        })
    }

    /// Writes one record and returns its public id's sequence.
    #[allow(clippy::too_many_arguments)]
    async fn import_one(
        &self,
        tx: &mut dyn ObjectTx,
        object: &ObjectDefinition,
        position: usize,
        imported: ImportedRecord,
        context: MutationContext,
        mode: Mode,
        ids: &mut Vec<String>,
    ) -> Result<u64, ObjectError> {
        let at = |field: &str| format!("records/{position}/{field}");
        let imported_at = Utc::now();
        let invalid = |field: &str, code: &'static str, detail: &str| {
            ObjectError::invalid(at(field), code, detail.to_owned())
        };
        // The id is the object's, from the server's range: a device range
        // id would collide with ids devices assign (ADR 0031).
        let public = platform_id::PublicId::parse(&imported.public_id)
            .ok()
            .filter(|id| id.prefix() == object.key_prefix)
            .ok_or_else(|| {
                invalid(
                    "public_id",
                    "records.import_id_invalid",
                    "a public id of this object's key prefix",
                )
            })?;
        let sequence = public.sequence().ok_or_else(|| {
            invalid(
                "public_id",
                "records.import_id_invalid",
                "a server-assigned public id, not one a device assigned",
            )
        })?;
        if imported.id.is_nil() {
            return Err(invalid("id", "records.import_id_invalid", "a record id"));
        }
        if imported.version < 1 {
            return Err(invalid(
                "version",
                "records.import_version_invalid",
                "a version of 1 or more",
            ));
        }
        // A history entry's version is one the record has had.
        if let Some(index) = imported.history.iter().position(|entry| {
            entry
                .version
                .is_some_and(|version| !(1..=imported.version).contains(&version))
        }) {
            return Err(invalid(
                &format!("history/{index}/version"),
                "records.import_version_invalid",
                "a version from 1 to the record's",
            ));
        }
        if imported.updated_at < imported.created_at {
            return Err(invalid(
                "updated_at",
                "records.import_stamps_invalid",
                "updated no earlier than created",
            ));
        }
        let replacing = match mode {
            Mode::Insert => {
                if tx.record_by_id(imported.id).await?.is_some()
                    || tx.record_by_public_id(&imported.public_id).await?.is_some()
                {
                    return Err(ObjectError::Conflict(IMPORT_EXISTS));
                }
                None
            }
            Mode::Replace => {
                tx.lock_record(imported.id, true).await?;
                let existing = tx
                    .record_by_id(imported.id)
                    .await?
                    .filter(|existing| {
                        existing.object_id == object.id && existing.public_id == imported.public_id
                    })
                    .ok_or(ObjectError::Conflict(IMPORT_MISSING))?;
                Some(existing)
            }
        };
        // Values are checked as a write checks them; rules and automations,
        // which judge new edits, do not run.
        let country = crate::workspace_settings::workspace_country(tx).await?;
        let change =
            apply_imported_values(object, &imported.values, country).map_err(|issues| {
                ObjectError::Validation(
                    issues
                        .into_iter()
                        .map(|issue| {
                            ValidationIssue::new(at(&issue.field), issue.code, issue.detail)
                        })
                        .collect(),
                )
            })?;
        // The entry of the deletion it is in the bin by names who deleted it
        // (ADR 0056 §3); without one nobody is named.
        let deleted_by = imported.deleted_at.and_then(|deleted_at| {
            imported
                .history
                .iter()
                .filter(|entry| entry.kind == HistoryKind::Deleted)
                .filter(|entry| entry.changed_at >= deleted_at)
                .max_by_key(|entry| entry.changed_at)
                .and_then(|entry| entry.changed_by)
                // A catch-up without it keeps what an earlier one said.
                .or_else(|| {
                    replacing
                        .as_ref()
                        .filter(|existing| existing.deleted_at == Some(deleted_at))
                        .and_then(|existing| existing.deleted_by)
                })
        });
        let record = Record {
            id: imported.id,
            object_id: object.id,
            public_id: imported.public_id,
            name: change.name.ok_or(ObjectError::Invariant)?,
            // Notes the source does not carry are not cleared by a
            // replacement (ADR 0051 §4).
            notes: match change.notes {
                Some(notes) => notes,
                None => replacing
                    .as_ref()
                    .and_then(|existing| existing.notes.clone()),
            },
            owner_id: imported.owner_id,
            record_type_id: None,
            values: change.values,
            version: imported.version,
            created_at: imported.created_at,
            created_by: imported.created_by,
            updated_at: imported.updated_at,
            updated_by: imported.updated_by,
            // The stamps are the source's; the touch is the import's, so
            // the change log and `touched_after` see the record as new
            // (ADR 0024 §3), and it expires no earlier changes with it.
            touched_at: imported_at,
            archived_at: imported.archived_at,
            deleted_at: imported.deleted_at,
            deleted_by,
        };
        // A number an imported name carries is not given again (ADR 0045 E4).
        if let Some(number) = object
            .name_auto
            .as_ref()
            .and_then(|name_auto| name_auto.number(&record.name))
        {
            tx.raise_name_sequence(object.id, number).await?;
        }
        let references = imported_references(tx, object, &record, position).await?;
        let kind = match &replacing {
            None => {
                tx.insert_record(&record).await?;
                if record.deleted_at.is_some() {
                    ChangeKind::Deleted
                } else {
                    ChangeKind::Created
                }
            }
            Some(existing) => {
                if !tx.update_record(&record, existing.version).await? {
                    return Err(ObjectError::VersionConflict);
                }
                // An import brings no files, so those the record held wait
                // to be erased as after any other change (ADR 0055 §5).
                self.settle_files(
                    tx,
                    object,
                    &existing.values,
                    &record.values,
                    self.stamp_time(),
                )
                .await?;
                match (existing.deleted_at, record.deleted_at) {
                    (None, Some(_)) => ChangeKind::Deleted,
                    (Some(_), None) => ChangeKind::Undeleted,
                    _ => ChangeKind::Updated,
                }
            }
        };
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
        // The change log carries it to replicas and change feeds; a record
        // in the recycle bin arrives as deleted, so they leave it out.
        let mut fields: Vec<String> = record.values.keys().cloned().collect();
        fields.insert(0, "name".into());
        tx.append_change(&RecordChange {
            position: 0,
            record_id: record.id,
            object_id: object.id,
            public_id: record.public_id.clone(),
            kind,
            fields,
            changed_at: record.touched_at,
            changed_by: self.caller().actor(),
            correlation_id: Some(context.correlation_id),
        })
        .await?;
        // Each entry keeps its source id, or takes one here, so its
        // activity entry shares it and a catch-up skips both together.
        let mut imported_history = imported.history;
        for entry in &mut imported_history {
            entry.id.get_or_insert_with(Uuid::now_v7);
        }
        let activity: Vec<RecordActivity> = imported_history
            .iter()
            .filter(|entry| entry.field.is_none())
            .filter_map(|entry| {
                let version = entry.version?;
                Some(RecordActivity {
                    id: entry.id?,
                    record_id: record.id,
                    object_id: object.id,
                    kind: ActivityKind::of(entry.kind),
                    version,
                    changed_at: entry.changed_at,
                    changed_by: entry.changed_by,
                    correlation_id: Some(context.correlation_id),
                    source: Some(crate::MutationSource::system()),
                })
            })
            .collect();
        if !activity.is_empty() {
            tx.append_activity(&activity, None).await?;
        }
        let history: Vec<HistoryEntry> = imported_history
            .into_iter()
            .map(|entry| HistoryEntry {
                id: entry.id.unwrap_or_else(Uuid::now_v7),
                record_id: record.id,
                object_id: object.id,
                kind: entry.kind,
                field: entry.field,
                old_value: entry.old_value,
                new_value: entry.new_value,
                changed_at: entry.changed_at,
                changed_by: entry.changed_by,
                correlation_id: Some(context.correlation_id),
                source: Some(crate::MutationSource::system()),
                version: entry.version,
            })
            .collect();
        if !history.is_empty() {
            tx.append_history(&history).await?;
        }
        ids.push(record.public_id);
        Ok(sequence)
    }
}

/// Whether a batch writes new records or replaces ones imported earlier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Insert,
    Replace,
}

/// The object an import writes to, locked for it: active, which takes in
/// suspended and dormant objects (that is when a plugin's records move in),
/// and without master-detail or roll-up fields.
async fn import_target(
    tx: &mut dyn ObjectTx,
    api_name: &str,
) -> Result<ObjectDefinition, ObjectError> {
    tx.lock_metadata().await?;
    let object = tx
        .object_by_api_name(api_name)
        .await?
        .filter(|object| object.status == crate::DefinitionStatus::Active)
        .ok_or(ObjectError::NotFound)?;
    let guarded = object.fields.iter().any(|field| {
        matches!(
            field.field_type,
            FieldType::MasterDetail | FieldType::Rollup
        )
    });
    if guarded {
        return Err(ObjectError::Conflict(IMPORT_UNSUPPORTED));
    }
    tx.lock_object(object.id, true).await?;
    Ok(object)
}

/// A record an import check refused, with why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportRefusal {
    pub public_id: String,
    /// Each problem, with fields named `records/{position}/{field}` as an
    /// import names them, or one entry carrying the conflict's code.
    pub issues: Vec<ValidationIssue>,
}

/// An import checked without being written (see
/// [`ObjectService::check_import`]); dropping it rolls everything back.
pub struct ImportCheck<'a> {
    service: &'a ObjectService,
    tx: Box<dyn ObjectTx>,
}

impl ImportCheck<'_> {
    /// Adds a field as [`ObjectService::import_field`] would, inside the
    /// check: later batches are checked against it, and it is rolled back
    /// with the rest.
    pub async fn import_field(
        &mut self,
        api_name: &str,
        id: Uuid,
        input: CreateField,
    ) -> Result<FieldDefinition, ObjectError> {
        // A refused field leaves nothing behind, a store error included.
        self.tx.savepoint().await?;
        let outcome = self
            .service
            .import_field_in(
                self.tx.as_mut(),
                api_name,
                id,
                input,
                MutationContext::new(Uuid::now_v7()),
            )
            .await;
        self.settle(outcome.is_ok()).await?;
        outcome
    }

    async fn settle(&mut self, kept: bool) -> Result<(), ObjectError> {
        if kept {
            self.tx.release_savepoint().await
        } else {
            self.tx.rollback_to_savepoint().await
        }
    }

    /// Adds a validation rule as
    /// [`ObjectService::import_validation_rule`] would, inside the check.
    pub async fn import_validation_rule(
        &mut self,
        api_name: &str,
        input: crate::CreateValidationRule,
    ) -> Result<crate::ValidationRule, ObjectError> {
        self.tx.savepoint().await?;
        let outcome = self
            .service
            .import_rule_in(
                self.tx.as_mut(),
                api_name,
                input,
                MutationContext::new(Uuid::now_v7()),
            )
            .await;
        self.settle(outcome.is_ok()).await?;
        outcome
    }

    /// Imports `records` into the check's transaction as
    /// [`ObjectService::import_records`] would, and answers the records it
    /// would refuse. Unlike an import, a refused record does not stop the
    /// batch: its writes are undone and the others are still checked and
    /// kept for later batches. A store failure ends the check.
    pub async fn check(
        &mut self,
        api_name: &str,
        records: Vec<ImportedRecord>,
    ) -> Result<Vec<ImportRefusal>, ObjectError> {
        let object = import_target(self.tx.as_mut(), api_name).await?;
        let mut refused = Vec::new();
        let mut ids = Vec::new();
        let context = MutationContext::new(Uuid::now_v7());
        for (position, imported) in records.into_iter().enumerate() {
            let public_id = imported.public_id.clone();
            // A refused record may have written part of itself (a unique
            // value reserved before a later field collided): the savepoint
            // undoes it, so it neither blocks nor serves the records after.
            self.tx.savepoint().await?;
            let outcome = self
                .service
                .import_one(
                    self.tx.as_mut(),
                    &object,
                    position,
                    imported,
                    context,
                    Mode::Insert,
                    &mut ids,
                )
                .await;
            if outcome.is_ok() {
                self.tx.release_savepoint().await?;
            } else {
                self.tx.rollback_to_savepoint().await?;
            }
            let issues = match outcome {
                Ok(_) => continue,
                Err(ObjectError::Validation(issues)) | Err(ObjectError::Refused(_, issues)) => {
                    issues
                }
                Err(ObjectError::Conflict(code)) => vec![ValidationIssue::new(
                    format!("records/{position}"),
                    code,
                    "the record conflicts with one already there",
                )],
                Err(other) => return Err(other),
            };
            refused.push(ImportRefusal { public_id, issues });
        }
        Ok(refused)
    }
}

/// The records an imported record's lookups and related-to fields point
/// at: an existing record of an object the field allows, whatever its
/// state, as the source had it. Targets are imported first.
async fn imported_references(
    tx: &mut dyn ObjectTx,
    object: &ObjectDefinition,
    record: &Record,
    position: usize,
) -> Result<BTreeMap<Uuid, Uuid>, ObjectError> {
    let mut resolved = BTreeMap::new();
    let mut issues = Vec::new();
    for field in object
        .fields
        .iter()
        .filter(|field| field.is_active() && field.field_type.holds_reference())
    {
        let Some(public_id) = record.values.get(&field.api_name).and_then(Value::as_str) else {
            continue;
        };
        let allowed: BTreeSet<Uuid> = if field.field_type == FieldType::RelatedTo {
            field.reference_object_ids.iter().copied().collect()
        } else {
            field.reference_object_id.into_iter().collect()
        };
        match tx.record_by_public_id(public_id).await? {
            Some(target) if allowed.contains(&target.object_id) => {
                resolved.insert(field.id, target.id);
            }
            _ => issues.push(ValidationIssue::new(
                format!("records/{position}/{}", field.api_name),
                "records.import_reference_missing",
                "import the record this points to first",
            )),
        }
    }
    if issues.is_empty() {
        Ok(resolved)
    } else {
        Err(ObjectError::Validation(issues))
    }
}
