//! The object engine conformance suite on PostgreSQL, through the runtime
//! role under forced row-level security. Run with
//! `bash scripts/test-plugin-runtime.sh`.

mod conformance;

use platform_objects::query::bin;
use platform_objects::query::plan::Param;
use platform_objects::query::sql::Dialect;
use platform_objects::store::postgres::{bin_removal_reads, recycle_bin_reads};
use platform_objects::store::PostgresObjectStore;
use platform_objects::{ChangeKind, ObjectStore, RecordChange};
use sqlx::postgres::PgPoolOptions;
use std::sync::Arc;
use uuid::Uuid;

async fn pool(variable: &str) -> sqlx::PgPool {
    PgPoolOptions::new()
        .max_connections(4)
        .connect(&std::env::var(variable).unwrap_or_else(|_| panic!("{variable}")))
        .await
        .expect("connect")
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_passes_the_draft_settings_conformance_suite() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    let other = Uuid::now_v7();
    for (id, name) in [(tenant, "Draft settings"), (other, "Draft settings, other")] {
        sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, $2)")
            .bind(id)
            .bind(name)
            .execute(&migrator)
            .await
            .expect("tenant");
    }
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app.clone()));
    let changes = conformance::draft_settings::run(store, tenant).await;

    // Each change left one event and one audit entry, in its transaction.
    let events: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM outbox WHERE tenant_id = $1 \
         AND event_type = 'platform.objects.draft-settings-updated.v1' \
         AND envelope->'payload' ? 'expiry_days' AND envelope->'payload' ? 'previous_expiry_days'",
    )
    .bind(tenant)
    .fetch_one(&migrator)
    .await
    .expect("events");
    assert_eq!(events, changes);
    let audited: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_log WHERE tenant_id = $1 \
         AND action = 'objects.draft_settings.updated' AND target = 'draft_settings'",
    )
    .bind(tenant)
    .fetch_one(&migrator)
    .await
    .expect("audit");
    assert_eq!(audited, changes);

    // Forced RLS with both policies: no rows without a workspace context,
    // only its own inside one, and no writes into another workspace.
    let forced: (bool, bool) = sqlx::query_as(
        "SELECT relrowsecurity, relforcerowsecurity FROM pg_class WHERE relname = 'record_draft_settings'",
    )
    .fetch_one(&migrator)
    .await
    .expect("rls flags");
    assert_eq!(forced, (true, true));
    let policies: Vec<String> = sqlx::query_scalar(
        "SELECT policyname::text FROM pg_policies WHERE tablename = 'record_draft_settings' ORDER BY 1",
    )
    .fetch_all(&migrator)
    .await
    .expect("policies");
    assert_eq!(
        policies,
        [
            "record_draft_settings_migrator_management",
            "record_draft_settings_tenant_isolation"
        ]
    );
    let visible: i64 = sqlx::query_scalar("SELECT count(*) FROM record_draft_settings")
        .fetch_one(&app)
        .await
        .expect("no context");
    assert_eq!(visible, 0, "record_draft_settings without app.tenant_id");
    let mut tx = platform_db::begin_tenant_tx(&app, other)
        .await
        .expect("other");
    let foreign: i64 =
        sqlx::query_scalar("SELECT count(*) FROM record_draft_settings WHERE tenant_id = $1")
            .bind(tenant)
            .fetch_one(&mut *tx)
            .await
            .expect("foreign");
    assert_eq!(foreign, 0, "another workspace cannot read the setting");
    let smuggled =
        sqlx::query("INSERT INTO record_draft_settings (tenant_id, expiry_days) VALUES ($1, 2)")
            .bind(tenant)
            .execute(&mut *tx)
            .await;
    assert!(
        smuggled.is_err(),
        "another workspace cannot write the setting"
    );
    drop(tx);
    let mut tx = platform_db::begin_tenant_tx(&app, tenant)
        .await
        .expect("own");
    let own: i64 = sqlx::query_scalar("SELECT count(*) FROM record_draft_settings")
        .fetch_one(&mut *tx)
        .await
        .expect("own");
    assert_eq!(own, 1);
    drop(tx);

    // Out-of-range values are refused by the table too.
    let refused =
        sqlx::query("UPDATE record_draft_settings SET expiry_days = 91 WHERE tenant_id = $1")
            .bind(tenant)
            .execute(&migrator)
            .await;
    assert!(refused.is_err(), "the check constraint holds 1 to 90");
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_passes_the_workspace_settings_conformance_suite() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    let other = Uuid::now_v7();
    for (id, name) in [
        (tenant, "Workspace settings"),
        (other, "Workspace settings, other"),
    ] {
        sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, $2)")
            .bind(id)
            .bind(name)
            .execute(&migrator)
            .await
            .expect("tenant");
    }
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app.clone()));
    let changes = conformance::workspace_settings::run(store, tenant).await;

    // Each change left one event and one audit entry, in its transaction.
    let events: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM outbox WHERE tenant_id = $1 \
         AND event_type = 'platform.objects.workspace-settings-updated.v1' \
         AND envelope->'payload' ? 'time_zone' AND envelope->'payload' ? 'previous_time_zone' \
         AND envelope->'payload' ? 'previous_address_lookup' \
         AND envelope->'payload' ? 'previous_contacts_export_ios'",
    )
    .bind(tenant)
    .fetch_one(&migrator)
    .await
    .expect("events");
    assert_eq!(events, changes);
    let audited: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_log WHERE tenant_id = $1 \
         AND action = 'objects.workspace_settings.updated' AND target = 'workspace_settings'",
    )
    .bind(tenant)
    .fetch_one(&migrator)
    .await
    .expect("audit");
    assert_eq!(audited, changes);
    // Allow Add to Contacts turned on and off again (ADR 0052 §2), each
    // audited with the value before.
    let turned: Vec<(bool, bool)> = sqlx::query_as(
        "SELECT (metadata->>'previous_contacts_export_ios')::boolean, \
         (metadata->>'contacts_export_ios')::boolean FROM audit_log \
         WHERE tenant_id = $1 AND action = 'objects.workspace_settings.updated' \
         AND metadata->'previous_contacts_export_ios' <> metadata->'contacts_export_ios' \
         ORDER BY occurred_at, id",
    )
    .bind(tenant)
    .fetch_all(&migrator)
    .await
    .expect("audited changes");
    assert_eq!(
        turned,
        [(false, true), (true, false), (false, true), (true, false)]
    );

    // Forced RLS with both policies: no rows without a workspace context,
    // only its own inside one, and no writes into another workspace.
    let forced: (bool, bool) = sqlx::query_as(
        "SELECT relrowsecurity, relforcerowsecurity FROM pg_class WHERE relname = 'workspace_settings'",
    )
    .fetch_one(&migrator)
    .await
    .expect("rls flags");
    assert_eq!(forced, (true, true));
    let policies: Vec<String> = sqlx::query_scalar(
        "SELECT policyname::text FROM pg_policies WHERE tablename = 'workspace_settings' ORDER BY 1",
    )
    .fetch_all(&migrator)
    .await
    .expect("policies");
    assert_eq!(
        policies,
        [
            "workspace_settings_migrator_management",
            "workspace_settings_tenant_isolation"
        ]
    );
    let visible: i64 = sqlx::query_scalar("SELECT count(*) FROM workspace_settings")
        .fetch_one(&app)
        .await
        .expect("no context");
    assert_eq!(visible, 0, "workspace_settings without app.tenant_id");
    let mut tx = platform_db::begin_tenant_tx(&app, other)
        .await
        .expect("other");
    let foreign: i64 =
        sqlx::query_scalar("SELECT count(*) FROM workspace_settings WHERE tenant_id = $1")
            .bind(tenant)
            .fetch_one(&mut *tx)
            .await
            .expect("foreign");
    assert_eq!(foreign, 0, "another workspace cannot read the setting");
    let smuggled =
        sqlx::query("INSERT INTO workspace_settings (tenant_id, time_zone) VALUES ($1, 'UTC')")
            .bind(tenant)
            .execute(&mut *tx)
            .await;
    assert!(
        smuggled.is_err(),
        "another workspace cannot write the setting"
    );
    drop(tx);
    let mut tx = platform_db::begin_tenant_tx(&app, tenant)
        .await
        .expect("own");
    let own: i64 = sqlx::query_scalar("SELECT count(*) FROM workspace_settings")
        .fetch_one(&mut *tx)
        .await
        .expect("own");
    assert_eq!(own, 1);
    drop(tx);

    // An overlong name is refused by the table too.
    let refused = sqlx::query(
        "UPDATE workspace_settings SET time_zone = repeat('A', 65) WHERE tenant_id = $1",
    )
    .bind(tenant)
    .execute(&migrator)
    .await;
    assert!(refused.is_err(), "the check constraint holds 64 characters");
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_passes_the_formula_field_conformance_suite() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Formula field conformance')")
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    conformance::formulas::run(store, tenant).await;
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_passes_the_composite_conformance_suite() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Composite conformance')")
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    conformance::composite::run(store, tenant).await;
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_passes_the_bulk_job_conformance_suite() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Bulk job conformance')")
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    conformance::bulk::run(store, tenant).await;
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_passes_the_automation_job_conformance_suite() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Automation job conformance')")
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    conformance::jobs::run(store, tenant).await;
}

#[test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
fn postgres_store_passes_the_automation_conformance_suite() {
    conformance::on_large_stack(automation_suite);
}

/// Saves nest through automations, which in debug builds takes more stack
/// than a test thread's.
async fn automation_suite() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Automation conformance')")
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    conformance::automations::run(store, tenant).await;
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_passes_the_previous_lookup_conformance_suite() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO tenants (id, display_name) VALUES ($1, 'Previous lookup conformance')",
    )
    .bind(tenant)
    .execute(&migrator)
    .await
    .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    conformance::previous_lookups::run(store, tenant).await;
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_passes_the_record_filter_conformance_suite() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Record filter conformance')")
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    conformance::record_filters::run(store, tenant).await;
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_passes_the_composed_text_conformance_suite() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Composed text conformance')")
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    conformance::composed_text::run(store, tenant).await;
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_passes_the_relationship_conformance_suite() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Relationship conformance')")
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    conformance::relationships::run(store, tenant).await;
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_passes_the_rollup_conformance_suite() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Roll-up conformance')")
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    conformance::rollups::run(store, tenant).await;
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_serialises_rollup_creation() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Roll-up locks')")
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    conformance::rollups::locks(store, tenant).await;
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_serialises_master_detail_changes() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Master-detail locks')")
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    conformance::relationships::locks(store, tenant).await;
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_passes_the_validation_rule_conformance_suite() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO tenants (id, display_name) VALUES ($1, 'Validation rule conformance')",
    )
    .bind(tenant)
    .execute(&migrator)
    .await
    .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    conformance::rules::run(store, tenant).await;
}

/// The template's changes are audited and published without its text.
#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_prepares_action_messages() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Action message conformance')")
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    conformance::action_messages::run(store, tenant).await;

    let audited: Vec<(String,)> = sqlx::query_as(
        "SELECT metadata::text FROM audit_log \
         WHERE tenant_id = $1 AND action = 'objects.quick_action.message_changed'",
    )
    .bind(tenant)
    .fetch_all(&migrator)
    .await
    .expect("audit");
    assert!(audited.len() >= 4, "{}", audited.len());
    assert!(audited
        .iter()
        .any(|(metadata,)| metadata.contains("\"custom\": true")));
    assert!(audited
        .iter()
        .any(|(metadata,)| metadata.contains("\"custom\": false")));
    let mark = conformance::action_messages::TEMPLATE_MARK;
    let everything: Vec<(String,)> = sqlx::query_as(
        "SELECT metadata::text FROM audit_log WHERE tenant_id = $1 \
         UNION ALL SELECT envelope::text FROM outbox WHERE tenant_id = $1",
    )
    .bind(tenant)
    .fetch_all(&migrator)
    .await
    .expect("evidence");
    assert!(everything.iter().all(|(text,)| !text.contains(mark)));
    assert!(everything
        .iter()
        .all(|(text,)| !text.contains("message.sent") && !text.contains("message.prepared")));
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_passes_the_quick_action_conformance_suite() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Quick action conformance')")
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    conformance::quick_actions::run(store, tenant).await;

    // Every change left its event; none carries a preset value.
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT event_type, envelope::text FROM outbox \
         WHERE tenant_id = $1 AND event_type LIKE 'platform.objects.quick-action-%'",
    )
    .bind(tenant)
    .fetch_all(&migrator)
    .await
    .expect("events");
    for kind in ["created", "updated", "deleted"] {
        let event = format!("platform.objects.quick-action-{kind}.v1");
        assert!(rows.iter().any(|(found, _)| *found == event), "{event}");
    }
    assert!(rows
        .iter()
        .all(|(_, envelope)| !envelope.contains(conformance::quick_actions::SECRET_PRESET)));
    let audited: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_log WHERE tenant_id = $1 AND action LIKE 'objects.quick_action.%'",
    )
    .bind(tenant)
    .fetch_one(&migrator)
    .await
    .expect("audit");
    assert_eq!(audited, i64::try_from(rows.len()).expect("count"));
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_passes_the_path_conformance_suite() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Path conformance')")
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    conformance::paths::run(store, tenant).await;
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_passes_the_calendar_fields_conformance_suite() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO tenants (id, display_name) VALUES ($1, 'Calendar fields conformance')",
    )
    .bind(tenant)
    .execute(&migrator)
    .await
    .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    conformance::calendar_fields::run(store, tenant).await;
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_passes_the_device_pins_conformance_suite() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Device pins conformance')")
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    conformance::device_pins::run(store, tenant).await;
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_passes_the_arrival_prompts_conformance_suite() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO tenants (id, display_name) VALUES ($1, 'Arrival prompts conformance')",
    )
    .bind(tenant)
    .execute(&migrator)
    .await
    .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    conformance::arrival_prompts::run(store, tenant).await;
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_passes_the_progress_activities_conformance_suite() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO tenants (id, display_name) VALUES ($1, 'Progress activities conformance')",
    )
    .bind(tenant)
    .execute(&migrator)
    .await
    .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    conformance::progress_activities::run(store, tenant).await;
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_passes_the_reminders_conformance_suite() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Reminders conformance')")
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    conformance::reminders::run(store, tenant).await;
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_passes_the_record_places_conformance_suite() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Places conformance')")
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    conformance::record_places::run(store, tenant).await;
}

#[test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
fn postgres_store_passes_the_job_customer_conformance_suite() {
    conformance::on_large_stack(job_customer_suite);
}

async fn job_customer_suite() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Customer conformance')")
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    conformance::job_customer::run(store, tenant).await;
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_keeps_the_earliest_pinned_records_under_the_cap() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Device pin cap conformance')")
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    conformance::device_pins::run_cap(store, tenant).await;
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_installs_contacts_objects_dormant() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Contacts conformance')")
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    conformance::contacts::run(store, tenant).await;
}

#[test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
fn postgres_store_installs_the_field_service_plugin() {
    conformance::on_large_stack(field_service_suite);
}

async fn field_service_suite() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Field service conformance')")
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    let report = conformance::field_service::run(store.clone(), tenant).await;
    let messages = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'On my way conformance')")
        .bind(messages)
        .execute(&migrator)
        .await
        .expect("tenant");
    conformance::field_service::on_my_way_reads_well(store, messages).await;
    // Each renamed and skipped declaration is audited once, in its
    // installation.
    for (action, expected) in [
        ("objects.quick_action.renamed", 1),
        ("objects.validation_rule.renamed", 1),
        ("objects.automation.renamed", report.renamed_automations),
    ] {
        let count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM audit_log WHERE tenant_id = $1 AND action = $2 \
             AND metadata->>'plugin' = 'platform.fieldservice' AND metadata ? 'renamed_to'",
        )
        .bind(tenant)
        .bind(action)
        .fetch_one(&migrator)
        .await
        .expect("audit");
        assert_eq!(count, expected, "{action}");
    }
    for (action, expected) in [
        ("objects.validation_rule.skipped", report.skipped),
        ("objects.automation.skipped", report.skipped_automations),
    ] {
        let skipped: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM audit_log WHERE tenant_id = $1 AND action = $2 \
             AND metadata->>'plugin' = 'platform.fieldservice' AND metadata ? 'reason'",
        )
        .bind(tenant)
        .bind(action)
        .fetch_one(&migrator)
        .await
        .expect("audit");
        assert_eq!(skipped, expected, "{action}");
    }
    assert_eq!(report.renamed, 2);
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_resolves_apps_for_each_member() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenants = [Uuid::now_v7(), Uuid::now_v7()];
    for tenant in tenants {
        sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Apps conformance')")
            .bind(tenant)
            .execute(&migrator)
            .await
            .expect("tenant");
    }
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    conformance::apps::run(store.clone(), tenants[0]).await;
    conformance::apps::several_plugins(store, tenants[1]).await;
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_resolves_guided_creates_for_each_member() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Guided conformance')")
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    conformance::guided_creates::run(store, tenant).await;
}

#[test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
fn postgres_store_answers_dashboard_cards_for_each_member() {
    conformance::on_large_stack(dashboard_cards_suite);
}

#[test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
fn postgres_store_keeps_workspace_cards() {
    conformance::on_large_stack(workspace_cards_suite);
}

async fn workspace_cards_suite() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    let other = Uuid::now_v7();
    for (id, name) in [
        (tenant, "Workspace cards"),
        (other, "Workspace cards, other"),
    ] {
        sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, $2)")
            .bind(id)
            .bind(name)
            .execute(&migrator)
            .await
            .expect("tenant");
    }
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app.clone()));
    let changes = conformance::app_cards::run(store, tenant).await;

    // Each change left one event and one audit entry, naming the app and
    // the report, never the report's name.
    let events: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM outbox WHERE tenant_id = $1 \
         AND event_type IN ('platform.objects.app-card-added.v1', 'platform.objects.app-card-removed.v1') \
         AND envelope->'payload'->>'app' = 'example.today:today' \
         AND envelope->'payload' ? 'report_id' \
         AND NOT (envelope::text LIKE '%Every visit%')",
    )
    .bind(tenant)
    .fetch_one(&migrator)
    .await
    .expect("events");
    assert_eq!(events, changes);
    let audited: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_log WHERE tenant_id = $1 \
         AND action IN ('apps.card.added', 'apps.card.removed') AND target = 'app:example.today:today'",
    )
    .bind(tenant)
    .fetch_one(&migrator)
    .await
    .expect("audit");
    assert_eq!(audited, changes);

    // Forced RLS with both policies: no rows without a workspace context,
    // and none of another workspace's.
    let forced: (bool, bool) = sqlx::query_as(
        "SELECT relrowsecurity, relforcerowsecurity FROM pg_class WHERE relname = 'app_report_cards'",
    )
    .fetch_one(&migrator)
    .await
    .expect("rls flags");
    assert_eq!(forced, (true, true));
    let policies: Vec<String> = sqlx::query_scalar(
        "SELECT policyname::text FROM pg_policies WHERE tablename = 'app_report_cards' ORDER BY 1",
    )
    .fetch_all(&migrator)
    .await
    .expect("policies");
    assert_eq!(
        policies,
        [
            "app_report_cards_migrator_management",
            "app_report_cards_tenant_isolation"
        ]
    );
    let visible: i64 = sqlx::query_scalar("SELECT count(*) FROM app_report_cards")
        .fetch_one(&app)
        .await
        .expect("no context");
    assert_eq!(visible, 0, "app_report_cards without app.tenant_id");
    let mut tx = platform_db::begin_tenant_tx(&app, other)
        .await
        .expect("other");
    let foreign: i64 =
        sqlx::query_scalar("SELECT count(*) FROM app_report_cards WHERE tenant_id = $1")
            .bind(tenant)
            .fetch_one(&mut *tx)
            .await
            .expect("foreign");
    assert_eq!(foreign, 0, "another workspace cannot read the cards");
    let report: Uuid =
        sqlx::query_scalar("SELECT report_id FROM app_report_cards WHERE tenant_id = $1 LIMIT 1")
            .bind(tenant)
            .fetch_one(&migrator)
            .await
            .expect("a card");
    let smuggled = sqlx::query(
        "INSERT INTO app_report_cards (tenant_id, app_id, report_id, position, added_at) \
         VALUES ($1, 'example.today:other', $2, 0, now())",
    )
    .bind(tenant)
    .bind(report)
    .execute(&mut *tx)
    .await;
    assert!(smuggled.is_err(), "another workspace cannot add a card");
    drop(tx);
    let mut tx = platform_db::begin_tenant_tx(&app, tenant)
        .await
        .expect("own");
    let own: i64 = sqlx::query_scalar("SELECT count(*) FROM app_report_cards")
        .fetch_one(&mut *tx)
        .await
        .expect("own");
    assert_eq!(own, 10);
}

#[test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
fn postgres_store_keeps_each_members_dashboard_layout() {
    conformance::on_large_stack(dashboard_layouts_suite);
}

async fn dashboard_layouts_suite() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    let other = Uuid::now_v7();
    for (id, name) in [
        (tenant, "Dashboard layouts"),
        (other, "Dashboard layouts, other"),
    ] {
        sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, $2)")
            .bind(id)
            .bind(name)
            .execute(&migrator)
            .await
            .expect("tenant");
    }
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app.clone()));
    let changes = conformance::dashboard_layouts::run(store, tenant).await;

    // Each change left one event and one audit entry, naming the app and
    // counts, never the widgets.
    let events: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM outbox WHERE tenant_id = $1 \
         AND event_type IN ('platform.objects.dashboard-layout-saved.v1', 'platform.objects.dashboard-layout-reset.v1') \
         AND envelope->'payload'->>'app' = 'example.today:today' \
         AND NOT (envelope::text LIKE '%my_visits%')",
    )
    .bind(tenant)
    .fetch_one(&migrator)
    .await
    .expect("events");
    assert_eq!(events, changes);
    let audited: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_log WHERE tenant_id = $1 \
         AND action IN ('apps.layout.saved', 'apps.layout.reset') AND target = 'app:example.today:today'",
    )
    .bind(tenant)
    .fetch_one(&migrator)
    .await
    .expect("audit");
    assert_eq!(audited, changes);

    // Forced RLS with both policies: no rows without a workspace context,
    // none of another workspace's, and none written into another.
    let forced: (bool, bool) = sqlx::query_as(
        "SELECT relrowsecurity, relforcerowsecurity FROM pg_class WHERE relname = 'dashboard_layouts'",
    )
    .fetch_one(&migrator)
    .await
    .expect("rls flags");
    assert_eq!(forced, (true, true));
    let policies: Vec<String> = sqlx::query_scalar(
        "SELECT policyname::text FROM pg_policies WHERE tablename = 'dashboard_layouts' ORDER BY 1",
    )
    .fetch_all(&migrator)
    .await
    .expect("policies");
    assert_eq!(
        policies,
        [
            "dashboard_layouts_migrator_management",
            "dashboard_layouts_tenant_isolation"
        ]
    );
    let visible: i64 = sqlx::query_scalar("SELECT count(*) FROM dashboard_layouts")
        .fetch_one(&app)
        .await
        .expect("no context");
    assert_eq!(visible, 0, "dashboard_layouts without app.tenant_id");
    let mut tx = platform_db::begin_tenant_tx(&app, other)
        .await
        .expect("other");
    let foreign: i64 =
        sqlx::query_scalar("SELECT count(*) FROM dashboard_layouts WHERE tenant_id = $1")
            .bind(tenant)
            .fetch_one(&mut *tx)
            .await
            .expect("foreign");
    assert_eq!(foreign, 0, "another workspace cannot read the arrangements");
    let smuggled = sqlx::query(
        "INSERT INTO dashboard_layouts (tenant_id, user_id, app_id, widgets, hidden, updated_at) \
         VALUES ($1, $2, 'example.today:today', '[]', '[]', now())",
    )
    .bind(tenant)
    .bind(Uuid::now_v7())
    .execute(&mut *tx)
    .await;
    assert!(smuggled.is_err(), "another workspace cannot write one");
    drop(tx);
    let mut tx = platform_db::begin_tenant_tx(&app, tenant)
        .await
        .expect("own");
    // Bob's is kept; Ana's was reset.
    let own: i64 = sqlx::query_scalar("SELECT count(*) FROM dashboard_layouts")
        .fetch_one(&mut *tx)
        .await
        .expect("own");
    assert_eq!(own, 1);
}

#[test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
fn postgres_store_keeps_each_members_own_widgets() {
    conformance::on_large_stack(personal_widgets_suite);
}

async fn personal_widgets_suite() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    let other = Uuid::now_v7();
    for (id, name) in [
        (tenant, "Personal widgets"),
        (other, "Personal widgets, other"),
    ] {
        sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, $2)")
            .bind(id)
            .bind(name)
            .execute(&migrator)
            .await
            .expect("tenant");
    }
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app.clone()));
    let changes = conformance::personal_widgets::run(store, tenant).await;

    // Each change left one event and one audit entry, naming the app and
    // the widget's id and kind, never its name or query.
    let events: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM outbox WHERE tenant_id = $1 \
         AND event_type IN ('platform.objects.personal-widget-created.v1', \
         'platform.objects.personal-widget-updated.v1', 'platform.objects.personal-widget-deleted.v1') \
         AND envelope->'payload'->>'app' = 'example.today:today' \
         AND NOT (envelope::text LIKE '%My visits%' OR envelope::text LIKE '%SELECT%')",
    )
    .bind(tenant)
    .fetch_one(&migrator)
    .await
    .expect("events");
    assert_eq!(events, changes);
    let audited: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_log WHERE tenant_id = $1 \
         AND action IN ('apps.widget.created', 'apps.widget.updated', 'apps.widget.deleted') \
         AND target = 'app:example.today:today'",
    )
    .bind(tenant)
    .fetch_one(&migrator)
    .await
    .expect("audit");
    assert_eq!(audited, changes);

    // Forced RLS with both policies: no rows without a workspace context,
    // none of another workspace's, and none written into another.
    let forced: (bool, bool) = sqlx::query_as(
        "SELECT relrowsecurity, relforcerowsecurity FROM pg_class WHERE relname = 'personal_widgets'",
    )
    .fetch_one(&migrator)
    .await
    .expect("rls flags");
    assert_eq!(forced, (true, true));
    let policies: Vec<String> = sqlx::query_scalar(
        "SELECT policyname::text FROM pg_policies WHERE tablename = 'personal_widgets' ORDER BY 1",
    )
    .fetch_all(&migrator)
    .await
    .expect("policies");
    assert_eq!(
        policies,
        [
            "personal_widgets_migrator_management",
            "personal_widgets_tenant_isolation"
        ]
    );
    let visible: i64 = sqlx::query_scalar("SELECT count(*) FROM personal_widgets")
        .fetch_one(&app)
        .await
        .expect("no context");
    assert_eq!(visible, 0, "personal_widgets without app.tenant_id");
    let mut tx = platform_db::begin_tenant_tx(&app, other)
        .await
        .expect("other");
    let foreign: i64 =
        sqlx::query_scalar("SELECT count(*) FROM personal_widgets WHERE tenant_id = $1")
            .bind(tenant)
            .fetch_one(&mut *tx)
            .await
            .expect("foreign");
    assert_eq!(foreign, 0, "another workspace cannot read the widgets");
    let smuggled = sqlx::query(
        "INSERT INTO personal_widgets \
         (tenant_id, id, user_id, app_id, kind, label, query, fields, created_at, updated_at) \
         VALUES ($1, $2, $3, 'example.today:today', 'count', 'x', 'SELECT COUNT() FROM x', '[]', now(), now())",
    )
    .bind(tenant)
    .bind(Uuid::now_v7())
    .bind(Uuid::now_v7())
    .execute(&mut *tx)
    .await;
    assert!(smuggled.is_err(), "another workspace cannot write one");
}

async fn dashboard_cards_suite() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO tenants (id, display_name) VALUES ($1, 'Dashboard cards conformance')",
    )
    .bind(tenant)
    .execute(&migrator)
    .await
    .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    conformance::dashboard_cards::run(store, tenant).await;
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_installs_the_sales_plugin() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Sales conformance')")
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    conformance::sales::run(store, tenant).await;
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_imports_records_with_their_identity() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Import')")
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    let report = conformance::import::run(store, tenant).await;
    // One audit entry per committed batch, and no event of its own for any
    // imported record.
    let batches: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_log WHERE tenant_id = $1 AND action = 'objects.records.imported'",
    )
    .bind(tenant)
    .fetch_one(&migrator)
    .await
    .expect("audit");
    assert_eq!(batches, 4, "organisations, two of people and the ticket");
    let events: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM outbox WHERE tenant_id = $1 \
         AND envelope->'payload'->>'entity_id' = ANY($2)",
    )
    .bind(tenant)
    .bind(&report.imported)
    .fetch_one(&migrator)
    .await
    .expect("events");
    assert_eq!(events, 0);
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_adds_extension_fields_to_host_objects() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenants = [Uuid::now_v7(), Uuid::now_v7()];
    for tenant in tenants {
        sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Extension fields')")
            .bind(tenant)
            .execute(&migrator)
            .await
            .expect("tenant");
    }
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    conformance::extension_fields::run(store, tenants[0], tenants[1]).await;
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_keeps_addresses() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Addresses')")
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    conformance::addresses::run(store, tenant).await;

    // Events and audit name the address field, never its parts or
    // coordinates (ADR 0041; ADR 0015 §5).
    let named: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM outbox WHERE tenant_id = $1 \
         AND event_type = 'platform.objects.record-updated.v1' \
         AND envelope->'payload'->'changed_fields' ? 'custom:home'",
    )
    .bind(tenant)
    .fetch_one(&migrator)
    .await
    .expect("events");
    assert!(named >= 2, "updates name the field");
    for query in [
        "SELECT envelope::text FROM outbox WHERE tenant_id = $1",
        "SELECT to_jsonb(audit_log)::text FROM audit_log WHERE tenant_id = $1",
    ] {
        let rows: Vec<String> = sqlx::query_scalar(query)
            .bind(tenant)
            .fetch_all(&migrator)
            .await
            .expect("rows");
        assert!(!rows.is_empty(), "{query}");
        for row in &rows {
            for text in conformance::addresses::PART_TEXTS {
                assert!(!conformance::addresses::leaks(row, text), "{text} in {row}");
            }
        }
    }
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_keeps_text_lists() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Text lists')")
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    conformance::text_lists::run(store, tenant).await;
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_lets_a_role_customise_one_object() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Customise')")
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    conformance::customise::run(store, tenant).await;
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_keeps_field_governance() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Field governance')")
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    conformance::governance::run(store, tenant).await;
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_offers_optional_dependency_objects() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenants = [Uuid::now_v7(), Uuid::now_v7()];
    for tenant in tenants {
        sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Optional dependencies')")
            .bind(tenant)
            .execute(&migrator)
            .await
            .expect("tenant");
    }
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    conformance::optional_dependencies::run(store, tenants[0], tenants[1]).await;
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_passes_the_field_type_conformance_suite() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Field type conformance')")
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    conformance::field_types::run(store, tenant).await;
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_passes_the_name_conformance_suite() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Name conformance')")
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    conformance::names::run(store, tenant).await;
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_passes_the_numbered_name_conformance_suite() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Numbered name conformance')")
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    conformance::numbered_names::run(store, tenant).await;
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_passes_the_search_conformance_suite() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Search conformance')")
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    conformance::search::run(store, tenant).await;
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_passes_the_query_conformance_suite() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Query conformance')")
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    conformance::query::run(store, tenant).await;
}

#[test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
fn postgres_store_passes_the_object_engine_conformance_suite() {
    conformance::on_large_stack(object_engine_suite);
}

async fn object_engine_suite() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let (tenant_a, tenant_b) = (Uuid::now_v7(), Uuid::now_v7());
    for tenant in [tenant_a, tenant_b] {
        sqlx::query(
            "INSERT INTO tenants (id, display_name) VALUES ($1, 'Object engine conformance')",
        )
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("tenant");
    }
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app.clone()));
    let report = conformance::run(store, tenant_a, tenant_b).await;

    for table in ["audit_log", "outbox"] {
        let count: i64 = sqlx::query_scalar(&format!(
            "SELECT count(*) FROM {table} WHERE tenant_id = $1"
        ))
        .bind(report.tenant_a)
        .fetch_one(&migrator)
        .await
        .expect(table);
        assert_eq!(
            count, report.mutations_in_a,
            "{table} holds one row per mutation"
        );
    }

    // Row-level security: without a workspace context the runtime role sees
    // no engine rows at all, and inside one it sees only that workspace's.
    for table in [
        "object_definitions",
        "field_definitions",
        "records",
        "record_index",
        "record_shares",
        "reporting_lines",
        "record_history",
        "record_activity",
        "record_changes",
        "change_counters",
        "record_search_terms",
        "validation_rules",
        "quick_actions",
        "assistant_settings",
        "assistant_object_policies",
        "field_reference_objects",
        "field_allowlist_offers",
        "plugin_extensions",
        "related_actions",
        "timeline_sources",
        "automations",
        "automation_runs",
        "automation_jobs",
        "bulk_jobs",
        "bulk_job_rows",
        "formula_index_marks",
        "record_draft_settings",
        "plugin_report_removals",
    ] {
        let visible: i64 = sqlx::query_scalar(&format!("SELECT count(*) FROM {table}"))
            .fetch_one(&app)
            .await
            .expect(table);
        assert_eq!(visible, 0, "{table} without app.tenant_id");
    }
    let mut tx = platform_db::begin_tenant_tx(&app, report.tenant_b)
        .await
        .expect("tenant b");
    let foreign: i64 = sqlx::query_scalar("SELECT count(*) FROM records WHERE tenant_id = $1")
        .bind(report.tenant_a)
        .fetch_one(&mut *tx)
        .await
        .expect("foreign");
    assert_eq!(foreign, 0, "workspace B cannot read workspace A's records");
    let write = sqlx::query(
        "INSERT INTO object_definitions (tenant_id, id, api_name, label, plural_label, origin, key_prefix) \
         VALUES ($1, $2, 'custom:smuggled', 'S', 'S', 'workspace', '9zz')",
    )
    .bind(report.tenant_a)
    .bind(Uuid::now_v7())
    .execute(&mut *tx)
    .await;
    assert!(write.is_err(), "workspace B cannot write into workspace A");
    let mut tx = platform_db::begin_tenant_tx(&app, report.tenant_b)
        .await
        .expect("tenant b");
    let share = sqlx::query(
        "INSERT INTO record_shares (tenant_id, record_id, grantee_kind, grantee_id, access, created_at) \
         VALUES ($1, $2, 'user', $3, 'edit', now())",
    )
    .bind(report.tenant_a)
    .bind(Uuid::now_v7())
    .bind(Uuid::now_v7())
    .execute(&mut *tx)
    .await;
    assert!(
        share.is_err(),
        "workspace B cannot share workspace A's records"
    );
    drop(tx);
    let mut tx = platform_db::begin_tenant_tx(&app, report.tenant_a)
        .await
        .expect("tenant a");
    let kept: i64 = sqlx::query_scalar("SELECT count(*) FROM record_history")
        .fetch_one(&mut *tx)
        .await
        .expect("history");
    assert!(kept > 0, "tracked changes left history");
    let rewrite = sqlx::query("UPDATE record_history SET new_value = '\"forged\"'")
        .execute(&mut *tx)
        .await;
    assert!(
        rewrite.is_err(),
        "history is append-only for the application"
    );

    drop(tx);

    // Change log positions follow commit order: a second writer waits for
    // the first to commit before it takes the next position (ADR 0018).
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app.clone()));
    let change = RecordChange {
        position: 0,
        record_id: Uuid::now_v7(),
        object_id: Uuid::now_v7(),
        public_id: "000ordering".into(),
        kind: ChangeKind::Updated,
        fields: vec!["name".into()],
        changed_at: chrono::Utc::now(),
        changed_by: None,
        correlation_id: None,
    };
    let mut first = store.begin(report.tenant_a).await.expect("first writer");
    let first_position = first.append_change(&change).await.expect("first append");
    let second = {
        let store = store.clone();
        let change = change.clone();
        let tenant = report.tenant_a;
        tokio::spawn(async move {
            let mut second = store.begin(tenant).await.expect("second writer");
            let position = second.append_change(&change).await.expect("second append");
            second.commit().await.expect("second commit");
            position
        })
    };
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(
        !second.is_finished(),
        "the second writer waits for the first to commit"
    );
    first.commit().await.expect("first commit");
    let second_position = second.await.expect("second writer task");
    assert_eq!(second_position, first_position + 1, "no gaps, commit order");

    // Fresh changes cannot be removed or rewritten by the application.
    let mut tx = platform_db::begin_tenant_tx(&app, report.tenant_a)
        .await
        .expect("tenant a");
    let removed = sqlx::query("DELETE FROM record_changes")
        .execute(&mut *tx)
        .await
        .expect("delete is allowed only for expired rows")
        .rows_affected();
    assert_eq!(removed, 0, "changes inside the retention window stay");
    let rewrite = sqlx::query("UPDATE record_changes SET kind = 'deleted'")
        .execute(&mut *tx)
        .await;
    assert!(rewrite.is_err(), "the change log is append-only");
}

/// Formula fields created before their values were stored have no index
/// rows; the first query that needs them builds them (ADR 0021 §6).
#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn queries_backfill_stored_formula_values_once() {
    use platform_objects::*;
    use serde_json::json;
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Formula backfill')")
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    let admin = ObjectService::new(
        store,
        ObjectCaller::new(
            tenant,
            Uuid::now_v7(),
            [OBJECTS_MANAGE_PERMISSION, RECORDS_MODIFY_ALL_PERMISSION]
                .into_iter()
                .map(str::to_owned)
                .collect(),
            Vec::new(),
        ),
    );
    let context = || MutationContext::new(Uuid::now_v7());
    let object: CreateObject =
        serde_json::from_value(json!({"name": "item", "label": "Item", "plural_label": "Items"}))
            .expect("object");
    admin.create_object(object, context()).await.expect("item");
    for definition in [
        json!({"name": "amount", "label": "Amount", "field_type": "number", "scale": 0}),
        json!({"name": "double", "label": "Double", "field_type": "formula",
               "formula": "custom:amount * 2", "formula_type": "number"}),
    ] {
        let field: CreateField = serde_json::from_value(definition).expect("field");
        admin
            .create_field("custom:item", field, context())
            .await
            .expect("field");
    }
    let body = json!({"name": "Ten", "custom:amount": 5});
    admin
        .create_record("custom:item", body.as_object().expect("body"), context())
        .await
        .expect("record");
    // As an upgraded workspace looks: no stored formula values, no mark.
    let double = admin
        .describe("custom:item")
        .await
        .expect("describe")
        .0
        .fields
        .into_iter()
        .find(|field| field.api_name == "custom:double")
        .expect("double");
    sqlx::query("DELETE FROM record_index WHERE tenant_id = $1 AND field_id = $2")
        .bind(tenant)
        .bind(double.id)
        .execute(&migrator)
        .await
        .expect("drop stored values");
    sqlx::query("DELETE FROM formula_index_marks WHERE tenant_id = $1")
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("drop marks");

    let found = admin
        .query(QueryRequest {
            q: "SELECT name FROM custom:item WHERE custom:double = 10".into(),
            ..QueryRequest::default()
        })
        .await
        .expect("query");
    assert_eq!(found.rows.len(), 1, "the first query backfills the values");
    let marked: i64 =
        sqlx::query_scalar("SELECT count(*) FROM formula_index_marks WHERE tenant_id = $1")
            .bind(tenant)
            .fetch_one(&migrator)
            .await
            .expect("marks");
    assert_eq!(marked, 1, "and marks the object so it happens once");
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_passes_the_report_conformance_suite() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Report conformance')")
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    conformance::reports::run(store, tenant).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_keeps_the_report_limit() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Report limit')")
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    conformance::reports::limit(store, tenant).await;
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_passes_the_hierarchy_conformance_suite() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Hierarchy lookups')")
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    conformance::hierarchy::run(store, tenant).await;
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_passes_the_extensible_picklist_conformance_suite() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Extensible')")
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    conformance::extensible::run(store, tenant).await;
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_passes_the_shown_for_conformance_suite() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Shown for')")
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    conformance::shown_for::run(store, tenant).await;
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_passes_the_related_list_conformance_suite() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Related lists')")
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    conformance::related::run(store, tenant).await;
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_passes_the_related_to_conformance_suite() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    let other = Uuid::now_v7();
    for (id, name) in [(tenant, "Related to"), (other, "Related to, other")] {
        sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, $2)")
            .bind(id)
            .bind(name)
            .execute(&migrator)
            .await
            .expect("tenant");
    }
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app.clone()));
    let report = conformance::related_to::run(store, tenant).await;

    // The events of records holding related-to values name what changed,
    // never the values (ADR 0015 §5).
    let envelopes: Vec<String> =
        sqlx::query_scalar("SELECT envelope::text FROM outbox WHERE tenant_id = $1")
            .bind(tenant)
            .fetch_all(&migrator)
            .await
            .expect("events");
    let about_tasks: Vec<&String> = envelopes
        .iter()
        .filter(|envelope| {
            report
                .task_ids
                .iter()
                .any(|id| envelope.contains(id.as_str()))
        })
        .collect();
    assert!(about_tasks.len() >= report.task_ids.len());
    for envelope in about_tasks {
        for target in &report.target_ids {
            assert!(!envelope.contains(target.as_str()), "{envelope}");
        }
    }

    // The allowlist table is tenant-scoped under forced row-level security.
    let forced: (bool, bool) = sqlx::query_as(
        "SELECT relrowsecurity, relforcerowsecurity FROM pg_class \
         WHERE relname = 'field_reference_objects'",
    )
    .fetch_one(&migrator)
    .await
    .expect("rls flags");
    assert_eq!(forced, (true, true));
    let stored: i64 =
        sqlx::query_scalar("SELECT count(*) FROM field_reference_objects WHERE tenant_id = $1")
            .bind(tenant)
            .fetch_one(&migrator)
            .await
            .expect("rows");
    assert!(stored > 0);
    let unscoped: i64 = sqlx::query_scalar("SELECT count(*) FROM field_reference_objects")
        .fetch_one(&app)
        .await
        .expect("unscoped");
    assert_eq!(unscoped, 0, "no rows without app.tenant_id");
    let (field_id, object_id): (Uuid, Uuid) = sqlx::query_as(
        // The field's own object, which its allowlist does not name, so only
        // row-level security can refuse the row.
        "SELECT id, object_id FROM field_definitions \
         WHERE tenant_id = $1 AND field_type = 'related_to' LIMIT 1",
    )
    .bind(tenant)
    .fetch_one(&migrator)
    .await
    .expect("a row");
    let mut tx = platform_db::begin_tenant_tx(&app, other)
        .await
        .expect("other tenant");
    let foreign: i64 = sqlx::query_scalar("SELECT count(*) FROM field_reference_objects")
        .fetch_one(&mut *tx)
        .await
        .expect("foreign");
    assert_eq!(foreign, 0, "another workspace sees none");
    let write = sqlx::query(
        "INSERT INTO field_reference_objects (tenant_id, field_id, object_id, position) \
         VALUES ($1, $2, $3, 9)",
    )
    .bind(tenant)
    .bind(field_id)
    .bind(object_id)
    .execute(&mut *tx)
    .await;
    assert!(write.is_err(), "another workspace cannot write");
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_passes_the_sync_conformance_suite() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Device sync')")
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    conformance::sync::run(store, tenant).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_passes_the_client_id_conformance_suite() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Device ids')")
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    conformance::client_ids::run(store, tenant).await;
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_passes_the_plugin_object_conformance_suite() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    let other = Uuid::now_v7();
    for (id, name) in [(tenant, "Plugin objects"), (other, "Plugin objects, other")] {
        sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, $2)")
            .bind(id)
            .bind(name)
            .execute(&migrator)
            .await
            .expect("tenant");
    }
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app.clone()));
    let report = conformance::plugin_objects::run(store.clone(), tenant).await;

    // The installation's evidence names the plugin that made each change,
    // next to the member who changed the plugin's state (ADR 0033 §2).
    let by_plugin: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_log WHERE tenant_id = $1 AND action = 'objects.object.created' \
         AND metadata->>'plugin' = 'example.tracker' AND actor_id IS NOT NULL",
    )
    .bind(tenant)
    .fetch_one(&migrator)
    .await
    .expect("audit");
    assert_eq!(by_plugin, 2);
    let events: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM outbox WHERE tenant_id = $1 \
         AND envelope->'payload'->>'plugin' = 'example.tracker'",
    )
    .bind(tenant)
    .fetch_one(&migrator)
    .await
    .expect("events");
    assert!(events >= 2, "events name the plugin too");
    for id in &report.record_ids {
        let kept: i64 =
            sqlx::query_scalar("SELECT count(*) FROM records WHERE tenant_id = $1 AND id = $2")
                .bind(tenant)
                .bind(id)
                .fetch_one(&migrator)
                .await
                .expect("record");
        assert_eq!(kept, 1, "removal keeps records for export");
    }

    // Only plugin objects can be suspended, and a plugin object names its
    // owner in its own namespace.
    let workspace_suspended = sqlx::query(
        "UPDATE object_definitions SET suspended = true \
         WHERE tenant_id = $1 AND origin = 'workspace'",
    )
    .bind(tenant)
    .execute(&migrator)
    .await;
    assert!(workspace_suspended.is_err());
    let foreign_owner = sqlx::query(
        "UPDATE object_definitions SET owner_plugin = 'example.other' \
         WHERE tenant_id = $1 AND origin = 'plugin'",
    )
    .bind(tenant)
    .execute(&migrator)
    .await;
    assert!(foreign_owner.is_err());

    // Another workspace sees none of the plugin's objects.
    let mut tx = platform_db::begin_tenant_tx(&app, other)
        .await
        .expect("other tenant");
    let foreign: i64 =
        sqlx::query_scalar("SELECT count(*) FROM object_definitions WHERE origin = 'plugin'")
            .fetch_one(&mut *tx)
            .await
            .expect("foreign");
    assert_eq!(foreign, 0);
    tx.commit().await.expect("commit");
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_passes_the_related_action_conformance_suite() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Related actions')")
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app.clone()));
    let report = conformance::related_actions::run(store, tenant).await;

    // Each skipped related action is audited once, with its reason, and
    // publishes no event: nothing changed.
    let skipped: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_log WHERE tenant_id = $1 \
         AND action = 'objects.quick_action.skipped' \
         AND metadata->>'plugin' = 'platform.activities' AND metadata ? 'reason'",
    )
    .bind(tenant)
    .fetch_one(&migrator)
    .await
    .expect("audit");
    assert_eq!(skipped, report.skipped);
    let declared: i64 =
        sqlx::query_scalar("SELECT count(*) FROM related_actions WHERE tenant_id = $1")
            .bind(tenant)
            .fetch_one(&migrator)
            .await
            .expect("related actions");
    assert_eq!(
        declared, 3,
        "log_a_call and the upgrades' log_an_email and log_a_meeting"
    );
    // The runtime role sees none without the workspace's context.
    let unscoped: i64 = sqlx::query_scalar("SELECT count(*) FROM related_actions")
        .fetch_one(&app)
        .await
        .expect("unscoped");
    assert_eq!(unscoped, 0);
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_passes_the_timeline_conformance_suite() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Timeline')")
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app.clone()));
    conformance::timeline::run(store, tenant).await;

    // The upgrade dropped Event's declaration; Task's is kept.
    let kept: i64 =
        sqlx::query_scalar("SELECT count(*) FROM timeline_sources WHERE tenant_id = $1")
            .bind(tenant)
            .fetch_one(&migrator)
            .await
            .expect("timeline sources");
    assert_eq!(kept, 1);
    // The runtime role sees none without the workspace's context.
    let unscoped: i64 = sqlx::query_scalar("SELECT count(*) FROM timeline_sources")
        .fetch_one(&app)
        .await
        .expect("unscoped");
    assert_eq!(unscoped, 0);
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_passes_the_change_source_conformance_suite() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Change source conformance')")
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    let report = conformance::sources::run(store, tenant).await;

    // Each creation's audit entry carries the source whole; its event
    // names only the kind.
    for (record, source) in &report.created {
        let metadata: serde_json::Value = sqlx::query_scalar(
            "SELECT metadata FROM audit_log WHERE tenant_id = $1 \
             AND action = 'records.record.created' AND target = $2",
        )
        .bind(tenant)
        .bind(format!("record:{record}"))
        .fetch_one(&migrator)
        .await
        .expect("audit");
        assert_eq!(
            metadata.get("source").unwrap_or(&serde_json::Value::Null),
            source,
            "{record}"
        );
        let envelope: serde_json::Value = sqlx::query_scalar(
            "SELECT envelope FROM outbox WHERE tenant_id = $1 \
             AND event_type = 'platform.objects.record-created.v1' \
             AND envelope->'payload'->>'entity_id' = $2",
        )
        .bind(tenant)
        .bind(record)
        .fetch_one(&migrator)
        .await
        .expect("event");
        assert_eq!(
            envelope["payload"]
                .get("source")
                .unwrap_or(&serde_json::Value::Null),
            &source["kind"],
            "{record}"
        );
        // A device's or client's id stays out of events. (A bulk job's id
        // is the event's causation already.)
        if ["device", "api_client"].contains(&source["kind"].as_str().unwrap_or_default()) {
            let detail = source["detail"].as_str().expect("detail");
            assert!(
                !envelope.to_string().contains(detail),
                "events carry no detail"
            );
        }
    }

    // History rows written before migration 0040 have no source columns
    // set and read as unknown; a source kind outside the closed set is
    // refused by the table.
    let refused =
        sqlx::query("UPDATE record_history SET source_kind = 'robot' WHERE tenant_id = $1")
            .bind(tenant)
            .execute(&migrator)
            .await;
    assert!(refused.is_err(), "the source kind is a closed set");
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_passes_the_assistant_policy_conformance_suite() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    let plugin_tenant = Uuid::now_v7();
    let other = Uuid::now_v7();
    for (id, name) in [
        (tenant, "Assistant policy conformance"),
        (plugin_tenant, "Assistant policy plugin objects"),
        (other, "Assistant policy neighbour"),
    ] {
        sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, $2)")
            .bind(id)
            .bind(name)
            .execute(&migrator)
            .await
            .expect("tenant");
    }
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app.clone()));
    let report = conformance::assistant_policy::run(store.clone(), tenant).await;
    conformance::assistant_policy::run_plugin_objects(store, plugin_tenant).await;

    // Every policy change left its event and audit entry.
    let events: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM outbox WHERE tenant_id = $1 \
         AND event_type = 'platform.objects.assistant-policy-updated.v1'",
    )
    .bind(tenant)
    .fetch_one(&migrator)
    .await
    .expect("events");
    let audited: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_log WHERE tenant_id = $1 AND action IN \
         ('objects.assistant_settings.updated', 'objects.assistant_policy.updated')",
    )
    .bind(tenant)
    .fetch_one(&migrator)
    .await
    .expect("audit");
    assert!(events >= 6, "{events}");
    assert_eq!(events, audited);

    // The assistant's write names the assistant, and the device only in
    // the audit entry.
    let metadata: serde_json::Value = sqlx::query_scalar(
        "SELECT metadata FROM audit_log WHERE tenant_id = $1 \
         AND action = 'records.record.created' AND target = $2",
    )
    .bind(tenant)
    .bind(format!("record:{}", report.assistant_record))
    .fetch_one(&migrator)
    .await
    .expect("audit");
    assert_eq!(
        metadata["source"],
        serde_json::json!({"kind": "assistant", "detail": "siri"})
    );
    assert_eq!(metadata["device_id"], report.device.to_string());

    // Forced row-level security on both tables: nothing without a
    // workspace context, nothing of another workspace inside one, and no
    // writes into another workspace.
    for table in ["assistant_settings", "assistant_object_policies"] {
        let stored: i64 = sqlx::query_scalar(&format!(
            "SELECT count(*) FROM {table} WHERE tenant_id = $1"
        ))
        .bind(tenant)
        .fetch_one(&migrator)
        .await
        .expect(table);
        assert!(stored > 0, "{table} holds the policy");
        let visible: i64 = sqlx::query_scalar(&format!("SELECT count(*) FROM {table}"))
            .fetch_one(&app)
            .await
            .expect(table);
        assert_eq!(visible, 0, "{table} without app.tenant_id");
        let mut tx = platform_db::begin_tenant_tx(&app, other)
            .await
            .expect("neighbour");
        let foreign: i64 = sqlx::query_scalar(&format!(
            "SELECT count(*) FROM {table} WHERE tenant_id = $1"
        ))
        .bind(tenant)
        .fetch_one(&mut *tx)
        .await
        .expect(table);
        assert_eq!(foreign, 0, "{table} of another workspace");
    }
    let mut tx = platform_db::begin_tenant_tx(&app, other)
        .await
        .expect("neighbour");
    let smuggled = sqlx::query("UPDATE assistant_settings SET enabled = true WHERE tenant_id = $1")
        .bind(tenant)
        .execute(&mut *tx)
        .await
        .expect("update runs");
    assert_eq!(smuggled.rows_affected(), 0, "another workspace's switch");
    let write =
        sqlx::query("INSERT INTO assistant_settings (tenant_id, enabled) VALUES ($1, true)")
            .bind(Uuid::now_v7())
            .execute(&mut *tx)
            .await;
    assert!(write.is_err(), "no row for another workspace");
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_passes_the_activity_conformance_suite() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Activity conformance')")
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    conformance::activity::run(store, tenant).await;
    // Activity is append-only for the application role.
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let mut tx = app.begin().await.expect("tx");
    sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .expect("tenant context");
    let seen: i64 = sqlx::query_scalar("SELECT count(*) FROM record_activity")
        .fetch_one(&mut *tx)
        .await
        .expect("count");
    assert!(seen > 0, "the workspace reads its own activity");
    let rewrite = sqlx::query("UPDATE record_activity SET version = version + 1")
        .execute(&mut *tx)
        .await;
    assert!(rewrite.is_err(), "activity is never changed");
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_passes_the_plugin_settings_conformance_suite() {
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Plugin settings')")
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(
        pool("PLATFORM_TEST_DATABASE_URL").await,
    ));
    conformance::plugin_settings::run(store, tenant).await;
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_passes_the_archive_conformance_suite() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Archive conformance')")
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    let report = conformance::archive::run(store, tenant).await;

    for (kind, records) in [
        ("archived", &report.archived),
        ("unarchived", &report.unarchived),
    ] {
        let envelopes: Vec<serde_json::Value> = sqlx::query_scalar(
            "SELECT envelope FROM outbox WHERE tenant_id = $1 AND event_type = $2",
        )
        .bind(tenant)
        .bind(format!("platform.objects.record-{kind}.v1"))
        .fetch_all(&migrator)
        .await
        .expect("events");
        assert_eq!(
            envelopes.len(),
            records.len() + usize::from(kind == "archived"),
            "{kind}"
        );
        for record in records {
            let envelope = envelopes
                .iter()
                .find(|envelope| envelope["payload"]["entity_id"] == *record.as_str())
                .expect("event for the record");
            assert_eq!(envelope["payload"]["source"], "web");
            assert_eq!(envelope["payload"]["changed_fields"], serde_json::json!([]));
            let audited: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM audit_log WHERE tenant_id = $1 AND action = $2 AND target = $3",
            )
            .bind(tenant)
            .bind(format!("records.record.{kind}"))
            .bind(format!("record:{record}"))
            .fetch_one(&migrator)
            .await
            .expect("audit");
            assert!(audited >= 1, "{kind} {record}");
        }
    }
    // History rows of the new lifecycle kinds pass the table's CHECK.
    let lifecycle: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM record_history WHERE tenant_id = $1 AND kind IN ('archived', 'unarchived')",
    )
    .bind(tenant)
    .fetch_one(&migrator)
    .await
    .expect("history");
    assert!(lifecycle >= 4);
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_passes_the_field_permission_conformance_suite() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO tenants (id, display_name) VALUES ($1, 'Field permission conformance')",
    )
    .bind(tenant)
    .execute(&migrator)
    .await
    .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    conformance::field_permissions::run(store, tenant).await;
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_keeps_what_a_turned_off_plugin_hides_in_the_bin() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Recycle bin, plugin off')")
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    conformance::recycle_bin::turned_off_plugins(store, tenant).await;
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_keeps_details_of_what_a_turned_off_plugin_hides() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Recycle bin, master off')")
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    conformance::recycle_bin::details_of_turned_off_plugins(store, tenant).await;
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_passes_the_recycle_bin_conformance_suite() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    let other = Uuid::now_v7();
    for (id, name) in [(tenant, "Recycle bin"), (other, "Recycle bin, other")] {
        sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, $2)")
            .bind(id)
            .bind(name)
            .execute(&migrator)
            .await
            .expect("tenant");
    }
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app.clone()));
    let report = conformance::recycle_bin::run(store.clone(), tenant).await;

    // Nothing of a purged record is left, cascades and the change log
    // included, read past row-level security.
    for (table, column) in [
        ("records", "id"),
        ("record_index", "record_id"),
        ("record_unique", "record_id"),
        ("record_references", "record_id"),
        ("record_references", "target_id"),
        ("record_search_terms", "record_id"),
        ("record_shares", "record_id"),
        ("record_history", "record_id"),
        ("record_activity", "record_id"),
        ("record_changes", "record_id"),
        ("record_cleared_lookups", "record_id"),
        ("record_cleared_lookups", "deleted_record_id"),
    ] {
        let left: i64 = sqlx::query_scalar(&format!(
            "SELECT count(*) FROM {table} WHERE tenant_id = $1 AND {column} = ANY($2)"
        ))
        .bind(tenant)
        .bind(&report.purged)
        .fetch_one(&migrator)
        .await
        .expect(table);
        assert_eq!(left, 0, "{table}.{column}");
    }
    let survivor: i64 =
        sqlx::query_scalar("SELECT count(*) FROM records WHERE tenant_id = $1 AND id = $2")
            .bind(tenant)
            .bind(report.survivor)
            .fetch_one(&migrator)
            .await
            .expect("survivor");
    assert_eq!(survivor, 1);
    // One event per record and one audit entry per batch, as the platform;
    // the records' earlier evidence stays.
    let events: Vec<serde_json::Value> = sqlx::query_scalar(
        "SELECT envelope FROM outbox WHERE tenant_id = $1 \
         AND event_type = 'platform.objects.record-purged.v1'",
    )
    .bind(tenant)
    .fetch_all(&migrator)
    .await
    .expect("events");
    for public_id in &report.purged_public {
        let event = events
            .iter()
            .find(|event| event["payload"]["entity_id"] == *public_id.as_str())
            .unwrap_or_else(|| panic!("event for {public_id}"));
        assert_eq!(event["payload"]["source"], "system");
        assert!(event["actor_id"].is_null(), "{event}");
    }
    let audits: Vec<(Option<Uuid>, serde_json::Value)> = sqlx::query_as(
        "SELECT actor_id, metadata FROM audit_log WHERE tenant_id = $1 \
         AND action = 'records.recycle_bin.purged'",
    )
    .bind(tenant)
    .fetch_all(&migrator)
    .await
    .expect("audit");
    assert!(audits.len() >= report.batches as usize);
    assert!(audits.iter().all(|(actor, metadata)| actor.is_none()
        && metadata["retention_days"] == 15
        && metadata["source"]["kind"] == "system"));
    let deleted_evidence: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_log WHERE tenant_id = $1 AND action = 'records.record.deleted'",
    )
    .bind(tenant)
    .fetch_one(&migrator)
    .await
    .expect("audit");
    assert!(deleted_evidence >= report.purged.len() as i64);

    // Live change-log rows stay append-only: the purge's removal policy
    // covers records in the bin only.
    let live: Option<Uuid> = sqlx::query_scalar(
        "SELECT c.record_id FROM record_changes c JOIN records r \
           ON r.tenant_id = c.tenant_id AND r.id = c.record_id \
         WHERE c.tenant_id = $1 AND r.deleted_at IS NULL LIMIT 1",
    )
    .bind(tenant)
    .fetch_optional(&migrator)
    .await
    .expect("live change");
    let live = live.expect("a live record's change");
    let mut tx = platform_db::begin_tenant_tx(&app, tenant)
        .await
        .expect("own");
    let removed = sqlx::query("DELETE FROM record_changes WHERE tenant_id = $1 AND record_id = $2")
        .bind(tenant)
        .bind(live)
        .execute(&mut *tx)
        .await
        .expect("delete")
        .rows_affected();
    assert_eq!(removed, 0, "a live record's change log is not removable");
    drop(tx);

    // The cleared-lookup table: forced RLS with both policies, no rows
    // without a workspace context, none of another workspace's, and no
    // writes into another workspace.
    let admin = platform_objects::ObjectService::new(
        store.clone(),
        platform_objects::ObjectCaller::new(
            tenant,
            Uuid::now_v7(),
            [
                platform_objects::OBJECTS_MANAGE_PERMISSION,
                platform_objects::RECORDS_MODIFY_ALL_PERMISSION,
            ]
            .into_iter()
            .map(str::to_owned)
            .collect(),
            Vec::new(),
        ),
    );
    let context = || platform_objects::MutationContext::new(Uuid::now_v7());
    let org = admin
        .create_record(
            "custom:org",
            &serde_json::json!({"name": "Kept"})
                .as_object()
                .cloned()
                .expect("body"),
            context(),
        )
        .await
        .expect("org");
    admin
        .create_record(
            "custom:person",
            &serde_json::json!({"name": "Pat", "custom:employer": org.public_id})
                .as_object()
                .cloned()
                .expect("body"),
            context(),
        )
        .await
        .expect("person");
    admin
        .delete_record("custom:org", &org.public_id, org.version, context())
        .await
        .expect("delete org");
    let forced: (bool, bool) = sqlx::query_as(
        "SELECT relrowsecurity, relforcerowsecurity FROM pg_class WHERE relname = 'record_cleared_lookups'",
    )
    .fetch_one(&migrator)
    .await
    .expect("rls flags");
    assert_eq!(forced, (true, true));
    let policies: Vec<String> = sqlx::query_scalar(
        "SELECT policyname::text FROM pg_policies WHERE tablename = 'record_cleared_lookups' ORDER BY 1",
    )
    .fetch_all(&migrator)
    .await
    .expect("policies");
    assert_eq!(
        policies,
        [
            "record_cleared_lookups_migrator_management",
            "record_cleared_lookups_tenant_isolation"
        ]
    );
    let visible: i64 = sqlx::query_scalar("SELECT count(*) FROM record_cleared_lookups")
        .fetch_one(&app)
        .await
        .expect("no context");
    assert_eq!(visible, 0, "record_cleared_lookups without app.tenant_id");
    let mut tx = platform_db::begin_tenant_tx(&app, tenant)
        .await
        .expect("own");
    let own: i64 = sqlx::query_scalar("SELECT count(*) FROM record_cleared_lookups")
        .fetch_one(&mut *tx)
        .await
        .expect("own");
    assert_eq!(own, 1);
    drop(tx);
    let mut tx = platform_db::begin_tenant_tx(&app, other)
        .await
        .expect("other");
    let foreign: i64 = sqlx::query_scalar("SELECT count(*) FROM record_cleared_lookups")
        .fetch_one(&mut *tx)
        .await
        .expect("foreign");
    assert_eq!(foreign, 0, "another workspace cannot read them");
    let smuggled = sqlx::query(
        "INSERT INTO record_cleared_lookups (tenant_id, deleted_record_id, record_id, field_id, \
           value, cleared_version, cleared_at) \
         SELECT $1, deleted_record_id, record_id, field_id, value, cleared_version, now() \
         FROM (SELECT $2::uuid AS deleted_record_id, $2::uuid AS record_id, $2::uuid AS field_id, \
               '\"x\"'::jsonb AS value, 1::bigint AS cleared_version) AS row",
    )
    .bind(tenant)
    .bind(org.id)
    .execute(&mut *tx)
    .await;
    assert!(smuggled.is_err(), "another workspace cannot write them");
    drop(tx);
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_keeps_read_only_fields_and_imported_fields() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Read-only fields')")
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    conformance::read_only::run(store, tenant).await;
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_catches_up_imported_records() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Catch-up')")
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    conformance::catch_up::run(store, tenant).await;
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_passes_the_field_rules_conformance_suite() {
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Field rules')")
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(
        pool("PLATFORM_TEST_DATABASE_URL").await,
    ));
    conformance::field_rules::run(store, tenant).await;
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_passes_the_phone_conformance_suite() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, $2)")
        .bind(tenant)
        .bind("Phones")
        .execute(&migrator)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    conformance::phones::run(store, tenant).await;
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_passes_the_notes_conformance_suite() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Notes conformance')")
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    conformance::notes::run(store, tenant).await;
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_audits_saves_to_device_contacts_without_values() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, $2)")
        .bind(tenant)
        .bind("Add to Contacts")
        .execute(&migrator)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app.clone()));
    let (record, actor) = conformance::device_exports::run(store, tenant).await;
    let rows: Vec<(String, Option<Uuid>, serde_json::Value)> = sqlx::query_as(
        "SELECT target, actor_id, metadata FROM audit_log \
         WHERE tenant_id = $1 AND action = 'records.record.exported_to_device_contacts'",
    )
    .bind(tenant)
    .fetch_all(&migrator)
    .await
    .expect("audit");
    let rows: Vec<(String, String, serde_json::Value)> = rows
        .into_iter()
        .map(|(target, actor_id, metadata)| {
            (
                target,
                actor_id.map(|id| id.to_string()).unwrap_or_default(),
                metadata,
            )
        })
        .collect();
    conformance::device_exports::check_audit(&rows, &record, actor);
    let (rls, forced): (bool, bool) = sqlx::query_as(
        "SELECT relrowsecurity, relforcerowsecurity FROM pg_class \
         WHERE relname = 'device_contacts_exports'",
    )
    .fetch_one(&migrator)
    .await
    .expect("rls");
    assert!(rls && forced);
}

/// A server has no file store yet (ADR 0055 §11), so its store takes no
/// file, and erasing finds none.
#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_takes_no_files() {
    use platform_objects::record_files::{RecordFile, FILES_UNAVAILABLE};
    let store = PostgresObjectStore::new(pool("PLATFORM_TEST_DATABASE_URL").await);
    let file = RecordFile {
        id: Uuid::now_v7(),
        record_id: Uuid::now_v7(),
        field_id: Uuid::now_v7(),
        key: None,
        sha256: None,
        bytes: 0,
        preview_bytes: None,
        added_at: chrono::Utc::now(),
        removed_at: None,
    };
    let mut tx = store.begin(Uuid::now_v7()).await.expect("transaction");
    assert!(matches!(
        tx.add_record_file(&file).await,
        Err(platform_objects::ObjectError::Conflict(FILES_UNAVAILABLE))
    ));
    assert!(tx.record_file(file.id).await.expect("none").is_none());
    assert_eq!(tx.erase_files(&[file.id]).await.expect("none"), 0);
    let now = chrono::Utc::now();
    assert_eq!(tx.erase_removed_files(now, 10).await.expect("none"), 0);
    tx.commit().await.expect("commit");
}

/// Nor does it take a field that would hold one, whoever asks: an engine
/// that may create them, or anything that writes to the store itself.
#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_refuses_the_field_types_that_hold_files() {
    use platform_objects::record_files::FILES_UNAVAILABLE;
    use platform_objects::{FieldType, ObjectError};
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'No files')")
        .bind(tenant)
        .execute(&pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(
        pool("PLATFORM_TEST_DATABASE_URL").await,
    ));
    let admin = conformance::service(
        &store,
        conformance::caller(tenant, Uuid::now_v7(), &conformance::ADMIN_PERMISSIONS, &[]),
    )
    .with_file_fields();
    admin
        .create_object(conformance::object("note", "Note"), conformance::context())
        .await
        .expect("object");
    let text = admin
        .create_field(
            "custom:note",
            conformance::field("text", FieldType::Text),
            conformance::context(),
        )
        .await
        .expect("text");
    for kind in [FieldType::Photos, FieldType::Signature] {
        let refused = admin
            .create_field(
                "custom:note",
                conformance::field("held", kind),
                conformance::context(),
            )
            .await
            .expect_err("refused");
        assert_eq!(
            conformance::codes(&refused),
            [platform_objects::service::FILE_FIELDS_UNAVAILABLE]
        );
        let mut field = text.clone();
        field.id = Uuid::now_v7();
        field.api_name = "custom:held".into();
        field.field_type = kind;
        let mut tx = store.begin(tenant).await.expect("transaction");
        assert!(matches!(
            tx.insert_field(&field).await,
            Err(ObjectError::Conflict(FILES_UNAVAILABLE))
        ));
    }
}

/// A workspace with a plugin turned off, `binned` records in its recycle
/// bin and `live` others, analysed as the server's own upkeep would.
async fn big_bin(
    app: &sqlx::PgPool,
    migrator: &sqlx::PgPool,
    live: usize,
    binned: usize,
    tied: bool,
) -> (Uuid, Vec<Uuid>) {
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Big bin')")
        .bind(tenant)
        .execute(migrator)
        .await
        .expect("tenant");
    let columns: Vec<String> = sqlx::query_scalar(
        "SELECT column_name::text FROM information_schema.columns \
         WHERE table_name = 'records' AND is_generated = 'NEVER' ORDER BY ordinal_position",
    )
    .fetch_all(migrator)
    .await
    .expect("columns");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app.clone()));
    let mut big = conformance::big_bin::BigBin::new(&store, tenant).await;
    for statement in big.copies(&columns, "::uuid", live, binned, tied) {
        sqlx::query(&statement)
            .execute(migrator)
            .await
            .expect("copies");
    }
    for table in ["records", "record_references"] {
        sqlx::query(&format!("ANALYZE {table}"))
            .execute(migrator)
            .await
            .expect("analyze");
    }
    (tenant, big.binned_ids())
}

/// A workspace of 20,000 records with 3,000 in the bin empties, and the
/// reads of it cost what the bin holds: no walk of every record or
/// reference (ADR 0056 §5).
#[test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
fn postgres_empties_a_large_bin_by_index() {
    conformance::on_large_stack(|| async {
        for sizes in [[17_000, 3_000, 0], [17_000, 0, 3_000]] {
            empties_a_large_bin(sizes).await;
        }
    });
}

async fn empties_a_large_bin(sizes: [usize; 3]) {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let [tenant] = one_bin_tenants().await;
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app.clone()));
    let columns: Vec<String> = sqlx::query_scalar(
        "SELECT column_name::text FROM information_schema.columns \
         WHERE table_name = 'records' AND is_generated = 'NEVER' ORDER BY ordinal_position",
    )
    .fetch_all(&migrator)
    .await
    .expect("columns");
    let mut big = conformance::big_bin::BigBin::new(&store, tenant).await;
    for statement in big.bin_to_empty(&columns, "::uuid", sizes) {
        sqlx::query(&statement)
            .execute(&migrator)
            .await
            .expect("copies");
    }
    for table in ["records", "record_references"] {
        sqlx::query(&format!("ANALYZE {table}"))
            .execute(&migrator)
            .await
            .expect("analyze");
    }
    let mut tx = app.begin().await.expect("tx");
    sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .expect("workspace");
    let [counts, details] = bin_removal_reads();
    let plan: Vec<String> = sqlx::query_scalar(&format!("EXPLAIN {counts}"))
        .bind(tenant)
        .bind(chrono::Utc::now())
        .fetch_all(&mut *tx)
        .await
        .expect("plan");
    let plan = plan.join("\n");
    assert!(!plan.contains("Seq Scan on records"), "{plan}");
    let window: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM records WHERE deleted_at IS NOT NULL ORDER BY deleted_at DESC, id LIMIT 500",
    )
    .fetch_all(&mut *tx)
    .await
    .expect("window");
    let start = references_read(&mut tx).await;
    sqlx::query(details)
        .bind(tenant)
        .bind(&window)
        .fetch_all(&mut *tx)
        .await
        .expect("details");
    let read = references_read(&mut tx).await - start;
    println!("{sizes:?}: {read} references read for 500 records");
    assert!(read < 12_000, "{read}");
    drop(tx);
    conformance::big_bin::empties(store, tenant, 3_003).await;
    forget_records(&migrator, &[tenant]).await;
}

/// How many references PostgreSQL has read in this transaction, from the
/// table and its indexes, by its own count: a slow computer changes nothing.
async fn references_read(tx: &mut sqlx::PgConnection) -> i64 {
    sqlx::query_scalar(
        "SELECT sum(pg_stat_get_xact_tuples_returned(c.oid))::bigint FROM pg_class c \
         WHERE c.oid = 'record_references'::regclass OR c.oid IN \
           (SELECT i.indexrelid FROM pg_index i WHERE i.indrelid = 'record_references'::regclass)",
    )
    .fetch_one(tx)
    .await
    .expect("references read")
}

/// The recycle bin's reads follow ties between records through both ends
/// of `record_references`, also where one workspace fills the table and
/// PostgreSQL expects a record to have many details: a few passes over the
/// references at most, not one for each record held (ADR 0055 §5).
#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_finds_ties_in_the_recycle_bin_by_index() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let worker = pool("PLATFORM_TEST_WORKER_DATABASE_URL").await;
    let due = "SELECT * FROM platform_due_recycle_bin_purges(now() + interval '1 day', 500)";
    let mut filled = Vec::new();
    for (live, binned) in [(5_000, 600), (10_000, 1_200)] {
        let (tenant, ids) = big_bin(&app, &migrator, live, binned, true).await;
        filled.push(tenant);

        // Discovery looks at the workspaces other tests left too.
        let everywhere: i64 = sqlx::query_scalar("SELECT count(*) FROM record_references")
            .fetch_one(&migrator)
            .await
            .expect("references");
        let mut tx = worker.begin().await.expect("tx");
        sqlx::query(due).fetch_all(&mut *tx).await.expect("due");
        let discovery = references_read(&mut tx).await;
        drop(tx);

        let mut tx = app.begin().await.expect("tx");
        sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
            .bind(tenant.to_string())
            .execute(&mut *tx)
            .await
            .expect("workspace");
        let all: i64 = sqlx::query_scalar("SELECT count(*) FROM record_references")
            .fetch_one(&mut *tx)
            .await
            .expect("references");
        let [held_read, ties_read] = recycle_bin_reads();
        let start = references_read(&mut tx).await;
        sqlx::query(held_read)
            .bind(tenant)
            .fetch_all(&mut *tx)
            .await
            .expect("held");
        let held = references_read(&mut tx).await - start;

        // A batch checks its own few records, whatever the workspace holds.
        let batch: Vec<Uuid> = sqlx::query_scalar(
            "SELECT id FROM records WHERE deleted_at IS NOT NULL AND id <> ALL ($1) \
             ORDER BY id LIMIT 4",
        )
        .bind(&ids)
        .fetch_all(&mut *tx)
        .await
        .expect("batch");
        assert_eq!(batch.len(), 4);
        let start = references_read(&mut tx).await;
        sqlx::query(ties_read)
            .bind(tenant)
            .bind(&batch)
            .fetch_all(&mut *tx)
            .await
            .expect("ties");
        let ties = references_read(&mut tx).await - start;
        let read =
            format!("of {everywhere}: discovery {discovery}; of {all}: held {held}, ties {ties}");
        println!("{read}");
        assert!(discovery > 0 && discovery < everywhere * 5, "{read}");
        assert!(held > 0 && held < all * 5, "{read}");
        assert!(ties > 0 && ties < 200, "{read}");
    }
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app.clone()));
    let last = filled[filled.len() - 1];
    conformance::big_bin::purges_only_what_is_free(store, last, 1_203).await;
    forget_records(&migrator, &filled).await;
}

#[test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
fn postgres_store_lists_the_one_recycle_bin_by_each_sharing_rule() {
    conformance::on_large_stack(|| async {
        let [tenant, other] = one_bin_tenants().await;
        let app = pool("PLATFORM_TEST_DATABASE_URL").await;
        let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
        conformance::one_bin::sharing(store, tenant, other).await;
    });
}

#[test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
fn postgres_store_lists_details_of_deleted_masters() {
    conformance::on_large_stack(|| async {
        let [tenant] = one_bin_tenants().await;
        let app = pool("PLATFORM_TEST_DATABASE_URL").await;
        let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
        conformance::one_bin::details(store, tenant).await;
    });
}

#[test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
fn postgres_store_keeps_who_deleted_a_record() {
    conformance::on_large_stack(|| async {
        let [tenant] = one_bin_tenants().await;
        let app = pool("PLATFORM_TEST_DATABASE_URL").await;
        let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
        conformance::one_bin::deleter(store, tenant).await;
    });
}

#[test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
fn postgres_store_pages_through_records_deleted_at_one_moment() {
    conformance::on_large_stack(|| async {
        let [tenant] = one_bin_tenants().await;
        let app = pool("PLATFORM_TEST_DATABASE_URL").await;
        let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
        conformance::one_bin::ties(store, tenant).await;
    });
}

#[test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
fn postgres_store_names_who_deleted_imported_records() {
    conformance::on_large_stack(|| async {
        let [tenant] = one_bin_tenants().await;
        let app = pool("PLATFORM_TEST_DATABASE_URL").await;
        let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
        conformance::import::deleters(store, tenant).await;
    });
}

#[test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
fn postgres_store_gives_details_of_hidden_masters_a_row() {
    conformance::on_large_stack(|| async {
        let [tenant] = one_bin_tenants().await;
        let app = pool("PLATFORM_TEST_DATABASE_URL").await;
        let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
        conformance::one_bin::hidden_masters(store, tenant).await;
    });
}

#[test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
fn postgres_store_answers_bin_cursors_by_what_the_caller_sees_now() {
    conformance::on_large_stack(|| async {
        let [tenant] = one_bin_tenants().await;
        let app = pool("PLATFORM_TEST_DATABASE_URL").await;
        let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
        conformance::one_bin::cursors(store, tenant).await;
    });
}

#[test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
fn postgres_store_lists_nothing_of_a_turned_off_plugin() {
    conformance::on_large_stack(|| async {
        let [tenant] = one_bin_tenants().await;
        let app = pool("PLATFORM_TEST_DATABASE_URL").await;
        let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
        conformance::one_bin::turned_off(store, tenant).await;
    });
}

async fn one_bin_tenants<const N: usize>() -> [Uuid; N] {
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenants = std::array::from_fn(|_| Uuid::now_v7());
    for tenant in tenants {
        sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'One bin')")
            .bind(tenant)
            .execute(&migrator)
            .await
            .expect("tenant");
    }
    tenants
}

/// The one recycle bin is read from what the member sees (ADR 0056 §3):
/// a member who sees few of it and deleted 60 is read a few pages for each
/// of those, whatever the bin holds. PostgreSQL may choose between their own
/// deletions and what they see, by the sample it took: both are bounded.
#[test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
fn postgres_reads_the_one_recycle_bin_from_what_a_member_sees() {
    conformance::on_large_stack(|| async {
        let (first, small) = pages_of_the_one_bin(17_000, 3_000).await;
        let (second, large) = pages_of_the_one_bin(17_000, 9_000).await;
        for ((name, small), (_, large)) in small.iter().zip(&large) {
            println!("{name}: {small} then {large} pages");
            assert!(*small.max(large) < 600, "{name}: {small} then {large}");
        }
        let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
        forget_records(&migrator, &[first, second]).await;
    });
}

/// Pages the statement touched, by PostgreSQL's own count, so a slow
/// computer changes nothing.
fn pages(plan: &serde_json::Value) -> i64 {
    ["Shared Hit Blocks", "Shared Read Blocks"]
        .iter()
        .filter_map(|key| plan[0]["Plan"][key].as_i64())
        .sum()
}

async fn pages_of_the_one_bin(live: usize, binned: usize) -> (Uuid, Vec<(String, i64)>) {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let [tenant] = one_bin_tenants().await;
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app.clone()));
    let mut big = conformance::big_workspace::BigWorkspace::new(&store, tenant).await;
    let columns: Vec<String> = sqlx::query_scalar(
        "SELECT column_name::text FROM information_schema.columns \
         WHERE table_name = 'records' AND is_generated = 'NEVER' ORDER BY ordinal_position",
    )
    .fetch_all(&migrator)
    .await
    .expect("columns");
    for statement in big.fill(&columns, "::uuid", "::timestamptz", live, binned) {
        sqlx::query(&statement)
            .execute(&migrator)
            .await
            .expect("fill");
    }
    // As autovacuum leaves them.
    for table in ["records", "record_references", "record_shares"] {
        sqlx::query(&format!("VACUUM ANALYZE {table}"))
            .execute(&migrator)
            .await
            .expect("analyze");
    }
    big.check(binned).await;
    let mut reads: Vec<_> = big
        .plans()
        .into_iter()
        .map(|(name, plan)| (name, bin::page(Dialect::Postgres, tenant, &plan)))
        .collect();
    reads.push((
        "types".into(),
        bin::types(Dialect::Postgres, tenant, &big.scope()),
    ));
    // Each of the bin's indexes finds the rows of the read it is there for.
    for (index, read) in big.index_reads() {
        let mut tx = app.begin().await.expect("tx");
        let read = bin::page(Dialect::Postgres, tenant, &read);
        let plan = explained(&mut tx, tenant, &read).await;
        let used = pages(&plan);
        println!("{index}: {used} pages");
        assert!(plan.to_string().contains(index), "{index}: {plan:#}");
        // A page of 50 rows, each read by its key as well.
        assert!(used < 600, "{index}: {used} pages, {plan:#}");
    }
    let mut taken = Vec::new();
    for (name, read) in reads {
        let mut tx = app.begin().await.expect("tx");
        let plan = explained(&mut tx, tenant, &read).await;
        let used = pages(&plan);
        if used >= 600 {
            println!("{name}: {plan:#}");
        }
        taken.push((name, used));
    }
    (tenant, taken)
}

/// Takes large workspaces' records away again. Left in a database that is
/// used for several runs, they become most of its statistics, and PostgreSQL
/// then plans other reads than for the workspace under test.
async fn forget_records(migrator: &sqlx::PgPool, tenants: &[Uuid]) {
    for table in ["record_references", "records"] {
        sqlx::query(&format!("DELETE FROM {table} WHERE tenant_id = ANY ($1)"))
            .bind(tenants)
            .execute(migrator)
            .await
            .expect(table);
    }
    for table in ["records", "record_references", "record_shares"] {
        sqlx::query(&format!("VACUUM ANALYZE {table}"))
            .execute(migrator)
            .await
            .expect("analyze");
    }
}

async fn explained(
    tx: &mut sqlx::PgConnection,
    tenant: Uuid,
    read: &platform_objects::query::sql::Rendered,
) -> serde_json::Value {
    sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .expect("workspace");
    let explain = format!("EXPLAIN (ANALYZE, BUFFERS, FORMAT JSON) {}", read.sql);
    let mut query = sqlx::query_scalar::<_, serde_json::Value>(&explain);
    for param in &read.params {
        query = match param {
            Param::Text(text) => query.bind(text.clone()),
            Param::Number(number) => query.bind(*number),
            Param::Int(number) => query.bind(*number),
            Param::Time(time) => query.bind(*time),
            Param::Uuid(id) => query.bind(*id),
        };
    }
    query.fetch_one(&mut *tx).await.expect("plan")
}

/// The migration's own statements over records in the bin from before the
/// deleter was kept.
#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_upgrade_names_who_deleted_what_is_in_the_bin() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let [tenant] = one_bin_tenants().await;
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    let before = conformance::one_bin::before_upgrade(&store, tenant).await;
    for record in &before.unknown {
        for (table, condition) in [
            (
                "record_history",
                "record_id = $1 AND kind = 'deleted' AND changed_by = $2",
            ),
            (
                "audit_log",
                "target = (SELECT 'record:' || public_id FROM records WHERE id = $1) \
                 AND action = 'records.record.deleted' AND actor_id = $2",
            ),
        ] {
            sqlx::query(&format!("DELETE FROM {table} WHERE {condition}"))
                .bind(record.id)
                .bind(before.second)
                .execute(&migrator)
                .await
                .expect(table);
        }
    }
    let migration = include_str!("../../platform-db/migrations/0082_recycle_bin_deleted_by.sql");
    let (names, rest) = migration
        .split_once("ALTER TABLE records ADD COLUMN deleted_by uuid;")
        .expect("the names are worked out before the table is locked");
    let (fill, _) = rest.split_once("CREATE INDEX").expect("then the indexes");
    let mut tx = migrator.begin().await.expect("tx");
    sqlx::query("UPDATE records SET deleted_by = NULL WHERE tenant_id = $1")
        .bind(tenant)
        .execute(&mut *tx)
        .await
        .expect("before");
    sqlx::raw_sql(names).execute(&mut *tx).await.expect("names");
    // Deleted again between the two: by another deletion than was read.
    sqlx::query("UPDATE records SET deleted_at = deleted_at + interval '1 second' WHERE id = $1")
        .bind(before.later.id)
        .execute(&mut *tx)
        .await
        .expect("deleted again");
    sqlx::raw_sql(fill).execute(&mut *tx).await.expect("fill");
    let later: Option<Uuid> = sqlx::query_scalar("SELECT deleted_by FROM records WHERE id = $1")
        .bind(before.later.id)
        .fetch_one(&mut *tx)
        .await
        .expect("later");
    assert_eq!(later, None);
    tx.commit().await.expect("commit");
    conformance::one_bin::after_upgrade(&store, tenant, &before).await;
}

async fn check_bin_evidence(tenant: Uuid, report: &conformance::bin_removal::Evidence) {
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let audits: Vec<(Option<Uuid>, serde_json::Value)> = sqlx::query_as(
        "SELECT actor_id, metadata FROM audit_log WHERE tenant_id = $1 \
         AND action = 'records.recycle_bin.deleted_for_good'",
    )
    .bind(tenant)
    .fetch_all(&migrator)
    .await
    .expect("audit");
    let events: Vec<serde_json::Value> = sqlx::query_scalar(
        "SELECT envelope FROM outbox WHERE tenant_id = $1 \
         AND event_type = 'platform.objects.record-purged.v1'",
    )
    .bind(tenant)
    .fetch_all(&migrator)
    .await
    .expect("events");
    conformance::bin_removal::check_evidence(report, audits, events);
}

#[test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
fn postgres_store_only_a_person_who_may_change_every_record_deletes_for_good() {
    conformance::on_large_stack(|| async {
        let [tenant, other] = one_bin_tenants().await;
        let app = pool("PLATFORM_TEST_DATABASE_URL").await;
        let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
        conformance::bin_removal::who_may(store, tenant, other).await;
    });
}

#[test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
fn postgres_store_deletes_for_good_what_the_member_was_shown() {
    conformance::on_large_stack(|| async {
        let [tenant] = one_bin_tenants().await;
        let app = pool("PLATFORM_TEST_DATABASE_URL").await;
        let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
        let report = conformance::bin_removal::deleting(store, tenant).await;
        check_bin_evidence(tenant, &report).await;
    });
}

#[test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
fn postgres_store_lets_a_restore_and_a_deletion_for_good_race() {
    conformance::on_large_stack(|| async {
        let [tenant] = one_bin_tenants().await;
        let app = pool("PLATFORM_TEST_DATABASE_URL").await;
        let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
        conformance::bin_removal::races(store, tenant).await;
    });
}

#[test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
fn postgres_store_empties_the_bin_of_what_was_counted() {
    conformance::on_large_stack(|| async {
        let [tenant] = one_bin_tenants().await;
        let app = pool("PLATFORM_TEST_DATABASE_URL").await;
        let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
        let report = conformance::bin_removal::emptying(store, tenant).await;
        check_bin_evidence(tenant, &report).await;
    });
}

#[test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
fn postgres_store_keeps_what_a_turned_off_plugin_ties_when_emptying() {
    conformance::on_large_stack(|| async {
        let [tenant] = one_bin_tenants().await;
        let app = pool("PLATFORM_TEST_DATABASE_URL").await;
        let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
        conformance::bin_removal::staying(store, tenant).await;
    });
}

#[test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
fn postgres_store_counts_a_detail_of_an_unshown_master_when_emptying() {
    conformance::on_large_stack(|| async {
        let [tenant] = one_bin_tenants().await;
        let app = pool("PLATFORM_TEST_DATABASE_URL").await;
        let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
        conformance::bin_removal::unshown_master(store, tenant).await;
    });
}

#[test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
fn postgres_store_keeps_a_link_set_while_deleting_for_good() {
    conformance::on_large_stack(|| async {
        let [tenant] = one_bin_tenants().await;
        let app = pool("PLATFORM_TEST_DATABASE_URL").await;
        let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
        conformance::bin_removal_meanwhile::links(store, tenant).await;
    });
}

#[test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
fn postgres_store_takes_no_chosen_detail_that_stays_when_deleting_for_good() {
    conformance::on_large_stack(|| async {
        let [tenant] = one_bin_tenants().await;
        let app = pool("PLATFORM_TEST_DATABASE_URL").await;
        let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
        conformance::bin_removal_meanwhile::chosen_details(store, tenant).await;
    });
}

#[test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
fn postgres_store_empties_the_bin_of_nothing_that_was_not_counted() {
    conformance::on_large_stack(|| async {
        let [tenant] = one_bin_tenants().await;
        let app = pool("PLATFORM_TEST_DATABASE_URL").await;
        let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
        conformance::bin_removal_meanwhile::others(store, tenant).await;
    });
}

#[test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
fn postgres_store_keeps_a_master_with_a_detail_that_stays_when_emptying() {
    conformance::on_large_stack(|| async {
        let [tenant] = one_bin_tenants().await;
        let app = pool("PLATFORM_TEST_DATABASE_URL").await;
        let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
        conformance::bin_removal_meanwhile::details_that_stay(store, tenant).await;
    });
}

#[test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
fn postgres_store_keeps_what_was_deleted_again_from_deleting_for_good() {
    conformance::on_large_stack(|| async {
        let [tenant] = one_bin_tenants().await;
        let app = pool("PLATFORM_TEST_DATABASE_URL").await;
        let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
        conformance::bin_removal_meanwhile::deleted_again(store, tenant).await;
    });
}

#[test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
fn postgres_store_keeps_what_a_plugin_turned_off_meanwhile_ties_when_emptying() {
    conformance::on_large_stack(|| async {
        let [tenant] = one_bin_tenants().await;
        let app = pool("PLATFORM_TEST_DATABASE_URL").await;
        let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
        conformance::bin_removal_meanwhile::turned_off(store, tenant).await;
    });
}

#[test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
fn postgres_store_passes_the_translations_conformance_suite() {
    conformance::on_large_stack(translations_suite);
}

async fn translations_suite() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let (tenant, other) = (Uuid::now_v7(), Uuid::now_v7());
    for id in [tenant, other] {
        sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Translations')")
            .bind(id)
            .execute(&migrator)
            .await
            .expect("tenant");
    }
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app.clone()));
    let changes = conformance::translations::run(store.clone(), tenant, other).await;
    let audited: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_log \
         WHERE tenant_id = $1 AND action = 'objects.translations.updated'",
    )
    .bind(tenant)
    .fetch_one(&migrator)
    .await
    .expect("audit");
    assert_eq!(audited, changes);

    // Row-level security: one workspace neither reads nor writes another's.
    let insert = "INSERT INTO metadata_translations (tenant_id, kind, target, key, language, \
                  source, plugin_id, plugin_version, source_text, text, updated_at) \
                  VALUES ($1, 'object', 'a:b', 'label', 'pt', 'plugin', 'a', '1', 'B', 'C', now())";
    let mut tx = app.begin().await.expect("transaction");
    sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .expect("context");
    sqlx::query(insert)
        .bind(tenant)
        .execute(&mut *tx)
        .await
        .expect("its own");
    sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
        .bind(other.to_string())
        .execute(&mut *tx)
        .await
        .expect("context");
    let foreign: i64 =
        sqlx::query_scalar("SELECT count(*) FROM metadata_translations WHERE tenant_id = $1")
            .bind(tenant)
            .fetch_one(&mut *tx)
            .await
            .expect("count");
    assert_eq!(foreign, 0);
    assert!(sqlx::query(insert)
        .bind(tenant)
        .execute(&mut *tx)
        .await
        .is_err());
}

/// Each rule of who a record is for and where it is, in its own workspace.
macro_rules! who_and_where {
    ($($rule:ident),* $(,)?) => {
        mod who_and_where {
            use super::*;
            $(
                #[test]
                #[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
                fn $rule() {
                    conformance::on_large_stack(|| async {
                        let app = pool("PLATFORM_TEST_DATABASE_URL").await;
                        let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
                        let tenant = Uuid::now_v7();
                        sqlx::query(
                            "INSERT INTO tenants (id, display_name) VALUES ($1, 'Who and where')",
                        )
                        .bind(tenant)
                        .execute(&migrator)
                        .await
                        .expect("tenant");
                        let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
                        conformance::who_and_where::$rule(store, tenant).await;
                    });
                }
            )*
        }
    };
}

who_and_where!(
    one_person_everywhere,
    a_name_goes_with_its_number,
    how_each_is_greeted,
    a_private_customer,
    a_second_address_field,
    which_address,
    where_the_way_leads,
    contacts_suspended,
    a_third_reference,
    digits_in_a_text,
    an_object_taken_out,
    a_long_text_is_cut,
    a_day_reads_each_record_once,
);
