//! A synced device's push queue (ADR 0024 §3). The device's change log
//! holds only the member's own edits, since records the server sends leave
//! no entry, so the records it names that moved past the server version
//! they last took are what the device sends, as composite requests.

use crate::composite::{CompositeOperation, CompositeRequest, COMPOSITE_MAX};
use crate::field_security::FieldSecurity;
use crate::replica::{Applied, RemoteRecord};
use crate::service::{MutationContext, ObjectService};
use crate::{
    FieldType, ObjectDefinition, ObjectError, ObjectTx, Record, RecordChange, RemoteVersion,
    SyncPositions,
};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

/// Change-log entries one call reads at most, so a long queue of records
/// that already went is passed over in steps.
const SCAN_MAX: usize = 1_000;
const PAGE: u16 = 200;
/// Stands for every field when a record's changes run past what one call
/// reads, so the fields named later are not missed. An update then sends
/// every field, which is safe because it is checked against the server
/// version the replica took.
const EVERY_FIELD: &str = "*";

/// The next composite request a device sends, and what it needs to take
/// the answers.
#[derive(Debug, Clone, PartialEq)]
pub struct PushBatch {
    pub operations: Vec<PushOperation>,
}

impl PushBatch {
    pub fn is_empty(&self) -> bool {
        self.operations.is_empty()
    }

    /// The request to send to `POST /composite`. Operations run apart, so
    /// one that fails leaves the others in place.
    pub fn request(&self) -> CompositeRequest {
        CompositeRequest {
            all_or_none: false,
            operations: self
                .operations
                .iter()
                .map(|operation| operation.operation.clone())
                .collect(),
        }
    }
}

/// One record's change as the device pushes it.
#[derive(Debug, Clone, PartialEq)]
pub struct PushOperation {
    pub operation: CompositeOperation,
    pub public_id: String,
    /// The local version pushed, so an edit made while the request was out
    /// is kept when its answer arrives.
    pub local_version: i64,
    /// Values held back because their lookup targets reach the server only
    /// later. They are edited back in after the answer and push next time.
    pub held_back: Map<String, Value>,
    /// An owner change made with other changes, which a composite request
    /// carries as its own operation: it is made again after the answer and
    /// pushes next time.
    pub held_owner: Option<Uuid>,
    /// Set when the operation sends only the first step of the record's
    /// changes (ADR 0041 §8): the change-log position the step runs
    /// through. Its answer moves the server version the record builds on,
    /// and the record keeps its later changes, which push next.
    pub step_through: Option<i64>,
}

/// The server's answer to one operation, by its reference.
#[derive(Debug, Clone, PartialEq)]
pub enum PushAnswer {
    /// The record as the server now has it.
    Done(Box<RemoteRecord>),
    /// The operation failed, with the error's `code`. The record keeps its
    /// edits and goes again with the next push unless the member changes
    /// or discards it.
    Failed { status: u16, code: String },
}

/// What taking a batch's answers did.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PushReport {
    /// Records the server's answer replaced.
    pub stored: Vec<String>,
    /// Records the member edited again while the request was out; their
    /// new edits go next time.
    pub edited_since: Vec<String>,
    /// Operations that failed, by object API name and public ID, with the
    /// error code. `sync.held_back_failed` means the record went but a
    /// held-back lookup could not be set again on the device.
    pub failed: Vec<(String, String, String)>,
    /// Operations the server did not answer; they go again next time.
    pub unanswered: Vec<String>,
}

/// What a fetched server copy meant for a record whose changes go step by
/// step ([`ObjectService::take_step_fetch`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepFetch {
    /// The record has no step waiting: it merges as any record does.
    NoStep,
    /// The copy holds the first step: its answer was lost on the way, and
    /// the step counts as taken.
    Answered,
    /// The server changed only fields the member did not: the steps carry
    /// on against the server's version.
    Rebased,
    /// The server changed what the member changed: it merges as any record
    /// does.
    Overlaps,
}

/// The code of a version conflict, which a step waits out.
const VERSION_CONFLICT: &str = "records.version_conflict";

/// What a replica record still has to send.
enum Pending {
    Create(Map<String, Value>),
    Update(i64, Map<String, Value>),
    Delete(i64),
    Undelete(i64),
    /// Only the owner changed.
    Owner(i64, Uuid),
}

impl ObjectService {
    /// The next records to push, up to [`COMPOSITE_MAX`], oldest change
    /// first. Only a replica's engine may (`with_replica`).
    ///
    /// A record created on the device pushes as a create with its id
    /// (ADR 0031); one the server has pushes against the version the
    /// replica last took, with the fields the member changed. A lookup to a
    /// record that reaches the server only later in the queue is held back
    /// and pushes in the next batch, so records made offline that point at
    /// each other all arrive.
    pub async fn push_queue(&self) -> Result<PushBatch, ObjectError> {
        if !self.is_replica() {
            return Err(ObjectError::PermissionDenied);
        }
        let mut tx = self.begin().await?;
        let mut positions = tx.sync_positions().await?;
        positions.pushed = sent_through(tx.as_mut(), positions.pushed).await?;
        tx.set_sync_positions(positions).await?;
        tx.prune_assistant_marks(positions.pushed).await?;
        tx.prune_change_values(positions.pushed).await?;
        let candidates = queued(tx.as_mut(), positions.pushed).await?;
        let security = FieldSecurity::for_caller(self.caller());
        let mut operations = Vec::new();
        // Records this batch creates on the server, before the one at hand.
        let mut arriving = BTreeSet::new();
        // Each object's clock and step fields, read once a batch.
        let mut clocks: BTreeMap<Uuid, BTreeSet<String>> = BTreeMap::new();
        let mut stepped: BTreeMap<Uuid, BTreeSet<String>> = BTreeMap::new();
        for (record_id, fields, changes) in candidates {
            if operations.len() == COMPOSITE_MAX {
                break;
            }
            let Some((object, record, pending)) =
                pending_for(tx.as_mut(), &security, record_id, &fields).await?
            else {
                continue;
            };
            let reference = format!("r{}", operations.len());
            let object_name = object.api_name.clone();
            let taken = tx
                .remote_version(record.id)
                .await?
                .map_or(0, |taken| taken.through);
            // What each unsent change wrote, and the device's trusted
            // elapsed time as it made it.
            let written = tx.change_values(record.id, taken).await?;
            if let std::collections::btree_map::Entry::Vacant(slot) = clocks.entry(object.id) {
                slot.insert(crate::device_clock::clock_fields(tx.as_mut(), &object).await?);
            }
            if let std::collections::btree_map::Entry::Vacant(slot) = stepped.entry(object.id) {
                slot.insert(step_fields(tx.as_mut(), &object).await?);
            }
            let no_fields = BTreeSet::new();
            let clock_fields = clocks.get(&object.id).unwrap_or(&no_fields);
            let steps = stepped.get(&object.id).unwrap_or(&no_fields);
            // A record whose changes move a step field more than once goes
            // one step at a time, in order (`plan_step`); one whose step
            // cannot go whole goes as one update.
            let step = match &pending {
                Pending::Update(..) => {
                    plan_step(
                        tx.as_mut(),
                        &security,
                        &object,
                        &record,
                        &changes,
                        &written,
                        steps,
                        &arriving,
                    )
                    .await?
                }
                _ => None,
            };
            let step_through = step.as_ref().map(|step| step.through);
            // A change the device's assistant bridge made says so (ADR 0034
            // §6), so the server re-checks it against its own assistant
            // policy. Any assistant change among the changes the operation
            // sends marks it, and only those: the marker only adds checks,
            // and a member's own earlier step is never the assistant's.
            let assistant = tx.assistant_mark(record.id, taken, step_through).await?;
            // Date-time values the device's own clock set, through a
            // before-save automation's NOW() run here (ADR 0041 §8): the
            // server records them as asserted by the device, each with the
            // trusted reading of the change that set it.
            let device_clock = |values: &Map<String, Value>, through: Option<i64>| {
                let fields: Vec<String> = clock_fields
                    .iter()
                    .filter(|field| values.get(*field).is_some_and(|value| !value.is_null()))
                    .cloned()
                    .collect();
                let mut changed = BTreeMap::new();
                for (_, change) in written
                    .iter()
                    .filter(|(position, _)| through.is_none_or(|through| **position <= through))
                {
                    for field in &fields {
                        match (&change.trusted, change.values.contains_key(field)) {
                            (Some(trusted), true) => {
                                changed.insert(field.clone(), trusted.clone());
                            }
                            (None, true) => {
                                changed.remove(field);
                            }
                            _ => {}
                        }
                    }
                }
                (!fields.is_empty())
                    .then(|| crate::DeviceClock::now(fields, self.trusted_now().as_ref(), changed))
            };
            let pending = match (pending, step) {
                (Pending::Update(version, _), Some(step)) => Pending::Update(version, step.values),
                (pending, _) => pending,
            };
            let id = record.public_id.clone();
            let (operation, held_back) = match pending {
                Pending::Create(values) => {
                    let (mut values, held_back) =
                        hold_back(tx.as_mut(), &object, values, &arriving).await?;
                    values.insert("id".into(), Value::String(id.clone()));
                    arriving.insert(id.clone());
                    let assistant = match assistant {
                        Some(marker) => Some(create_marker(tx.as_mut(), &object, marker).await?),
                        None => None,
                    };
                    let device_clock = device_clock(&values, None);
                    (
                        CompositeOperation::Create {
                            reference,
                            object: object_name,
                            values,
                            assistant,
                            device_clock,
                        },
                        held_back,
                    )
                }
                Pending::Update(expected_version, values) => {
                    let (values, held_back) =
                        hold_back(tx.as_mut(), &object, values, &arriving).await?;
                    if values.is_empty() {
                        continue;
                    }
                    let device_clock = device_clock(&values, step_through);
                    (
                        CompositeOperation::Update {
                            reference,
                            object: object_name,
                            id: id.clone(),
                            expected_version,
                            values,
                            assistant,
                            device_clock,
                        },
                        held_back,
                    )
                }
                Pending::Delete(expected_version) => (
                    CompositeOperation::Delete {
                        reference,
                        object: object_name,
                        id: id.clone(),
                        expected_version,
                    },
                    Map::new(),
                ),
                Pending::Undelete(expected_version) => (
                    CompositeOperation::Undelete {
                        reference,
                        object: object_name,
                        id: id.clone(),
                        expected_version,
                    },
                    // The restore goes first; edits made with it push next.
                    sendable(tx.as_mut(), &security, &object, &record, &fields).await?,
                ),
                Pending::Owner(expected_version, owner_id) => (
                    CompositeOperation::ChangeOwner {
                        reference,
                        object: object_name,
                        id: id.clone(),
                        expected_version,
                        owner_id,
                    },
                    Map::new(),
                ),
            };
            let held_owner = match &operation {
                // An owner change goes with the record's last step.
                CompositeOperation::Create { .. }
                | CompositeOperation::Update { .. }
                | CompositeOperation::Undelete { .. }
                    if step_through.is_none() && owner_changed(&fields) =>
                {
                    record.owner_id
                }
                _ => None,
            };
            operations.push(PushOperation {
                operation,
                public_id: id,
                local_version: record.version,
                held_back,
                held_owner,
                step_through,
            });
        }
        tx.commit().await?;
        Ok(PushBatch { operations })
    }

    /// Takes the server's answers to a batch from [`push_queue`]: each
    /// record the server changed is stored as it has it, unless the member
    /// edited it again meanwhile, and held-back values are edited back in.
    /// Records with nothing left to send leave the queue.
    ///
    /// [`push_queue`]: ObjectService::push_queue
    pub async fn take_push_answers(
        &self,
        batch: &PushBatch,
        answers: &BTreeMap<String, PushAnswer>,
        context: MutationContext,
    ) -> Result<PushReport, ObjectError> {
        if !self.is_replica() {
            return Err(ObjectError::PermissionDenied);
        }
        let mut report = PushReport::default();
        for pushed in &batch.operations {
            let object = pushed.operation.object();
            let Some(answer) = answers.get(pushed.operation.reference()) else {
                report.unanswered.push(pushed.public_id.clone());
                continue;
            };
            match answer {
                PushAnswer::Done(remote) => {
                    if let (Some(through), CompositeOperation::Update { values, .. }) =
                        (pushed.step_through, &pushed.operation)
                    {
                        if self
                            .take_pushed_step(object, remote, through, values)
                            .await?
                        {
                            report.stored.push(pushed.public_id.clone());
                        } else {
                            report.edited_since.push(pushed.public_id.clone());
                        }
                        continue;
                    }
                    match self
                        .apply_remote(object, remote, Some(pushed.local_version))
                        .await?
                    {
                        Applied::Conflict(_) => report.edited_since.push(pushed.public_id.clone()),
                        Applied::Inserted(record)
                        | Applied::Updated(record)
                        | Applied::Unchanged(record) => {
                            report.stored.push(pushed.public_id.clone());
                            // The server's answer stays stored either way; a
                            // change that no longer fits is the member's to
                            // make again.
                            if self
                                .redo_held_back(object, &record, pushed, context)
                                .await
                                .is_err()
                            {
                                report.failed.push((
                                    object.to_owned(),
                                    pushed.public_id.clone(),
                                    "sync.held_back_failed".to_owned(),
                                ));
                            }
                        }
                    }
                }
                PushAnswer::Failed { code, .. } => {
                    // A step the server refuses for anything but a version
                    // conflict would be refused again as it stands, and the
                    // member could never fix it: the record's changes go as
                    // one update with its current values from now on, which
                    // the member's later edits change (ADR 0041 §8).
                    if pushed.step_through.is_some() && code != VERSION_CONFLICT {
                        self.unstep(object, &pushed.public_id).await?;
                    }
                    report
                        .failed
                        .push((object.to_owned(), pushed.public_id.clone(), code.clone()))
                }
            }
        }
        let mut tx = self.begin().await?;
        let mut positions = tx.sync_positions().await?;
        positions.pushed = sent_through(tx.as_mut(), positions.pushed).await?;
        tx.set_sync_positions(positions).await?;
        tx.prune_assistant_marks(positions.pushed).await?;
        tx.prune_change_values(positions.pushed).await?;
        tx.commit().await?;
        Ok(report)
    }

    /// Makes a record's changes push as one update with its current values
    /// rather than step by step: what each change wrote is forgotten.
    pub(crate) async fn unstep(&self, object: &str, public_id: &str) -> Result<(), ObjectError> {
        let mut tx = self.begin().await?;
        let object = self.active_object(tx.as_mut(), object).await?;
        if let Some(record) = tx.record(object.id, public_id).await? {
            tx.drop_change_values(record.id).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// What a server copy of a record fetched after a version conflict, or
    /// pulled while the record has changes to send, means for a record
    /// whose changes go step by step (ADR 0041 §8). A copy that holds the
    /// first step's values is the step's answer, lost on the way: the step
    /// counts as taken. One where the server changed only fields the member
    /// did not change moves the server version the steps build on, and
    /// they carry on. Anything else is merged as any record is.
    pub async fn take_step_fetch(
        &self,
        api_name: &str,
        remote: &RemoteRecord,
    ) -> Result<StepFetch, ObjectError> {
        if !self.is_replica() {
            return Err(ObjectError::PermissionDenied);
        }
        let mut tx = self.begin().await?;
        let fetched = self.step_fetch_in(tx.as_mut(), api_name, remote).await?;
        tx.commit().await?;
        Ok(fetched)
    }

    async fn step_fetch_in(
        &self,
        tx: &mut dyn ObjectTx,
        api_name: &str,
        remote: &RemoteRecord,
    ) -> Result<StepFetch, ObjectError> {
        let object = self.active_object(tx, api_name).await?;
        let Some(record) = tx.record(object.id, &remote.public_id).await? else {
            return Ok(StepFetch::NoStep);
        };
        let Some(taken) = tx.remote_version(record.id).await? else {
            return Ok(StepFetch::NoStep);
        };
        if remote.version <= taken.version
            || remote.deleted_at.is_some()
            || record.deleted_at.is_some()
        {
            return Ok(StepFetch::NoStep);
        }
        let (entries, whole) = scan(tx, taken.through).await?;
        if !whole {
            return Ok(StepFetch::NoStep);
        }
        let changes: Vec<RecordChange> = entries
            .into_iter()
            .filter(|change| change.record_id == record.id)
            .collect();
        let written = tx.change_values(record.id, taken.through).await?;
        let steps = step_fields(tx, &object).await?;
        let security = FieldSecurity::for_caller(self.caller());
        let Some(step) = plan_step(
            tx,
            &security,
            &object,
            &record,
            &changes,
            &written,
            &steps,
            &BTreeSet::new(),
        )
        .await?
        else {
            return Ok(StepFetch::NoStep);
        };
        let answered = step
            .values
            .iter()
            .all(|(field, value)| same_value(&remote_value(remote, field), value));
        if answered {
            crate::replica::take_step_in(tx, record.id, remote, step.through, &step.values).await?;
            // A conflict held for the member over the same copy, by a
            // device before this rule, was no conflict.
            tx.release_replica_conflict(record.id).await?;
            return Ok(StepFetch::Answered);
        }
        let plan = self.plan_merge(tx, api_name, remote).await?;
        let overlaps = !plan.merge.conflicts.is_empty()
            || plan.merge.deletion.is_some()
            || plan
                .local_changed
                .iter()
                .any(|(field, base)| plan.server_values.get(field).unwrap_or(&Value::Null) != base);
        if overlaps {
            return Ok(StepFetch::Overlaps);
        }
        tx.set_remote_version(
            record.id,
            RemoteVersion {
                version: remote.version,
                deleted: false,
                through: taken.through,
            },
        )
        .await?;
        tx.release_replica_conflict(record.id).await?;
        Ok(StepFetch::Rebased)
    }

    /// Makes the changes a pushed operation held back again on the device,
    /// so they push next time.
    async fn redo_held_back(
        &self,
        object: &str,
        record: &Record,
        pushed: &PushOperation,
        context: MutationContext,
    ) -> Result<(), ObjectError> {
        let mut version = record.version;
        if !pushed.held_back.is_empty() {
            version = self
                .update_record(
                    object,
                    &record.public_id,
                    version,
                    &pushed.held_back,
                    context,
                )
                .await?
                .version;
        }
        if let Some(owner) = pushed
            .held_owner
            .filter(|owner| record.owner_id != Some(*owner))
        {
            self.change_owner(object, &record.public_id, owner, version, context)
                .await?;
        }
        Ok(())
    }

    /// Where the replica's push and pull stand.
    pub async fn sync_positions(&self) -> Result<SyncPositions, ObjectError> {
        if !self.is_replica() {
            return Err(ObjectError::PermissionDenied);
        }
        let mut tx = self.begin().await?;
        let positions = tx.sync_positions().await?;
        tx.commit().await?;
        Ok(positions)
    }

    /// What the replica's definitions were last taken under: the server's
    /// access version and this replica's caller's.
    pub async fn definitions_access(&self) -> Result<crate::DefinitionsAccess, ObjectError> {
        if !self.is_replica() {
            return Err(ObjectError::PermissionDenied);
        }
        let mut tx = self.begin().await?;
        let access = tx.definitions_access().await?;
        tx.commit().await?;
        Ok(access)
    }

    /// Remembers what the definitions were just taken under: the access
    /// version the server sent (`None` keeps the one stored, for a server
    /// that sends none) and this engine's caller, whose roles the
    /// definitions granted the member's object access to. The sync loop
    /// calls it once [`Self::apply_remote_definitions`] has succeeded, so a
    /// device that stops between the two takes the definitions again.
    pub async fn record_definitions_access(&self, server: Option<&str>) -> Result<(), ObjectError> {
        if !self.is_replica() {
            return Err(ObjectError::PermissionDenied);
        }
        if server.is_some_and(|version| version.is_empty() || version.len() > 128) {
            return Err(ObjectError::invalid(
                "access_version",
                "sync.access_version_invalid",
                "an access version is 1 to 128 characters",
            ));
        }
        let mut tx = self.begin().await?;
        let mut access = tx.definitions_access().await?;
        if let Some(server) = server {
            access.server = Some(server.to_owned());
        }
        access.caller = Some(self.caller().access_version());
        tx.set_definitions_access(&access).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Remembers the server change-log position the replica has pulled to
    /// and the metadata version it applied, after the page's records are
    /// stored, so a device that stops resumes from there. A position never
    /// moves back.
    pub async fn record_pull(
        &self,
        position: i64,
        metadata_version: i64,
    ) -> Result<SyncPositions, ObjectError> {
        if !self.is_replica() {
            return Err(ObjectError::PermissionDenied);
        }
        if position < 0 || metadata_version < 0 {
            return Err(ObjectError::invalid(
                "position",
                "sync.position_invalid",
                "positions are zero or more",
            ));
        }
        let mut tx = self.begin().await?;
        let mut positions = tx.sync_positions().await?;
        let followed = positions.metadata_version;
        positions.pulled = Some(positions.pulled.map_or(position, |at| at.max(position)));
        positions.metadata_version = Some(
            positions
                .metadata_version
                .map_or(metadata_version, |at| at.max(metadata_version)),
        );
        tx.set_sync_positions(positions).await?;
        tx.commit().await?;
        if let Some(version) = positions
            .metadata_version
            .filter(|_| positions.metadata_version != followed)
        {
            self.observe(crate::ReplicaEvent::MetadataVersion(version));
        }
        Ok(positions)
    }
}

/// The marker a record that has not reached the server yet pushes with.
/// Its changes coalesce into one create, so a quick action the assistant
/// ran on it stays in the marker only when it is a create action that makes
/// records of this object; an update action run on the new record before
/// its first push would name a write the server never receives, and the
/// server's re-check would refuse the whole record. The create is then
/// marked as a plain assistant create: the server still checks that its
/// policy has assistant access on and the object exposed and writable,
/// which an assistant create of the same values needs anyway.
async fn create_marker(
    tx: &mut dyn ObjectTx,
    object: &ObjectDefinition,
    marker: crate::AssistantMarker,
) -> Result<crate::AssistantMarker, ObjectError> {
    let Some(marked) = &marker.quick_action else {
        return Ok(marker);
    };
    let creates_this = match tx.object_by_api_name(&marked.object).await? {
        Some(owner) => tx.quick_actions(owner.id).await?.into_iter().any(|action| {
            action.name == marked.name
                && action.kind == crate::QuickActionKind::Create
                && action.target_object_id == Some(object.id)
        }),
        None => false,
    };
    Ok(if creates_this {
        marker
    } else {
        crate::AssistantMarker {
            quick_action: None,
            ..marker
        }
    })
}

/// The furthest position from `after` up to which no entry's record has
/// anything left to send.
async fn sent_through(tx: &mut dyn ObjectTx, after: i64) -> Result<i64, ObjectError> {
    let (entries, _) = scan(tx, after).await?;
    let unsent = since_taken(tx, &entries).await?;
    let unsent_at: BTreeSet<i64> = unsent.iter().map(|change| change.position).collect();
    let mut fields: BTreeMap<Uuid, BTreeSet<String>> = BTreeMap::new();
    for change in &unsent {
        fields
            .entry(change.record_id)
            .or_default()
            .extend(change.fields.iter().cloned());
    }
    let mut decided: BTreeMap<Uuid, bool> = BTreeMap::new();
    let mut through = after;
    for change in &entries {
        // An entry the record's server copy already covers has nothing to
        // send.
        if !unsent_at.contains(&change.position) {
            through = change.position;
            continue;
        }
        let waiting = match decided.get(&change.record_id) {
            Some(waiting) => *waiting,
            None => {
                let named = fields.get(&change.record_id).cloned().unwrap_or_default();
                let waiting = pending_for(tx, &FieldSecurity::system(), change.record_id, &named)
                    .await?
                    .is_some();
                decided.insert(change.record_id, waiting);
                waiting
            }
        };
        if waiting {
            break;
        }
        through = change.position;
    }
    Ok(through)
}

/// Up to [`SCAN_MAX`] change-log entries after `after`, oldest first, and
/// whether they reach the end of the log.
async fn scan(tx: &mut dyn ObjectTx, after: i64) -> Result<(Vec<RecordChange>, bool), ObjectError> {
    let mut entries = Vec::new();
    let mut at = after;
    while entries.len() < SCAN_MAX {
        let page = tx.changes(at, PAGE).await?;
        let full = page.len() == usize::from(PAGE);
        let Some(last) = page.last() else {
            return Ok((entries, true));
        };
        at = last.position;
        entries.extend(page);
        if !full {
            return Ok((entries, true));
        }
    }
    // A record seen here may have more changes after the last one read.
    let ended = tx.changes(at, 1).await?.is_empty();
    Ok((entries, ended))
}

/// The entries a record's server copy does not cover yet: those after the
/// position it took that copy at.
async fn since_taken(
    tx: &mut dyn ObjectTx,
    entries: &[RecordChange],
) -> Result<Vec<RecordChange>, ObjectError> {
    let mut through: BTreeMap<Uuid, i64> = BTreeMap::new();
    let mut unsent = Vec::new();
    for change in entries {
        let taken = match through.get(&change.record_id) {
            Some(taken) => *taken,
            None => {
                let taken = tx
                    .remote_version(change.record_id)
                    .await?
                    .map_or(0, |taken| taken.through);
                through.insert(change.record_id, taken);
                taken
            }
        };
        if change.position > taken {
            unsent.push(change.clone());
        }
    }
    Ok(unsent)
}

/// The records changed after `after`, in order of their first change, with
/// every field name their changes name, or [`EVERY_FIELD`] when the log runs
/// on past what was read.
async fn queued(
    tx: &mut dyn ObjectTx,
    after: i64,
) -> Result<Vec<(Uuid, BTreeSet<String>, Vec<RecordChange>)>, ObjectError> {
    let mut order: Vec<Uuid> = Vec::new();
    let mut fields: BTreeMap<Uuid, BTreeSet<String>> = BTreeMap::new();
    let mut changes: BTreeMap<Uuid, Vec<RecordChange>> = BTreeMap::new();
    let (entries, whole) = scan(tx, after).await?;
    for change in since_taken(tx, &entries).await? {
        fields
            .entry(change.record_id)
            .or_insert_with(|| {
                order.push(change.record_id);
                BTreeSet::new()
            })
            .extend(change.fields.iter().cloned());
        changes.entry(change.record_id).or_default().push(change);
    }
    Ok(order
        .into_iter()
        .map(|id| {
            let mut named = fields.remove(&id).unwrap_or_default();
            let mut entries = changes.remove(&id).unwrap_or_default();
            if !whole {
                named.insert(EVERY_FIELD.to_owned());
                // The record's later changes are not read: it goes whole.
                entries.clear();
            }
            (id, named, entries)
        })
        .collect())
}

/// The fields whose every change is a step of its own (ADR 0041 §8): the
/// object's path field (ADR 0037 §2) and the fields its update quick
/// actions set. They move a record through its stages, which history and
/// after-save automations follow on the server.
async fn step_fields(
    tx: &mut dyn ObjectTx,
    object: &ObjectDefinition,
) -> Result<BTreeSet<String>, ObjectError> {
    let mut fields: BTreeSet<String> = object.path_field.iter().cloned().collect();
    for action in tx.quick_actions(object.id).await? {
        if action.kind == crate::QuickActionKind::Update {
            fields.extend(action.presets.keys().cloned());
        }
    }
    Ok(fields)
}

/// How many of a record's unsent changes its first step holds, when they
/// hold more than one step (ADR 0041 §8): a record's changes merge into one
/// update until one changes again a step field (`step_fields`) that an
/// earlier change in the update already changed, which starts the next. So
/// each change of a step field reaches the server as its own update, in the
/// order made, and every other change goes with the step it was made in or
/// after; repeated edits to any other field still merge. An owner change
/// ends the step before it, since it goes as an operation of its own with
/// the record's last update. `None` when everything goes as one.
fn first_step(changes: &[RecordChange], steps: &BTreeSet<String>) -> Option<usize> {
    if steps.is_empty()
        || changes
            .iter()
            .any(|change| change.kind != crate::ChangeKind::Updated)
    {
        return None;
    }
    let mut fields: BTreeSet<&str> = BTreeSet::new();
    let mut end = None;
    for (index, change) in changes.iter().enumerate() {
        let repeats = change
            .fields
            .iter()
            .any(|field| steps.contains(field) && fields.contains(field.as_str()));
        if repeats {
            end = Some(index);
            break;
        }
        fields.extend(change.fields.iter().map(String::as_str));
    }
    let end = end?;
    let end = changes[..end]
        .iter()
        .position(|change| owner_changed(&change.fields.iter().cloned().collect()))
        .unwrap_or(end);
    (end > 0).then_some(end)
}

/// One step of a record's changes, ready to send.
struct Step {
    /// The change-log position it runs through.
    through: i64,
    /// What its changes wrote, as the member may send it.
    values: Map<String, Value>,
}

/// The record's first step (`first_step`), as it can go whole: every value
/// its changes wrote, and none held back. A step whose changes set a lookup
/// to a record that reaches the server only later ends before that change,
/// so the lookup goes with a later update rather than being passed over.
/// `None`, so the record's changes go as one update with its current
/// values, when there is no step, when a change's values were not kept (a
/// queue from before they were), or when nothing in it can be sent.
#[allow(clippy::too_many_arguments)]
async fn plan_step(
    tx: &mut dyn ObjectTx,
    security: &FieldSecurity,
    object: &ObjectDefinition,
    record: &Record,
    changes: &[RecordChange],
    written: &BTreeMap<i64, ChangeValues>,
    steps: &BTreeSet<String>,
    arriving: &BTreeSet<String>,
) -> Result<Option<Step>, ObjectError> {
    let Some(mut count) = first_step(changes, steps) else {
        return Ok(None);
    };
    loop {
        let held = &changes[..count];
        let mut values = Map::new();
        for change in held {
            let Some(found) = written.get(&change.position) else {
                return Ok(None);
            };
            values.extend(found.values.clone());
        }
        let fields: BTreeSet<String> = held
            .iter()
            .flat_map(|change| change.fields.iter().cloned())
            .collect();
        let allowed = record_values(security, object, record, Some(&fields));
        values.retain(|field, _| allowed.contains_key(field));
        if values.is_empty() {
            return Ok(None);
        }
        let (_, held_back) = hold_back(tx, object, values.clone(), arriving).await?;
        if held_back.is_empty() {
            return Ok(held.last().map(|last| Step {
                through: last.position,
                values,
            }));
        }
        let Some(cut) = held.iter().position(|change| {
            written.get(&change.position).is_some_and(|found| {
                found
                    .values
                    .keys()
                    .any(|field| held_back.contains_key(field))
            })
        }) else {
            return Ok(None);
        };
        if cut == 0 {
            return Ok(None);
        }
        count = cut;
    }
}

/// A field's value in a server copy, as a step sends it.
fn remote_value(remote: &RemoteRecord, field: &str) -> Value {
    match field {
        "name" => Value::String(remote.name.clone()),
        crate::values::NOTES => remote.notes.clone().map_or(Value::Null, Value::String),
        _ => remote.values.get(field).cloned().unwrap_or(Value::Null),
    }
}

/// Whether two values are the same, numbers by their value (`1` and `1.0`).
pub(crate) fn same_value(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Number(left), Value::Number(right)) => left.as_f64() == right.as_f64(),
        (Value::Array(left), Value::Array(right)) => {
            left.len() == right.len()
                && left
                    .iter()
                    .zip(right)
                    .all(|(left, right)| same_value(left, right))
        }
        _ => left == right,
    }
}

/// What one of the member's changes on a device wrote, with the device's
/// trusted elapsed time as it made it (ADR 0041 §8), kept until it is
/// pushed.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangeValues {
    /// The fields the change wrote, with their values after it.
    pub values: Map<String, Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trusted: Option<crate::TrustedReading>,
    /// The fields among `values` the member did not write themselves: an
    /// automation run on the device set them. They are sent like any other
    /// while the member may write them, and are never handed back to the
    /// member as something they typed (ADR 0024 §3).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub automatic: BTreeSet<String>,
}

impl ChangeValues {
    pub(crate) fn of(
        record: &Record,
        fields: &[String],
        trusted: Option<&crate::TrustedInstant>,
    ) -> Self {
        let values = fields
            .iter()
            .map(|field| {
                let value = match field.as_str() {
                    "name" => Value::String(record.name.clone()),
                    crate::values::NOTES => record.notes.clone().map_or(Value::Null, Value::String),
                    _ => record.values.get(field).cloned().unwrap_or(Value::Null),
                };
                (field.clone(), value)
            })
            .collect();
        Self {
            values,
            trusted: trusted.map(crate::TrustedReading::from_instant),
            automatic: BTreeSet::new(),
        }
    }
}

/// What a record still has to send, if anything. `fields` names the
/// fields its queued changes touched.
async fn pending_for(
    tx: &mut dyn ObjectTx,
    security: &FieldSecurity,
    record_id: Uuid,
    fields: &BTreeSet<String>,
) -> Result<Option<(ObjectDefinition, Record, Pending)>, ObjectError> {
    let Some(record) = tx.record_by_id(record_id).await? else {
        return Ok(None);
    };
    let Some(object) = tx
        .object_by_id(record.object_id)
        .await?
        .filter(ObjectDefinition::is_active)
    else {
        return Ok(None);
    };
    let deleted = record.deleted_at.is_some();
    let pending = match tx.remote_version(record.id).await? {
        // Made on the device and discarded before it went: nothing to send.
        None if deleted => None,
        None => Some(Pending::Create(record_values(
            security, &object, &record, None,
        ))),
        // The record has changes after the copy it took (the callers pass
        // only those), so a server version that happens to match the local
        // one, as after a step, still leaves them to send.
        Some(RemoteVersion {
            version,
            deleted: false,
            ..
        }) if deleted => Some(Pending::Delete(version)),
        // Changes to a record in the recycle bin on both sides stay local.
        Some(RemoteVersion { deleted: true, .. }) if deleted => None,
        Some(RemoteVersion {
            version,
            deleted: true,
            ..
        }) => Some(Pending::Undelete(version)),
        Some(RemoteVersion { version, .. }) => {
            let values = sendable(tx, security, &object, &record, fields).await?;
            match record.owner_id {
                _ if !values.is_empty() => Some(Pending::Update(version, values)),
                Some(owner) if owner_changed(fields) => Some(Pending::Owner(version, owner)),
                _ => None,
            }
        }
    };
    Ok(pending.map(|pending| (object, record, pending)))
}

/// Whether the queued changes may include an owner change.
fn owner_changed(fields: &BTreeSet<String>) -> bool {
    fields.contains("owner") || fields.contains(EVERY_FIELD)
}

/// The values of `fields` (or every field when `None`) a member may write:
/// the name and stored fields, never formula or roll-up values, which the
/// server computes, and never a field the member may not change (G5), so
/// the server's values of fields they cannot read or write stay as they
/// are. A cleared field sends `null`.
fn record_values(
    security: &FieldSecurity,
    object: &ObjectDefinition,
    record: &Record,
    fields: Option<&BTreeSet<String>>,
) -> Map<String, Value> {
    let wanted = |name: &str| {
        fields.is_none_or(|fields| fields.contains(EVERY_FIELD) || fields.contains(name))
    };
    let mut values = Map::new();
    // A composed name (ADR 0035 G17) is the server's to write from the
    // fields it is made of, which go below; so is a numbered one (ADR 0045
    // E4), which the server numbers.
    if wanted("name") && object.name_from.is_none() && object.name_auto.is_none() {
        values.insert("name".into(), Value::String(record.name.clone()));
    }
    // Notes push only while the object has them (ADR 0051 §4); the server
    // refuses them otherwise.
    if object.notes_enabled && wanted(crate::values::NOTES) {
        match &record.notes {
            Some(notes) => {
                values.insert(crate::values::NOTES.into(), Value::String(notes.clone()));
            }
            None if fields.is_some() => {
                values.insert(crate::values::NOTES.into(), Value::Null);
            }
            None => {}
        }
    }
    for field in object.fields.iter().filter(|field| {
        field.is_active()
            && !matches!(field.field_type, FieldType::Formula | FieldType::Rollup)
            && security.field(field).edit
            && wanted(&field.api_name)
    }) {
        match record.values.get(&field.api_name) {
            Some(value) => {
                values.insert(field.api_name.clone(), value.clone());
            }
            // A new record leaves empty fields out; an edit clears them.
            None if fields.is_some() => {
                values.insert(field.api_name.clone(), Value::Null);
            }
            None => {}
        }
    }
    values
}

/// [`record_values`] for a record's queued changes. When the queue ran past
/// what was read, the record goes whole ([`EVERY_FIELD`]), and a field the
/// device holds no value of is cleared only if the member changed it: one
/// whose values have not arrived, as after it became readable, is left as
/// the server has it.
async fn sendable(
    tx: &mut dyn ObjectTx,
    security: &FieldSecurity,
    object: &ObjectDefinition,
    record: &Record,
    fields: &BTreeSet<String>,
) -> Result<Map<String, Value>, ObjectError> {
    let mut values = record_values(security, object, record, Some(fields));
    if fields.contains(EVERY_FIELD) {
        let changed = tx.replica_bases(record.id).await?;
        values.retain(|name, value| {
            !value.is_null() || fields.contains(name) || changed.contains_key(name)
        });
    }
    Ok(values)
}

/// Splits off lookups to records made on the device that are not on the
/// server yet and are not created earlier in this batch.
async fn hold_back(
    tx: &mut dyn ObjectTx,
    object: &ObjectDefinition,
    mut values: Map<String, Value>,
    arriving: &BTreeSet<String>,
) -> Result<(Map<String, Value>, Map<String, Value>), ObjectError> {
    let mut held_back = Map::new();
    for field in object.fields.iter().filter(|field| {
        field.is_active() && matches!(field.field_type, FieldType::Lookup | FieldType::RelatedTo)
    }) {
        let Some(target) = values.get(&field.api_name).and_then(Value::as_str) else {
            continue;
        };
        if arriving.contains(target) {
            continue;
        }
        let Some(found) = tx.record_by_public_id(target).await? else {
            continue;
        };
        if found.deleted_at.is_none() && tx.remote_version(found.id).await?.is_none() {
            if let Some(value) = values.remove(&field.api_name) {
                held_back.insert(field.api_name.clone(), value);
            }
        }
    }
    Ok((values, held_back))
}
