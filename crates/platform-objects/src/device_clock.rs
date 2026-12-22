//! Times a device asserts (ADR 0041 §8, ADR 0024 "Trusted elapsed time").
//!
//! A synced device runs the object's before-save automations that are safe
//! to run twice (ADR 0024 §3), so a time an automation sets with `NOW()`
//! while the member is offline, such as when a task started or was
//! completed, is the device's clock at that moment, and it pushes like any
//! other value. The push says which of its date-time values came from the
//! device's clock, with the device's wall clock and, when the app supplies
//! one, its trusted elapsed time as it sent the push. The server keeps a
//! value as sent when its own automations leave it so, since it cannot know
//! better, and records in the change's audit entry that the device asserted
//! it, beside its own clock when it received it, so anyone reading the
//! trail sees the time is the device's word and how far its clock was from
//! the server's.
//!
//! The server stamps a field only when it is one its own before-save
//! automations set from `NOW()`, the operation sent a value for it, and
//! the record kept that value. A time the server set itself is never
//! labelled the device's. A value later than the server's receipt is
//! stamped and flagged, never refused.
//!
//! The marker only adds evidence. It never changes what the member may
//! write, and only a device's push may carry it.

use crate::{AutomationTiming, FieldType, ObjectDefinition, ObjectError, ObjectTx};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};

/// A change carried `device_clock` without coming from a synced device's
/// push.
pub const DEVICE_CLOCK_NOT_ACCEPTED: &str = "sync.device_clock_not_accepted";
/// A device's `device_clock` is malformed: no fields, too many, a name that
/// is not a field name, or a field that is not one of the object's
/// date-time fields.
pub const DEVICE_CLOCK_INVALID: &str = "sync.device_clock_invalid";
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

impl TrustedReading {
    /// The reading an app's trusted clock gave.
    pub fn from_instant(reading: &crate::TrustedInstant) -> Self {
        Self {
            boot: reading.boot.clone(),
            since_boot_ms: u64::try_from(reading.since_boot.as_millis()).unwrap_or(u64::MAX),
        }
    }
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
    /// For each field, the trusted elapsed time when the change that set it
    /// was made on the device, when the app supplies one. With `trusted`,
    /// from the same boot, it says how long before the push the device's
    /// `NOW()` ran, on a clock the member cannot set.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub changed: BTreeMap<String, TrustedReading>,
}

impl DeviceClock {
    /// The marker for `fields`, read from the device's clocks now, with the
    /// readings taken as the changes were made.
    pub fn now(
        fields: Vec<String>,
        trusted: Option<&crate::TrustedInstant>,
        changed: BTreeMap<String, TrustedReading>,
    ) -> Self {
        let changed = changed
            .into_iter()
            .filter(|(field, _)| fields.contains(field))
            .collect();
        Self {
            fields,
            sent_at: Utc::now(),
            trusted: trusted.map(TrustedReading::from_instant),
            changed,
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
                .iter()
                .chain(self.changed.values())
                .any(|trusted| trusted.boot.is_empty() || trusted.boot.len() > 100)
            || self
                .changed
                .keys()
                .any(|field| !self.fields.contains(field))
        {
            return Err(ObjectError::invalid(
                "device_clock",
                DEVICE_CLOCK_INVALID,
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
    /// The values the operation sent.
    pub submitted: Map<String, Value>,
    pub received_at: DateTime<Utc>,
}

impl DeviceClockStamp {
    /// Refuses a marker naming a field that is not one of `object`'s
    /// active date-time fields the caller may read. A field in `hidden`
    /// answers exactly as one the object does not have, so the answer never
    /// tells a caller a hidden field exists.
    pub(crate) fn check_fields(
        &self,
        object: &ObjectDefinition,
        hidden: &BTreeSet<String>,
    ) -> Result<(), ObjectError> {
        let date_time = |name: &String| {
            !hidden.contains(name)
                && object.field(name).is_some_and(|field| {
                    field.is_active() && field.field_type == FieldType::DateTime
                })
        };
        if self.clock.fields.iter().all(date_time) {
            return Ok(());
        }
        Err(ObjectError::invalid(
            "device_clock",
            DEVICE_CLOCK_INVALID,
            format!(
                "device_clock names only date-time fields of {}",
                object.api_name
            ),
        ))
    }

    /// The audit metadata entry, or `None` when no field qualifies. A field
    /// is stamped as the device's only when the marker names it, the
    /// operation sent a value for it, the change wrote it (`written`), the
    /// server's own before-save automations set it from `NOW()`
    /// (`clock_fields`), and the record kept the value sent: a time the
    /// server's automations replaced is the server's own.
    pub(crate) fn audit_entry(
        &self,
        stored: &std::collections::BTreeMap<String, Value>,
        written: &[String],
        clock_fields: &BTreeSet<String>,
    ) -> Option<Value> {
        let fields: Vec<&String> =
            self.clock
                .fields
                .iter()
                .filter(|field| {
                    clock_fields.contains(*field)
                        && written.iter().any(|written| written == *field)
                        && self.submitted.get(*field).is_some_and(|sent| {
                            !sent.is_null() && same_time(sent, stored.get(*field))
                        })
                })
                .collect();
        if fields.is_empty() {
            return None;
        }
        // A device time after the server received it cannot be right; it
        // is kept as sent and flagged for whoever reads the trail.
        let after_received: Vec<&String> = fields
            .iter()
            .copied()
            .filter(|field| {
                stored
                    .get(*field)
                    .and_then(time_of)
                    .is_some_and(|at| at > self.received_at)
            })
            .collect();
        let mut entry = Map::new();
        entry.insert("asserted_by".into(), json!("device"));
        entry.insert("fields".into(), json!(fields));
        entry.insert("device_sent_at".into(), json!(self.clock.sent_at));
        entry.insert("received_at".into(), json!(self.received_at));
        if let Some(trusted) = &self.clock.trusted {
            entry.insert("device_trusted".into(), json!(trusted));
        }
        // Per field, the trusted reading when the device's `NOW()` ran, and,
        // from the same boot, how long before the push that was on a clock
        // the member cannot set.
        let mut at_change = Map::new();
        for field in &fields {
            let Some(changed) = self.clock.changed.get(*field) else {
                continue;
            };
            let mut reading = Map::new();
            reading.insert("trusted".into(), json!(changed));
            if let Some(elapsed) = self.clock.trusted.as_ref().and_then(|sent| {
                (sent.boot == changed.boot)
                    .then(|| sent.since_boot_ms.checked_sub(changed.since_boot_ms))
                    .flatten()
            }) {
                reading.insert("elapsed_before_send_ms".into(), json!(elapsed));
            }
            at_change.insert((*field).clone(), Value::Object(reading));
        }
        if !at_change.is_empty() {
            entry.insert("at_change".into(), Value::Object(at_change));
        }
        if !after_received.is_empty() {
            entry.insert("after_received".into(), json!(after_received));
        }
        Some(Value::Object(entry))
    }
}

fn time_of(value: &Value) -> Option<DateTime<Utc>> {
    value
        .as_str()
        .and_then(|text| DateTime::parse_from_rfc3339(text).ok())
        .map(|at| at.with_timezone(&Utc))
}

/// Whether the value sent and the value stored are the same instant,
/// whatever their spelling.
fn same_time(sent: &Value, stored: Option<&Value>) -> bool {
    let Some(stored) = stored else {
        return false;
    };
    match (time_of(sent), time_of(stored)) {
        (Some(sent), Some(stored)) => sent == stored,
        _ => sent == stored,
    }
}

/// The date-time fields of `object` that its active before-save
/// automations set from a formula calling `NOW()`, however it is spelled,
/// read from the compiled formulas: on a device, the device's clock sets
/// them. An automation that does not compile sets nothing.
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
    let objects = crate::rules::formula_objects(tx, object).await?;
    let mut fields = BTreeSet::new();
    for automation in tx.automations(object.id).await? {
        if !automation.active || automation.timing != AutomationTiming::BeforeSave {
            continue;
        }
        let targets = crate::automation::action_targets(tx, object, &automation.actions).await?;
        let Ok(compiled) =
            crate::automation::compile_automation(&automation, object, &objects, &targets)
        else {
            continue;
        };
        for (field, formula) in compiled.assignments() {
            if date_times.contains(field) && formula.calls(crate::formula::Function::Now) {
                fields.insert(field.to_owned());
            }
        }
    }
    Ok(fields)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn malformed_markers_have_their_own_code() {
        let marker = |fields: Vec<&str>| DeviceClock {
            fields: fields.into_iter().map(str::to_owned).collect(),
            sent_at: Utc::now(),
            trusted: None,
            changed: BTreeMap::new(),
        };
        for bad in [vec![], vec!["has space"], vec![""]] {
            let Err(ObjectError::Validation(issues)) = marker(bad.clone()).check() else {
                panic!("{bad:?} is refused");
            };
            assert_eq!(issues[0].code, DEVICE_CLOCK_INVALID, "{bad:?}");
        }
        assert!(marker(vec!["custom:ended_at"]).check().is_ok());
    }

    fn reading(boot: &str, since_boot_ms: u64) -> TrustedReading {
        TrustedReading {
            boot: boot.into(),
            since_boot_ms,
        }
    }

    #[test]
    fn the_stamp_keeps_each_fields_reading_and_flags_a_time_after_receipt() {
        let received_at = Utc::now();
        let ended = "custom:ended_at".to_owned();
        let begun = "custom:begun_at".to_owned();
        let early = (received_at - chrono::Duration::minutes(30)).to_rfc3339();
        let late = (received_at + chrono::Duration::hours(2)).to_rfc3339();
        let stamp = DeviceClockStamp {
            record: "r".into(),
            clock: DeviceClock {
                fields: vec![begun.clone(), ended.clone()],
                sent_at: received_at,
                trusted: Some(reading("boot-1", 5_000_000)),
                changed: BTreeMap::from([
                    (begun.clone(), reading("boot-1", 3_200_000)),
                    (ended.clone(), reading("boot-0", 10)),
                ]),
            },
            submitted: serde_json::from_value(json!({begun.clone(): early, ended.clone(): late}))
                .expect("values"),
            received_at,
        };
        let stored = std::collections::BTreeMap::from([
            (begun.clone(), json!(early)),
            (ended.clone(), json!(late)),
        ]);
        let clock_fields = BTreeSet::from([begun.clone(), ended.clone()]);
        let entry = stamp
            .audit_entry(&stored, &[begun.clone(), ended.clone()], &clock_fields)
            .expect("stamped");
        assert_eq!(entry["fields"], json!([begun, ended]));
        // Kept, and flagged: a time after the server received it.
        assert_eq!(entry["after_received"], json!([ended]));
        // The same boot gives the time between the change and the push on
        // the trusted clock; another boot gives only the reading.
        assert_eq!(
            entry["at_change"][&begun]["elapsed_before_send_ms"],
            json!(1_800_000)
        );
        assert!(entry["at_change"][&ended]
            .get("elapsed_before_send_ms")
            .is_none());
        // A field the server's automations do not set from NOW() is never
        // the device's, nor one stored with another value.
        assert!(stamp
            .audit_entry(&stored, std::slice::from_ref(&begun), &BTreeSet::new())
            .is_none());
        let replaced =
            std::collections::BTreeMap::from([(begun.clone(), json!(received_at.to_rfc3339()))]);
        assert!(stamp
            .audit_entry(&replaced, &[begun], &clock_fields)
            .is_none());
    }
}
