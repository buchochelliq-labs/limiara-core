//! Retention of the battery summaries devices share
//! (docs/operations/battery.md): a day older than
//! `DEVICE_ENERGY_RETENTION_DAYS` is deleted. The worker reaches the
//! summaries only through the bounded `platform_purge_device_energy`
//! routine, which returns counts.

use sqlx::PgPool;
use std::time::Duration;

/// Days deleted per routine call; a pass repeats until a call deletes fewer.
const PURGE_BATCH: i32 = 1000;

/// Runs one retention pass and returns how many days it deleted.
pub async fn purge_old_device_energy(worker_pool: &PgPool) -> Result<i64, platform_db::DbError> {
    let mut total = 0;
    loop {
        let deleted = platform_db::purge_device_energy(
            worker_pool,
            platform_db::DEVICE_ENERGY_RETENTION_DAYS,
            PURGE_BATCH,
        )
        .await?;
        total += deleted;
        if deleted < i64::from(PURGE_BATCH) {
            return Ok(total);
        }
    }
}

/// Runs retention passes for the life of the process.
pub async fn run(worker_pool: PgPool, interval: Duration) {
    let mut ticks = tokio::time::interval(interval);
    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        ticks.tick().await;
        match purge_old_device_energy(&worker_pool).await {
            Ok(0) => {}
            Ok(deleted) => tracing::info!(deleted, "device battery summary retention pass"),
            Err(error) => {
                tracing::warn!(error = %error, "device battery summary retention pass failed")
            }
        }
    }
}
