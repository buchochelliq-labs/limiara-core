//! The carried plugins on the object engine's SQLite store. Runs in ordinary
//! `cargo test`: each workspace gets its own temporary file.

/// The engine's own suite, for its helpers and the plugins it installs.
#[path = "../../platform-objects/tests/conformance/mod.rs"]
mod conformance;
mod suites;

use platform_objects::store::{SqliteObjectStore, SQLITE_MIGRATIONS};
use platform_objects::ObjectStore;
use platform_storage::sqlite::SqliteTenantDatabases;
use std::sync::Arc;

#[tokio::test]
async fn sqlite_store_passes_the_device_pins_conformance_suite() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    suites::device_pins::run(store, uuid::Uuid::now_v7()).await;
}

#[tokio::test]
async fn sqlite_store_passes_the_arrival_prompts_conformance_suite() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    suites::arrival_prompts::run(store, uuid::Uuid::now_v7()).await;
}

#[tokio::test]
async fn sqlite_store_passes_the_progress_activities_conformance_suite() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    suites::progress_activities::run(store, uuid::Uuid::now_v7()).await;
}

#[tokio::test]
async fn sqlite_store_passes_the_reminders_conformance_suite() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    suites::reminders::run(store, uuid::Uuid::now_v7()).await;
}

#[tokio::test]
async fn sqlite_store_passes_the_record_places_conformance_suite() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    suites::record_places::run(store, uuid::Uuid::now_v7()).await;
}

#[test]
fn sqlite_store_passes_the_job_customer_conformance_suite() {
    conformance::on_large_stack(|| async {
        let directory = tempfile::tempdir().expect("temp dir");
        let databases = Arc::new(SqliteTenantDatabases::new(
            directory.path(),
            SQLITE_MIGRATIONS,
        ));
        let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
        suites::job_customer::run(store, uuid::Uuid::now_v7()).await;
    });
}

#[tokio::test]
async fn sqlite_store_keeps_the_earliest_pinned_records_under_the_cap() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    suites::device_pins::run_cap(store, uuid::Uuid::now_v7()).await;
}

#[test]
fn sqlite_store_installs_the_field_service_plugin() {
    conformance::on_large_stack(|| async {
        let directory = tempfile::tempdir().expect("temp dir");
        let databases = Arc::new(SqliteTenantDatabases::new(
            directory.path(),
            SQLITE_MIGRATIONS,
        ));
        let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases.clone()));
        let tenant = uuid::Uuid::now_v7();
        let report = suites::field_service::run(store.clone(), tenant).await;
        suites::field_service::on_my_way_reads_well(store.clone(), uuid::Uuid::now_v7()).await;
        suites::field_service::replica_keeps_visit_actions(store, tenant).await;
        // Each renamed and skipped declaration is audited once, in its
        // installation.
        let pool = databases.pool(tenant).await.expect("pool");
        for (action, expected) in [
            ("objects.quick_action.renamed", 1),
            ("objects.validation_rule.renamed", 1),
            ("objects.automation.renamed", report.renamed_automations),
        ] {
            let count: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM audit_log WHERE action = ?1 \
                 AND json_extract(metadata, '$.plugin') = 'platform.fieldservice' \
                 AND json_extract(metadata, '$.renamed_to') IS NOT NULL",
            )
            .bind(action)
            .fetch_one(&pool)
            .await
            .expect("audit");
            assert_eq!(count, expected, "{action}");
        }
        for (action, expected) in [
            ("objects.validation_rule.skipped", report.skipped),
            ("objects.automation.skipped", report.skipped_automations),
        ] {
            let skipped: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM audit_log WHERE action = ?1 \
                 AND json_extract(metadata, '$.plugin') = 'platform.fieldservice' \
                 AND json_extract(metadata, '$.reason') IS NOT NULL",
            )
            .bind(action)
            .fetch_one(&pool)
            .await
            .expect("audit");
            assert_eq!(skipped, expected, "{action}");
        }
        assert_eq!(report.renamed, 2);
    });
}

#[tokio::test]
async fn sqlite_store_resolves_apps_for_each_member() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    suites::apps::run(store.clone(), uuid::Uuid::now_v7()).await;
    suites::apps::several_plugins(store, uuid::Uuid::now_v7()).await;
}

#[tokio::test]
async fn sqlite_store_installs_the_sales_plugin() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    suites::sales::run(store, uuid::Uuid::now_v7()).await;
}

#[tokio::test]
async fn sqlite_store_gives_sales_its_portuguese_words() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    suites::sales::run_in_portuguese(store, uuid::Uuid::now_v7()).await;
}

#[tokio::test]
async fn sqlite_store_offers_optional_dependency_objects() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    suites::optional_dependencies::run(store, uuid::Uuid::now_v7(), uuid::Uuid::now_v7()).await;
}

/// Each rule of who a record is for and where it is, in its own workspace.
macro_rules! who_and_where {
    ($($rule:ident),* $(,)?) => {
        mod who_and_where {
            use super::*;
            $(
                #[test]
                fn $rule() {
                    conformance::on_large_stack(|| async {
                        let directory = tempfile::tempdir().expect("temp dir");
                        let databases = Arc::new(SqliteTenantDatabases::new(
                            directory.path(),
                            SQLITE_MIGRATIONS,
                        ));
                        let store: Arc<dyn ObjectStore> =
                            Arc::new(SqliteObjectStore::new(databases));
                        suites::who_and_where::$rule(store, uuid::Uuid::now_v7()).await;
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
