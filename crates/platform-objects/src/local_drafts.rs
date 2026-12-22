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
//! they typed, never the server's.

use crate::service::ObjectService;
use crate::{ObjectDefinition, ObjectError, ObjectTx, Record};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;
use uuid::Uuid;

/// Form drafts one member may keep per workspace on one device (ADR 0036 §7).
pub const LOCAL_DRAFTS_MAX: i64 = 50;
/// The largest draft document, in bytes as stored.
pub const LOCAL_DRAFT_BYTES_MAX: usize = 1_048_576;
/// The kind of a draft the replica kept when a record left it.
pub const KEPT_DRAFT_KIND: &str = "kept";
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

/// The plain key of a kept draft, in the web shell's key format.
fn kept_key(object: &str, record: &str) -> String {
    json!([KEPT_DRAFT_KIND, object, record]).to_string()
}

impl ObjectService {
    /// Refuses the member while the replica's offline lease has run out
    /// (ADR 0036 §10): drafts are unavailable then, not deleted.
    async fn drafts_open(&self, tx: &mut dyn ObjectTx) -> Result<(), ObjectError> {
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
        Ok(())
    }

    /// The caller's drafts on this device, newest first.
    pub async fn local_drafts(&self) -> Result<Vec<LocalDraft>, ObjectError> {
        let mut tx = self.begin().await?;
        self.drafts_open(tx.as_mut()).await?;
        let drafts = tx.local_drafts(self.caller().user_id()).await?;
        tx.commit().await?;
        Ok(drafts)
    }

    /// One of the caller's drafts; another member's is `NotFound`.
    pub async fn local_draft(&self, id: Uuid) -> Result<LocalDraft, ObjectError> {
        let mut tx = self.begin().await?;
        self.drafts_open(tx.as_mut()).await?;
        let draft = tx.local_draft(self.caller().user_id(), id).await?;
        tx.commit().await?;
        draft.ok_or(ObjectError::NotFound)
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
    /// it expires existing drafts at the next sweep. A sweep runs even
    /// while the lease is locked: it only deletes.
    pub async fn sweep_local_drafts(&self) -> Result<i64, ObjectError> {
        self.sweep_local_drafts_at(Utc::now().timestamp_millis())
            .await
    }

    /// [`sweep_local_drafts`](Self::sweep_local_drafts) as at `now_ms`.
    pub async fn sweep_local_drafts_at(&self, now_ms: i64) -> Result<i64, ObjectError> {
        let member = self.caller().user_id();
        let mut tx = self.begin().await?;
        let days = tx.draft_settings().await?.unwrap_or_default().expiry_days;
        let cutoff = now_ms.saturating_sub(i64::from(days).saturating_mul(DAY_MS));
        let expired = tx
            .delete_local_drafts(member, DraftScope::ChangedBefore(cutoff))
            .await?;
        let expired = i64::try_from(expired).map_err(|_| ObjectError::Invariant)?;
        if expired > 0 {
            tx.add_local_draft_notices(member, LocalDraftNotices { expired, kept: 0 })
                .await?;
        }
        tx.commit().await?;
        Ok(expired)
    }

    /// Reads and resets the caller's notice counts.
    pub async fn take_local_draft_notices(&self) -> Result<LocalDraftNotices, ObjectError> {
        let mut tx = self.begin().await?;
        self.drafts_open(tx.as_mut()).await?;
        let notices = tx.take_local_draft_notices(self.caller().user_id()).await?;
        tx.commit().await?;
        Ok(notices)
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
        let mut values = Map::new();
        for (field, base) in &bases {
            if field == "owner" || hidden.contains(field) {
                continue;
            }
            let (label, kind, value) = if field == "name" {
                (Value::Null, json!("text"), json!(record.name))
            } else if field == crate::values::NOTES {
                if !object.notes_enabled {
                    continue;
                }
                (Value::Null, json!("long_text"), json!(record.notes))
            } else {
                // Only active fields that hold data; the server computes
                // formulas and roll-ups.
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
                (
                    json!(definition.label),
                    serde_json::to_value(definition.field_type)
                        .map_err(|_| ObjectError::Invariant)?,
                    record.values.get(field).cloned().unwrap_or(Value::Null),
                )
            };
            // A field changed and changed back is no edit.
            if value == *base {
                continue;
            }
            values.insert(
                field.clone(),
                json!({"label": label, "type": kind, "value": value}),
            );
        }
        if values.is_empty() {
            return Ok(false);
        }
        let member = self.caller().user_id();
        let now = Utc::now().timestamp_millis();
        let key = kept_key(&object.api_name, &record.public_id);
        let document = json!({
            "format": DOCUMENT_FORMAT,
            "key": {"kind": KEPT_DRAFT_KIND, "object": object.api_name, "record": record.public_id},
            "object": object.api_name,
            "objectLabel": object.label,
            "fields": {},
            "kept": {"reason": "access_lost", "values": values},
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
                expired: 0,
                kept: 1,
            },
        )
        .await?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kept_key_reads_as_the_web_shell_writes_keys() {
        assert_eq!(
            kept_key("custom:visit", "rec1"),
            r#"["kept","custom:visit","rec1"]"#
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
