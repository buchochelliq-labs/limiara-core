//! The carried plugins on the object engine's PostgreSQL store, through the
//! runtime role under forced row-level security. Run with
//! `bash scripts/test-plugin-runtime.sh`.

/// The engine's own suite, for its helpers and the plugins it installs.
#[path = "../../platform-objects/tests/conformance/mod.rs"]
mod conformance;
mod suites;

use platform_objects::store::PostgresObjectStore;
use platform_objects::ObjectStore;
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
    suites::device_pins::run(store, tenant).await;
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
    suites::arrival_prompts::run(store, tenant).await;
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
    suites::progress_activities::run(store, tenant).await;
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
    suites::reminders::run(store, tenant).await;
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
    suites::record_places::run(store, tenant).await;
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
    suites::job_customer::run(store, tenant).await;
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
    suites::device_pins::run_cap(store, tenant).await;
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
    let report = suites::field_service::run(store.clone(), tenant).await;
    let messages = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'On my way conformance')")
        .bind(messages)
        .execute(&migrator)
        .await
        .expect("tenant");
    suites::field_service::on_my_way_reads_well(store, messages).await;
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
    suites::apps::run(store.clone(), tenants[0]).await;
    suites::apps::several_plugins(store, tenants[1]).await;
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
    suites::sales::run(store, tenant).await;
}

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn postgres_store_gives_sales_its_portuguese_words() {
    let app = pool("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = pool("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Sales in Portuguese')")
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("tenant");
    let store: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app));
    suites::sales::run_in_portuguese(store, tenant).await;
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
    suites::optional_dependencies::run(store, tenants[0], tenants[1]).await;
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
                        suites::who_and_where::$rule(store, tenant).await;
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
