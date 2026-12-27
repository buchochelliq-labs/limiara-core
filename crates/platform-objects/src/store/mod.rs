//! The object engine storage port (ADR 0013, ADR 0015).
//!
//! The service owns validation, authorisation and evidence; a store only
//! persists. Each backend implements [`ObjectStore`] and passes the same
//! conformance suite.

use crate::query::plan::{AggregatePlan, Cell, RecordPlan};
use crate::record_files::{RecordFile, RefusedImage, FILES_UNAVAILABLE};
use crate::translations::{LabelBook, MetadataTranslation};
use crate::{
    AccessFlags, FieldDefinition, GranteeKind, HistoryEntry, ObjectDefinition, ObjectError, Record,
    RecordActivity, RecordChange, RecordIndex, RecordQuery, RecordShare, RolePermission,
    ShareAccess, ValidationRule,
};
use crate::{
    HeldConflictRow, RemoteVersion, ReplicaAppearance, ReplicaDirectory, ReplicaLease,
    SyncPositions,
};
use async_trait::async_trait;
use platform_audit::AuditEvent;
use platform_events::EventEnvelope;
use plugin_contract::languages::Language;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use uuid::Uuid;

pub mod postgres;
pub mod sqlite;

pub use postgres::PostgresObjectStore;
pub use sqlite::{SqliteObjectStore, SQLITE_MIGRATIONS};

/// A related-to field's allowlist as both backends read it: a JSON array
/// of `[object id, object API name]` pairs in order.
pub(crate) fn reference_objects(
    value: &serde_json::Value,
) -> Result<(Vec<Uuid>, Vec<String>), ObjectError> {
    let pairs: Vec<(String, String)> =
        serde_json::from_value(value.clone()).map_err(|_| ObjectError::Invariant)?;
    let mut ids = Vec::with_capacity(pairs.len());
    let mut names = Vec::with_capacity(pairs.len());
    for (id, name) in pairs {
        ids.push(Uuid::parse_str(&id).map_err(|_| ObjectError::Invariant)?);
        names.push(name);
    }
    Ok((ids, names))
}

/// Opens workspace units of work.
#[async_trait]
pub trait ObjectStore: Send + Sync {
    /// A write transaction for one workspace. Metadata, records, pivots,
    /// audit evidence and outbox events written through it commit together.
    async fn begin(&self, tenant_id: Uuid) -> Result<Box<dyn ObjectTx>, ObjectError>;
    /// A transaction for reads alone, which keeps no other writer waiting
    /// where the store can tell the two apart.
    async fn begin_read(&self, tenant_id: Uuid) -> Result<Box<dyn ObjectTx>, ObjectError> {
        self.begin(tenant_id).await
    }
}

/// One row of the workspace's recycle bin as the store reads it. No field
/// value is among it, so none can show (ADR 0056 §1).
#[derive(Debug, Clone, PartialEq)]
pub struct BinRecord {
    pub id: Uuid,
    pub object_id: Uuid,
    pub public_id: String,
    pub name: String,
    pub name_key: String,
    pub version: i64,
    pub owner_id: Option<Uuid>,
    pub deleted_at: chrono::DateTime<chrono::Utc>,
    pub deleted_by: Option<Uuid>,
    /// Whether the search finds it. The window's last row is read even when
    /// it does not, for the cursor.
    pub matches: bool,
    /// Whether visible rows follow the window read.
    pub more: bool,
    /// Its place in the window, from 1.
    pub place: i64,
}

/// A master of a record in the bin.
#[derive(Debug, Clone, PartialEq)]
pub struct BinMaster {
    pub record_id: Uuid,
    pub field_id: Uuid,
    pub object_id: Uuid,
    pub public_id: String,
    pub name: String,
    pub version: i64,
    pub owner_id: Option<Uuid>,
    pub deleted_at: Option<chrono::DateTime<chrono::Utc>>,
    pub share: Option<crate::ShareAccess>,
}

/// What ties a record in the recycle bin to one other, as its master or its
/// detail, or, with `other` empty and `hidden` set, what is said of the
/// record itself ([`ObjectTx::bin_ties`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BinTie {
    pub record: Uuid,
    /// The record it is tied to, when that one is in the bin too.
    pub other: Option<Uuid>,
    /// Whether an object out of service hides either of them.
    pub hidden: bool,
}

/// A record in the recycle bin and a master of it that is there too
/// ([`ObjectTx::bin_details`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BinDetail {
    pub detail: Uuid,
    pub master: Uuid,
    pub master_deleted_at: chrono::DateTime<chrono::Utc>,
}

/// A record in the bin, as far as emptying it asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BinEntry {
    pub id: Uuid,
    pub version: i64,
    /// Held there ([`ObjectTx::held_in_bin`]).
    pub kept: bool,
    /// Of an object in use, so it could be restored.
    pub active: bool,
    /// In the bin with its master, so without a row of its own.
    pub linked: bool,
}

/// One roll-up summary for one master record (ADR 0026).
#[derive(Debug, Clone, Copy)]
pub struct RollupQuery {
    pub relationship_id: Uuid,
    pub master_id: Uuid,
    pub function: crate::RollupFunction,
    /// The summarised field, and whether its index holds times.
    pub field: Option<(Uuid, bool)>,
}

/// One workspace transaction. Every method is scoped to the workspace the
/// transaction was opened for.
#[async_trait]
pub trait ObjectTx: Send {
    /// From now on, gives the labels of every definition it returns in
    /// `language` where the workspace has them (ADR 0042 §4), or as they
    /// are stored for `None`, which is how a transaction starts. While it
    /// speaks a language it refuses to write a definition.
    fn speak(&mut self, language: Option<Language>);

    /// The labels of the language it speaks, or `None` while it gives them
    /// as they are stored.
    async fn label_book(&mut self) -> Result<Option<Arc<LabelBook>>, ObjectError>;

    /// The translations of plugins' labels the workspace has: `plugin_id`'s,
    /// or every plugin's.
    async fn plugin_translations(
        &mut self,
        plugin_id: Option<&str>,
    ) -> Result<Vec<MetadataTranslation>, ObjectError>;
    /// Replaces the translations of `plugin_id`'s labels, or of every
    /// plugin's, with `rows`.
    async fn replace_plugin_translations(
        &mut self,
        plugin_id: Option<&str>,
        rows: &[MetadataTranslation],
    ) -> Result<(), ObjectError>;

    /// Serialises metadata changes in the workspace for the rest of the
    /// transaction (key prefix allocation, limits), and gives definitions
    /// in their source language from then on, since what changes them must
    /// start from what is stored.
    async fn lock_metadata(&mut self) -> Result<(), ObjectError>;

    /// Active objects, without fields.
    async fn list_objects(&mut self) -> Result<Vec<ObjectDefinition>, ObjectError>;
    /// An active object with its active fields.
    async fn object_by_api_name(
        &mut self,
        api_name: &str,
    ) -> Result<Option<ObjectDefinition>, ObjectError>;
    /// Any object by id, with its active fields.
    async fn object_by_id(&mut self, id: Uuid) -> Result<Option<ObjectDefinition>, ObjectError>;
    /// Every key prefix used by any object, deleted ones included.
    async fn key_prefixes(&mut self) -> Result<Vec<String>, ObjectError>;
    /// The objects a plugin owns that are not deleted, suspended or not,
    /// without fields, by API name (ADR 0033 §2).
    async fn objects_owned_by(
        &mut self,
        plugin_id: &str,
    ) -> Result<Vec<ObjectDefinition>, ObjectError>;
    /// Active reference fields on any object that point to `object_id`:
    /// lookups and master-detail fields to it, and related-to fields whose
    /// allowlist names it.
    async fn fields_referencing_object(
        &mut self,
        object_id: Uuid,
    ) -> Result<Vec<FieldDefinition>, ObjectError>;
    /// Active related-to fields holding a value that points to a record of
    /// `object_id`, whether or not their allowlist still names it: values
    /// outlive their object's removal from the allowlist (ADR 0033 §1).
    async fn related_to_fields_holding(
        &mut self,
        object_id: Uuid,
    ) -> Result<Vec<FieldDefinition>, ObjectError>;
    /// Inserts a definition; a duplicate API name is
    /// `Conflict("objects.duplicate_api_name")`.
    async fn insert_object(&mut self, object: &ObjectDefinition) -> Result<(), ObjectError>;
    /// Writes a definition if it is still at `expected_version`.
    async fn update_object(
        &mut self,
        object: &ObjectDefinition,
        expected_version: i64,
    ) -> Result<bool, ObjectError>;
    async fn insert_field(&mut self, field: &FieldDefinition) -> Result<(), ObjectError>;
    async fn update_field(
        &mut self,
        field: &FieldDefinition,
        expected_version: i64,
    ) -> Result<bool, ObjectError>;
    /// Removes every pivot row of a field.
    async fn drop_field_index(&mut self, field_id: Uuid) -> Result<(), ObjectError>;

    /// Object grants for these roles, combined per object.
    async fn grants(
        &mut self,
        role_ids: &[Uuid],
    ) -> Result<BTreeMap<Uuid, AccessFlags>, ObjectError>;
    async fn object_permissions(
        &mut self,
        object_id: Uuid,
    ) -> Result<Vec<RolePermission>, ObjectError>;
    /// Replaces one role's grant on an object; no access removes the row.
    async fn set_object_permission(
        &mut self,
        object_id: Uuid,
        permission: &RolePermission,
        actor: Uuid,
    ) -> Result<(), ObjectError>;

    /// The next public-ID sequence number for an object's records.
    async fn next_record_sequence(&mut self, object_id: Uuid) -> Result<u64, ObjectError>;
    /// The next number for an object's auto-numbered names (ADR 0045 E4),
    /// counted apart from the public-id sequence, which device-made and
    /// imported records pass by.
    async fn next_name_sequence(&mut self, object_id: Uuid) -> Result<u64, ObjectError>;
    /// Raises the object's name sequence to at least `at_least`, so a
    /// number an imported name carries is not given again. Never lowers it.
    async fn raise_name_sequence(
        &mut self,
        object_id: Uuid,
        at_least: u64,
    ) -> Result<(), ObjectError>;
    /// Raises the object's record sequence to at least `at_least`, so the
    /// next server-assigned public id follows every imported one (ADR 0035
    /// G4). It never lowers it, and returns the sequence it ends at.
    async fn raise_record_sequence(
        &mut self,
        object_id: Uuid,
        at_least: u64,
    ) -> Result<u64, ObjectError>;
    async fn insert_record(&mut self, record: &Record) -> Result<(), ObjectError>;
    /// Writes a record if it is still at `expected_version`.
    async fn update_record(
        &mut self,
        record: &Record,
        expected_version: i64,
    ) -> Result<bool, ObjectError>;
    /// A record of one object by public ID, deleted ones included.
    async fn record(
        &mut self,
        object_id: Uuid,
        public_id: &str,
    ) -> Result<Option<Record>, ObjectError>;
    /// A record of any object by public ID, deleted ones included.
    async fn record_by_public_id(&mut self, public_id: &str)
        -> Result<Option<Record>, ObjectError>;
    async fn record_by_id(&mut self, id: Uuid) -> Result<Option<Record>, ObjectError>;
    /// Replaces a record's pivot rows. A unique value another record holds is
    /// `Conflict("records.duplicate_value")`.
    async fn replace_index(
        &mut self,
        record_id: Uuid,
        index: &RecordIndex,
    ) -> Result<(), ObjectError>;
    /// `(field id, record id)` for records outside the recycle bin whose
    /// lookups point to `target_id`.
    async fn referencing(&mut self, target_id: Uuid) -> Result<Vec<(Uuid, Uuid)>, ObjectError>;
    /// Up to `limit` records outside the recycle bin whose reference
    /// `field_id` points to `target_id`, in id order after `after`, for
    /// counting those a condition holds for (`RELATEDCOUNT` in validation
    /// rules) a page at a time, in one read each.
    async fn referencing_through(
        &mut self,
        target_id: Uuid,
        field_id: Uuid,
        after: Option<Uuid>,
        limit: i64,
    ) -> Result<Vec<Record>, ObjectError>;
    /// Ids of records outside the recycle bin whose reference `field_id`
    /// points to a record of `object_id`, for clearing a related-to field
    /// when an object it allows is deleted (ADR 0033 §1).
    async fn referencing_object_records(
        &mut self,
        field_id: Uuid,
        object_id: Uuid,
    ) -> Result<Vec<Uuid>, ObjectError>;
    /// One page of an object's records, fetching one more than the limit so
    /// the service knows whether another page follows.
    async fn list_records(
        &mut self,
        object_id: Uuid,
        query: &RecordQuery,
    ) -> Result<Vec<Record>, ObjectError>;
    /// Manual shares of one record (ADR 0016).
    async fn record_shares(&mut self, record_id: Uuid) -> Result<Vec<RecordShare>, ObjectError>;
    /// The strongest share on a record held by `user_id` or one of
    /// `role_ids`.
    async fn share_access(
        &mut self,
        record_id: Uuid,
        user_id: Uuid,
        role_ids: &[Uuid],
    ) -> Result<Option<ShareAccess>, ObjectError>;
    /// Adds a share or changes the access of an existing one.
    async fn put_share(&mut self, record_id: Uuid, share: &RecordShare) -> Result<(), ObjectError>;
    /// Removes one share; `false` when there was none.
    async fn delete_share(
        &mut self,
        record_id: Uuid,
        grantee_kind: GranteeKind,
        grantee_id: Uuid,
    ) -> Result<bool, ObjectError>;
    /// Removes every manual share of a record, returning how many there were.
    async fn delete_shares(&mut self, record_id: Uuid) -> Result<u64, ObjectError>;
    /// Appends history entries (ADR 0017); history is never changed.
    async fn append_history(&mut self, entries: &[HistoryEntry]) -> Result<(), ObjectError>;
    /// The fields a record's history says changed after version `after`, in
    /// order of their names. Entries that do not say their version are not
    /// among them.
    async fn fields_changed_after(
        &mut self,
        record_id: Uuid,
        after: i64,
    ) -> Result<Vec<String>, ObjectError>;
    /// A record's history, newest first, strictly before `before`, fetching
    /// one more than `limit` so the service knows whether more follow.
    async fn record_history(
        &mut self,
        record_id: Uuid,
        before: Option<(chrono::DateTime<chrono::Utc>, Uuid)>,
        limit: u16,
    ) -> Result<Vec<HistoryEntry>, ObjectError>;
    /// Appends activity entries, one per write; activity is never changed.
    /// `unrecorded` names the fields the write changed that its history does
    /// not tell of, `None` when that is not known.
    async fn append_activity(
        &mut self,
        entries: &[RecordActivity],
        unrecorded: Option<&[String]>,
    ) -> Result<(), ObjectError>;
    /// The fields changed after version `after` by a write whose history
    /// does not tell of it; `None` when a write does not say.
    async fn unrecorded_after(
        &mut self,
        record_id: Uuid,
        after: i64,
    ) -> Result<Option<BTreeSet<String>>, ObjectError>;
    /// A record's activity, newest version first, strictly before
    /// `before` (version, id), fetching one more than `limit`.
    async fn record_activity(
        &mut self,
        record_id: Uuid,
        before: Option<(i64, Uuid)>,
        limit: u16,
    ) -> Result<Vec<RecordActivity>, ObjectError>;
    /// Appends to the change log at the workspace's next position, holding
    /// the workspace's counter until commit so positions follow commit order
    /// (ADR 0018). `change.position` is ignored; the assigned one is returned.
    async fn append_change(&mut self, change: &RecordChange) -> Result<i64, ObjectError>;
    /// Up to `limit` changes after `after`, oldest first.
    async fn changes(&mut self, after: i64, limit: u16) -> Result<Vec<RecordChange>, ObjectError>;
    /// `(head, expired_through)`: the newest position, and the position up to
    /// which changes have expired.
    async fn change_bounds(&mut self) -> Result<(i64, i64), ObjectError>;
    /// Increments and returns the workspace metadata version (ADR 0024 §3),
    /// holding the workspace's counter until commit like `append_change`.
    async fn bump_metadata_version(&mut self) -> Result<i64, ObjectError>;
    /// The workspace metadata version; 0 before any definition exists.
    async fn metadata_version(&mut self) -> Result<i64, ObjectError>;
    /// Removes changes made before `before` and records how far the log has
    /// expired.
    async fn expire_changes(
        &mut self,
        before: chrono::DateTime<chrono::Utc>,
    ) -> Result<u64, ObjectError>;
    /// Records matching a query plan, in its order (ADR 0019).
    async fn query_records(&mut self, plan: &RecordPlan) -> Result<Vec<Record>, ObjectError>;
    /// The rows of an aggregate plan, one cell per output, groups first.
    async fn query_aggregate(
        &mut self,
        plan: &AggregatePlan,
    ) -> Result<Vec<Vec<Cell>>, ObjectError>;
    /// Records matching a global search with their scores, best first
    /// (ADR 0020).
    async fn search(
        &mut self,
        plan: &crate::search::SearchPlan,
    ) -> Result<Vec<(Record, i64)>, ObjectError>;
    /// An object's validation rules, by name (ADR 0021).
    async fn validation_rules(
        &mut self,
        object_id: Uuid,
    ) -> Result<Vec<ValidationRule>, ObjectError>;
    /// Every validation rule in the workspace, for dependency checks.
    async fn all_validation_rules(&mut self) -> Result<Vec<ValidationRule>, ObjectError>;
    /// Inserts a rule; a duplicate name on the object is
    /// `Conflict("rules.duplicate_name")`.
    async fn insert_validation_rule(&mut self, rule: &ValidationRule) -> Result<(), ObjectError>;
    /// Writes a rule if it is still at `expected_version`.
    async fn update_validation_rule(
        &mut self,
        rule: &ValidationRule,
        expected_version: i64,
    ) -> Result<bool, ObjectError>;
    /// Removes a rule if it is still at `expected_version`.
    async fn delete_validation_rule(
        &mut self,
        rule_id: Uuid,
        expected_version: i64,
    ) -> Result<bool, ObjectError>;
    /// An object's quick actions, by position then name (ADR 0032).
    async fn quick_actions(
        &mut self,
        object_id: Uuid,
    ) -> Result<Vec<crate::QuickAction>, ObjectError>;
    /// The create actions of any object whose child object is
    /// `target_object_id`, for cascades.
    async fn quick_actions_targeting(
        &mut self,
        target_object_id: Uuid,
    ) -> Result<Vec<crate::QuickAction>, ObjectError>;
    /// Inserts an action; a duplicate name on the object is
    /// `Conflict("quick_actions.duplicate_name")`.
    async fn insert_quick_action(&mut self, action: &crate::QuickAction)
        -> Result<(), ObjectError>;
    /// Writes an action's label, position, fields and presets if it is
    /// still at `expected_version`.
    async fn update_quick_action(
        &mut self,
        action: &crate::QuickAction,
        expected_version: i64,
    ) -> Result<bool, ObjectError>;
    /// The workspace's record draft settings (ADR 0036 §9); `None` until an
    /// administrator first changes them.
    async fn draft_settings(&mut self) -> Result<Option<crate::DraftSettings>, ObjectError>;
    /// Writes the draft settings if they are still at `expected_version`,
    /// where 0 means no row exists yet.
    async fn put_draft_settings(
        &mut self,
        settings: &crate::DraftSettings,
        expected_version: i64,
    ) -> Result<bool, ObjectError>;
    /// The workspace's settings (ADR 0045 E2); `None` until an
    /// administrator first changes them.
    async fn workspace_settings(&mut self)
        -> Result<Option<crate::WorkspaceSettings>, ObjectError>;
    /// Writes the workspace settings if they are still at
    /// `expected_version`, where 0 means no row exists yet.
    async fn put_workspace_settings(
        &mut self,
        settings: &crate::WorkspaceSettings,
        expected_version: i64,
    ) -> Result<bool, ObjectError>;
    /// Removes an action if it is still at `expected_version`.
    async fn delete_quick_action(
        &mut self,
        action_id: Uuid,
        expected_version: i64,
    ) -> Result<bool, ObjectError>;
    /// The workspace's assistant switch (ADR 0034 §4); `None` before it
    /// was ever set.
    async fn assistant_settings(&mut self)
        -> Result<Option<crate::AssistantSettings>, ObjectError>;
    /// Writes the switch if it is still at `expected_version`, inserting it
    /// when that is 0; false otherwise.
    async fn put_assistant_settings(
        &mut self,
        settings: &crate::AssistantSettings,
        expected_version: i64,
    ) -> Result<bool, ObjectError>;
    /// Every object's stored assistant policy, deleted objects' included.
    async fn assistant_policies(
        &mut self,
    ) -> Result<Vec<crate::StoredAssistantPolicy>, ObjectError>;
    /// Writes an object's policy if it is still at `expected_version`,
    /// inserting it when that is 0; false otherwise.
    async fn put_assistant_policy(
        &mut self,
        policy: &crate::StoredAssistantPolicy,
        expected_version: i64,
    ) -> Result<bool, ObjectError>;
    /// The related actions a plugin object declares, by field then name
    /// (ADR 0033 §3).
    async fn related_actions(
        &mut self,
        object_id: Uuid,
    ) -> Result<Vec<crate::RelatedAction>, ObjectError>;
    /// Inserts a related action, or replaces the one with its id.
    async fn put_related_action(
        &mut self,
        action: &crate::RelatedAction,
    ) -> Result<(), ObjectError>;
    async fn delete_related_action(&mut self, id: Uuid) -> Result<(), ObjectError>;
    /// Every timeline source the workspace keeps, suspended objects' too,
    /// by object id (ADR 0033 §4).
    async fn timeline_sources(&mut self) -> Result<Vec<crate::TimelineSource>, ObjectError>;
    /// Inserts an object's timeline source, or replaces it.
    async fn put_timeline_source(
        &mut self,
        source: &crate::TimelineSource,
    ) -> Result<(), ObjectError>;
    /// Removes an object's timeline source, if it has one.
    async fn delete_timeline_source(&mut self, object_id: Uuid) -> Result<(), ObjectError>;
    /// An object's automations, by name (ADR 0022).
    async fn automations(&mut self, object_id: Uuid)
        -> Result<Vec<crate::Automation>, ObjectError>;
    /// Every automation in the workspace, for dependency checks.
    async fn all_automations(&mut self) -> Result<Vec<crate::Automation>, ObjectError>;
    /// Inserts an automation; a duplicate name on the object is
    /// `Conflict("automations.duplicate_name")`.
    async fn insert_automation(
        &mut self,
        automation: &crate::Automation,
    ) -> Result<(), ObjectError>;
    /// Writes an automation if it is still at `expected_version`.
    async fn update_automation(
        &mut self,
        automation: &crate::Automation,
        expected_version: i64,
    ) -> Result<bool, ObjectError>;
    /// Removes an automation if it is still at `expected_version`.
    async fn delete_automation(
        &mut self,
        automation_id: Uuid,
        expected_version: i64,
    ) -> Result<bool, ObjectError>;
    /// Queues a background or scheduled job (ADR 0022 §6). A scheduled job
    /// moves the pending job of its automation and record, if there is one.
    async fn enqueue_job(&mut self, job: &crate::AutomationJob) -> Result<(), ObjectError>;
    /// Cancels the pending scheduled job of an automation and record.
    async fn cancel_scheduled_job(
        &mut self,
        automation_id: Uuid,
        record_id: Uuid,
        at: chrono::DateTime<chrono::Utc>,
    ) -> Result<u64, ObjectError>;
    async fn job(&mut self, job_id: Uuid) -> Result<Option<crate::AutomationJob>, ObjectError>;
    /// Claims a due job, or one whose claim lapsed: it becomes `running`
    /// until `locked_until`, with one more attempt. `None` when it is not
    /// due or someone else holds it.
    async fn claim_job(
        &mut self,
        job_id: Uuid,
        now: chrono::DateTime<chrono::Utc>,
        locked_until: chrono::DateTime<chrono::Utc>,
    ) -> Result<Option<crate::AutomationJob>, ObjectError>;
    /// Writes a job's state if it is still `from` and, for a running job,
    /// still under the claim that set its `attempts`; false otherwise, so a
    /// stale transition or a lapsed claim never overwrites a newer one.
    async fn update_job(
        &mut self,
        job: &crate::AutomationJob,
        from: crate::JobStatus,
    ) -> Result<bool, ObjectError>;
    /// An automation's jobs, newest first.
    async fn automation_jobs(
        &mut self,
        automation_id: Uuid,
        limit: u32,
    ) -> Result<Vec<crate::AutomationJob>, ObjectError>;
    /// Ids of the workspace's jobs that are due at `now`.
    async fn due_jobs(
        &mut self,
        now: chrono::DateTime<chrono::Utc>,
        limit: u32,
    ) -> Result<Vec<Uuid>, ObjectError>;
    /// Stores a bulk job and its rows (ADR 0023 §2).
    async fn insert_bulk_job(
        &mut self,
        job: &crate::BulkJob,
        rows: &[crate::BulkRow],
    ) -> Result<(), ObjectError>;
    async fn bulk_job(&mut self, job_id: Uuid) -> Result<Option<crate::BulkJob>, ObjectError>;
    /// Claims a queued bulk job, or one whose claim lapsed, until
    /// `locked_until`. `None` when it has no work or someone holds it.
    async fn claim_bulk_job(
        &mut self,
        job_id: Uuid,
        now: chrono::DateTime<chrono::Utc>,
        locked_until: chrono::DateTime<chrono::Utc>,
    ) -> Result<Option<crate::BulkJob>, ObjectError>;
    /// Writes a bulk job's status, lock and times, and recounts its rows.
    /// Only a queued or running job can be aborted, and only a running one
    /// can be requeued or completed; false when the job was in any other
    /// state, so a stale transition never overwrites a newer one.
    async fn update_bulk_job(&mut self, job: &crate::BulkJob) -> Result<bool, ObjectError>;
    /// A job's rows in order, after `after` when given, with `status` when
    /// given.
    async fn bulk_rows(
        &mut self,
        job_id: Uuid,
        status: Option<crate::BulkRowStatus>,
        after: Option<i32>,
        limit: u32,
    ) -> Result<Vec<crate::BulkRow>, ObjectError>;
    /// Writes a row's result if it is still pending; false otherwise.
    async fn finish_bulk_row(&mut self, row: &crate::BulkRow) -> Result<bool, ObjectError>;
    /// Ids of the workspace's bulk jobs that have work to do at `now`, least
    /// recently touched first, so a job handed back after a batch waits its turn.
    async fn due_bulk_jobs(
        &mut self,
        now: chrono::DateTime<chrono::Utc>,
        limit: u32,
    ) -> Result<Vec<Uuid>, ObjectError>;
    /// Records automation runs (ADR 0022 §5).
    async fn insert_automation_runs(
        &mut self,
        runs: &[crate::AutomationRun],
    ) -> Result<(), ObjectError>;
    /// An automation's runs, newest first, from before `before` when given.
    async fn automation_runs(
        &mut self,
        automation_id: Uuid,
        before: Option<(chrono::DateTime<chrono::Utc>, Uuid)>,
        limit: u32,
    ) -> Result<Vec<crate::AutomationRun>, ObjectError>;
    /// Removes runs older than `before`.
    async fn expire_automation_runs(
        &mut self,
        before: chrono::DateTime<chrono::Utc>,
    ) -> Result<u64, ObjectError>;
    /// Every record id of an object, for reindexing after a field change.
    async fn record_ids(&mut self, object_id: Uuid) -> Result<Vec<Uuid>, ObjectError>;
    /// Locks an object's definition row until the transaction ends:
    /// shared while inserting its records, exclusive while adding a
    /// master-detail field, so neither misses the other (ADR 0025).
    async fn lock_object(&mut self, object_id: Uuid, exclusive: bool) -> Result<(), ObjectError>;
    /// Locks a record's row until the transaction ends: shared while a new
    /// detail points to it, exclusive while it is deleted (ADR 0025).
    async fn lock_record(&mut self, record_id: Uuid, exclusive: bool) -> Result<(), ObjectError>;
    /// Serialises changes to one hierarchy lookup's values until the
    /// transaction ends, so two changes cannot make a cycle between them
    /// (ADR 0045 E3).
    async fn lock_hierarchy(&mut self, field_id: Uuid) -> Result<(), ObjectError>;
    /// How many levels of records hang below `record_id` through the
    /// hierarchy lookup `field_id`, recycle bin included, counting at most
    /// `limit` levels.
    async fn hierarchy_height(
        &mut self,
        field_id: Uuid,
        record_id: Uuid,
        limit: usize,
    ) -> Result<usize, ObjectError>;
    /// The number of active master-detail and roll-up summary fields on an
    /// object: the fields a record insert must not miss (ADR 0025, 0026).
    async fn guarded_field_count(&mut self, object_id: Uuid) -> Result<usize, ObjectError>;
    /// The value a roll-up summary has for one master (ADR 0026): over the
    /// master's details outside the recycle bin, from the summarised
    /// field's index rows. `None` when a minimum or maximum has no value.
    async fn rollup_value(
        &mut self,
        query: &RollupQuery,
    ) -> Result<Option<crate::IndexValue>, ObjectError>;
    /// Every saved report of the workspace (ADR 0027).
    async fn reports(&mut self) -> Result<Vec<crate::Report>, ObjectError>;
    async fn report(&mut self, id: Uuid) -> Result<Option<crate::Report>, ObjectError>;
    async fn insert_report(&mut self, report: &crate::Report) -> Result<(), ObjectError>;
    /// Writes a report if it is still at `expected_version`.
    async fn update_report(
        &mut self,
        report: &crate::Report,
        expected_version: i64,
    ) -> Result<bool, ObjectError>;
    /// Removes a report if it is still at `expected_version`.
    async fn delete_report(&mut self, id: Uuid, expected_version: i64)
        -> Result<bool, ObjectError>;
    /// Suspends or resumes every report a plugin declared (ADR 0037 §5).
    async fn set_plugin_reports_suspended(
        &mut self,
        plugin_id: &str,
        suspended: bool,
    ) -> Result<(), ObjectError>;
    /// Whether the workspace deleted a plugin's report, so the plugin never
    /// adds it again.
    async fn plugin_report_removed(
        &mut self,
        plugin_id: &str,
        report: &str,
    ) -> Result<bool, ObjectError>;
    /// Remembers that the workspace deleted a plugin's report.
    async fn remove_plugin_report(
        &mut self,
        plugin_id: &str,
        report: &str,
        at: chrono::DateTime<chrono::Utc>,
    ) -> Result<(), ObjectError>;
    /// The reports administrators added to apps' Today homes (ADR 0041
    /// §5), by app and then position.
    async fn app_report_cards(&mut self) -> Result<Vec<crate::AppReportCard>, ObjectError>;
    /// Adds a report to an app's Today; one already there is
    /// `Conflict("apps.card_exists")`.
    async fn insert_app_report_card(
        &mut self,
        card: &crate::AppReportCard,
    ) -> Result<(), ObjectError>;
    /// Takes a report off an app's Today; whether it was there.
    async fn delete_app_report_card(
        &mut self,
        app_id: &str,
        report_id: Uuid,
    ) -> Result<bool, ObjectError>;
    /// Takes a deleted report off every app's Today.
    async fn delete_report_cards(&mut self, report_id: Uuid) -> Result<(), ObjectError>;
    /// A member's own arrangement of an app's Today (ADR 0048 §5), if
    /// they keep one.
    async fn dashboard_layout(
        &mut self,
        user_id: Uuid,
        app_id: &str,
    ) -> Result<Option<crate::DashboardLayout>, ObjectError>;
    /// Keeps a member's arrangement of an app's Today, replacing theirs.
    async fn put_dashboard_layout(
        &mut self,
        user_id: Uuid,
        layout: &crate::DashboardLayout,
    ) -> Result<(), ObjectError>;
    /// Forgets a member's arrangement of an app's Today; whether there was
    /// one.
    async fn delete_dashboard_layout(
        &mut self,
        user_id: Uuid,
        app_id: &str,
    ) -> Result<bool, ObjectError>;
    /// A member's own widgets (ADR 0048 §5), oldest first: on one app, or
    /// on every app when `app_id` is `None`.
    async fn personal_widgets(
        &mut self,
        user_id: Uuid,
        app_id: Option<&str>,
    ) -> Result<Vec<crate::PersonalWidget>, ObjectError>;
    /// One of a member's own widgets, if it is theirs.
    async fn personal_widget(
        &mut self,
        user_id: Uuid,
        id: Uuid,
    ) -> Result<Option<crate::PersonalWidget>, ObjectError>;
    /// Keeps a new widget of a member's.
    async fn insert_personal_widget(
        &mut self,
        user_id: Uuid,
        widget: &crate::PersonalWidget,
    ) -> Result<(), ObjectError>;
    /// Replaces one of a member's widgets; whether it was theirs.
    async fn update_personal_widget(
        &mut self,
        user_id: Uuid,
        widget: &crate::PersonalWidget,
    ) -> Result<bool, ObjectError>;
    /// Deletes one of a member's widgets; whether it was theirs.
    async fn delete_personal_widget(
        &mut self,
        user_id: Uuid,
        id: Uuid,
    ) -> Result<bool, ObjectError>;
    /// The object serving a record resource (ADR 0035 G6), if any.
    async fn object_by_resource(
        &mut self,
        resource: &str,
    ) -> Result<Option<ObjectDefinition>, ObjectError>;
    /// A field out of service with its plugin (ADR 0035 G6), by API name.
    async fn suspended_field(
        &mut self,
        object_id: Uuid,
        api_name: &str,
    ) -> Result<Option<FieldDefinition>, ObjectError>;
    /// An object's deleted fields, whose names stay taken: a replica
    /// brings one back when the server describes it to the member again.
    async fn retired_fields(
        &mut self,
        object_id: Uuid,
    ) -> Result<Vec<FieldDefinition>, ObjectError>;
    /// Removes what a replica holds of one field's values (ADR 0024 §4):
    /// from the object's records, their merge bases, held conflicts,
    /// queued changes (the values and the field's name), history entries, the
    /// lists of what history did not record,
    /// cleared lookups, the ids its lookups waited for and the form and
    /// kept drafts of the object. Index
    /// rows go with `drop_field_index`. The unsent changes that go with it
    /// (merge bases, and drafts that held a value of it) are added to the
    /// `dropped` count of the member's notices: `member` for the bases,
    /// each draft's own member for the drafts.
    async fn scrub_field_values(
        &mut self,
        object: &ObjectDefinition,
        field: &FieldDefinition,
        member: Uuid,
    ) -> Result<(), ObjectError>;
    /// The records of an object a replica holds unsent changes of: those
    /// with a merge base, and those made on the device that have not
    /// reached the server and are not deleted.
    async fn unsent_edit_records(&mut self, object_id: Uuid) -> Result<Vec<Uuid>, ObjectError>;
    /// Takes one field out of a record's unsent changes (ADR 0024 §3): its
    /// merge base, what its queued changes wrote of it and its name in
    /// them, so the field is neither sent nor merged as the member's. The
    /// record's value is the caller's to put back.
    async fn forget_field_edit(&mut self, record_id: Uuid, field: &str) -> Result<(), ObjectError>;
    /// Whether the replica has removed the values of the fields it retired
    /// before retiring removed them.
    async fn retired_fields_scrubbed(&mut self) -> Result<bool, ObjectError>;
    /// Records that it has, so that pass runs once.
    async fn set_retired_fields_scrubbed(&mut self) -> Result<(), ObjectError>;
    /// Takes every field `plugin_id` added to another plugin's objects out
    /// of service or back into it (ADR 0035 G6), and returns the objects
    /// whose fields changed.
    async fn set_extension_fields_suspended(
        &mut self,
        plugin_id: &str,
        suspended: bool,
    ) -> Result<Vec<Uuid>, ObjectError>;
    /// Replaces a plugin's extension declarations (ADR 0035 G6), keeping
    /// whether it is in service.
    async fn put_plugin_extensions(
        &mut self,
        plugin_id: &str,
        declarations: &serde_json::Value,
    ) -> Result<(), ObjectError>;
    /// Records whether a plugin with extension declarations is in service.
    async fn set_plugin_extensions_suspended(
        &mut self,
        plugin_id: &str,
        suspended: bool,
    ) -> Result<(), ObjectError>;
    /// Every plugin's extension declarations in the workspace, with whether
    /// the plugin is suspended.
    async fn plugin_extensions(
        &mut self,
    ) -> Result<Vec<(String, serde_json::Value, bool)>, ObjectError>;
    /// Brings a field's waiting allowlist entries (ADR 0035 G18) in line
    /// with `names`: adds the missing ones and drops waiting ones no longer
    /// named. Entries already offered stay, so they are never offered again.
    async fn put_allowlist_offers(
        &mut self,
        field_id: Uuid,
        names: &[String],
    ) -> Result<(), ObjectError>;
    /// Every allowlist entry still waiting, as `(field id, object API name)`.
    async fn pending_allowlist_offers(&mut self) -> Result<Vec<(Uuid, Uuid, String)>, ObjectError>;
    /// Records that an entry joined its field's allowlist.
    async fn mark_allowlist_offered(
        &mut self,
        field_id: Uuid,
        object: &str,
        at: chrono::DateTime<chrono::Utc>,
    ) -> Result<(), ObjectError>;
    /// Whether the object has any record, the recycle bin included.
    async fn has_records(&mut self, object_id: Uuid) -> Result<bool, ObjectError>;
    /// `(detail object, master object)` for every active master-detail
    /// field (ADR 0025).
    async fn master_links(&mut self) -> Result<Vec<(Uuid, Uuid)>, ObjectError>;
    /// Marks a record as deleted along with `root`, the master whose
    /// deletion took it to the recycle bin, or clears the mark.
    async fn set_deleted_with(
        &mut self,
        record_id: Uuid,
        root: Option<Uuid>,
    ) -> Result<(), ObjectError>;
    /// Records in the recycle bin because `root` was deleted.
    async fn deleted_with(&mut self, root: Uuid) -> Result<Vec<Uuid>, ObjectError>;
    /// Whether the object's stored formula values have been built since
    /// values were first stored (ADR 0021 §6).
    async fn formulas_indexed(&mut self, object_id: Uuid) -> Result<bool, ObjectError>;
    /// Records that the object's index, stored formula values included, was
    /// just rebuilt.
    async fn mark_formulas_indexed(&mut self, object_id: Uuid) -> Result<(), ObjectError>;

    /// Records in the recycle bin since before `before`, with when they went
    /// there, oldest deletion first (ADR 0035 G2), from the one after
    /// `after`. Those the purge must leave alone
    /// ([`Self::held_in_bin`]) are among them.
    async fn purge_candidates(
        &mut self,
        before: chrono::DateTime<chrono::Utc>,
        after: Option<(chrono::DateTime<chrono::Utc>, Uuid)>,
        limit: u32,
    ) -> Result<Vec<(Uuid, chrono::DateTime<chrono::Utc>)>, ObjectError>;
    /// Whether any object is out of service, as while its plugin is turned
    /// off; when none is, nothing in the bin is held.
    async fn hides_objects(&mut self) -> Result<bool, ObjectError>;
    /// The records in the recycle bin that the purge leaves alone because a
    /// turned-off plugin hides them or something they are tied to (ADR 0055
    /// §5): records of an object out of service, their masters and details,
    /// and every record in the bin tied to one of those in turn, as a
    /// junction record ties its two masters. A detail comes back only with
    /// its master, and a master is restored with its details, so none goes
    /// without the others.
    async fn held_in_bin(&mut self) -> Result<BTreeSet<Uuid>, ObjectError>;
    /// The masters and details of these records in the bin, as far as they
    /// matter to [`Self::held_in_bin`]: those also in the bin, and those
    /// hidden.
    async fn bin_ties(&mut self, ids: &[Uuid]) -> Result<Vec<BinTie>, ObjectError>;
    /// The pairs of a detail and its master, both in the bin, of which
    /// either is one of `ids`.
    async fn bin_details(&mut self, ids: &[Uuid]) -> Result<Vec<BinDetail>, ObjectError>;
    /// Every record that went to the bin before `before`, in no order.
    async fn bin_contents(
        &mut self,
        before: chrono::DateTime<chrono::Utc>,
    ) -> Result<Vec<BinEntry>, ObjectError>;
    /// The rows of the workspace's one recycle bin a plan asks for (ADR 0056
    /// §3), in its order: see [`crate::query::bin::page`].
    async fn bin_page(
        &mut self,
        plan: &crate::query::bin::BinPlan,
    ) -> Result<Vec<BinRecord>, ObjectError>;
    /// The objects with a row in the bin that the scope sees.
    async fn bin_types(
        &mut self,
        scope: &crate::query::bin::BinScope,
    ) -> Result<Vec<Uuid>, ObjectError>;
    /// How many records deleted with each of `roots` the scope sees.
    async fn bin_linked(
        &mut self,
        scope: &crate::query::bin::BinScope,
        roots: &[Uuid],
    ) -> Result<std::collections::BTreeMap<Uuid, i64>, ObjectError>;
    /// The masters `details` point to through `fields`, in the bin or not,
    /// with the caller's strongest share on each.
    async fn bin_masters(
        &mut self,
        scope: &crate::query::bin::BinScope,
        details: &[Uuid],
        fields: &[Uuid],
    ) -> Result<Vec<BinMaster>, ObjectError>;
    /// Holds a record for purging until the transaction ends, if it is
    /// still in the recycle bin and, with `before`, went there before that
    /// moment. False when it was undeleted meanwhile or is gone: an
    /// undelete that committed first wins, and one that comes later waits
    /// and then finds the record gone.
    async fn claim_purge(
        &mut self,
        record_id: Uuid,
        before: Option<chrono::DateTime<chrono::Utc>>,
    ) -> Result<bool, ObjectError>;
    /// `(field id, record id)` for every record whose reference points to
    /// `target_id`, records in the recycle bin included.
    async fn referencing_all(&mut self, target_id: Uuid) -> Result<Vec<(Uuid, Uuid)>, ObjectError>;
    /// Removes claimed recycle-bin records for good, with their pivots,
    /// search terms, shares, history, change-log rows and cleared-lookup
    /// rows, and the pivot rows of other records pointing to them, and
    /// erases their files (ADR 0055 §5) as [`ObjectTx::erase_files`] does.
    /// Returns how many records went.
    async fn purge_records(&mut self, ids: &[Uuid]) -> Result<u64, ObjectError>;
    /// Appends an outbox event whose audit evidence is a batch entry
    /// written separately (the purge's).
    async fn append_event(&mut self, event: &EventEnvelope) -> Result<(), ObjectError>;
    /// Counts a purge pass that removed records and returns the new count,
    /// which change pages carry so synced devices ask which records they
    /// hold are gone.
    async fn note_purge(&mut self) -> Result<i64, ObjectError>;
    /// How many purge passes removed records; 0 before any did.
    async fn purge_count(&mut self) -> Result<i64, ObjectError>;
    /// What a workspace kept only on a device keeps about its removal date
    /// (ADR 0055 §5); `None` before it is first looked at, and always on a
    /// server, which keeps none.
    async fn removal_state(&mut self) -> Result<Option<crate::RemovalState>, ObjectError>;
    async fn put_removal_state(&mut self, state: &crate::RemovalState) -> Result<(), ObjectError>;
    /// The recycle bins holding records the purge would remove, with how
    /// many, by label, deleted objects' included; with `before`, only records
    /// deleted before that moment.
    async fn removal_bins(
        &mut self,
        before: Option<chrono::DateTime<chrono::Utc>>,
    ) -> Result<Vec<crate::RemovalBin>, ObjectError>;
    /// Remembers a lookup value that deleting a record cleared (ADR 0035
    /// G3), replacing what was kept for the same record, referencing record
    /// and field.
    async fn put_cleared_lookup(
        &mut self,
        lookup: &crate::recycle_bin::ClearedLookup,
    ) -> Result<(), ObjectError>;
    /// The lookup values deleting `deleted_record_id` cleared, by
    /// referencing record and field.
    async fn cleared_lookups(
        &mut self,
        deleted_record_id: Uuid,
    ) -> Result<Vec<crate::recycle_bin::ClearedLookup>, ObjectError>;
    /// Forgets the lookup values deleting `deleted_record_id` cleared.
    async fn forget_cleared_lookups(&mut self, deleted_record_id: Uuid) -> Result<(), ObjectError>;
    /// Marks the cleared values kept for `record_id`'s `field_ids` as
    /// changed since, so undeleting their target leaves them alone.
    async fn mark_cleared_lookups_changed(
        &mut self,
        record_id: Uuid,
        field_ids: &[Uuid],
    ) -> Result<(), ObjectError>;

    async fn append_evidence(
        &mut self,
        audit: &AuditEvent,
        event: &EventEnvelope,
    ) -> Result<(), ObjectError>;
    /// Appends an audit entry with no event: something the engine decided
    /// not to do, which changes nothing to publish.
    async fn append_audit(&mut self, audit: &AuditEvent) -> Result<(), ObjectError>;
    /// The server version a replica record last took (ADR 0024 §3), or
    /// `None` when the server has not sent it. Replicas run on SQLite only.
    async fn remote_version(
        &mut self,
        record_id: Uuid,
    ) -> Result<Option<RemoteVersion>, ObjectError>;

    async fn set_remote_version(
        &mut self,
        record_id: Uuid,
        remote: RemoteVersion,
    ) -> Result<(), ObjectError>;

    /// Remembers a replica record field's value from before the member
    /// first changed it since the replica took the server's copy (ADR 0024
    /// §3), for a three-way merge. The first value kept wins.
    async fn remember_base(
        &mut self,
        record_id: Uuid,
        field: &str,
        value: &serde_json::Value,
    ) -> Result<(), ObjectError>;

    /// The remembered values of the fields the member changed, by field.
    async fn replica_bases(
        &mut self,
        record_id: Uuid,
    ) -> Result<BTreeMap<String, serde_json::Value>, ObjectError>;

    /// Forgets them, once the replica takes the server's copy.
    async fn clear_replica_bases(&mut self, record_id: Uuid) -> Result<(), ObjectError>;

    /// The member's drafts on the device (ADR 0036 §10), newest first.
    /// Device files only; every query names the member.
    async fn local_drafts(&mut self, member: Uuid) -> Result<Vec<crate::LocalDraft>, ObjectError>;

    /// One of the member's drafts; `None` for an id another member holds.
    async fn local_draft(
        &mut self,
        member: Uuid,
        id: Uuid,
    ) -> Result<Option<crate::LocalDraft>, ObjectError>;

    /// The member's `kept` draft with `key` kept when `local_record` left,
    /// if they hold one. A kept draft from before drafts recorded the local
    /// record (none is recorded) is taken when no other matches. Other
    /// kinds with the same key are never returned.
    async fn kept_local_draft(
        &mut self,
        member: Uuid,
        key: &str,
        local_record: Uuid,
    ) -> Result<Option<crate::LocalDraft>, ObjectError>;

    /// How many form drafts (not `kept` ones) the member holds.
    async fn count_local_form_drafts(&mut self, member: Uuid) -> Result<i64, ObjectError>;

    /// Writes a whole draft if it is still at `expected_revision`, where 0
    /// means no draft with its id exists yet; `false` when it is not.
    async fn put_local_draft(
        &mut self,
        member: Uuid,
        draft: &crate::LocalDraft,
        expected_revision: i64,
    ) -> Result<bool, ObjectError>;

    /// Deletes the member's drafts in `scope`, returning how many.
    async fn delete_local_drafts(
        &mut self,
        member: Uuid,
        scope: crate::local_drafts::DraftScope<'_>,
    ) -> Result<u64, ObjectError>;

    /// Adds to the member's notice counts.
    async fn add_local_draft_notices(
        &mut self,
        member: Uuid,
        notices: crate::LocalDraftNotices,
    ) -> Result<(), ObjectError>;

    /// The member's notice counts, unchanged.
    async fn local_draft_notices(
        &mut self,
        member: Uuid,
    ) -> Result<crate::LocalDraftNotices, ObjectError>;

    /// Takes `seen` off the member's notice counts, never below zero, once
    /// the shell has shown them; counts added since stay.
    async fn acknowledge_local_draft_notices(
        &mut self,
        member: Uuid,
        seen: crate::LocalDraftNotices,
    ) -> Result<(), ObjectError>;

    /// Moves the member's drafts last changed after `now_ms` back to it, so
    /// a draft written while the clock ran ahead still expires; returns
    /// how many moved.
    async fn clamp_local_drafts(&mut self, member: Uuid, now_ms: i64) -> Result<u64, ObjectError>;

    /// Where the replica's sync stands; all zero and `None` before it has
    /// pushed or pulled.
    async fn sync_positions(&mut self) -> Result<SyncPositions, ObjectError>;

    async fn set_sync_positions(&mut self, positions: SyncPositions) -> Result<(), ObjectError>;

    /// What the replica's definitions were last taken under. Replica only.
    async fn definitions_access(&mut self) -> Result<crate::DefinitionsAccess, ObjectError>;

    /// Stores what the definitions were taken under. Replica only.
    async fn set_definitions_access(
        &mut self,
        access: &crate::DefinitionsAccess,
    ) -> Result<(), ObjectError>;

    /// Marks an object whose records are still to be read in full (`true`),
    /// or as done (`false`). Replica only.
    async fn set_record_load(&mut self, object_id: Uuid, pending: bool) -> Result<(), ObjectError>;

    /// The objects whose records are still to be read in full. Replica only.
    async fn record_loads(&mut self) -> Result<Vec<Uuid>, ObjectError>;

    /// The replica's offline lease; empty before a limit or contact is set.
    async fn replica_lease(&mut self) -> Result<ReplicaLease, ObjectError>;

    async fn set_replica_lease(&mut self, lease: ReplicaLease) -> Result<(), ObjectError>;

    /// The members and roles the replica last took; empty before the first.
    async fn replica_directory(&mut self) -> Result<ReplicaDirectory, ObjectError>;

    /// Replaces them with the server's.
    async fn replace_replica_directory(
        &mut self,
        directory: &ReplicaDirectory,
    ) -> Result<(), ObjectError>;

    /// Saves to the phone's Contacts a replica keeps until a sync sends
    /// them (ADR 0052 §4), oldest first, at most `limit`.
    async fn device_contacts_exports(
        &mut self,
        limit: u16,
    ) -> Result<Vec<crate::device_exports::DeviceContactsExport>, ObjectError>;

    /// Keeps one save for the next sync.
    async fn queue_device_contacts_export(
        &mut self,
        export: &crate::device_exports::DeviceContactsExport,
    ) -> Result<(), ObjectError>;

    /// Forgets a save the server has recorded.
    async fn forget_device_contacts_export(&mut self, id: Uuid) -> Result<(), ObjectError>;

    /// How many saves a replica keeps for the next sync.
    async fn device_contacts_exports_queued(&mut self) -> Result<u64, ObjectError>;

    /// Notes that the workspace took save `id` from `user_id` at
    /// `received_at`; `false` when it already had it, so a save sent again
    /// is recorded once. Not on a replica.
    async fn note_device_contacts_export(
        &mut self,
        user_id: Uuid,
        id: Uuid,
        received_at: chrono::DateTime<chrono::Utc>,
    ) -> Result<bool, ObjectError>;

    /// How many saves the workspace took from `user_id` since `since`.
    async fn device_contacts_exports_since(
        &mut self,
        user_id: Uuid,
        since: chrono::DateTime<chrono::Utc>,
    ) -> Result<u64, ObjectError>;

    /// The member's appearance the replica keeps; `None` before any.
    async fn replica_appearance(&mut self) -> Result<Option<ReplicaAppearance>, ObjectError>;

    /// Keeps the member's appearance, or forgets it with `None`.
    async fn put_replica_appearance(
        &mut self,
        appearance: Option<&ReplicaAppearance>,
    ) -> Result<(), ObjectError>;

    /// Holds the server's copy of a record whose changes conflict with the
    /// member's unpushed ones, for the member's review (ADR 0036 slice 2,
    /// ADR 0041 §8), replacing a copy held before. A conflict held again
    /// keeps its first `held_at`. Replica only.
    async fn hold_replica_conflict(&mut self, held: &HeldConflictRow) -> Result<(), ObjectError>;

    /// The conflicts held for review, oldest first. Replica only.
    async fn held_replica_conflicts(&mut self) -> Result<Vec<HeldConflictRow>, ObjectError>;

    /// Forgets the conflict held for a record; whether one was held.
    async fn release_replica_conflict(&mut self, record_id: Uuid) -> Result<bool, ObjectError>;

    /// The records a replica holds as the server sent them, recycle bin
    /// included, as `(object API name, public id)`, oldest first: what a
    /// device asks the server about for its revocation set (ADR 0024 §4),
    /// so records the server purged from its bin go too (ADR 0035 G2). Records made on the
    /// device and not pushed yet are left out; records of objects the
    /// replica retired are kept in, so losing access to a whole object
    /// erases its records too.
    async fn replica_manifest(&mut self) -> Result<Vec<(String, String)>, ObjectError>;

    /// Removes a record from a replica with everything kept about it, and
    /// leaves no trace in the change log: the member can no longer read it
    /// on the server.
    async fn forget_record(&mut self, record_id: Uuid) -> Result<(), ObjectError>;

    /// Remembers that a replica record's lookup points at a record the
    /// replica does not hold yet.
    async fn add_pending_reference(
        &mut self,
        record_id: Uuid,
        target_public_id: &str,
    ) -> Result<(), ObjectError>;

    /// The replica records waiting for `target_public_id`, forgotten as they
    /// are returned.
    async fn take_pending_references(
        &mut self,
        target_public_id: &str,
    ) -> Result<Vec<Uuid>, ObjectError>;

    /// Remembers that the replica change at `position` was an assistant's
    /// write through the device's assistant bridge (ADR 0034 §6), so the
    /// push that sends it carries the marker. Replicas only.
    async fn put_assistant_mark(
        &mut self,
        position: i64,
        record_id: Uuid,
        marker: &crate::AssistantMarker,
    ) -> Result<(), ObjectError>;

    /// The latest assistant marker on a record's changes after `after`, up
    /// to `through` when given, if any of them was an assistant's.
    async fn assistant_mark(
        &mut self,
        record_id: Uuid,
        after: i64,
        through: Option<i64>,
    ) -> Result<Option<crate::AssistantMarker>, ObjectError>;

    /// Forgets the marks of changes at or before `through`, once pushed.
    async fn prune_assistant_marks(&mut self, through: i64) -> Result<(), ObjectError>;

    /// Remembers what the replica change at `position` wrote, with the
    /// device's trusted elapsed time then (ADR 0041 §8), so a record's
    /// changes can push one by one. Replicas only.
    async fn put_change_values(
        &mut self,
        position: i64,
        record_id: Uuid,
        change: &crate::push::ChangeValues,
    ) -> Result<(), ObjectError>;

    /// What a record's changes after `after` wrote, by position.
    async fn change_values(
        &mut self,
        record_id: Uuid,
        after: i64,
    ) -> Result<BTreeMap<i64, crate::push::ChangeValues>, ObjectError>;

    /// Forgets the values of changes at or before `through`, once pushed.
    async fn prune_change_values(&mut self, through: i64) -> Result<(), ObjectError>;

    /// Forgets what every change of a record wrote, so its changes push as
    /// one update with its current values (ADR 0041 §8).
    async fn drop_change_values(&mut self, record_id: Uuid) -> Result<(), ObjectError>;

    // --- Files (ADR 0055) ---------------------------------------------------
    //
    // Only a workspace whose database is on this device keeps files so far.
    // The defaults are a store without them: it takes none and has none.

    /// Whether this store keeps files, and so fields that hold them.
    fn keeps_files(&self) -> bool {
        false
    }

    /// Ties a sealed file to its record and field, with its key.
    async fn add_record_file(&mut self, _file: &RecordFile) -> Result<(), ObjectError> {
        Err(ObjectError::Conflict(FILES_UNAVAILABLE))
    }
    /// A file's row, an erased file's marker included.
    async fn record_file(&mut self, _id: Uuid) -> Result<Option<RecordFile>, ObjectError> {
        Ok(None)
    }
    /// Notes when the record stopped holding a file, or with `None` that it
    /// holds it again. False when the file is erased or unknown. `at` is the
    /// engine's own time (`stamp_time`), and the caller notes it in this
    /// transaction (`note_removal_clock`), as for each delete.
    async fn set_file_removed(
        &mut self,
        _id: Uuid,
        _at: Option<chrono::DateTime<chrono::Utc>>,
    ) -> Result<bool, ObjectError> {
        Ok(false)
    }
    /// Keeps the reference a record held to a file it no longer holds, until
    /// the file is held again or erased ([`ObjectTx::set_file_removed`]).
    async fn keep_file_reference(
        &mut self,
        _id: Uuid,
        _reference: &serde_json::Value,
    ) -> Result<(), ObjectError> {
        Ok(())
    }
    /// The references kept of the files a record's field no longer holds and
    /// that are not erased, with when it stopped, the last first.
    async fn removed_files(
        &mut self,
        _record_id: Uuid,
        _field_id: Uuid,
    ) -> Result<Vec<(serde_json::Value, chrono::DateTime<chrono::Utc>)>, ObjectError> {
        Ok(Vec::new())
    }
    /// Which of `ids` still hold a key, so may be read.
    async fn keyed_files(&mut self, _ids: &[Uuid]) -> Result<Vec<Uuid>, ObjectError> {
        Ok(Vec::new())
    }
    /// Erases files: their keys go in this transaction, leaving a marker of
    /// each, and the sealed files are deleted once it has committed. What
    /// that misses, the sweep deletes. Returns how many were erased.
    async fn erase_files(&mut self, _ids: &[Uuid]) -> Result<u64, ObjectError> {
        Ok(0)
    }
    /// Erases up to `limit` files whose record stopped holding them, or
    /// whose field or object was deleted, before `before`. Those of an
    /// object or a field out of service, as while its plugin is turned off,
    /// are passed over, and so are those of a record the bin holds for one
    /// ([`ObjectTx::held_in_bin`]). Returns how many were erased.
    async fn erase_removed_files(
        &mut self,
        _before: chrono::DateTime<chrono::Utc>,
        _limit: u32,
    ) -> Result<u64, ObjectError> {
        Ok(0)
    }
    /// The files [`ObjectTx::erase_removed_files`] would erase, counted by
    /// object and in order of its label; with no `before`, all that wait,
    /// however short a time.
    async fn waiting_files(
        &mut self,
        _before: Option<chrono::DateTime<chrono::Utc>>,
    ) -> Result<Vec<crate::RemovalFiles>, ObjectError> {
        Ok(Vec::new())
    }
    /// How many files deleting this field, or the object without one, would
    /// add to [`waiting_files`](Self::waiting_files). Files that wait
    /// already, of suspended fields and of records the purge passes over
    /// ([`held_in_bin`](Self::held_in_bin)) are not among them.
    async fn count_field_files(
        &mut self,
        _object_id: Uuid,
        _field_id: Option<Uuid>,
    ) -> Result<u64, ObjectError> {
        Ok(0)
    }
    /// How many files this transaction has erased so far.
    fn files_erased(&self) -> u64 {
        0
    }
    /// Erases the files whose record is gone. Returns how many.
    async fn erase_files_without_record(&mut self) -> Result<u64, ObjectError> {
        Ok(0)
    }
    /// Keeps that an image was refused, unless its record is purged, and the
    /// last `most` of them.
    async fn add_refused_file(
        &mut self,
        _refused: &RefusedImage,
        _most: usize,
    ) -> Result<(), ObjectError> {
        Err(ObjectError::Conflict(FILES_UNAVAILABLE))
    }
    /// The images refused, the first first.
    async fn refused_files(&mut self) -> Result<Vec<RefusedImage>, ObjectError> {
        Ok(Vec::new())
    }
    /// Forgets that an image was refused.
    async fn forget_refused_file(&mut self, _id: Uuid) -> Result<(), ObjectError> {
        Ok(())
    }
    /// Forgets the markers of erased files. Returns how many.
    async fn forget_erased_files(&mut self) -> Result<u64, ObjectError> {
        Ok(0)
    }

    /// Marks a point the transaction can return to (`SAVEPOINT`), so one
    /// failed step can be undone without losing the rest: an import check
    /// undoes a refused record's partial writes (ADR 0035 §2). Not nested.
    async fn savepoint(&mut self) -> Result<(), ObjectError>;
    /// Undoes everything since [`ObjectTx::savepoint`] and keeps the
    /// transaction usable, after a store error too.
    async fn rollback_to_savepoint(&mut self) -> Result<(), ObjectError>;
    /// Keeps everything since [`ObjectTx::savepoint`] and forgets the mark.
    async fn release_savepoint(&mut self) -> Result<(), ObjectError>;

    async fn commit(self: Box<Self>) -> Result<(), ObjectError>;
}
