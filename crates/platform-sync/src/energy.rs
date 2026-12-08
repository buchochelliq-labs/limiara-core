//! A device's daily battery summaries, shared with its workspace's server
//! once its member turns sharing on (`docs/operations/battery.md`,
//! "Sharing with the workspace"): `PUT /devices/current/energy` sends
//! days, `DELETE /devices/current/energy` takes back everything the device
//! sent. Both use the device's own access token.
//!
//! A summary holds measurements and which app version, OS version and
//! phone model made them: never a diagnostic's payload, a record, an
//! object's or workspace's name, or a person. The server checks every day
//! against what it keeps; [`EnergyDay::fitted`] shapes a day to those
//! checks first, so one odd value does not cost the whole day.

use crate::auth::{AuthError, TokenClient};
use chrono::{Duration, NaiveDate};
use reqwest::{Method, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;
use uuid::Uuid;

/// The most days one upload may carry.
pub const ENERGY_DAYS_MAX: usize = 31;
/// The most actions one day may carry.
pub const ENERGY_ACTIONS_MAX: usize = 64;
/// How many days back the server keeps a day.
pub const ENERGY_KEEP_DAYS: i64 = 90;
/// The largest measurement the server accepts.
const MEASUREMENT_MAX: f64 = 1e15;
/// The most runs of one action in a day the server accepts.
const COUNT_MAX: u64 = 1_000_000_000;

/// A day's totals for the whole app.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct EnergyTotals {
    pub cpu_seconds: f64,
    pub gpu_seconds: f64,
    pub foreground_seconds: f64,
    pub background_seconds: f64,
    pub written_bytes: f64,
    pub wifi_up_bytes: f64,
    pub wifi_down_bytes: f64,
    pub cellular_up_bytes: f64,
    pub cellular_down_bytes: f64,
}

/// One marked action's totals over a day.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct EnergyAction {
    /// The action's name, from the device's fixed list.
    pub name: String,
    pub count: u64,
    pub cpu_seconds: f64,
    pub written_bytes: f64,
    pub average_memory_bytes: f64,
    pub average_seconds: f64,
}

/// One day's summary, as the server takes it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EnergyDay {
    /// The day the measured period began, in the phone's calendar.
    pub day: NaiveDate,
    pub app_version: String,
    pub os_version: String,
    /// The phone's model identifier, such as `iPhone16,1`: never the name
    /// its owner gave it.
    pub model: String,
    pub totals: EnergyTotals,
    pub actions: Vec<EnergyAction>,
}

/// Keeps the characters the server accepts in a label, up to `max` bytes.
fn label(value: &str, max: usize, extra: &[char]) -> String {
    value
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || extra.contains(c))
        .take(max)
        .collect()
}

/// A measurement the server accepts: anything else reads as 0.
fn measurement(value: f64) -> f64 {
    if value.is_finite() && value >= 0.0 {
        value.min(MEASUREMENT_MAX)
    } else {
        0.0
    }
}

fn action_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    name.len() <= 48
        && bytes.next().is_some_and(|first| first.is_ascii_lowercase())
        && bytes.all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

impl EnergyTotals {
    fn fitted(self) -> Self {
        Self {
            cpu_seconds: measurement(self.cpu_seconds),
            gpu_seconds: measurement(self.gpu_seconds),
            foreground_seconds: measurement(self.foreground_seconds),
            background_seconds: measurement(self.background_seconds),
            written_bytes: measurement(self.written_bytes),
            wifi_up_bytes: measurement(self.wifi_up_bytes),
            wifi_down_bytes: measurement(self.wifi_down_bytes),
            cellular_up_bytes: measurement(self.cellular_up_bytes),
            cellular_down_bytes: measurement(self.cellular_down_bytes),
        }
    }
}

impl EnergyDay {
    /// The day as the server keeps it, as of `today`, or `None` when it is
    /// outside the days the server keeps. Labels keep only the characters
    /// the server accepts; a measurement that is negative or not a number
    /// reads as 0; actions with a name off the fixed list's shape, or named
    /// twice, are dropped, and past 64 only those with the most processor
    /// time are kept.
    pub fn fitted(self, today: NaiveDate) -> Option<Self> {
        let oldest = today - Duration::days(ENERGY_KEEP_DAYS);
        if self.day < oldest || self.day > today + Duration::days(1) {
            return None;
        }
        let mut names = std::collections::BTreeSet::new();
        let mut actions: Vec<EnergyAction> = self
            .actions
            .into_iter()
            .filter(|action| action_name(&action.name))
            .filter(|action| names.insert(action.name.clone()))
            .map(|action| EnergyAction {
                count: action.count.min(COUNT_MAX),
                cpu_seconds: measurement(action.cpu_seconds),
                written_bytes: measurement(action.written_bytes),
                average_memory_bytes: measurement(action.average_memory_bytes),
                average_seconds: measurement(action.average_seconds),
                name: action.name,
            })
            .collect();
        actions.sort_by(|left, right| {
            right
                .cpu_seconds
                .total_cmp(&left.cpu_seconds)
                .then_with(|| left.name.cmp(&right.name))
        });
        actions.truncate(ENERGY_ACTIONS_MAX);
        actions.sort_by(|left, right| left.name.cmp(&right.name));
        Some(Self {
            day: self.day,
            app_version: label(&self.app_version, 32, &['.', '+', '_', '-']),
            os_version: label(&self.os_version, 48, &['.', '+', '_', '(', ')', ' ', '-']),
            model: label(&self.model, 48, &['.', ',', '_', ' ', '-']),
            totals: self.totals.fitted(),
            actions,
        })
    }
}

/// Why sharing a day, or taking the days back, failed.
#[derive(Debug, Error)]
pub enum EnergyError {
    /// An upload must carry 1 to 31 days, each once; nothing was sent.
    #[error("an upload carries 1 to 31 days, each once")]
    Days,
    /// The server refused what was sent (`400`, with its stable code, such
    /// as `devices.energy_day_invalid`): sending it again would be
    /// refused again.
    #[error("the server refused the summary: {code}")]
    Refused { code: String },
    /// Anything else: the network, the token, a wipe, or a server problem.
    /// Worth trying again later, except [`AuthError::WipeRequired`].
    #[error(transparent)]
    Auth(#[from] AuthError),
}

impl EnergyError {
    /// A stable code for the failure, for the app's screens and logs.
    pub fn code(&self) -> &str {
        match self {
            Self::Days => "devices.energy_days_invalid",
            Self::Refused { code } => code,
            Self::Auth(AuthError::WipeRequired) => "auth.device_wipe_required",
            Self::Auth(AuthError::InvalidGrant(_)) => "auth.device_signed_out",
            Self::Auth(AuthError::Transport(_)) => "device.energy_unreachable",
            Self::Auth(AuthError::Server { code, .. }) if !code.is_empty() => code,
            Self::Auth(_) => "device.energy_share_failed",
        }
    }
}

fn problem_code(body: &Value) -> String {
    body["code"].as_str().unwrap_or_default().to_owned()
}

impl TokenClient {
    /// `PUT /devices/current/energy`: shares `days` with the workspace's
    /// server, which replaces any day it already has. Answers how many it
    /// stored. Days go as given: shape them with [`EnergyDay::fitted`].
    pub async fn set_energy(
        &self,
        access_token: &str,
        workspace: Uuid,
        days: &[EnergyDay],
    ) -> Result<usize, EnergyError> {
        let mut seen = std::collections::BTreeSet::new();
        if days.is_empty()
            || days.len() > ENERGY_DAYS_MAX
            || !days.iter().all(|day| seen.insert(day.day))
        {
            return Err(EnergyError::Days);
        }
        let (status, body) = self
            .device_request(
                Method::PUT,
                access_token,
                workspace,
                "/energy",
                Some(serde_json::json!({ "days": days })),
            )
            .await?;
        if status.is_success() {
            return body["stored"]
                .as_u64()
                .and_then(|stored| usize::try_from(stored).ok())
                .ok_or_else(|| {
                    EnergyError::Auth(AuthError::Protocol(
                        "the upload's answer says nothing was stored".into(),
                    ))
                });
        }
        if status == StatusCode::BAD_REQUEST {
            return Err(EnergyError::Refused {
                code: problem_code(&body),
            });
        }
        Err(EnergyError::Auth(AuthError::Server {
            status: status.as_u16(),
            code: problem_code(&body),
        }))
    }

    /// `DELETE /devices/current/energy`: the server deletes every day this
    /// device shared. Asking again when there is nothing left is harmless.
    pub async fn clear_energy(
        &self,
        access_token: &str,
        workspace: Uuid,
    ) -> Result<(), EnergyError> {
        let (status, body) = self
            .device_request(Method::DELETE, access_token, workspace, "/energy", None)
            .await?;
        if status.is_success() {
            return Ok(());
        }
        Err(EnergyError::Auth(AuthError::Server {
            status: status.as_u16(),
            code: problem_code(&body),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn today() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 12, 7).expect("date")
    }

    fn day() -> EnergyDay {
        EnergyDay {
            day: today(),
            app_version: "0.4.0".into(),
            os_version: "18.2 (22C152)".into(),
            model: "iPhone16,1".into(),
            totals: EnergyTotals {
                cpu_seconds: 42.5,
                ..EnergyTotals::default()
            },
            actions: vec![EnergyAction {
                name: "sync_push".into(),
                count: 12,
                cpu_seconds: 3.2,
                ..EnergyAction::default()
            }],
        }
    }

    #[test]
    fn a_good_day_is_kept_as_it_is() {
        assert_eq!(day().fitted(today()), Some(day()));
    }

    #[test]
    fn days_the_server_does_not_keep_are_dropped() {
        for offset in [2, -91] {
            let mut moved = day();
            moved.day = today() + Duration::days(offset);
            assert_eq!(moved.fitted(today()), None, "{offset}");
        }
    }

    #[test]
    fn labels_and_measurements_are_shaped_to_the_servers_checks() {
        let mut odd = day();
        odd.app_version = "0.4.0<b>".into();
        odd.os_version = "iOS 18.2 (22C152); x".into();
        odd.model = format!("iPhone16,1\n{}", "x".repeat(60));
        odd.totals.written_bytes = f64::NAN;
        odd.totals.wifi_up_bytes = -3.0;
        odd.totals.gpu_seconds = 1e20;
        odd.actions[0].average_seconds = f64::INFINITY;
        odd.actions[0].count = u64::MAX;
        let fitted = odd.fitted(today()).expect("kept");
        assert_eq!(fitted.app_version, "0.4.0b");
        assert_eq!(fitted.os_version, "iOS 18.2 (22C152) x");
        assert_eq!(fitted.model.len(), 48);
        assert!(fitted.model.starts_with("iPhone16,1x"));
        assert_eq!(fitted.totals.written_bytes, 0.0);
        assert_eq!(fitted.totals.wifi_up_bytes, 0.0);
        assert_eq!(fitted.totals.gpu_seconds, MEASUREMENT_MAX);
        assert_eq!(fitted.actions[0].average_seconds, 0.0);
        assert_eq!(fitted.actions[0].count, COUNT_MAX);
    }

    #[test]
    fn actions_are_well_named_unique_and_at_most_64() {
        let mut many = day();
        many.actions = (0..80)
            .map(|index| EnergyAction {
                name: format!("action_{index}"),
                cpu_seconds: f64::from(index),
                ..EnergyAction::default()
            })
            .collect();
        many.actions.push(EnergyAction {
            name: "Bad-Name".into(),
            cpu_seconds: 1000.0,
            ..EnergyAction::default()
        });
        many.actions.push(EnergyAction {
            name: "action_79".into(),
            ..EnergyAction::default()
        });
        let fitted = many.fitted(today()).expect("kept");
        assert_eq!(fitted.actions.len(), ENERGY_ACTIONS_MAX);
        // The busiest are kept, the badly named one and the repeat dropped.
        assert!(fitted
            .actions
            .iter()
            .all(|action| action.name != "Bad-Name"));
        assert!(fitted
            .actions
            .iter()
            .any(|action| action.name == "action_79"));
        assert!(!fitted
            .actions
            .iter()
            .any(|action| action.name == "action_0"));
        let busiest = fitted
            .actions
            .iter()
            .find(|action| action.name == "action_79")
            .expect("kept");
        assert_eq!(busiest.cpu_seconds, 79.0);
    }

    #[test]
    fn the_body_has_only_what_the_server_takes() {
        let body = serde_json::to_value(day()).expect("json");
        let mut keys: Vec<&str> = body
            .as_object()
            .expect("object")
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "actions",
                "app_version",
                "day",
                "model",
                "os_version",
                "totals"
            ]
        );
        assert_eq!(body["day"], "2026-12-07");
    }

    #[test]
    fn failures_have_stable_codes() {
        assert_eq!(EnergyError::Days.code(), "devices.energy_days_invalid");
        assert_eq!(
            EnergyError::Refused {
                code: "devices.energy_label_invalid".into()
            }
            .code(),
            "devices.energy_label_invalid"
        );
        assert_eq!(
            EnergyError::Auth(AuthError::Transport("offline".into())).code(),
            "device.energy_unreachable"
        );
        assert_eq!(
            EnergyError::Auth(AuthError::WipeRequired).code(),
            "auth.device_wipe_required"
        );
    }
}
