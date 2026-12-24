//! Sync conflicts held for the member's review (ADR 0036 slice 2, ADR 0041
//! §8). When a push meets a version conflict, or a pull meets the member's
//! unpushed edits, and some field needs the member's choice, the sync loop
//! holds the server's copy here. The member reviews each conflicted record
//! field by field, with the value both sides started from, the server's
//! (the office's) and their own, and settles it: keep theirs, take the
//! office's, or choose per field. Settling is [`ObjectService::settle`]: the
//! replica takes the server's copy and makes the changes the member keeps
//! again as their own edits, which push through the normal path, where the
//! server checks permissions, validation and sharing again and audits them.
//!
//! Only what the member may read now is reviewed: a field they cannot read,
//! or that the object hides from them, is never returned, and its conflict
//! settles to the office's value; the review counts such conflicts so the
//! member is told some changes are dropped (ADR 0036 §5.5). What the member
//! may keep is worked out against the record as it is once the office's
//! copy is taken (its owner, sharing and field access now): a change they
//! may no longer make, conflicting or not, is dropped and reported, so a
//! settle never fails on it, and taking the office's copy always settles.
//!
//! A record the member can no longer read (reassigned, unshared, its object
//! gone) is reviewed only as "no longer available", without any of its
//! values: the replica empties the held copy when the record leaves it. The
//! member's unsent changes to such a record are not kept here, and were not
//! sent; keeping them for the member is the device drafts' (ADR 0036 slice
//! 3).

use crate::local_drafts::LEASE_EXPIRED;
use crate::replica::{Choices, DeleteConflict, FieldConflict, RemoteRecord, SettleOptions, Side};
use crate::service::{MutationContext, ObjectService};
use crate::{FieldType, ObjectDefinition, ObjectError, ObjectTx, Record};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

/// No conflict is held for that record.
pub const CONFLICT_NOT_HELD: &str = "sync.conflict_not_held";
/// The record is no longer available to the member; the conflict can only
/// be dismissed.
pub const CONFLICT_UNAVAILABLE: &str = "sync.conflict_unavailable";
/// The record is still available; its conflict is settled, not dismissed.
pub const CONFLICT_AVAILABLE: &str = "sync.conflict_available";
/// A per-field choice names a field that is not in conflict, or misses one
/// that is.
pub const CHOICE_INVALID: &str = "sync.choice_invalid";

/// A held conflict as the replica stores it.
#[derive(Debug, Clone, PartialEq)]
pub struct HeldConflictRow {
    /// The local record's id.
    pub record_id: Uuid,
    pub object: String,
    pub public_id: String,
    /// The server's copy, or `None` once the record left the replica.
    pub remote: Option<Value>,
    /// When the conflict was first held.
    pub held_at: DateTime<Utc>,
}

/// The server's copy as it is kept.
#[derive(Debug, Serialize, Deserialize)]
struct StoredRemote {
    public_id: String,
    name: String,
    notes: Option<String>,
    owner_id: Option<Uuid>,
    values: Map<String, Value>,
    version: i64,
    created_at: DateTime<Utc>,
    created_by: Option<Uuid>,
    updated_at: DateTime<Utc>,
    updated_by: Option<Uuid>,
    touched_at: DateTime<Utc>,
    archived_at: Option<DateTime<Utc>>,
    deleted_at: Option<DateTime<Utc>>,
    /// Absent from copies kept before there was one.
    #[serde(default)]
    deleted_by: Option<Uuid>,
}

impl From<&RemoteRecord> for StoredRemote {
    fn from(remote: &RemoteRecord) -> Self {
        Self {
            public_id: remote.public_id.clone(),
            name: remote.name.clone(),
            notes: remote.notes.clone(),
            owner_id: remote.owner_id,
            values: remote.values.clone(),
            version: remote.version,
            created_at: remote.created_at,
            created_by: remote.created_by,
            updated_at: remote.updated_at,
            updated_by: remote.updated_by,
            touched_at: remote.touched_at,
            archived_at: remote.archived_at,
            deleted_at: remote.deleted_at,
            deleted_by: remote.deleted_by,
        }
    }
}

impl From<StoredRemote> for RemoteRecord {
    fn from(stored: StoredRemote) -> Self {
        Self {
            public_id: stored.public_id,
            name: stored.name,
            notes: stored.notes,
            owner_id: stored.owner_id,
            values: stored.values,
            version: stored.version,
            created_at: stored.created_at,
            created_by: stored.created_by,
            updated_at: stored.updated_at,
            updated_by: stored.updated_by,
            touched_at: stored.touched_at,
            archived_at: stored.archived_at,
            deleted_at: stored.deleted_at,
            deleted_by: stored.deleted_by,
        }
    }
}

/// A conflict held for the member, as they may see it.
#[derive(Debug, Clone, PartialEq)]
pub struct HeldConflict {
    pub object: String,
    pub public_id: String,
    pub held_at: DateTime<Utc>,
    /// What the member reviews, or `None` when the record is no longer
    /// available to them: then nothing of it is shown.
    pub review: Option<ConflictReview>,
    /// For a record no longer available: the member's `kept` draft holding
    /// their unsent changes, when the record's own departure kept one
    /// (ADR 0036 §10), and only then.
    pub kept_draft: Option<Uuid>,
}

/// A settled conflict, with the member's changes that were not kept.
#[derive(Debug, Clone, PartialEq)]
pub struct SettledConflict {
    pub record: Record,
    /// Changes dropped because the member may no longer make them, by the
    /// field's label (`None` for `name`, `notes` and `owner`, named by the
    /// field) or `deleted` for a deletion.
    pub dropped: Vec<DroppedChange>,
    /// Changes dropped to fields the member may no longer read: counted,
    /// never named.
    pub hidden: usize,
}

/// A change of the member's that a settle did not keep.
#[derive(Debug, Clone, PartialEq)]
pub struct DroppedChange {
    pub field: String,
    pub label: Option<String>,
}

/// One conflicted record, with only what the member may read.
#[derive(Debug, Clone, PartialEq)]
pub struct ConflictReview {
    pub object_label: String,
    /// The object's label for the name field.
    pub name_label: String,
    /// The record's name on the device.
    pub name: String,
    /// When and by whom the server's copy was last saved.
    pub office_updated_at: DateTime<Utc>,
    pub office_updated_by: Option<Uuid>,
    /// The fields both sides changed, that the member may read.
    pub fields: Vec<ReviewedField>,
    /// Conflicts on fields the member may no longer read: they settle to
    /// the office's value, and are counted, never named (ADR 0036 §5.5).
    pub hidden: usize,
    pub deletion: Option<DeleteConflict>,
}

/// A conflicted field the member may read.
#[derive(Debug, Clone, PartialEq)]
pub struct ReviewedField {
    /// `base` is where both started, `server` the office's value and
    /// `local` the member's.
    pub conflict: FieldConflict,
    /// The field's label; `None` for `name`, `notes` and `owner`.
    pub label: Option<String>,
    pub field_type: Option<FieldType>,
    /// For a lookup: the object it points at.
    pub reference_object: Option<String>,
    /// Whether the member may still change it, once the office's copy is
    /// taken. A field they may not keeps the office's value whatever they
    /// choose.
    pub editable: bool,
}

/// How the member settles a conflicted record.
#[derive(Debug, Clone, PartialEq)]
pub enum ConflictChoice {
    /// Their own value for every conflicted field.
    Mine,
    /// The office's value for every conflicted field.
    Office,
    /// One side per conflicted field the member may read; every one of
    /// them, and no other.
    Fields(BTreeMap<String, Side>),
}

/// Which of a record's held conflicts a call means, when it has two.
#[derive(Clone, Copy)]
enum Held {
    /// The one for the local record now on the device: settling.
    Current,
    /// One for a local record that left: removing its card.
    Departed,
}

impl ObjectService {
    /// Holds the server's copy of a record for the member's review, when a
    /// merge needs their choice. The sync loop calls it. Replica only.
    pub async fn hold_conflict(
        &self,
        api_name: &str,
        remote: &RemoteRecord,
    ) -> Result<(), ObjectError> {
        if !self.is_replica() {
            return Err(ObjectError::PermissionDenied);
        }
        let mut tx = self.begin().await?;
        let object = self.active_object(tx.as_mut(), api_name).await?;
        let local = tx
            .record(object.id, &remote.public_id)
            .await?
            .ok_or(ObjectError::NotFound)?;
        let stored =
            serde_json::to_value(StoredRemote::from(remote)).map_err(|_| ObjectError::Invariant)?;
        tx.hold_replica_conflict(&HeldConflictRow {
            record_id: local.id,
            object: object.api_name,
            public_id: local.public_id,
            remote: Some(stored),
            held_at: Utc::now(),
        })
        .await?;
        tx.commit().await
    }

    /// The conflicts waiting for the member, oldest first. Replica only.
    pub async fn held_conflicts(&self) -> Result<Vec<HeldConflict>, ObjectError> {
        if !self.is_replica() {
            return Err(ObjectError::PermissionDenied);
        }
        let mut found = Vec::new();
        let mut departed = Vec::new();
        for row in self.held_rows().await? {
            let review = self.review(&row).await?.map(|reviewed| reviewed.review);
            if review.is_none() {
                departed.push((found.len(), row.clone()));
            }
            found.push(HeldConflict {
                object: row.object,
                public_id: row.public_id,
                held_at: row.held_at,
                review,
                kept_draft: None,
            });
        }
        if !departed.is_empty() {
            let mut tx = self.begin().await?;
            // Drafts are closed while the lease is locked: none is named.
            match self.drafts_open(tx.as_mut()).await {
                Ok(()) => {
                    for (index, row) in &departed {
                        if let Some(conflict) = found.get_mut(*index) {
                            conflict.kept_draft = self.kept_draft_for(tx.as_mut(), row).await?;
                        }
                    }
                }
                Err(ObjectError::Conflict(LEASE_EXPIRED)) => {}
                Err(error) => return Err(error),
            }
            tx.commit().await?;
        }
        Ok(found)
    }

    /// The member's kept draft made when this conflict's record left the
    /// replica. A kept draft from an earlier departure of the same record
    /// (it left, came back as a new local record and was held again) is not
    /// this one's, and neither is another member's. One kept before drafts
    /// recorded the local record that left is named as it was then. One
    /// that cannot be read is not named.
    async fn kept_draft_for(
        &self,
        tx: &mut dyn ObjectTx,
        row: &HeldConflictRow,
    ) -> Result<Option<Uuid>, ObjectError> {
        match tx
            .kept_local_draft(
                self.caller().user_id(),
                &crate::kept_draft_key(&row.object, &row.public_id),
                row.record_id,
            )
            .await
        {
            Ok(draft) => Ok(draft.map(|draft| draft.id)),
            Err(ObjectError::Invariant) => {
                tracing::warn!("a kept draft could not be read; its conflict names no draft");
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    /// Settles a held conflict with the member's choice, against the
    /// server's copy held for it: see [`ObjectService::settle`]. The
    /// changes the member keeps push with the next sync, as their own.
    /// Changes they may no longer make are dropped and reported; taking the
    /// office's copy keeps none of theirs.
    pub async fn settle_held(
        &self,
        api_name: &str,
        public_id: &str,
        choice: &ConflictChoice,
        keep_deletion: Option<bool>,
        context: MutationContext,
    ) -> Result<SettledConflict, ObjectError> {
        if !self.is_replica() {
            return Err(ObjectError::PermissionDenied);
        }
        let row = self.held_row(api_name, public_id, Held::Current).await?;
        let Some(reviewed) = self.review(&row).await? else {
            return Err(ObjectError::Conflict(CONFLICT_UNAVAILABLE));
        };
        let (review, remote) = (&reviewed.review, &reviewed.remote);
        let mut tx = self.begin().await?;
        let plan = self.plan_merge(tx.as_mut(), api_name, remote).await?;
        tx.commit().await?;
        let shown: BTreeMap<&str, &ReviewedField> = review
            .fields
            .iter()
            .map(|field| (field.conflict.field.as_str(), field))
            .collect();
        if let ConflictChoice::Fields(chosen) = choice {
            let unknown = chosen
                .keys()
                .any(|field| !shown.contains_key(field.as_str()));
            let missing = shown.keys().any(|field| !chosen.contains_key(*field));
            if unknown || missing {
                return Err(ObjectError::invalid(
                    "fields",
                    CHOICE_INVALID,
                    "choose a side for every conflicting field, and only those",
                ));
            }
        }
        let mut choices = Choices::default();
        for conflict in &plan.merge.conflicts {
            // A field the member may not read or change keeps the office's
            // value: their own would be refused on push anyway.
            let side = match shown.get(conflict.field.as_str()) {
                Some(field) if field.editable => match choice {
                    ConflictChoice::Mine => Side::Local,
                    ConflictChoice::Office => Side::Server,
                    ConflictChoice::Fields(chosen) => {
                        chosen.get(&conflict.field).copied().unwrap_or(Side::Server)
                    }
                },
                _ => Side::Server,
            };
            choices.fields.insert(conflict.field.clone(), side);
        }
        choices.keep_deletion = match (plan.merge.deletion, choice, keep_deletion) {
            (None, _, _) => None,
            (Some(_), _, Some(keep)) => Some(keep),
            (Some(DeleteConflict::DeletedHere), ConflictChoice::Mine, None) => Some(true),
            (Some(DeleteConflict::DeletedHere), ConflictChoice::Office, None) => Some(false),
            (Some(DeleteConflict::DeletedOnServer), ConflictChoice::Mine, None) => Some(false),
            (Some(DeleteConflict::DeletedOnServer), ConflictChoice::Office, None) => Some(true),
            (Some(_), ConflictChoice::Fields(_), None) => {
                return Err(ObjectError::invalid(
                    "keep_deletion",
                    CHOICE_INVALID,
                    "confirm or undo the deletion",
                ))
            }
        };
        let options = SettleOptions {
            discard_local: *choice == ConflictChoice::Office,
            writable_only: true,
        };
        let settled = self
            .settle_with(api_name, remote, &choices, options, context)
            .await?;
        // Named by the label the member reads; changes to fields they may
        // not read are counted by the review, never named.
        let hidden = reviewed.review.hidden;
        let mut dropped = Vec::new();
        for field in settled.dropped {
            if matches!(
                field.as_str(),
                "name" | "owner" | "deleted" | crate::values::NOTES
            ) {
                dropped.push(DroppedChange { field, label: None });
            } else if let Some(label) = reviewed.readable.get(&field) {
                dropped.push(DroppedChange {
                    label: Some(label.clone()),
                    field,
                });
            }
        }
        Ok(SettledConflict {
            record: settled.record,
            dropped,
            hidden,
        })
    }

    /// Dismisses a conflict on a record that is no longer available to the
    /// member. One still available is settled instead
    /// (`sync.conflict_available`). The member's changes to the record were
    /// not sent, and are not kept here.
    pub async fn dismiss_held(&self, api_name: &str, public_id: &str) -> Result<(), ObjectError> {
        if !self.is_replica() {
            return Err(ObjectError::PermissionDenied);
        }
        let row = self.held_row(api_name, public_id, Held::Departed).await?;
        if self.review(&row).await?.is_some() {
            return Err(ObjectError::Conflict(CONFLICT_AVAILABLE));
        }
        let mut tx = self.begin().await?;
        tx.release_replica_conflict(row.record_id).await?;
        tx.commit().await
    }

    /// Releases the conflicts held on `objects` that no longer need the
    /// member's choice: a field that left the device, or an edit handed
    /// back to the member, took its conflict with it, and a card with
    /// nothing to choose would stay for ever. A record that still holds
    /// unsent edits merges on its own at the next sync, when its push meets
    /// the server's version. One with nothing left to send would never be
    /// read again, since the change log has passed it: it takes the held
    /// copy, the server's, here. Returns the records that did.
    pub(crate) async fn release_automatic_conflicts(
        &self,
        tx: &mut dyn ObjectTx,
        objects: &BTreeSet<String>,
    ) -> Result<Vec<crate::local_drafts::ReturnedEdits>, ObjectError> {
        let mut taken = Vec::new();
        if objects.is_empty() {
            return Ok(taken);
        }
        for row in tx.held_replica_conflicts().await? {
            if !objects.contains(&row.object) {
                continue;
            }
            // A record that left keeps its card: it shows nothing.
            let Some(remote) = row
                .remote
                .clone()
                .and_then(|remote| serde_json::from_value::<StoredRemote>(remote).ok())
                .map(RemoteRecord::from)
            else {
                continue;
            };
            let plan = match self.plan_merge(tx, &row.object, &remote).await {
                Ok(plan) => plan,
                Err(ObjectError::NotFound) => continue,
                Err(error) => return Err(error),
            };
            if plan.local.id != row.record_id || !plan.merge.is_automatic() {
                continue;
            }
            tx.release_replica_conflict(row.record_id).await?;
            // Nothing of the member's is left on the record: no changed
            // field, and no deletion or restore of theirs.
            let unsent = match tx.remote_version(plan.local.id).await? {
                Some(known) => {
                    !plan.local_changed.is_empty()
                        || known.deleted != plan.local.deleted_at.is_some()
                        || remote.version <= known.version
                }
                None => true,
            };
            if unsent {
                continue;
            }
            let record = self
                .take_remote(tx, &plan.object, Some(&plan.local), &remote)
                .await?;
            taken.push(crate::local_drafts::ReturnedEdits {
                object: row.object.clone(),
                record: record.public_id,
                deleted: record.deleted_at.is_some(),
            });
        }
        Ok(taken)
    }

    async fn held_rows(&self) -> Result<Vec<HeldConflictRow>, ObjectError> {
        let mut tx = self.begin().await?;
        let rows = tx.held_replica_conflicts().await?;
        tx.commit().await?;
        Ok(rows)
    }

    /// The held conflict for a record. A record that left and came back
    /// can be held twice: once for the local record that left, whose card
    /// stays until the member removes it, and once for the one now here.
    /// Settling takes the one for the record now here; removing takes the
    /// one for a record that left, so neither card blocks the other. When
    /// none is for the record now here (it left twice and the first card
    /// was kept), removing takes the oldest, whichever card was pressed:
    /// the route names the record, not the card. Nothing is lost, as the
    /// newer card is the one naming the latest kept draft.
    async fn held_row(
        &self,
        api_name: &str,
        public_id: &str,
        want: Held,
    ) -> Result<HeldConflictRow, ObjectError> {
        let mut rows: Vec<HeldConflictRow> = self
            .held_rows()
            .await?
            .into_iter()
            .filter(|row| row.object == api_name && row.public_id == public_id)
            .collect();
        if rows.len() > 1 {
            let mut tx = self.begin().await?;
            let current = match tx.object_by_api_name(api_name).await? {
                Some(object) => tx
                    .record(object.id, public_id)
                    .await?
                    .map(|record| record.id),
                None => None,
            };
            tx.commit().await?;
            let is_current = |row: &HeldConflictRow| Some(row.record_id) == current;
            if let Some(index) = rows.iter().position(|row| match want {
                Held::Current => is_current(row),
                Held::Departed => !is_current(row),
            }) {
                return Ok(rows.swap_remove(index));
            }
        }
        rows.into_iter()
            .next()
            .ok_or(ObjectError::Conflict(CONFLICT_NOT_HELD))
    }

    /// What the member may see of a held conflict, with the server's copy,
    /// or `None` when the record is no longer available to them.
    async fn review(&self, row: &HeldConflictRow) -> Result<Option<Reviewed>, ObjectError> {
        let Some(remote) = row
            .remote
            .clone()
            .and_then(|remote| serde_json::from_value::<StoredRemote>(remote).ok())
            .map(RemoteRecord::from)
        else {
            return Ok(None);
        };
        if remote.public_id != row.public_id {
            return Ok(None);
        }
        let mut tx = self.begin().await?;
        let access = self.access(tx.as_mut()).await?;
        let Some(object) = tx
            .object_by_api_name(&row.object)
            .await?
            .filter(ObjectDefinition::is_active)
        else {
            tx.commit().await?;
            return Ok(None);
        };
        let flags = access.for_object(object.id);
        let local = tx.record(object.id, &row.public_id).await?;
        let Some(local) = local.filter(|local| flags.read && local.id == row.record_id) else {
            tx.commit().await?;
            return Ok(None);
        };
        let rights = self
            .rights_on(tx.as_mut(), &access, &object, &local)
            .await?;
        if !rights.read {
            tx.commit().await?;
            return Ok(None);
        }
        // What the member may change once the office's copy is taken: its
        // owner decides their rights on the record from then on.
        let mut taken = local.clone();
        taken.owner_id = remote.owner_id;
        let after = self
            .rights_on(tx.as_mut(), &access, &object, &taken)
            .await?;
        let plan = self.plan_merge(tx.as_mut(), &row.object, &remote).await?;
        let hidden: BTreeSet<String> = self.hidden_fields(tx.as_mut(), &access, &object).await?;
        let changed = tx.replica_bases(local.id).await?;
        tx.commit().await?;
        let readable: BTreeMap<String, String> = object
            .fields
            .iter()
            .filter(|definition| {
                definition.is_active()
                    && access.field(definition).read
                    && !hidden.contains(&definition.api_name)
            })
            .map(|definition| (definition.api_name.clone(), definition.label.clone()))
            .collect();
        // The member's changes to fields they may no longer read, conflicting
        // or not: they are dropped, and counted, never named.
        let mut not_shown: BTreeSet<&str> = changed
            .keys()
            .map(String::as_str)
            .filter(|field| {
                !matches!(*field, "name" | "owner" | crate::values::NOTES)
                    && !readable.contains_key(*field)
            })
            .collect();
        let mut fields = Vec::new();
        for conflict in &plan.merge.conflicts {
            let field = conflict.field.as_str();
            if matches!(field, "name" | "owner" | crate::values::NOTES) {
                fields.push(ReviewedField {
                    conflict: conflict.clone(),
                    label: None,
                    field_type: None,
                    reference_object: None,
                    editable: if field == "owner" {
                        after.transfer
                    } else {
                        after.edit
                    },
                });
                continue;
            }
            let Some(definition) = object
                .fields
                .iter()
                .find(|definition| definition.api_name == field && readable.contains_key(field))
            else {
                not_shown.insert(field);
                continue;
            };
            fields.push(ReviewedField {
                conflict: conflict.clone(),
                label: Some(definition.label.clone()),
                field_type: Some(definition.field_type),
                reference_object: definition.reference_object.clone(),
                editable: after.edit && access.field(definition).edit,
            });
        }
        Ok(Some(Reviewed {
            review: ConflictReview {
                object_label: object.label.clone(),
                name_label: object.name_label.clone(),
                name: local.name.clone(),
                office_updated_at: remote.updated_at,
                office_updated_by: remote.updated_by,
                fields,
                hidden: not_shown.len(),
                deletion: plan.merge.deletion,
            },
            remote,
            readable,
        }))
    }
}

/// What [`ObjectService::review`] finds: the review, the server's copy it
/// settles against, and the labels of the fields the member may read.
struct Reviewed {
    review: ConflictReview,
    remote: RemoteRecord,
    readable: BTreeMap<String, String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A device keeps conflicts across an upgrade: one kept before the
    /// server's copy said who deleted the record is still read.
    #[test]
    fn a_conflict_kept_before_there_was_a_deleter_is_read() {
        let at = Utc::now();
        let remote = RemoteRecord {
            public_id: "0a4000000000001AB".into(),
            name: "January".into(),
            notes: None,
            owner_id: None,
            values: Map::new(),
            version: 3,
            created_at: at,
            created_by: None,
            updated_at: at,
            updated_by: None,
            touched_at: at,
            archived_at: None,
            deleted_at: Some(at),
            deleted_by: Some(Uuid::now_v7()),
        };
        let mut kept = serde_json::to_value(StoredRemote::from(&remote)).expect("kept");
        let read = |kept: &Value| {
            RemoteRecord::from(serde_json::from_value::<StoredRemote>(kept.clone()).expect("read"))
        };
        assert_eq!(read(&kept), remote);
        kept.as_object_mut()
            .expect("an object")
            .remove("deleted_by")
            .expect("kept with it");
        let older = RemoteRecord {
            deleted_by: None,
            ..remote
        };
        assert_eq!(read(&kept), older);
    }
}
