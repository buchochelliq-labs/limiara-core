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
pub const RECORD_EXPORTED_TO_DEVICE_CONTACTS: &str = "record.exported_to_device_contacts";

/// The most saves a replica keeps waiting for a sync, so a device that
/// stays offline for months cannot grow its file without bound: past it,
/// the oldest waiting saves are sent first and new ones still wait.
pub const QUEUED_MAX: usize = 10_000;

/// Saves sent in one sync step, at most.
pub const SEND_MAX: u16 = 100;

/// How far ahead of the server's clock a device's time may be before a
/// save's time is refused: phones' clocks drift, but not by days.
const FUTURE_SLACK: Duration = Duration::hours(24);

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
    /// `exported_at` (now when `None`).
    ///
    /// - On a replica the member must be able to read the record now, as
    ///   the New Contact screen was filled from it; the save is kept for
    ///   the next sync. A record the member cannot read is `NotFound`.
    /// - Elsewhere the save is audited at once. The save has already
    ///   happened on the phone, so a record the member has lost access to
    ///   since, or that was deleted since, is still recorded. A record or
    ///   object that does not exist is answered the same, `Ok`, with
    ///   nothing recorded: record ids follow a sequence, so a different
    ///   answer would tell a member which records they cannot read exist.
    ///   A time more than a day ahead is refused with
    ///   `device_exports.time_invalid`.
    pub async fn record_device_contacts_export(
        &self,
        api_name: &str,
        public_id: &str,
        exported_at: Option<DateTime<Utc>>,
        context: MutationContext,
    ) -> Result<(), ObjectError> {
        let now = Utc::now().trunc_subsecs(6);
        let exported_at = exported_at.unwrap_or(now);
        if exported_at > now + FUTURE_SLACK {
            return Err(ObjectError::invalid(
                "exported_at",
                "device_exports.time_invalid",
                "the time of the save is in the future",
            ));
        }
        if self.is_replica() {
            // Read as the member, as the page that filled the screen was.
            self.get_record_with_rights(api_name, public_id, false)
                .await?;
            let mut tx = self.begin().await?;
            if tx.device_contacts_exports(u16::MAX).await?.len() >= QUEUED_MAX {
                tracing::warn!("the queue of saves to Contacts is full; this one is not kept");
                tx.commit().await?;
                return Ok(());
            }
            tx.queue_device_contacts_export(&DeviceContactsExport {
                id: Uuid::now_v7(),
                object: api_name.to_owned(),
                record: public_id.to_owned(),
                exported_at,
            })
            .await?;
            return tx.commit().await;
        }
        let mut tx = self.begin().await?;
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
        let evidence = self.evidence(context);
        let mut metadata = json!({
            "object": object.api_name,
            "record": record.public_id,
            "exported_at": exported_at,
        });
        if let (Some(source), Some(map)) = (evidence.source, metadata.as_object_mut()) {
            map.insert("source".into(), json!(source));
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

    /// The saves a replica keeps for the next sync, oldest first, at most
    /// [`SEND_MAX`]. Only a replica's engine may.
    pub async fn device_contacts_exports(&self) -> Result<Vec<DeviceContactsExport>, ObjectError> {
        if !self.is_replica() {
            return Err(ObjectError::PermissionDenied);
        }
        let mut tx = self.begin().await?;
        let exports = tx.device_contacts_exports(SEND_MAX).await?;
        tx.commit().await?;
        Ok(exports)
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
