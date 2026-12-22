//! Add to Contacts (ADR 0052 §4): each time a member saves a record's
//! person to the phone's own Contacts, the save is audited as
//! [`RECORD_EXPORTED_TO_DEVICE_CONTACTS`], naming the record, the member and
//! the time, and never a value.
//!
//! - On a synced device's replica the save is kept, with no values, until
//!   the next sync sends it, so it is recorded when the phone is next
//!   online ([`ObjectService::device_contacts_exports`]).
//! - On the server, and in a local workspace, which keeps its own audit
//!   trail, it is recorded at once.
//!
//! The member taps **Done** on the phone's New Contact screen before any of
//! this runs: a **Cancel** records nothing, and this module never sees
//! what was saved.

use chrono::{DateTime, Duration, SubsecRound, Utc};
use platform_audit::AuditEvent;
use serde_json::json;
use uuid::Uuid;

use crate::{MutationContext, ObjectError, ObjectService};

/// The audit action of one save to the phone's Contacts.
pub const RECORD_EXPORTED_TO_DEVICE_CONTACTS: &str = "records.record.exported_to_device_contacts";

/// The most saves a replica expects to keep waiting for a sync. Past it,
/// the replica warns, and still keeps the new save: each one stands for a
/// contact that has already left Limiara, so none is dropped; the oldest
/// are sent first.
pub const QUEUED_MAX: u64 = 10_000;

/// Saves sent in one sync step, at most.
pub const SEND_MAX: u16 = 100;

/// How far ahead of the server's clock a device's time may be before the
/// save is recorded at the server's time instead, flagged: phones' clocks
/// drift, but not by days.
const FUTURE_SLACK: Duration = Duration::hours(24);

/// How old a save's time may be: the longest offline lease a workspace can
/// give a device (`platform.devices.offline_limit_seconds`, at most 90
/// days, ADR 0024 §4). A device offline for longer has locked its replica
/// and cannot have kept a save that old.
pub const OLDEST: Duration = Duration::days(90);

/// The most saves one member may send in [`RATE_WINDOW`]. A device sends
/// [`SEND_MAX`] a sync step, and keeps the rest for the next sync once
/// this is reached, so a long offline queue still arrives, only slower.
pub const RATE_MAX: u64 = 300;

/// The window [`RATE_MAX`] counts over.
pub const RATE_WINDOW: Duration = Duration::hours(1);

/// The workspace does not allow Add to Contacts (`403`).
pub const EXPORTS_OFF: &str = "device_exports.off";

/// The member sent more saves than [`RATE_MAX`] in [`RATE_WINDOW`]
/// (`429`).
pub const EXPORTS_RATE_LIMITED: &str = "device_exports.rate_limited";

/// One save to the phone's Contacts a replica keeps until it is sent: the
/// record and when, never a value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceContactsExport {
    pub id: Uuid,
    pub object: String,
    pub record: String,
    pub exported_at: DateTime<Utc>,
}

impl ObjectService {
    /// The member saved this record's person to the phone's Contacts at
    /// `exported_at` (now when `None`), as save `id` (a new one when
    /// `None`).
    ///
    /// - On a replica the save is kept for the next sync, whatever the
    ///   record's state now: the shell checked the member could read it
    ///   before showing the New Contact screen, and the contact is already
    ///   saved, so a record deleted or revoked since is kept all the same.
    ///   The queue never drops a save; past [`QUEUED_MAX`] it warns.
    /// - Elsewhere the save is audited at once:
    ///   - refused with [`EXPORTS_OFF`] while the workspace does not allow
    ///     Add to Contacts, unless the device says it saved it before the
    ///     settings last changed (a save it kept from while it was on),
    ///     which is recorded and flagged `setting_off`;
    ///   - a time older than [`OLDEST`] is refused with
    ///     `device_exports.time_invalid`; one more than a day ahead is
    ///     recorded at the server's time (`exported_at`) and flagged
    ///     `clock_ahead`. The entry keeps the device's time as
    ///     `exported_at_claimed` and the server's as `received_at`;
    ///   - a save `id` the workspace already took from this member is
    ///     answered `Ok` and recorded once;
    ///   - past [`RATE_MAX`] saves in [`RATE_WINDOW`] a member is refused
    ///     with [`EXPORTS_RATE_LIMITED`];
    ///   - a record the member has lost access to since, or that was
    ///     deleted since, is still recorded. A record or object that does
    ///     not exist is answered the same, `Ok`, with nothing recorded:
    ///     record ids follow a sequence, so a different answer would tell a
    ///     member which records they cannot read exist.
    pub async fn record_device_contacts_export(
        &self,
        api_name: &str,
        public_id: &str,
        id: Option<Uuid>,
        exported_at: Option<DateTime<Utc>>,
        context: MutationContext,
    ) -> Result<(), ObjectError> {
        let now = Utc::now().trunc_subsecs(6);
        let id = id.unwrap_or_else(Uuid::now_v7);
        if self.is_replica() {
            let mut tx = self.begin().await?;
            let queued = tx.device_contacts_exports_queued().await?;
            if queued >= QUEUED_MAX {
                tracing::warn!(
                    queued,
                    "many saves to Contacts are waiting for a sync; this one is kept too"
                );
            }
            tx.queue_device_contacts_export(&DeviceContactsExport {
                id,
                object: api_name.to_owned(),
                record: public_id.to_owned(),
                exported_at: exported_at.unwrap_or(now),
            })
            .await?;
            return tx.commit().await;
        }
        let claimed = exported_at.unwrap_or(now);
        if claimed < now - OLDEST {
            return Err(ObjectError::invalid(
                "exported_at",
                "device_exports.time_invalid",
                "the time of the save is older than a device can keep it",
            ));
        }
        let clock_ahead = claimed > now + FUTURE_SLACK;
        let mut tx = self.begin().await?;
        let settings = tx.workspace_settings().await?.unwrap_or_default();
        let setting_off = !settings.contacts_export_ios;
        if setting_off {
            let kept_from_before = exported_at.is_some()
                && !clock_ahead
                && settings
                    .updated_at
                    .is_some_and(|changed| claimed <= changed);
            if !kept_from_before {
                return Err(ObjectError::Conflict(EXPORTS_OFF));
            }
        }
        let evidence = self.evidence(context);
        let member = evidence.actor_id.unwrap_or_else(Uuid::nil);
        if !tx.note_device_contacts_export(member, id, now).await? {
            // Taken before: the answer to it was lost on the way.
            return tx.commit().await;
        }
        if tx
            .device_contacts_exports_since(member, now - RATE_WINDOW)
            .await?
            > RATE_MAX
        {
            // Dropping the transaction forgets this save's id, so the
            // device may send it again later.
            return Err(ObjectError::Conflict(EXPORTS_RATE_LIMITED));
        }
        let Some(object) = tx
            .object_by_api_name(api_name)
            .await?
            .filter(crate::ObjectDefinition::is_active)
        else {
            return tx.commit().await;
        };
        let Some(record) = tx.record(object.id, public_id).await? else {
            return tx.commit().await;
        };
        let mut metadata = json!({
            "object": object.api_name,
            "record": record.public_id,
            "export_id": id,
            // When the save was made: the device's time, or the server's
            // when the device's was more than a day ahead.
            "exported_at": if clock_ahead { now } else { claimed },
            // The device's own clock: what it says, not what the server saw.
            "exported_at_claimed": claimed,
            "received_at": now,
        });
        if let Some(map) = metadata.as_object_mut() {
            if clock_ahead {
                map.insert("clock_ahead".into(), json!(true));
            }
            if setting_off {
                map.insert("setting_off".into(), json!(true));
            }
            if let Some(source) = evidence.source {
                map.insert("source".into(), json!(source));
            }
        }
        let audit = AuditEvent::with_context(
            Some(evidence.tenant_id),
            evidence.actor_id,
            evidence.correlation_id,
            evidence.causation_id,
            RECORD_EXPORTED_TO_DEVICE_CONTACTS,
            format!("record:{}", record.public_id),
            metadata,
        );
        tx.append_audit(&audit).await?;
        tx.commit().await
    }

    /// The saves a replica keeps that are ready for the next sync, oldest
    /// first, at most [`SEND_MAX`]. Only a replica's engine may.
    ///
    /// A save waits while its record is one the device made and the server
    /// does not have yet (its create still queued, or refused): sent
    /// before the record, the server would find no such record and record
    /// nothing. A record the device no longer holds goes as it is.
    pub async fn device_contacts_exports(&self) -> Result<Vec<DeviceContactsExport>, ObjectError> {
        if !self.is_replica() {
            return Err(ObjectError::PermissionDenied);
        }
        let mut tx = self.begin().await?;
        let mut ready = Vec::new();
        for export in tx.device_contacts_exports(u16::MAX).await? {
            if ready.len() == usize::from(SEND_MAX) {
                break;
            }
            let local = match tx.object_by_api_name(&export.object).await? {
                Some(object) => tx.record(object.id, &export.record).await?,
                None => None,
            };
            if let Some(record) = local {
                if tx.remote_version(record.id).await?.is_none() {
                    continue;
                }
            }
            ready.push(export);
        }
        tx.commit().await?;
        Ok(ready)
    }

    /// Forgets a save the server has recorded, or one it will never take.
    /// Only a replica's engine may.
    pub async fn device_contacts_export_sent(&self, id: Uuid) -> Result<(), ObjectError> {
        if !self.is_replica() {
            return Err(ObjectError::PermissionDenied);
        }
        let mut tx = self.begin().await?;
        tx.forget_device_contacts_export(id).await?;
        tx.commit().await
    }
}
