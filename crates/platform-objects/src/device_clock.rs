//! Times a device asserts (ADR 0041 §8, ADR 0024 "Trusted elapsed time").
//!
//! A synced device runs the object's before-save automations itself (ADR
//! 0024 §3), so a time an automation sets with `NOW()` while the member is
//! offline, such as when a visit started or was done, is the device's
//! clock at that moment, and it pushes like any other value. The push says
//! which of its date-time values came from the device's clock, with the
//! device's wall clock and, when the app supplies one, its trusted elapsed
//! time as it sent the push. The server keeps the values as sent, since it
//! cannot know better, and records in the change's audit entry that the
//! device asserted them, beside its own clock when it received them, so
//! anyone reading the trail sees the times are the device's word and how
//! far its clock was from the server's.
//!
//! The marker only adds evidence. It never changes what the member may
//! write, and only a device's push may carry it.

use crate::{
    AutomationAction, AutomationTiming, FieldType, ObjectDefinition, ObjectError, ObjectTx,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;

/// A change carried `device_clock` without coming from a synced device's
/// push.
pub const DEVICE_CLOCK_NOT_ACCEPTED: &str = "sync.device_clock_not_accepted";
/// The most fields one marker names.
const FIELDS_MAX: usize = 50;

/// The device's trusted elapsed time (ADR 0024, "Trusted elapsed time").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrustedReading {
    /// Identifies the boot; it changes at every restart.
    pub boot: String,
    /// Milliseconds since that boot, time asleep included.
    pub since_boot_ms: u64,
}

/// What a device's push says about the date-time values it sends.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceClock {
    /// The operation's date-time fields that the device's own clock set.
    pub fields: Vec<String>,
    /// The device's wall clock when it sent the push.
    pub sent_at: DateTime<Utc>,
    /// Its trusted elapsed time then, when the app supplies one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trusted: Option<TrustedReading>,
}

impl DeviceClock {
    /// The marker for `fields`, read from the device's clocks now.
    pub fn now(fields: Vec<String>, trusted: Option<&crate::TrustedInstant>) -> Self {
        Self {
            fields,
            sent_at: Utc::now(),
            trusted: trusted.map(|reading| TrustedReading {
                boot: reading.boot.clone(),
                since_boot_ms: u64::try_from(reading.since_boot.as_millis()).unwrap_or(u64::MAX),
            }),
        }
    }

    /// Checks the marker's shape: a few plain field names.
    pub(crate) fn check(&self) -> Result<(), ObjectError> {
        let plain = |name: &String| {
            !name.is_empty()
                && name.len() <= 200
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"_.:".contains(&byte))
        };
        if self.fields.is_empty()
            || self.fields.len() > FIELDS_MAX
            || !self.fields.iter().all(plain)
            || self
                .trusted
                .as_ref()
                .is_some_and(|trusted| trusted.boot.is_empty() || trusted.boot.len() > 100)
        {
            return Err(ObjectError::invalid(
                "device_clock",
                DEVICE_CLOCK_NOT_ACCEPTED,
                "device_clock names 1 to 50 date-time fields",
            ));
        }
        Ok(())
    }
}

/// The marker as the server stamps it on one record's change.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct DeviceClockStamp {
    /// The record the marked operation writes, by public ID.
    pub record: String,
    pub clock: DeviceClock,
    pub received_at: DateTime<Utc>,
}

impl DeviceClockStamp {
    /// The audit metadata entry: the fields the change actually wrote that
    /// the device says its clock set, with both clocks.
    pub(crate) fn audit_entry(&self, written: &[String]) -> Option<Value> {
        let fields: Vec<&String> = self
            .clock
            .fields
            .iter()
            .filter(|field| written.iter().any(|written| written == *field))
            .collect();
        if fields.is_empty() {
            return None;
        }
        let mut entry = Map::new();
        entry.insert("asserted_by".into(), json!("device"));
        entry.insert("fields".into(), json!(fields));
        entry.insert("device_sent_at".into(), json!(self.clock.sent_at));
        entry.insert("received_at".into(), json!(self.received_at));
        if let Some(trusted) = &self.clock.trusted {
            entry.insert("device_trusted".into(), json!(trusted));
        }
        Some(Value::Object(entry))
    }
}

/// The date-time fields of `object` that its active before-save
/// automations set from `NOW()`: on a device, the device's clock sets
/// them.
pub(crate) async fn clock_fields(
    tx: &mut dyn ObjectTx,
    object: &ObjectDefinition,
) -> Result<BTreeSet<String>, ObjectError> {
    let date_times: BTreeSet<&str> = object
        .fields
        .iter()
        .filter(|field| field.is_active() && field.field_type == FieldType::DateTime)
        .map(|field| field.api_name.as_str())
        .collect();
    let mut fields = BTreeSet::new();
    for automation in tx.automations(object.id).await? {
        if !automation.active || automation.timing != AutomationTiming::BeforeSave {
            continue;
        }
        for action in &automation.actions {
            let AutomationAction::UpdateRecord { values, .. } = action else {
                continue;
            };
            for assignment in values {
                if date_times.contains(assignment.field.as_str())
                    && assignment.formula.to_ascii_uppercase().contains("NOW(")
                {
                    fields.insert(assignment.field.clone());
                }
            }
        }
    }
    Ok(fields)
}
