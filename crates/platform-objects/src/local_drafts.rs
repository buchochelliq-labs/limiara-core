//! Record drafts on the device (ADR 0036 §10).
//!
//! A draft is a member's unfinished input to a record form, kept in the
//! workspace's encrypted file until they save it, discard it, sign out or
//! it expires. Drafts are never record changes: writing one makes no record
//! version, history, change-log entry, push, change feed event or audit
//! entry, and the engine never reads them for records. Every draft belongs
//! to one member: each read and write names the engine's caller.
//!
//! The web shell's forms write `edit`, `action` and `create` drafts and own
//! their documents, which the device keeps as given. The replica itself
//! writes one more kind, `kept`: when a record leaves the replica because
//! the member can no longer read it on the server, the edits they had not
//! pushed to it are kept as a draft (ADR 0041 §8) holding only the values
//! they typed, never the server's. It writes the same kind when the member
//! may no longer change a field they had edited and not sent (ADR 0024
//! §3): the record takes the server's value back and what they typed is
//! handed back to them as a draft, never sent later on its own.

use crate::service::ObjectService;
use crate::{ObjectDefinition, ObjectError, ObjectTx, Record};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

/// Form drafts one member may keep per workspace on one device (ADR 0036 §7).
pub const LOCAL_DRAFTS_MAX: i64 = 50;
/// The largest draft document, in bytes as stored.
pub const LOCAL_DRAFT_BYTES_MAX: usize = 1_048_576;
/// The kind of a draft the replica kept when a record left it.
pub const KEPT_DRAFT_KIND: &str = "kept";
/// Why a `kept` draft was kept: the record left the replica.
pub const KEPT_ACCESS_LOST: &str = "access_lost";
/// Why a `kept` draft was kept: the member may no longer change the fields
/// it holds, so their unsent changes to them were handed back.
pub const KEPT_NOT_WRITABLE: &str = "not_writable";
/// Drafts are closed: the replica's lease is locked.
pub(crate) const LEASE_EXPIRED: &str = "sync.lease_expired";
/// The kinds the web shell's forms write.
const FORM_KINDS: [&str; 3] = ["edit", "action", "create"];
/// The document format the web shell reads (ADR 0036 §3).
const DOCUMENT_FORMAT: i64 = 1;
const KEY_MAX: usize = 2_048;
const OBJECT_MAX: usize = 256;
const WRITER_MAX: usize = 128;
const DAY_MS: i64 = 86_400_000;

/// One draft as the device keeps it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LocalDraft {
    pub id: Uuid,
    /// The plain draft key (ADR 0036 §2): ids and API names only.
    pub key: String,
    pub kind: String,
    pub object: String,
    /// When it last changed, by the device's clock, in milliseconds since
    /// the epoch.
    pub changed_at: i64,
    pub revision: i64,
    /// The tab or view that last wrote it.
    pub writer: String,
    /// The document's size in bytes.
    pub size: i64,
    pub document: Value,
}

/// A form's whole draft, written against the revision the form read (0 for
/// a new draft).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PutLocalDraft {
    pub key: String,
    pub kind: String,
    pub object: String,
    pub document: Value,
    pub expected_revision: i64,
    pub writer: String,
}

/// Counts for the member's next notice (ADR 0036 §8), with no content.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct LocalDraftNotices {
    /// Drafts that expired.
    pub expired: i64,
    /// Drafts kept from records that left the device.
    pub kept: i64,
    /// The member's unsent changes that went with a field that left the
    /// device: counted, never kept or named (ADR 0036 §5.5).
    pub dropped: i64,
    /// Records whose unsent changes were handed back as a draft because
    /// the member may no longer change those fields (ADR 0024 §3).
    pub returned: i64,
    /// Records the member restored here that left the device before the
    /// restore was sent, as when they were deleted for good meanwhile (ADR
    /// 0056 §5): counted, never named, since the device cannot tell that
    /// from access taken away.
    pub unrestored: i64,
}

/// Which of a member's drafts a deletion covers.
#[derive(Debug, Clone, Copy)]
pub enum DraftScope<'a> {
    One(Uuid),
    Key(&'a str),
    /// Drafts last changed at or before this time, in milliseconds.
    ChangedBefore(i64),
    All,
}

fn invalid(field: &str, detail: &str) -> ObjectError {
    ObjectError::invalid(field, "drafts.invalid", detail)
}

/// The key, in the web shell's key format, of the `kept` draft holding the member's unsent edits to
/// `record` of `object` once it left the replica (ADR 0036 §10).
#[must_use]
pub fn kept_draft_key(object: &str, record: &str) -> String {
    json!([KEPT_DRAFT_KIND, object, record]).to_string()
}

/// The key of the `kept` draft holding the unsent edits to `record` of
/// `object` that were handed back to the member because they may no longer
/// change those fields (ADR 0024 §3). It reads as a kept key, and differs
/// from [`kept_draft_key`] so that neither draft replaces the other.
#[must_use]
pub fn returned_draft_key(object: &str, record: &str) -> String {
    json!([KEPT_DRAFT_KIND, object, record, KEPT_NOT_WRITABLE]).to_string()
}

/// A field's value as a kept draft holds it: the field's label and type
/// and the labels of the options chosen (metadata the member reads), and
/// the value the member typed.
fn kept_value(definition: &crate::FieldDefinition, value: &Value) -> Result<Value, ObjectError> {
    let mut kept = json!({
        "label": definition.label,
        "type": serde_json::to_value(definition.field_type).map_err(|_| ObjectError::Invariant)?,
        "value": value,
    });
    if let (Some(options), Some(kept)) = (option_labels(definition, value), kept.as_object_mut()) {
        kept.insert("options".into(), options);
    }
    Ok(kept)
}

/// A record the replica changed on its own while taking definitions (its
/// unsent edits were handed back, or it took the server's copy held for a
/// conflict that is no more), for the change feed.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct ReturnedEdits {
    pub object: String,
    pub record: String,
    pub deleted: bool,
}

/// Whether a form draft is one for `record` of `object`: its key is
/// `[kind, object, record, ...]` (ADR 0036 §2).
fn names(draft: &LocalDraft, object: &ObjectDefinition, record: &Record) -> bool {
    serde_json::from_str::<Vec<Value>>(&draft.key).is_ok_and(|key| {
        key.get(1).and_then(Value::as_str) == Some(object.api_name.as_str())
            && key.get(2).and_then(Value::as_str) == Some(record.public_id.as_str())
    })
}

/// The labels of a picklist value the member chose, from the object's
/// definition (metadata, not record data), so the kept draft can show
/// them as the form did.
fn option_labels(definition: &crate::FieldDefinition, value: &Value) -> Option<Value> {
    if !matches!(
        definition.field_type,
        crate::FieldType::Picklist | crate::FieldType::MultiPicklist
    ) {
        return None;
    }
    let chosen: Vec<&str> = match value {
        Value::String(one) => vec![one.as_str()],
        Value::Array(many) => many.iter().filter_map(Value::as_str).collect(),
        _ => return None,
    };
    let labels: Map<String, Value> = definition
        .options
        .iter()
        .filter(|option| chosen.contains(&option.value.as_str()))
        .map(|option| (option.value.clone(), json!(option.label)))
        .collect();
    (!labels.is_empty()).then_some(Value::Object(labels))
}

impl ObjectService {
    /// Refuses the member while the replica's offline lease has run out
    /// (ADR 0036 §10): drafts are unavailable then, not deleted.
    pub(crate) async fn drafts_open(&self, tx: &mut dyn ObjectTx) -> Result<(), ObjectError> {
        if self.is_replica()
            && crate::replica::Lease::at(
                &tx.replica_lease().await?,
                Utc::now(),
                self.trusted_now().as_ref(),
            )
            .locked
        {
            return Err(ObjectError::Conflict(LEASE_EXPIRED));
        }
        Ok(())
    }

    /// The caller's drafts on this device, newest first. On a replica,
    /// the drafts of an object the member no longer has are left out
    /// ([`Self::draft_objects_lost`]).
    pub async fn local_drafts(&self) -> Result<Vec<LocalDraft>, ObjectError> {
        let mut tx = self.begin().await?;
        self.drafts_open(tx.as_mut()).await?;
        let mut drafts = tx.local_drafts(self.caller().user_id()).await?;
        let lost = self.draft_objects_lost(tx.as_mut(), &drafts).await?;
        drafts.retain(|draft| !lost.contains(&draft.object));
        self.relabel_drafts(tx.as_mut(), &mut drafts).await?;
        tx.commit().await?;
        Ok(drafts)
    }

    /// One of the caller's drafts; another member's is `NotFound`, and so
    /// is one of an object the member no longer has.
    pub async fn local_draft(&self, id: Uuid) -> Result<LocalDraft, ObjectError> {
        let mut tx = self.begin().await?;
        self.drafts_open(tx.as_mut()).await?;
        let mut draft = tx.local_draft(self.caller().user_id(), id).await?;
        let lost = self
            .draft_objects_lost(tx.as_mut(), draft.as_slice())
            .await?;
        draft = draft.filter(|draft| !lost.contains(&draft.object));
        self.relabel_drafts(tx.as_mut(), draft.as_mut_slice())
            .await?;
        tx.commit().await?;
        draft.ok_or(ObjectError::NotFound)
    }

    /// Gives the labels a draft was kept with in the language this engine
    /// speaks (ADR 0042 §4): it was written in the language of its time, or
    /// by a sync in none. A label is replaced only where the draft holds
    /// one and the member reads its definition now; the rest stay as kept.
    async fn relabel_drafts(
        &self,
        tx: &mut dyn ObjectTx,
        drafts: &mut [LocalDraft],
    ) -> Result<(), ObjectError> {
        if self.language().is_none() {
            return Ok(());
        }
        let access = self.access(tx).await?;
        let security = crate::field_security::FieldSecurity::for_caller(self.caller());
        let mut objects: BTreeMap<String, Option<ObjectDefinition>> = BTreeMap::new();
        for draft in drafts {
            if !objects.contains_key(&draft.object) {
                let object = tx
                    .object_by_api_name(&draft.object)
                    .await?
                    .filter(|object| object.is_active() && access.for_object(object.id).read);
                objects.insert(draft.object.clone(), object);
            }
            let Some(Some(object)) = objects.get(&draft.object) else {
                continue;
            };
            if let Some(label @ Value::String(_)) = draft.document.get_mut("objectLabel") {
                *label = json!(object.label);
            }
            let Some(kept) = draft
                .document
                .pointer_mut("/kept/values")
                .and_then(Value::as_object_mut)
            else {
                continue;
            };
            for (name, value) in kept {
                let Some(field) = object
                    .field(name)
                    .filter(|field| field.is_active() && security.field(field).read)
                else {
                    continue;
                };
                if let Some(label @ Value::String(_)) = value.get_mut("label") {
                    *label = json!(field.label);
                }
                if let Some(options) = value.get_mut("options").and_then(Value::as_object_mut) {
                    for (chosen, label) in options {
                        if let Some(option) = field.options.iter().find(|o| o.value == *chosen) {
                            *label = json!(option.label);
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// The objects among these drafts' that a replica retired because the
    /// server no longer describes them to the member (ADR 0024 §4). A
    /// draft of such an object holds what the member typed beside the
    /// labels of an object they may no longer read, the draft the replica
    /// kept as its record left included (ADR 0041 §8), so it is not read
    /// while that lasts. It is not deleted: it is the member's work, theirs
    /// again if the object is, and it expires like any other draft. A
    /// standalone workspace retires nothing this way.
    async fn draft_objects_lost(
        &self,
        tx: &mut dyn ObjectTx,
        drafts: &[LocalDraft],
    ) -> Result<BTreeSet<String>, ObjectError> {
        let mut lost = BTreeSet::new();
        if !self.is_replica() {
            return Ok(lost);
        }
        let names: BTreeSet<&str> = drafts.iter().map(|draft| draft.object.as_str()).collect();
        for name in names {
            if tx
                .object_by_api_name(name)
                .await?
                .is_some_and(|object| object.status == crate::DefinitionStatus::Deleted)
            {
                lost.insert(name.to_owned());
            }
        }
        Ok(lost)
    }

    /// Writes a form's whole draft in one statement (ADR 0036 §7). A new
    /// draft past the limit is `drafts.limit`, a document over 1 MiB
    /// `drafts.too_large`, a revision another writer moved
    /// `drafts.revision_conflict`; a kept draft is the replica's and is
    /// never overwritten (`drafts.kept_read_only`).
    pub async fn put_local_draft(
        &self,
        id: Uuid,
        input: PutLocalDraft,
    ) -> Result<LocalDraft, ObjectError> {
        if !FORM_KINDS.contains(&input.kind.as_str()) {
            return Err(invalid(
                "kind",
                "a form writes edit, action or create drafts",
            ));
        }
        if input.key.is_empty() || input.key.len() > KEY_MAX {
            return Err(invalid("key", "name the draft's form"));
        }
        if input.object.is_empty() || input.object.len() > OBJECT_MAX {
            return Err(invalid("object", "name the draft's object"));
        }
        if input.writer.is_empty() || input.writer.len() > WRITER_MAX {
            return Err(invalid("writer", "name the draft's writer"));
        }
        if input.expected_revision < 0 {
            return Err(invalid("expected_revision", "a revision is 0 or more"));
        }
        if !input.document.is_object() {
            return Err(invalid("document", "a draft document is an object"));
        }
        let size = input.document.to_string().len();
        if size > LOCAL_DRAFT_BYTES_MAX {
            return Err(ObjectError::invalid(
                "document",
                "drafts.too_large",
                "too large to keep as a draft",
            ));
        }
        let member = self.caller().user_id();
        let mut tx = self.begin().await?;
        self.drafts_open(tx.as_mut()).await?;
        let existing = tx.local_draft(member, id).await?;
        match &existing {
            Some(found) if found.kind == KEPT_DRAFT_KIND => {
                return Err(ObjectError::Conflict("drafts.kept_read_only"));
            }
            // A draft keeps the form it was started for.
            Some(found)
                if found.key != input.key
                    || found.kind != input.kind
                    || found.object != input.object =>
            {
                return Err(ObjectError::Conflict("drafts.key_changed"));
            }
            // The same writer sending the same document again, such as a
            // retry after a lost answer, changes nothing.
            Some(found)
                if found.writer == input.writer
                    && found.document == input.document
                    && (found.revision == input.expected_revision
                        || found.revision == input.expected_revision + 1) =>
            {
                let found = found.clone();
                tx.commit().await?;
                return Ok(found);
            }
            Some(found) if found.revision != input.expected_revision => {
                return Err(ObjectError::Conflict("drafts.revision_conflict"));
            }
            Some(_) => {}
            // A new draft counts against the limit; existing drafts keep
            // saving, and nothing is evicted.
            None => {
                if tx.count_local_form_drafts(member).await? >= LOCAL_DRAFTS_MAX {
                    return Err(ObjectError::invalid(
                        "draft",
                        "drafts.limit",
                        format!("you have {LOCAL_DRAFTS_MAX} drafts; discard some"),
                    ));
                }
            }
        }
        let expected = existing.as_ref().map_or(0, |found| found.revision);
        let draft = LocalDraft {
            id,
            key: input.key,
            kind: input.kind,
            object: input.object,
            changed_at: Utc::now().timestamp_millis(),
            revision: expected + 1,
            writer: input.writer,
            size: i64::try_from(size).map_err(|_| ObjectError::Invariant)?,
            document: input.document,
        };
        if !tx.put_local_draft(member, &draft, expected).await? {
            return Err(ObjectError::Conflict("drafts.revision_conflict"));
        }
        tx.commit().await?;
        Ok(draft)
    }

    /// Discards one of the caller's drafts; one that is not there is fine.
    pub async fn delete_local_draft(&self, id: Uuid) -> Result<(), ObjectError> {
        let mut tx = self.begin().await?;
        self.drafts_open(tx.as_mut()).await?;
        tx.delete_local_drafts(self.caller().user_id(), DraftScope::One(id))
            .await?;
        tx.commit().await
    }

    /// Discards every draft of the caller in this workspace.
    pub async fn clear_local_drafts(&self) -> Result<u64, ObjectError> {
        let mut tx = self.begin().await?;
        self.drafts_open(tx.as_mut()).await?;
        let cleared = tx
            .delete_local_drafts(self.caller().user_id(), DraftScope::All)
            .await?;
        tx.commit().await?;
        Ok(cleared)
    }

    /// Deletes the caller's drafts last changed the workspace's expiry ago
    /// or longer (ADR 0036 §9), counting them for the next notice, and
    /// returns how many. Expiry follows the current setting, so shortening
    /// it expires existing drafts at the next sweep.
    ///
    /// Time is the replica's trusted time: while the lease is locked,
    /// which covers a clock turned back or run past the lease, the device
    /// clock is not trusted and nothing is deleted until the next contact.
    /// A draft last changed after now, written while the clock ran ahead,
    /// is moved back to now, so it still expires.
    pub async fn sweep_local_drafts(&self) -> Result<i64, ObjectError> {
        self.sweep_local_drafts_at(Utc::now()).await
    }

    /// [`sweep_local_drafts`](Self::sweep_local_drafts) as at `now`.
    pub async fn sweep_local_drafts_at(&self, now: DateTime<Utc>) -> Result<i64, ObjectError> {
        let member = self.caller().user_id();
        let mut tx = self.begin().await?;
        if self.is_replica()
            && crate::replica::Lease::at(
                &tx.replica_lease().await?,
                now,
                self.trusted_now().as_ref(),
            )
            .locked
        {
            tx.commit().await?;
            return Ok(0);
        }
        let now_ms = now.timestamp_millis();
        tx.clamp_local_drafts(member, now_ms).await?;
        let days = tx.draft_settings().await?.unwrap_or_default().expiry_days;
        let cutoff = now_ms.saturating_sub(i64::from(days).saturating_mul(DAY_MS));
        let expired = tx
            .delete_local_drafts(member, DraftScope::ChangedBefore(cutoff))
            .await?;
        let expired = i64::try_from(expired).map_err(|_| ObjectError::Invariant)?;
        if expired > 0 {
            tx.add_local_draft_notices(
                member,
                LocalDraftNotices {
                    expired,
                    ..LocalDraftNotices::default()
                },
            )
            .await?;
        }
        tx.commit().await?;
        Ok(expired)
    }

    /// The caller's notice counts, unchanged: the shell shows them, then
    /// acknowledges what it showed.
    pub async fn local_draft_notices(&self) -> Result<LocalDraftNotices, ObjectError> {
        let mut tx = self.begin().await?;
        self.drafts_open(tx.as_mut()).await?;
        let notices = tx.local_draft_notices(self.caller().user_id()).await?;
        tx.commit().await?;
        Ok(notices)
    }

    /// Takes the counts the shell showed off the caller's notices; counts
    /// added since it read them stay for the next notice. Returns what is
    /// left.
    pub async fn acknowledge_local_draft_notices(
        &self,
        seen: LocalDraftNotices,
    ) -> Result<LocalDraftNotices, ObjectError> {
        let member = self.caller().user_id();
        let mut tx = self.begin().await?;
        self.drafts_open(tx.as_mut()).await?;
        tx.acknowledge_local_draft_notices(member, seen).await?;
        let left = tx.local_draft_notices(member).await?;
        tx.commit().await?;
        Ok(left)
    }

    /// Strips what the server sent from the caller's edit and action
    /// drafts of a record that is leaving the replica (ADR 0036 §10), in
    /// the transaction that removes it: the record's name as the form
    /// opened it and each field's start value. Only what the member typed
    /// stays. Returns how many drafts changed.
    pub(crate) async fn strip_form_drafts(
        &self,
        tx: &mut dyn ObjectTx,
        object: &ObjectDefinition,
        record: &Record,
    ) -> Result<usize, ObjectError> {
        let member = self.caller().user_id();
        let mut stripped = 0;
        for draft in tx.local_drafts(member).await? {
            if !matches!(draft.kind.as_str(), "edit" | "action") || !names(&draft, object, record) {
                continue;
            }
            let mut document = draft.document.clone();
            if let Some(opened) = document.get_mut("record").and_then(Value::as_object_mut) {
                opened.insert("name".into(), json!(""));
            }
            if let Some(fields) = document.get_mut("fields").and_then(Value::as_object_mut) {
                for field in fields.values_mut().filter_map(Value::as_object_mut) {
                    if field.contains_key("start") {
                        field.insert("start".into(), json!(""));
                    }
                }
            }
            if document == draft.document {
                continue;
            }
            let size = document.to_string().len();
            let changed = LocalDraft {
                revision: draft.revision + 1,
                writer: "replica".to_owned(),
                size: i64::try_from(size).map_err(|_| ObjectError::Invariant)?,
                document,
                ..draft.clone()
            };
            if !tx.put_local_draft(member, &changed, draft.revision).await? {
                return Err(ObjectError::Invariant);
            }
            stripped += 1;
        }
        Ok(stripped)
    }

    /// Keeps the member's unpushed edits to a record that is leaving the
    /// replica as a `kept` draft (ADR 0041 §8), in the transaction that
    /// removes it. Only fields the member changed and may still read are
    /// kept, with the value they typed: no start value, no record name
    /// unless they typed it, and nothing the server sent. The owner is
    /// left out: reassigning a record the member no longer has means
    /// nothing. Returns whether a draft was kept.
    pub(crate) async fn keep_unsent_edits(
        &self,
        tx: &mut dyn ObjectTx,
        object: &ObjectDefinition,
        record: &Record,
        hidden: &BTreeSet<String>,
    ) -> Result<bool, ObjectError> {
        let bases = tx.replica_bases(record.id).await?;
        if bases.is_empty() {
            return Ok(false);
        }
        // The fields are chosen as the push chooses what to send: only what
        // the member may write, so nothing the engine wrote for them (a
        // composed or numbered name, a formula, a roll-up) and nothing of
        // the server's is kept.
        let security = crate::field_security::FieldSecurity::for_caller(self.caller());
        let mut values = Map::new();
        for (field, base) in &bases {
            if field == "owner" || hidden.contains(field) {
                continue;
            }
            let (label, kind, value, options) = if field == "name" {
                if object.name_from.is_some() || object.name_auto.is_some() {
                    continue;
                }
                (Value::Null, json!("text"), json!(record.name), None)
            } else if field == crate::values::NOTES {
                if !object.notes_enabled {
                    continue;
                }
                (Value::Null, json!("long_text"), json!(record.notes), None)
            } else {
                let Some(definition) = object.fields.iter().find(|definition| {
                    definition.api_name == *field
                        && definition.is_active()
                        && !matches!(
                            definition.field_type,
                            crate::FieldType::Formula | crate::FieldType::Rollup
                        )
                }) else {
                    continue;
                };
                let access = security.field(definition);
                if !access.read || !access.edit {
                    continue;
                }
                let value = record.values.get(field).cloned().unwrap_or(Value::Null);
                (
                    json!(definition.label),
                    serde_json::to_value(definition.field_type)
                        .map_err(|_| ObjectError::Invariant)?,
                    value.clone(),
                    option_labels(definition, &value),
                )
            };
            // A field changed and changed back is no edit.
            if value == *base {
                continue;
            }
            let mut kept = json!({"label": label, "type": kind, "value": value});
            if let (Some(options), Some(kept)) = (options, kept.as_object_mut()) {
                kept.insert("options".into(), options);
            }
            values.insert(field.clone(), kept);
        }
        if values.is_empty() {
            return Ok(false);
        }
        let member = self.caller().user_id();
        let now = Utc::now().timestamp_millis();
        let key = kept_draft_key(&object.api_name, &record.public_id);
        let document = json!({
            "format": DOCUMENT_FORMAT,
            "key": {"kind": KEPT_DRAFT_KIND, "object": object.api_name, "record": record.public_id},
            "object": object.api_name,
            "objectLabel": object.label,
            "fields": {},
            // The local record that left: a conflict held for it names
            // this draft, and one held for the record after it came back
            // (a new local record) never does.
            "kept": {"reason": KEPT_ACCESS_LOST, "values": values, "local_record": record.id.to_string()},
            "startedAt": now,
            "changedAt": now,
        });
        let size = document.to_string().len();
        let draft = LocalDraft {
            id: Uuid::now_v7(),
            key: key.clone(),
            kind: KEPT_DRAFT_KIND.to_owned(),
            object: object.api_name.clone(),
            changed_at: now,
            revision: 1,
            writer: "replica".to_owned(),
            size: i64::try_from(size).map_err(|_| ObjectError::Invariant)?,
            document,
        };
        // A record that left, came back and left again keeps its latest
        // edits only. Kept drafts do not count against the form limit:
        // refusing one would lose the member's work silently.
        tx.delete_local_drafts(member, DraftScope::Key(&key))
            .await?;
        if !tx.put_local_draft(member, &draft, 0).await? {
            return Err(ObjectError::Invariant);
        }
        tx.add_local_draft_notices(
            member,
            LocalDraftNotices {
                kept: 1,
                ..LocalDraftNotices::default()
            },
        )
        .await?;
        Ok(true)
    }

    /// Hands back the member's unsent edits to fields they may read but no
    /// longer change (ADR 0024 §3), in the transaction that takes the
    /// server's definitions: a field made read-only, or one whose write
    /// permission they no longer hold. The server would refuse the edit,
    /// so the push leaves it out; left in the record, the device would go
    /// on showing a value the server never had.
    ///
    /// - The record takes back the value the server last sent of the field
    ///   (its merge base), or none on a record that has not reached the
    ///   server, where a value equal to the field's default is left alone.
    /// - The field leaves the record's unsent changes, so nothing of it is
    ///   pushed or merged later, even if the member may change it again.
    /// - What the member typed is kept as their `kept` draft of the record
    ///   ([`returned_draft_key`]), added to the one already there, and the
    ///   record is counted once for their next notice.
    ///
    /// A field the member may no longer read is not handled here: its
    /// values leave with it and nothing of them is kept. Returns the
    /// records changed.
    pub(crate) async fn return_unwritable_edits(
        &self,
        tx: &mut dyn ObjectTx,
    ) -> Result<BTreeSet<ReturnedEdits>, ObjectError> {
        let security = crate::field_security::FieldSecurity::for_caller(self.caller());
        let mut returned = BTreeSet::new();
        let country = crate::workspace_settings::workspace_country(tx).await?;
        for listed in tx.list_objects().await? {
            // The listing carries no fields.
            let Some(object) = tx
                .object_by_id(listed.id)
                .await?
                .filter(ObjectDefinition::is_active)
            else {
                continue;
            };
            let unwritable: Vec<&crate::FieldDefinition> = object
                .fields
                .iter()
                .filter(|definition| {
                    let access = security.field(definition);
                    definition.is_active()
                        && !matches!(
                            definition.field_type,
                            crate::FieldType::Formula | crate::FieldType::Rollup
                        )
                        && access.read
                        && !access.edit
                })
                .collect();
            if unwritable.is_empty() {
                continue;
            }
            for record_id in tx.unsent_edit_records(object.id).await? {
                let Some(record) = tx.record_by_id(record_id).await? else {
                    continue;
                };
                let taken = tx.remote_version(record.id).await?;
                let sent = taken.is_some();
                let bases = tx.replica_bases(record.id).await?;
                // The fields an automation run on the device wrote last,
                // not the member: their values go back to the server's
                // like any other, and are nobody's draft.
                let mut automatic = BTreeSet::new();
                // A change that cannot be read names nothing: its fields
                // count as the member's, which keeps rather than loses.
                let written = match tx
                    .change_values(record.id, taken.map_or(0, |taken| taken.through))
                    .await
                {
                    Ok(written) => written,
                    Err(ObjectError::Invariant) => BTreeMap::new(),
                    Err(error) => return Err(error),
                };
                for change in written.into_values() {
                    for field in change.values.keys() {
                        if change.automatic.contains(field) {
                            automatic.insert(field.clone());
                        } else {
                            automatic.remove(field);
                        }
                    }
                }
                let mut restored = record.clone();
                let mut values = Map::new();
                let mut changed = false;
                for definition in &unwritable {
                    let field = definition.api_name.as_str();
                    let typed = record.values.get(field).cloned().unwrap_or(Value::Null);
                    let back = match bases.get(field) {
                        Some(base) => base.clone(),
                        // Never sent: the server holds no value of it, and
                        // a default the device filled in, as the server
                        // will, was not typed.
                        None if !sent
                            && !typed.is_null()
                            && crate::values::default_for(definition, country).as_ref()
                                != Some(&typed) =>
                        {
                            Value::Null
                        }
                        None => continue,
                    };
                    tx.forget_field_edit(record.id, field).await?;
                    changed = true;
                    // A field changed and changed back is no edit, and a
                    // value an automation set is not the member's.
                    if !crate::push::same_value(&typed, &back) && !automatic.contains(field) {
                        values.insert(field.to_owned(), kept_value(definition, &typed)?);
                    }
                    if back.is_null() {
                        restored.values.remove(field);
                    } else {
                        restored.values.insert(field.to_owned(), back);
                    }
                }
                if !changed {
                    continue;
                }
                if restored.values != record.values {
                    if !tx.update_record(&restored, record.version).await? {
                        return Err(ObjectError::VersionConflict);
                    }
                    crate::replica::index_replica_record(tx, &object, &restored).await?;
                    // Roll-ups the device computed over the member's value
                    // follow the value back.
                    self.refresh_rollups(
                        tx,
                        &object,
                        &restored,
                        None,
                        crate::MutationContext::new(Uuid::now_v7()),
                    )
                    .await?;
                }
                returned.insert(ReturnedEdits {
                    object: object.api_name.clone(),
                    record: record.public_id.clone(),
                    deleted: record.deleted_at.is_some(),
                });
                if !values.is_empty() {
                    self.keep_returned_edits(tx, &object, &record, values)
                        .await?;
                }
            }
        }
        Ok(returned)
    }

    /// Keeps the values handed back from one record as the member's `kept`
    /// draft, with those an earlier pass handed back and the member has not
    /// discarded, and counts the record for their next notice: once, until
    /// they acknowledge it. A field handed back again holds the later
    /// value, and the draft's time, which its expiry counts from, is now.
    async fn keep_returned_edits(
        &self,
        tx: &mut dyn ObjectTx,
        object: &ObjectDefinition,
        record: &Record,
        mut values: Map<String, Value>,
    ) -> Result<(), ObjectError> {
        let member = self.caller().user_id();
        let now = Utc::now().timestamp_millis();
        let key = returned_draft_key(&object.api_name, &record.public_id);
        let existing = tx
            .local_drafts(member)
            .await?
            .into_iter()
            .find(|draft| draft.kind == KEPT_DRAFT_KIND && draft.key == key);
        let mut started = now;
        // A record handed back again before the member saw the notice of
        // the first time is still one record to tell them of.
        let counted = existing.as_ref().is_some_and(|found| {
            found.document.pointer("/kept/counted") == Some(&Value::Bool(true))
        });
        if let Some(found) = &existing {
            if let Some(earlier) = found
                .document
                .pointer("/kept/values")
                .and_then(Value::as_object)
            {
                for (field, kept) in earlier {
                    if !values.contains_key(field) {
                        values.insert(field.clone(), kept.clone());
                    }
                }
            }
            started = found
                .document
                .get("startedAt")
                .and_then(Value::as_i64)
                .unwrap_or(now);
        }
        let document = json!({
            "format": DOCUMENT_FORMAT,
            "key": {"kind": KEPT_DRAFT_KIND, "object": object.api_name, "record": record.public_id},
            "object": object.api_name,
            "objectLabel": object.label,
            "fields": {},
            // `counted` stands until the member acknowledges the notice.
            "kept": {"reason": KEPT_NOT_WRITABLE, "values": values, "counted": true},
            "startedAt": started,
            "changedAt": now,
        });
        let size = document.to_string().len();
        let expected = existing.as_ref().map_or(0, |found| found.revision);
        let draft = LocalDraft {
            id: existing
                .as_ref()
                .map_or_else(Uuid::now_v7, |found| found.id),
            key,
            kind: KEPT_DRAFT_KIND.to_owned(),
            object: object.api_name.clone(),
            changed_at: now,
            revision: expected + 1,
            writer: "replica".to_owned(),
            size: i64::try_from(size).map_err(|_| ObjectError::Invariant)?,
            document,
        };
        // Like any kept draft, it does not count against the form limit:
        // refusing it would lose the member's work silently.
        if !tx.put_local_draft(member, &draft, expected).await? {
            return Err(ObjectError::Invariant);
        }
        if counted {
            return Ok(());
        }
        tx.add_local_draft_notices(
            member,
            LocalDraftNotices {
                returned: 1,
                ..LocalDraftNotices::default()
            },
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kept_key_reads_as_the_web_shell_writes_keys() {
        assert_eq!(
            kept_draft_key("custom:visit", "rec1"),
            r#"["kept","custom:visit","rec1"]"#
        );
        assert_eq!(
            returned_draft_key("custom:visit", "rec1"),
            r#"["kept","custom:visit","rec1","not_writable"]"#
        );
    }

    #[test]
    fn puts_name_only_known_fields() {
        let input: Result<PutLocalDraft, _> = serde_json::from_str(
            r#"{"key":"k","kind":"edit","object":"o","document":{},"expected_revision":0,"writer":"w","member":"x"}"#,
        );
        assert!(
            input.is_err(),
            "unknown fields, a member among them, are refused"
        );
    }
}
