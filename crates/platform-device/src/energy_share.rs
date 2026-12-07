//! Sharing the device's daily battery summaries with the signed-in
//! workspace's server (`docs/operations/battery.md`, "Sharing with the
//! workspace"). It is the member's choice for this device, off by default.
//!
//! - The choice and which days were sent are kept with the stored session
//!   ([`crate::app::StoredSession::energy`]), so they belong to the
//!   workspace the device is signed in to and go with it at sign-out, a
//!   wipe or a revocation.
//! - The days come from the platform ([`EnergyDays`]): on iOS, the
//!   MetricKit summaries the phone keeps. The controller sends only the
//!   summary the server's schema takes ([`platform_sync::EnergyDay`]),
//!   never a payload as iOS sent it.
//! - Turning sharing off stops sending at once and marks a deletion
//!   pending, kept until the server confirms it, so a phone that is
//!   offline asks again on its next chance.

use chrono::{DateTime, NaiveDate, Utc};
pub use platform_sync::{EnergyAction, EnergyDay, EnergyTotals};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Where the controller reads the days the device can share. Calls may
/// block: the controller makes them off the runtime's threads.
pub trait EnergyDays: Send + Sync {
    /// Each completed day's summary the device keeps, at most one a day.
    fn days(&self) -> Result<Vec<EnergyDay>, String>;
}

/// The member's choice on this device, kept with the stored session.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnergySharing {
    /// The member turned sharing on. Off by default.
    #[serde(default)]
    pub on: bool,
    /// The days the server stored, each with a digest of what was sent,
    /// so a day is sent again only when its summary changed.
    #[serde(default)]
    pub sent: BTreeMap<NaiveDate, String>,
    /// Sharing was turned off and the server has not yet confirmed that
    /// it deleted what the device sent.
    #[serde(default)]
    pub deletion_pending: bool,
}

/// What the app's screens show about sharing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct EnergySharingStatus {
    /// Sharing can be turned on here: a server workspace is open and the
    /// device keeps battery reports.
    pub available: bool,
    pub on: bool,
    /// Turning sharing off has not reached the server yet.
    pub deletion_pending: bool,
    /// How many days the server holds from this device.
    pub sent_days: usize,
    /// When days last reached the server, since the app started.
    pub last_sent_at: Option<DateTime<Utc>>,
    /// The stable code of the last failure, until a later attempt works.
    pub problem: Option<String>,
}

/// Why a change to sharing was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum EnergySharingError {
    /// No server workspace is open on this device.
    #[error("sign in to a workspace on this device first")]
    SignedOut,
    /// This device keeps no battery reports.
    #[error("only the phone keeps battery reports")]
    NotKept,
    /// The choice could not be stored.
    #[error("the setting could not be saved")]
    Storage,
}

impl EnergySharingError {
    /// The shell's stable code for it.
    pub fn code(&self) -> &'static str {
        match self {
            Self::SignedOut => "auth.signed_out",
            Self::NotKept => "device.energy_not_kept",
            Self::Storage => "device.storage_unavailable",
        }
    }
}

/// A digest of a day as it would be sent, so a changed day is sent again.
pub(crate) fn digest(day: &EnergyDay) -> String {
    let bytes = serde_json::to_vec(day).unwrap_or_default();
    let digest = ring::digest::digest(&ring::digest::SHA256, &bytes);
    digest.as_ref()[..12]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The days to send now, oldest first: each day shaped to the server's
/// checks, one per date (the last one given wins), and only those the
/// server does not already hold as they are.
pub(crate) fn unsent(
    days: Vec<EnergyDay>,
    sent: &BTreeMap<NaiveDate, String>,
    today: NaiveDate,
) -> Vec<(EnergyDay, String)> {
    let mut by_day: BTreeMap<NaiveDate, EnergyDay> = BTreeMap::new();
    for day in days.into_iter().filter_map(|day| day.fitted(today)) {
        by_day.insert(day.day, day);
    }
    by_day
        .into_values()
        .map(|day| {
            let digest = digest(&day);
            (day, digest)
        })
        .filter(|(day, digest)| sent.get(&day.day) != Some(digest))
        .collect()
}

/// Forgets sent days the server no longer keeps.
pub(crate) fn prune(sent: &mut BTreeMap<NaiveDate, String>, today: NaiveDate) {
    let oldest = today - chrono::Duration::days(platform_sync::energy::ENERGY_KEEP_DAYS);
    sent.retain(|day, _| *day >= oldest);
}

#[cfg(test)]
mod tests {
    use super::*;
    use platform_sync::EnergyTotals;

    fn today() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 12, 7).expect("date")
    }

    fn day(date: &str, cpu: f64) -> EnergyDay {
        EnergyDay {
            day: date.parse().expect("date"),
            app_version: "0.4.0".into(),
            os_version: "18.2".into(),
            model: "iPhone16,1".into(),
            totals: EnergyTotals {
                cpu_seconds: cpu,
                ..EnergyTotals::default()
            },
            actions: Vec::new(),
        }
    }

    #[test]
    fn only_days_the_server_lacks_or_that_changed_are_sent() {
        let first = day("2026-12-05", 1.0);
        let mut sent = BTreeMap::new();
        sent.insert(first.day, digest(&first));
        let pending = unsent(
            vec![
                day("2026-12-06", 2.0),
                first.clone(),
                day("2026-01-01", 3.0),
            ],
            &sent,
            today(),
        );
        // The day already sent stays, the one too old to keep is dropped.
        assert_eq!(
            pending
                .iter()
                .map(|(day, _)| day.day.to_string())
                .collect::<Vec<_>>(),
            ["2026-12-06"]
        );
        let changed = unsent(vec![day("2026-12-05", 5.0)], &sent, today());
        assert_eq!(changed.len(), 1, "a changed day is sent again");
    }

    #[test]
    fn one_summary_a_day_the_last_given() {
        let pending = unsent(
            vec![day("2026-12-05", 1.0), day("2026-12-05", 9.0)],
            &BTreeMap::new(),
            today(),
        );
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].0.totals.cpu_seconds, 9.0);
    }

    #[test]
    fn sent_days_past_what_the_server_keeps_are_forgotten() {
        let mut sent = BTreeMap::new();
        sent.insert("2026-01-01".parse().expect("date"), "a".to_owned());
        sent.insert("2026-12-01".parse().expect("date"), "b".to_owned());
        prune(&mut sent, today());
        assert_eq!(sent.len(), 1);
    }

    #[test]
    fn a_session_stored_before_sharing_existed_has_it_off() {
        let sharing: EnergySharing = serde_json::from_str("{}").expect("json");
        assert_eq!(sharing, EnergySharing::default());
        assert!(!sharing.on);
    }
}
