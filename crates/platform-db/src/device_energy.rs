//! Device battery summaries a member chose to share (migration
//! `0060_device_energy.sql`, docs/operations/battery.md): a day's totals
//! and each marked action's, as the phone measured them. Measurements
//! only: a summary names no record, object or person.

use crate::{begin_tenant_tx, DbError};
use chrono::{DateTime, Duration, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use sqlx::types::Json;
use sqlx::PgPool;
use uuid::Uuid;

/// How long a shared day is kept, in days.
pub const DEVICE_ENERGY_RETENTION_DAYS: i32 = 90;
/// The most days one upload may carry.
pub const DEVICE_ENERGY_DAYS_MAX: usize = 31;
/// The most actions one day may carry.
pub const DEVICE_ENERGY_ACTIONS_MAX: usize = 64;
/// The largest measurement accepted: far above any day's, so a value
/// past it is a broken or hostile client.
const MEASUREMENT_MAX: f64 = 1e15;
/// The most times one action may have run in a day.
const COUNT_MAX: u64 = 1_000_000_000;

/// A day's totals for the whole app.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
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
#[serde(deny_unknown_fields)]
pub struct EnergyAction {
    /// The action's name, from the device's fixed list.
    pub name: String,
    pub count: u64,
    pub cpu_seconds: f64,
    pub written_bytes: f64,
    pub average_memory_bytes: f64,
    pub average_seconds: f64,
}

/// One day's summary as a device sends it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnergyDay {
    /// The day the measured period began, in the phone's calendar.
    pub day: NaiveDate,
    pub app_version: String,
    pub os_version: String,
    /// The phone's model identifier, such as `iPhone16,1`.
    pub model: String,
    pub totals: EnergyTotals,
    pub actions: Vec<EnergyAction>,
}

/// Why a day was refused, as a stable code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnergyDayInvalid {
    /// Outside the kept window, or in the future.
    Day,
    /// A version or model with characters or a length the table refuses.
    Label,
    /// A measurement that is negative, not a number or implausibly large.
    Measurement,
    /// Too many actions, a malformed name, or one named twice.
    Actions,
}

impl EnergyDayInvalid {
    pub fn code(self) -> &'static str {
        match self {
            Self::Day => "devices.energy_day_invalid",
            Self::Label => "devices.energy_label_invalid",
            Self::Measurement => "devices.energy_measurement_invalid",
            Self::Actions => "devices.energy_actions_invalid",
        }
    }
}

fn label(value: &str, max: usize, extra: &[u8]) -> bool {
    value.len() <= max
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || extra.contains(&byte))
}

fn measurement(value: f64) -> bool {
    value.is_finite() && (0.0..=MEASUREMENT_MAX).contains(&value)
}

fn action_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    name.len() <= 48
        && bytes.next().is_some_and(|first| first.is_ascii_lowercase())
        && bytes.all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

impl EnergyDay {
    /// Checks the day against what the table keeps, as of `today`. The
    /// labels follow the table's own checks.
    pub fn validate(&self, today: NaiveDate) -> Result<(), EnergyDayInvalid> {
        let oldest = today - Duration::days(i64::from(DEVICE_ENERGY_RETENTION_DAYS));
        // A phone's calendar can be a day ahead of the server's.
        if self.day < oldest || self.day > today + Duration::days(1) {
            return Err(EnergyDayInvalid::Day);
        }
        if !label(&self.app_version, 32, b".+_-")
            || !label(&self.os_version, 48, b".+_() -")
            || !label(&self.model, 48, b".,_ -")
        {
            return Err(EnergyDayInvalid::Label);
        }
        let totals = &self.totals;
        if ![
            totals.cpu_seconds,
            totals.gpu_seconds,
            totals.foreground_seconds,
            totals.background_seconds,
            totals.written_bytes,
            totals.wifi_up_bytes,
            totals.wifi_down_bytes,
            totals.cellular_up_bytes,
            totals.cellular_down_bytes,
        ]
        .into_iter()
        .all(measurement)
        {
            return Err(EnergyDayInvalid::Measurement);
        }
        if self.actions.len() > DEVICE_ENERGY_ACTIONS_MAX {
            return Err(EnergyDayInvalid::Actions);
        }
        let mut names = std::collections::BTreeSet::new();
        for action in &self.actions {
            if !action_name(&action.name) || !names.insert(action.name.as_str()) {
                return Err(EnergyDayInvalid::Actions);
            }
            if action.count > COUNT_MAX
                || ![
                    action.cpu_seconds,
                    action.written_bytes,
                    action.average_memory_bytes,
                    action.average_seconds,
                ]
                .into_iter()
                .all(measurement)
            {
                return Err(EnergyDayInvalid::Measurement);
            }
        }
        Ok(())
    }
}

/// A shared day, with the device that sent it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SharedEnergyDay {
    pub device: Uuid,
    pub device_name: String,
    pub platform: String,
    pub user_id: Uuid,
    pub day: NaiveDate,
    pub received_at: DateTime<Utc>,
    pub app_version: String,
    pub os_version: String,
    pub model: String,
    pub totals: EnergyTotals,
    pub actions: Vec<EnergyAction>,
}

/// Stores a device's days, replacing any it sent before for the same day.
/// `None` when the device is unknown or revoked. The first days a device
/// shares are audited as its member turning sharing on. The caller
/// validates the days first.
pub async fn store_device_energy(
    pool: &PgPool,
    tenant_id: Uuid,
    device: Uuid,
    days: &[EnergyDay],
    correlation_id: Option<Uuid>,
) -> Result<Option<usize>, DbError> {
    let mut tx = begin_tenant_tx(pool, tenant_id).await?;
    // FOR SHARE waits for a revocation in progress, which deletes the
    // device's days, so none are stored after it.
    let member: Option<Uuid> = sqlx::query_scalar(
        "SELECT user_id FROM devices WHERE tenant_id = $1 AND id = $2 AND revoked_at IS NULL FOR SHARE",
    )
    .bind(tenant_id)
    .bind(device)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(member) = member else {
        tx.commit().await?;
        return Ok(None);
    };
    let sharing: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM device_energy_days WHERE tenant_id = $1 AND device = $2)",
    )
    .bind(tenant_id)
    .bind(device)
    .fetch_one(&mut *tx)
    .await?;
    for day in days {
        sqlx::query(
            "INSERT INTO device_energy_days \
               (tenant_id, device, day, received_at, app_version, os_version, model, totals, actions) \
             VALUES ($1, $2, $3, now(), $4, $5, $6, $7, $8) \
             ON CONFLICT (tenant_id, device, day) DO UPDATE SET \
               received_at = excluded.received_at, app_version = excluded.app_version, \
               os_version = excluded.os_version, model = excluded.model, \
               totals = excluded.totals, actions = excluded.actions",
        )
        .bind(tenant_id)
        .bind(device)
        .bind(day.day)
        .bind(&day.app_version)
        .bind(&day.os_version)
        .bind(&day.model)
        .bind(Json(&day.totals))
        .bind(Json(&day.actions))
        .execute(&mut *tx)
        .await?;
    }
    if !sharing {
        audit_energy(
            &mut tx,
            tenant_id,
            member,
            correlation_id,
            "devices.energy.shared",
            device,
            days.len(),
        )
        .await?;
    }
    tx.commit().await?;
    Ok(Some(days.len()))
}

async fn audit_energy(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant_id: Uuid,
    actor_id: Uuid,
    correlation_id: Option<Uuid>,
    action: &str,
    device: Uuid,
    days: usize,
) -> Result<(), DbError> {
    sqlx::query(
        "INSERT INTO audit_log (id, tenant_id, actor_id, correlation_id, action, target, metadata) \
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(Uuid::now_v7())
    .bind(tenant_id)
    .bind(actor_id)
    .bind(correlation_id)
    .bind(action)
    .bind(format!("device:{device}"))
    .bind(serde_json::json!({"days": days}))
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Deletes every day a device shared, and audits it when there were any:
/// what a member's device does when they turn sharing off. Returns how
/// many days were deleted.
pub async fn delete_device_energy(
    pool: &PgPool,
    tenant_id: Uuid,
    device: Uuid,
    actor_id: Uuid,
    correlation_id: Option<Uuid>,
) -> Result<u64, DbError> {
    let mut tx = begin_tenant_tx(pool, tenant_id).await?;
    // An upload holds the device row FOR SHARE until it commits: waiting
    // for it here means the deletion below sees, and deletes, its days.
    sqlx::query("SELECT 1 FROM devices WHERE tenant_id = $1 AND id = $2 FOR UPDATE")
        .bind(tenant_id)
        .bind(device)
        .execute(&mut *tx)
        .await?;
    let deleted =
        sqlx::query("DELETE FROM device_energy_days WHERE tenant_id = $1 AND device = $2")
            .bind(tenant_id)
            .bind(device)
            .execute(&mut *tx)
            .await?
            .rows_affected();
    if deleted > 0 {
        let days = usize::try_from(deleted).unwrap_or(usize::MAX);
        audit_energy(
            &mut tx,
            tenant_id,
            actor_id,
            correlation_id,
            "devices.energy.deleted",
            device,
            days,
        )
        .await?;
    }
    tx.commit().await?;
    Ok(deleted)
}

type SharedRow = (
    Uuid,
    String,
    String,
    Uuid,
    NaiveDate,
    DateTime<Utc>,
    String,
    String,
    String,
    Json<EnergyTotals>,
    Json<Vec<EnergyAction>>,
);

/// Where a page of shared days ends: the next page starts after this day
/// and device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EnergyCursor {
    pub day: NaiveDate,
    pub device: Uuid,
}

/// Up to `limit` days the workspace's devices shared since `since`, newest
/// day first, then by device, after `after`. Only devices that are not
/// revoked and whose member is still a member: what a member's revoked
/// device shared is deleted with the revocation, and the worker deletes
/// what a former member's devices shared.
pub async fn shared_device_energy(
    pool: &PgPool,
    tenant_id: Uuid,
    since: NaiveDate,
    after: Option<EnergyCursor>,
    limit: i64,
) -> Result<Vec<SharedEnergyDay>, DbError> {
    let mut tx = begin_tenant_tx(pool, tenant_id).await?;
    let rows: Vec<SharedRow> = sqlx::query_as(
        "SELECT energy.device, device.name, device.platform, device.user_id, energy.day, \
                energy.received_at, energy.app_version, energy.os_version, energy.model, \
                energy.totals, energy.actions \
         FROM device_energy_days AS energy \
         JOIN devices AS device ON device.tenant_id = energy.tenant_id AND device.id = energy.device \
         JOIN memberships AS membership \
           ON membership.tenant_id = device.tenant_id AND membership.user_id = device.user_id \
         WHERE energy.tenant_id = $1 AND energy.day >= $2 AND device.revoked_at IS NULL \
           AND ($3::date IS NULL OR energy.day < $3 OR (energy.day = $3 AND energy.device > $4)) \
         ORDER BY energy.day DESC, energy.device \
         LIMIT $5",
    )
    .bind(tenant_id)
    .bind(since)
    .bind(after.map(|cursor| cursor.day))
    .bind(after.map(|cursor| cursor.device))
    .bind(limit.clamp(1, 1000))
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(rows
        .into_iter()
        .map(
            |(
                device,
                device_name,
                platform,
                user_id,
                day,
                received_at,
                app_version,
                os_version,
                model,
                totals,
                actions,
            )| SharedEnergyDay {
                device,
                device_name,
                platform,
                user_id,
                day,
                received_at,
                app_version,
                os_version,
                model,
                totals: totals.0,
                actions: actions.0,
            },
        )
        .collect())
}

/// Deletes up to `limit` days older than `days`, across workspaces,
/// through the worker's bounded routine. Returns how many were deleted.
pub async fn purge_device_energy(
    worker_pool: &PgPool,
    days: i32,
    limit: i32,
) -> Result<i64, DbError> {
    Ok(
        sqlx::query_scalar("SELECT platform_purge_device_energy($1, $2)")
            .bind(days)
            .bind(limit)
            .fetch_one(worker_pool)
            .await?,
    )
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
    fn a_days_summary_is_accepted() {
        assert_eq!(day().validate(today()), Ok(()));
        let mut tomorrow = day();
        tomorrow.day = today() + Duration::days(1);
        assert_eq!(tomorrow.validate(today()), Ok(()));
    }

    #[test]
    fn days_outside_the_kept_window_are_refused() {
        for offset in [2, -91, -400] {
            let mut moved = day();
            moved.day = today() + Duration::days(offset);
            assert_eq!(
                moved.validate(today()),
                Err(EnergyDayInvalid::Day),
                "{offset}"
            );
        }
    }

    #[test]
    fn labels_carry_only_what_the_table_accepts() {
        for (field, value) in [
            ("app", "0.4.0<script>"),
            ("os", "18.2'; DROP"),
            ("model", "iPhone\n16"),
            ("model", &"x".repeat(49)),
        ] {
            let mut bad = day();
            match field {
                "app" => bad.app_version = value.into(),
                "os" => bad.os_version = value.into(),
                _ => bad.model = value.into(),
            }
            assert_eq!(
                bad.validate(today()),
                Err(EnergyDayInvalid::Label),
                "{value}"
            );
        }
    }

    #[test]
    fn measurements_must_be_plausible_numbers() {
        for value in [-1.0, f64::NAN, f64::INFINITY, 1e16] {
            let mut bad = day();
            bad.totals.written_bytes = value;
            assert_eq!(bad.validate(today()), Err(EnergyDayInvalid::Measurement));
            let mut bad = day();
            bad.actions[0].average_seconds = value;
            assert_eq!(bad.validate(today()), Err(EnergyDayInvalid::Measurement));
        }
        let mut bad = day();
        bad.actions[0].count = COUNT_MAX + 1;
        assert_eq!(bad.validate(today()), Err(EnergyDayInvalid::Measurement));
    }

    #[test]
    fn actions_are_bounded_well_named_and_unique() {
        for name in ["", "Sync", "9sync", "sync-push", "a.b", &"a".repeat(49)] {
            let mut bad = day();
            bad.actions[0].name = name.into();
            assert_eq!(
                bad.validate(today()),
                Err(EnergyDayInvalid::Actions),
                "{name}"
            );
        }
        let mut twice = day();
        twice.actions.push(twice.actions[0].clone());
        assert_eq!(twice.validate(today()), Err(EnergyDayInvalid::Actions));
        let mut many = day();
        many.actions = (0..=DEVICE_ENERGY_ACTIONS_MAX)
            .map(|index| EnergyAction {
                name: format!("action_{index}"),
                ..EnergyAction::default()
            })
            .collect();
        assert_eq!(many.validate(today()), Err(EnergyDayInvalid::Actions));
    }

    #[test]
    fn unknown_fields_are_refused() {
        let body = serde_json::json!({
            "day": "2026-12-07", "app_version": "1", "os_version": "18", "model": "iPhone16,1",
            "totals": {"cpu_seconds": 1.0, "gpu_seconds": 0.0, "foreground_seconds": 0.0,
                       "background_seconds": 0.0, "written_bytes": 0.0, "wifi_up_bytes": 0.0,
                       "wifi_down_bytes": 0.0, "cellular_up_bytes": 0.0, "cellular_down_bytes": 0.0},
            "actions": [], "workspace": "acme"
        });
        assert!(serde_json::from_value::<EnergyDay>(body).is_err());
    }
}
