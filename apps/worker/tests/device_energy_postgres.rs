//! Real-PostgreSQL acceptance for the battery summaries devices share
//! (migration 0060): a device stores its own days in its own workspace,
//! never another's, a revoked device stores nothing, turning sharing on
//! and off is audited, revoking a device deletes what it shared, the
//! workspace reads its days a page at a time and never a revoked device's
//! or a former member's, and the worker purges days past retention and a
//! former member's through its routine only. Run with `bash scripts/test-plugin-runtime.sh`.

use chrono::{Duration, Utc};
use platform_db::{EnergyAction, EnergyDay, EnergyTotals};
use sqlx::{postgres::PgPoolOptions, PgPool};
use uuid::Uuid;

async fn pool(variable: &str) -> PgPool {
    let url = std::env::var(variable).unwrap_or_else(|_| panic!("{variable} is set"));
    PgPoolOptions::new()
        .max_connections(4)
        .connect(&url)
        .await
        .unwrap_or_else(|error| panic!("connect {variable}: {error}"))
}

async fn workspace(migrator: &PgPool, name: &str) -> (Uuid, Uuid) {
    let tenant = Uuid::now_v7();
    let user = Uuid::now_v7();
    for statement in [
        "INSERT INTO tenants (id, display_name) VALUES ($1, $3)",
        "INSERT INTO users (id, display_name) VALUES ($2, $3)",
        "INSERT INTO memberships (tenant_id, user_id) VALUES ($1, $2)",
    ] {
        sqlx::query(statement)
            .bind(tenant)
            .bind(user)
            .bind(name)
            .execute(migrator)
            .await
            .unwrap_or_else(|error| panic!("{statement}: {error}"));
    }
    (tenant, user)
}

async fn device(migrator: &PgPool, tenant: Uuid, user: Uuid, revoked: bool) -> Uuid {
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO devices (tenant_id, id, user_id, name, platform, created_at, last_seen_at, \
         revoked_at, revoked_reason) \
         VALUES ($1, $2, $3, 'Phone', 'ios', now(), now(), \
         CASE WHEN $4 THEN now() END, CASE WHEN $4 THEN 'revoked' END)",
    )
    .bind(tenant)
    .bind(id)
    .bind(user)
    .bind(revoked)
    .execute(migrator)
    .await
    .expect("device");
    id
}

fn day(offset: i64, cpu_seconds: f64) -> EnergyDay {
    EnergyDay {
        day: Utc::now().date_naive() - Duration::days(offset),
        app_version: "0.4.0".into(),
        os_version: "18.2".into(),
        model: "iPhone16,1".into(),
        totals: EnergyTotals {
            cpu_seconds,
            ..EnergyTotals::default()
        },
        actions: vec![EnergyAction {
            name: "sync_push".into(),
            count: 3,
            ..EnergyAction::default()
        }],
    }
}

#[tokio::test]
#[ignore = "needs PostgreSQL: run scripts/test-plugin-runtime.sh"]
async fn devices_share_their_own_days_and_the_worker_purges_old_ones() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let worker_pool = pool("PLATFORM_TEST_WORKER_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let (tenant, user) = workspace(&migrator, "Energy A").await;
    let (other_tenant, other_user) = workspace(&migrator, "Energy B").await;
    let phone = device(&migrator, tenant, user, false).await;
    let revoked = device(&migrator, tenant, user, true).await;
    let other_phone = device(&migrator, other_tenant, other_user, false).await;

    // A device stores its days, and a day sent again replaces the first.
    assert_eq!(
        platform_db::store_device_energy(&app, tenant, phone, &[day(1, 1.0), day(0, 2.0)], None)
            .await
            .expect("store"),
        Some(2)
    );
    platform_db::store_device_energy(&app, tenant, phone, &[day(0, 5.0)], None)
        .await
        .expect("store again");
    let shared = platform_db::shared_device_energy(&app, tenant, day(30, 0.0).day, None, 100)
        .await
        .expect("read");
    assert_eq!(shared.len(), 2);
    assert_eq!(shared[0].day, day(0, 0.0).day);
    assert_eq!(shared[0].totals.cpu_seconds, 5.0);
    assert_eq!(shared[0].actions[0].name, "sync_push");

    // A revoked device stores nothing; another workspace's device is not
    // this workspace's, so its tenant context cannot store for it.
    assert_eq!(
        platform_db::store_device_energy(&app, tenant, revoked, &[day(0, 1.0)], None)
            .await
            .expect("revoked"),
        None
    );
    assert_eq!(
        platform_db::store_device_energy(&app, tenant, other_phone, &[day(0, 1.0)], None)
            .await
            .expect("foreign"),
        None
    );
    platform_db::store_device_energy(&app, other_tenant, other_phone, &[day(0, 9.0)], None)
        .await
        .expect("other store");
    // Each workspace reads only its own.
    let others = platform_db::shared_device_energy(&app, other_tenant, day(30, 0.0).day, None, 100)
        .await
        .expect("other read");
    assert_eq!(others.len(), 1);
    assert_eq!(others[0].device, other_phone);
    assert_eq!(
        platform_db::shared_device_energy(&app, tenant, day(30, 0.0).day, None, 100)
            .await
            .expect("read")
            .len(),
        2
    );
    // Without a tenant context, the application role sees no row.
    let unscoped: i64 = sqlx::query_scalar("SELECT count(*) FROM device_energy_days")
        .fetch_one(&app)
        .await
        .expect("unscoped");
    assert_eq!(unscoped, 0);
    // The worker role reaches the table only through its routine.
    assert!(
        sqlx::query("SELECT count(*) FROM device_energy_days")
            .execute(&worker_pool)
            .await
            .is_err(),
        "the worker role read device_energy_days directly"
    );

    // The worker deletes days past retention, in every workspace, and
    // nothing newer.
    sqlx::query(
        "UPDATE device_energy_days SET day = day - 200 WHERE tenant_id = $1 AND device = $2 \
         AND day = current_date - 1",
    )
    .bind(tenant)
    .bind(phone)
    .execute(&migrator)
    .await
    .expect("age");
    let purged = worker::device_energy::purge_old_device_energy(&worker_pool)
        .await
        .expect("purge");
    assert!(purged >= 1);
    let left: Vec<(Uuid, i32)> = sqlx::query_as(
        "SELECT device, current_date - day FROM device_energy_days WHERE tenant_id IN ($1, $2) \
         ORDER BY 1",
    )
    .bind(tenant)
    .bind(other_tenant)
    .fetch_all(&migrator)
    .await
    .expect("left");
    assert_eq!(left.len(), 2);
    assert!(left.iter().all(|(_, age)| *age == 0));

    // Turning sharing off deletes the device's days and audits it once.
    let correlation = Uuid::now_v7();
    assert_eq!(
        platform_db::delete_device_energy(&app, tenant, phone, user, Some(correlation))
            .await
            .expect("delete"),
        1
    );
    assert_eq!(
        platform_db::delete_device_energy(&app, tenant, phone, user, None)
            .await
            .expect("delete again"),
        0
    );
    let audited: Vec<(String, String, serde_json::Value)> = sqlx::query_as(
        "SELECT action, target, metadata FROM audit_log WHERE tenant_id = $1 \
         AND action = 'devices.energy.deleted'",
    )
    .bind(tenant)
    .fetch_all(&migrator)
    .await
    .expect("audit");
    assert_eq!(
        audited,
        vec![(
            "devices.energy.deleted".to_owned(),
            format!("device:{phone}"),
            serde_json::json!({"days": 1})
        )]
    );
    // Turning sharing on is audited once, with the first days.
    let shared_audits: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_log WHERE tenant_id = $1 AND action = 'devices.energy.shared' \
         AND target = $2 AND actor_id = $3 AND metadata = '{\"days\": 2}'::jsonb",
    )
    .bind(tenant)
    .bind(format!("device:{phone}"))
    .bind(user)
    .fetch_one(&migrator)
    .await
    .expect("shared audit");
    assert_eq!(shared_audits, 1);

    // Pages: newest day first, then by device, resuming after a cursor.
    let tablet = device(&migrator, tenant, user, false).await;
    platform_db::store_device_energy(&app, tenant, phone, &[day(0, 1.0), day(2, 1.0)], None)
        .await
        .expect("phone");
    platform_db::store_device_energy(&app, tenant, tablet, &[day(0, 1.0)], None)
        .await
        .expect("tablet");
    let since = day(30, 0.0).day;
    let mut seen = Vec::new();
    let mut after = None;
    loop {
        let page = platform_db::shared_device_energy(&app, tenant, since, after, 1)
            .await
            .expect("page");
        let Some(last) = page.last() else { break };
        after = Some(platform_db::EnergyCursor {
            day: last.day,
            device: last.device,
        });
        seen.extend(page.iter().map(|row| (row.day, row.device)));
    }
    let mut expected = vec![
        (day(0, 0.0).day, phone),
        (day(0, 0.0).day, tablet),
        (day(2, 0.0).day, phone),
    ];
    expected[..2].sort_by_key(|(_, device)| *device);
    assert_eq!(seen, expected);

    // Revoking a device deletes what it shared, in the same transaction,
    // and the revocation's audit says how many days went.
    platform_db::revoke_device(
        &app,
        tenant,
        tablet,
        None,
        user,
        platform_db::RevokeReason::Revoked,
        None,
    )
    .await
    .expect("revoke")
    .expect("tablet exists");
    let tablet_days: i64 =
        sqlx::query_scalar("SELECT count(*) FROM device_energy_days WHERE device = $1")
            .bind(tablet)
            .fetch_one(&migrator)
            .await
            .expect("tablet days");
    assert_eq!(tablet_days, 0);
    let revoked_metadata: serde_json::Value = sqlx::query_scalar(
        "SELECT metadata FROM audit_log WHERE action = 'devices.device.revoked' AND target = $1",
    )
    .bind(format!("device:{tablet}"))
    .fetch_one(&migrator)
    .await
    .expect("revoke audit");
    assert_eq!(
        revoked_metadata,
        serde_json::json!({"reason": "revoked", "energy_days": 1})
    );

    // A member who leaves: their device's days are not read, and the
    // worker deletes them.
    sqlx::query("DELETE FROM memberships WHERE tenant_id = $1 AND user_id = $2")
        .bind(tenant)
        .bind(user)
        .execute(&migrator)
        .await
        .expect("leave");
    assert!(
        platform_db::shared_device_energy(&app, tenant, since, None, 100)
            .await
            .expect("read after leaving")
            .is_empty()
    );
    worker::device_energy::purge_old_device_energy(&worker_pool)
        .await
        .expect("purge a former member's");
    let former: i64 =
        sqlx::query_scalar("SELECT count(*) FROM device_energy_days WHERE tenant_id = $1")
            .bind(tenant)
            .fetch_one(&migrator)
            .await
            .expect("former member's days");
    assert_eq!(former, 0);

    // Deleting a device deletes what it shared.
    sqlx::query("DELETE FROM devices WHERE tenant_id = $1 AND id = $2")
        .bind(other_tenant)
        .bind(other_phone)
        .execute(&migrator)
        .await
        .expect("delete device");
    assert!(
        platform_db::shared_device_energy(&app, other_tenant, day(30, 0.0).day, None, 100)
            .await
            .expect("read")
            .is_empty()
    );
}

/// Turning sharing off while an upload is still storing a day: the
/// deletion waits for the upload and deletes its day too, so nothing the
/// device sent survives a successful opt-out.
#[tokio::test]
#[ignore = "needs PostgreSQL: run scripts/test-plugin-runtime.sh"]
async fn turning_sharing_off_deletes_an_upload_still_in_flight() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let (tenant, user) = workspace(&migrator, "Energy race").await;
    let phone = device(&migrator, tenant, user, false).await;

    // An upload part way: the device row locked as a store locks it, and a
    // day written but not committed.
    let mut upload = app.begin().await.expect("begin upload");
    sqlx::query("SELECT pg_catalog.set_config('app.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *upload)
        .await
        .expect("tenant");
    sqlx::query("SELECT 1 FROM devices WHERE tenant_id = $1 AND id = $2 FOR SHARE")
        .bind(tenant)
        .bind(phone)
        .execute(&mut *upload)
        .await
        .expect("lock");
    sqlx::query(
        "INSERT INTO device_energy_days (tenant_id, device, day, received_at, app_version, \
         os_version, model, totals, actions) \
         VALUES ($1, $2, current_date, now(), '0.4.0', '18.2', 'iPhone16,1', '{}', '[]')",
    )
    .bind(tenant)
    .bind(phone)
    .execute(&mut *upload)
    .await
    .expect("day");

    let opt_out = tokio::spawn({
        let app = app.clone();
        async move { platform_db::delete_device_energy(&app, tenant, phone, user, None).await }
    });
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    upload.commit().await.expect("commit upload");
    opt_out.await.expect("join").expect("opt out");

    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM device_energy_days WHERE device = $1")
        .bind(phone)
        .fetch_one(&migrator)
        .await
        .expect("left");
    assert_eq!(left, 0, "an upload in flight survived turning sharing off");
}
