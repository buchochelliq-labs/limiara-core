//! The engine's recycle bin (ADR 0035 G2 and G3).
//!
//! **Purge (G2).** A record stays in the recycle bin for
//! [`RECYCLE_BIN_RETENTION`] (15 days, as Contacts and ADR 0014 §5), then a
//! per-workspace job removes it for good: the record with its pivots,
//! search terms, shares, history, change-log rows and kept cleared lookups.
//! The job runs as the platform ([`ObjectCaller::system`]) through the
//! store, so the workspace's row-level security still scopes every
//! statement. It works in bounded batches, each its own transaction, and
//! stops after a time budget; a later pass carries on, and a pass with
//! nothing due changes nothing. A record undeleted while the purge runs is
//! never purged: each record is claimed with a write that checks it is
//! still in the bin, and an undelete that commits first wins.
//!
//! What a purge leaves: audit entries and published events are evidence and
//! stay (migrations and purges never rewrite evidence). Each batch writes
//! one audit entry for the workspace, `records.recycle_bin.purged`, naming
//! the records it removed by object, and one
//! `platform.objects.record-purged.v1` event per record, so consumers keyed
//! on a record (read models, search, integrations) drop it as they would on
//! any other record event. Records elsewhere that still pointed at a purged
//! record lose that value, as a system edit with its own `updated` event,
//! history entry and change-log entry; details of a purged master are
//! purged with it, since they could never be restored.
//!
//! **A plugin that is turned off** hides its objects and their recycle bins,
//! so the purge passes over their records, and over every record in the bin
//! tied to one of those as master or detail, until the plugin is on again.
//! The rule is the store's ([`ObjectTx::held_in_bin`]). A run reads what is
//! held once, before its first batch and outside any write transaction, and
//! each batch asks again, in its own transaction, about the records it is
//! about to remove ([`PurgeRun`]), so a plugin turned off meanwhile is
//! respected and one turned on waits for the next run.
//!
//! **A member deleting for good or emptying the bin** (ADR 0056 §5,
//! [`crate::bin_removal`]) removes records the same way, through
//! [`ObjectService::remove_claimed`], under an audit action of its own that
//! names them.
//!
//! **A workspace kept only on a device** has no worker: the app purges it
//! through [`ObjectService::purge_own_batch`], under the removal date
//! ([`crate::removal_date`]).
//!
//! **Restoring cleared lookups (G3).** Deleting a record clears the lookups
//! that point to it, as before; each cleared value is now kept with the
//! referencing record's version. Undeleting the record puts each value back
//! where the referencing record is live and has not written that field
//! since, as a versioned system edit: `system` source in history, a
//! change-log entry and a `record-updated` event, as for any update.
//! Validation rules and automations do not run for it, as they do not for
//! the clear. The rest are skipped, counted and named in the audit entry.
//! What was kept goes once the record is undeleted or purged.

use crate::events::{Change, EvidenceContext, RECORD_PURGED_V1};
use crate::service::{MutationContext, ObjectService};
use crate::{
    FieldType, HistoryKind, ObjectCaller, ObjectDefinition, ObjectError, ObjectStore, ObjectTx,
    Record, ENGINE_CONTEXT,
};
use chrono::{DateTime, TimeDelta, Utc};
use platform_audit::AuditEvent;
use platform_events::EventEnvelope;
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;

/// How long a deleted record stays in the recycle bin before the purge
/// removes it (ADR 0014 §5, ADR 0035 G2). An engine constant: there is no
/// per-workspace setting.
pub const RECYCLE_BIN_RETENTION: TimeDelta = TimeDelta::days(15);
/// The window in days, as the API and pages state it.
pub const RECYCLE_BIN_RETENTION_DAYS: i64 = 15;
/// Records purged per transaction.
pub const PURGE_BATCH: u32 = 100;
/// How long one workspace's purge pass may run before it hands over; the
/// next pass carries on.
pub const PURGE_BUDGET: Duration = Duration::from_secs(30);
/// The audit action of a purge batch.
pub const PURGED_ACTION: &str = "records.recycle_bin.purged";
/// The audit action naming the cleared lookups an undelete did not restore.
pub const LOOKUPS_SKIPPED_ACTION: &str = "records.lookups.restore_skipped";

/// A lookup value that deleting a record cleared on another record (G3).
#[derive(Debug, Clone, PartialEq)]
pub struct ClearedLookup {
    /// The record whose deletion cleared it.
    pub deleted_record_id: Uuid,
    /// The referencing record.
    pub record_id: Uuid,
    pub field_id: Uuid,
    /// The value cleared: the deleted record's public id.
    pub value: Value,
    /// The referencing record's version just after the clear.
    pub cleared_version: i64,
    /// Whether the field was written since.
    pub changed: bool,
    pub cleared_at: DateTime<Utc>,
}

/// Why an undelete did not restore a cleared lookup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SkipReason {
    /// The referencing record wrote the field after it was cleared.
    Changed,
    /// The referencing record is in the recycle bin.
    Deleted,
    /// The field, or the referencing object, is no longer in service.
    FieldRemoved,
    /// Putting it back would make a cycle, or a chain deeper than the
    /// limit, in a hierarchy lookup (ADR 0045 E3).
    Hierarchy,
}

impl SkipReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Changed => "changed",
            Self::Deleted => "deleted",
            Self::FieldRemoved => "field_removed",
            Self::Hierarchy => "hierarchy",
        }
    }
}

/// What undeleting a record did with the lookups its deletion cleared.
/// Counts only: the member may not be able to read the records involved.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct LookupRestore {
    pub restored: usize,
    /// Skipped links by reason.
    pub skipped: BTreeMap<SkipReason, usize>,
}

impl LookupRestore {
    pub fn skipped_total(&self) -> usize {
        self.skipped.values().sum()
    }

    pub(crate) fn add(&mut self, other: LookupRestore) {
        self.restored += other.restored;
        for (reason, count) in other.skipped {
            *self.skipped.entry(reason).or_default() += count;
        }
    }
}

/// Records looked at in one read for a batch.
const PURGE_WINDOW: u32 = 500;
/// Such reads in one batch, so that a bin full of held records does not
/// keep one write transaction open.
const PURGE_WINDOWS: u32 = 10;

/// What one purge pass over a workspace carries from batch to batch.
#[derive(Debug)]
pub struct PurgeRun {
    id: Uuid,
    /// Batches that removed records.
    batches: u32,
    /// The last record looked at, in the order of deletion.
    after: Option<(DateTime<Utc>, Uuid)>,
    /// Records the pass leaves alone; `None` before they were read.
    held: Option<BTreeSet<Uuid>>,
    /// See [`PurgeRun::may_have_removed`].
    pub(crate) may_have_removed: bool,
}

impl PurgeRun {
    pub fn new() -> Self {
        Self {
            id: Uuid::now_v7(),
            batches: 0,
            after: None,
            held: None,
            may_have_removed: false,
        }
    }

    /// Whether the last batch of [`ObjectService::purge_own_batch`] removed
    /// something for good, or was given up or failed when it may have: the
    /// commit it was making can have been made without its answer.
    pub fn may_have_removed(&self) -> bool {
        self.may_have_removed
    }

    /// What the run leaves alone, read by [`ObjectService::prepare_purge`].
    pub(crate) fn into_held(self) -> BTreeSet<Uuid> {
        self.held.unwrap_or_default()
    }

    pub(crate) fn is_ready(&self) -> bool {
        self.held.is_some()
    }
}

impl Default for PurgeRun {
    fn default() -> Self {
        Self::new()
    }
}

/// What one workspace's purge pass did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PurgeOutcome {
    /// Records removed.
    pub purged: u64,
    /// Files erased, where the workspace keeps any.
    pub files: u64,
    /// Transactions that removed records.
    pub batches: u32,
    /// Whether the pass reached the end of what was due; false when it
    /// stopped at its time budget.
    pub complete: bool,
}

impl ObjectService {
    /// Keeps a lookup value that deleting `deleted` cleared on `child`,
    /// now at `child_version` (G3). A replica keeps none: the server
    /// restores the values and the replica takes them with the pull.
    pub(crate) async fn keep_cleared_lookup(
        &self,
        tx: &mut dyn ObjectTx,
        deleted: &Record,
        child: &Record,
        field_id: Uuid,
    ) -> Result<(), ObjectError> {
        if self.is_replica() {
            return Ok(());
        }
        tx.put_cleared_lookup(&ClearedLookup {
            deleted_record_id: deleted.id,
            record_id: child.id,
            field_id,
            value: Value::String(deleted.public_id.clone()),
            cleared_version: child.version,
            changed: false,
            cleared_at: child.updated_at,
        })
        .await
    }

    /// Marks kept cleared lookups of `record`'s changed reference fields
    /// as changed since (G3).
    pub(crate) async fn note_reference_writes(
        &self,
        tx: &mut dyn ObjectTx,
        object: &ObjectDefinition,
        record: &Record,
        changed: &[String],
    ) -> Result<(), ObjectError> {
        if self.is_replica() {
            return Ok(());
        }
        let fields: Vec<Uuid> = object
            .fields
            .iter()
            .filter(|field| field.field_type.holds_reference() && changed.contains(&field.api_name))
            .map(|field| field.id)
            .collect();
        if fields.is_empty() {
            return Ok(());
        }
        tx.mark_cleared_lookups_changed(record.id, &fields).await
    }

    /// Puts back the lookup values deleting `restored` cleared, where the
    /// referencing record is live and has not written the field since, and
    /// forgets them all (G3). Each restore is a system edit of its own.
    pub(crate) async fn restore_cleared_lookups(
        &self,
        tx: &mut dyn ObjectTx,
        restored: &Record,
        context: MutationContext,
    ) -> Result<LookupRestore, ObjectError> {
        let mut report = LookupRestore::default();
        if self.is_replica() {
            return Ok(report);
        }
        let kept = tx.cleared_lookups(restored.id).await?;
        if kept.is_empty() {
            return Ok(report);
        }
        let system = context.with_source(crate::MutationSource::system());
        let mut objects: BTreeMap<Uuid, Option<ObjectDefinition>> = BTreeMap::new();
        let mut skipped = Vec::new();
        for lookup in kept {
            let Some(child) = tx.record_by_id(lookup.record_id).await? else {
                continue;
            };
            let owner = match objects.get(&child.object_id) {
                Some(owner) => owner.clone(),
                None => {
                    let owner = tx
                        .object_by_id(child.object_id)
                        .await?
                        .filter(ObjectDefinition::is_active);
                    objects.insert(child.object_id, owner.clone());
                    owner
                }
            };
            let field = owner.as_ref().and_then(|owner| {
                owner
                    .fields
                    .iter()
                    .find(|field| field.id == lookup.field_id && field.is_active())
                    .cloned()
            });
            let (Some(owner), Some(field)) = (owner, field) else {
                skipped.push((child.public_id.clone(), None, SkipReason::FieldRemoved));
                continue;
            };
            let reason = if child.deleted_at.is_some() {
                Some(SkipReason::Deleted)
            } else if lookup.changed || child.values.contains_key(&field.api_name) {
                Some(SkipReason::Changed)
            } else {
                None
            };
            // The tree may have changed while the record was in the bin.
            let reason = match reason {
                None if field.hierarchy => {
                    Self::hierarchy_problem(tx, &owner, &field, child.id, restored.id)
                        .await?
                        .map(|_| SkipReason::Hierarchy)
                }
                reason => reason,
            };
            if let Some(reason) = reason {
                skipped.push((child.public_id.clone(), Some(field.api_name), reason));
                continue;
            }
            self.write_reference(
                tx,
                &owner,
                child,
                &field.api_name,
                Some(lookup.value.clone()),
                system,
            )
            .await?;
            report.restored += 1;
        }
        tx.forget_cleared_lookups(restored.id).await?;
        for (_, _, reason) in &skipped {
            *report.skipped.entry(*reason).or_default() += 1;
        }
        if !skipped.is_empty() {
            let EvidenceContext {
                tenant_id,
                actor_id,
                correlation_id,
                causation_id,
                ..
            } = self.evidence(system);
            let links: Vec<Value> = skipped
                .iter()
                .map(|(record, field, reason)| {
                    json!({"record": record, "field": field, "reason": reason.as_str()})
                })
                .collect();
            tx.append_audit(&AuditEvent::with_context(
                Some(tenant_id),
                actor_id,
                correlation_id,
                causation_id,
                LOOKUPS_SKIPPED_ACTION,
                format!("record:{}", restored.public_id),
                json!({"restored": report.restored, "skipped": links, "source": crate::MutationSource::system()}),
            ))
            .await?;
        }
        Ok(report)
    }

    /// Writes one reference field of `child` as a system edit: the next
    /// version, fresh pivots, a change-log entry and event, and history.
    /// `None` clears it.
    pub(crate) async fn write_reference(
        &self,
        tx: &mut dyn ObjectTx,
        owner: &ObjectDefinition,
        mut child: Record,
        field_api: &str,
        value: Option<Value>,
        context: MutationContext,
    ) -> Result<Record, ObjectError> {
        let before = child.clone();
        let version = child.version;
        match value {
            Some(value) => child.values.insert(field_api.to_owned(), value),
            None => child.values.remove(field_api),
        };
        self.stamp(&mut child);
        if !tx.update_record(&child, version).await? {
            return Err(ObjectError::VersionConflict);
        }
        let references = crate::service::current_references(tx, owner, &child).await?;
        tx.replace_index(
            child.id,
            &crate::service::stored_index(
                owner,
                &child,
                &references,
                &crate::formula_fields::stored_formulas(owner),
            ),
        )
        .await?;
        let changed = [field_api.to_owned()];
        self.record_change(tx, context, Change::RecordUpdated(owner, &child, &changed))
            .await?;
        self.track(
            tx,
            owner,
            Some(&before),
            &child,
            HistoryKind::Changed,
            context,
        )
        .await?;
        Ok(child)
    }
}

/// Purges one workspace's records that went to the recycle bin more than
/// [`RECYCLE_BIN_RETENTION`] before `now`, in batches of [`PURGE_BATCH`],
/// until nothing is due or `budget` is spent.
pub async fn purge_recycle_bin(
    store: Arc<dyn ObjectStore>,
    tenant_id: Uuid,
    now: DateTime<Utc>,
    budget: Duration,
) -> Result<PurgeOutcome, ObjectError> {
    let started = std::time::Instant::now();
    let cutoff = now - RECYCLE_BIN_RETENTION;
    let service = ObjectService::new(store, ObjectCaller::system(tenant_id));
    let mut run = PurgeRun::new();
    service.prepare_purge(&mut run).await?;
    let mut outcome = PurgeOutcome::default();
    loop {
        let (purged, files, more) = service.purge_batch(cutoff, &mut run).await?;
        if purged > 0 {
            outcome.purged += purged;
            outcome.files += files;
            outcome.batches += 1;
        }
        if !more {
            outcome.complete = true;
            return Ok(outcome);
        }
        if started.elapsed() >= budget {
            return Ok(outcome);
        }
    }
}

impl ObjectService {
    /// Reads what `run` leaves alone, without keeping a writer waiting.
    pub(crate) async fn prepare_purge(&self, run: &mut PurgeRun) -> Result<(), ObjectError> {
        let mut tx = self.begin_read().await?;
        run.held = Some(if tx.hides_objects().await? {
            tx.held_in_bin().await?
        } else {
            BTreeSet::new()
        });
        Ok(())
    }

    /// The next records of `run` to remove, and whether more may be due.
    async fn next_to_purge(
        tx: &mut dyn ObjectTx,
        cutoff: DateTime<Utc>,
        run: &mut PurgeRun,
    ) -> Result<(Vec<Uuid>, bool), ObjectError> {
        let held = run.held.as_mut().ok_or(ObjectError::Invariant)?;
        let mut going = Vec::new();
        let mut more = true;
        for _ in 0..PURGE_WINDOWS {
            let window = tx.purge_candidates(cutoff, run.after, PURGE_WINDOW).await?;
            more = window.len() == PURGE_WINDOW as usize;
            for (id, deleted_at) in window {
                if going.len() == PURGE_BATCH as usize {
                    more = true;
                    break;
                }
                run.after = Some((deleted_at, id));
                if !held.contains(&id) {
                    going.push(id);
                }
            }
            if !more || going.len() == PURGE_BATCH as usize {
                break;
            }
        }
        // A plugin may have been turned off since the run read what is held.
        if !going.is_empty() && tx.hides_objects().await? {
            Self::hold_newly_hidden(tx, &going, held).await?;
            going.retain(|id| !held.contains(id));
        }
        Ok((going, more))
    }

    /// Adds to `held` those of `ids`, and of the records in the bin tied to
    /// them, that are held now, by following the ties from `ids` alone.
    pub(crate) async fn hold_newly_hidden(
        tx: &mut dyn ObjectTx,
        ids: &[Uuid],
        held: &mut BTreeSet<Uuid>,
    ) -> Result<(), ObjectError> {
        let mut ties: BTreeMap<Uuid, Vec<Uuid>> = BTreeMap::new();
        let mut found = Vec::new();
        let mut seen: BTreeSet<Uuid> = ids.iter().copied().collect();
        let mut asking = ids.to_vec();
        while !asking.is_empty() {
            let mut next = Vec::new();
            for tie in tx.bin_ties(&asking).await? {
                if tie.hidden {
                    found.push(tie.record);
                }
                let Some(other) = tie.other else { continue };
                ties.entry(other).or_default().push(tie.record);
                ties.entry(tie.record).or_default().push(other);
                if held.contains(&other) {
                    found.push(other);
                } else if seen.insert(other) {
                    next.push(other);
                }
            }
            asking = next;
        }
        while let Some(id) = found.pop() {
            held.insert(id);
            for tied in ties.remove(&id).unwrap_or_default() {
                if !held.contains(&tied) {
                    found.push(tied);
                }
            }
        }
        Ok(())
    }

    /// One purge transaction: up to [`PURGE_BATCH`] due records, with the
    /// details that go with them. Returns how many records and
    /// files went and whether more may be due.
    async fn purge_batch(
        &self,
        cutoff: DateTime<Utc>,
        run: &mut PurgeRun,
    ) -> Result<(u64, u64, bool), ObjectError> {
        let mut tx = self.begin().await?;
        let (purged, more) = self
            .purge_batch_in(tx.as_mut(), cutoff, run, Utc::now())
            .await?;
        let files = tx.files_erased();
        tx.commit().await?;
        Ok((purged, files, more))
    }

    /// [`purge_batch`](Self::purge_batch) inside a caller's transaction,
    /// which commits it.
    pub(crate) async fn purge_batch_in(
        &self,
        tx: &mut dyn ObjectTx,
        cutoff: DateTime<Utc>,
        pass: &mut PurgeRun,
        purged_at: DateTime<Utc>,
    ) -> Result<(u64, bool), ObjectError> {
        let (candidates, more) = Self::next_to_purge(tx, cutoff, pass).await?;
        let run = pass.id;
        let context = MutationContext {
            causation_id: Some(run),
            ..MutationContext::new(run)
        }
        .with_source(crate::MutationSource::system());
        let mut claimed = ClaimedRecords::default();
        // The latest deletion first, as details go after their master.
        for id in candidates.into_iter().rev() {
            if claimed.holds(id) {
                continue;
            }
            if let Some(taken) = claimed.claim(tx, id, Some(cutoff), None).await? {
                claimed.add(taken);
            }
        }
        if claimed.is_empty() {
            return Ok((0, more));
        }
        let removal = Removal {
            correlation_id: run,
            causation_id: Some(run),
            actor: None,
            action: PURGED_ACTION,
            count: "purged",
            source: Some(crate::MutationSource::system()),
            at: purged_at,
            evidence: json!({
                "deleted_before": cutoff,
                "retention_days": RECYCLE_BIN_RETENTION_DAYS,
                "batch": pass.batches + 1,
            }),
        };
        let removed = self
            .remove_claimed(tx, &mut claimed, context, removal)
            .await?;
        pass.batches += 1;
        Ok((removed.records, more))
    }

    /// Removes what was claimed for good: links to it from records that
    /// stay, the records with all the store keeps of them, and the evidence,
    /// one event for each record and one audit entry. The purge, deleting
    /// for good and emptying the bin all end here.
    pub(crate) async fn remove_claimed(
        &self,
        tx: &mut dyn ObjectTx,
        claimed: &mut ClaimedRecords,
        context: MutationContext,
        removal: Removal,
    ) -> Result<Removed, ObjectError> {
        let system = context.with_source(crate::MutationSource::system());
        let mut edited = Vec::new();
        for link in std::mem::take(&mut claimed.links) {
            if claimed.holds(link.record) {
                continue;
            }
            // Held first, so that no edit comes between the read and the
            // write.
            tx.lock_record(link.record, true).await?;
            let Some(record) = tx.record_by_id(link.record).await? else {
                continue;
            };
            let Some(owner) = object_of(tx, &mut claimed.objects, record.object_id).await? else {
                continue;
            };
            // Pointed elsewhere since it was read, the link is another one.
            if record.values.get(&link.field).and_then(Value::as_str) == Some(&link.target) {
                let (id, before) = (record.id, record.version);
                let after = self
                    .write_reference(tx, &owner, record, &link.field, None, system)
                    .await?
                    .version;
                edited.push((id, before, after));
            }
        }
        let ids: Vec<Uuid> = claimed.records.keys().copied().collect();
        let records = tx.purge_records(&ids).await?;
        if records != ids.len() as u64 {
            return Err(ObjectError::Invariant);
        }
        let mut by_object: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for record in claimed.records.values() {
            let api_name = object_of(tx, &mut claimed.objects, record.object_id)
                .await?
                .ok_or(ObjectError::Invariant)?
                .api_name;
            let mut payload = json!({
                "object": api_name,
                "entity_id": record.public_id,
                "version": record.version,
                "deleted_at": record.deleted_at,
                "purged_at": removal.at,
            });
            if let (Some(source), Some(payload)) = (removal.source, payload.as_object_mut()) {
                payload.insert("source".into(), json!(source.kind));
            }
            let event = EventEnvelope::with_context(
                RECORD_PURGED_V1,
                ENGINE_CONTEXT,
                self.caller().tenant_id(),
                removal.actor,
                removal.correlation_id,
                removal.causation_id,
                payload,
            );
            tx.append_event(&event).await?;
            by_object
                .entry(api_name)
                .or_default()
                .push(record.public_id.clone());
        }
        let mut metadata = removal.evidence;
        if let Some(metadata) = metadata.as_object_mut() {
            metadata.insert(removal.count.into(), json!(records));
            metadata.insert("records".into(), json!(by_object));
            metadata.insert("cleared_references".into(), json!(edited.len()));
            if let Some(source) = removal.source {
                metadata.insert("source".into(), json!(source));
            }
        }
        let mut audit = AuditEvent::with_context(
            Some(self.caller().tenant_id()),
            removal.actor,
            removal.correlation_id,
            removal.causation_id,
            removal.action,
            "recycle_bin".to_owned(),
            metadata,
        );
        audit.occurred_at = removal.at;
        tx.append_audit(&audit).await?;
        tx.note_purge().await?;
        Ok(Removed { records, edited })
    }
}

/// Who removes records for good, and what the evidence says of it.
pub(crate) struct Removal {
    pub correlation_id: Uuid,
    pub causation_id: Option<Uuid>,
    pub actor: Option<Uuid>,
    /// The audit action.
    pub action: &'static str,
    /// What the audit entry calls the number of records.
    pub count: &'static str,
    pub source: Option<crate::MutationSource>,
    pub at: DateTime<Utc>,
    /// What else the audit entry holds: an object, never names or values.
    pub evidence: Value,
}

/// What [`ObjectService::remove_claimed`] did.
pub(crate) struct Removed {
    pub records: u64,
    /// Records that stay and lost a link, with their versions before and
    /// after.
    pub edited: Vec<(Uuid, i64, i64)>,
}

/// A lookup of a record to one that is going.
struct Link {
    record: Uuid,
    field: String,
    /// The public id of the one that is going.
    target: String,
}

/// A record claimed with the details that go with it, none added yet.
pub(crate) struct Taken {
    /// The record itself first.
    pub records: Vec<Record>,
    links: Vec<Link>,
    /// A detail that must not go with it: in use, or deleted after the
    /// moment asked for.
    pub barred: bool,
}

/// Records held for removal in one transaction.
#[derive(Default)]
pub(crate) struct ClaimedRecords {
    records: BTreeMap<Uuid, Record>,
    links: Vec<Link>,
    objects: BTreeMap<Uuid, Option<ObjectDefinition>>,
}

impl ClaimedRecords {
    pub fn holds(&self, id: Uuid) -> bool {
        self.records.contains_key(&id)
    }

    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    pub fn len(&self) -> usize {
        self.records.len()
    }

    pub fn records(&self) -> impl Iterator<Item = &Record> {
        self.records.values()
    }

    pub fn add(&mut self, taken: Taken) {
        self.links.extend(taken.links);
        self.records
            .extend(taken.records.into_iter().map(|record| (record.id, record)));
    }

    /// Holds `id`, if it is still in the bin and went there before `before`,
    /// and every detail of it in the bin: a detail cannot outlive its
    /// master, whenever it was deleted. One deleted at `barred_from` or
    /// later bars it instead. `None` when the record is not in the bin.
    pub async fn claim(
        &mut self,
        tx: &mut dyn ObjectTx,
        id: Uuid,
        before: Option<DateTime<Utc>>,
        barred_from: Option<DateTime<Utc>>,
    ) -> Result<Option<Taken>, ObjectError> {
        let mut taken = Taken {
            records: Vec::new(),
            links: Vec::new(),
            barred: false,
        };
        let mut seen = BTreeSet::from([id]);
        let mut pending = vec![(id, before)];
        while let Some((id, before)) = pending.pop() {
            if !tx.claim_purge(id, before).await? {
                // A detail that left the bin since it was read.
                taken.barred |= seen.len() > 1 && tx.record_by_id(id).await?.is_some();
                continue;
            }
            let Some(record) = tx.record_by_id(id).await? else {
                continue;
            };
            for (field_id, referencing_id) in tx.referencing_all(id).await? {
                if self.holds(referencing_id) || referencing_id == id {
                    continue;
                }
                let Some(child) = tx.record_by_id(referencing_id).await? else {
                    continue;
                };
                let Some(owner) = object_of(tx, &mut self.objects, child.object_id).await? else {
                    continue;
                };
                let Some(field) = owner.fields.iter().find(|field| field.id == field_id) else {
                    continue;
                };
                if field.field_type != FieldType::MasterDetail {
                    taken.links.push(Link {
                        record: child.id,
                        field: field.api_name.clone(),
                        target: record.public_id.clone(),
                    });
                } else if let Some(deleted_at) = child.deleted_at {
                    taken.barred |= barred_from.is_some_and(|from| deleted_at >= from);
                    if seen.insert(child.id) {
                        pending.push((child.id, None));
                    }
                } else {
                    // What is left live of a deleted object is out of reach
                    // and keeps nothing.
                    taken.barred |= owner.is_active() && field.is_active();
                }
            }
            taken.records.push(record);
        }
        Ok((!taken.records.is_empty()).then_some(taken))
    }
}

/// An object by id, active or not, cached for the batch.
async fn object_of(
    tx: &mut dyn ObjectTx,
    cache: &mut BTreeMap<Uuid, Option<ObjectDefinition>>,
    id: Uuid,
) -> Result<Option<ObjectDefinition>, ObjectError> {
    if let Some(found) = cache.get(&id) {
        return Ok(found.clone());
    }
    let found = tx.object_by_id(id).await?;
    cache.insert(id, found.clone());
    Ok(found)
}
